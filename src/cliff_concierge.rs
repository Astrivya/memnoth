//! Wave-6 F73 — Cliff concierge: waves must complete before their cliff deadlines.
//!
//! An importer runs as a sequence of waves, and each wave carries the cliff
//! deadline it has to land by. This module is the single, pure source of
//! truth for that check: no files, no network, no clock reads of its own —
//! the caller supplies `now_ms` and the waves, and gets back a receipt.
//!
//! Per wave the status is `on_time` (completed at or before its deadline),
//! `late` (completed after its deadline), or `incomplete` (no completion
//! recorded yet). The overall verdict is `complete_before_deadline` only
//! when there is at least one wave and every wave is `on_time`; a late or
//! incomplete wave fails the verdict, and a late wave is named in the
//! receipt rather than being averaged away into a pass.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-cliff-concierge/1";

/// Per-wave status: completed at or before its cliff deadline.
pub const STATUS_ON_TIME: &str = "on_time";
/// Per-wave status: completed after its cliff deadline.
pub const STATUS_LATE: &str = "late";
/// Per-wave status: no completion recorded for the wave.
pub const STATUS_INCOMPLETE: &str = "incomplete";

/// Overall verdict: every wave completed by its cliff deadline.
pub const VERDICT_COMPLETE_BEFORE_DEADLINE: &str = "complete_before_deadline";
/// Overall verdict: at least one wave completed after its cliff deadline.
pub const VERDICT_LATE: &str = "late";
/// Overall verdict: at least one wave has no completion recorded.
pub const VERDICT_INCOMPLETE: &str = "incomplete";

/// One wave of an importer run and the cliff deadline it has to land by.
/// Times are milliseconds since epoch; `0` is a valid value, not a sentinel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wave {
    /// Stable identity of the wave. Echoed into every receipt so a late or
    /// incomplete wave is attributable by name.
    pub id: String,
    /// The cliff deadline for this wave, in milliseconds since epoch.
    pub deadline_ms: u64,
    /// When the wave completed, in milliseconds since epoch, or `None`
    /// when the wave has not completed yet.
    pub completed_at_ms: Option<u64>,
}

impl Wave {
    /// Read a [`Wave`] from a JSON object with `id`, `deadline_ms`, and an
    /// optional `completed_at_ms`. A missing or null `completed_at_ms`
    /// means the wave is incomplete; a missing `id` or `deadline_ms` is an
    /// error, not a default a caller could mistake for a real deadline.
    pub fn from_value(value: &Value) -> Result<Self> {
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("wave.id must be a string"))?
            .to_string();
        let deadline_ms = value
            .get("deadline_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("wave '{id}'.deadline_ms must be a non-negative integer"))?;
        let completed_at_ms = match value.get("completed_at_ms") {
            None | Some(Value::Null) => None,
            Some(completed) => Some(completed.as_u64().ok_or_else(|| {
                anyhow!("wave '{id}'.completed_at_ms must be a non-negative integer or null")
            })?),
        };
        Ok(Self {
            id,
            deadline_ms,
            completed_at_ms,
        })
    }
}

