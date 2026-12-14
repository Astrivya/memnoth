//! HA-54 — receipt tests for the startup-performance trace core.
//!
//! Compiled with plain `rustc --test` as well as under `cargo test`: the
//! module is pulled in by path, so no change to `src/lib.rs` is needed to run
//! these. Each test inspects the receipt returned by `run` and by the direct
//! `check` entry, because the receipt is the contract a caller actually sees.

#[allow(dead_code)]
#[path = "../src/startup_trace.rs"]
mod startup_trace;

use std::collections::BTreeMap;

use startup_trace::{SCHEMA, Segment, Value, check, run};

fn budgets(entries: &[(&str, u64)]) -> Vec<(String, u64)> {
    entries
        .iter()
        .map(|(name, budget_ms)| ((*name).to_string(), *budget_ms))
        .collect()
}

fn args(segments: &[(&str, u64)], entries: &[(&str, u64)]) -> Value {
    Value::Obj(BTreeMap::from([
        (
            "segments".to_string(),
            Value::Arr(
                segments
                    .iter()
                    .map(|(name, ms)| {
                        Value::Obj(BTreeMap::from([
                            ("name".to_string(), Value::Str((*name).to_string())),
                            ("ms".to_string(), Value::Num(*ms)),
                        ]))
                    })
                    .collect(),
            ),
        ),
        (
            "budgets".to_string(),
            Value::Arr(
                entries
                    .iter()
                    .map(|(name, budget_ms)| {
                        Value::Obj(BTreeMap::from([
                            ("name".to_string(), Value::Str((*name).to_string())),
                            ("budget_ms".to_string(), Value::Num(*budget_ms)),
                        ]))
                    })
                    .collect(),
            ),
        ),
    ]))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing `{key}`"))
}

/// Every segment inside its fixture-named budget passes, and the receipt
/// carries the summed `total_ms` over an explicit denominator.
#[test]
fn all_within_budgets_passes_with_total() {
    let segments = vec![
        Segment::new("parse", 40),
        Segment::new("registry", 30),
        Segment::new("ctx", 50),
    ];
    let named = budgets(&[("parse", 100), ("registry", 100), ("ctx", 100)]);
    let direct = check(&segments, &named);
    let receipt = run(&args(
        &[("parse", 40), ("registry", 30), ("ctx", 50)],
        &[("parse", 100), ("registry", 100), ("ctx", 100)],
    ))
    .expect("valid segments produce a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "total_ms"), &Value::Num(120));
    assert_eq!(field(&receipt, "segment_count"), &Value::Num(3));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(3));
    assert_eq!(field(&receipt, "passed"), &Value::Bool(true));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(true));
    assert_eq!(field(&receipt, "status"), &Value::Str("pass".to_string()));
    assert_eq!(field(&receipt, "over_budget"), &Value::Arr(Vec::new()));
    assert_eq!(field(&receipt, "unbudgeted"), &Value::Arr(Vec::new()));
    assert_eq!(
        field(&receipt, "segments"),
        &Value::Arr(vec![
            Value::Obj(BTreeMap::from([
                ("name".to_string(), Value::Str("parse".to_string())),
                ("ms".to_string(), Value::Num(40)),
                ("budget_ms".to_string(), Value::Num(100)),
                ("status".to_string(), Value::Str("within".to_string())),
            ])),
            Value::Obj(BTreeMap::from([
                ("name".to_string(), Value::Str("registry".to_string())),
                ("ms".to_string(), Value::Num(30)),
                ("budget_ms".to_string(), Value::Num(100)),
                ("status".to_string(), Value::Str("within".to_string())),
            ])),
            Value::Obj(BTreeMap::from([
                ("name".to_string(), Value::Str("ctx".to_string())),
                ("ms".to_string(), Value::Num(50)),
                ("budget_ms".to_string(), Value::Num(100)),
                ("status".to_string(), Value::Str("within".to_string())),
            ])),
        ])
    );
}

/// An over-budget segment is named — with its measured and budgeted values —
/// and a segment with no named budget is named unbudgeted instead of being
/// silently ignored; neither lets the receipt pass.
#[test]
fn over_budget_segment_is_named() {
    let segments = vec![
        Segment::new("parse", 40),
        Segment::new("first_frame", 320),
        Segment::new("mystery_stage", 25),
    ];
    let named = budgets(&[("parse", 100), ("first_frame", 150)]);
    let direct = check(&segments, &named);
    let receipt = run(&args(
        &[("parse", 40), ("first_frame", 320), ("mystery_stage", 25)],
        &[("parse", 100), ("first_frame", 150)],
    ))
    .expect("a breach still gets a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "total_ms"), &Value::Num(385));
    assert_eq!(field(&receipt, "segment_count"), &Value::Num(3));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(3));
    assert_eq!(field(&receipt, "passed"), &Value::Bool(false));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(true));
    assert_eq!(field(&receipt, "status"), &Value::Str("breach".to_string()));
    assert_eq!(
        field(&receipt, "over_budget"),
        &Value::Arr(vec![Value::Str("first_frame".to_string())])
    );
    assert_eq!(
        field(&receipt, "unbudgeted"),
        &Value::Arr(vec![Value::Str("mystery_stage".to_string())])
    );
    let reason = field(&receipt, "reason")
        .as_str()
        .expect("a breach names its reason");
    assert!(
        reason.contains("first_frame"),
        "reason names the over-budget segment: {reason}"
    );
    assert!(reason.contains("320"), "reason names its ms: {reason}");
    assert!(reason.contains("150"), "reason names its budget: {reason}");
    assert!(
        reason.contains("mystery_stage"),
        "reason names the unbudgeted segment: {reason}"
    );
}

/// Empty evidence is honest unverified, never a pass: no segments means a
/// zero total over a zero denominator, and the receipt says so by name.
#[test]
fn empty_is_honest_unverified_never_passes() {
    let named = budgets(&[("parse", 100)]);
    let direct = check(&[], &named);
    let receipt = run(&args(&[], &[("parse", 100)])).expect("empty evidence still gets a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "total_ms"), &Value::Num(0));
    assert_eq!(field(&receipt, "segment_count"), &Value::Num(0));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(0));
    assert_eq!(field(&receipt, "segments"), &Value::Arr(Vec::new()));
    assert_eq!(
        field(&receipt, "budgets"),
        &Value::Arr(vec![Value::Obj(BTreeMap::from([
            ("name".to_string(), Value::Str("parse".to_string())),
            ("budget_ms".to_string(), Value::Num(100)),
        ]))])
    );
    assert_eq!(field(&receipt, "over_budget"), &Value::Arr(Vec::new()));
    assert_eq!(field(&receipt, "unbudgeted"), &Value::Arr(Vec::new()));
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
}
