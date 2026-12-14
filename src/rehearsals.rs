//! Wave-6 F35 — simulated rehearsals.
//!
//! A rehearsal replays an incident bundle before the live incident does. This
//! module keeps the two halves apart on purpose: [`predict`] reads the bundle
//! and either clears the evidence bar with a verdict or says `report-only`,
//! and [`run`] consumes that receipt to produce a rehearsal result. Neither
//! half writes a file, reads a clock, calls a model or touches a live system.
//!
//! # The evidence bar
//!
//! A verdict is allowed only when the bundle declares a live outcome and at
//! least [`VERDICT_BAR`] distinctly named signals are `observed`. Below that
//! bar the receipt carries `verdict: null` and `score: null` with a named
//! reason. Nothing is zero-filled and no count is invented for a bundle the
//! module could not read; a count with no declared outcome is still not a
//! prediction.
//!
//! # Bundle format
//!
//! One directive per line; blank lines and `#` comments are ignored:
//!
//! ```text
//! incident: checkout-latency
//! expect: contained
//! signal: retry-budget observed
//! signal: rollback-ready observed
//! signal: oncall-ack observed
//! ```
//!
//! `expect` is the live outcome under test (`contained` or `recurred`). A
//! signal's state is `observed` (counts as evidence) or `missing` (reported
//! but not counted). A duplicate signal name, an unknown directive, an
//! unknown state, or a missing/empty incident name makes the whole bundle
//! malformed evidence: the receipt is `report-only`, never a half-parsed
//! verdict. An absent `expect` is reported honestly as "no declared outcome".
//!
//! std-only so it compiles on its own (`rustc --test tests/rehearsals.rs`);
//! the crate wires it in with `pub mod rehearsals;` in `lib.rs`.

use std::collections::BTreeSet;
use std::fmt;
use std::fmt::Write as _;

/// Schema tag on every prediction receipt this module emits.
pub const SCHEMA: &str = "mn-rehearsals/1";
/// Schema tag on every rehearsal result [`run`] returns.
pub const RESULT_SCHEMA: &str = "mn-rehearsal-result/1";
/// Number of distinct `observed` signals required before a verdict is allowed.
pub const VERDICT_BAR: usize = 3;

/// A small JSON-shaped value so a receipt can be rendered without a JSON
/// crate. Maps to `serde_json::Value` at the crate edge.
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
    /// Read an object field by name, if this value is an object holding it.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_object()
            .and_then(|fields| fields.iter().find(|(name, _)| name == key))
            .map(|(_, value)| value)
    }

    /// Borrow the object fields, if this value is an object.
    pub fn as_object(&self) -> Option<&[(String, Value)]> {
        match self {
            Self::Obj(fields) => Some(fields),
            _ => None,
        }
    }

    /// Borrow the items, if this value is an array.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// Borrow the string, if this value is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow the number, if this value is an integer.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(number) => Some(*number),
            _ => None,
        }
    }

    /// Borrow the boolean, if this value is a boolean.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    /// Render this value as compact JSON with stable field order.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Num(number) => {
            let _ = write!(out, "{number}");
        }
        Value::Str(text) => write_string(text, out),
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
            for (index, (name, item)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_string(name, out);
                out.push(':');
                write_json(item, out);
            }
            out.push('}');
        }
    }
}

fn write_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

fn text(value: &str) -> Value {
    Value::Str(value.to_string())
}

fn num(value: usize) -> Value {
    Value::Num(value as u64)
}

/// The only way [`run`] can fail: the caller supplied a malformed receipt.
/// A below-bar prediction is not an error — it is a receipt with no verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RehearsalError {
    /// A field was missing or had the wrong shape.
    Invalid(String),
}

impl fmt::Display for RehearsalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(detail) => write!(f, "invalid rehearsal receipt: {detail}"),
        }
    }
}

impl std::error::Error for RehearsalError {}

/// Result type used by this module, so [`run`] reads `Result<Value>`.
pub type Result<T> = std::result::Result<T, RehearsalError>;

