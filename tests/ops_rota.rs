//! F160 — receipt tests for the ops rota.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test tests/ops_rota.rs` as well as under `cargo test`. Three
//! receipts are graded: exercised runbooks counted against their
//! denominator, stale and unexercised runbooks flagged as gaps, and an
//! empty rota reported honestly instead of as ready.

#[allow(dead_code)]
#[path = "../src/ops_rota.rs"]
mod ops_rota;

use ops_rota::{
    REASON_STALE, REASON_UNEXERCISED, Runbook, SCHEMA, STALE_AFTER_MS, Value, readiness, run,
};

const NOW_MS: u64 = 1_800_000_000_000;

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing field {key} in {}", value.to_json()))
}

fn book(id: &str, exercised_at_ms: u64, steps: usize) -> Runbook {
    Runbook {
        id: id.to_string(),
        exercised_at_ms,
        steps,
    }
}

fn book_value(id: &str, exercised_at_ms: u64, steps: u64) -> Value {
    Value::obj([
        ("id", Value::Str(id.to_string())),
        ("exercised_at_ms", Value::Num(exercised_at_ms)),
        ("steps", Value::Num(steps)),
    ])
}

fn row<'a>(receipt: &'a Value, index: usize) -> &'a Value {
    &field(receipt, "runbooks").as_arr().expect("runbooks array")[index]
}

/// Runbooks exercised inside the window are counted, with the denominator
/// stated beside the numerator, and `run` agrees with `readiness`.
#[test]
fn exercised_runbooks_are_counted() {
    let books = vec![
        book("db-failover", NOW_MS - 1_000, 5),
        book("queue-drain", NOW_MS - STALE_AFTER_MS, 7),
    ];
    let receipt = readiness(&books, NOW_MS);

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "now_ms"), &Value::Num(NOW_MS));
    assert_eq!(field(&receipt, "total"), &Value::Num(2));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(2));
    assert_eq!(field(&receipt, "exercised"), &Value::Num(2));
    assert_eq!(
        field(&receipt, "exercised_of_total"),
        &Value::Str("2/2".to_string())
    );
    assert_eq!(field(&receipt, "stale"), &Value::Num(0));
    assert_eq!(field(&receipt, "unexercised"), &Value::Num(0));
    assert_eq!(field(&receipt, "gaps"), &Value::Num(0));
    assert_eq!(field(&receipt, "total_steps"), &Value::Num(12));
    assert!(matches!(field(&receipt, "ready"), Value::Bool(true)));
    assert_eq!(field(&receipt, "claim"), &Value::Str("ready".to_string()));
    assert_eq!(field(&receipt, "reason"), &Value::Null);
    assert_eq!(
        field(&receipt, "exercised_ids"),
        &Value::Arr(vec![
            Value::Str("db-failover".to_string()),
            Value::Str("queue-drain".to_string()),
        ])
    );

    let via_run = run(&Value::obj([
        ("now_ms", Value::Num(NOW_MS)),
        (
            "runbooks",
            Value::Arr(vec![
                book_value("db-failover", NOW_MS - 1_000, 5),
                book_value("queue-drain", NOW_MS - STALE_AFTER_MS, 7),
            ]),
        ),
    ]))
    .expect("a well-formed rota runs");
    assert_eq!(field(&via_run, "exercised"), field(&receipt, "exercised"));
    assert_eq!(field(&via_run, "total"), field(&receipt, "total"));
    assert!(matches!(field(&via_run, "ready"), Value::Bool(true)));
}

