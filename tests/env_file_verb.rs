//! Receipt tests for F123's `mn env explain` surface.
//!
//! Pure and hermetic: the verb reads a temp-dir `.env` and an injected
//! environment map, so it never touches the host's process environment and
//! never picks up a `.env` beside the test binary. The three receipts are the
//! contract a user can check by eye: names only, precedence that matches the
//! loader, and no secret values anywhere in the answer.

use memnoth::env_file_verb::{EnvArgs, run};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn fixture(dir: &Path, text: &str) {
    std::fs::write(dir.join(".env"), text).unwrap();
}

fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

fn row<'a>(data: &'a Value, name: &str) -> &'a Value {
    data["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == name)
        .unwrap_or_else(|| panic!("no row named {name}: {}", data["keys"]))
}

#[test]
fn names_only_receipt_renders_names_and_never_pairs_or_values() {
    let dir = tempfile::tempdir().unwrap();
    fixture(
        dir.path(),
        "MEMNOTH_LOG_FILTER=debug\n\
         MEMNOTH_MCP_PROFILE=code\n\
         MEMNOTH_API_KEY=mn_live_SUPERSECRET\n",
    );
    data_fixture_assertions(
        &run(&EnvArgs {
            names_only: true,
            dir: Some(dir.path().to_path_buf()),
            env: Some(env(&[("HOME", "/home/dev")])),
        })
        .unwrap(),
    );
}

fn data_fixture_assertions(data: &Value) {
    let names = data["names"].as_str().expect("names is a string");
    let lines: Vec<&str> = names.lines().collect();
    assert!(lines.contains(&"MEMNOTH_LOG_FILTER"), "{names}");
    assert!(lines.contains(&"MEMNOTH_MCP_PROFILE"), "{names}");
    assert!(lines.contains(&"HOME"), "{names}");
    for line in &lines {
        assert!(!line.contains('='), "a name is never a pair: {line}");
        assert!(
            !line.contains("mn_live_SUPERSECRET"),
            "a value reached the names: {line}"
        );
    }
    let sorted: Vec<&str> = lines.iter().copied().collect();
    let mut expected = sorted.clone();
    expected.sort_unstable();
    expected.dedup();
    assert_eq!(sorted, expected, "names are one sorted line each");
    assert_eq!(data["text"], names, "names-only text is just the names");
    assert_eq!(data["values_rendered"], false);
    assert!(
        data.get("keys").is_none(),
        "names-only omits provenance rows"
    );
    assert!(data.get("precedence").is_none());
    assert!(data.get("files").is_none());
}

#[test]
fn precedence_receipt_is_honest_about_environment_wins_and_denylist() {
    let dir = tempfile::tempdir().unwrap();
    fixture(
        dir.path(),
        "MEMNOTH_LOG_FILTER=debug\nMEMNOTH_MCP_PROFILE=code\n",
    );
    let data = run(&EnvArgs {
        names_only: false,
        dir: Some(dir.path().to_path_buf()),
        env: Some(env(&[
            ("MEMNOTH_LOG_FILTER", "trace"),
            ("HOME", "/home/dev"),
            ("USERPROFILE", "C:\\Users\\dev"),
            ("HTTPS_PROXY", "http://proxy.invalid:8080"),
        ])),
    })
    .unwrap();

    // A key in both layers reports the layer that actually wins, and does not
    // hide that the file also named it.
    let log = row(&data, "MEMNOTH_LOG_FILTER");
    assert_eq!(log["provenance"], "environment");
    assert_eq!(log["file_also_sets"], true);
    assert_eq!(log["denylisted"], false);

    // A file-only key reports the file, with its path, and no env fallback.
    let profile = row(&data, "MEMNOTH_MCP_PROFILE");
    assert_eq!(profile["provenance"], "env-file");
    assert_eq!(profile["file_also_sets"], false);
    assert!(
        profile["source_path"].as_str().unwrap().ends_with(".env"),
        "the file path is provenance, not a value"
    );

    // Steering keys are never settable from a file; when exported they are
    // plainly environment-sourced and flagged.
    for name in ["HOME", "USERPROFILE", "HTTPS_PROXY"] {
        let row = row(&data, name);
        assert_eq!(row["provenance"], "environment", "{name}");
        assert_eq!(row["denylisted"], true, "{name}");
        assert_eq!(row["file_also_sets"], false, "{name}");
    }

    let rules = data["precedence"].as_array().expect("precedence array");
    assert_eq!(rules.len(), 5);
    let text: Vec<&str> = rules.iter().map(|rule| rule.as_str().unwrap()).collect();
    assert!(text[0].contains("environment wins"), "{text:?}");
    assert!(text[1].contains("working directory before binary directory"));
    assert!(text[2].contains("last assignment wins"));
    assert!(text[3].contains("built-in default is last"));
    assert!(text[4].contains("refused from a .env file"));
    let env_at = text
        .iter()
        .position(|rule| rule.contains("process environment wins"))
        .unwrap();
    let file_at = text
        .iter()
        .position(|rule| rule.contains(".env file is next"))
        .unwrap();
    assert!(
        env_at < file_at,
        "environment must be stated ahead of the file"
    );

    let prose = data["text"].as_str().unwrap();
    assert!(prose.contains("environment wins"), "{prose}");
    assert!(prose.contains("No values are rendered"), "{prose}");
}

#[test]
fn no_secret_values_receipt_carries_names_only() {
    let dir = tempfile::tempdir().unwrap();
    fixture(
        dir.path(),
        "MEMNOTH_LOG_FILTER=TOPSECRET_LOG_VALUE\n\
         MEMNOTH_MCP_TOKEN=mn_live_FILESECRET123\n",
    );
    let data = run(&EnvArgs {
        names_only: false,
        dir: Some(dir.path().to_path_buf()),
        env: Some(env(&[
            ("MEMNOTH_MCP_TOKEN", "mn_live_ENVSECRET456"),
            ("MEMNOTH_SYNC_PHRASE", "correct horse battery staple"),
        ])),
    })
    .unwrap();

    let rendered = data.to_string();
    for secret in [
        "TOPSECRET_LOG_VALUE",
        "mn_live_FILESECRET123",
        "mn_live_ENVSECRET456",
        "correct horse battery staple",
    ] {
        assert!(
            !rendered.contains(secret),
            "secret {secret} reached the receipt"
        );
    }
    assert_eq!(data["values_rendered"], false);

    // Every row is name + provenance metadata only: there is no value slot a
    // future edit could start filling without changing this test.
    for entry in data["keys"].as_array().unwrap() {
        let fields: BTreeSet<&str> = entry
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            fields,
            BTreeSet::from([
                "name",
                "provenance",
                "source_path",
                "denylisted",
                "file_also_sets",
            ]),
            "a key row must have no value field: {entry}"
        );
    }
}