/// One parsed signal: a stable name and whether it was observed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Signal {
    name: String,
    observed: bool,
}

/// A readable bundle: name, optional declared outcome, and signal rows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Bundle {
    incident: String,
    expected: Option<String>,
    signals: Vec<Signal>,
}

/// Parse result. Malformed evidence is distinct from a bundle that merely
/// lacks a declared outcome: both are report-only, with different reasons.
enum Parse {
    Ok(Bundle),
    Malformed,
}

fn parse_bundle(incident: &str) -> Parse {
    let mut title: Option<String> = None;
    let mut expected: Option<String> = None;
    let mut signals: Vec<Signal> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();

    for raw in incident.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((directive, rest)) = line.split_once(':') else {
            return Parse::Malformed;
        };
        let rest = rest.trim();
        match directive.trim() {
            "incident" => {
                if title.is_some() || rest.is_empty() {
                    return Parse::Malformed;
                }
                title = Some(rest.to_string());
            }
            "expect" => {
                if expected.is_some() || (rest != "contained" && rest != "recurred") {
                    return Parse::Malformed;
                }
                expected = Some(rest.to_string());
            }
            "signal" => {
                let mut parts = rest.split_whitespace();
                let Some(name) = parts.next() else {
                    return Parse::Malformed;
                };
                let Some(state) = parts.next() else {
                    return Parse::Malformed;
                };
                if parts.next().is_some() || !seen.insert(name.to_string()) {
                    return Parse::Malformed;
                }
                let observed = match state {
                    "observed" => true,
                    "missing" => false,
                    _ => return Parse::Malformed,
                };
                signals.push(Signal {
                    name: name.to_string(),
                    observed,
                });
            }
            _ => return Parse::Malformed,
        }
    }

    match title {
        Some(incident) => Parse::Ok(Bundle {
            incident,
            expected,
            signals,
        }),
        None => Parse::Malformed,
    }
}

