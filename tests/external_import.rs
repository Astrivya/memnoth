//! A synthetic external export flows through the importer: default dry run,
//! chunk-only disposition, quarantined credential, forgotten entry skipped,
//! and an idempotent apply that creates review proposals only.
//!
//! The fixture is entirely invented (ids, text, timestamps). The exported
//! JSON shape in the wild is not assumed anywhere else in the suite; this
//! test pins the behaviour against one representative dashboard shape.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_memnoth")
}

fn run(home: &Path, args: &[&str]) -> Output {
    Command::new(binary())
        .arg("--json")
        .args(args)
        .env("MEMNOTH_HOME", home)
        .env_remove("MEMNOTH_VAULT")
        .env_remove("MEMNOTH_GRAPH")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run memnoth")
}

fn data(out: &Output, label: &str) -> Value {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let value: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{label} printed no JSON envelope: {e}\n{stdout}\n{stderr}"));
    assert_eq!(
        value["ok"].as_bool(),
        Some(true),
        "{label} failed: stdout={stdout} stderr={stderr}"
    );
    value["data"].clone()
}

fn text_of(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Labelled synthetic fixture: invented ids and sentences, one planted
/// credential canary, one forgotten entry, one chunk.
const SYNTHETIC_EXPORT: &str = r#"{
  "documents": {
    "items": [
      {"id": "doc-1", "title": "Synthetic doc one", "content": "Synthetic document body one.",
       "containerTag": "ns-a", "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-03T00:00:00Z"},
      {"id": "doc-2", "title": "Synthetic doc two", "url": "https://example.invalid/two"}
    ],
    "truncated": false
  },
  "chunks": [
    {"id": "chunk-1", "documentId": "doc-1", "position": 0, "text": "Synthetic chunk text."}
  ],
  "memories": [
    {"id": "mem-1", "memory": "Synthetic memory one.", "createdAt": "2026-01-02T00:00:00Z",
     "documentIds": ["doc-1"]},
    {"id": "mem-2", "memory": "Synthetic forgotten memory.", "isForgotten": true},
    {"id": "mem-3", "memory": "synthetic canary api_key=sk-synthetic-canary-value-1234567890"}
  ],
  "profile": {
    "static": [
      {"id": "mem-1", "memory": "Synthetic memory one."},
      {"id": "agg-1", "memory": "Synthetic profile line."}
    ],
    "dynamic": []
  }
}"#;

const CANARY: &str = "sk-synthetic-canary-value-1234567890";

