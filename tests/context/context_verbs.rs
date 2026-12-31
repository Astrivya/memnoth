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

fn git(cwd: &std::path::Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write(path: &std::path::Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

#[test]
fn handoff_packet_is_deterministic_cited_budgeted_and_redacted() {
    let sandbox = Sandbox::new();
    sandbox.init();
    sandbox.index();
    let remembered = sandbox.json(&[
        "context",
        "remember",
        "decision",
        "Retries",
        "are",
        "capped",
        "at",
        "3",
        "API_KEY=sk-live-secretvalue1234",
        "--name",
        "RetryPolicy",
        "--scope",
        "payments",
        "--confidence",
        "0.8",
    ]);
    assert_eq!(remembered["ok"], true);

    // Goal/plan, session and checkpoint state the packet should pick up.
    write(
        &sandbox.home().join("goals/main.json"),
        r#"{"goal":{"condition":"retry tests pass","set_ms":100,"done":false},"plan":{"task":"retry work","steps":["write test","fix code"],"created_ms":90}}"#,
    );
    write(
        &sandbox.home().join("sessions/main.jsonl"),
        "{\"version\":7,\"id\":\"main\",\"model\":\"test-model\",\"created_ms\":50}\n{\"role\":\"user\",\"content\":\"decision: retries capped at 3\",\"at_ms\":60}\n",
    );
    write(
        &sandbox.home().join("checkpoints/main/0001.json"),
        r#"{"seq":1,"name":"before-fix","created_ms":70,"messages":2,"snapshot":"x","git_head":null}"#,
    );

    let first = sandbox.json(&["handoff", "retries", "capped", "--budget", "600"]);
    assert_eq!(first["ok"], true);
    assert_eq!(first["command"], "handoff");
    assert_eq!(first["data"]["tool"], "context_handoff");
    assert_eq!(first["data"]["schema"], "mn-handoff-packet/1");
    assert_eq!(
        first["data"]["sections"]["goal"]["condition"],
        "retry tests pass"
    );
    assert_eq!(first["data"]["sections"]["plan"]["steps"][1], "fix code");
    assert_eq!(first["data"]["sections"]["session"]["name"], "main");
    assert_eq!(
        first["data"]["sections"]["session"]["checkpoint"]["name"],
        "before-fix"
    );
    assert!(first["data"]["used_tokens"].as_u64().unwrap() <= 600);
    assert!(
        !first["data"]["context"]["items"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{:#}",
        first
    );
    let markdown = first["data"]["markdown"].as_str().unwrap();
    for heading in [
        "## Active goal",
        "## Active plan",
        "## Session",
        "## Cited context",
        "## Open questions / verify next",
    ] {
        assert!(markdown.contains(heading), "missing {heading}:\n{markdown}");
    }
    assert!(markdown.contains("vault://entity/"), "{markdown}");
    assert!(
        !markdown.contains("secretvalue1234"),
        "secret leaked: {markdown}"
    );
    assert!(
        !first.to_string().contains("secretvalue1234"),
        "secret leaked into envelope: {first:#}"
    );

    let second = sandbox.json(&["handoff", "retries", "capped", "--budget", "600"]);
    assert_eq!(first["data"]["markdown"], second["data"]["markdown"]);
    assert_eq!(first["data"]["citations"], second["data"]["citations"]);

    let output = sandbox.root().join("out/handoff.md");
    let output_arg = output.to_string_lossy().to_string();
    let written = sandbox.json(&[
        "handoff",
        "retries",
        "capped",
        "--budget",
        "600",
        "--output",
        &output_arg,
    ]);
    assert_eq!(written["ok"], true);
    assert_eq!(
        written["data"]["output_path"],
        output.to_string_lossy().replace('\\', "/")
    );
    let on_disk = std::fs::read_to_string(&output).unwrap();
    assert_eq!(on_disk, first["data"]["markdown"].as_str().unwrap());
    assert!(written["data"]["output_bytes"].as_u64().unwrap() > 0);
    assert!(!on_disk.contains("secretvalue1234"));

    let tiny = sandbox.json(&["handoff", "retries", "capped", "--budget", "64"]);
    assert!(
        tiny["data"]["used_tokens"].as_u64().unwrap() <= 64,
        "{:#}",
        tiny
    );

    let bad_budget = sandbox.run(&["handoff", "retries", "--budget", "not-a-number"]);
    assert_code(&bad_budget, 2);
    assert!(
        String::from_utf8_lossy(&bad_budget.stderr).contains("--budget"),
        "{}",
        String::from_utf8_lossy(&bad_budget.stderr)
    );
}

#[test]
fn context_timeline_reports_revisions_changes_and_forgetting() {
    let sandbox = Sandbox::new();
    sandbox.init();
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
        "0.5",
    ]);
    assert_eq!(remembered["ok"], true);
    let entity_id = remembered["data"]["entity_id"].as_i64().unwrap();

    let corrected = sandbox.json(&[
        "vault",
        "correct",
        "RetryPolicy",
        "--summary",
        "retries capped at 5",
        "--confidence",
        "0.9",
        "--reason",
        "load test showed the cap was too low",
    ]);
    assert_eq!(corrected["ok"], true);

    let timeline = sandbox.json(&["context", "timeline", "RetryPolicy"]);
    assert_eq!(timeline["ok"], true);
    assert_eq!(timeline["command"], "context.timeline");
    assert_eq!(timeline["data"]["current"]["status"], "current");
    let entries = timeline["data"]["entries"].as_array().unwrap();
    assert!(entries.len() >= 2, "{:#}", timeline);
    assert!(
        entries.iter().any(|entry| {
            entry["kind"] == "revision"
                && entry["changes"].as_object().is_some_and(|changes| {
                    changes.contains_key("summary") || changes.contains_key("confidence")
                })
        }),
        "{:#}",
        timeline
    );
    assert!(
        entries.iter().any(|entry| {
            entry["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("load test"))
        }),
        "{:#}",
        timeline
    );
    assert!(
        entries.iter().any(|entry| {
            entry["actors"]
                .as_array()
                .is_some_and(|actors| !actors.is_empty())
        }),
        "{:#}",
        timeline
    );

    let by_id = sandbox.json(&["context", "timeline", &entity_id.to_string()]);
    assert_eq!(by_id["ok"], true);
    let by_citation = sandbox.json(&[
        "context",
        "timeline",
        &format!("vault://entity/{entity_id}"),
    ]);
    assert_eq!(by_citation["ok"], true);

    let limited = sandbox.json(&["context", "timeline", "RetryPolicy", "--limit", "1"]);
    assert_eq!(limited["data"]["count"], 1);
    assert_eq!(limited["data"]["truncated"], true);
    assert!(
        limited["data"]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note
                .as_str()
                .unwrap_or("")
                .contains("showing the most recent 1")),
        "{:#}",
        limited
    );

    let other = sandbox.json(&[
        "context",
        "remember",
        "fact",
        "OldBelief",
        "cached",
        "value",
        "--name",
        "OldBelief",
    ]);
    assert_eq!(other["ok"], true);
    let forgotten = sandbox.json(&[
        "vault",
        "forget",
        "OldBelief",
        "--reason",
        "superseded by the new cache",
        "--apply",
    ]);
    assert_eq!(forgotten["ok"], true);
    let forgot_timeline = sandbox.json(&["context", "timeline", "OldBelief"]);
    assert_eq!(forgot_timeline["data"]["current"]["status"], "forgotten");
    assert!(
        forgot_timeline["data"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| {
                entry["kind"] == "event"
                    && entry["action"].as_str().unwrap_or("").contains("revoked")
            }),
        "{:#}",
        forgot_timeline
    );

    let missing = sandbox.run(&["context", "timeline", "NoSuchEntity"]);
    assert_code(&missing, 4);
    assert_eq!(error_envelope(&missing)["ok"], false);
}

#[test]
fn context_diff_summarizes_git_code_and_vault_changes() {
    let sandbox = Sandbox::new();
    sandbox.init();
    git(sandbox.root().as_path(), &["init", "-q"]);
    git(
        sandbox.root().as_path(),
        &["config", "user.email", "test@example.com"],
    );
    git(
        sandbox.root().as_path(),
        &["config", "user.name", "Test User"],
    );
    write(
        &sandbox.root().join("src/retry.rs"),
        "pub fn helper() -> u32 {\n    3\n}\n",
    );
    git(sandbox.root().as_path(), &["add", "."]);
    git(
        sandbox.root().as_path(),
        &["commit", "-q", "-m", "baseline"],
    );

    write(
        &sandbox.root().join("src/retry.rs"),
        "pub fn helper() -> u32 {\n    3\n}\n\npub fn retry_attempts() -> u32 {\n    helper()\n}\n",
    );
    write(
        &sandbox.root().join("src/extra.rs"),
        "pub fn extra_symbol() -> u32 {\n    1\n}\n",
    );
    sandbox.index();

    let remembered = sandbox.json(&[
        "context",
        "remember",
        "fact",
        "RetryPolicy",
        "caps",
        "retries",
        "at",
        "3",
        "--name",
        "RetryPolicy",
    ]);
    assert_eq!(remembered["ok"], true);
    let old = sandbox.json(&[
        "context",
        "remember",
        "fact",
        "OldBelief",
        "uses",
        "old",
        "path",
        "--name",
        "OldBelief",
    ]);
    assert_eq!(old["ok"], true);
    let forgotten = sandbox.json(&[
        "vault",
        "forget",
        "OldBelief",
        "--reason",
        "no longer true",
        "--apply",
    ]);
    assert_eq!(forgotten["ok"], true);

    let diff = sandbox.json(&["context", "diff", "--base", "HEAD"]);
    assert_eq!(diff["ok"], true);
    assert_eq!(diff["command"], "context.diff");
    assert_eq!(diff["data"]["mode"], "git");
    assert_eq!(diff["data"]["base"], "HEAD");
    assert_eq!(diff["data"]["git"]["available"], true);
    let files = diff["data"]["changed_files"].as_array().unwrap();
    assert!(
        files
            .iter()
            .any(|file| { file["path"] == "src/retry.rs" && file["status"] == "modified" }),
        "{:#}",
        diff
    );
    assert!(
        files
            .iter()
            .any(|file| { file["path"] == "src/extra.rs" && file["status"] == "untracked" }),
        "{:#}",
        diff
    );
    assert_eq!(diff["data"]["code"]["graph_available"], true);
    let symbols = diff["data"]["code"]["symbols"].as_array().unwrap();
    assert!(
        symbols.iter().any(|symbol| {
            symbol["name"] == "retry_attempts"
                && symbol["citation"]
                    .as_str()
                    .is_some_and(|citation| citation.starts_with("code://src/retry.rs#L"))
        }),
        "{:#}",
        diff
    );
    let calls = diff["data"]["code"]["call_edges"].as_array().unwrap();
    assert!(
        calls
            .iter()
            .any(|edge| { edge["caller"] == "retry_attempts" && edge["callee"] == "helper" }),
        "{:#}",
        diff
    );
    assert_eq!(diff["data"]["vault"]["available"], true);
    assert!(
        diff["data"]["vault"]["added"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| {
                row["content"]
                    .as_str()
                    .is_some_and(|content| content.contains("RetryPolicy"))
            }),
        "{:#}",
        diff
    );
    assert!(
        diff["data"]["vault"]["forgotten"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| { row["entity"] == "OldBelief" }),
        "{:#}",
        diff
    );
    assert!(
        diff["data"]["citations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|citation| {
                citation
                    .as_str()
                    .is_some_and(|text| text.starts_with("code://"))
            })
    );
    assert!(
        diff["data"]["citations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|citation| {
                citation
                    .as_str()
                    .is_some_and(|text| text.starts_with("vault://"))
            })
    );

    let again = sandbox.json(&["context", "diff", "--base", "HEAD"]);
    assert_eq!(
        diff["data"]["changed_files"],
        again["data"]["changed_files"]
    );
    assert_eq!(
        diff["data"]["code"]["symbols"],
        again["data"]["code"]["symbols"]
    );
    assert_eq!(
        diff["data"]["vault"]["added"],
        again["data"]["vault"]["added"]
    );
    assert_eq!(
        diff["data"]["vault"]["forgotten"],
        again["data"]["vault"]["forgotten"]
    );

    let bad_ref = sandbox.run(&["context", "diff", "--base", "no-such-ref"]);
    assert_code(&bad_ref, 2);
    assert_eq!(error_envelope(&bad_ref)["ok"], false);
}

