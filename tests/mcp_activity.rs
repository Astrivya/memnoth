//! `mn mcp activity` — the shell door to the local MCP call ledger.
//!
//! TUI `/stats` shows the same numbers on a screen. This test pins the JSON
//! shape a script can rely on, including the client identity that answers
//! "which coding agent called memnoth?".

use std::process::Command;

#[test]
fn activity_json_reports_calls_and_calling_agents() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let lines = [
        format!(
            r#"{{"schema":2,"call_id":"a","client":"cursor","at_ms":{now},"tool":"mem_search","ok":true,"ms":4}}"#
        ),
        format!(
            r#"{{"schema":2,"call_id":"b","client":"codex","at_ms":{now},"tool":"kg_search","ok":false,"ms":9}}"#
        ),
    ];
    std::fs::write(home.join("mcp-activity.jsonl"), lines.join("\n")).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_memnoth"))
        .args([
            "--root",
            dir.path().to_str().unwrap(),
            "--trust-folder",
            "mcp",
            "activity",
            "--json",
        ])
        .env("MEMNOTH_HOME", &home)
        .output()
        .expect("run memnoth");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let envelope: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("activity output must be JSON");
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "mcp.activity");
    let data = &envelope["data"];
    assert_eq!(data["calls"], 2);
    assert_eq!(data["errors"], 1);
    let clients = data["top_clients"].as_array().expect("top_clients array");
    let names = clients
        .iter()
        .map(|row| row[0].as_str().unwrap_or_default())
        .collect::<Vec<_>>();
    assert!(names.contains(&"cursor"), "{names:?}");
    assert!(names.contains(&"codex"), "{names:?}");
}
