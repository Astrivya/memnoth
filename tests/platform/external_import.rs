//! A synthetic external export flows through the importer: default dry run,
//! chunk-only disposition, quarantined credential, forgotten entry skipped,
//! and an idempotent apply that creates review proposals only.
//!
//! The fixture is entirely invented (ids, text, timestamps). The exported
//! JSON shape in the wild is not assumed anywhere else in the suite; this
//! test pins the behaviour against one representative dashboard shape.
//!
//! The API door is exercised against a loopback endpoint bound by the test.
//! Its pages are synthetic data; no external network is touched and the
//! caller-supplied base URL is the only host either side ever sees.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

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

// ── API door, served by a local loopback endpoint ──────────────────────────

/// What the loopback endpoint answers. Both modes are fixed synthetic data.
#[derive(Clone, Copy)]
enum Serve {
    Pages,
    RateLimited,
}

struct Loopback {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Loopback {
    fn start(serve: Serve) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&requests);
        let stopped = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(mut stream) = stream else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let read = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..read]).into_owned();
                let request_line = request.lines().next().unwrap_or("").to_string();
                seen.lock().unwrap().push(request_line.clone());
                let response = match serve {
                    Serve::RateLimited => "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 3\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                    Serve::Pages => {
                        let (status, body) = route(&request_line);
                        format!(
                            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                    }
                };
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        Self {
            base: format!("http://{addr}"),
            requests,
            stop,
            thread: Some(thread),
        }
    }

    fn total_requests(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn hits(&self, needle: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.contains(needle))
            .count()
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Unblock a waiting accept(); the thread then sees the stop flag.
        let _ = TcpStream::connect(self.base.trim_start_matches("http://"));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn route(request_line: &str) -> (&'static str, String) {
    let target = request_line.split_whitespace().nth(1).unwrap_or("");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let body = match path {
        "/namespaces" => json!({
            "namespaces": [
                {"id": "ns-a", "namespace": "ns-a", "documentCount": 2, "memoryCount": 1}
            ]
        }),
        "/ns/ns-a/list/documents" if query.contains("cursor=doc2") => json!({
            "documents": [
                {"id": "doc-2", "title": "Second doc", "content": "Second synthetic document."}
            ],
            "pagination": {"nextCursor": null, "totalItems": 2}
        }),
        "/ns/ns-a/list/documents" => json!({
            "documents": [
                {"id": "doc-1", "title": "First doc", "content": "First synthetic document."}
            ],
            "pagination": {"nextCursor": "doc2", "totalItems": 2}
        }),
        "/ns/ns-a/list/memories" => json!({
            "memories": [{"id": "mem-1", "memory": "Synthetic API memory."}],
            "pagination": {"nextCursor": null}
        }),
        "/ns/ns-a/list/chunks" => json!({
            "chunks": [
                {"id": "chunk-1", "documentId": "doc-1", "position": 0, "text": "Synthetic API chunk."}
            ],
            "pagination": {"nextCursor": null}
        }),
        "/ns/ns-a/profile" => json!({
            "profile": {"static": [{"id": "agg-1", "memory": "Synthetic profile line."}], "dynamic": []}
        }),
        _ => json!({"error": "unrecognised path"}),
    };
    let status = if path.starts_with("/namespaces") || path.starts_with("/ns/ns-a/") {
        "200 OK"
    } else {
        "404 Not Found"
    };
    (status, body.to_string())
}

const BUDGET_ENV: [&str; 4] = [
    "MEMNOTH_IMPORT_MAX_PAGES",
    "MEMNOTH_IMPORT_MAX_ITEMS",
    "MEMNOTH_IMPORT_MAX_BYTES",
    "MEMNOTH_IMPORT_MAX_TIME_MS",
];

fn run_api(home: &Path, base: &str, action: &str, extra_env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(binary());
    cmd.arg("--json")
        .args([
            "import",
            "supermemory",
            action,
            "--api-base",
            base,
            "--external-namespace",
            "ns-a",
        ])
        .env("MEMNOTH_HOME", home)
        // The variable name is interoperability; the value is synthetic and
        // must never appear in the receipt or any log line.
        .env("SUPERMEMORY_API_KEY", "synthetic-key-value")
        .env_remove("MEMNOTH_VAULT")
        .env_remove("MEMNOTH_GRAPH");
    for name in BUDGET_ENV {
        cmd.env_remove(name);
    }
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    cmd.stdin(Stdio::null()).output().expect("run memnoth")
}

fn offered_ids(receipt: &Value) -> Vec<&str> {
    receipt["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["external_id"].as_str())
        .collect()
}

#[test]
fn api_door_reads_paged_data_and_receipt_reconciles() {
    let server = Loopback::start(Serve::Pages);
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");

    let out = run_api(&home, &server.base, "dry-run", &[]);
    let receipt = data(&out, "api dry-run");
    assert_eq!(receipt["action"], "dry-run");
    assert_eq!(receipt["transport"], "api");
    assert_eq!(receipt["api_base"], server.base.as_str());
    // 2 documents across 2 pages + 1 chunk + 1 memory + 1 profile line.
    assert_eq!(receipt["offered"], 5, "receipt: {receipt}");
    assert_eq!(receipt["reconciles"], true);
    assert_eq!(receipt["dispositions"]["source-record"], 2);
    assert_eq!(receipt["dispositions"]["chunk-only"], 1);
    assert_eq!(receipt["dispositions"]["proposal"], 2);
    let ids = offered_ids(&receipt);
    assert!(ids.contains(&"doc-2"), "page 2 was not read: {ids:?}");
    assert!(
        server.hits("cursor=doc2") >= 1,
        "the second page was not requested"
    );
    assert_eq!(
        receipt["pagination"]["ns-a/documents"]["reason"],
        "complete"
    );
    assert_eq!(receipt["pagination_reason"], "complete");
    assert!(!text_of(&out).contains("synthetic-key-value"));

    // Apply uses the same write gate as the file door: proposals, not beliefs.
    let out = run_api(&home, &server.base, "apply", &[]);
    let applied = data(&out, "api apply");
    assert_eq!(applied["action"], "apply");
    assert_eq!(applied["transport"], "api");
    let created = applied["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["proposal_created"] == true)
        .count();
    assert_eq!(
        created, 2,
        "only the memory and profile line become proposals"
    );
    assert!(!text_of(&out).contains("synthetic-key-value"));
}

#[test]
fn api_door_stops_at_the_page_limit_before_fetching_more() {
    let server = Loopback::start(Serve::Pages);
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");

    let out = run_api(
        &home,
        &server.base,
        "dry-run",
        &[("MEMNOTH_IMPORT_MAX_PAGES", "1")],
    );
    let receipt = data(&out, "api page-limited dry-run");
    assert_eq!(
        server.hits("cursor=doc2"),
        0,
        "a page past the limit must not be requested"
    );
    assert_eq!(
        receipt["pagination"]["ns-a/documents"]["reason"],
        "page-budget"
    );
    assert!(
        receipt["pagination_reason"]
            .as_str()
            .unwrap()
            .contains("page-budget")
    );
    assert!(!offered_ids(&receipt).contains(&"doc-2"));
    assert_eq!(receipt["offered"], 4, "receipt: {receipt}");
    assert_eq!(receipt["reconciles"], true);
}

#[test]
fn api_door_stops_at_the_deadline_without_a_request() {
    let server = Loopback::start(Serve::Pages);
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");

    let out = run_api(
        &home,
        &server.base,
        "dry-run",
        &[("MEMNOTH_IMPORT_MAX_TIME_MS", "0")],
    );
    let receipt = data(&out, "api deadline dry-run");
    assert_eq!(
        server.total_requests(),
        0,
        "a zero time budget sends no request"
    );
    assert_eq!(receipt["pagination_reason"], "time-budget");
    assert_eq!(receipt["offered"], 0);
    assert!(
        receipt["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .any(|line| line.contains("time-budget"))
    );
}

#[test]
fn api_door_maps_a_rate_limit_to_a_retry_without_retrying() {
    let server = Loopback::start(Serve::RateLimited);
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");

    let out = run_api(&home, &server.base, "dry-run", &[]);
    assert_eq!(
        out.status.code(),
        Some(7),
        "rate limited, not a network error"
    );
    let combined = text_of(&out);
    assert!(combined.contains("retry in 3s"), "{combined}");
    assert_eq!(
        server.total_requests(),
        1,
        "no automatic retry was attempted"
    );
    assert!(!combined.contains("synthetic-key-value"));
}
