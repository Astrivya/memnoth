//! Wave-6 F153 — receipt tests for the team-graph-sync round-trip proof core.
//!
//! Compiled with plain `rustc --test` as well as under `cargo test`: the module
//! is pulled in by path, so no change to `src/lib.rs` is needed to run these.
//! Each test inspects the receipt returned by `run` and by the direct `check`
//! entry, because the receipt is the contract a caller actually sees.

#[allow(dead_code)]
#[path = "../src/graph_sync_roundtrip.rs"]
mod graph_sync_roundtrip;

use std::collections::BTreeMap;

use graph_sync_roundtrip::{Error, Operation, SCHEMA, Value, check, run};

fn operations(pairs: &[(&str, &str)]) -> Vec<Operation> {
    pairs
        .iter()
        .map(|(id, kind)| Operation::new(*id, *kind))
        .collect()
}

fn args(pairs: &[(&str, &str)]) -> Value {
    Value::Obj(BTreeMap::from([(
        "operations".to_string(),
        Value::Arr(
            pairs
                .iter()
                .map(|(id, kind)| {
                    Value::Obj(BTreeMap::from([
                        ("id".to_string(), Value::Str((*id).to_string())),
                        ("kind".to_string(), Value::Str((*kind).to_string())),
                    ]))
                })
                .collect(),
        ),
    )]))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing `{key}`"))
}

/// A stable round trip passes: input order is canonicalised, the receipt
/// carries the canonical operation list and byte count, and `run` and `check`
/// return the same receipt.
#[test]
fn round_trip_passes_with_canonical_order() {
    let input = [("beta", "edge"), ("alpha", "node"), ("gamma", "node")];
    let direct = check(&operations(&input));
    let receipt = run(&args(&input)).expect("valid operations produce a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "operation_count"), &Value::Num(3));
    assert_eq!(field(&receipt, "round_trip_stable"), &Value::Bool(true));
    assert!(matches!(field(&receipt, "canonical_bytes"), Value::Num(n) if *n > 0));
    assert_eq!(field(&receipt, "refused"), &Value::Null);
    assert_eq!(field(&receipt, "passed"), &Value::Bool(true));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(true));
    assert_eq!(field(&receipt, "status"), &Value::Str("pass".to_string()));

    let canonical = field(&receipt, "operations")
        .as_array()
        .expect("a pass lists the canonical operations");
    let ids: Vec<&str> = canonical
        .iter()
        .map(|item| {
            item.get("id")
                .and_then(Value::as_str)
                .expect("each canonical operation has an id")
        })
        .collect();
    assert_eq!(
        ids,
        vec!["beta", "alpha", "gamma"],
        "ordered by kind then id: edge before node"
    );

    let reason = field(&receipt, "reason")
        .as_str()
        .expect("a pass names its reason");
    assert!(
        reason.contains("3"),
        "reason names the denominator: {reason}"
    );
}

/// A repeated identity is refused by name, and structurally malformed input
/// is an error that names the offending index.
#[test]
fn duplicate_identity_is_a_named_refusal() {
    let duplicates = [("shared", "node"), ("shared", "node")];
    let direct = check(&operations(&duplicates));
    let receipt = run(&args(&duplicates)).expect("a refusal is still a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("refused".to_string())
    );
    assert_eq!(field(&receipt, "passed"), &Value::Bool(false));
    assert_eq!(field(&receipt, "round_trip_stable"), &Value::Bool(false));
    assert_eq!(field(&receipt, "canonical_bytes"), &Value::Null);
    assert_eq!(field(&receipt, "operations"), &Value::Arr(Vec::new()));
    let refused = field(&receipt, "refused");
    assert_eq!(refused.get("id"), Some(&Value::Str("shared".to_string())));
    assert_eq!(refused.get("kind"), Some(&Value::Str("node".to_string())));
    let reason = field(&receipt, "reason")
        .as_str()
        .expect("a refusal names its reason");
    assert!(
        reason.contains("duplicate"),
        "reason names the cause: {reason}"
    );
    assert!(reason.contains("shared"), "reason names the id: {reason}");

    let malformed = Value::Obj(BTreeMap::from([(
        "operations".to_string(),
        Value::Arr(vec![Value::Obj(BTreeMap::new())]),
    )]));
    let error: Error = run(&malformed).expect_err("a missing id is refused, not defaulted");
    assert!(
        error.message().contains('0'),
        "error names the index: {error}"
    );
    assert!(
        error.message().contains("id"),
        "error names the field: {error}"
    );
}

/// No operations prove nothing: the receipt is honest unverifiability with
/// null statistics and no pass, never an empty success.
#[test]
fn empty_operations_are_honest_unverified() {
    let direct = check(&[]);
    let receipt = run(&args(&[])).expect("empty evidence still gets a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "operation_count"), &Value::Num(0));
    assert_eq!(field(&receipt, "canonical_bytes"), &Value::Null);
    assert_eq!(field(&receipt, "round_trip_stable"), &Value::Bool(false));
    assert_eq!(field(&receipt, "refused"), &Value::Null);
    assert_eq!(field(&receipt, "operations"), &Value::Arr(Vec::new()));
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
