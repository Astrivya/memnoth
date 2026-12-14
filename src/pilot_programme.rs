//! Wave-6 F166 — trial and pilot programme operations: a defined denominator.
//!
//! A pilot programme reports a success rate, and a rate is only as honest as
//! its denominator. This module fixes both before any arithmetic happens:
//!
//! * **Success is defined up front.** A pilot counts as a success only when
//!   it was *qualified* for the programme and it *succeeded* at the stated
//!   criteria. `qualified && succeeded` is the whole definition; nothing is
//!   inferred after the fact from a pilot that merely finished.
//! * **The denominator is defined up front.** Only qualified pilots enter
//!   it. An unqualified pilot is excluded from the numerator *and* the
//!   denominator, and is named in `excluded_unqualified` so the exclusion
//!   is auditable rather than silent.
//! * **The rate is never assumed.** When no pilot qualified, the
//!   denominator is zero and `success_rate` is `null` — there is no pilot
//!   population to divide by, so no rate is fabricated. A caller that
//!   needs a number must first produce a qualified pilot.
//!
//! [`evaluate`] is the pure core over a slice of [`Pilot`]s; [`run`] is the
//! CLI-shaped entry point that reads pilots from a JSON-shaped [`Value`]
//! and returns the same receipt. Every pilot is either counted
//! (`counted + excluded == total`) or named as excluded, so the receipt
//! reconciles by construction.
//!
//! This module runs no model, process, network, clock, or file access. It
//! is std-only and defines its own JSON-shaped [`Value`] and [`Result`] so
//! it can be compiled on its own (`rustc --test tests/pilot_programme.rs`)
//! and included by path from the receipt tests without any crate wiring.
//! The crate wires it in with `pub mod pilot_programme;` in `src/lib.rs`.

use std::collections::BTreeMap;
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-pilot-programme/1";

/// Reason recorded on a pilot row excluded from the denominator.
pub const EXCLUDED_REASON: &str = "unqualified: excluded from denominator";

/// One pilot in the programme: whether it qualified, and whether it met
/// the success criteria.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pilot {
    /// Stable name of the pilot; the name an exclusion is recorded under.
    pub id: String,
    /// Whether the pilot qualified for the programme. Only qualified
    /// pilots enter the denominator.
    pub qualified: bool,
    /// Whether the pilot succeeded. Counts only when `qualified` is true.
    pub succeeded: bool,
}

impl Pilot {
    /// A pilot named `id`, with its qualification and outcome.
    pub fn new(id: impl Into<String>, qualified: bool, succeeded: bool) -> Self {
        Self {
            id: id.into(),
            qualified,
            succeeded,
        }
    }
}

/// A compact, self-contained JSON-shaped value.
///
/// Objects are `BTreeMap`s, so canonical serialisation is independent of
/// insertion order and the receipt hash is reproducible for the same
/// programme. `Float` carries a success rate; it is never produced for a
/// zero denominator, where the rate is [`Value::Null`] instead.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Float(f64),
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

    /// Borrow as a float; an unsigned integer widens to one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(rate) => Some(*rate),
            Self::Num(number) => Some(*number as f64),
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

/// Why CLI-shaped arguments could not be read as pilots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PilotError {
    /// A field was missing, the wrong type, or the wrong shape.
    Invalid(String),
}

impl fmt::Display for PilotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(detail) => write!(f, "invalid pilot programme input: {detail}"),
        }
    }
}

impl std::error::Error for PilotError {}

/// Result type used by this module, so the public entry reads
/// `run(args: &Value) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, PilotError>;

/// Evaluate a pilot programme and return its receipt.
///
/// The denominator is the qualified pilots only. `success_count` counts
/// qualified pilots that succeeded; an unqualified pilot that succeeded
/// still counts nowhere, and its `id` is named in `excluded_unqualified`
/// (input order) instead. `success_rate` is `success_count / denominator`
/// as a float, or `null` when the denominator is zero — the rate is null
/// rather than assumed. `success_rate_fraction` carries the same ratio as
/// the raw `numerator`/`denominator` counts for audit, or `null` at a zero
/// denominator.
pub fn evaluate(pilots: &[Pilot]) -> Value {
    let denominator = pilots.iter().filter(|pilot| pilot.qualified).count() as u64;
    let success_count = pilots
        .iter()
        .filter(|pilot| pilot.qualified && pilot.succeeded)
        .count() as u64;

    let excluded_unqualified: Vec<Value> = pilots
        .iter()
        .filter(|pilot| !pilot.qualified)
        .map(|pilot| Value::Str(pilot.id.clone()))
        .collect();
    let excluded_count = excluded_unqualified.len() as u64;

    let (success_rate, success_rate_fraction) = if denominator == 0 {
        (Value::Null, Value::Null)
    } else {
        (
            Value::Float(success_count as f64 / denominator as f64),
            obj(&[
                ("numerator", Value::Num(success_count)),
                ("denominator", Value::Num(denominator)),
            ]),
        )
    };

    let rows: Vec<Value> = pilots
        .iter()
        .map(|pilot| {
            obj(&[
                ("id", Value::Str(pilot.id.clone())),
                ("qualified", Value::Bool(pilot.qualified)),
                ("succeeded", Value::Bool(pilot.succeeded)),
                ("counted", Value::Bool(pilot.qualified)),
                (
                    "reason",
                    if pilot.qualified {
                        Value::Null
                    } else {
                        Value::Str(EXCLUDED_REASON.to_string())
                    },
                ),
            ])
        })
        .collect();

    let mut receipt = obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        (
            "note",
            Value::Str(
                "Denominator is qualified pilots only; success_rate is null when no pilot qualified."
                    .to_string(),
            ),
        ),
        ("total", Value::Num(pilots.len() as u64)),
        ("denominator", Value::Num(denominator)),
        ("qualified_count", Value::Num(denominator)),
        ("success_count", Value::Num(success_count)),
        ("succeeded_count", Value::Num(success_count)),
        ("excluded_count", Value::Num(excluded_count)),
        ("excluded_unqualified", Value::Arr(excluded_unqualified)),
        ("success_rate", success_rate),
        ("success_rate_fraction", success_rate_fraction),
        (
            "reconciles",
            Value::Bool(denominator + excluded_count == pilots.len() as u64),
        ),
        ("pilots", Value::Arr(rows)),
    ]);
    let digest = receipt_hash(&receipt.to_json());
    if let Value::Obj(map) = &mut receipt {
        map.insert("receipt_hash".to_string(), Value::Str(digest));
    }
    receipt
}

