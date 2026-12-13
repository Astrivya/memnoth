//! Receipt tests for the `mn calibration` wiring (F07).
//!
//! The module under test is included by path, together with the two pure cores
//! it wires, so these tests run before `lib.rs` declares `calibration_verb`.
//! Once wired, the path includes can become `use memnoth::calibration_verb::…`
//! without changing any test body. No model, no network, no writes: each test
//! grades the JSON receipt returned by `run`.

use serde_json::{Value, json};

#[path = "../src/calibration_verb.rs"]
pub mod calibration_verb;
#[path = "../src/confidence_calibration.rs"]
pub mod confidence_calibration;
#[path = "../src/outcome_learning.rs"]
pub mod outcome_learning;

use calibration_verb::{BIN_COUNT, CalibrationArgs, SCHEMA, run};

/// A labelled set with `correct` true outcomes out of `n`, all claiming the
/// same `confidence`. `outcome: null` rows are produced by `unlabelled_set`.
fn labelled_set(n: usize, correct: usize, confidence: f64, language: &str, class: &str) -> Value {
    Value::Array(
        (0..n)
            .map(|i| {
                json!({
                    "id": format!("o-{language}-{class}-{i}"),
                    "stratum": {"language": language, "query_class": class},
                    "predicted_confidence": confidence,
                    "outcome": i < correct,
                    "provenance": {
                        "recorded_by": "verifier",
                        "recorded_at": "t1",
                        "fixture": "labelled-v1"
                    }
                })
            })
            .collect(),
    )
}

fn perfect_outcome() -> Value {
    json!({
        "outcome": {
            "id": "cand-1",
            "score": 1.0,
            "procedure": {"name": "rotate", "steps": ["open", "rotate"]},
            "touched_paths": ["src/app.rs"],
            "failures": [],
            "provenance": {
                "session": "s-1", "task": "t-7", "actor": "agent-1",
                "source": "session-transcript", "recorded_at": 0
            },
            "scope": {"project": "alpha", "tags": []}
        },
        "verification": {"verifier": "ci", "checks": [], "at": 1}
    })
}

/// The reliability bins reconcile with the observed outcomes: the bin counts
/// and correct counts add back up to the receipt's totals, and the calibrating
/// stratum's empirical probability is the observed rate, not the claim.
#[test]
fn bins_reconcile_with_observed_outcomes() {
    let args = CalibrationArgs {
        labels: labelled_set(40, 36, 0.9, "rust", "exact"),
        outcomes: None,
    };
    let report = run(&args).expect("valid labelled input");

    assert_eq!(report["schema"], SCHEMA);
    assert_eq!(report["status"], "ok");
    let bins = report["bins"].as_array().expect("bins is an array");
    assert_eq!(bins.len(), BIN_COUNT);

    let count_sum: usize = bins
        .iter()
        .map(|b| b["count"].as_u64().expect("integer count") as usize)
        .sum();
    let correct_sum: usize = bins
        .iter()
        .map(|b| b["correct"].as_u64().expect("integer correct") as usize)
        .sum();
    assert_eq!(count_sum, 40);
    assert_eq!(correct_sum, 36);
    assert_eq!(
        count_sum,
        report["totals"]["labelled"]
            .as_u64()
            .expect("integer labelled") as usize
    );
    assert_eq!(
        correct_sum,
        report["totals"]["correct"]
            .as_u64()
            .expect("integer correct") as usize
    );
    assert_eq!(report["totals"]["unlabelled"], 0);

    // All 40 claims were 0.9, so they land in the ninth bin and that bin's
    // observed rate is the real correctness rate.
    let bin = &bins[BIN_COUNT - 1];
    assert_eq!(bin["count"], 40);
    assert_eq!(bin["correct"], 36);
    assert!((bin["observed_rate"].as_f64().unwrap() - 0.9).abs() < 1e-12);
    assert!((bin["mean_predicted"].as_f64().unwrap() - 0.9).abs() < 1e-12);

    // The calibration core's probability is the same observed rate and is
    // carried with its real denominator.
    let probability = &report["calibration"]["strata"][0]["outcome"]["Calibrated"]["probability"];
    assert!((probability["value"].as_f64().unwrap() - 0.9).abs() < 1e-12);
    assert_eq!(probability["correct"], 36);
    assert_eq!(probability["sample_size"], 40);
    assert_eq!(report["calibration"]["labelled_count"], 40);
}

/// Even a flawless outcome set is reported only: no procedure is promoted,
/// no confidence is written, and the receipt is stable across runs.
#[test]
fn report_only_never_promotes_confidence() {
    let args = CalibrationArgs {
        labels: labelled_set(40, 40, 1.0, "rust", "exact"),
        outcomes: Some(Value::Array(vec![perfect_outcome()])),
    };
    let report = run(&args).expect("valid labelled input");

    assert_eq!(report["report_only"], true);
    assert_eq!(report["promotion"], "none");
    assert_eq!(report["no_confidence_written"], true);
    assert_eq!(report["status"], "ok");
    assert_eq!(report["calibration"]["status"], "Full");

    // A score of 1.0 still yields a pending candidate, never an accepted one.
    assert_eq!(report["learning"]["promoted"], 0);
    assert_eq!(report["learning"]["pending"], 1);
    assert_eq!(report["learning"]["refused"], 0);
    assert!(!report.to_string().contains("Accepted"));

    // Report-only also means deterministic: a second run changes nothing.
    assert_eq!(report, run(&args).expect("second run"));
}

/// Empty (and fully unlabelled) input is honest: the receipt refuses to claim
/// calibration, carries no probability, and invents no counts.
#[test]
fn empty_input_is_honest() {
    let report = run(&CalibrationArgs {
        labels: json!([]),
        outcomes: None,
    })
    .expect("empty input is a receipt, not a crash");

    assert_eq!(report["status"], "refused");
    assert!(
        report["reason"]
            .as_str()
            .unwrap()
            .contains("no labelled observations")
    );
    assert_eq!(report["bins"].as_array().unwrap().len(), 0);
    assert_eq!(report["totals"]["observations"], 0);
    assert_eq!(report["totals"]["labelled"], 0);
    assert_eq!(report["totals"]["correct"], 0);
    assert!(report["calibration"].is_null());
    assert_eq!(report["promotion"], "none");
    assert_eq!(report["no_confidence_written"], true);

    // A pile of unlabelled rows is not evidence either.
    let unlabelled = json!([{
        "id": "u-1",
        "stratum": {"language": "python", "query_class": "likely"},
        "predicted_confidence": 0.99,
        "outcome": null,
        "provenance": {"recorded_by": "importer", "recorded_at": "t2", "fixture": "unlabelled.csv"}
    }]);
    let report = run(&CalibrationArgs {
        labels: unlabelled,
        outcomes: None,
    })
    .expect("unlabelled input is a receipt");
    assert_eq!(report["status"], "refused");
    assert_eq!(report["totals"]["unlabelled"], 1);
    assert_eq!(report["totals"]["labelled"], 0);
    assert!(report["calibration"].is_null());
}
