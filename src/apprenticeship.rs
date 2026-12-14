//! Wave-6 F38 — Agent apprenticeship: learn lessons from repeated corrections.
//!
//! A correction given once is feedback. The same correction given again — the
//! same situation corrected the same way — is a lesson: the apprentice visibly
//! kept making that mistake, so the guidance is worth keeping. This module is
//! the single, pure source of truth for that rule: no files, no network, no
//! clock, no model.
//!
//! Each correction is a `(context, correction)` pair: the situation that
//! triggered it and the guidance given in response. [`lesson`] groups identical
//! pairs, keeps only those seen at least [`LESSON_THRESHOLD`] times, and reports
//! the honest count. A one-off is reported as a one-off, never promoted to a
//! lesson.
//!
//! A CLI caller passes the same pairs as a JSON array under `"corrections"` and
//! reads an auditable receipt with [`run`].

use std::collections::BTreeMap;

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-apprenticeship/1";

/// A correction becomes a lesson once it has been seen this many times.
pub const LESSON_THRESHOLD: usize = 2;

/// One correction: the situation and the guidance given in response.
pub type Correction = (String, String);

/// Extract repeat-correction lessons from `corrections`.
///
/// Corrections are grouped by the exact `(context, correction)` pair. A group
/// seen fewer than [`LESSON_THRESHOLD`] times is a one-off, not a lesson. The
/// `count` on a lesson is the number of times that exact pair was observed —
/// never an estimate or a rounded figure.
///
/// The returned value always carries `schema`, `observed`, `lessons`,
/// `lesson_count` and `one_offs`, so a caller can reconcile what it offered
/// against what was kept: `observed == sum(lesson counts) + one_offs`.
pub fn lesson(corrections: &[Correction]) -> Value {
    // Count identical pairs. A BTreeMap keeps iteration deterministic, which
    // makes the receipt stable without a separate sort step.
    let mut counts: BTreeMap<&Correction, usize> = BTreeMap::new();
    for correction in corrections {
        *counts.entry(correction).or_insert(0) += 1;
    }

    let mut lessons = Vec::new();
    let mut one_offs = 0usize;
    for ((context, correction), count) in counts {
        if count >= LESSON_THRESHOLD {
            lessons.push(json!({
                "context": context,
                "correction": correction,
                "count": count,
            }));
        } else {
            one_offs += count;
        }
    }

    json!({
        "schema": SCHEMA,
        "observed": corrections.len(),
        "lessons": lessons,
        "lesson_count": lessons.len(),
        "one_offs": one_offs,
    })
}

/// CLI-shaped entry point: read `"corrections"` from a JSON object and return
/// the lesson receipt.
///
/// Each entry must be a two-element array of strings, `(context, correction)`.
/// Missing, non-array, or malformed entries are an error rather than a silent
/// empty lesson list: an empty list would read as "no corrections were given"
/// when the caller in fact sent something that could not be understood.
pub fn run(args: &Value) -> Result<Value> {
    let raw = args
        .get("corrections")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'corrections' array"))?;

    let mut corrections: Vec<Correction> = Vec::with_capacity(raw.len());
    for (i, item) in raw.iter().enumerate() {
        let pair = item
            .as_array()
            .ok_or_else(|| anyhow!("corrections[{i}] must be a [context, correction] pair"))?;
        if pair.len() != 2 {
            return Err(anyhow!("corrections[{i}] must have exactly two strings"));
        }
        let context = pair[0]
            .as_str()
            .ok_or_else(|| anyhow!("corrections[{i}][0] (context) must be a string"))?
            .to_string();
        let correction = pair[1]
            .as_str()
            .ok_or_else(|| anyhow!("corrections[{i}][1] (correction) must be a string"))?
            .to_string();
        corrections.push((context, correction));
    }

    Ok(lesson(&corrections))
}
