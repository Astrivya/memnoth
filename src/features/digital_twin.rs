//! Wave-6 F83 — codebase digital twin (missed-event detection).
//!
//! This module answers one narrow question: given the events a codebase
//! should have produced and the events its twin actually recorded, which
//! expected events were missed? Every input arrives as a value; there is no
//! I/O, no clock, no network and no model work.
//!
//! The module is std-only so it can be compiled and tested on its own
//! (`rustc --test tests/digital_twin.rs`); the crate wires it in with
//! `pub mod digital_twin;` in `lib.rs`.
//!
//! # Identity and matching
//!
//! An event's identity is `(at_ms, kind)` only — `detail` is payload, not
//! identity. [`detect`] matches expected to observed events by that identity
//! as a multiset: each observed event can satisfy at most one expected
//! event, so a duplicated identity needs a duplicated observation. Matching
//! is order-independent. An expected event with no unconsumed observed
//! counterpart is *missed*; an observed event left over is *unexpected*. A
//! matched pair whose `detail` differs still matches, but is counted as a
//! detail mismatch.
//!
//! # Lag and divergence badges
//!
//! The receipt carries two badge counts. `divergence_n` is
//! `missed_n + unexpected_n + detail_mismatch_n`: every way the twin and the
//! expected stream disagree, counted once. `lag_ms` is the expected stream's
//! watermark (its greatest `at_ms`) minus the matched watermark (the
//! greatest `at_ms` among matched events, or 0 when nothing matched). It is
//! deliberately *not* measured from the greatest observed timestamp: an
//! unexpected future event must not be able to hide a missed one by making
//! the twin look current. A missed event has no observed timestamp at all,
//! so its row reports `lag_ms: null` rather than an invented 0.
//!
//! With no events on either side the status is `no_data` and `lag_ms` is 0
//! because both watermarks are 0 — an empty twin stream is not evidence that
//! the twin is in sync.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-digital-twin/1";

/// One codebase event, on either the expected or the observed side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// When the event occurred, in milliseconds.
    pub at_ms: u64,
    /// What kind of event it was (for example `edit` or `test`).
    pub kind: String,
    /// Human-readable payload naming what happened.
    pub detail: String,
}

