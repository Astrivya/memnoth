//! Wave-6 F47 — meeting-to-memory.
//!
//! The item's proof gate sets a speaker-misattribution ceiling and an
//! acceptance floor for memories proposed from a meeting. This module is the
//! bounded, I/O-free core of that gate: it scores a structured fixture of
//! proposed memories against those two bounds.
//!
//! Each record carries the speaker the proposal attributes, the speaker the
//! fixture says actually spoke, and whether a reviewer accepted the proposal.
//! The core counts misattributions and acceptances, divides by the record
//! total, and reports whether the fixture meets both bounds. It does not
//! transcribe audio, extract memories, or claim the product meets the gate —
//! it only evaluates a supplied fixture, so no product claim is made.
//!
//! [`run`] reads `{"records": [{"attributed": str, "actual": str,
//! "accepted": bool}, ...]}` and returns a named receipt with both rates and
//! a verdict, or an error — never a partial receipt — on malformed input.
//!
//! Pure over its arguments: no files, network, clock or model. The module is
//! self-contained (only `anyhow` and `serde_json`) so a test can include it by
//! path before any `lib.rs` wiring is applied.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-meeting-to-memory/1";

/// Ceiling for the fraction of records with an attributed speaker that differs
/// from the actual speaker (the item's misattribution bound).
const MAX_MISATTRIBUTION: f64 = 0.02;

/// Floor for the fraction of proposed memories a reviewer accepted (the
/// item's acceptance bound).
const MIN_ACCEPTANCE: f64 = 0.10;

/// One proposed memory scored by the fixture.
#[derive(Debug, Clone, Copy)]
struct Record {
    attributed: bool,
    accepted: bool,
}

/// Parse a record, reducing the two speaker strings to whether they match.
fn parse_record(value: &Value) -> Result<Record> {
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("record must be an object"))?;
    let speaker = |key: &str| -> Result<&str> {
        let name = object
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("record '{key}' must be a string"))?;
        if name.trim().is_empty() {
            bail!("record '{key}' must not be blank");
        }
        Ok(name)
    };
    let attributed = speaker("attributed")? == speaker("actual")?;
    let accepted = object
        .get("accepted")
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow!("record 'accepted' must be a boolean"))?;

    Ok(Record {
        attributed,
        accepted,
    })
}

/// Score a meeting-to-memory fixture and return the gate receipt.
///
/// Accepted shape: `{"records": [{"attributed": str, "actual": str,
/// "accepted": bool}, ...]}`.
///
/// The verdict is `gate-met` only when the misattribution rate is at or below
/// the ceiling and the acceptance rate is at or above the floor; otherwise it
/// is `gate-not-met`. With no records both rates are null and the verdict is
/// `no-data` — an empty fixture cannot establish either bound.
///
/// # Errors
///
/// Returns an error and emits no receipt when `records` is missing or not an
/// array, or a record is malformed or names a blank speaker.
pub fn run(args: &Value) -> Result<Value> {
    let raw = args
        .get("records")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'records' array"))?;

    let mut records = Vec::with_capacity(raw.len());
    for (index, value) in raw.iter().enumerate() {
        records.push(parse_record(value).map_err(|err| anyhow!("records[{index}]: {err}"))?);
    }

    let total = records.len();
    if total == 0 {
        return Ok(json!({
            "schema": SCHEMA,
            "empty": true,
            "record_count": 0_u64,
            "misattribution_rate": Value::Null,
            "acceptance_rate": Value::Null,
            "verdict": "no-data",
        }));
    }

    let misattributed = records.iter().filter(|record| !record.attributed).count();
    let accepted = records.iter().filter(|record| record.accepted).count();
    let misattribution_rate = misattributed as f64 / total as f64;
    let acceptance_rate = accepted as f64 / total as f64;
    let verdict = if misattribution_rate <= MAX_MISATTRIBUTION && acceptance_rate >= MIN_ACCEPTANCE
    {
        "gate-met"
    } else {
        "gate-not-met"
    };

    Ok(json!({
        "schema": SCHEMA,
        "empty": false,
        "record_count": total,
        "misattribution_rate": misattribution_rate,
        "acceptance_rate": acceptance_rate,
        "verdict": verdict,
    }))
}
