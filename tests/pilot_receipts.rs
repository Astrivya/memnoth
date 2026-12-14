//! Wave-6 F59 — three receipt tests for the published-pilot gate: three
//! course/lab pilots publishing receipts pass, two are killed with the gap
//! named, and an empty pilot set is reported honestly.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads receipt fields directly.

#[allow(dead_code)]
#[path = "../src/pilot_receipts.rs"]
mod pilot_receipts;

use pilot_receipts::{SCHEMA, Value, run};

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

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn pilot(id: &str, kind: &str, published: bool) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), text(id)),
        ("kind".to_owned(), text(kind)),
        ("published_receipt".to_owned(), Value::Bool(published)),
    ])
}

#[test]
fn three_publishing_pilots_go_live() {
    let received = run(&Value::Obj(vec![(
        "pilots".to_owned(),
        Value::Arr(vec![
            pilot("course-a", "course", true),
            pilot("lab-b", "lab", true),
            pilot("course-c", "course", true),
            pilot("lab-d", "lab", false),
        ]),
    )]))
    .expect("licensing receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-pilot-receipts/1");
    assert_eq!(as_str(field(&received, "verdict")), "live");
    assert!(as_bool(field(&received, "live")));
    assert_eq!(as_num(field(&received, "published")), 3);
    assert_eq!(as_num(field(&received, "total")), 4);
    assert!(as_arr(field(&received, "gaps")).is_empty());
    assert_eq!(*field(&received, "reason"), Value::Null);
    let ids: Vec<&str> = as_arr(field(&received, "published_pilots"))
        .iter()
        .map(as_str)
        .collect();
    assert_eq!(ids, ["course-a", "course-c", "lab-b"]);
}

#[test]
fn two_publishing_pilots_are_killed_with_the_gap_named() {
    let received = run(&Value::Arr(vec![
        pilot("course-a", "course", true),
        pilot("lab-b", "lab", true),
        pilot("course-c", "course", false),
    ]))
    .expect("a kill still produces a receipt");

    assert_eq!(as_str(field(&received, "verdict")), "kill");
    assert!(!as_bool(field(&received, "live")));
    assert_eq!(as_num(field(&received, "published")), 2);
    assert_eq!(
        as_str(field(&received, "reason")),
        "insufficient_published_pilots"
    );
    let gaps: Vec<&str> = as_arr(field(&received, "gaps"))
        .iter()
        .map(as_str)
        .collect();
    assert_eq!(gaps, ["insufficient_published_pilots"]);

    let error = run(&Value::Arr(vec![Value::Obj(vec![
        ("id".to_owned(), text("pilot-a")),
        ("kind".to_owned(), Value::Num(9)),
    ])]))
    .expect_err("a malformed pilot emits no receipt");
    assert!(error.contains("'kind'"), "{error}");
}

#[test]
fn no_pilots_report_zero_publications_and_a_named_gap() {
    let received = run(&Value::Obj(vec![])).expect("empty pilot receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_str(field(&received, "verdict")), "kill");
    assert_eq!(as_num(field(&received, "published")), 0);
    assert_eq!(as_num(field(&received, "total")), 0);
    assert!(as_arr(field(&received, "published_pilots")).is_empty());
    assert_eq!(
        as_str(field(&received, "reason")),
        "insufficient_published_pilots"
    );
}
