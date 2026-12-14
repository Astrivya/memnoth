//! Wave-6 F79 — community proof tours (unaided reruns).
//!
//! A proof tour is a short, recorded walkthrough a community member publishes
//! so others can reproduce a result. A step is a *rerun* when its label leads
//! with `rerun:`, optionally preceded by an `aided` marker; only reruns are
//! proof, the surrounding narration is not. What makes a rerun count is that
//! it was reproduced **unaided**: no helper walked the person through it.
//!
//! This module is deliberately dependency-light. It has no `crate::` references
//! and performs no I/O, so it can be compiled on its own — for example by an
//! integration test that includes it with `#[path = "../src/proof_tours.rs"]` —
//! before it is wired into the command tree.
//!
//! Two honesty rules shape the receipt:
//!
//! * **Aided reruns are reported, not hidden.** They are named in `aided_reruns`
//!   and stay inside the denominator, so `unaided_reruns / denominator` cannot
//!   be inflated by dropping the guided attempts from the record.
//! * **The denominator is always present.** Even a tour with no reruns reports
//!   `denominator: 0` and a null share, so a reader can tell "no reruns were
//!   recorded" from "no unaided reruns succeeded".

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-proof-tours/1";

/// Prefix that marks a step as a rerun rather than narration. An `aided`
/// marker may lead the label; see [`Tour::steps`].
pub const RERUN_PREFIX: &str = "rerun:";

/// A recorded proof tour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tour {
    /// Ordered step labels. A step is a rerun when its label leads with
    /// [`RERUN_PREFIX`], optionally preceded by an `aided` marker.
    pub steps: Vec<String>,
    /// Whether a helper guided this tour. A guided tour contributes no unaided
    /// reruns, even when a step label does not say so itself.
    pub aide: bool,
}

impl Tour {
    /// Read a [`Tour`] from a JSON object with `steps` (an array of strings)
    /// and `aide` (a boolean). Both fields are required: an unknown aid state
    /// must not be guessed as unaided, which would overstate the proof.
    pub fn from_value(value: &Value) -> Result<Self> {
        let steps = value
            .get("steps")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("tour.steps must be an array of strings"))?
            .iter()
            .map(|step| {
                step.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| anyhow!("tour.steps must contain only strings"))
            })
            .collect::<Result<Vec<_>>>()?;
        let aide = value
            .get("aide")
            .and_then(Value::as_bool)
            .ok_or_else(|| anyhow!("tour.aide must be a boolean"))?;
        Ok(Self { steps, aide })
    }
}

/// Whether a step label records a rerun. Matching is case-insensitive and
/// tolerates leading whitespace, so hand-written tour notes still count. An
/// `aided rerun` is still a rerun — it is reported in the aided count rather
/// than mistaken for narration.
fn is_rerun(step: &str) -> bool {
    let label = step.trim_start().to_ascii_lowercase();
    label.starts_with(RERUN_PREFIX)
        || label.starts_with("aided rerun:")
        || label.starts_with("aided: rerun:")
}

/// Whether a rerun was aided: either the whole tour was guided, or the step
/// label names an aide. A per-step marker cannot undo a guided tour.
fn is_aided(step: &str, tour_aide: bool) -> bool {
    tour_aide || step.to_ascii_lowercase().contains("aided")
}

/// Evaluate one tour into a receipt.
///
/// `denominator` is the number of reruns recorded (aided and unaided), and
/// `unaided_reruns` is the subset reproduced without help. Non-rerun steps are
/// counted in `steps` only. `unaided_share` is null when there are no reruns.
pub fn evaluate(t: &Tour) -> Value {
    let reruns: Vec<&str> = t
        .steps
        .iter()
        .map(String::as_str)
        .filter(|step| is_rerun(step))
        .collect();
    let denominator = reruns.len();
    let aided_reruns = reruns.iter().filter(|step| is_aided(step, t.aide)).count();
    let unaided_reruns = denominator - aided_reruns;
    json!({
        "schema": SCHEMA,
        "aide": t.aide,
        "steps": t.steps.len(),
        "reruns": denominator,
        "unaided_reruns": unaided_reruns,
        "aided_reruns": aided_reruns,
        "denominator": denominator,
        "unaided_share": if denominator == 0 {
            Value::Null
        } else {
            json!(unaided_reruns as f64 / denominator as f64)
        },
    })
}

/// CLI-shaped entry point: aggregate one or more tours into a single receipt.
///
/// Accepted shapes are a nested `{"tours": [{"steps": [...], "aide": bool}]}`
/// or one flat tour at the top level. At least one tour is required, and both
/// `steps` and `aide` are required on every tour. The aggregate keeps the same
/// field names as [`evaluate`] and adds `per_tour` so a claim can be traced back
/// to the tour that produced it.
pub fn run(args: &Value) -> Result<Value> {
    let values: &[Value] = match args.get("tours") {
        Some(Value::Array(items)) => items.as_slice(),
        Some(_) => return Err(anyhow!("'tours' must be an array of tours")),
        None => std::slice::from_ref(args),
    };
    if values.is_empty() {
        return Err(anyhow!("at least one tour is required"));
    }

    let tours = values
        .iter()
        .map(Tour::from_value)
        .collect::<Result<Vec<_>>>()?;
    let per_tour: Vec<Value> = tours.iter().map(evaluate).collect();

    let sum = |field: &str| -> usize {
        per_tour
            .iter()
            .filter_map(|receipt| receipt.get(field).and_then(Value::as_u64))
            .map(|count| count as usize)
            .sum()
    };
    let denominator = sum("denominator");
    let unaided_reruns = sum("unaided_reruns");

    Ok(json!({
        "schema": SCHEMA,
        "tours": tours.len(),
        "steps": sum("steps"),
        "reruns": denominator,
        "unaided_reruns": unaided_reruns,
        "aided_reruns": sum("aided_reruns"),
        "denominator": denominator,
        "unaided_share": if denominator == 0 {
            Value::Null
        } else {
            json!(unaided_reruns as f64 / denominator as f64)
        },
        "per_tour": per_tour,
    }))
}
