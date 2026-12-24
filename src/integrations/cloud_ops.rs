//! Wave-6 F155 — cloud ops pack: capacity and cost measured from real counters.
//!
//! A [`Counter`] is a pair of measured totals an operator already collected:
//! how many calls happened (`calls`) and what those calls actually cost in
//! aggregate (`total_micros`). Nothing here estimates a price. [`cost_per_call`]
//! is the quotient of those two measured totals — total divided by calls — and
//! [`capacity`] is the signed distance from the measured calls to a ceiling
//! the caller supplies. Every number in a receipt is either an input the
//! caller measured or arithmetic on such inputs.
//!
//! # Measured, never estimated
//!
//! When `calls` is zero there is no measured cost per call, so the result is
//! [`Value::Null`] — an honest "not measured" — never a guessed rate and never
//! a division by zero. A measured zero is different: positive calls with a
//! zero total really did cost nothing in aggregate, so that quotient is
//! `UInt(0)`, not null. [`capacity`] is likewise signed: calls past the
//! ceiling produce a negative headroom rather than a saturated zero that
//! would hide an overrun.
//!
//! No rate, price, ceiling or allowance is hardcoded in this module. Ceilings
//! and totals arrive as arguments or JSON fields; the module only divides
//! and subtracts what it is given.
//!
//! [`run`] is the JSON entry point. It reads
//! `{"calls": …, "total_micros": …, "ceiling_calls": …}`, where
//! `ceiling_calls` is optional: without a supplied ceiling the headroom is
//! null, because no ceiling was measured against. The receipt is
//! `{"schema", "calls", "total_micros", "cost_per_call_micros",
//! "ceiling_calls", "headroom_calls", "basis"}` with `basis` naming the
//! measured counters the figures came from.
//!
//! Pure over its arguments: no files, network, clock or model. Deliberately
//! std-only, with a small local [`Value`] so the module compiles and tests
//! standalone with `rustc --test`; the crate boundary maps it to
//! `serde_json::Value` if a caller needs that shape.

use std::fmt::Write as _;

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-cloud-ops/1";

/// A pair of measured totals: calls made and aggregate cost of those calls.
///
/// Both fields are counts an operator measured; this module never derives
/// one from the other or fills a missing measurement with a plausible value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counter {
    /// Calls actually made.
    pub calls: u64,
    /// Aggregate cost of those calls, in the caller's smallest unit.
    pub total_micros: u64,
}

/// A small JSON-shaped value so a receipt can be rendered without a
/// dependency on a JSON crate. Maps to `serde_json::Value` at the crate edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON unsigned integer.
    UInt(u64),
    /// JSON signed integer; headroom needs the sign when a ceiling is passed.
    Int(i128),
    /// JSON number with a fractional part (a non-divisible measured quotient).
    Float(f64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// The field named `key` when this value is an object carrying it.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// This value as a `u64`, when it is a non-negative integer.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::UInt(n) => Some(*n),
            Self::Int(n) if *n >= 0 && *n <= i128::from(u64::MAX) => Some(*n as u64),
            Self::Float(n)
                if n.is_finite() && n.fract() == 0.0 && *n >= 0.0 && *n <= u64::MAX as f64 =>
            {
                Some(*n as u64)
            }
            _ => None,
        }
    }

    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

/// Error returned when a receipt cannot be built from the supplied counters.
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

/// Measured cost per call: `total_micros` divided by `calls`.
///
/// Returns [`Value::Null`] when `calls` is zero — with no calls there is no
/// measured quotient, and inventing one would be an estimate. Otherwise the
/// exact quotient: [`Value::UInt`] when the total divides evenly by the call
/// count, [`Value::Float`] for the fractional average when it does not. A
/// zero total over positive calls is a measured `UInt(0)`, distinct from the
/// null above.
#[must_use]
pub fn cost_per_call(c: &Counter) -> Value {
    if c.calls == 0 {
        return Value::Null;
    }
    if c.total_micros.is_multiple_of(c.calls) {
        Value::UInt(c.total_micros / c.calls)
    } else {
        Value::Float(c.total_micros as f64 / c.calls as f64)
    }
}

/// Headroom against a caller-supplied ceiling: `ceiling_calls - calls`.
///
/// Signed on purpose: calls past the ceiling read as a negative headroom
/// whose magnitude is the overrun, never a saturated zero.
#[must_use]
pub fn capacity(c: &Counter, ceiling_calls: u64) -> Value {
    Value::Int(i128::from(ceiling_calls) - i128::from(c.calls))
}

/// A required non-negative integer field, read from an input object.
fn required_u64(args: &Value, name: &str) -> Result<u64> {
    let value = args
        .get(name)
        .ok_or_else(|| Error::new(format!("missing '{name}'")))?;
    value
        .as_u64()
        .ok_or_else(|| Error::new(format!("'{name}' must be a non-negative integer")))
}

/// CLI-shaped entry point: build the capacity/cost receipt from counters.
///
/// Accepted shape: `{"calls": …, "total_micros": …, "ceiling_calls": …}`.
/// `calls` and `total_micros` are required; `ceiling_calls` is optional and
/// its headroom is null when absent.
///
/// # Errors
///
/// Returns an error — and emits no receipt — when a required field is
/// missing or is not a non-negative integer, or when a supplied
/// `ceiling_calls` is not a non-negative integer.
pub fn run(args: &Value) -> Result<Value> {
    let counter = Counter {
        calls: required_u64(args, "calls")?,
        total_micros: required_u64(args, "total_micros")?,
    };
    let (ceiling_calls, headroom_calls) = match args.get("ceiling_calls") {
        Some(value) => {
            let ceiling = value
                .as_u64()
                .ok_or_else(|| Error::new("'ceiling_calls' must be a non-negative integer"))?;
            (Value::UInt(ceiling), capacity(&counter, ceiling))
        }
        None => (Value::Null, Value::Null),
    };
    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("calls".to_owned(), Value::UInt(counter.calls)),
        ("total_micros".to_owned(), Value::UInt(counter.total_micros)),
        ("cost_per_call_micros".to_owned(), cost_per_call(&counter)),
        ("ceiling_calls".to_owned(), ceiling_calls),
        ("headroom_calls".to_owned(), headroom_calls),
        (
            "basis".to_owned(),
            Value::Str("measured_counters".to_owned()),
        ),
    ]))
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::UInt(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Int(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Float(n) => {
            if n.is_finite() {
                let _ = write!(out, "{n}");
            } else {
                out.push_str("null");
            }
        }
        Value::Str(s) => write_json_string(s, out),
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

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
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
