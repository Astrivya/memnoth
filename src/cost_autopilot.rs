//! Wave-6 F126 — cost autopilot receipt: savings measured on pilot tasks.
//!
//! The autopilot diets a turn (trimming context, choosing a cheaper model for
//! low-value work) by task value. What it may claim back is only what was
//! measured: for each pilot task actually run both ways, the baseline charge
//! and the autopilot charge are recorded in [`Task`]. [`report`] derives the
//! savings from those measured charges — `sum(baseline - autopilot)` — and
//! labels the result `derived`, with `denominator` naming the pilot tasks it
//! came from. Nothing is forecast: an empty pilot derives zero savings over a
//! zero denominator, and a pilot that cost more than it saved reports a
//! negative saving with its sign intact.

use anyhow::{Result, anyhow, bail};
use serde_json::{Number, Value, json};

/// Declared schema of the report document.
pub const SCHEMA: &str = "mn-cost-autopilot/1";

/// The label every figure in the report carries: derived, not measured itself.
pub const LABEL: &str = "derived";

/// One pilot task run both ways, with both charges measured in micros.
///
/// `baseline_micros` is the charge on the original route and
/// `autopilot_micros` the charge under the dieted/switched route. Both are
/// inputs measured elsewhere; this type invents neither.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// Name of the pilot task.
    pub task: String,
    /// Measured charge on the baseline route, in micros.
    pub baseline_micros: u64,
    /// Measured charge on the autopilot route, in micros.
    pub autopilot_micros: u64,
}

impl Task {
    /// Build a pilot task from its two measured charges.
    pub fn new(task: impl Into<String>, baseline_micros: u64, autopilot_micros: u64) -> Self {
        Self {
            task: task.into(),
            baseline_micros,
            autopilot_micros,
        }
    }

    /// Signed saving of this one task: baseline minus autopilot.
    ///
    /// Negative when the autopilot route cost more. The sign is the finding,
    /// so it is kept rather than folded away.
    pub fn savings_micros(&self) -> i128 {
        self.baseline_micros as i128 - self.autopilot_micros as i128
    }
}

/// Report measured pilot savings, labelled `derived` with its denominator.
///
/// `savings_micros` is the signed sum of `baseline - autopilot` over the
/// pilot tasks; it is negative when the pilot overran. `denominator` and
/// `task_count` are both the number of pilot tasks. An empty slice reports
/// zero savings over a zero denominator with `empty: true`, so "no pilot"
/// can never read as "broke even".
pub fn report(tasks: &[Task]) -> Value {
    let mut baseline_total: u128 = 0;
    let mut autopilot_total: u128 = 0;
    let mut savings_total: i128 = 0;
    let mut rows: Vec<Value> = Vec::with_capacity(tasks.len());
    for task in tasks {
        baseline_total += task.baseline_micros as u128;
        autopilot_total += task.autopilot_micros as u128;
        let savings = task.savings_micros();
        savings_total += savings;
        rows.push(json!({
            "task": task.task,
            "baseline_micros": task.baseline_micros,
            "autopilot_micros": task.autopilot_micros,
            "savings_micros": signed_value(savings),
        }));
    }
    json!({
        "schema": SCHEMA,
        "label": LABEL,
        "basis": LABEL,
        "diagnostic": LABEL,
        "denominator": tasks.len(),
        "task_count": tasks.len(),
        "empty": tasks.is_empty(),
        "baseline_micros": unsigned_value(baseline_total),
        "autopilot_micros": unsigned_value(autopilot_total),
        "savings_micros": signed_value(savings_total),
        "measured_savings_micros": signed_value(savings_total),
        "signed": true,
        "tasks": rows,
    })
}

/// CLI-shaped entry point: read pilot tasks from a JSON object, report on them.
///
/// Accepts `{"tasks": [...]}` (or `{"pilot_tasks": [...]}`), or a bare array.
/// Each entry must carry `task`, `baseline_micros` and `autopilot_micros`
/// with the charges as non-negative integers. A missing field is an error —
/// no charge is invented for a task that was not measured.
pub fn run(args: &Value) -> Result<Value> {
    let entries = match args {
        Value::Array(items) => items.clone(),
        Value::Object(_) => args
            .get("tasks")
            .or_else(|| args.get("pilot_tasks"))
            .and_then(Value::as_array)
            .cloned()
            .ok_or_else(|| anyhow!("missing 'tasks' array of pilot tasks"))?,
        _ => bail!("cost-autopilot arguments must be an object or an array"),
    };
    let mut tasks = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let task = entry
            .get("task")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("pilot task {index} is missing a 'task' string"))?;
        tasks.push(Task {
            task: task.to_string(),
            baseline_micros: micros(entry, "baseline_micros", index)?,
            autopilot_micros: micros(entry, "autopilot_micros", index)?,
        });
    }
    Ok(report(&tasks))
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|err| anyhow!("invalid cost-autopilot arguments: {err}"))?;
    run(&args)
}

fn micros(entry: &Value, key: &str, index: usize) -> Result<u64> {
    entry
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("pilot task {index} is missing '{key}' non-negative integer micros"))
}

/// Signed JSON number for a saving; falls back to a string past `i64` range
/// so the sign and digits survive instead of wrapping.
fn signed_value(value: i128) -> Value {
    match i64::try_from(value) {
        Ok(number) => Value::Number(Number::from(number)),
        Err(_) => json!(value.to_string()),
    }
}

/// JSON number for a charge total; falls back to a string past `u64` range.
fn unsigned_value(value: u128) -> Value {
    match u64::try_from(value) {
        Ok(number) => Value::Number(Number::from(number)),
        Err(_) => json!(value.to_string()),
    }
}