#[test]
fn context_diff_since_ms_works_without_git_and_reports_gracefully() {
    let sandbox = Sandbox::new();
    sandbox.init();
    let remembered = sandbox.json(&[
        "context",
        "remember",
        "fact",
        "retry",
        "retries",
        "are",
        "capped",
        "--name",
        "RetryPolicy",
    ]);
    assert_eq!(remembered["ok"], true);

    let diff = sandbox.json(&["context", "diff", "--since-ms", "0"]);
    assert_eq!(diff["ok"], true);
    assert_eq!(diff["data"]["mode"], "since_ms");
    assert_eq!(diff["data"]["since_source"], "explicit");
    assert_eq!(diff["data"]["git"]["available"], false);
    assert!(
        diff["data"]["changed_files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| { file["path"] == "src/retry.rs" }),
        "{:#}",
        diff
    );
    assert!(
        diff["data"]["vault"]["added"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| {
                row["content"]
                    .as_str()
                    .is_some_and(|content| content.contains("retry"))
            }),
        "{:#}",
        diff
    );

    let no_git = sandbox.run(&["context", "diff"]);
    assert_code(&no_git, 2);
    let error = error_envelope(&no_git);
    assert_eq!(error["ok"], false);
    assert!(
        error["error"]
            .as_str()
            .unwrap_or_default()
            .contains("cannot determine what changed"),
        "{error:#}"
    );

    let bad_since = sandbox.run(&["context", "diff", "--since-ms", "nope"]);
    assert_code(&bad_since, 2);
}

#[test]
fn context_distill_is_dry_run_by_default_and_applies_only_when_asked() {
    let sandbox = Sandbox::new();
    sandbox.init();
    write(
        &sandbox.home().join("sessions/main.jsonl"),
        concat!(
            "{\"version\":7,\"id\":\"main\",\"model\":\"test-model\",\"created_ms\":100}\n",
            "{\"role\":\"user\",\"content\":\"decision: cache TTL is 10 minutes API_KEY=sk-live-secretvalue1234\",\"at_ms\":101}\n",
            "{\"role\":\"assistant\",\"content\":\"lesson: always redact tokens before handoff\",\"at_ms\":102}\n",
            "{\"role\":\"user\",\"content\":\"gotcha: the cache is warm after restart\",\"at_ms\":103}\n",
            "{\"role\":\"tool\",\"content\":\"cargo test result: ok\",\"at_ms\":104}\n",
            "{\"role\":\"user\",\"content\":\"fact: checkout uses the new cache\",\"at_ms\":105}\n",
            "{\"role\":\"assistant\",\"content\":\"decision: extra one\",\"at_ms\":106}\n",
            "{\"role\":\"assistant\",\"content\":\"decision: extra two\",\"at_ms\":107}\n",
            "{\"role\":\"assistant\",\"content\":\"decision: extra three\",\"at_ms\":108}\n"
        ),
    );

    let dry = sandbox.json(&["context", "distill", "--session", "main"]);
    assert_eq!(dry["ok"], true);
    assert_eq!(dry["command"], "context.distill");
    assert_eq!(dry["data"]["dry_run"], true);
    assert_eq!(dry["data"]["applied"], false);
    assert_eq!(dry["data"]["applied_count"], 0);
    assert_eq!(dry["data"]["session"], "main");
    assert_eq!(dry["data"]["session_found"], true);
    let proposals = dry["data"]["proposals"].as_array().unwrap();
    assert!(!proposals.is_empty());
    assert!(
        proposals.len() <= 5,
        "proposals must be capped at 5: {proposals:#?}"
    );
    assert!(proposals.iter().any(|p| p["kind"] == "decision"));
    assert!(proposals.iter().any(|p| p["kind"] == "lesson"));
    assert!(proposals.iter().any(|p| p["kind"] == "gotcha"));
    assert!(
        proposals.iter().all(|p| {
            p["citations"].as_array().is_some_and(|citations| {
                !citations.is_empty()
                    && citations.iter().all(|citation| {
                        citation
                            .as_str()
                            .is_some_and(|text| text.starts_with("session://main#"))
                    })
            })
        }),
        "{:#}",
        dry
    );
    assert!(
        !dry.to_string().contains("secretvalue1234"),
        "secret leaked: {dry:#}"
    );
    assert!(dry["data"]["notes"].as_array().is_some_and(|notes| {
        notes
            .iter()
            .any(|note| note.as_str().unwrap_or("").contains("transcript subset"))
    }));

    // Dry run wrote nothing to the vault.
    let before = sandbox.json(&[
        "context",
        "search",
        "cache TTL is 10 minutes",
        "--scope",
        "vault",
    ]);
    assert_eq!(before["data"]["count"], 0, "{:#}", before);

    let applied = sandbox.json(&["context", "distill", "--session", "main", "--apply"]);
    assert_eq!(applied["ok"], true);
    assert_eq!(applied["data"]["dry_run"], false);
    assert_eq!(applied["data"]["applied"], true);
    let applied_count = applied["data"]["applied_count"].as_u64().unwrap();
    assert!(applied_count >= 2, "{:#}", applied);
    assert!(
        applied["data"]["proposals"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| {
                p["applied"] == true
                    && p["observation_id"].is_i64()
                    && p["citation"]
                        .as_str()
                        .is_some_and(|citation| citation.starts_with("vault://observation/"))
            }),
        "{:#}",
        applied
    );

    let after = sandbox.json(&[
        "context",
        "search",
        "cache TTL is 10 minutes",
        "--scope",
        "vault",
    ]);
    assert!(
        !after["data"]["results"].as_array().unwrap().is_empty(),
        "{:#}",
        after
    );

    let missing = sandbox.run(&["context", "distill", "--session", "does-not-exist"]);
    assert_code(&missing, 4);
    assert_eq!(error_envelope(&missing)["ok"], false);

    let traversal = sandbox.run(&["context", "distill", "--session", "../evil"]);
    assert_code(&traversal, 2);
}

#[test]
fn context_distill_without_a_session_returns_an_empty_dry_run() {
    let sandbox = Sandbox::new();
    sandbox.init();
    let out = sandbox.json(&["context", "distill"]);
    assert_eq!(out["ok"], true);
    assert_eq!(out["data"]["session_found"], false);
    assert_eq!(out["data"]["count"], 0);
    assert!(out["data"]["session"].is_null());
    assert!(out["data"]["notes"].as_array().is_some_and(|notes| {
        notes.iter().any(|note| {
            note.as_str()
                .unwrap_or("")
                .contains("no session transcript")
        })
    }));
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
