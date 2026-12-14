//! Receipt tests for the procurement-kit readiness scorer (F170).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once the module is exported from the library, this file
//! can switch to `use memnoth::procurement_kit::…` without changing a test
//! body. Every test reads the receipt returned by `run` and `readiness`,
//! because the receipt is the contract a caller actually sees: an answer
//! counts only when its evidence is present and dated, and every answer
//! that does not count is named in `gaps`.

#[path = "../src/procurement_kit.rs"]
mod procurement_kit;

use procurement_kit::{Answer, REASON_DATED_EVIDENCE, SCHEMA, readiness, run};
use serde_json::{Value, json};

/// Dated evidence resolves: the answer counts, `gaps` is empty, the kit is
/// ready, and the receipt keeps the evidence artefact and its date on record.
#[test]
fn dated_evidence_resolves_the_answer() {
    let answers = vec![
        Answer::new(
            "Do you encrypt data at rest?",
            Some("encryption-policy.pdf".to_string()),
            true,
        ),
        Answer::new(
            "Is access to production logged?",
            Some("access-log-sample-2026-11.csv".to_string()),
            true,
        ),
    ];

    let direct = readiness(&answers);
    assert_eq!(direct["schema"], json!(SCHEMA));
    assert_eq!(direct["total"], json!(2));
    assert_eq!(direct["resolved"], json!(2));
    assert_eq!(direct["unresolved"], json!(0));
    assert_eq!(direct["gaps"], json!([]));
    assert_eq!(direct["ready"], json!(true));
    assert_eq!(direct["answers"][0]["status"], json!("resolved"));
    assert_eq!(direct["answers"][0]["reason"], json!(REASON_DATED_EVIDENCE));
    assert_eq!(
        direct["answers"][0]["evidence"],
        json!("encryption-policy.pdf")
    );
    assert_eq!(direct["answers"][0]["dated"], json!(true));

    let receipt = run(&json!({
        "answers": [
            {
                "question": "Do you encrypt data at rest?",
                "evidence": "encryption-policy.pdf",
                "dated": true
            },
            {
                "question": "Is access to production logged?",
                "evidence": "access-log-sample-2026-11.csv",
                "dated": true
            }
        ]
    }))
    .expect("dated evidence must produce a receipt");
    assert_eq!(receipt, direct);
}

/// Undated evidence is a gap: an artefact with no date resolves nothing, is
/// named in `gaps`, and the reason says which half of the rule failed.
#[test]
fn undated_evidence_is_a_gap() {
    let answers = vec![Answer::new(
        "Do you encrypt data at rest?",
        Some("encryption-policy.pdf".to_string()),
        false,
    )];

    let direct = readiness(&answers);
    assert_eq!(direct["schema"], json!(SCHEMA));
    assert_eq!(direct["total"], json!(1));
    assert_eq!(direct["resolved"], json!(0));
    assert_eq!(direct["unresolved"], json!(1));
    assert_eq!(direct["gaps"], json!(["Do you encrypt data at rest?"]));
    assert_eq!(direct["ready"], json!(false));
    assert_eq!(direct["answers"][0]["status"], json!("gap"));
    assert_eq!(direct["answers"][0]["reason"], json!("undated_evidence"));
    assert_eq!(direct["answers"][0]["dated"], json!(false));

    let receipt: Value = run(&json!({
        "answers": [
            {
                "question": "Do you encrypt data at rest?",
                "evidence": "encryption-policy.pdf",
                "dated": false
            }
        ]
    }))
    .expect("undated evidence must produce a receipt");
    assert_eq!(receipt, direct);
    assert_eq!(
        receipt["gaps"],
        json!(["Do you encrypt data at rest?"]),
        "the unresolved question is named in gaps, not dropped"
    );
}

/// Missing evidence is a gap even when the answer claims a date: a date with
/// no artefact behind it resolves nothing, whether the evidence is absent,
/// null or blank.
#[test]
fn missing_evidence_is_a_gap_even_when_dated() {
    let receipt = run(&json!({
        "answers": [
            {
                "question": "Do you encrypt data at rest?",
                "evidence": null,
                "dated": true
            },
            {
                "question": "Is access to production logged?",
                "dated": true
            },
            {
                "question": "Do you test restores?",
                "evidence": "   ",
                "dated": true
            }
        ]
    }))
    .expect("missing evidence must produce a receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["total"], json!(3));
    assert_eq!(receipt["resolved"], json!(0));
    assert_eq!(receipt["unresolved"], json!(3));
    assert_eq!(receipt["ready"], json!(false));
    assert_eq!(
        receipt["gaps"],
        json!([
            "Do you encrypt data at rest?",
            "Is access to production logged?",
            "Do you test restores?"
        ]),
        "every question without evidence is named in gaps, in order"
    );
    for answer in receipt["answers"].as_array().expect("answers array") {
        assert_eq!(answer["status"], json!("gap"));
        assert_eq!(answer["reason"], json!("missing_evidence"));
        assert_eq!(answer["resolved"], json!(false));
    }
}
