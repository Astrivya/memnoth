//! Wave-6 F07 — receipt checks for epistemic calibration.
//!
//! Pure, in-process checks: no network, model or filesystem. The module is
//! included by path so this test needs no `lib.rs` wiring; the one-line
//! registration diff is reported separately. Every test reads the receipt
//! returned by `run`, because that receipt is what a caller actually sees.

#[path = "../src/epistemic_calibration.rs"]
mod epistemic_calibration;

use epistemic_calibration::{SCHEMA, run};
use serde_json::json;

fn winning_samples() -> serde_json::Value {
    json!({
        "samples": [
            { "asserted": 0.9, "calibrated": 0.6, "outcome": false },
            { "asserted": 0.8, "calibrated": 0.5, "outcome": false },
            { "asserted": 0.1, "calibrated": 0.3, "outcome": true },
            { "asserted": 0.2, "calibrated": 0.4, "outcome": true },
        ],
    })
}

/// Pass: the calibrated series scores lower than the asserted series, so the
/// receipt reports `beats` with both mean scores present.
#[test]
fn receipt_calibration_beats_asserted() {
    let receipt = run(&winning_samples()).expect("samples must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["empty"], json!(false));
    assert_eq!(receipt["sample_count"], json!(4_u64));
    assert_eq!(receipt["verdict"], json!("beats"));
    let asserted = receipt["asserted_brier"].as_f64().expect("numeric score");
    let calibrated = receipt["calibrated_brier"].as_f64().expect("numeric score");
    assert!(
        calibrated < asserted,
        "{calibrated} must be below {asserted}"
    );
}

/// Named refusal: an out-of-range confidence, a non-boolean outcome and a
/// missing field are each refused instead of being scored.
#[test]
fn receipt_invalid_samples_are_refused() {
    for bad in [
        json!({ "samples": [{ "asserted": 1.5, "calibrated": 0.5, "outcome": true }] }),
        json!({ "samples": [{ "asserted": 0.5, "calibrated": -0.1, "outcome": true }] }),
        json!({ "samples": [{ "asserted": 0.5, "calibrated": 0.5, "outcome": "yes" }] }),
        json!({ "samples": [{ "asserted": 0.5, "outcome": true }] }),
        json!({ "samples": [{ "asserted": 0.5, "calibrated": 0.5, "outcome": null }] }),
    ] {
        let err = run(&bad).expect_err("invalid sample must be refused");
        assert!(
            err.to_string().contains("samples[0]"),
            "refusal must name the sample: {err}"
        );
    }
    assert!(run(&json!({})).is_err(), "missing samples must be refused");
}

/// Honest empty: no samples means both mean scores are null and the verdict is
/// `report-only`; no win is claimed from an empty set.
#[test]
fn receipt_empty_samples_are_honest() {
    let receipt = run(&json!({ "samples": [] })).expect("empty set must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["empty"], json!(true));
    assert_eq!(receipt["sample_count"], json!(0_u64));
    assert!(receipt["asserted_brier"].is_null());
    assert!(receipt["calibrated_brier"].is_null());
    assert_eq!(receipt["verdict"], json!("report-only"));
}
