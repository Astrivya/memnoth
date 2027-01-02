//! End-to-end checks that the vault really persists beliefs and facts, and
//! that session/brief counters stay honest across real CLI invocations.

use std::process::Command;

use serde_json::Value;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_memnoth")
}

fn run(args: &[&str], home: &std::path::Path) -> std::process::Output {
    let mut full = Vec::new();
    if !args.contains(&"--trust-folder") {
        full.push("--trust-folder");
    }
    full.extend_from_slice(args);
    Command::new(binary())
        .args(full)
        .env("MEMNOTH_HOME", home)
        .env_remove("MEMNOTH_VAULT")
        .output()
        .expect("run memnoth")
}

fn ok(args: &[&str], home: &std::path::Path) -> String {
    let out = run(args, home);
    assert!(
        out.status.success(),
        "command failed: {}\nstdout: {}\nstderr: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn json(args: &[&str], home: &std::path::Path) -> Value {
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    serde_json::from_str(&ok(&full, home)).expect("JSON envelope")
}

#[test]
fn remember_persists_a_fact_across_sqlite_and_every_read_surface() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    ok(&["vault", "init"], &home);
    ok(
        &["vault", "remember", "Deploy", "uses blue-green releases"],
        &home,
    );

    let conn = rusqlite::Connection::open(home.join("vault.db")).unwrap();
    let entities: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM entities WHERE name = 'Deploy'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(entities, 1, "the entity was not stored");
    let (content, recorded_at, valid_from): (String, i64, i64) = conn
        .query_row(
            "SELECT content, recorded_at, valid_from FROM observations WHERE content = 'uses blue-green releases'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(content, "uses blue-green releases");
    assert!(recorded_at > 0 && valid_from > 0, "temporal fields missing");
    let observations: i64 = conn
        .query_row("SELECT COUNT(*) FROM observations", [], |r| r.get(0))
        .unwrap();
    assert!(observations > 0, "the fact row was not persisted");
    drop(conn);

    let recall = json(&["vault", "recall", "Deploy"], &home);
    assert!(
        recall.to_string().contains("uses blue-green releases"),
        "recall: {recall}"
    );
    let asof = json(&["vault", "asof", "--name", "Deploy"], &home);
    assert!(
        asof["data"]["facts"]
            .to_string()
            .contains("uses blue-green releases"),
        "asof facts: {}",
        asof["data"]["facts"]
    );
    let history = json(&["vault", "history", "Deploy"], &home);
    assert!(
        history.to_string().contains("uses blue-green releases"),
        "history: {history}"
    );
    let why = json(&["why", "Deploy"], &home);
    assert!(
        why.to_string().contains("uses blue-green releases"),
        "why without a graph must still read the vault: {why}"
    );
}

#[test]
fn undo_twice_stays_on_the_original_session() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    ok(
        &["--trust-folder", "session", "start", "--name", "demo"],
        &home,
    );
    for name in ["one", "two", "three"] {
        ok(&["--trust-folder", "checkpoint", "--name", name], &home);
    }
    let first = ok(&["--trust-folder", "undo"], &home);
    assert!(first.contains("checkpoint 3"), "first undo: {first}");
    let second = ok(&["--trust-folder", "undo"], &home);
    assert!(
        second.contains("checkpoint 2") && !second.contains("no checkpoints for demo-rewind"),
        "second undo: {second}"
    );
}

#[test]
fn brief_counts_every_qualifying_session() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    for i in 0..51 {
        let name = format!("s{i:02}");
        ok(&["session", "start", "--name", &name], &home);
    }
    let brief = ok(&["brief"], &home);
    assert!(
        brief.contains("51 sessions"),
        "brief should report all 51 qualifying sessions: {brief}"
    );
}