/// Build a prediction receipt. `reason` is the single source of the status:
/// with no reason the bundle cleared the bar, and the verdict is exactly the
/// declared outcome — never a number derived from the signal text.
fn receipt(
    incident: &str,
    expected: Option<&str>,
    signals: &[Signal],
    reason: Option<&str>,
) -> Value {
    let observed = signals.iter().filter(|signal| signal.observed).count();
    let cleared = reason.is_none();
    let score = cleared.then(|| {
        Value::Obj(vec![
            ("clear".to_string(), num(observed)),
            ("total".to_string(), num(signals.len())),
            ("bar".to_string(), num(VERDICT_BAR)),
        ])
    });

    Value::Obj(vec![
        ("schema".to_string(), text(SCHEMA)),
        ("incident".to_string(), text(incident)),
        (
            "expected_outcome".to_string(),
            expected.map(text).unwrap_or(Value::Null),
        ),
        (
            "signals".to_string(),
            Value::Arr(
                signals
                    .iter()
                    .map(|signal| {
                        Value::Obj(vec![
                            ("name".to_string(), text(&signal.name)),
                            ("observed".to_string(), Value::Bool(signal.observed)),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("observed_count".to_string(), num(observed)),
        ("signal_count".to_string(), num(signals.len())),
        ("bar".to_string(), num(VERDICT_BAR)),
        (
            "status".to_string(),
            text(if cleared { "verdict" } else { "report-only" }),
        ),
        (
            "verdict".to_string(),
            match (cleared, expected) {
                (true, Some(outcome)) => text(outcome),
                _ => Value::Null,
            },
        ),
        ("score".to_string(), score.unwrap_or(Value::Null)),
        (
            "reason".to_string(),
            reason.map(text).unwrap_or(Value::Null),
        ),
    ])
}

/// Read an incident bundle and return a prediction receipt.
///
/// The verdict appears only when the bundle declares a live outcome and the
/// number of `observed` signals reaches [`VERDICT_BAR`]. Every other path is
/// `report-only` with `verdict: null` and `score: null`: a thin bundle, a
/// bundle with no declared outcome, and malformed evidence each carry their
/// own reason instead of a fabricated count. Pure: no I/O, no clock.
pub fn predict(incident: &str) -> Value {
    let bundle = match parse_bundle(incident) {
        Parse::Ok(bundle) => bundle,
        Parse::Malformed => {
            return receipt("", None, &[], Some("malformed incident bundle"));
        }
    };

    let observed = bundle
        .signals
        .iter()
        .filter(|signal| signal.observed)
        .count();
    let reason = if bundle.expected.is_none() {
        Some("no declared outcome to predict")
    } else if observed < VERDICT_BAR {
        Some("below the evidence bar")
    } else {
        None
    };

    receipt(
        &bundle.incident,
        bundle.expected.as_deref(),
        &bundle.signals,
        reason,
    )
}

/// A stable identity for a receipt, used in the result so a result can be
/// tied back to the exact prediction it replayed. FNV-1a over the compact
/// JSON: a fingerprint, not a security digest, a clock or a random id.
fn fingerprint(value: &Value) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in value.to_json_string().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Replay a prediction receipt into a rehearsal result.
///
/// A `verdict` receipt is executed: the result echoes the same verdict and
/// score, names the source receipt with a deterministic fingerprint, and
/// states that no live system was touched. A `report-only` receipt is *not*
/// executed: the result carries `executed: false` and keeps verdict and score
/// null, so a caller cannot turn an abstention into a claim by running it.
/// Only malformed receipts are errors. Pure: no I/O, no clock, no writes.
pub fn run(value: &Value) -> Result<Value> {
    let schema = value
        .get("schema")
        .and_then(Value::as_str)
        .ok_or_else(|| RehearsalError::Invalid("missing string 'schema'".to_string()))?;
    if schema != SCHEMA {
        return Err(RehearsalError::Invalid(format!(
            "unknown schema '{schema}', expected '{SCHEMA}'"
        )));
    }
    let status = value
        .get("status")
        .and_then(Value::as_str)
        .ok_or_else(|| RehearsalError::Invalid("missing string 'status'".to_string()))?;
    let incident = value
        .get("incident")
        .and_then(Value::as_str)
        .ok_or_else(|| RehearsalError::Invalid("missing string 'incident'".to_string()))?;

    let (result_status, executed, verdict, score, reason, note) = match status {
        "verdict" => {
            let verdict = value
                .get("verdict")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    RehearsalError::Invalid("a verdict receipt needs a verdict".into())
                })?;
            let score = value
                .get("score")
                .ok_or_else(|| RehearsalError::Invalid("a verdict receipt needs a score".into()))?;
            if score.as_object().is_none() {
                return Err(RehearsalError::Invalid(
                    "a verdict receipt needs an object score".into(),
                ));
            }
            (
                "executed",
                true,
                text(verdict),
                score.clone(),
                Value::Null,
                "Simulated replay of the declared evidence; no live system was touched.",
            )
        }
        "report-only" => (
            "report-only",
            false,
            Value::Null,
            Value::Null,
            value.get("reason").cloned().unwrap_or(Value::Null),
            "Not executed: the bundle did not clear the evidence bar.",
        ),
        other => {
            return Err(RehearsalError::Invalid(format!(
                "unknown receipt status '{other}'"
            )));
        }
    };

    Ok(Value::Obj(vec![
        ("schema".to_string(), text(RESULT_SCHEMA)),
        ("source_schema".to_string(), text(SCHEMA)),
        ("status".to_string(), text(result_status)),
        ("incident".to_string(), text(incident)),
        ("verdict".to_string(), verdict),
        ("score".to_string(), score),
        ("executed".to_string(), Value::Bool(executed)),
        ("reason".to_string(), reason),
        ("rehearsal_id".to_string(), text(&fingerprint(value))),
        ("note".to_string(), text(note)),
    ]))
}