/// A runbook exercised past the window is stale, and one never exercised
/// (`exercised_at_ms == 0`) is unexercised: both are named gaps, and the
/// counts still reconcile against the denominator.
#[test]
fn stale_and_unexercised_runbooks_are_flagged() {
    let books = vec![
        book("db-failover", NOW_MS - 1_000, 5),
        book("queue-drain", NOW_MS - STALE_AFTER_MS - 1, 7),
        book("never-drilled", 0, 3),
    ];
    let receipt = readiness(&books, NOW_MS);

    assert_eq!(field(&receipt, "total"), &Value::Num(3));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(3));
    assert_eq!(field(&receipt, "exercised"), &Value::Num(1));
    assert_eq!(
        field(&receipt, "exercised_of_total"),
        &Value::Str("1/3".to_string())
    );
    assert_eq!(field(&receipt, "stale"), &Value::Num(1));
    assert_eq!(field(&receipt, "unexercised"), &Value::Num(1));
    assert_eq!(field(&receipt, "gaps"), &Value::Num(2));
    assert_eq!(field(&receipt, "gap_count"), &Value::Num(2));
    assert!(matches!(field(&receipt, "ready"), Value::Bool(false)));
    assert_eq!(
        field(&receipt, "claim"),
        &Value::Str("not_ready_gaps_remain".to_string())
    );
    assert_eq!(
        field(&receipt, "stale_ids"),
        &Value::Arr(vec![Value::Str("queue-drain".to_string())])
    );
    assert_eq!(
        field(&receipt, "unexercised_ids"),
        &Value::Arr(vec![Value::Str("never-drilled".to_string())])
    );
    assert_eq!(
        field(&receipt, "gap_ids"),
        &Value::Arr(vec![
            Value::Str("queue-drain".to_string()),
            Value::Str("never-drilled".to_string()),
        ])
    );

    let fresh = row(&receipt, 0);
    assert_eq!(field(fresh, "status"), &Value::Str("exercised".to_string()));
    assert_eq!(field(fresh, "age_ms"), &Value::Num(1_000));
    assert_eq!(field(fresh, "gap_reason"), &Value::Null);

    let stale = row(&receipt, 1);
    assert_eq!(field(stale, "status"), &Value::Str("stale".to_string()));
    assert_eq!(field(stale, "age_ms"), &Value::Num(STALE_AFTER_MS + 1));
    assert_eq!(
        field(stale, "gap_reason"),
        &Value::Str(REASON_STALE.to_string())
    );

    let unexercised = row(&receipt, 2);
    assert_eq!(
        field(unexercised, "status"),
        &Value::Str("unexercised".to_string())
    );
    assert_eq!(field(unexercised, "age_ms"), &Value::Null);
    assert_eq!(
        field(unexercised, "gap_reason"),
        &Value::Str(REASON_UNEXERCISED.to_string())
    );
}

/// No runbooks supplied is `0/0`, never ready: the receipt says so by
/// name, and `run` on an empty rota agrees instead of inventing coverage.
#[test]
fn empty_rota_is_honest_not_ready() {
    let receipt = readiness(&[], NOW_MS);

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "total"), &Value::Num(0));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(0));
    assert_eq!(field(&receipt, "exercised"), &Value::Num(0));
    assert_eq!(
        field(&receipt, "exercised_of_total"),
        &Value::Str("0/0".to_string())
    );
    assert_eq!(field(&receipt, "stale"), &Value::Num(0));
    assert_eq!(field(&receipt, "unexercised"), &Value::Num(0));
    assert_eq!(field(&receipt, "gaps"), &Value::Num(0));
    assert_eq!(field(&receipt, "total_steps"), &Value::Num(0));
    assert!(matches!(field(&receipt, "ready"), Value::Bool(false)));
    assert_eq!(
        field(&receipt, "claim"),
        &Value::Str("no_runbooks".to_string())
    );
    assert!(
        field(&receipt, "reason")
            .as_str()
            .is_some_and(|reason| reason.contains("no runbooks")),
        "an empty rota must say why it is not ready"
    );
    assert_eq!(field(&receipt, "gap_ids"), &Value::Arr(vec![]));
    assert_eq!(field(&receipt, "runbooks"), &Value::Arr(vec![]));

    let via_run = run(&Value::obj([
        ("now_ms", Value::Num(NOW_MS)),
        ("runbooks", Value::Arr(vec![])),
    ]))
    .expect("an empty rota still returns a receipt");
    assert!(matches!(field(&via_run, "ready"), Value::Bool(false)));
    assert_eq!(
        field(&via_run, "exercised_of_total"),
        &Value::Str("0/0".to_string())
    );

    // A call with no caller-supplied time cannot claim freshness either.
    assert!(run(&Value::obj([("runbooks", Value::Arr(vec![]))])).is_err());
}
