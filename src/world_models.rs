//! F39 — per-repo world models (rolling-origin backtest core).
//!
//! This module answers one narrow question: does a rolling-origin predictor
//! beat a fixed base rate on an observed history, and how many origins were
//! actually scored? Every input arrives as a value; there is no I/O, no clock,
//! no network and no model work.
//!
//! The module is std-only so it can be compiled and tested on its own
//! (`rustc --test tests/world_models.rs`); the crate wires it in with
//! `pub mod world_models;` in `lib.rs`.
//!
//! # Method
//!
//! [`backtest`] walks a time-ordered slice of `(origin, outcome)` rows. At each
//! row after the first, the predicted outcome is the mean of the outcomes
//! strictly before it; the comparison baseline is the caller's fixed `baseline`
//! rate. A row can never see its own outcome or a later one, so no look-ahead
//! information enters the score. Errors are absolute differences in milli-units
//! (outcomes scaled by 1_000), accumulated in `u128` so a large history cannot
//! wrap.
//!
//! # Honest denominators
//!
//! Only origins with a prior history are scored. The receipt reports
//! `observed_n`, `denominator` (scored origins) and `skipped` (the one leading
//! row with no history), with `observed_n == denominator + skipped`. With no
//! scored origin the denominator is zero, both errors are zero and
//! `beats_baseline` is false: an empty history is not evidence of skill.

use std::fmt::Write as _;

/// Scale applied to outcomes so a fractional mean fits an unsigned value.
const ERROR_SCALE: u128 = 1_000;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-world-models/1";

/// A small JSON-shaped value so a receipt can be rendered without a JSON crate.
/// Maps to `serde_json::Value` at the crate edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON unsigned integer.
    Num(u64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }

    fn as_num_ref(&self) -> Option<&u64> {
        match self {
            Value::Num(number) => Some(number),
            _ => None,
        }
    }
}

/// Look up a named field in an object value.
pub fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

/// An argument error from this module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    /// An error with a human-readable cause.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The cause.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result alias used by this module.
pub type Result<T> = std::result::Result<T, Error>;

/// Absolute difference without overflow, computed in `u128`.
fn abs_diff(a: u128, b: u128) -> u128 {
    if a >= b { a - b } else { b - a }
}

/// Saturate a `u128` accumulator into the `u64` the receipt can carry.
fn to_u64(value: u128) -> u64 {
    value.min(u64::MAX as u128) as u64
}

