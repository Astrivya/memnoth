//! F124 conformance verb receipts — three honest gate states.
//!
//! The module under test is `src/symbol_conformance_verb.rs`, included by path
//! so these receipts run without editing `src/lib.rs`. The reference and broken
//! cases go through `run`, which answers every case via the real
//! `memnoth_engine::interchange` schema; the partial case exercises `grade`
//! directly. No model, network, clock or vault write is involved.

#[path = "../../src/code/symbol_conformance_verb.rs"]
mod symbol_conformance_verb;

use serde_json::{Value, json};
use symbol_conformance_verb::{
    CaseVerdict, ConformanceArgs, ConformanceCase, ConformanceSubject, cases, grade, run,
};

/// A record that satisfies every hand-written case, written from the schema.
fn conforming_record() -> Value {
    json!({
        "external_id": "fixture:fact-1",
        "kind": "fact",
        "content": "the build is green",
        "subject": null,
        "confidence": 0.9,
        "valid_from_ms": 1_700_000_000_000i64,
        "valid_to_ms": null,
        "recorded_at_ms": 1_700_000_001_000i64,
        "invalidated_at_ms": null,
        "provenance": { "actor": "fixture", "source_ref": "unit-test" },
        "supersedes": [],
        "extensions": {}
    })
}

/// A subject that answers every case with the hand-written schema value.
struct ReferenceSubject;

impl ConformanceSubject for ReferenceSubject {
    fn answer(&self, case: &ConformanceCase) -> CaseVerdict {
        CaseVerdict::Known(case.expect.clone())
    }
}

/// Receipt 1 — the reference implementation passes every case with full
/// denominators, and no case carries a failure reason.
#[test]
fn reference_impl_passes_with_full_denominators() {
    let graded = grade(&ReferenceSubject, &cases());
    assert!(graded.may_pass(), "a fully graded, clean run may pass");
    assert!(
        graded.summary().contains("gate=pass"),
        "summary: {}",
        graded.summary()
    );

    let args = ConformanceArgs {
        records: vec![conforming_record()],
        deny_markers: Vec::new(),
        source: Some("fixture".to_string()),
    };
    let receipt = run(&args).expect("conformance run");
    let total = receipt["cases"].as_u64().expect("case count");

    assert_eq!(receipt["schema"], json!("mn-interchange-conformance/1"));
    assert_eq!(receipt["gate"], json!("pass"));
    assert_eq!(receipt["failed"], json!(0));
    assert_eq!(receipt["unknown"], json!(0));
    assert_eq!(receipt["passed"].as_u64(), Some(total));
    assert_eq!(receipt["denominator"]["total"].as_u64(), Some(total));
    assert_eq!(receipt["denominator"]["determinate"].as_u64(), Some(total));
    assert_eq!(receipt["denominator"]["coverage"], json!(1.0));
    assert_eq!(receipt["records_supplied"], json!(1));
    assert_eq!(receipt["source"], json!("fixture"));

    let results = receipt["results"].as_array().expect("per-case results");
    assert_eq!(results.len() as u64, total);
    for row in results {
        assert_eq!(row["status"], json!("pass"), "row: {row}");
        assert_eq!(row["reason"], json!(""), "a pass carries no reason: {row}");
    }
}

/// Receipt 2 — a broken record fails the window case and the receipt says why,
/// with the exact expected/observed pair. A failed gate is never softened.
#[test]
fn broken_impl_fails_with_a_reason() {
    let mut record = conforming_record();
    record["valid_to_ms"] = json!(1_600_000_000_000i64); // ends before it starts
    let args = ConformanceArgs {
        records: vec![record],
        ..ConformanceArgs::default()
    };

    let receipt = run(&args).expect("conformance run");
    assert_eq!(receipt["gate"], json!("fail"));
    assert!(receipt["failed"].as_u64().unwrap_or(0) >= 1);
    assert_eq!(receipt["unknown"], json!(0));
    assert_eq!(
        receipt["denominator"]["determinate"].as_u64(),
        Some(receipt["cases"].as_u64().unwrap())
    );

    let window = receipt["results"]
        .as_array()
        .expect("per-case results")
        .iter()
        .find(|row| row["id"] == json!("record/valid-window"))
        .expect("the window case was graded");
    assert_eq!(window["status"], json!("fail"));
    assert_eq!(window["expected"], json!(true));
    assert_eq!(window["observed"], json!(false));
    let reason = window["reason"].as_str().expect("failure reason");
    assert!(reason.contains("record/valid-window"), "reason: {reason}");
    assert!(reason.contains("observed false"), "reason: {reason}");
}

/// A subject that cannot answer one case: still a receipt, but its gate is
/// `unknown` and its denominators expose the missing case.
struct PartialSubject;

impl ConformanceSubject for PartialSubject {
    fn answer(&self, case: &ConformanceCase) -> CaseVerdict {
        if case.id == "record/kind" {
            CaseVerdict::Unknown("kind oracle unavailable".to_string())
        } else {
            CaseVerdict::Known(case.expect.clone())
        }
    }
}

/// Receipt 3 — absence and partial knowledge are reported as `unknown`, never
/// promoted to `pass`, and the denominator shows what was actually determinate.
#[test]
fn unknown_is_honest() {
    let empty = run(&ConformanceArgs::default()).expect("conformance run");
    let total = empty["cases"].as_u64().expect("case count");
    assert_eq!(empty["gate"], json!("unknown"));
    assert_eq!(empty["passed"], json!(0));
    assert_eq!(empty["failed"], json!(0));
    assert_eq!(empty["unknown"].as_u64(), Some(total));
    assert_eq!(empty["denominator"]["determinate"], json!(0));
    assert_eq!(empty["denominator"]["coverage"], json!(0.0));
    for row in empty["results"].as_array().expect("per-case results") {
        assert_eq!(row["status"], json!("unknown"), "row: {row}");
        assert!(
            row["reason"]
                .as_str()
                .unwrap_or("")
                .contains("no records supplied"),
            "row: {row}"
        );
    }

    let graded = grade(&PartialSubject, &cases());
    assert!(!graded.may_pass(), "a run with a gap may not pass");
    assert!(
        graded.summary().contains("gate=unknown"),
        "summary: {}",
        graded.summary()
    );
    let value = symbol_conformance_verb::receipt_value(&graded, &ConformanceArgs::default());
    assert_eq!(value["gate"], json!("unknown"));
    assert_eq!(value["passed"], json!(7));
    assert_eq!(value["failed"], json!(0));
    assert_eq!(value["unknown"], json!(1));
    assert_eq!(value["denominator"]["total"], json!(8));
    assert_eq!(value["denominator"]["determinate"], json!(7));
    assert_ne!(value["gate"], json!("pass"), "a gap must not become a pass");
}
