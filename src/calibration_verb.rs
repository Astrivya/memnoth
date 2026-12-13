//! `mn calibration` — empirical calibration bins from observed outcomes.
//!
//! This is the wiring point for two pure cores that were unreachable from a
//! command: [`crate::confidence_calibration`] (per-stratum empirical
//! probabilities with 95% Wilson intervals) and [`crate::outcome_learning`] (a
//! verified outcome becomes a *pending* procedure candidate, never an applied
//! one).
//!
//! [`run`] takes labelled observations, computes reliability bins over the
//! confidence the system claimed, asks the calibration core for an honest
//! report, and returns a JSON receipt. It is **report only**: it never promotes
//! a procedure, never raises a stored confidence, and never writes a file. When
//! the evidence cannot support calibration the receipt says so instead of
//! filling numbers in.
//!
//! The module is deliberately dependency-light so it can be exercised
//! standalone (`rustc --test tests/calibration_verb.rs`) with the two cores
//! path-included, before `lib.rs` declares it as a module.

use std::fmt;

use serde_json::{Value, json};

use crate::confidence_calibration::{
    LabelledObservation, Provenance, QueryClass, StratumKey, calibrate,
};
use crate::outcome_learning::{LearningPolicy, VerifiedOutcome, learn};

/// Schema tag on every receipt this verb returns.
pub const SCHEMA: &str = "mn-calibration-report/1";
/// Number of equal-width confidence bins in the reliability table.
pub const BIN_COUNT: usize = 10;

/// The only way this verb can fail: the caller supplied malformed input.
///
/// Insufficient or unlabelled evidence is *not* an error — it is reported
/// honestly in the receipt (see [`run`]) so a script always gets an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalibrationError {
    /// A field was missing or had the wrong shape.
    Invalid(String),
}

impl fmt::Display for CalibrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CalibrationError::Invalid(detail) => {
                write!(f, "invalid calibration input: {detail}")
            }
        }
    }
}

impl std::error::Error for CalibrationError {}

/// Result type used by this verb. A single-parameter alias so the public
/// signature reads `run(args: &CalibrationArgs) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, CalibrationError>;

/// Input to [`run`].
///
/// `labels` is a JSON array of labelled observations. The core types are
/// serialize-only by design, so the wire shape is parsed explicitly here:
///
/// ```json
/// {"id":"o-1","stratum":{"language":"rust","query_class":"exact"},
///  "predicted_confidence":0.9,"outcome":true,
///  "provenance":{"recorded_by":"verifier","recorded_at":"t1","fixture":"v1"}}
/// ```
///
/// `outcomes` is an optional JSON array of verified outcomes. They are only
/// inspected for the learning posture — every one becomes a *pending*
/// candidate and none is ever promoted.
#[derive(Debug, Clone, Default)]
pub struct CalibrationArgs {
    /// JSON array of labelled observations (the observed outcomes).
    pub labels: Value,
    /// Optional JSON array of verified outcomes for the no-promotion check.
    pub outcomes: Option<Value>,
}

/// One row of the reliability table: a half-open confidence bucket, except the
/// last bin which is closed at `1.0`. Empty bins carry `None` rates rather than
/// a fabricated zero.
#[derive(Debug, Clone, PartialEq)]
pub struct CalibrationBin {
    pub lower: f64,
    pub upper: f64,
    pub count: usize,
    pub correct: usize,
    pub observed_rate: Option<f64>,
    pub mean_predicted: Option<f64>,
}

impl CalibrationBin {
    fn to_value(&self) -> Value {
        json!({
            "lower": self.lower,
            "upper": self.upper,
            "count": self.count,
            "correct": self.correct,
            "observed_rate": self.observed_rate,
            "mean_predicted": self.mean_predicted,
        })
    }
}

fn required_str<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> Result<String> {
    let value = obj
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| CalibrationError::Invalid(format!("missing or non-string '{key}'")))?;
    Ok(value.to_string())
}

fn parse_label(value: &Value) -> Result<LabelledObservation> {
    let obj = value
        .as_object()
        .ok_or_else(|| CalibrationError::Invalid("an observation must be a JSON object".into()))?;

    let id = required_str(obj, "id")?;
    let stratum = obj
        .get("stratum")
        .and_then(Value::as_object)
        .ok_or_else(|| CalibrationError::Invalid("an observation needs a stratum object".into()))?;
    let language = required_str(stratum, "language")?;
    let class = required_str(stratum, "query_class")?;
    let query_class = match class.as_str() {
        "exact" => QueryClass::Exact,
        "likely" => QueryClass::Likely,
        "lexical" => QueryClass::Lexical,
        other => {
            return Err(CalibrationError::Invalid(format!(
                "unknown query_class '{other}'"
            )));
        }
    };

    let predicted_confidence = obj
        .get("predicted_confidence")
        .and_then(Value::as_f64)
        .ok_or_else(|| CalibrationError::Invalid("predicted_confidence must be a number".into()))?;

    let outcome = match obj.get("outcome") {
        Some(Value::Bool(correct)) => Some(*correct),
        None | Some(Value::Null) => None,
        Some(_) => {
            return Err(CalibrationError::Invalid(
                "outcome must be true, false or null".into(),
            ));
        }
    };

    let prov = obj
        .get("provenance")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            CalibrationError::Invalid("an observation needs a provenance object".into())
        })?;
    let provenance = Provenance::new(
        required_str(prov, "recorded_by")?,
        required_str(prov, "recorded_at")?,
        required_str(prov, "fixture")?,
    );

    Ok(LabelledObservation {
        id,
        stratum: StratumKey::new(language, query_class),
        predicted_confidence,
        outcome,
        provenance,
    })
}