#[test]
fn synthetic_export_dry_runs_reconciles_and_applies_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let file = dir.path().join("synthetic-export.json");
    std::fs::write(&file, SYNTHETIC_EXPORT).unwrap();
    let file_text = file.to_string_lossy().into_owned();

    // Default action is a dry run: no action word, nothing written.
    let out = run(
        home.as_path(),
        &["import", "supermemory", "--from-file", &file_text],
    );
    let receipt = data(&out, "default dry-run");
    assert_eq!(receipt["action"], "dry-run");
    assert_eq!(
        receipt["offered"], 8,
        "2 docs + 1 chunk + 3 memories + 2 profile"
    );
    assert_eq!(receipt["reconciles"], true);
    let dispositions = receipt["dispositions"].as_object().unwrap();
    let sum: i64 = dispositions.values().filter_map(Value::as_i64).sum();
    assert_eq!(sum, 8, "offered == sum of dispositions: {dispositions:?}");
    assert_eq!(receipt["dispositions"]["source-record"], 2);
    assert_eq!(receipt["dispositions"]["chunk-only"], 1);
    assert_eq!(receipt["dispositions"]["proposal"], 2);
    assert_eq!(receipt["dispositions"]["skipped-forgotten"], 1);
    assert_eq!(receipt["dispositions"]["quarantine"], 1);
    assert!(
        !text_of(&out).contains(CANARY),
        "the canary leaked: {}",
        text_of(&out)
    );
    assert!(
        receipt["loss_lines"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .any(|line| line.contains("custom-ids")),
        "loss lines must name the custom-id exclusion"
    );

    // Probe reports the same counts without writing.
    let out = run(
        home.as_path(),
        &["import", "supermemory", "probe", "--from-file", &file_text],
    );
    let probe = data(&out, "probe");
    assert_eq!(probe["action"], "probe");
    assert_eq!(probe["offered"], 8);
    assert_eq!(probe["by_kind"]["memory"], 3);
    assert_eq!(probe["by_kind"]["chunk"], 1);

    // Apply (options before the action word): proposals, not beliefs.
    let out = run(
        home.as_path(),
        &["import", "supermemory", "--from-file", &file_text, "apply"],
    );
    let applied = data(&out, "apply");
    let created = applied["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["proposal_created"] == true)
        .count();
    assert_eq!(created, 2, "exactly the two live memories become proposals");
    assert!(!text_of(&out).contains(CANARY));

    // Re-apply (options after the action word): joined, not duplicated.
    let out = run(
        home.as_path(),
        &["import", "supermemory", "apply", "--from-file", &file_text],
    );
    let reapplied = data(&out, "re-apply");
    let created_again = reapplied["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["proposal_created"] == true)
        .count();
    assert_eq!(created_again, 0, "re-apply must be idempotent");

    // The vault queue holds exactly the two proposals, with provenance.
    let out = run(home.as_path(), &["vault", "proposals"]);
    let queue = data(&out, "vault proposals");
    assert_eq!(queue["waiting"], 2, "queue: {queue}");
    let rows = queue["proposals"].as_array().unwrap();
    assert!(
        !serde_json::to_string(&rows).unwrap().contains(CANARY),
        "the canary reached the vault"
    );
    let mem1 = rows
        .iter()
        .find(|row| row["content"] == "Synthetic memory one.")
        .expect("the live synthetic memory is proposed");
    let provenance: Value =
        serde_json::from_str(mem1["provenance"].as_str().unwrap()).expect("provenance parses");
    assert_eq!(provenance["external_id"], "mem-1");
    assert_eq!(provenance["source_created_at"], "2026-01-02T00:00:00Z");
    assert!(
        provenance["revision_hash"]
            .as_str()
            .is_some_and(|h| !h.is_empty()),
        "provenance carries the revision hash: {provenance}"
    );
    // Chunks never become proposals, and the forgotten memory is absent.
    assert!(
        rows.iter()
            .all(|row| row["content"] != "Synthetic chunk text."),
        "a chunk became a proposal: {rows:?}"
    );
    assert!(
        rows.iter()
            .all(|row| row["content"] != "Synthetic forgotten memory."),
        "a forgotten-on-source memory was resurrected: {rows:?}"
    );
}

#[test]
fn unrecognised_shapes_are_reported_and_top_level_arrays_classified() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");

    // A file with no recognisable arrays is an error naming the shapes,
    // never a silent zero-item success.
    let nonsense = dir.path().join("nonsense.json");
    std::fs::write(&nonsense, r#"{"nonsense": [1, 2, 3]}"#).unwrap();
    let out = run(
        home.as_path(),
        &[
            "import",
            "supermemory",
            "dry-run",
            "--from-file",
            &nonsense.to_string_lossy(),
        ],
    );
    assert!(!out.status.success(), "unknown shape must not succeed");
    let combined = text_of(&out);
    assert!(
        combined.contains("unrecognised") || combined.contains("no recognisable"),
        "{combined}"
    );

    // A bare top-level array is classified by field shape.
    let bare = dir.path().join("bare.json");
    std::fs::write(
        &bare,
        r#"[
          {"id": "d1", "title": "Synthetic", "content": "Body."},
          {"id": "m1", "memory": "A synthetic memory."},
          {"documentId": "d1", "position": 2, "text": "A synthetic chunk."}
        ]"#,
    )
    .unwrap();
    let out = run(
        home.as_path(),
        &[
            "import",
            "supermemory",
            "--from-file",
            &bare.to_string_lossy(),
        ],
    );
    let receipt = data(&out, "bare array dry-run");
    assert_eq!(receipt["offered"], 3);
    assert_eq!(receipt["reconciles"], true);
    assert_eq!(receipt["by_kind"]["document"], 1);
    assert_eq!(receipt["by_kind"]["memory"], 1);
    assert_eq!(receipt["by_kind"]["chunk"], 1);
    assert_eq!(receipt["dispositions"]["chunk-only"], 1);
}

#[test]
fn api_import_is_an_honest_stub_not_an_invented_shape() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    // The documented key variable name is functional interoperability; the
    // value here is synthetic and must never appear in the output.
    let out = Command::new(binary())
        .arg("--json")
        .args([
            "import",
            "supermemory",
            "dry-run",
            "--api-base",
            "https://example.invalid",
            "--external-namespace",
            "ns-a",
        ])
        .env("MEMNOTH_HOME", &home)
        .env("SUPERMEMORY_API_KEY", "synthetic-key-value")
        .env_remove("MEMNOTH_VAULT")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run memnoth");
    assert_eq!(out.status.code(), Some(8), "unsupported, not a usage error");
    let combined = text_of(&out);
    assert!(combined.contains("not yet verified"), "{combined}");
    assert!(
        !combined.contains("synthetic-key-value"),
        "the key value leaked: {combined}"
    );
}
