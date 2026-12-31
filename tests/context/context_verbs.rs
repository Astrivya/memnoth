//! CLI integration tests for the unified `mn context ...` verbs.
//!
//! Each test gets its own `MEMNOTH_HOME` and workspace, so nothing reads or
//! writes the developer's real vault. The JSON assertions exercise the same
//! `Outcome` envelope a script consumes; the failure cases pin exit code 2 and
//! the error envelope on stderr.

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_memnoth")
}

struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("ws/src")).unwrap();
        std::fs::write(
            dir.path().join("ws/src/retry.rs"),
            "pub fn retry_attempts() -> u32 {\n    3\n}\n",
        )
        .unwrap();
        Self { dir }
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("ws")
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(binary())
            .arg("--trust-folder")
            .arg("--json")
            .arg("--root")
            .arg(self.root())
            .args(args)
            .env("MEMNOTH_HOME", self.home())
            .env_remove("MEMNOTH_VAULT")
            .env_remove("MEMNOTH_GRAPH")
            .env_remove("MEMNOTH_MCP_BIN")
            .env_remove("MEMNOTH_MCP_TOKEN")
            .output()
            .expect("spawn memnoth")
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "mn {:?} failed ({}):\nstdout: {}\nstderr: {}",
            args,
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap_or_else(|error| {
            panic!(
                "stdout was not JSON ({error}):\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
        })
    }

    fn init(&self) {
        let out = self.run(&["vault", "init"]);
        assert!(
            out.status.success(),
            "vault init failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn index(&self) {
        let out = self.run(&["kg", "index"]);
        assert!(
            out.status.success(),
            "kg index failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

fn error_envelope(out: &Output) -> Value {
    serde_json::from_slice(&out.stderr).unwrap_or_else(|error| {
        panic!(
            "stderr was not JSON ({error}):\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn assert_code(out: &Output, expected: i32) {
    assert_eq!(
        out.status.code(),
        Some(expected),
        "expected exit {expected}; stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn assert_citation(value: &Value, prefix: &str) {
    let direct = value["data"]["citation"]
        .as_str()
        .is_some_and(|text| text.starts_with(prefix));
    let nested = value["data"]["citations"].as_array().is_some_and(|items| {
        items
            .iter()
            .any(|item| item.as_str().is_some_and(|text| text.starts_with(prefix)))
    });
    assert!(
        direct || nested,
        "no citation starting with {prefix} in {value:#}"
    );
}

#[test]
fn context_verbs_round_trip_with_json_envelopes_and_citations() {
    let sandbox = Sandbox::new();
    sandbox.init();
    sandbox.index();

    let remembered = sandbox.json(&[
        "context",
        "remember",
        "decision",
        "retries",
        "capped",
        "at",
        "3",
        "--name",
        "RetryPolicy",
        "--scope",
        "payments",
        "--confidence",
        "0.8",
    ]);
    assert_eq!(remembered["ok"], true);
    assert_eq!(remembered["command"], "context.remember");
    assert_eq!(remembered["data"]["kind"], "decision");
    assert_eq!(remembered["data"]["scope"], "payments");
    assert_eq!(remembered["data"]["name"], "RetryPolicy");
    assert_eq!(remembered["data"]["confidence"], 0.8);
    let observation_id = remembered["data"]["observation_id"].as_i64().unwrap();
    assert_eq!(
        remembered["data"]["citation"],
        format!("vault://observation/{observation_id}")
    );
    assert_citation(&remembered, "vault://observation/");

    let searched = sandbox.json(&[
        "context",
        "search",
        "RetryPolicy",
        "--scope",
        "vault",
        "--type",
        "decision",
        "--as-of",
        "2030-01-01",
    ]);
    assert_eq!(searched["ok"], true);
    assert_eq!(searched["command"], "context.search");
    assert_eq!(searched["data"]["scope"], "vault");
    let results = searched["data"]["results"].as_array().unwrap();
    assert!(!results.is_empty(), "{:#}", searched);
    let top = &results[0];
    assert_eq!(top["source"], "vault");
    assert_eq!(top["name"], "RetryPolicy");
    assert!(top["provenance"].is_object(), "{:#}", top);
    let citations = top["citations"].as_array().unwrap();
    assert!(citations.iter().any(|item| {
        item.as_str()
            .is_some_and(|text| text.starts_with("vault://entity/"))
    }));

    let explained = sandbox.json(&["context", "explain", "RetryPolicy"]);
    assert_eq!(explained["ok"], true);
    assert_eq!(explained["command"], "context.explain");
    assert_eq!(explained["data"]["kind"], "belief");
    assert_eq!(explained["data"]["found"], true);
    assert_eq!(explained["data"]["fact_count"], 1);
    assert_citation(&explained, "vault://entity/");
    assert!(
        !explained["data"]["provenance"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{:#}",
        explained
    );

    let packed = sandbox.json(&[
        "context", "pack", "retries", "--budget", "300", "--scope", "vault",
    ]);
    assert_eq!(packed["ok"], true);
    assert_eq!(packed["command"], "context.pack");
    assert_eq!(packed["data"]["budget_tokens"], 300);
    assert!(packed["data"]["used_tokens"].as_u64().unwrap() <= 300);
    assert!(!packed["data"]["items"].as_array().unwrap().is_empty());
    assert!(!packed["data"]["citations"].as_array().unwrap().is_empty());
    assert_eq!(packed["data"]["estimator"], "chars_div_4_plus_12_per_item");

    let stale = sandbox.json(&["context", "stale"]);
    assert_eq!(stale["ok"], true);
    assert_eq!(stale["command"], "context.stale");
    assert!(stale["data"]["stale"].is_array());
    assert!(
        stale["data"]["summary"]["entities_checked"]
            .as_u64()
            .unwrap()
            >= 1
    );
}

#[test]
fn context_search_finds_code_symbols_after_indexing() {
    let sandbox = Sandbox::new();
    sandbox.init();
    sandbox.index();

    let code = sandbox.json(&["context", "search", "retry", "--scope", "code"]);
    assert_eq!(code["ok"], true);
    assert_eq!(code["data"]["scope"], "code");
    let results = code["data"]["results"].as_array().unwrap();
    assert!(!results.is_empty(), "{:#}", code);
    assert!(results.iter().all(|item| item["source"] == "code"));
    let top = &results[0];
    assert_eq!(top["name"], "retry_attempts");
    assert!(
        top["citation"]
            .as_str()
            .is_some_and(|text| text.starts_with("code://src/retry.rs#L"))
    );

    let explained = sandbox.json(&["context", "explain", "retry_attempts"]);
    assert_eq!(explained["ok"], true);
    assert_eq!(explained["data"]["kind"], "symbol");
    assert_eq!(explained["data"]["found"], true);
    assert_citation(&explained, "code://src/retry.rs#L");
}

#[test]
fn context_stale_reports_missing_files_after_the_workspace_changes() {
    let sandbox = Sandbox::new();
    sandbox.init();
    sandbox.index();

    let remembered = sandbox.json(&[
        "context",
        "remember",
        "fact",
        "retry",
        "lives",
        "in",
        "src/retry.rs",
        "--name",
        "RetryFile",
    ]);
    assert_eq!(remembered["ok"], true);

    let clean = sandbox.json(&["context", "stale"]);
    assert_eq!(clean["data"]["count"], 0, "{:#}", clean);

    std::fs::remove_file(sandbox.root().join("src/retry.rs")).unwrap();
    let stale = sandbox.json(&["context", "stale"]);
    assert_eq!(stale["ok"], true);
    let rows = stale["data"]["stale"].as_array().unwrap();
    assert!(
        rows.iter().any(|row| {
            row["name"] == "RetryFile"
                && row["reason"] == "file_missing"
                && row["link"]["value"] == "src/retry.rs"
        }),
        "{:#}",
        stale
    );
    assert_eq!(stale["data"]["summary"]["stale_links"], 1);
}

#[test]
fn context_remember_validation_and_not_found_exit_codes() {
    let sandbox = Sandbox::new();
    sandbox.init();

    let bad_kind = sandbox.run(&["context", "remember", "rumor", "something"]);
    assert_code(&bad_kind, 2);
    let error = error_envelope(&bad_kind);
    assert_eq!(error["ok"], false);
    assert!(
        error["error"]
            .as_str()
            .unwrap_or_default()
            .contains("unknown context kind"),
        "{error:#}"
    );

    let bad_confidence = sandbox.run(&[
        "context",
        "remember",
        "fact",
        "something",
        "--confidence",
        "5",
    ]);
    assert_code(&bad_confidence, 2);
    assert_eq!(error_envelope(&bad_confidence)["ok"], false);

    let missing = sandbox.run(&["context", "explain", "does-not-exist"]);
    assert_code(&missing, 4);
    let error = error_envelope(&missing);
    assert_eq!(error["ok"], false);
    assert!(
        error["error"]
            .as_str()
            .unwrap_or_default()
            .contains("no belief named"),
        "{error:#}"
    );

    let bad_scope = sandbox.run(&["context", "search", "anything", "--scope", "nonsense"]);
    assert_code(&bad_scope, 2);
    assert_eq!(error_envelope(&bad_scope)["ok"], false);
}

/// The global `--root` may appear after the verb too, matching the rest of the
/// CLI surface; the same JSON envelope shape holds.
#[test]
fn context_search_accepts_root_after_the_verb() {
    let sandbox = Sandbox::new();
    sandbox.init();
    let root = sandbox.root();
    let root = root.to_string_lossy().to_string();
    let out = Command::new(binary())
        .args([
            "--trust-folder",
            "--json",
            "context",
            "remember",
            "fact",
            "the",
            "root",
            "is",
            "explicit",
            "--name",
            "RootMarker",
            "--root",
            &root,
        ])
        .env("MEMNOTH_HOME", sandbox.home())
        .output()
        .expect("spawn memnoth");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["command"], "context.remember");
}