/// CLI-shaped entry point: read `pilots` from an object (or the array
/// directly) and return the [`evaluate`] receipt.
///
/// Each pilot is an object `{id, qualified, succeeded}` or a
/// `[id, qualified, succeeded]` array. A missing or null `pilots` field
/// is an empty programme — denominator zero, rate null — never an assumed
/// rate. A blank or repeated `id` is an error naming the pilot, because an
/// exclusion recorded under an empty or shared name cannot be audited.
/// Missing or wrongly typed fields are errors; no qualification or outcome
/// is defaulted.
pub fn run(args: &Value) -> Result<Value> {
    let rows: Vec<&Value> = match args {
        Value::Arr(items) => items.iter().collect(),
        _ => match args.get("pilots") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Arr(items)) => items.iter().collect(),
            Some(_) => {
                return Err(PilotError::Invalid("`pilots` must be an array".to_string()));
            }
        },
    };
    let mut pilots: Vec<Pilot> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let pilot = parse_pilot(row, index)?;
        if pilot.id.trim().is_empty() {
            return Err(PilotError::Invalid(format!(
                "pilot {index} has an empty id; its exclusion could not be named"
            )));
        }
        if pilots.iter().any(|seen| seen.id == pilot.id) {
            return Err(PilotError::Invalid(format!(
                "duplicate pilot id '{}'; its exclusion could not be named per pilot",
                pilot.id
            )));
        }
        pilots.push(pilot);
    }
    Ok(evaluate(&pilots))
}

/// Parse one pilot row, naming the field that failed.
fn parse_pilot(row: &Value, index: usize) -> Result<Pilot> {
    let (id, qualified, succeeded) = match row {
        Value::Arr(triple) if triple.len() == 3 => (
            triple[0].as_str().ok_or_else(|| {
                PilotError::Invalid(format!("pilot {index} has a non-string id"))
            })?,
            triple[1].as_bool().ok_or_else(|| {
                PilotError::Invalid(format!("pilot {index} has a non-boolean qualified"))
            })?,
            triple[2].as_bool().ok_or_else(|| {
                PilotError::Invalid(format!("pilot {index} has a non-boolean succeeded"))
            })?,
        ),
        Value::Obj(_) => (
            row.get("id").and_then(Value::as_str).ok_or_else(|| {
                PilotError::Invalid(format!("pilot {index} is missing a string 'id'"))
            })?,
            row.get("qualified").and_then(Value::as_bool).ok_or_else(|| {
                PilotError::Invalid(format!(
                    "pilot {index} is missing a boolean 'qualified'; qualification is never assumed"
                ))
            })?,
            row.get("succeeded").and_then(Value::as_bool).ok_or_else(|| {
                PilotError::Invalid(format!(
                    "pilot {index} is missing a boolean 'succeeded'; outcome is never assumed"
                ))
            })?,
        ),
        _ => {
            return Err(PilotError::Invalid(format!(
                "pilot {index} must be an [id, qualified, succeeded] array or an object"
            )));
        }
    };
    Ok(Pilot {
        id: id.to_string(),
        qualified,
        succeeded,
    })
}

/// Build an object value from key/value pairs.
fn obj(entries: &[(&str, Value)]) -> Value {
    Value::Obj(
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect(),
    )
}

/// Deterministic 64-bit FNV-1a receipt hash, lowercase hex.
fn receipt_hash(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Write one value as compact canonical JSON.
fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Num(number) => out.push_str(&number.to_string()),
        Value::Float(rate) => {
            if rate.is_finite() {
                out.push_str(&rate.to_string());
            } else {
                out.push_str("null");
            }
        }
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
            c => out.push(c),
        }
    }
    out.push('"');
}
