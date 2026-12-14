//! HA-09 receipts: dirty regions are drawn once in first-marked order,
//! duplicate marks coalesce into one pending entry, and an empty frame
//! says so plainly instead of dressing up as work done.
//!
//! The module is included by source path, so these tests compile both
//! with a plain `rustc --test` and under `cargo test`; no existing crate
//! file is changed. Each test asserts the receipt field by field rather
//! than trusting the module's own summary of what it did.

#[allow(dead_code)]
#[path = "../src/frame_scheduling.rs"]
mod frame_scheduling;

use frame_scheduling::{SCHEMA, Scheduler, Value, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{key}' in {value:?}")),
        _ => panic!("expected an object, got {value:?}"),
    }
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(text) => text,
        _ => panic!("expected a string, got {value:?}"),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(number) => *number,
        _ => panic!("expected a number, got {value:?}"),
    }
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        _ => panic!("expected a boolean, got {value:?}"),
    }
}

fn regions(value: &Value) -> Vec<String> {
    match value {
        Value::Arr(items) => items
            .iter()
            .map(|item| match item {
                Value::Str(text) => text.clone(),
                other => panic!("expected a region string, got {other:?}"),
            })
            .collect(),
        _ => panic!("expected an array, got {value:?}"),
    }
}

fn marks(names: &[&str]) -> Value {
    Value::Obj(vec![(
        "marks".to_owned(),
        Value::Arr(
            names
                .iter()
                .map(|name| Value::Str((*name).to_owned()))
                .collect(),
        ),
    )])
}

#[test]
fn dirty_drawn_once_then_clean() {
    let mut scheduler = Scheduler::new();
    scheduler.mark("header");
    scheduler.mark("body");
    assert_eq!(scheduler.frame(), ["header", "body"]);
    // The frame drained the pending set: no new marks, nothing to draw.
    assert!(scheduler.frame().is_empty());
    assert!(scheduler.is_clean());

    let receipt = run(&marks(&["header", "body"])).expect("draw receipt");
    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(regions(field(&receipt, "drawn")), ["header", "body"]);
    assert_eq!(as_num(field(&receipt, "drawn_count")), 2);
    assert_eq!(as_num(field(&receipt, "marked_count")), 2);
    assert_eq!(as_num(field(&receipt, "coalesced_count")), 0);
    assert!(!as_bool(field(&receipt, "empty")));
    assert!(as_bool(field(&receipt, "clean_after")));
}

#[test]
fn duplicates_coalesce_in_first_marked_order() {
    let mut scheduler = Scheduler::new();
    for region in ["body", "header", "body", "footer", "header", "body"] {
        scheduler.mark(region);
    }
    assert_eq!(scheduler.pending(), ["body", "header", "footer"]);
    // Repeat marks kept the first-marked position and draw only once.
    assert_eq!(scheduler.frame(), ["body", "header", "footer"]);
    assert!(scheduler.frame().is_empty());

    let receipt = run(&marks(&[
        "body", "header", "body", "footer", "header", "body",
    ]))
    .expect("coalesced receipt");
    assert_eq!(
        regions(field(&receipt, "drawn")),
        ["body", "header", "footer"]
    );
    assert_eq!(as_num(field(&receipt, "drawn_count")), 3);
    assert_eq!(as_num(field(&receipt, "marked_count")), 6);
    assert_eq!(as_num(field(&receipt, "coalesced_count")), 3);
    assert!(!as_bool(field(&receipt, "empty")));
    assert!(as_bool(field(&receipt, "clean_after")));
}

#[test]
fn empty_frame_is_honest() {
    let mut scheduler = Scheduler::new();
    assert!(
        scheduler.frame().is_empty(),
        "nothing marked, nothing drawn"
    );
    assert!(scheduler.is_clean());

    let receipt = run(&marks(&[])).expect("empty receipt");
    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert!(regions(field(&receipt, "drawn")).is_empty());
    assert_eq!(as_num(field(&receipt, "drawn_count")), 0);
    assert_eq!(as_num(field(&receipt, "marked_count")), 0);
    assert_eq!(as_num(field(&receipt, "coalesced_count")), 0);
    assert!(as_bool(field(&receipt, "empty")));
    assert!(as_bool(field(&receipt, "clean_after")));

    // A malformed call is an error, not an empty receipt: a broken frame
    // must not masquerade as a clean one.
    assert!(run(&Value::Obj(Vec::new())).is_err());
    assert!(
        run(&Value::Obj(vec![(
            "marks".to_owned(),
            Value::Arr(vec![Value::Num(3)]),
        )]))
        .is_err()
    );
    assert!(
        run(&Value::Obj(vec![(
            "marks".to_owned(),
            Value::Arr(vec![Value::Str(String::new())]),
        )]))
        .is_err()
    );
}
