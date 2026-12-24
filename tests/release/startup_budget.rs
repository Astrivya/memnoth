//! F153 — receipt tests for the startup-latency budget core.
//!
//! Compiled with plain `rustc --test` as well as under `cargo test`: the
//! module is pulled in by path, so no change to `src/lib.rs` is needed to run
//! these. Each test inspects the receipt returned by `run` and by the direct
//! `check` entry, because the receipt is the contract a caller actually sees.

#[allow(dead_code)]
#[path = "../../src/session/startup_budget.rs"]
mod startup_budget;

use std::collections::BTreeMap;

use startup_budget::{SCHEMA, Sample, Value, check, run};

fn samples(values: &[u64]) -> Vec<Sample> {
    values.iter().map(|ms| Sample::new(*ms)).collect()
}

fn args(values: &[u64], budget_ms: u64) -> Value {
    Value::Obj(BTreeMap::from([
        ("budget_ms".to_string(), Value::Num(budget_ms)),
        (
            "samples".to_string(),
            Value::Arr(values.iter().map(|ms| Value::Num(*ms)).collect()),
        ),
    ]))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing `{key}`"))
}

/// Under budget passes with its statistics: max and p50 are reported over an
/// explicit denominator, and the worst sample is named even though it fits.
#[test]
fn under_budget_passes_with_stats() {
    let direct = check(&samples(&[120, 80, 200]), 500);
    let receipt = run(&args(&[120, 80, 200], 500)).expect("valid samples produce a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "budget_ms"), &Value::Num(500));
    assert_eq!(field(&receipt, "sample_count"), &Value::Num(3));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(3));
    assert_eq!(field(&receipt, "max_ms"), &Value::Num(200));
    assert_eq!(field(&receipt, "p50_ms"), &Value::Num(120));
    assert_eq!(field(&receipt, "breach"), &Value::Bool(false));
    assert_eq!(field(&receipt, "passed"), &Value::Bool(true));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(true));
    assert_eq!(field(&receipt, "status"), &Value::Str("pass".to_string()));
    assert_eq!(field(&receipt, "worst_index"), &Value::Num(2));
    assert_eq!(field(&receipt, "worst_ms"), &Value::Num(200));
    assert_eq!(
        field(&receipt, "worst"),
        &Value::Obj(BTreeMap::from([
            ("index".to_string(), Value::Num(2)),
            ("startup_ms".to_string(), Value::Num(200)),
        ]))
    );
}

/// Over budget breaches on the maximum and names the worst sample: a healthy
/// p50 does not rescue a breached max, and the reason carries both numbers.
#[test]
fn over_budget_breaches_naming_worst() {
    let direct = check(&samples(&[120, 640, 200]), 500);
    let receipt = run(&args(&[120, 640, 200], 500)).expect("a breach still gets a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "budget_ms"), &Value::Num(500));
    assert_eq!(field(&receipt, "sample_count"), &Value::Num(3));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(3));
    assert_eq!(field(&receipt, "max_ms"), &Value::Num(640));
    assert_eq!(field(&receipt, "p50_ms"), &Value::Num(200));
    assert_eq!(field(&receipt, "breach"), &Value::Bool(true));
    assert_eq!(field(&receipt, "passed"), &Value::Bool(false));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(true));
    assert_eq!(field(&receipt, "status"), &Value::Str("breach".to_string()));
    assert_eq!(field(&receipt, "worst_index"), &Value::Num(1));
    assert_eq!(field(&receipt, "worst_ms"), &Value::Num(640));
    assert_eq!(
        field(&receipt, "worst"),
        &Value::Obj(BTreeMap::from([
            ("index".to_string(), Value::Num(1)),
            ("startup_ms".to_string(), Value::Num(640)),
        ]))
    );
    let reason = field(&receipt, "reason")
        .as_str()
        .expect("a breach names its reason");
    assert!(
        reason.contains("640"),
        "reason names the worst value: {reason}"
    );
    assert!(reason.contains("500"), "reason names the budget: {reason}");
    assert!(
        reason.contains("index 1"),
        "reason names the worst sample: {reason}"
    );
}

/// Empty evidence is honest unverified, never a pass: no samples means null
/// statistics over a zero denominator, and the receipt says so by name.
#[test]
fn empty_is_honest_unverified_never_passes() {
    let direct = check(&[], 500);
    let receipt = run(&args(&[], 500)).expect("empty evidence still gets a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "budget_ms"), &Value::Num(500));
    assert_eq!(field(&receipt, "sample_count"), &Value::Num(0));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(0));
    assert_eq!(field(&receipt, "max_ms"), &Value::Null);
    assert_eq!(field(&receipt, "p50_ms"), &Value::Null);
    assert_eq!(field(&receipt, "worst"), &Value::Null);
    assert_eq!(field(&receipt, "worst_index"), &Value::Null);
    assert_eq!(field(&receipt, "worst_ms"), &Value::Null);
    assert_eq!(field(&receipt, "breach"), &Value::Bool(false));
    assert_eq!(field(&receipt, "passed"), &Value::Bool(false));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(false));
    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("unverified".to_string())
    );
    let reason = field(&receipt, "reason")
        .as_str()
        .expect("an unverified receipt names its reason");
    assert!(
        reason.contains("unverified"),
        "reason says unverified: {reason}"
    );
    assert_eq!(field(&receipt, "samples"), &Value::Arr(Vec::new()));
}
