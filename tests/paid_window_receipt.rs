//! Wave-6 P0-10 — three receipt tests for the CLI-side paid-window checker:
//! conforming paid and free-floor evidence, named refusals for a frozen unpaid
//! mandate, and an honest empty receipt when no mandate is supplied.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no shared file is changed.
//! Statuses, dates, seat counts and floors are caller-supplied data; nothing
//! is persisted or entitled here. This is a CLI-side receipt checker over
//! caller-supplied evidence, not the cloud enforcement path; it proves no gate
//! passed.

#[allow(dead_code)]
#[path = "../src/paid_window_receipt.rs"]
mod paid_window_receipt;

use paid_window_receipt::{SCHEMA, Value, run};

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

fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn b(value: bool) -> Value {
    Value::Bool(value)
}

fn n(value: u64) -> Value {
    Value::Num(value)
}

fn mandate(status: Option<&str>, window_open: bool, date_present: bool) -> Value {
    Value::Obj(vec![
        ("status".to_owned(), status.map(s).unwrap_or(Value::Null)),
        ("window_open".to_owned(), b(window_open)),
        ("date_present".to_owned(), b(date_present)),
    ])
}

fn args(
    mandate: Option<Value>,
    action: &str,
    seats_claimed: Option<u64>,
    floor: Option<u64>,
) -> Value {
    Value::Obj(vec![
        ("mandate".to_owned(), mandate.unwrap_or(Value::Null)),
        ("action".to_owned(), s(action)),
        (
            "seats_claimed".to_owned(),
            seats_claimed.map(n).unwrap_or(Value::Null),
        ),
        (
            "free_seat_floor".to_owned(),
            floor.map(n).unwrap_or(Value::Null),
        ),
    ])
}

#[test]
fn paid_window_and_free_floor_conform() {
    let active = run(&args(
        Some(mandate(Some("active"), true, false)),
        "write",
        None,
        None,
    ))
    .expect("an open paid window receipts");
    assert_eq!(as_str(field(&active, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-paid-window/1");
    assert!(as_bool(field(&active, "ok")));
    assert_eq!(as_str(field(&active, "status")), "conforms");
    assert_eq!(as_str(field(&active, "outcome")), "write_window_open");
    assert_eq!(*field(&active, "reason"), Value::Null);
    assert!(!as_bool(field(&active, "writes_paused")));
    assert_eq!(as_str(field(&active, "window_outcome")), "paid_status");
    assert!(as_bool(field(&active, "checked")));
    assert!(as_bool(field(&active, "receipt_only")));

    // A read is admitted even when the write window is paused: payment state
    // never hides existing data.
    let read = run(&args(
        Some(mandate(Some("expired"), false, false)),
        "read",
        None,
        None,
    ))
    .expect("a read under a frozen mandate receipts");
    assert!(as_bool(field(&read, "ok")));
    assert_eq!(
        as_str(field(&read, "outcome")),
        "read_independent_of_writes"
    );

    // No mandate at all is the free floor, not a debt.
    let floor = run(&args(
        Some(mandate(None, false, false)),
        "seat",
        Some(1),
        Some(1),
    ))
    .expect("a free-floor seat receipts");
    assert!(as_bool(field(&floor, "ok")));
    assert_eq!(as_str(field(&floor, "outcome")), "seat_floor");
    assert_eq!(as_num(field(&floor, "seats_allowed")), 1);
    assert_eq!(as_str(field(&floor, "window_outcome")), "free_floor");

    // A paid seat comes from the caller's plan count, not from a floor.
    let plan_seat = run(&args(
        Some(mandate(Some("active"), true, false)),
        "seat",
        Some(7),
        Some(1),
    ))
    .expect("a plan seat receipts");
    assert!(as_bool(field(&plan_seat, "ok")));
    assert_eq!(as_str(field(&plan_seat, "outcome")), "seat_from_plan");
    assert_eq!(as_num(field(&plan_seat, "seats_allowed")), 7);
}

#[test]
fn unpaid_mandate_is_frozen_by_name() {
    // Even a caller-claimed open window cannot give an unpaid status writes.
    for status in ["created", "expired", "a_status_from_a_future_provider"] {
        let frozen = run(&args(
            Some(mandate(Some(status), true, true)),
            "write",
            None,
            None,
        ))
        .expect("a frozen unpaid mandate still receipts");
        assert!(!as_bool(field(&frozen, "ok")), "{status}");
        assert_eq!(as_str(field(&frozen, "status")), "refused");
        assert_eq!(as_str(field(&frozen, "reason")), "unpaid_writes_paused");
        assert!(as_bool(field(&frozen, "writes_paused")));
        assert!(
            !as_bool(field(&frozen, "grace_date_promised")),
            "no date is promised to an unpaid status"
        );
        assert_eq!(as_str(field(&frozen, "window_outcome")), "unpaid_frozen");
    }

    // A frozen mandate may not claim seats above the caller's free floor.
    let seat = run(&args(
        Some(mandate(Some("created"), true, false)),
        "seat",
        Some(9),
        Some(2),
    ))
    .expect("an over-floor seat claim still receipts");
    assert!(!as_bool(field(&seat, "ok")));
    assert_eq!(as_str(field(&seat, "reason")), "seat_above_unpaid_floor");
    assert_eq!(as_num(field(&seat, "seats_allowed")), 2);

    // A paid status past its window closes sync with a different named reason.
    let sync = run(&args(
        Some(mandate(Some("cancelled"), false, true)),
        "sync_bytes",
        None,
        None,
    ))
    .expect("a closed sync window still receipts");
    assert!(!as_bool(field(&sync, "ok")));
    assert_eq!(as_str(field(&sync, "reason")), "write_window_closed");
    assert!(as_bool(field(&sync, "grace_date_promised")));

    let error = run(&args(
        Some(mandate(Some("active"), true, false)),
        "subscribe",
        None,
        None,
    ))
    .expect_err("an unknown action emits no receipt");
    assert!(error.contains("unknown action 'subscribe'"), "{error}");
}

#[test]
fn absent_mandate_reports_no_evidence() {
    for empty in [Value::Obj(Vec::new()), args(None, "write", None, None)] {
        let receipt = run(&empty).expect("an absent mandate receipts honestly");
        assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
        assert!(!as_bool(field(&receipt, "ok")));
        assert_eq!(as_str(field(&receipt, "status")), "no mandate evidence");
        assert_eq!(*field(&receipt, "outcome"), Value::Null);
        assert_eq!(*field(&receipt, "reason"), Value::Null);
        assert_eq!(*field(&receipt, "action"), Value::Null);
        assert!(!as_bool(field(&receipt, "writes_paused")));
        assert!(!as_bool(field(&receipt, "checked")));
        assert!(as_bool(field(&receipt, "receipt_only")));
    }
}
