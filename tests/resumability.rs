//! Receipt tests for notifications resumability (MC-27).
//!
//! The module is included by path so this suite compiles and runs
//! standalone before the library wiring lands. Once the module is
//! exported from the library, this file can switch to
//! `use memnoth::resumability::…` without changing a test body. Every
//! test reads the receipt returned by `run`, because the receipt is
//! the contract a caller actually sees.

#[path = "../src/resumability.rs"]
mod resumability;

use resumability::{Event, LIST_CHANGED_NOTIFICATION, SCHEMA, replay, run};
use serde_json::{Value, json};

fn event(seq: u64, kind: &str) -> Event {
    Event::new(seq, kind)
}

/// Replay after a cursor returns exactly the events the client has not
/// seen, in sequence order: events at or below the cursor are excluded,
/// an out-of-order log is sorted, and a duplicate sequence is kept
/// once, with the first kind supplied for it.
#[test]
fn replay_after_cursor_exact() {
    let receipt = run(&json!({
        "events": [
            { "seq": 3, "kind": "third" },
            { "seq": 1, "kind": "first" },
            { "seq": 2, "kind": "second" },
            { "seq": 3, "kind": "third-duplicate" },
            { "seq": 5, "kind": "fifth" },
            { "seq": 4, "kind": "fourth" },
        ],
        "after_seq": 2,
        "cap": 10,
        "list_changed_subscribed": true,
        "listening": true,
    }))
    .expect("replay after a cursor must produce a receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(
        receipt["events"],
        json!([
            { "seq": 3, "kind": "third" },
            { "seq": 4, "kind": "fourth" },
            { "seq": 5, "kind": "fifth" },
        ])
    );
    assert_eq!(receipt["count"], json!(3));
    assert_eq!(receipt["after_seq"], json!(2));
    assert_eq!(receipt["next_cursor"], json!(5));
    assert_eq!(receipt["stale"], json!(false));
    assert_eq!(receipt["has_more"], json!(false));
    assert_eq!(receipt["remaining"], json!(0));
    assert_eq!(receipt["list_changed_subscribed"], json!(true));
    assert_eq!(receipt["listening"], json!(true));

    // The pure entry point agrees on a typed log, duplicates included.
    let direct = replay(
        &[
            event(3, "third"),
            event(1, "first"),
            event(2, "second"),
            event(3, "third-duplicate"),
            event(5, "fifth"),
            event(4, "fourth"),
        ],
        2,
        10,
    );
    assert_eq!(direct["events"], receipt["events"]);
    assert_eq!(direct["next_cursor"], json!(5));
    assert_eq!(direct["stale"], json!(false));
}

/// A cap smaller than the eligible log truncates the page and flags it
/// stale, so the caller resumes from `next_cursor` instead of believing
/// it is caught up. A duplicate sequence does not inflate the count
/// still owed.
#[test]
fn cap_truncates_and_flags_stale() {
    let receipt = run(&json!({
        "events": [
            { "seq": 11, "kind": "k11" },
            { "seq": 12, "kind": "k12" },
            { "seq": 12, "kind": "k12-duplicate" },
            { "seq": 13, "kind": "k13" },
        ],
        "after_seq": 10,
        "cap": 2,
        "list_changed_subscribed": true,
        "listening": false,
    }))
    .expect("a truncated replay must still produce a receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(
        receipt["events"],
        json!([
            { "seq": 11, "kind": "k11" },
            { "seq": 12, "kind": "k12" },
        ])
    );
    assert_eq!(receipt["count"], json!(2));
    assert_eq!(receipt["cap"], json!(2));
    assert_eq!(receipt["stale"], json!(true));
    assert_eq!(receipt["has_more"], json!(true));
    assert_eq!(receipt["remaining"], json!(1));
    assert_eq!(receipt["next_cursor"], json!(12));
    assert_eq!(receipt["list_changed_subscribed"], json!(true));
    assert_eq!(receipt["listening"], json!(false));

    // Resuming from the truncated page's cursor yields the rest.
    let resumed: Value = run(&json!({
        "events": [
            { "seq": 11, "kind": "k11" },
            { "seq": 12, "kind": "k12" },
            { "seq": 13, "kind": "k13" },
        ],
        "after_seq": receipt["next_cursor"],
        "cap": 2,
    }))
    .expect("resuming from next_cursor must produce a receipt");
    assert_eq!(resumed["events"], json!([{ "seq": 13, "kind": "k13" }]));
    assert_eq!(resumed["stale"], json!(false));
    assert_eq!(resumed["next_cursor"], json!(13));
}

/// An empty log is reported honestly: no events, nothing stale, the
/// cursor unchanged, and no subscription or listening state claimed
/// beyond what the caller supplied.
#[test]
fn empty_honest() {
    let receipt = run(&json!({
        "events": [],
        "after_seq": 42,
        "cap": 10,
        "list_changed_subscribed": false,
        "listening": false,
    }))
    .expect("an empty log must produce a receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["events"], json!([]));
    assert_eq!(receipt["count"], json!(0));
    assert_eq!(receipt["after_seq"], json!(42));
    assert_eq!(receipt["next_cursor"], json!(42));
    assert_eq!(receipt["stale"], json!(false));
    assert_eq!(receipt["has_more"], json!(false));
    assert_eq!(receipt["remaining"], json!(0));
    assert_eq!(
        receipt["list_changed_notification"],
        json!(LIST_CHANGED_NOTIFICATION)
    );
    assert_eq!(receipt["list_changed_subscribed"], json!(false));
    assert_eq!(receipt["listening"], json!(false));

    // The pure entry point is equally explicit about an empty log.
    let direct = replay(&[], 42, 10);
    assert_eq!(direct["events"], json!([]));
    assert_eq!(direct["count"], json!(0));
    assert_eq!(direct["next_cursor"], json!(42));
    assert_eq!(direct["stale"], json!(false));
}