fn parse_labels(input: &Value) -> Result<Vec<LabelledObservation>> {
    let array = input
        .as_array()
        .ok_or_else(|| CalibrationError::Invalid("labels must be a JSON array".into()))?;
    array
        .iter()
        .enumerate()
        .map(|(i, item)| {
            parse_label(item)
                .map_err(|error| CalibrationError::Invalid(format!("labels[{i}]: {error}")))
        })
        .collect()
}

/// Reliability table: group labelled outcomes by the confidence that was
/// claimed for them. Missing outcomes (`None`) are excluded, never counted as
/// wrong. Pure and total — empty or malformed-confidence rows are skipped.
pub fn calibration_bins(labels: &[LabelledObservation]) -> Vec<CalibrationBin> {
    let mut bins: Vec<CalibrationBin> = (0..BIN_COUNT)
        .map(|i| CalibrationBin {
            lower: i as f64 / BIN_COUNT as f64,
            upper: (i + 1) as f64 / BIN_COUNT as f64,
            count: 0,
            correct: 0,
            observed_rate: None,
            mean_predicted: None,
        })
        .collect();
    let mut predicted_sum = vec![0.0f64; BIN_COUNT];

    for obs in labels {
        let Some(correct) = obs.outcome else { continue };
        if !obs.predicted_confidence.is_finite() {
            continue;
        }
        let clamped = obs.predicted_confidence.clamp(0.0, 1.0);
        let index = ((clamped * BIN_COUNT as f64) as usize).min(BIN_COUNT - 1);
        bins[index].count += 1;
        if correct {
            bins[index].correct += 1;
        }
        predicted_sum[index] += clamped;
    }

    for (i, bin) in bins.iter_mut().enumerate() {
        if bin.count > 0 {
            bin.observed_rate = Some(bin.correct as f64 / bin.count as f64);
            bin.mean_predicted = Some(predicted_sum[i] / bin.count as f64);
        }
    }
    bins
}

/// Compute calibration bins and return an honest, report-only receipt.
///
/// The receipt carries the reliability table, the calibration core's report
/// (when the evidence supports one), and a learning posture section proving
/// that no procedure was promoted. On insufficient evidence the receipt's
/// `status` is `refused` with the reason; it never fabricates a probability or
/// a bin count. This function has no side effects: it reads its arguments and
/// returns a value.
pub fn run(args: &CalibrationArgs) -> Result<Value> {
    let labels = parse_labels(&args.labels)?;
    let outcomes: Vec<VerifiedOutcome> = match &args.outcomes {
        None => Vec::new(),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|error| CalibrationError::Invalid(format!("outcomes: {error}")))?,
    };

    let labelled = labels.iter().filter(|o| o.outcome.is_some()).count();
    let correct = labels.iter().filter(|o| o.outcome == Some(true)).count();
    // No labelled evidence means no reliability table at all: ten empty bins
    // would dress up nothing as a measurement.
    let bins = if labelled > 0 {
        calibration_bins(&labels)
    } else {
        Vec::new()
    };

    // Feed verified outcomes through the learning core with a fixed clock so
    // the receipt is deterministic. `learn` can only produce PendingReview;
    // nothing here calls `accept`, and a perfect score changes no status.
    let policy = LearningPolicy::default();
    let mut pending = 0usize;
    let mut refused = 0usize;
    for outcome in outcomes {
        match learn(outcome, &policy, 0) {
            Ok(candidate) if candidate.is_pending() => pending += 1,
            // Defensive: a non-pending candidate would mean a promotion, which
            // this verb must never report as its own doing.
            Ok(_) | Err(_) => refused += 1,
        }
    }

    let mut receipt = json!({
        "schema": SCHEMA,
        "verb": "calibration",
        "report_only": true,
        "promotion": "none",
        "no_confidence_written": true,
        "totals": {
            "observations": labels.len(),
            "labelled": labelled,
            "unlabelled": labels.len() - labelled,
            "correct": correct,
            "bin_count": BIN_COUNT,
        },
        "bins": bins.iter().map(CalibrationBin::to_value).collect::<Vec<_>>(),
        "learning": {
            "promoted": 0,
            "pending": pending,
            "refused": refused,
        },
    });

    match calibrate(&labels) {
        Ok(report) => {
            receipt["status"] = json!("ok");
            receipt["calibration"] = serde_json::to_value(&report)
                .map_err(|error| CalibrationError::Invalid(format!("serialize report: {error}")))?;
            receipt["summary"] = json!(report.summary);
        }
        Err(refusal) => {
            receipt["status"] = json!("refused");
            receipt["reason"] = json!(refusal.to_string());
            receipt["calibration"] = Value::Null;
            receipt["summary"] = json!(format!(
                "no calibration claimed: {refusal}; {} labelled outcome(s) reported as bins only",
                labelled
            ));
        }
    }

    Ok(receipt)
}