/// Plan a run of waves against their cliff deadlines at `now_ms`.
///
/// Each wave is reported as `on_time`, `late`, or `incomplete`, with the
/// late and incomplete waves also listed by id. The verdict is
/// `complete_before_deadline` only when the plan has at least one wave and
/// every wave completed at or before its deadline; any late or incomplete
/// wave — or an empty plan, which proves nothing — fails it.
pub fn plan(waves: &[Wave], now_ms: u64) -> Value {
    let mut rows = Vec::with_capacity(waves.len());
    let mut late_waves: Vec<&str> = Vec::new();
    let mut incomplete_waves: Vec<&str> = Vec::new();
    let (mut on_time, mut late, mut incomplete) = (0u64, 0u64, 0u64);

    for wave in waves {
        let (status, reason) = match wave.completed_at_ms {
            Some(completed) if completed <= wave.deadline_ms => {
                on_time += 1;
                (
                    STATUS_ON_TIME,
                    format!(
                        "wave '{}' completed at {completed} by its cliff deadline {}",
                        wave.id, wave.deadline_ms
                    ),
                )
            }
            Some(completed) => {
                late += 1;
                late_waves.push(wave.id.as_str());
                (
                    STATUS_LATE,
                    format!(
                        "wave '{}' completed at {completed} after its cliff deadline {} (late by {} ms)",
                        wave.id,
                        wave.deadline_ms,
                        completed - wave.deadline_ms
                    ),
                )
            }
            None => {
                incomplete += 1;
                incomplete_waves.push(wave.id.as_str());
                let reason = if now_ms > wave.deadline_ms {
                    format!(
                        "wave '{}' is incomplete past its cliff deadline {} (now {now_ms})",
                        wave.id, wave.deadline_ms
                    )
                } else {
                    format!(
                        "wave '{}' is incomplete; its cliff deadline is {} (now {now_ms})",
                        wave.id, wave.deadline_ms
                    )
                };
                (STATUS_INCOMPLETE, reason)
            }
        };
        let overdue = wave.completed_at_ms.is_none() && now_ms > wave.deadline_ms;
        rows.push(json!({
            "id": wave.id,
            "deadline_ms": wave.deadline_ms,
            "completed_at_ms": wave.completed_at_ms,
            "status": status,
            "on_time": status == STATUS_ON_TIME,
            "late": status == STATUS_LATE,
            "incomplete": status == STATUS_INCOMPLETE,
            "late_by_ms": wave
                .completed_at_ms
                .map(|completed| completed.saturating_sub(wave.deadline_ms)),
            "overdue": overdue,
            "reason": reason,
        }));
    }

    let complete_before_deadline = !waves.is_empty() && late == 0 && incomplete == 0;
    let late_wave = late_waves.first().copied();
    let (verdict, reason) = if complete_before_deadline {
        (
            VERDICT_COMPLETE_BEFORE_DEADLINE,
            "every wave completed by its cliff deadline".to_string(),
        )
    } else if let Some(id) = late_wave {
        (
            VERDICT_LATE,
            format!("wave '{id}' completed after its cliff deadline"),
        )
    } else if let Some(id) = incomplete_waves.first() {
        (VERDICT_INCOMPLETE, format!("wave '{id}' is incomplete"))
    } else {
        (
            VERDICT_INCOMPLETE,
            "no waves were provided, so nothing completed before a cliff deadline".to_string(),
        )
    };

    json!({
        "schema": SCHEMA,
        "now_ms": now_ms,
        "waves": rows,
        "wave_count": waves.len(),
        "counts": {
            "total": waves.len(),
            "on_time": on_time,
            "late": late,
            "incomplete": incomplete,
        },
        "late_wave": late_wave,
        "late_waves": late_waves,
        "incomplete_waves": incomplete_waves,
        "complete_before_deadline": complete_before_deadline,
        "verdict": verdict,
        "reason": reason,
    })
}

/// CLI-shaped entry point: read a `waves` array and `now_ms` from a JSON
/// object and return the cliff receipt produced by [`plan`].
///
/// Errors when `waves` is missing or not an array, when `now_ms` is missing
/// or not a non-negative integer, or when any wave is malformed: a run whose
/// shape is unknown must never be mistaken for one that was on time.
pub fn run(args: &Value) -> Result<Value> {
    let now_ms = args
        .get("now_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing 'now_ms' non-negative integer"))?;
    let wave_values = args
        .get("waves")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'waves' array"))?;
    let mut waves = Vec::with_capacity(wave_values.len());
    for wave_value in wave_values {
        waves.push(Wave::from_value(wave_value)?);
    }
    Ok(plan(&waves, now_ms))
}
