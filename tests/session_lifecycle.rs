//! Receipt tests for the session lifecycle core (HA-15): continue
//! picks the last turn, fork copies without mutating the original,
//! and a torn tail is skipped and counted.
//!
//! The module is included by path so this suite compiles and runs
//! standalone before the library wiring lands. Once the module is
//! exported from the library, this file can switch to
//! `use memnoth::session_lifecycle::…` without changing a test body.
//! Every test reads the receipt returned by `run`, because the
//! receipt is the contract a caller actually sees.

#[path = "../src/session_lifecycle.rs"]
mod session_lifecycle;

use serde_json::json;
use session_lifecycle::{SCHEMA, SessionFile, continue_from, fork, load_lenient, run};

#[test]
fn continue_picks_last_turn_and_missing_resume_is_refused() {
    let session = SessionFile {
        id: "payments".to_string(),
        turns: vec![
            "turn-1".to_string(),
            "turn-2".to_string(),
            "turn-3".to_string(),
        ],
    };
    assert_eq!(continue_from(&session), Some("turn-3".to_string()));
    assert_eq!(
        continue_from(&SessionFile {
            id: "empty".to_string(),
            turns: Vec::new(),
        }),
        None
    );

    let receipt = run(&json!({
        "action": "continue",
        "session": { "id": "payments", "turns": ["turn-1", "turn-2", "turn-3"] },
    }))
    .expect("continuing a supplied session must produce a receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("continue"));
    assert_eq!(receipt["id"], json!("payments"));
    assert_eq!(receipt["session_id"], json!("payments"));
    assert_eq!(receipt["turns"], json!(["turn-1", "turn-2", "turn-3"]));
    assert_eq!(receipt["count"], json!(3));
    assert_eq!(receipt["turn_count"], json!(3));
    assert_eq!(receipt["last_turn"], json!("turn-3"));
    assert_eq!(receipt["continue_from"], json!("turn-3"));

    // A resume of a session that was not supplied is refused by
    // name; it never fabricates an empty session to continue.
    let error = run(&json!({ "action": "resume", "name": "ghost" }))
        .expect_err("resuming a missing session must be refused");
    let message = format!("{error:#}");
    assert!(message.contains("ghost"), "{message}");
    assert!(message.contains("refused"), "{message}");
}

#[test]
fn fork_copies_turns_without_mutating_original() {
    let original = SessionFile {
        id: "main".to_string(),
        turns: vec!["turn-1".to_string(), "turn-2".to_string()],
    };
    let mut forked = fork(&original, "main-branch");
    assert_eq!(forked.id, "main-branch");
    assert_eq!(forked.turns, original.turns);

    // The copy is deep: turns appended to the fork never reach back
    // into the original, and the original keeps its own id.
    forked.turns.push("turn-3".to_string());
    assert_eq!(original.id, "main");
    assert_eq!(
        original.turns,
        vec!["turn-1".to_string(), "turn-2".to_string()]
    );

    let receipt = run(&json!({
        "action": "fork",
        "session": { "id": "main", "turns": ["turn-1", "turn-2"] },
        "new_id": "main-branch",
    }))
    .expect("forking a supplied session must produce a receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("fork"));
    assert_eq!(receipt["id"], json!("main-branch"));
    assert_eq!(receipt["session_id"], json!("main-branch"));
    assert_eq!(receipt["source_id"], json!("main"));
    assert_eq!(receipt["turns"], json!(["turn-1", "turn-2"]));
    assert_eq!(receipt["count"], json!(2));
    assert_eq!(receipt["last_turn"], json!("turn-2"));
    assert_eq!(receipt["continue_from"], json!("turn-2"));
}

#[test]
fn torn_tail_is_skipped_and_counted() {
    let lines = vec![
        "{\"turn\":\"turn-1\"}".to_string(),
        "{\"turn\":\"turn-2\"}".to_string(),
        "{\"turn\":\"turn-3\",\"content\":\"hel".to_string(),
    ];
    let (recovered, skipped) = load_lenient(&lines);
    assert_eq!(recovered, lines[..2]);
    assert_eq!(skipped, 1);

    let receipt = run(&json!({
        "action": "load_lenient",
        "lines": lines,
    }))
    .expect("a torn-tail load must produce a receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("load_lenient"));
    assert_eq!(
        receipt["turns"],
        json!(["{\"turn\":\"turn-1\"}", "{\"turn\":\"turn-2\"}"])
    );
    assert_eq!(receipt["count"], json!(2));
    assert_eq!(receipt["turn_count"], json!(2));
    assert_eq!(receipt["skipped"], json!(1));
    assert_eq!(receipt["torn_tail"], json!(true));
    assert_eq!(receipt["truncated_tail"], json!(true));

    // A clean file keeps every line and reports nothing skipped.
    let (recovered, skipped) = load_lenient(&[
        "{\"turn\":\"turn-1\"}".to_string(),
        "{\"turn\":\"turn-2\"}".to_string(),
    ]);
    assert_eq!(recovered.len(), 2);
    assert_eq!(skipped, 0);
}
