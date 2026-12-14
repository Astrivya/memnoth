//! Wave-6 F44 — three receipt tests for the onboarding ladder: a day-1 PR
//! receipt minted on a pass, a named refusal with no receipt, and an empty
//! ladder that honestly mints nothing.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads receipt fields directly.

#[allow(dead_code)]
#[path = "../src/onboarding_ladder.rs"]
mod onboarding_ladder;

use onboarding_ladder::{PR_SCHEMA, SCHEMA, Value, run};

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

fn mission(id: &str, done: bool) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), Value::Str(id.to_owned())),
        ("done".to_owned(), Value::Bool(done)),
    ])
}

#[test]
fn all_missions_done_mints_the_day_one_pr_receipt() {
    let received = run(&Value::Obj(vec![(
        "missions".to_owned(),
        Value::Arr(vec![
            mission("read-context", true),
            mission("open-branch", true),
            mission("open-pr", true),
        ]),
    )]))
    .expect("ladder receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-onboarding-ladder/1");
    assert_eq!(as_num(field(&received, "missions")), 3);
    assert_eq!(as_num(field(&received, "done")), 3);
    assert!(as_arr(field(&received, "remaining")).is_empty());
    assert!(as_bool(field(&received, "ready")));

    let pr = field(&received, "pr_receipt");
    assert_eq!(as_str(field(pr, "schema")), PR_SCHEMA);
    assert_eq!(PR_SCHEMA, "mn-day1-pr/1");
    assert_eq!(as_num(field(pr, "missions")), 3);
    assert_eq!(as_str(field(pr, "basis")), "all supplied missions done");
}

#[test]
fn forced_or_duplicate_ladder_is_refused() {
    let error = run(&Value::Obj(vec![
        (
            "missions".to_owned(),
            Value::Arr(vec![mission("open-pr", false)]),
        ),
        ("force".to_owned(), Value::Bool(true)),
    ]))
    .expect_err("a forced receipt emits nothing");
    assert!(error.contains("force"), "{error}");
    assert!(error.contains("refused"), "{error}");

    let error = run(&Value::Arr(vec![
        mission("open-pr", true),
        mission("open-pr", true),
    ]))
    .expect_err("a duplicate mission emits nothing");
    assert!(error.contains("duplicate mission id 'open-pr'"), "{error}");
}

#[test]
fn empty_ladder_mints_no_pr_receipt() {
    let received = run(&Value::Arr(vec![])).expect("empty ladder receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_num(field(&received, "missions")), 0);
    assert_eq!(as_num(field(&received, "done")), 0);
    assert!(as_arr(field(&received, "remaining")).is_empty());
    assert!(!as_bool(field(&received, "ready")));
    assert_eq!(*field(&received, "pr_receipt"), Value::Null);
}
