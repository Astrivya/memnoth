//! Focused receipt tests for the F64 confidential-compute measured-cost
//! gate checker.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `confidential_gate` is exported from the library,
//! this file can switch to `use memnoth::confidential_gate::…` without
//! changing a test body. Every test reads the receipt returned by `run`,
//! because the receipt is the contract a caller actually sees.
//!
//! Semantics under test: `cost_micros` is the total over `n` samples, so the
//! cheaper case below totals 3000 micros over 30 samples (mean 100) against
//! a 200-micro baseline.

#[path = "../src/confidential_gate.rs"]
mod confidential_gate;

use confidential_gate::{MIN_SAMPLES, Measurement, SCHEMA, run, verdict};
use serde_json::{Value, json};

fn args(cost_micros: u64, baseline_micros: u64, n: u64) -> Value {
    json!({
        "cost_micros": cost_micros,
        "baseline_micros": baseline_micros,
        "n": n,
    })
}

/// Measured cheaper than baseline over enough samples ships: total 3000
/// over 30 samples is a mean of 100, at or below the 200 baseline.
#[test]
fn measured_cheaper_than_baseline_ships() {
    let receipt = run(&args(3000, 200, 30)).expect("a valid measurement must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["scope"], json!("measured_cost_gate_only"));
    assert_eq!(receipt["confidential_sync"], json!(false));
    assert_eq!(receipt["verdict"], json!("ship"));
    assert_eq!(receipt["ship"], json!(true));
    assert_eq!(receipt["reason"], json!("measured_mean_within_baseline"));
    assert_eq!(receipt["n"], json!(30));
    assert_eq!(receipt["min_samples"], json!(MIN_SAMPLES));
    assert_eq!(receipt["sufficient_samples"], json!(true));
    assert_eq!(receipt["mean_cost_micros"], json!(100));
    assert_eq!(receipt["within_baseline"], json!(true));
    // The pure verdict entry point agrees with the receipt `run` returned.
    let direct = verdict(&Measurement {
        cost_micros: 3000,
        baseline_micros: 200,
        n: 30,
    });
    assert_eq!(direct["verdict"], json!("ship"));
}

/// Measured dearer than baseline over enough samples kills: total 9000 over
/// 30 samples is a mean of 300, above the 200 baseline, so the gate kills
/// even though 30 samples were measured.
#[test]
fn measured_dearer_than_baseline_kills() {
    let receipt = run(&args(9000, 200, 30)).expect("a valid measurement must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("kill"));
    assert_eq!(receipt["ship"], json!(false));
    assert_eq!(receipt["reason"], json!("measured_cost_above_baseline"));
    assert_eq!(receipt["sufficient_samples"], json!(true));
    assert_eq!(receipt["mean_cost_micros"], json!(300));
    assert_eq!(receipt["within_baseline"], json!(false));
}

/// Too few samples holds even when the mean is within baseline, and zero
/// samples holds honestly too: 500 over 5 samples is a cheap mean of 100,
/// but 5 < 30 proves nothing; at `n = 0` there is no mean at all.
#[test]
fn too_few_samples_holds() {
    let receipt = run(&args(500, 200, 5)).expect("a valid measurement must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("hold"));
    assert_eq!(receipt["ship"], json!(false));
    assert_eq!(receipt["reason"], json!("insufficient_samples"));
    assert_eq!(receipt["sufficient_samples"], json!(false));
    assert_eq!(receipt["mean_cost_micros"], json!(100));
    assert_eq!(receipt["within_baseline"], json!(true));

    let zero = run(&args(0, 200, 0)).expect("zero samples must still produce a receipt");
    assert_eq!(zero["verdict"], json!("hold"));
    assert_eq!(zero["ship"], json!(false));
    assert_eq!(zero["reason"], json!("no_samples"));
    assert_eq!(zero["mean_cost_micros"], Value::Null);
    assert_eq!(zero["within_baseline"], Value::Null);
}
