//! Wave-6 F116 — three receipt tests for the model profile core: an exact
//! match resolves with caps bounded by the offer and a relayed label on a
//! pass; an unknown, duplicated or blank model is refused by name with no
//! receipt; and a profile with no declared caps or label is reported honestly
//! rather than assigned silent defaults.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads receipt fields directly.

#[allow(dead_code)]
#[path = "../src/profile_caps_core.rs"]
mod profile_caps_core;

use profile_caps_core::{SCHEMA, Value, run};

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
fn exact_profile_bounds_offered_caps_and_relays_the_label() {
    let profile = Value::Obj(vec![
        ("model".to_owned(), text("m-a")),
        ("context".to_owned(), Value::Num(100)),
        ("output".to_owned(), Value::Num(50)),
        ("tools".to_owned(), Value::Num(8)),
        ("vision".to_owned(), Value::Num(2)),
        ("price_label".to_owned(), text("relayed-label")),
    ]);
    let received = run(&Value::Obj(vec![
        ("model".to_owned(), text("m-a")),
        ("profiles".to_owned(), Value::Arr(vec![profile])),
        (
            "offered".to_owned(),
            Value::Obj(vec![
                ("context".to_owned(), Value::Num(1_000)),
                ("output".to_owned(), Value::Num(40)),
                ("tools".to_owned(), Value::Num(8)),
                ("vision".to_owned(), Value::Num(3)),
            ]),
        ),
    ]))
    .expect("profile receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-profile-caps/1");
    assert_eq!(as_str(field(&received, "model")), "m-a");
    let caps = field(&received, "caps");
    assert_eq!(as_num(field(caps, "context")), 100);
    assert_eq!(as_num(field(caps, "output")), 40);
    assert_eq!(as_num(field(caps, "tools")), 8);
    assert_eq!(as_num(field(caps, "vision")), 2);
    let clamped: Vec<&str> = as_arr(field(&received, "clamped_caps"))
        .iter()
        .map(as_str)
        .collect();
    assert_eq!(clamped, ["context", "vision"]);
    assert_eq!(as_str(field(&received, "price_label")), "relayed-label");
    assert!(as_bool(field(&received, "price_labeled")));
    assert!(!as_bool(field(&received, "substituted")));
    assert_eq!(as_str(field(&received, "status")), "resolved");
}

#[test]
fn unknown_duplicate_and_blank_models_are_refused_by_name() {
    let known = Value::Obj(vec![
        ("model".to_owned(), text("m-a")),
        ("context".to_owned(), Value::Num(10)),
    ]);

    let error = run(&Value::Obj(vec![
        ("model".to_owned(), text("m-z")),
        ("profiles".to_owned(), Value::Arr(vec![known.clone()])),
    ]))
    .expect_err("an unknown model emits no receipt");
    assert!(error.contains("unknown model 'm-z'"), "{error}");
    assert!(error.contains("refusing to substitute"), "{error}");
    assert!(
        error.contains("m-a"),
        "the known model should be named: {error}"
    );

    let error = run(&Value::Obj(vec![
        ("model".to_owned(), text("m-a")),
        (
            "profiles".to_owned(),
            Value::Arr(vec![known.clone(), known]),
        ),
    ]))
    .expect_err("a duplicated model emits no receipt");
    assert!(error.contains("ambiguous"), "{error}");

    let error = run(&Value::Obj(vec![
        ("model".to_owned(), text(" ")),
        ("profiles".to_owned(), Value::Arr(vec![Value::Obj(vec![])])),
    ]))
    .expect_err("a blank model emits no receipt");
    assert!(error.contains("'model' must not be blank"), "{error}");
}

#[test]
fn profile_with_no_caps_or_label_is_reported_empty() {
    let received = run(&Value::Obj(vec![
        ("model".to_owned(), text("m-a")),
        (
            "profiles".to_owned(),
            Value::Arr(vec![Value::Obj(vec![("model".to_owned(), text("m-a"))])]),
        ),
    ]))
    .expect("empty profile receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    let caps = field(&received, "caps");
    for cap in ["context", "output", "tools", "vision"] {
        assert_eq!(as_num(field(caps, cap)), 0, "cap '{cap}' should be zero");
    }
    assert!(as_arr(field(&received, "clamped_caps")).is_empty());
    assert_eq!(*field(&received, "price_label"), Value::Null);
    assert!(!as_bool(field(&received, "price_labeled")));
    assert!(!as_bool(field(&received, "substituted")));
    assert_eq!(as_str(field(&received, "status")), "resolved");
}
