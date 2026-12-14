//! Wave-6 F45 — three receipt tests for the offboarding time capsule: a
//! clean seal with zero canary leaks and one revival on a pass, a named
//! revival refusal with no receipt, and an empty capsule reported honestly.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads receipt fields directly.

#[allow(dead_code)]
#[path = "../src/capsule_seal.rs"]
mod capsule_seal;

use capsule_seal::{SCHEMA, Value, run};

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

#[test]
fn clean_seal_revives_one_item_with_no_canary_leak() {
    let received = run(&Value::Obj(vec![
        (
            "items".to_owned(),
            Value::Arr(vec![
                text("design-notes"),
                text("runbook"),
                text("contacts"),
            ]),
        ),
        ("canary".to_owned(), text("CANARY-7")),
        (
            "scan".to_owned(),
            Value::Arr(vec![text("public notes"), text("clean runbook")]),
        ),
        ("revive".to_owned(), text("runbook")),
    ]))
    .expect("capsule receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-capsule-canary/1");
    assert_eq!(as_num(field(&received, "sealed")), 3);
    let names: Vec<&str> = as_arr(field(&received, "items"))
        .iter()
        .map(as_str)
        .collect();
    assert_eq!(names, ["contacts", "design-notes", "runbook"]);
    assert!(as_bool(field(&received, "canary_supplied")));
    assert_eq!(as_num(field(&received, "leaks")), 0);
    assert_eq!(as_num(field(&received, "survival")), 0);
    assert_eq!(as_str(field(&received, "revived")), "runbook");
    assert!(as_bool(field(&received, "revival_recorded")));
}

#[test]
fn reviving_an_unsealed_name_is_refused() {
    let error = run(&Value::Obj(vec![
        ("items".to_owned(), Value::Arr(vec![text("runbook")])),
        ("revive".to_owned(), text("ghost")),
    ]))
    .expect_err("a name outside the capsule emits no receipt");
    assert!(error.contains("'ghost' was not sealed"), "{error}");
    assert!(error.contains("revival refused"), "{error}");

    let error = run(&Value::Obj(vec![("canary".to_owned(), text(" "))]))
        .expect_err("a blank canary emits no receipt");
    assert!(error.contains("'canary' must not be blank"), "{error}");
}

#[test]
fn empty_capsule_reports_zero_sealed_and_no_revival() {
    let received = run(&Value::Obj(vec![])).expect("empty capsule receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_num(field(&received, "sealed")), 0);
    assert!(as_arr(field(&received, "items")).is_empty());
    assert!(!as_bool(field(&received, "canary_supplied")));
    assert_eq!(as_num(field(&received, "leaks")), 0);
    assert_eq!(as_num(field(&received, "survival")), 0);
    assert_eq!(*field(&received, "revived"), Value::Null);
    assert!(!as_bool(field(&received, "revival_recorded")));
}
