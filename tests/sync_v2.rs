//! Wave-6 F117 — receipt tests for the sync-v2 decision kernel.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified by this suite.

#[allow(dead_code)]
#[path = "../src/sync_v2.rs"]
mod sync_v2;

use sync_v2::{Value, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing field {key} in {value:?}"))
}

fn as_arr(value: &Value) -> &[Value] {
    value
        .as_arr()
        .unwrap_or_else(|| panic!("expected array, got {value:?}"))
}

fn as_str(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("expected string, got {value:?}"))
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(n) => *n,
        other => panic!("expected number, got {other:?}"),
    }
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        other => panic!("expected boolean, got {other:?}"),
    }
}

fn state(head: u64, quota: u64) -> Value {
    Value::Obj(vec![
        ("head".to_owned(), Value::Num(head)),
        ("quota_remaining".to_owned(), Value::Num(quota)),
        ("reservations".to_owned(), Value::Arr(Vec::new())),
    ])
}

fn event(fields: Vec<(&str, Value)>) -> Value {
    Value::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn input(state: Value, events: Vec<Value>) -> Value {
    Value::Obj(vec![
        ("state".to_owned(), state),
        ("events".to_owned(), Value::Arr(events)),
    ])
}

fn details(value: &Value) -> Vec<&str> {
    as_arr(value)
        .iter()
        .map(|d| as_str(field(d, "detail")))
        .collect()
}

#[test]
fn reserve_then_commit_advances_head_and_charges_quota() {
    let result = run(&input(
        state(0, 10),
        vec![
            event(vec![
                ("op", Value::Str("reserve".to_owned())),
                ("device", Value::Str("d1".to_owned())),
                ("revision", Value::Num(1)),
            ]),
            event(vec![
                ("op", Value::Str("commit".to_owned())),
                ("device", Value::Str("d1".to_owned())),
                ("revision", Value::Num(1)),
                ("base_head", Value::Num(0)),
                ("quota_cost", Value::Num(2)),
            ]),
        ],
    ))
    .expect("a well-formed replay must produce a receipt");

    assert_eq!(as_str(field(&result, "schema")), "mn-sync-v2/1");
    assert_eq!(as_str(field(&result, "status")), "replayed");
    assert_eq!(as_num(field(&result, "head")), 1);
    assert_eq!(as_num(field(&result, "quota_remaining")), 8);
    assert_eq!(
        details(field(&result, "applied")),
        vec!["reserved", "committed"]
    );
    assert!(as_arr(field(&result, "refused")).is_empty());
    assert_eq!(as_num(field(field(&result, "counts"), "applied")), 2);
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
    assert!(as_bool(field(
        field(&result, "invariant"),
        "head_monotonic"
    )));
}

#[test]
fn stale_head_and_concurrent_reservation_are_atomic_refusals() {
    let result = run(&input(
        state(3, 5),
        vec![
            event(vec![
                ("op", Value::Str("reserve".to_owned())),
                ("device", Value::Str("d1".to_owned())),
                ("revision", Value::Num(4)),
            ]),
            event(vec![
                ("op", Value::Str("reserve".to_owned())),
                ("device", Value::Str("d2".to_owned())),
                ("revision", Value::Num(4)),
            ]),
            event(vec![
                ("op", Value::Str("commit".to_owned())),
                ("device", Value::Str("d1".to_owned())),
                ("revision", Value::Num(4)),
                ("base_head", Value::Num(0)),
                ("quota_cost", Value::Num(1)),
            ]),
        ],
    ))
    .expect("refusals are recorded, not fatal");

    assert_eq!(
        details(field(&result, "refused")),
        vec!["concurrent_reservation", "stale_head",]
    );
    assert_eq!(details(field(&result, "applied")), vec!["reserved"]);
    // Neither refusal moved the head pointer or charged quota.
    assert_eq!(as_num(field(&result, "head")), 3);
    assert_eq!(as_num(field(&result, "quota_remaining")), 5);
    assert_eq!(as_num(field(field(&result, "counts"), "refused")), 2);
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
    assert!(
        run(&Value::Obj(vec![(
            "events".to_owned(),
            Value::Arr(Vec::new())
        )]))
        .is_err()
    );
}

#[test]
fn empty_event_list_produces_an_empty_receipt() {
    let result = run(&input(state(7, 9), Vec::new()))
        .expect("an empty event list is well-formed and must produce a receipt");

    assert_eq!(as_str(field(&result, "status")), "empty");
    assert_eq!(as_num(field(&result, "head")), 7);
    assert_eq!(as_num(field(&result, "quota_remaining")), 9);
    assert!(as_arr(field(&result, "applied")).is_empty());
    assert!(as_arr(field(&result, "refused")).is_empty());
    assert_eq!(as_num(field(field(&result, "counts"), "total")), 0);
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
}
