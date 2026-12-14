//! Wave-6 F52 - memory API pilot verdict: sustained volume over duration.
//!
//! The gate is deliberately narrow: the lane is live only when at least one
//! harness pilot sustains at least [`MIN_CALLS_PER_WEEK`] calls per week for at
//! least [`MIN_DAYS`] days. Both dimensions must hold for the *same* pilot - a
//! high-volume pilot that ran briefly and a long-running pilot at low volume
//! are near misses, not evidence.
//!
//! [`verdict`] is the pure core over a slice of [`Pilot`]s; [`run`] is the
//! JSON-shaped entry point returning the same receipt. A kill names the
//! dimension that failed and the near-miss pilot when one exists, so a killed
//! lane is auditable rather than silent. With no pilots at all the kill is
//! honest and names none.
//!
//! There is no file, network, clock or model access, and no price is embedded:
//! the thresholds are the pilot gate, not a commercial figure.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-memory-api-pilots/1";

/// Minimum sustained weekly call volume, inclusive.
pub const MIN_CALLS_PER_WEEK: u64 = 10_000;

/// Minimum sustained duration in days, inclusive.
pub const MIN_DAYS: u64 = 60;

/// Reason names written into a killed receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillReason {
    /// No pilot rows were submitted.
    NoPilots,
    /// A pilot ran long enough but never reached the weekly volume.
    VolumeBelowBar,
    /// A pilot reached the weekly volume but ran too briefly.
    DurationBelowBar,
    /// No pilot reached either dimension.
    VolumeAndDurationBelowBar,
}

impl KillReason {
    /// Stable machine-readable name for this reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoPilots => "no_pilots",
            Self::VolumeBelowBar => "volume_below_bar",
            Self::DurationBelowBar => "duration_below_bar",
            Self::VolumeAndDurationBelowBar => "volume_and_duration_below_bar",
        }
    }
}

/// One harness pilot's sustained volume and duration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pilot {
    /// Functional identifier of the harness that ran the pilot.
    pub harness: String,
    /// Sustained calls per week.
    pub calls_per_week: u64,
    /// Number of days the pilot ran.
    pub days: u64,
}

/// Whether this pilot meets the weekly volume dimension.
pub fn volume_ok(pilot: &Pilot) -> bool {
    pilot.calls_per_week >= MIN_CALLS_PER_WEEK
}

/// Whether this pilot meets the duration dimension.
pub fn duration_ok(pilot: &Pilot) -> bool {
    pilot.days >= MIN_DAYS
}

/// Evaluate `pilots` and return the gate receipt.
///
/// Live requires one pilot meeting both dimensions. On a kill the reason
/// names the missing dimension, and `near_miss` names a pilot that met
/// exactly one of them. Pilots are echoed in input order.
pub fn verdict(pilots: &[Pilot]) -> Value {
    let qualifying = pilots
        .iter()
        .filter(|pilot| volume_ok(pilot) && duration_ok(pilot))
        .count();
    let near_miss = pilots
        .iter()
        .find(|pilot| volume_ok(pilot) != duration_ok(pilot));

    let reason = if pilots.is_empty() {
        Some(KillReason::NoPilots)
    } else if qualifying > 0 {
        None
    } else if let Some(pilot) = near_miss {
        Some(if volume_ok(pilot) {
            KillReason::DurationBelowBar
        } else {
            KillReason::VolumeBelowBar
        })
    } else {
        Some(KillReason::VolumeAndDurationBelowBar)
    };
    let live = reason.is_none();

    json!({
        "schema": SCHEMA,
        "verdict": if live { "live" } else { "kill" },
        "live": live,
        "reason": reason.map(KillReason::as_str),
        "min_calls_per_week": MIN_CALLS_PER_WEEK,
        "min_days": MIN_DAYS,
        "pilots": pilots.len(),
        "qualifying": qualifying,
        "near_miss": near_miss.map(|pilot| pilot.harness.as_str()),
        "pilot_rows": pilots.iter().map(|pilot| json!({
            "harness": pilot.harness,
            "calls_per_week": pilot.calls_per_week,
            "days": pilot.days,
            "volume_ok": volume_ok(pilot),
            "duration_ok": duration_ok(pilot),
        })).collect::<Vec<_>>(),
    })
}

/// CLI-shaped entry point: read a `pilots` array (or pass the array directly)
/// and return the [`verdict`] receipt.
///
/// Missing or null pilots is an empty slice, which kills naming `no_pilots`.
/// A blank harness or a non-integer measure is an error rather than a silently
/// skipped row; a row that cannot be read must never qualify a lane.
pub fn run(args: &Value) -> Result<Value> {
    let raw = if args.is_array() {
        args
    } else if args.is_object() {
        args.get("pilots").unwrap_or(&Value::Null)
    } else {
        bail!("pilot input must be a JSON object or array");
    };
    let pilots = match raw {
        Value::Null => Vec::new(),
        Value::Array(items) => items.iter().map(parse_pilot).collect::<Result<Vec<_>>>()?,
        _ => bail!("`pilots` must be an array"),
    };
    Ok(verdict(&pilots))
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json).context("invalid pilot arguments")?;
    run(&args)
}

/// Decode one `{harness, calls_per_week, days}` row. Measures default to zero
/// when absent; the harness is required and must not be blank.
fn parse_pilot(value: &Value) -> Result<Pilot> {
    if !value.is_object() {
        bail!("each pilot row must be an object");
    }
    let harness = value
        .get("harness")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("row.harness must be a string"))?;
    if harness.trim().is_empty() {
        bail!("row.harness must not be blank");
    }
    Ok(Pilot {
        harness: harness.to_string(),
        calls_per_week: count_field(value, "calls_per_week")?,
        days: count_field(value, "days")?,
    })
}

/// An unsigned count defaulting to zero when absent or null; any other type is
/// an error naming the field.
fn count_field(obj: &Value, key: &str) -> Result<u64> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(n)) => n
            .as_u64()
            .ok_or_else(|| anyhow!("`{key}` must be an unsigned integer")),
        Some(_) => bail!("`{key}` must be an unsigned integer"),
    }
}
