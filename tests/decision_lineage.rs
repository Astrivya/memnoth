//! F43 receipts: the decision lineage timeline is ordered with outcome
//! closure counted, a reopen is recorded without erasing the outcome, and
//! an unknown id is refused.
//!
//! The module is included by source path, so these tests compile both with
//! a plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Each test asserts the receipt field by field rather than
//! trusting the module's own summary of what it did.

#[allow(dead_code)]
#[path = "../src/decision_lineage.rs"]
mod decision_lineage;

use decision_lineage::{Decision, SCHEMA, Value, reopen, run, timeline};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{}' in {:?}", key, value)),
        _ => panic!("expected an object, got {:?}", value),
    }
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(text) => text,
        _ => panic!("expected a string, got {:?}", value),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(number) => *number,
        _ => panic!("expected a number, got {:?}", value),
    }
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        _ => panic!("expected a boolean, got {:?}", value),
    }
}

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {:?}", value),
    }
}

/// Render a decision in the wire shape [`run`] reads. Kept local so the
/// tests exercise the documented input contract rather than an internal type.
fn wire(decision: &Decision) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), Value::Str(decision.id.clone())),
        ("title".to_owned(), Value::Str(decision.title.clone())),
        ("at_ms".to_owned(), Value::Num(decision.at_ms)),
        (
            "outcome".to_owned(),
            match &decision.outcome {
                Some(outcome) => Value::Str(outcome.clone()),
                None => Value::Null,
            },
        ),
        ("reopened".to_owned(), Value::Bool(decision.reopened)),
    ])
}

fn ids(rows: &[Value]) -> Vec<&str> {
    rows.iter().map(|row| as_str(field(row, "id"))).collect()
}

/// Unordered on purpose: d1 is closed, d4 carries an outcome but was
/// reopened, d2 is closed, and d3 has no outcome yet.
fn fixture() -> Vec<Decision> {
    vec![
        Decision::new(
            "d2",
            "Choose queue",
            2_000,
            Some("shipped".to_owned()),
            false,
        ),
        Decision::new(
            "d1",
            "Choose store",
            1_000,
            Some("shipped".to_owned()),
            false,
        ),
        Decision::new("d3", "Choose cache", 3_000, None, false),
        Decision::new(
            "d4",
            "Choose retry",
            1_500,
            Some("rolled back".to_owned()),
            true,
        ),
    ]
}

#[test]
fn timeline_is_ordered_with_closure_counted() {
    let decisions = fixture();
    let rendered = timeline(&decisions);

    assert_eq!(as_num(field(&rendered, "count")), 4);
    // d1 and d2 are closed; d4's outcome was reopened and d3 has none yet.
    assert_eq!(as_num(field(&rendered, "closed")), 2);
    assert_eq!(as_num(field(&rendered, "open")), 2);
    assert_eq!(as_num(field(&rendered, "reopened_count")), 1);
    assert_eq!(as_num(field(&rendered, "with_outcome")), 3);

    let by_outcome = field(&rendered, "by_outcome");
    assert_eq!(as_num(field(by_outcome, "shipped")), 2);
    assert_eq!(as_num(field(by_outcome, "rolled back")), 1);

    let rows = as_arr(field(&rendered, "decisions"));
    assert_eq!(ids(rows), ["d1", "d4", "d2", "d3"]);
    assert!(as_bool(field(&rows[0], "closed")));
    assert!(
        !as_bool(field(&rows[1], "closed")),
        "reopened is open again"
    );
    assert_eq!(as_str(field(&rows[1], "outcome")), "rolled back");
    assert!(!as_bool(field(&rows[3], "closed")));
    assert_eq!(*field(&rows[3], "outcome"), Value::Null);

    // The caller's slice keeps its original order: timeline only reads it.
    assert_eq!(decisions[0].id, "d2");

    let receipt = run(&Value::Obj(vec![(
        "decisions".to_owned(),
        Value::Arr(decisions.iter().map(wire).collect()),
    )]))
    .expect("timeline receipt");
    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-decision-lineage/1");
    assert_eq!(as_num(field(&receipt, "count")), 4);
    assert_eq!(as_num(field(&receipt, "closed")), 2);
    assert_eq!(as_num(field(&receipt, "open")), 2);
    assert_eq!(
        ids(as_arr(field(&receipt, "decisions"))),
        ["d1", "d4", "d2", "d3"]
    );
    assert_eq!(*field(&receipt, "reopened_id"), Value::Null);
    assert!(!as_bool(field(&receipt, "reopen_recorded")));
    assert!(
        receipt
            .to_json_string()
            .contains("\"schema\":\"mn-decision-lineage/1\"")
    );
}

#[test]
fn reopen_is_recorded_without_erasing_the_outcome() {
    let mut decisions = fixture();
    decisions.iter_mut().for_each(|d| d.reopened = false);
    assert_eq!(as_num(field(&timeline(&decisions), "closed")), 3);

    assert!(reopen(&mut decisions, "d1"), "a known id reopens");
    let reopened = decisions.iter().find(|d| d.id == "d1").expect("d1");
    assert!(reopened.reopened);
    assert_eq!(
        reopened.outcome.as_deref(),
        Some("shipped"),
        "the outcome stays as history"
    );
    assert!(!reopened.is_closed(), "reopened counts as open");
    assert_eq!(as_num(field(&timeline(&decisions), "closed")), 2);
    assert_eq!(as_num(field(&timeline(&decisions), "reopened_count")), 1);
    assert!(
        reopen(&mut decisions, "d1"),
        "reopening again is idempotent"
    );

    let mut wire_decisions = fixture();
    wire_decisions.iter_mut().for_each(|d| d.reopened = false);
    let receipt = run(&Value::Obj(vec![
        (
            "decisions".to_owned(),
            Value::Arr(wire_decisions.iter().map(wire).collect()),
        ),
        ("reopen_id".to_owned(), Value::Str("d1".to_owned())),
    ]))
    .expect("reopen receipt");

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(as_str(field(&receipt, "reopened_id")), "d1");
    assert!(as_bool(field(&receipt, "reopen_recorded")));
    assert_eq!(as_num(field(&receipt, "reopened_count")), 1);
    assert_eq!(as_num(field(&receipt, "closed")), 2);
    let rows = as_arr(field(&receipt, "decisions"));
    assert_eq!(ids(rows), ["d1", "d4", "d2", "d3"]);
    assert!(as_bool(field(&rows[0], "reopened")));
    assert!(!as_bool(field(&rows[0], "closed")));
    assert_eq!(as_str(field(&rows[0], "outcome")), "shipped");
}

#[test]
fn unknown_id_is_refused() {
    let mut decisions = fixture();
    let before = decisions.clone();

    assert!(!reopen(&mut decisions, "ghost"), "an unknown id refuses");
    assert!(!reopen(&mut decisions, " "), "a blank id refuses");
    assert_eq!(decisions, before, "a refused reopen changes nothing");

    let error = run(&Value::Obj(vec![
        (
            "decisions".to_owned(),
            Value::Arr(before.iter().map(wire).collect()),
        ),
        ("reopen_id".to_owned(), Value::Str("ghost".to_owned())),
    ]))
    .expect_err("an unknown reopen id emits no receipt");
    assert!(error.contains("unknown decision id 'ghost'"), "{}", error);
    assert!(error.contains("reopen refused"), "{}", error);
}
