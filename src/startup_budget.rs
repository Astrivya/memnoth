//! Wave-6 F153 — startup-latency budget core: budget met, or a named breach.
//!
//! A startup budget is a promise about the worst start, not the average one.
//! [`check`] therefore gates on `max`: when the slowest sample exceeds
//! `budget_ms` the receipt is a breach and names that worst sample — its
//! index and its measured value — instead of hiding it behind a mean. `p50`
//! is reported alongside `max` for context, but a healthy median never
//! rescues a breached maximum the caller is not shown.
//!
//! Every statistic carries its denominator, the sample count it was computed
//! over (`denominator`, also spelled `sample_count`). With no samples there
//! is no denominator to divide by and nothing was verified: the receipt says
//! `status: "unverified"`, `verified: false`, `passed: false`, with `null`
//! statistics — empty evidence is never a pass.
//!
//! Pure: no files, no clock, no process. The caller supplies measured startup
//! times as [`Sample`]s. This module is deliberately std-only and defines its
//! own JSON-shaped [`Value`] and [`Result`] so it can be compiled and tested
//! on its own (`rustc --test tests/startup_budget.rs`) and included by path
//! from the receipt tests without any crate wiring.

use std::collections::BTreeMap;
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-startup-budget/1";

/// One measured startup latency, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    /// Measured startup time for this sample, in milliseconds.
    pub startup_ms: u64,
}

impl Sample {
    /// A sample measured at `startup_ms`.
    pub fn new(startup_ms: u64) -> Self {
        Self { startup_ms }
    }
}

/// A compact, self-contained JSON-shaped value.
///
/// Objects are `BTreeMap`s, so canonical serialisation is independent of
/// insertion order and a receipt renders identically however it was built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(BTreeMap<String, Value>),
}

impl Value {
    /// Read a field from an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(map) => map.get(key),
            _ => None,
        }
    }

    /// Borrow as a string, when that is the variant.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow as a boolean, when that is the variant.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    /// Borrow as an unsigned integer, when that is the variant.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(number) => Some(*number),
            _ => None,
        }
    }

    /// Borrow as an array, when that is the variant.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// Compact canonical JSON: object keys sorted, no insignificant whitespace.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_canonical(self, &mut out);
        out
    }
}

/// Why CLI-shaped arguments could not be read as a budget check.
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

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result type used by this module, so the public entry reads
/// `run(args: &Value) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, Error>;

/// Build an object value from key/value pairs.
fn obj(entries: &[(&str, Value)]) -> Value {
    Value::Obj(
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect(),
    )
}

