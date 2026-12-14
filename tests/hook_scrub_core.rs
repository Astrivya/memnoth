//! Wave-6 F114 — three receipt tests for the hardened hooks core: a request
//! with a scrubbed environment and a matching digest reaches ok without any
//! process being started on a pass; a zero timeout or missing payload is
//! refused by name with no receipt; and an empty request reports that nothing
//! was verified honestly.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads receipt fields directly.

#[allow(dead_code)]
#[path = "../src/hook_scrub_core.rs"]
mod hook_scrub_core;

use hook_scrub_core::{SCHEMA, Value, run};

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

fn names(values: &[Value]) -> Vec<&str> {
    values.iter().map(as_str).collect()
}

#[test]
fn scrubbed_env_and_matching_digest_reach_ok_without_execution() {
    let digest = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    let received = run(&Value::Obj(vec![
        ("timeout_ms".to_owned(), Value::Num(5_000)),
        (
            "env".to_owned(),
            Value::Obj(vec![
                ("PATH".to_owned(), text("a-value")),
                ("API_KEY".to_owned(), text("secret-value")),
                ("CUSTOM_FOO".to_owned(), text("other-value")),
            ]),
        ),
        ("payload".to_owned(), text("hello")),
        ("hash".to_owned(), text(digest)),
    ]))
    .expect("hook verification receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-hook-scrub/1");
    assert_eq!(as_num(field(&received, "timeout_ms")), 5_000);
    assert_eq!(names(as_arr(field(&received, "allowed_env"))), ["PATH"]);
    assert_eq!(
        names(as_arr(field(&received, "refused_env"))),
        ["API_KEY", "CUSTOM_FOO"]
    );
    assert!(as_bool(field(&received, "digest_matches")));
    assert!(as_bool(field(&received, "ok")));
    assert!(!as_bool(field(&received, "executed")));
    assert!(as_bool(field(&received, "tree_kill")));
    assert_eq!(as_str(field(&received, "status")), "verified");
    let rendered = format!("{received:?}");
    assert!(
        !rendered.contains("secret-value"),
        "a value leaked: {rendered}"
    );

    let tampered = run(&Value::Obj(vec![
        ("timeout_ms".to_owned(), Value::Num(5_000)),
        ("payload".to_owned(), text("tampered")),
        ("hash".to_owned(), text(digest)),
    ]))
    .expect("a digest mismatch is receipted, not executed");
    assert!(!as_bool(field(&tampered, "digest_matches")));
    assert!(!as_bool(field(&tampered, "ok")));
    assert_eq!(as_str(field(&tampered, "status")), "digest_mismatch");
    assert!(!as_bool(field(&tampered, "executed")));
}

#[test]
fn zero_timeout_and_missing_payload_are_refused_by_name() {
    let error = run(&Value::Obj(vec![("timeout_ms".to_owned(), Value::Num(0))]))
        .expect_err("a zero timeout emits no receipt");
    assert!(error.contains("'timeout_ms' must be positive"), "{error}");

    let error = run(&Value::Obj(vec![(
        "timeout_ms".to_owned(),
        Value::Num(200),
    )]))
    .expect_err("a missing payload emits no receipt");
    assert!(error.contains("'payload' is required"), "{error}");

    let error = run(&Value::Obj(vec![
        ("timeout_ms".to_owned(), Value::Num(200)),
        ("payload".to_owned(), text("hello")),
    ]))
    .expect_err("a missing expected digest emits no receipt");
    assert!(error.contains("'hash' is required"), "{error}");
}

#[test]
fn empty_request_reports_nothing_to_verify() {
    let received = run(&Value::Obj(vec![])).expect("empty hook receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_num(field(&received, "timeout_ms")), 0);
    assert!(as_arr(field(&received, "allowed_env")).is_empty());
    assert!(as_arr(field(&received, "refused_env")).is_empty());
    assert!(!as_bool(field(&received, "digest_matches")));
    assert!(!as_bool(field(&received, "ok")));
    assert!(!as_bool(field(&received, "executed")));
    assert!(as_bool(field(&received, "tree_kill")));
    assert_eq!(as_str(field(&received, "status")), "empty");
}
