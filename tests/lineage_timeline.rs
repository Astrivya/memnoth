//! Wave-6 F43 — three receipt tests for the decision lineage timeline:
//! ordered outcome-closure on a pass, a named reopen refusal with no receipt,
//! and an empty timeline reported honestly.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads receipt fields directly.

#[allow(dead_code)]
#[path = "../src/lineage_timeline.rs"]
mod lineage_timeline;

use lineage_timeline::{SCHEMA, Value, reopen, run};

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

fn decision(id: &str, at_ms: u64, outcome: Option<&str>, reopened: bool) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), Value::Str(id.to_owned())),
        ("at_ms".to_owned(), Value::Num(at_ms)),
        (
            "outcome".to_owned(),
            match outcome {
                Some(text) => Value::Str(text.to_owned()),
                None => Value::Null,
            },
        ),
        ("reopened".to_owned(), Value::Bool(reopened)),
    ])
}

fn ids(rows: &[Value]) -> Vec<&str> {
    rows.iter().map(|row| as_str(field(row, "id"))).collect()
}

fn fixture() -> Vec<Value> {
    vec![
        decision("d2", 2_000, Some("shipped"), false),
        decision("d1", 1_000, Some("shipped"), false),
        decision("d3", 3_000, None, false),
    ]
}

#[test]
fn timeline_is_ordered_with_closure_and_reopen_recorded() {
    let rows = fixture();
    // Reopen a known decision in the parsed copy through the receipt API.
    let received = run(&Value::Obj(vec![
        ("decisions".to_owned(), Value::Arr(rows.clone())),
        ("reopen_id".to_owned(), Value::Str("d1".to_owned())),
    ]))
    .expect("lineage receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-lineage-timeline/1");
    assert_eq!(as_num(field(&received, "count")), 3);
    assert_eq!(as_num(field(&received, "closed")), 1);
    assert_eq!(as_num(field(&received, "open")), 2);
    assert_eq!(as_num(field(&received, "reopened_count")), 1);
    assert_eq!(as_num(field(&received, "with_outcome")), 2);
    assert_eq!(as_str(field(&received, "reopened_id")), "d1");
    assert!(as_bool(field(&received, "reopen_recorded")));

    let rendered = as_arr(field(&received, "decisions"));
    assert_eq!(ids(rendered), ["d1", "d2", "d3"]);
    assert!(as_bool(field(&rendered[0], "reopened")));
    assert!(!as_bool(field(&rendered[0], "closed")));
    assert_eq!(as_str(field(&rendered[0], "outcome")), "shipped");

    // The caller's rows keep their original order and are not reopened.
    assert_eq!(ids(&rows), ["d2", "d1", "d3"]);
    assert!(!reopen(&mut [], "d1"), "no decisions means nothing reopens");
}

#[test]
fn unknown_reopen_id_is_refused() {
    let rows = fixture();
    let error = run(&Value::Obj(vec![
        ("decisions".to_owned(), Value::Arr(rows)),
        ("reopen_id".to_owned(), Value::Str("ghost".to_owned())),
    ]))
    .expect_err("an unknown reopen id emits no receipt");
    assert!(error.contains("unknown decision id 'ghost'"), "{error}");
    assert!(error.contains("reopen refused"), "{error}");
}

#[test]
fn empty_decisions_report_zero_without_rows() {
    let received = run(&Value::Arr(vec![])).expect("empty lineage receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_num(field(&received, "count")), 0);
    assert_eq!(as_num(field(&received, "closed")), 0);
    assert_eq!(as_num(field(&received, "open")), 0);
    assert_eq!(as_num(field(&received, "reopened_count")), 0);
    assert_eq!(as_num(field(&received, "with_outcome")), 0);
    assert!(as_arr(field(&received, "decisions")).is_empty());
    assert_eq!(*field(&received, "reopened_id"), Value::Null);
    assert!(!as_bool(field(&received, "reopen_recorded")));
}