impl Event {
    /// Build an event from its timestamp, kind and detail.
    pub fn new(at_ms: u64, kind: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            at_ms,
            kind: kind.into(),
            detail: detail.into(),
        }
    }

    /// The identity this event is matched by: `(at_ms, kind)`.
    pub fn identity(&self) -> (u64, &str) {
        (self.at_ms, self.kind.as_str())
    }

    /// The auditable receipt row for this event.
    fn to_row(&self) -> Value {
        Value::Obj(vec![
            ("at_ms".to_owned(), Value::Num(self.at_ms)),
            ("kind".to_owned(), Value::Str(self.kind.clone())),
            ("detail".to_owned(), Value::Str(self.detail.clone())),
        ])
    }
}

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

    fn as_str_ref(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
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

/// Compare an expected event stream with the stream a twin observed.
///
/// Events match by `(at_ms, kind)` identity, consumed one-for-one in input
/// order within each identity. The receipt names every missed and unexpected
/// event, counts detail mismatches among matched pairs, and reports the lag
/// and divergence badges described in the module docs. Counts always account
/// for every input: `matched_n + missed_n == expected_n` and
/// `matched_n + unexpected_n == observed_n`.
pub fn detect(expected: &[Event], observed: &[Event]) -> Value {
    let mut pool: BTreeMap<(u64, String), VecDeque<usize>> = BTreeMap::new();
    for (index, event) in observed.iter().enumerate() {
        pool.entry((event.at_ms, event.kind.clone()))
            .or_default()
            .push_back(index);
    }

    let mut consumed = vec![false; observed.len()];
    let mut matched_n: u64 = 0;
    let mut matched_watermark_ms: u64 = 0;
    let mut missed: Vec<Value> = Vec::new();
    let mut detail_mismatches: Vec<Value> = Vec::new();

    for event in expected {
        let key = (event.at_ms, event.kind.clone());
        let counterpart = pool
            .get_mut(&key)
            .and_then(VecDeque::pop_front)
            .map(|index| {
                consumed[index] = true;
                &observed[index]
            });
        match counterpart {
            Some(seen) => {
                matched_n += 1;
                matched_watermark_ms = matched_watermark_ms.max(event.at_ms);
                if seen.detail != event.detail {
                    detail_mismatches.push(Value::Obj(vec![
                        ("at_ms".to_owned(), Value::Num(event.at_ms)),
                        ("kind".to_owned(), Value::Str(event.kind.clone())),
                        (
                            "expected_detail".to_owned(),
                            Value::Str(event.detail.clone()),
                        ),
                        (
                            "observed_detail".to_owned(),
                            Value::Str(seen.detail.clone()),
                        ),
                    ]));
                }
            }
            None => {
                let mut row = event.to_row();
                if let Value::Obj(fields) = &mut row {
                    fields.push(("lag_ms".to_owned(), Value::Null));
                }
                missed.push(row);
            }
        }
    }

    let unexpected: Vec<Value> = observed
        .iter()
        .enumerate()
        .filter(|(index, _)| !consumed[*index])
        .map(|(_, event)| event.to_row())
        .collect();

    let expected_watermark_ms = expected.iter().map(|event| event.at_ms).max().unwrap_or(0);
    let lag_ms = expected_watermark_ms.saturating_sub(matched_watermark_ms);
    let missed_n = missed.len() as u64;
    let unexpected_n = unexpected.len() as u64;
    let detail_mismatch_n = detail_mismatches.len() as u64;
    let divergence_n = missed_n + unexpected_n + detail_mismatch_n;

    let status = if expected.is_empty() && observed.is_empty() {
        "no_data"
    } else if divergence_n == 0 {
        "in_sync"
    } else {
        "diverged"
    };

    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("kind".to_owned(), Value::Str("digital_twin".to_owned())),
        ("status".to_owned(), Value::Str(status.to_owned())),
        ("expected_n".to_owned(), Value::Num(expected.len() as u64)),
        ("observed_n".to_owned(), Value::Num(observed.len() as u64)),
        ("matched_n".to_owned(), Value::Num(matched_n)),
        ("missed_n".to_owned(), Value::Num(missed_n)),
        ("unexpected_n".to_owned(), Value::Num(unexpected_n)),
        (
            "detail_mismatch_n".to_owned(),
            Value::Num(detail_mismatch_n),
        ),
        ("divergence_n".to_owned(), Value::Num(divergence_n)),
        ("lag_ms".to_owned(), Value::Num(lag_ms)),
        (
            "expected_watermark_ms".to_owned(),
            Value::Num(expected_watermark_ms),
        ),
        (
            "matched_watermark_ms".to_owned(),
            Value::Num(matched_watermark_ms),
        ),
        (
            "badges".to_owned(),
            Value::Obj(vec![
                ("missed".to_owned(), Value::Num(missed_n)),
                ("unexpected".to_owned(), Value::Num(unexpected_n)),
                ("divergent".to_owned(), Value::Num(divergence_n)),
                ("lag_ms".to_owned(), Value::Num(lag_ms)),
            ]),
        ),
        ("missed".to_owned(), Value::Arr(missed)),
        ("unexpected".to_owned(), Value::Arr(unexpected)),
        (
            "detail_mismatches".to_owned(),
            Value::Arr(detail_mismatches),
        ),
        (
            "note".to_owned(),
            Value::Str(
                "lag_ms is the expected watermark minus the matched watermark; a missed \
                 event has no observed timestamp, so its lag_ms is null, never 0"
                    .to_owned(),
            ),
        ),
    ])
}

/// CLI-shaped entry point: parse JSON args and return a detection receipt.
///
/// Args must be an object with `expected` and `observed`, each an array of
/// event objects `{"at_ms": <unsigned int>, "kind": "...", "detail": "..."}`.
/// `detail` may be omitted and defaults to an empty string. Malformed
/// arguments are an error, so a bad call can never be mistaken for a healthy,
/// empty comparison; empty arrays on both sides are an honest `no_data`
/// receipt from [`detect`], not an error.
pub fn run(args: &Value) -> Result<Value> {
    let expected = parse_events(args, "expected")?;
    let observed = parse_events(args, "observed")?;
    Ok(detect(&expected, &observed))
}

/// Parse one named event array out of `args`.
fn parse_events(args: &Value, name: &str) -> Result<Vec<Event>> {
    let items = field(args, name)
        .and_then(|value| match value {
            Value::Arr(items) => Some(items),
            _ => None,
        })
        .ok_or_else(|| Error::new(format!("args.{name} must be an array of events")))?;

    let mut events = Vec::with_capacity(items.len());
    for item in items {
        let at_ms = field(item, "at_ms")
            .and_then(Value::as_num_ref)
            .copied()
            .ok_or_else(|| {
                Error::new(format!(
                    "each event in '{name}' needs an unsigned-integer at_ms"
                ))
            })?;
        let kind = field(item, "kind")
            .and_then(Value::as_str_ref)
            .ok_or_else(|| Error::new(format!("each event in '{name}' needs a kind string")))?
            .to_owned();
        let detail = match field(item, "detail") {
            Some(Value::Str(text)) => text.clone(),
            Some(_) => {
                return Err(Error::new(format!(
                    "each event in '{name}' needs a detail string"
                )));
            }
            None => String::new(),
        };
        events.push(Event::new(at_ms, kind, detail));
    }
    Ok(events)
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
