//! Wave-6 F156 — receipt tests for the claim-revision alignment core.
//!
//! Compiled with plain `rustc --test` as well as under `cargo test`: the module
//! is pulled in by path, so no change to `src/lib.rs` is needed to run these.
//! Each test inspects the receipt returned by `run` and by the direct `check`
//! entry, because the receipt is the contract a caller actually sees.

#[allow(dead_code)]
#[path = "../src/claim_revision.rs"]
mod claim_revision;

use std::collections::BTreeMap;

use claim_revision::{Claim, Error, LaneReceipt, SCHEMA, Value, check, run};

fn entries(rows: &[(&str, u64, bool)]) -> Value {
    Value::Arr(
        rows.iter()
            .map(|(lane, revision, shipped)| {
                Value::Obj(BTreeMap::from([
                    ("lane".to_string(), Value::Str((*lane).to_string())),
                    ("revision".to_string(), Value::Num(*revision)),
                    ("shipped".to_string(), Value::Bool(*shipped)),
                ]))
            })
            .collect(),
    )
}

fn args(claims: &[(&str, u64, bool)], receipts: &[(&str, u64, bool)]) -> Value {
    Value::Obj(BTreeMap::from([
        ("claims".to_string(), entries(claims)),
        ("receipts".to_string(), entries(receipts)),
    ]))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing `{key}`"))
}

/// Aligned claims pass: each claim is backed at the same revision and shipped
/// state, and an unclaimed receipt is counted without becoming a claim.
#[test]
fn aligned_claims_pass() {
    let claims: [(&str, u64, bool); 2] = [("lane-a", 2, true), ("lane-b", 2, false)];
    let receipts: [(&str, u64, bool); 3] = [
        ("lane-a", 2, true),
        ("lane-b", 2, false),
        ("lane-c", 2, true),
    ];
    let expected = check(
        &claims
            .iter()
            .map(|(lane, revision, shipped)| Claim::new(*lane, *revision, *shipped))
            .collect::<Vec<Claim>>(),
        &receipts
            .iter()
            .map(|(lane, revision, shipped)| LaneReceipt::new(*lane, *revision, *shipped))
            .collect::<Vec<LaneReceipt>>(),
    );
    let receipt = run(&args(&claims, &receipts)).expect("valid entries produce a receipt");
    assert_eq!(expected, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "claim_count"), &Value::Num(2));
    assert_eq!(field(&receipt, "receipt_count"), &Value::Num(3));
    assert_eq!(field(&receipt, "backed_count"), &Value::Num(2));
    assert_eq!(field(&receipt, "refused_count"), &Value::Num(0));
    assert_eq!(field(&receipt, "unclaimed_receipt_count"), &Value::Num(1));
    assert_eq!(field(&receipt, "refusals"), &Value::Arr(Vec::new()));
    assert_eq!(field(&receipt, "passed"), &Value::Bool(true));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(true));
    assert_eq!(field(&receipt, "status"), &Value::Str("pass".to_string()));
    assert!(
        field(&receipt, "reason")
            .as_str()
            .is_some_and(|reason| reason.contains("2 of 2"))
    );
}

/// Stale, unbacked, mismatched, and repeated claims are named refusals;
/// structurally malformed input is an error naming its field and index.
#[test]
fn misaligned_claims_are_named_refusals() {
    let claims: [(&str, u64, bool); 4] = [
        ("stale", 2, true),
        ("missing", 2, true),
        ("flipped", 2, true),
        ("repeated", 2, true),
    ];
    let receipts: [(&str, u64, bool); 3] = [
        ("stale", 1, true),
        ("flipped", 2, false),
        ("repeated", 2, true),
    ];
    let receipt = run(&args(&claims, &receipts)).expect("a refusal is still a receipt");
    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("refused".to_string())
    );
    assert_eq!(field(&receipt, "passed"), &Value::Bool(false));
    assert_eq!(field(&receipt, "backed_count"), &Value::Num(1));
    assert_eq!(field(&receipt, "refused_count"), &Value::Num(3));

    let refusals = field(&receipt, "refusals")
        .as_array()
        .expect("each failure is named");
    assert_eq!(refusals.len(), 3);
    let kind_for = |lane: &str| -> Option<&str> {
        refusals
            .iter()
            .find(|row| row.get("lane") == Some(&Value::Str(lane.to_string())))
            .and_then(|row| row.get("kind"))
            .and_then(Value::as_str)
    };
    assert_eq!(kind_for("stale"), Some("stale_claim"));
    assert_eq!(kind_for("missing"), Some("unbacked_claim"));
    assert_eq!(kind_for("flipped"), Some("shipped_mismatch"));
    let stale = refusals
        .iter()
        .find(|row| row.get("lane") == Some(&Value::Str("stale".to_string())))
        .expect("stale lane is named");
    assert!(
        stale
            .get("reason")
            .and_then(Value::as_str)
            .is_some_and(|reason| reason.contains("revision"))
    );

    let duplicated = run(&args(
        &[("lane-a", 2, true), ("lane-a", 2, true)],
        &[("lane-a", 2, true)],
    ))
    .expect("a refusal is still a receipt");
    assert_eq!(
        field(&duplicated, "refusals")
            .as_array()
            .and_then(|rows| rows.first())
            .and_then(|row| row.get("kind")),
        Some(&Value::Str("duplicate_claim".to_string()))
    );

    let malformed = Value::Obj(BTreeMap::from([(
        "claims".to_string(),
        Value::Arr(vec![Value::Obj(BTreeMap::from([(
            "lane".to_string(),
            Value::Str("lane-a".to_string()),
        )]))]),
    )]));
    let error: Error = run(&malformed).expect_err("missing revision is refused, not defaulted");
    assert!(
        error.message().contains("claims"),
        "error names the field: {error}"
    );
    assert!(
        error.message().contains("revision"),
        "error names the key: {error}"
    );
    assert!(
        error.message().contains('0'),
        "error names the index: {error}"
    );
}

/// No claims align nothing: the receipt is honest unverifiability, and claims
/// with no receipts are refused as unbacked rather than assumed current.
#[test]
fn empty_claims_are_honest_unverified() {
    let direct = check(&[], &[LaneReceipt::new("lane-a", 2, true)]);
    let receipt = run(&args(&[], &[("lane-a", 2, true)])).expect("empty evidence gets a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "claim_count"), &Value::Num(0));
    assert_eq!(field(&receipt, "receipt_count"), &Value::Num(1));
    assert_eq!(field(&receipt, "backed_count"), &Value::Num(0));
    assert_eq!(field(&receipt, "refused_count"), &Value::Num(0));
    assert_eq!(field(&receipt, "unclaimed_receipt_count"), &Value::Num(1));
    assert_eq!(field(&receipt, "refusals"), &Value::Arr(Vec::new()));
    assert_eq!(field(&receipt, "passed"), &Value::Bool(false));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(false));
    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("unverified".to_string())
    );
    assert!(
        field(&receipt, "reason")
            .as_str()
            .is_some_and(|reason| reason.contains("unverified"))
    );

    let unbacked = run(&args(&[("lane-a", 2, true)], &[])).expect("missing receipts are named");
    assert_eq!(
        field(&unbacked, "status"),
        &Value::Str("refused".to_string())
    );
    assert_eq!(
        field(&unbacked, "refusals")
            .as_array()
            .and_then(|rows| rows.first())
            .and_then(|row| row.get("kind")),
        Some(&Value::Str("unbacked_claim".to_string()))
    );
}
