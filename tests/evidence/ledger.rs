//! F118 — receipt tests for the hosted metering credits ledger v2.
//!
//! The three guarantees under test are the liability invariant: a replayed
//! debit is counted once, a refund voids the spend it names, and a debit
//! that would take the balance negative is refused by ref. The module is
//! included by path so these tests compile with a plain `rustc --test` as
//! well as under `cargo test`. No existing crate file is modified.

// The tests apply the ledger directly; the reporting path is compiled here
// too, so allow dead code for the parts this file does not call.
#[allow(dead_code)]
#[path = "../../src/evidence/ledger.rs"]
mod ledger;

use ledger::{Entry, Value, apply, run};

fn entry(ref_id: &str, micros: i64, kind: &str) -> Entry {
    Entry::new(ref_id, micros, kind)
}

/// The same entries as a `run` input object, for receipt assertions.
fn run_input(entries: &[Entry]) -> Value {
    Value::Obj(vec![(
        "entries".to_owned(),
        Value::Arr(
            entries
                .iter()
                .map(|entry| {
                    Value::Obj(vec![
                        ("ref_id".to_owned(), Value::Str(entry.ref_id.clone())),
                        ("micros".to_owned(), Value::Num(entry.micros)),
                        ("kind".to_owned(), Value::Str(entry.kind.clone())),
                    ])
                })
                .collect(),
        ),
    )])
}

#[test]
fn replay_inert_same_ref_twice_counts_once() {
    let entries = vec![
        entry("grant-1", 1_000, "grant"),
        entry("call-1", 200, "debit"),
        // The same admitted debit delivered again: a retry, not new spend.
        entry("call-1", 200, "debit"),
    ];

    assert_eq!(
        apply(&entries),
        Ok(800),
        "a replayed debit must be summed once per ref_id"
    );

    let receipt = run(&run_input(&entries)).expect("the replayed ledger applies");
    let receipt = receipt.to_json_string();
    assert!(
        receipt.contains("\"balance\":800"),
        "receipt must state the once-counted balance: {receipt}"
    );
    assert!(
        receipt.contains("\"replayed\":1"),
        "receipt must count the inert replay: {receipt}"
    );
}

#[test]
fn refund_voids_spend() {
    let entries = vec![
        entry("grant-1", 1_000, "grant"),
        entry("call-1", 200, "debit"),
        // The refund names the debit it voids by sharing its ref.
        entry("call-1", 200, "refund"),
    ];

    assert_eq!(
        apply(&entries),
        Ok(1_000),
        "voiding the only spend must restore the granted balance"
    );

    let receipt = run(&run_input(&entries)).expect("the refunded ledger applies");
    let receipt = receipt.to_json_string();
    assert!(
        receipt.contains("\"voided_refs\":[\"call-1\"]"),
        "receipt must name the voided debit ref: {receipt}"
    );
}

#[test]
fn negative_balance_refused_naming_ref() {
    let entries = vec![
        entry("grant-1", 100, "grant"),
        entry("call-9", 200, "debit"),
    ];

    let error = apply(&entries).expect_err("a debit past the balance must be refused");
    assert!(
        error.contains("call-9"),
        "the refusal must name the debit ref, got: {error}"
    );
    assert!(
        error.contains("negative"),
        "the refusal must state the invariant, got: {error}"
    );
}