/// Check measured startups against `budget_ms` and return the receipt.
///
/// `max_ms` gates the budget: `breach` is true exactly when the largest
/// sample exceeds the budget, and the receipt then names that worst sample
/// by `worst_index`/`worst_ms` and in `reason`. `p50_ms` is the lower median
/// of the sorted samples — element `(n - 1) / 2` — reported for context only.
/// `denominator` and `sample_count` both spell the count every statistic was
/// computed over. With no samples the receipt is honest emptiness: `null`
/// statistics, `verified: false`, `passed: false`, `status: "unverified"`.
pub fn check(samples: &[Sample], budget_ms: u64) -> Value {
    let denominator = samples.len() as u64;
    let measured: Vec<Value> = samples.iter().map(|s| Value::Num(s.startup_ms)).collect();

    if samples.is_empty() {
        return obj(&[
            ("schema", Value::Str(SCHEMA.to_string())),
            ("budget_ms", Value::Num(budget_ms)),
            ("sample_count", Value::Num(0)),
            ("denominator", Value::Num(0)),
            ("samples", Value::Arr(measured)),
            ("max_ms", Value::Null),
            ("p50_ms", Value::Null),
            ("worst", Value::Null),
            ("worst_index", Value::Null),
            ("worst_ms", Value::Null),
            ("breach", Value::Bool(false)),
            ("passed", Value::Bool(false)),
            ("verified", Value::Bool(false)),
            ("status", Value::Str("unverified".to_string())),
            (
                "reason",
                Value::Str("no samples: unverified; empty evidence never passes".to_string()),
            ),
        ]);
    }

    // First sample holding the maximum: a strict `>` keeps the earliest
    // worst, so the named index is stable when several samples tie.
    let (worst_index, worst_ms) = samples.iter().enumerate().fold(
        (0usize, samples[0].startup_ms),
        |(index, best), (i, s)| {
            if s.startup_ms > best {
                (i, s.startup_ms)
            } else {
                (index, best)
            }
        },
    );

    let mut sorted: Vec<u64> = samples.iter().map(|s| s.startup_ms).collect();
    sorted.sort_unstable();
    let p50_ms = sorted[(sorted.len() - 1) / 2];

    let breach = worst_ms > budget_ms;
    let reason = if breach {
        format!(
            "max {worst_ms}ms exceeds budget {budget_ms}ms: worst sample \
             index {worst_index} at {worst_ms}ms over {denominator} sample(s)"
        )
    } else {
        format!("max {worst_ms}ms within budget {budget_ms}ms over {denominator} sample(s)")
    };

    obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("budget_ms", Value::Num(budget_ms)),
        ("sample_count", Value::Num(denominator)),
        ("denominator", Value::Num(denominator)),
        ("samples", Value::Arr(measured)),
        ("max_ms", Value::Num(worst_ms)),
        ("p50_ms", Value::Num(p50_ms)),
        (
            "worst",
            obj(&[
                ("index", Value::Num(worst_index as u64)),
                ("startup_ms", Value::Num(worst_ms)),
            ]),
        ),
        ("worst_index", Value::Num(worst_index as u64)),
        ("worst_ms", Value::Num(worst_ms)),
        ("breach", Value::Bool(breach)),
        ("passed", Value::Bool(!breach)),
        ("verified", Value::Bool(true)),
        (
            "status",
            Value::Str(if breach { "breach" } else { "pass" }.to_string()),
        ),
        ("reason", Value::Str(reason)),
    ])
}

/// CLI-shaped entry point: read `budget_ms` and `samples` from an object and
/// return the [`check`] receipt.
///
/// `budget_ms` is required — a budget is never invented, so a missing or
/// non-integer budget is an error naming the field. `samples` is an array of
/// unsigned integers or of `{"startup_ms": n}` objects; a missing or `null`
/// `samples` reads as no evidence and yields the honest unverified receipt
/// from [`check`], never a pass. A malformed sample is an error naming its
/// index.
pub fn run(args: &Value) -> Result<Value> {
    let budget_ms = args
        .get("budget_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            Error::new("missing 'budget_ms' unsigned integer: a budget is never invented")
        })?;
    let samples = parse_samples(args)?;
    Ok(check(&samples, budget_ms))
}

fn parse_samples(args: &Value) -> Result<Vec<Sample>> {
    match args.get("samples") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_sample(item, index))
            .collect(),
        Some(_) => Err(Error::new("`samples` must be an array")),
    }
}

fn parse_sample(value: &Value, index: usize) -> Result<Sample> {
    match value {
        Value::Num(startup_ms) => Ok(Sample::new(*startup_ms)),
        Value::Obj(_) => value
            .get("startup_ms")
            .and_then(Value::as_u64)
            .map(Sample::new)
            .ok_or_else(|| {
                Error::new(format!(
                    "sample {index} is missing an unsigned integer 'startup_ms'"
                ))
            }),
        _ => Err(Error::new(format!(
            "sample {index} must be an unsigned integer or an object with 'startup_ms'"
        ))),
    }
}

/// Write one value as compact canonical JSON.
fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Num(number) => out.push_str(&number.to_string()),
        Value::Str(text) => write_quoted(text, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Obj(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_quoted(key, out);
                out.push(':');
                write_canonical(item, out);
            }
            out.push('}');
        }
    }
}

/// Write a quoted JSON string, escaping the characters that must not appear
/// literally.
fn write_quoted(text: &str, out: &mut String) {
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
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}
