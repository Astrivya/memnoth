//! Receipt tests for the graph time machine (F17).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `graph_time_machine` is exported from the library,
//! this file can switch to `use memnoth::graph_time_machine::…` without
//! changing a test body. Every test reads the receipt returned by `run`,
//! because the receipt is the contract a caller actually sees.

#[path = "../src/graph_time_machine.rs"]
mod graph_time_machine;

use graph_time_machine::{SCHEMA, Snapshot, query, run};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn snapshot(at_ms: u64, entries: &[(&str, &str)]) -> Snapshot {
    Snapshot {
        at_ms,
        state: entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect(),
    }
}

fn args(at_ms: u64) -> Value {
    json!({
        "at_ms": at_ms,
        "snapshots": [
            {"at_ms": 1000, "state": {"node:a": "present", "node:b": "linked"}},
            {"at_ms": 2000, "state": {"node:a": "renamed"}},
            {"at_ms": 3000, "state": {"node:c": "added"}},
        ],
    })
}

fn snapshots() -> Vec<Snapshot> {
    vec![
        snapshot(1000, &[("node:a", "present"), ("node:b", "linked")]),
        snapshot(2000, &[("node:a", "renamed")]),
        snapshot(3000, &[("node:c", "added")]),
    ]
}

/// As-of exact: a request landing exactly on a snapshot returns that snapshot.
#[test]
fn as_of_exact_returns_that_snapshot() {
    let found = query(&snapshots(), 2000).expect("exact timestamp must resolve");
    assert_eq!(found.at_ms, 2000);
    assert_eq!(
        found.state,
        BTreeMap::from([("node:a".to_string(), "renamed".to_string())])
    );

    let receipt = run(&args(2000)).expect("exact query must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["found"], json!(true));
    assert_eq!(receipt["at_ms"], json!(2000));
    assert_eq!(receipt["snapshot_at_ms"], json!(2000));
    assert_eq!(receipt["state"], json!({"node:a": "renamed"}));
}

/// Before-first: a request earlier than every snapshot has no as-of state.
#[test]
fn before_first_returns_none() {
    assert_eq!(query(&snapshots(), 999), None);

    let receipt = run(&args(999)).expect("before-first query must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["found"], json!(false));
    assert_eq!(receipt["at_ms"], json!(999));
    assert_eq!(receipt["snapshot_at_ms"], Value::Null);
    assert_eq!(receipt["state"], json!({}));
}

/// Between snapshots: a request in a gap returns the earlier snapshot, never
/// the next one.
#[test]
fn between_snapshots_picks_earlier() {
    let found = query(&snapshots(), 2500).expect("gap query must resolve to earlier snapshot");
    assert_eq!(found.at_ms, 2000);
    assert_eq!(
        found.state,
        BTreeMap::from([("node:a".to_string(), "renamed".to_string())])
    );

    let receipt = run(&args(2500)).expect("gap query must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["found"], json!(true));
    assert_eq!(receipt["at_ms"], json!(2500));
    assert_eq!(receipt["snapshot_at_ms"], json!(2000));
    assert_eq!(receipt["state"], json!({"node:a": "renamed"}));
}
