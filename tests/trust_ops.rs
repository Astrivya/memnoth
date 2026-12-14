//! Receipt tests for the trust-operations pack.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Every test reads the receipt returned by `readiness` or
//! `run`, because the receipt — covered, missing, denominator — is the
//! contract a caller actually sees. No covered control may be claimed from
//! absent evidence, and the counts must reconcile in every receipt.

#[path = "../src/trust_ops.rs"]
mod trust_ops;

use serde_json::{Value, json};
use trust_ops::{Control, EXPECTED_CONTROL_IDS, SCHEMA, readiness, run};

fn covered(id: &str) -> Control {
    Control {
        id: id.to_string(),
        evidence: Some(format!("evidence/{id}")),
        reviewed_at_ms: 1_800_000_000_000,
    }
}

fn unevidenced(id: &str) -> Control {
    Control {
        id: id.to_string(),
        evidence: None,
        reviewed_at_ms: 1_800_000_000_000,
    }
}

/// Covered counted: a control with a real evidence pointer is counted in
/// `covered`, named in `covered_ids`, and carries the denominator beside it.
#[test]
fn covered_controls_are_counted() {
    let receipt = readiness(&[covered("soc2-readiness"), covered("dpa-schedule")]);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["covered"], json!(2));
    assert_eq!(receipt["missing"], json!(0));
    assert_eq!(receipt["total"], json!(2));
    assert_eq!(receipt["denominator"], json!(2));
    assert_eq!(receipt["covered_of_total"], json!("2/2"));
    assert_eq!(
        receipt["covered_ids"],
        json!(["soc2-readiness", "dpa-schedule"])
    );
    assert_eq!(receipt["missing_ids"], json!([]));
    assert_eq!(receipt["gaps"], json!([]));
    assert_eq!(receipt["ready"], json!(true));
    assert_eq!(receipt["claim"], json!("ready"));

    // The same receipt arrives through the CLI-shaped entry point.
    let via_run = run(&json!({
        "controls": [
            {"id": "soc2-readiness", "evidence": "evidence/soc2", "reviewed_at_ms": 1_800_000_000_000_i64},
            {"id": "dpa-schedule", "evidence": "evidence/dpa", "reviewed_at_ms": 1_800_000_000_000_i64}
        ]
    }))
    .expect("covered controls must produce a receipt");
    assert_eq!(via_run["covered"], json!(2));
    assert_eq!(via_run["covered_of_total"], json!("2/2"));
    assert_eq!(via_run["ready"], json!(true));
}

/// Missing evidence is a gap: absent, empty and blank-whitespace evidence
/// all land in `missing_ids`/`gaps` with a named reason, and the pack is
/// never claimed ready while any gap remains.
#[test]
fn missing_evidence_is_a_gap() {
    let blank = Control {
        id: "pen-test-cadence".to_string(),
        evidence: Some("   ".to_string()),
        reviewed_at_ms: 1_800_000_000_000,
    };
    let empty = Control {
        id: "vuln-disclosure".to_string(),
        evidence: Some(String::new()),
        reviewed_at_ms: 0,
    };
    let receipt = readiness(&[
        covered("soc2-readiness"),
        unevidenced("dpa-schedule"),
        blank,
        empty,
    ]);
    assert_eq!(receipt["covered"], json!(1));
    assert_eq!(receipt["missing"], json!(3));
    assert_eq!(
        receipt["missing_ids"],
        json!(["dpa-schedule", "pen-test-cadence", "vuln-disclosure"])
    );
    let gaps = receipt["gaps"].as_array().expect("gaps is an array");
    assert_eq!(gaps.len(), 3);
    for gap in gaps {
        assert_eq!(gap["reason"], json!("missing_evidence"));
    }
    assert_eq!(gaps[0]["id"], json!("dpa-schedule"));
    assert_eq!(gaps[0]["evidence"], Value::Null);
    assert_eq!(receipt["ready"], json!(false));
    assert_eq!(receipt["claim"], json!("not_ready_gaps_remain"));

    // Absent evidence through `run` is a gap row, not a parse error, and the
    // expected pack with no controls supplied is all gaps, never a claim.
    let via_run = run(&json!({
        "controls": [{"id": "incident-runbooks", "reviewed_at_ms": 1_800_000_000_000_i64}]
    }))
    .expect("missing evidence must still produce a receipt");
    assert_eq!(via_run["missing"], json!(1));
    assert_eq!(via_run["missing_ids"], json!(["incident-runbooks"]));
    assert_eq!(via_run["claim"], json!("not_ready_gaps_remain"));

    let default_pack = run(&json!({})).expect("empty args must produce a receipt");
    assert_eq!(default_pack["total"], json!(EXPECTED_CONTROL_IDS.len()));
    assert_eq!(default_pack["covered"], json!(0));
    assert_eq!(default_pack["missing"], json!(EXPECTED_CONTROL_IDS.len()));
    assert_eq!(default_pack["ready"], json!(false));
}

/// Counts reconcile: covered + missing == total == denominator, the id and
/// row lists partition exactly, and the empty pack reconciles at 0/0 without
/// ever claiming readiness.
#[test]
fn counts_reconcile() {
    let controls = vec![
        covered("soc2-readiness"),
        covered("pen-test-cadence"),
        unevidenced("dpa-schedule"),
        covered("vuln-disclosure"),
        unevidenced("incident-runbooks"),
    ];
    let receipt = readiness(&controls);
    let covered_count = receipt["covered"].as_u64().expect("covered is a number");
    let missing_count = receipt["missing"].as_u64().expect("missing is a number");
    let total = receipt["total"].as_u64().expect("total is a number");
    assert_eq!(covered_count + missing_count, total);
    assert_eq!(total, controls.len() as u64);
    assert_eq!(receipt["denominator"], json!(total));
    assert_eq!(
        receipt["covered_of_total"],
        json!(format!("{covered_count}/{total}"))
    );
    assert_eq!(
        receipt["covered_ids"]
            .as_array()
            .expect("covered_ids")
            .len() as u64,
        covered_count
    );
    assert_eq!(
        receipt["missing_ids"]
            .as_array()
            .expect("missing_ids")
            .len() as u64,
        missing_count
    );
    assert_eq!(
        receipt["gaps"].as_array().expect("gaps").len() as u64,
        missing_count
    );
    assert_eq!(
        receipt["controls"].as_array().expect("controls").len() as u64,
        total
    );
    // Every supplied control appears exactly once across the partition.
    let mut partitioned: Vec<&str> = receipt["covered_ids"]
        .as_array()
        .expect("covered_ids")
        .iter()
        .chain(receipt["missing_ids"].as_array().expect("missing_ids"))
        .map(|id| id.as_str().expect("id is a string"))
        .collect();
    partitioned.sort_unstable();
    let mut supplied: Vec<&str> = controls.iter().map(|c| c.id.as_str()).collect();
    supplied.sort_unstable();
    assert_eq!(partitioned, supplied);

    let empty = readiness(&[]);
    assert_eq!(empty["total"], json!(0));
    assert_eq!(empty["covered"], json!(0));
    assert_eq!(empty["missing"], json!(0));
    assert_eq!(empty["covered_of_total"], json!("0/0"));
    assert_eq!(empty["coverage_ratio"], json!(0.0));
    assert_eq!(empty["ready"], json!(false));
    assert_eq!(empty["claim"], json!("not_ready_gaps_remain"));
}
