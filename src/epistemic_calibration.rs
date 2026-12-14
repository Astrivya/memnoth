//! Wave-6 F07 — epistemic calibration.
//!
//! The item's proof gate is "beats asserted confidence on held-out outcomes,
//! else report-only". This module is the bounded, I/O-free core of that gate:
//! it scores two supplied confidence series against held-out binary outcomes
//! and decides whether the calibrated series beats the asserted one.
//!
//! The core does not fit a calibrator and makes no claim that any series is
//! well calibrated. A caller supplies both the asserted confidence and the
//! calibrated confidence for each held-out sample; the module applies the
//! quadratic (Brier) scoring rule, averages each series, and compares them.
//! Lower is better, and equality is not a win — it is reported only. This
//! keeps the contract measurable and free of product claims or timelines.
//!
//! [`run`] reads `{"samples": [{"asserted": f64, "calibrated": f64,
//! "outcome": bool}, ...]}` and returns a named receipt with both mean scores
//! and a verdict, or an error — never a partial receipt — on malformed input.
//!
//! Pure over its arguments: no files, network, clock or model. The module is
//! self-contained (only `anyhow` and `serde_json`) so a test can include it by
//! path before any `lib.rs` wiring is applied.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-epistemic-calibration/1";

/// One held-out sample: two confidence values and the observed outcome.
#[derive(Debug, Clone, Copy)]
struct Sample {
    asserted: f64,
    calibrated: f64,
    outcome: f64,
}

/// Parse and validate a held-out sample from its JSON form.
fn parse_sample(value: &Value) -> Result<Sample> {
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("sample must be an object"))?;
    let confidence = |key: &str| -> Result<f64> {
        let number = object
            .get(key)
            .and_then(Value::as_f64)
            .ok_or_else(|| anyhow!("sample '{key}' must be a number"))?;
        if !(0.0..=1.0).contains(&number) || !number.is_finite() {
            bail!("sample '{key}' must be a finite confidence in [0, 1]");
        }
        Ok(number)
    };
    let outcome = object
        .get("outcome")
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow!("sample 'outcome' must be a boolean"))?;

    Ok(Sample {
        asserted: confidence("asserted")?,
        calibrated: confidence("calibrated")?,
        outcome: if outcome { 1.0 } else { 0.0 },
    })
}

/// Mean quadratic score of a confidence series against the outcomes.
fn mean_brier(samples: &[Sample], field: fn(&Sample) -> f64) -> f64 {
    samples
        .iter()
        .map(|sample| {
            let error = field(sample) - sample.outcome;
            error * error
        })
        .sum::<f64>()
        / samples.len() as f64
}

/// Score held-out samples and return the comparison receipt.
///
/// Accepted shape: `{"samples": [{"asserted": 0.0..=1.0,
/// "calibrated": 0.0..=1.0, "outcome": bool}, ...]}`.
///
/// The verdict is `beats` only when the calibrated mean score is strictly
/// lower than the asserted mean score; otherwise it is `report-only`. With no
/// samples the means are null and the verdict is `report-only` — an empty set
/// cannot establish a win.
///
/// # Errors
///
/// Returns an error and emits no receipt when `samples` is missing or not an
/// array, a sample is malformed, or a confidence is not a finite number in
/// `[0, 1]`.
pub fn run(args: &Value) -> Result<Value> {
    let raw = args
        .get("samples")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'samples' array"))?;

    let mut samples = Vec::with_capacity(raw.len());
    for (index, value) in raw.iter().enumerate() {
        samples.push(parse_sample(value).map_err(|err| anyhow!("samples[{index}]: {err}"))?);
    }

    if samples.is_empty() {
        return Ok(json!({
            "schema": SCHEMA,
            "empty": true,
            "sample_count": 0_u64,
            "asserted_brier": Value::Null,
            "calibrated_brier": Value::Null,
            "verdict": "report-only",
        }));
    }

    let asserted = mean_brier(&samples, |sample| sample.asserted);
    let calibrated = mean_brier(&samples, |sample| sample.calibrated);
    let verdict = if calibrated < asserted {
        "beats"
    } else {
        "report-only"
    };

    Ok(json!({
        "schema": SCHEMA,
        "empty": false,
        "sample_count": samples.len(),
        "asserted_brier": asserted,
        "calibrated_brier": calibrated,
        "verdict": verdict,
    }))
}
