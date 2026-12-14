//! Focused receipt tests for the calls-left core (HA-30).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `calls_left` is exported from the library, this file
//! can switch to `use memnoth::calls_left::…` without changing a test body.
//! Every test reads the receipt returned by `run`, because the receipt is the
//! contract a caller actually sees. Per-call charges are test inputs supplied
//! by the caller, never values the module assumes.

#[path = "../src/calls_left.rs"]
mod calls_left;

use calls_left::{SCHEMA, calls_left, reconcile, run};
use serde_json::{Value, json};

fn args(balance_micros: u64, per_call_micros: u64, displayed: u64) -> Value {
    json!({
        "balance_micros": balance_micros,
        "per_call_micros": per_call_micros,
        "displayed": displayed,
    })
}

/// Exact division: the displayed count equals the ledger-derived count.
#[test]
fn exact_division_matches_ledger() {
    assert_eq!(calls_left(1_000, 250), 4);
    assert!(reconcile(4, 1_000, 250));
    let receipt = run(&args(1_000, 250, 4)).expect("exact division must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["balance_micros"], json!(1_000));
    assert_eq!(receipt["per_call_micros"], json!(250));
    assert_eq!(receipt["calls_left"], json!(4));
    assert_eq!(receipt["displayed"], json!(4));
    assert_eq!(receipt["reconciles"], json!(true));
    assert_eq!(receipt["mismatch"], json!(false));
    assert_eq!(receipt["per_call_known"], json!(true));
}

/// A zero per-call charge is honest zero, never an infinite allowance.
#[test]
fn zero_per_call_is_honest_zero() {
    assert_eq!(calls_left(1_000, 0), 0);
    assert!(reconcile(0, 1_000, 0));
    let receipt = run(&args(1_000, 0, 0)).expect("zero per-call must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["calls_left"], json!(0));
    assert_eq!(receipt["displayed"], json!(0));
    assert_eq!(receipt["reconciles"], json!(true));
    assert_eq!(receipt["mismatch"], json!(false));
    assert_eq!(receipt["per_call_known"], json!(false));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("infinite")),
        "a zero per-call charge must say why zero is reported"
    );
}

/// A displayed count the ledger cannot support is detected as a mismatch.
#[test]
fn mismatch_is_detected() {
    assert!(!reconcile(9, 1_000, 250));
    assert!(!reconcile(3, 1_000, 250));
    let receipt = run(&args(1_000, 250, 9)).expect("mismatch must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["calls_left"], json!(4));
    assert_eq!(receipt["displayed"], json!(9));
    assert_eq!(receipt["reconciles"], json!(false));
    assert_eq!(receipt["mismatch"], json!(true));
}