/// Grade a rolling-origin predictor against a fixed base rate.
///
/// `observed` is a time-ordered slice of `(origin, outcome)` rows. At each row
/// after the first, the predicted outcome is the mean of the outcomes strictly
/// before it; the baseline is the constant `baseline` supplied by the caller.
/// `beats_baseline` is true only when at least one origin was scored and the
/// predictor's mean absolute error is strictly lower than the base rate's.
/// With no scored origins the denominator is zero, both errors are zero and the
/// result is labelled `no_data` rather than a win.
pub fn backtest(observed: &[(u64, u64)], baseline: u64) -> Value {
    let mut prior_sum: u128 = 0;
    let mut model_total: u128 = 0;
    let mut baseline_total: u128 = 0;
    let mut denominator: u128 = 0;
    let mut rows: Vec<Value> = Vec::new();

    for (index, &(origin, outcome)) in observed.iter().enumerate() {
        if index > 0 {
            let count = index as u128;
            let predicted = prior_sum.saturating_mul(ERROR_SCALE) / count;
            let actual = (outcome as u128).saturating_mul(ERROR_SCALE);
            let base = (baseline as u128).saturating_mul(ERROR_SCALE);
            let model_error = abs_diff(predicted, actual);
            let baseline_error = abs_diff(base, actual);
            model_total = model_total.saturating_add(model_error);
            baseline_total = baseline_total.saturating_add(baseline_error);
            denominator += 1;
            rows.push(Value::Obj(vec![
                ("origin".to_owned(), Value::Num(origin)),
                ("predicted_milli".to_owned(), Value::Num(to_u64(predicted))),
                ("baseline_milli".to_owned(), Value::Num(to_u64(base))),
                ("actual_milli".to_owned(), Value::Num(to_u64(actual))),
                (
                    "model_error_milli".to_owned(),
                    Value::Num(to_u64(model_error)),
                ),
                (
                    "baseline_error_milli".to_owned(),
                    Value::Num(to_u64(baseline_error)),
                ),
            ]));
        }
        prior_sum = prior_sum.saturating_add(outcome as u128);
    }

    let denominator_u64 = to_u64(denominator);
    let skipped = u64::from(!observed.is_empty());
    let (model_error, baseline_error) = if denominator == 0 {
        (0, 0)
    } else {
        (
            to_u64(model_total / denominator),
            to_u64(baseline_total / denominator),
        )
    };
    let beats_baseline = denominator > 0 && model_total < baseline_total;
    let status = if denominator > 0 {
        "compared"
    } else {
        "no_data"
    };
    let note = if denominator > 0 {
        "rolling-origin predictions scored against the fixed base rate"
    } else {
        "at least two observations are required; no rolling-origin prediction was scored"
    };

    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("kind".to_owned(), Value::Str("world_models".to_owned())),
        ("observed_n".to_owned(), Value::Num(observed.len() as u64)),
        ("denominator".to_owned(), Value::Num(denominator_u64)),
        ("skipped".to_owned(), Value::Num(skipped)),
        ("status".to_owned(), Value::Str(status.to_owned())),
        ("beats_baseline".to_owned(), Value::Bool(beats_baseline)),
        ("baseline".to_owned(), Value::Num(baseline)),
        ("model_error_milli".to_owned(), Value::Num(model_error)),
        (
            "baseline_error_milli".to_owned(),
            Value::Num(baseline_error),
        ),
        ("error_scale".to_owned(), Value::Num(ERROR_SCALE as u64)),
        ("note".to_owned(), Value::Str(note.to_owned())),
        ("rows".to_owned(), Value::Arr(rows)),
    ])
}

/// CLI-shaped entry point: parse JSON args and return a backtest receipt.
///
/// Args must be an object with `baseline` (unsigned integer) and `observed`,
/// an array of `[origin, outcome]` pairs. An object with `origin` and `outcome`
/// unsigned-integer fields is accepted per row too. Malformed arguments are an
/// error; an empty or one-row history is an honest `no_data` receipt from
/// [`backtest`], never an error that could be mistaken for a transport failure.
pub fn run(args: &Value) -> Result<Value> {
    let baseline = match field(args, "baseline").and_then(Value::as_num_ref) {
        Some(number) => *number,
        None => return Err(Error::new("args.baseline must be an unsigned integer")),
    };
    let observed_arg = field(args, "observed")
        .ok_or_else(|| Error::new("args.observed must be an array of [origin, outcome] pairs"))?;
    let items = match observed_arg {
        Value::Arr(items) => items,
        _ => return Err(Error::new("args.observed must be an array")),
    };

    let mut observed: Vec<(u64, u64)> = Vec::with_capacity(items.len());
    for item in items {
        let pair = match item {
            Value::Arr(pair) if pair.len() == 2 => pair[0]
                .as_num_ref()
                .zip(pair[1].as_num_ref())
                .map(|(origin, outcome)| (*origin, *outcome)),
            Value::Obj(_) => field(item, "origin")
                .and_then(Value::as_num_ref)
                .zip(field(item, "outcome").and_then(Value::as_num_ref))
                .map(|(origin, outcome)| (*origin, *outcome)),
            _ => None,
        };
        let pair = pair.ok_or_else(|| {
            Error::new("each observed row needs unsigned-integer origin and outcome")
        })?;
        observed.push(pair);
    }

    Ok(backtest(&observed, baseline))
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(number) => {
            let _ = write!(out, "{number}");
        }
        Value::Str(text) => write_json_string(text, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Obj(fields) => {
            out.push('{');
            for (index, (key, val)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json_string(key, out);
                out.push(':');
                write_json(val, out);
            }
            out.push('}');
        }
    }
}

fn write_json_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
