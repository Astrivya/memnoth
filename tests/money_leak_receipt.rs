//! Wave-6 P0-12 — three receipt tests for the CLI-side money-leak checker:
//! conforming events with no-op replays, named refusals for broken integrity
//! cases, and an honest empty receipt when no events are supplied.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no shared file is changed.
//! Keys, balances, amounts and states are caller-supplied data; the checker
//! grants, debits and freezes nothing. This is a CLI-side receipt checker over
//! caller-supplied evidence, not the cloud enforcement path; it proves no gate
//! passed.

#[allow(dead_code)]
#[path = "../src/money_leak_receipt.rs"]
mod money_leak_receipt;

use money_leak_receipt::{SCHEMA, Value, run};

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

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        _ => panic!("expected a boolean, got {value:?}"),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(number) => *number,
        _ => panic!("expected a number, got {value:?}"),
    }
}

fn as_array(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {value:?}"),
    }
}

fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn b(value: bool) -> Value {
    Value::Bool(value)
}

fn n(value: u64) -> Value {
    Value::Num(value)
}

#[allow(clippy::too_many_arguments)]
fn event(
    kind: &str,
    key: &str,
    payment_id: &str,
    org_welcomed: bool,
    user_welcomed: bool,
    balance: u64,
    amount: u64,
    held: u64,
    state: &str,
) -> Value {
    Value::Obj(vec![
        ("kind".to_owned(), s(kind)),
        ("key".to_owned(), s(key)),
        ("payment_id".to_owned(), s(payment_id)),
        ("org_welcomed".to_owned(), b(org_welcomed)),
        ("user_welcomed".to_owned(), b(user_welcomed)),
        ("balance_micros".to_owned(), n(balance)),
        ("amount_micros".to_owned(), n(amount)),
        ("held_micros".to_owned(), n(held)),
        ("state".to_owned(), s(state)),
    ])
}

fn activate(key: &str, payment_id: &str) -> Value {
    event("activate", key, payment_id, false, false, 0, 0, 0, "")
}

fn debit(key: &str, balance: u64, amount: u64, held: u64) -> Value {
    event("debit", key, "", false, false, balance, amount, held, "")
}

fn welcome(key: &str, org: bool, user: bool) -> Value {
    event("welcome", key, "", org, user, 0, 0, 0, "")
}

fn refund(kind: &str, key: &str, state: &str) -> Value {
    event(kind, key, "", false, false, 0, 0, 0, state)
}

fn args(period_keys: &[&str], event_refs: &[&str], events: Vec<Value>) -> Value {
    Value::Obj(vec![
        (
            "applied_period_keys".to_owned(),
            Value::Arr(period_keys.iter().map(|k| s(k)).collect()),
        ),
        (
            "applied_event_refs".to_owned(),
            Value::Arr(event_refs.iter().map(|k| s(k)).collect()),
        ),
        ("events".to_owned(), Value::Arr(events)),
    ])
}

#[test]
fn conforming_events_apply_once_and_replays_are_noops() {
    let receipt = run(&args(
        &[],
        &[],
        vec![
            activate("period-1", "pay-1"),
            activate("period-1", "pay-1"),
            debit("e1", 500, 2, 10),
            debit("e1", 500, 2, 10),
            welcome("welcome-1", false, false),
            refund("settle_refund", "refund-1", "open"),
            refund("settle_refund", "refund-1", "settled"),
            refund("refund_freeze", "freeze-1", "open"),
        ],
    ))
    .expect("a conforming ledger batch receipts");

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-money-leak/1");
    assert!(as_bool(field(&receipt, "ok")));
    assert_eq!(as_str(field(&receipt, "status")), "conforms");
    assert_eq!(as_num(field(&receipt, "events_checked")), 8);
    assert_eq!(as_num(field(&receipt, "effects_applied")), 5);
    assert_eq!(as_num(field(&receipt, "replays")), 3);
    assert_eq!(*field(&receipt, "first_reason"), Value::Null);
    assert!(as_array(field(&receipt, "refusals")).is_empty());
    assert!(as_bool(field(&receipt, "checked")));
    assert!(as_bool(field(&receipt, "receipt_only")));
}

#[test]
fn broken_integrity_events_are_refused_by_name() {
    let cases: Vec<(Value, &str)> = vec![
        (activate("period-2", ""), "missing_payment_id"),
        (debit("e2", 0, 2, 10), "zero_balance_refused"),
        (debit("e3", 500, 20, 10), "over_reservation"),
        (welcome("welcome-2", true, false), "velocity_refused"),
        (welcome("welcome-3", false, true), "velocity_refused"),
        (
            refund("refund_freeze", "freeze-2", "settled"),
            "settled_terminal",
        ),
    ];

    for (event, expected) in cases {
        let receipt = run(&args(&[], &[], vec![event])).expect("a broken event still receipts");
        assert!(!as_bool(field(&receipt, "ok")), "{expected}");
        assert_eq!(as_str(field(&receipt, "status")), "refused");
        assert_eq!(as_str(field(&receipt, "first_reason")), expected);
        let refusals = as_array(field(&receipt, "refusals"));
        assert_eq!(refusals.len(), 1);
        assert_eq!(as_str(field(&refusals[0], "reason")), expected);
        assert_eq!(as_num(field(&receipt, "effects_applied")), 0);
    }

    let error = run(&args(
        &[],
        &[],
        vec![event("mint_write_key", "x", "", false, false, 0, 0, 0, "")],
    ))
    .expect_err("an unknown kind emits no receipt");
    assert!(error.contains("unknown kind 'mint_write_key'"), "{error}");
}

#[test]
fn absent_events_report_no_evidence() {
    for empty in [Value::Obj(Vec::new()), args(&[], &[], Vec::new())] {
        let receipt = run(&empty).expect("absent events receipt honestly");
        assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
        assert!(!as_bool(field(&receipt, "ok")));
        assert_eq!(as_str(field(&receipt, "status")), "no ledger evidence");
        assert_eq!(as_num(field(&receipt, "events_checked")), 0);
        assert_eq!(as_num(field(&receipt, "effects_applied")), 0);
        assert_eq!(as_num(field(&receipt, "replays")), 0);
        assert_eq!(*field(&receipt, "first_reason"), Value::Null);
        assert!(as_array(field(&receipt, "refusals")).is_empty());
        assert!(!as_bool(field(&receipt, "checked")));
        assert!(as_bool(field(&receipt, "receipt_only")));
    }
}
