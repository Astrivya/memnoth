//! Wave-6 F112 — three receipt tests for the grant custody core: enrol,
//! refresh and step-up rotate a digest-only grant with no secret disclosed on
//! a pass; an export request or a missing field is refused by name with no
//! receipt; and an empty request reports an empty custody state honestly.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads receipt fields directly.

#[allow(dead_code)]
#[path = "../src/oauth_grant_core.rs"]
mod oauth_grant_core;

use oauth_grant_core::{SCHEMA, Value, run};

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

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {value:?}"),
    }
}

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

#[test]
fn enrol_refresh_and_step_up_keep_only_a_digest() {
    let enrolled = run(&Value::Obj(vec![
        ("action".to_owned(), text("enrol")),
        ("id".to_owned(), text("grant-a")),
        ("hash".to_owned(), text("digest-1")),
    ]))
    .expect("enrol receipt");
    assert_eq!(as_str(field(&enrolled, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-grant-custody/1");
    assert_eq!(as_str(field(&enrolled, "id")), "grant-a");
    assert!(as_bool(field(&enrolled, "hash_present")));
    assert_eq!(as_num(field(&enrolled, "refresh_count")), 0);
    assert!(!as_bool(field(&enrolled, "rotated")));
    assert_eq!(as_str(field(&enrolled, "status")), "held");
    assert!(as_arr(field(&enrolled, "secrets")).is_empty());

    let refreshed = run(&Value::Obj(vec![
        ("action".to_owned(), text("refresh")),
        ("id".to_owned(), text("grant-a")),
        ("hash".to_owned(), text("digest-2")),
    ]))
    .expect("refresh receipt");
    assert!(as_bool(field(&refreshed, "rotated")));
    assert_eq!(as_num(field(&refreshed, "refresh_count")), 1);
    assert!(as_bool(field(&refreshed, "hash_present")));
    assert!(as_arr(field(&refreshed, "secrets")).is_empty());

    let stepped = run(&Value::Obj(vec![
        ("action".to_owned(), text("step_up")),
        ("id".to_owned(), text("grant-a")),
        ("hash".to_owned(), text("digest-2")),
        ("refresh_count".to_owned(), Value::Num(1)),
    ]))
    .expect("step-up receipt");
    assert!(as_bool(field(&stepped, "stepped_up")));
    assert_eq!(as_num(field(&stepped, "refresh_count")), 1);
    assert!(!as_bool(field(&stepped, "rotated")));
    assert!(as_arr(field(&stepped, "secrets")).is_empty());
}

#[test]
fn export_and_missing_fields_are_refused_by_name() {
    let error = run(&Value::Obj(vec![
        ("action".to_owned(), text("export")),
        ("id".to_owned(), text("grant-a")),
    ]))
    .expect_err("an export request emits no receipt");
    assert!(error.contains("unknown action 'export'"), "{error}");

    let error = run(&Value::Obj(vec![
        ("action".to_owned(), text("refresh")),
        ("id".to_owned(), text("grant-a")),
    ]))
    .expect_err("a refresh without a digest emits no receipt");
    assert!(
        error.contains("'refresh' needs a digest-only 'hash'"),
        "{error}"
    );

    let error = run(&Value::Obj(vec![
        ("action".to_owned(), text("enrol")),
        ("id".to_owned(), text(" ")),
        ("hash".to_owned(), text("digest-1")),
    ]))
    .expect_err("a blank id emits no receipt");
    assert!(error.contains("'id' must not be blank"), "{error}");
}

#[test]
fn empty_request_reports_no_grant_and_no_secret() {
    let received = run(&Value::Obj(vec![])).expect("empty custody receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_str(field(&received, "action")), "inspect");
    assert_eq!(*field(&received, "id"), Value::Null);
    assert!(!as_bool(field(&received, "hash_present")));
    assert_eq!(as_num(field(&received, "refresh_count")), 0);
    assert!(!as_bool(field(&received, "stepped_up")));
    assert!(!as_bool(field(&received, "rotated")));
    assert_eq!(as_str(field(&received, "status")), "empty");
    assert!(as_arr(field(&received, "secrets")).is_empty());
}
