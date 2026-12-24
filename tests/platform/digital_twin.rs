//! F83 — receipt tests for the codebase digital twin (missed-event detection).
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test tests/digital_twin.rs` as well as under `cargo test`; no
//! existing crate file is modified by this suite. Every test reads the receipt
//! returned by `run`, because the receipt is the contract a caller sees.

#[allow(dead_code)]
#[path = "../../src/features/digital_twin.rs"]
mod digital_twin;

use digital_twin::{Event, Value, detect, field, run};

fn field_num(receipt: &Value, key: &str) -> u64 {
    match field(receipt, key) {
        Some(Value::Num(number)) => *number,
        other => panic!("receipt field {key} is not a number: {other:?}"),
    }
}

fn field_str<'a>(receipt: &'a Value, key: &str) -> &'a str {
    match field(receipt, key) {
        Some(Value::Str(value)) => value,
        other => panic!("receipt field {key} is not a string: {other:?}"),
    }
}

fn field_arr(receipt: &Value, key: &str) -> Vec<Value> {
    match field(receipt, key) {
        Some(Value::Arr(items)) => items.clone(),
        other => panic!("receipt field {key} is not an array: {other:?}"),
    }
}

fn event_value(event: &Event) -> Value {
    Value::Obj(vec![
        ("at_ms".to_owned(), Value::Num(event.at_ms)),
        ("kind".to_owned(), Value::Str(event.kind.clone())),
        ("detail".to_owned(), Value::Str(event.detail.clone())),
    ])
}

fn args(expected: &[Event], observed: &[Event]) -> Value {
    Value::Obj(vec![
        (
            "expected".to_owned(),
            Value::Arr(expected.iter().map(event_value).collect()),
        ),
        (
            "observed".to_owned(),
            Value::Arr(observed.iter().map(event_value).collect()),
        ),
    ])
}

/// Equal streams miss nothing: every expected event is matched by identity
/// regardless of position, so the receipt reports zero missed events, zero
/// divergence and zero lag.
#[test]
fn no_missed_events_when_streams_are_equal() {
    let expected = vec![
        Event::new(100, "edit", "src/a.rs"),
        Event::new(200, "test", "cargo test"),
        Event::new(300, "commit", "fix a.rs"),
    ];
    // Same events, reversed order: matching is by (at_ms, kind), not position.
    let observed: Vec<Event> = expected.iter().rev().cloned().collect();

    let receipt = run(&args(&expected, &observed)).expect("equal streams must produce a receipt");

    assert_eq!(field_str(&receipt, "kind"), "digital_twin");
    assert_eq!(field_str(&receipt, "status"), "in_sync");
    assert_eq!(field_num(&receipt, "expected_n"), 3);
    assert_eq!(field_num(&receipt, "observed_n"), 3);
    assert_eq!(field_num(&receipt, "matched_n"), 3);
    assert_eq!(field_num(&receipt, "missed_n"), 0);
    assert_eq!(field_num(&receipt, "unexpected_n"), 0);
    assert_eq!(field_num(&receipt, "divergence_n"), 0);
    assert_eq!(field_num(&receipt, "lag_ms"), 0);
    assert!(field_arr(&receipt, "missed").is_empty());

    // The direct pure call agrees with the CLI-shaped entry point.
    let direct = detect(&expected, &observed);
    assert_eq!(field_num(&direct, "missed_n"), 0);
    assert_eq!(field_str(&direct, "status"), "in_sync");
}

/// A missed event is named in the receipt: its timestamp, kind and detail
/// appear in the missed list, and the counts account for it exactly once.
#[test]
fn missed_event_is_named_in_receipt() {
    let expected = vec![
        Event::new(100, "edit", "src/a.rs"),
        Event::new(200, "test", "cargo test"),
        Event::new(300, "commit", "fix a.rs"),
    ];
    let observed = vec![
        Event::new(100, "edit", "src/a.rs"),
        Event::new(300, "commit", "fix a.rs"),
    ];

    let receipt = run(&args(&expected, &observed)).expect("a missed event must produce a receipt");

    assert_eq!(field_str(&receipt, "status"), "diverged");
    assert_eq!(field_num(&receipt, "missed_n"), 1);
    assert_eq!(field_num(&receipt, "matched_n"), 2);
    assert_eq!(field_num(&receipt, "unexpected_n"), 0);
    assert_eq!(field_num(&receipt, "divergence_n"), 1);

    let missed = field_arr(&receipt, "missed");
    assert_eq!(missed.len(), 1);
    assert_eq!(field_num(&missed[0], "at_ms"), 200);
    assert_eq!(field_str(&missed[0], "kind"), "test");
    assert_eq!(field_str(&missed[0], "detail"), "cargo test");

    let badges = field(&receipt, "badges").expect("receipt has no badges");
    assert_eq!(field_num(badges, "missed"), 1);
    assert_eq!(field_num(badges, "divergent"), 1);
}

/// Lag is measured from the matched watermark, honestly: an unexpected event
/// far in the future cannot hide the missed event at the head of the expected
/// stream, and the missed event's own row carries a null lag because it was
/// never observed at any timestamp.
#[test]
fn lag_is_computed_from_matched_watermark_honestly() {
    let expected = vec![
        Event::new(100, "edit", "src/a.rs"),
        Event::new(400, "edit", "src/b.rs"),
        Event::new(900, "test", "cargo test"),
    ];
    let observed = vec![
        Event::new(100, "edit", "src/a.rs"),
        Event::new(400, "edit", "src/b.rs"),
        Event::new(5_000, "edit", "src/future.rs"),
    ];

    let receipt = run(&args(&expected, &observed)).expect("a lagged twin must produce a receipt");

    // Expected watermark 900 minus matched watermark 400, even though the
    // greatest observed timestamp is 5000.
    assert_eq!(field_num(&receipt, "expected_watermark_ms"), 900);
    assert_eq!(field_num(&receipt, "matched_watermark_ms"), 400);
    assert_eq!(field_num(&receipt, "lag_ms"), 500);
    assert_eq!(field_num(&receipt, "missed_n"), 1);
    assert_eq!(field_num(&receipt, "unexpected_n"), 1);
    assert_eq!(field_num(&receipt, "divergence_n"), 2);

    let badges = field(&receipt, "badges").expect("receipt has no badges");
    assert_eq!(field_num(badges, "lag_ms"), 500);
    assert_eq!(field_num(badges, "divergent"), 2);

    let missed = field_arr(&receipt, "missed");
    assert_eq!(missed.len(), 1);
    assert_eq!(field_str(&missed[0], "kind"), "test");
    assert!(
        matches!(field(&missed[0], "lag_ms"), Some(Value::Null)),
        "a missed event has no observed timestamp, so its lag must be null"
    );

    // No events on either side is honest no_data, not an in-sync claim.
    let empty = run(&args(&[], &[])).expect("empty streams still produce a receipt");
    assert_eq!(field_str(&empty, "status"), "no_data");
    assert_eq!(field_num(&empty, "lag_ms"), 0);
    assert_eq!(field_num(&empty, "missed_n"), 0);
    assert_eq!(field_num(&empty, "divergence_n"), 0);
}
