//! `vault history` must report the facts each *generation* believed, not every
//! observation ever attached to the entity id.
//!
//! The CLI used to re-read all observations for an entity id and overwrite the
//! engine's windowed chain with that unfiltered list. Across a rename/correction
//! this made the old version appear to believe the successor's facts and vice
//! versa — the one verb whose job is to explain what changed told the reader
//! both generations believed everything.

use std::process::Command;

use serde_json::{Value, json};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_memnoth")
}

fn run(args: &[&str], home: &std::path::Path) -> std::process::Output {
    Command::new(binary())
        .args(args)
        .env("MEMNOTH_HOME", home)
        .env_remove("MEMNOTH_VAULT")
        .output()
        .expect("run memnoth")
}

fn answer(args: &[&str], home: &std::path::Path) -> Value {
    let out = run(args, home);
    assert!(
        out.status.success(),
        "command failed: {}\n{}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("JSON envelope")
}

#[test]
fn two_generations_each_keep_only_their_own_facts() {
    const T0: i64 = 1_700_000_000_000;
    const T1: i64 = T0 + 86_400_000;

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    assert!(run(&["vault", "init"], &home).status.success());

    // Build two generations with explicit, closed validity windows and one
    // observation each. The metadata lineage links make both reachable from the
    // same name, the way `vault correct` stamps them.
    let conn = rusqlite::Connection::open(home.join("vault.db")).unwrap();
    conn.execute(
        "INSERT INTO entities (kind, name, canonical_name, confidence, valid_from, valid_to, metadata, created_at, generation)
         VALUES ('concept', 'svc', 'svc', 0.9, ?1, ?2, ?3, ?1, 0)",
        rusqlite::params![T0, T1, r#"{"superseded_by":2}"#],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO entities (kind, name, canonical_name, confidence, valid_from, valid_to, metadata, created_at, generation)
         VALUES ('concept', 'svc', 'svc', 0.95, ?1, NULL, ?2, ?1, 1)",
        rusqlite::params![T1, r#"{"supersedes":1}"#],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO entity_versions (entity_id, snapshot, valid_from, valid_to, change_reason)
         VALUES (1, ?1, ?2, ?3, 'port changed')",
        rusqlite::params![r#"{"name":"svc","summary":"listens on 8080"}"#, T0, T1],
    )
    .unwrap();
    for (entity, content, from, to) in [
        (1, "listens on 8080", T0, Some(T1)),
        (2, "listens on 9090", T1, None),
    ] {
        conn.execute(
            "INSERT INTO observations (entity_id, content, kind, confidence, valid_from, valid_to, recorded_at, provenance)
             VALUES (?1, ?2, 'fact', 0.9, ?3, ?4, ?3, '{\"user\":\"asha\"}')",
            rusqlite::params![entity, content, from, to],
        )
        .unwrap();
    }
    drop(conn);

    let report = answer(&["--json", "vault", "history", "svc"], &home);
    let data = &report["data"];
    assert_eq!(data["name"], json!("svc"));
    let versions = data["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 2, "one version per generation: {data}");

    let facts_of = |id: i64| -> Vec<String> {
        versions
            .iter()
            .find(|v| v["entity_id"].as_i64() == Some(id))
            .unwrap_or_else(|| panic!("entity {id} is in the history: {versions:?}"))["chain"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["fact"].as_str().unwrap().to_string())
            .collect()
    };

    let old = facts_of(1);
    assert_eq!(
        old,
        vec!["listens on 8080"],
        "the closed generation keeps only its own fact: {old:?}"
    );
    let new = facts_of(2);
    assert_eq!(
        new,
        vec!["listens on 9090"],
        "the open generation does not inherit the closed fact: {new:?}"
    );
    assert_eq!(data["unattributed_facts"], json!(0));
}
