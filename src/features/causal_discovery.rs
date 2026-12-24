//! Wave-6 F85 — causal discovery engine (report-only candidate ranking).
//!
//! This module answers one narrow question: which directed pairs were
//! repeatedly recorded with `cause` preceding `effect`, and how often? An
//! [`Obs`] is one supplied precedence record naming a `cause`, an `effect`,
//! and the record timestamp `at_ms`. The module observes no events itself,
//! and it does not test confounding, mediation, or interventions: [`discover`]
//! only aggregates the supplied records, counts repetitions per directed
//! pair, and ranks candidate edges. A ranked edge is report-only evidence
//! of repeated temporal precedence in the supplied data; it never asserts
//! that the cause produced the effect.
//!
//! The module is std-only so it can be compiled and tested on its own
//! (`rustc --test tests/causal_discovery.rs`); the crate wires it in with
//! `pub mod causal_discovery;` in `lib.rs`.
//!
//! # Ranking and confidence
//!
//! Edges sort by count descending, then by first `at_ms` ascending, then by
//! cause and effect names, so equal inputs always yield an equal receipt
//! regardless of input order. A confidence label describes the repetition
//! count only: one occurrence is `low`, two are `moderate`, and three or
//! more are `repeated`. Reverse pairs are ranked as separate edges, never
//! netted against each other.
//!
//! # Honest denominators
//!
//! `observed_n` counts every supplied row, `offered` counts rows folded
//! into edges, and `skipped` counts rows with a blank cause or effect or a
//! self-pair. `observed_n == offered + skipped`, and the edge counts sum
//! to `offered`. With no offered rows the status is `no_data` and no
//! candidate edges are reported: empty input is not evidence.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-causal-discovery/1";

/// One supplied temporal-precedence record: `cause` was recorded before
/// `effect` in a record timestamped `at_ms`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Obs {
    pub cause: String,
    pub effect: String,
    pub at_ms: u64,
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

/// Repetition-count confidence label for one edge. The label describes how
/// often the precedence was repeated in the supplied data, never how
/// strong any causal claim is: a single occurrence is `low`.
fn confidence_label(count: u64) -> &'static str {
    match count {
        0 | 1 => "low",
        2 => "moderate",
        _ => "repeated",
    }
}

/// One aggregated candidate edge before rendering.
struct Candidate {
    cause: String,
    effect: String,
    times: Vec<u64>,
}

/// Rank candidate edges by repeated temporal precedence in `obs`.
///
/// Rows are grouped by their directed `(cause, effect)` pair after trimming
/// both names. A row with a blank cause or effect, or a self-pair, is
/// skipped and counted rather than folded into an edge. Inputs are borrowed
/// and never mutated; equal inputs always yield an equal receipt.
///
/// The receipt is report-only: it lists how often each precedence was
/// recorded, with `share_milli` as the edge's count over offered rows in
/// thousandths. It does not assert that any cause produced its effect, and
/// with no offered rows it reports `no_data` with no edges.
pub fn discover(obs: &[Obs]) -> Value {
    let mut by_pair: BTreeMap<(String, String), Vec<u64>> = BTreeMap::new();
    let mut offered: u64 = 0;
    let mut skipped: u64 = 0;
    for row in obs {
        let cause = row.cause.trim();
        let effect = row.effect.trim();
        if cause.is_empty() || effect.is_empty() || cause == effect {
            skipped += 1;
            continue;
        }
        offered += 1;
        by_pair
            .entry((cause.to_owned(), effect.to_owned()))
            .or_default()
            .push(row.at_ms);
    }

    let mut candidates: Vec<Candidate> = by_pair
        .into_iter()
        .map(|((cause, effect), mut times)| {
            times.sort_unstable();
            Candidate {
                cause,
                effect,
                times,
            }
        })
        .collect();
    candidates.sort_by(|a, b| {
        b.times
            .len()
            .cmp(&a.times.len())
            .then_with(|| a.times[0].cmp(&b.times[0]))
            .then_with(|| a.cause.cmp(&b.cause))
            .then_with(|| a.effect.cmp(&b.effect))
    });

    let status = if offered > 0 {
        "candidates_ranked"
    } else {
        "no_data"
    };
    let note = if offered > 0 {
        "report-only ranking of repeated temporal precedence in the supplied \
         observations; a candidate edge does not assert that the cause \
         produced the effect"
    } else {
        "no valid precedence observations were supplied; no candidate edges \
         are reported"
    };

    let edges: Vec<Value> = candidates
        .iter()
        .enumerate()
        .map(|(index, candidate)| {
            let count = candidate.times.len() as u64;
            let share_milli = if offered > 0 {
                ((count as u128 * 1_000) / offered as u128) as u64
            } else {
                0
            };
            Value::Obj(vec![
                ("rank".to_owned(), Value::Num(index as u64 + 1)),
                ("cause".to_owned(), Value::Str(candidate.cause.clone())),
                ("effect".to_owned(), Value::Str(candidate.effect.clone())),
                ("count".to_owned(), Value::Num(count)),
                (
                    "confidence".to_owned(),
                    Value::Str(confidence_label(count).to_owned()),
                ),
                ("share_milli".to_owned(), Value::Num(share_milli)),
                ("first_at_ms".to_owned(), Value::Num(candidate.times[0])),
                (
                    "last_at_ms".to_owned(),
                    Value::Num(*candidate.times.last().unwrap_or(&0)),
                ),
                (
                    "occurrences_at_ms".to_owned(),
                    Value::Arr(
                        candidate
                            .times
                            .iter()
                            .map(|at_ms| Value::Num(*at_ms))
                            .collect(),
                    ),
                ),
            ])
        })
        .collect();

    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("kind".to_owned(), Value::Str("causal_discovery".to_owned())),
        ("status".to_owned(), Value::Str(status.to_owned())),
        ("report_only".to_owned(), Value::Bool(true)),
        ("observed_n".to_owned(), Value::Num(obs.len() as u64)),
        ("offered".to_owned(), Value::Num(offered)),
        ("skipped".to_owned(), Value::Num(skipped)),
        (
            "distinct_edges".to_owned(),
            Value::Num(candidates.len() as u64),
        ),
        ("note".to_owned(), Value::Str(note.to_owned())),
        ("edges".to_owned(), Value::Arr(edges)),
    ])
}

/// CLI-shaped entry point: parse JSON args and return a discovery receipt.
///
/// Args must be an object with `observations`, an array whose rows are
/// either objects with `cause` and `effect` strings and an unsigned-integer
/// `at_ms`, or `[cause, effect, at_ms]` triples. Malformed arguments are an
/// error; an empty array is an honest `no_data` receipt from [`discover`],
/// never an error that could be mistaken for a transport failure.
pub fn run(args: &Value) -> Result<Value> {
    let observed_arg = field(args, "observations")
        .ok_or_else(|| Error::new("args.observations must be an array of precedence records"))?;
    let items = match observed_arg {
        Value::Arr(items) => items,
        _ => return Err(Error::new("args.observations must be an array")),
    };

    let mut obs: Vec<Obs> = Vec::with_capacity(items.len());
    for item in items {
        let parsed = match item {
            Value::Obj(_) => field(item, "cause")
                .and_then(Value::as_str_ref)
                .zip(field(item, "effect").and_then(Value::as_str_ref))
                .zip(field(item, "at_ms").and_then(Value::as_num_ref))
                .map(|((cause, effect), at_ms)| Obs {
                    cause: cause.to_owned(),
                    effect: effect.to_owned(),
                    at_ms: *at_ms,
                }),
            Value::Arr(triple) if triple.len() == 3 => triple[0]
                .as_str_ref()
                .zip(triple[1].as_str_ref())
                .zip(triple[2].as_num_ref())
                .map(|((cause, effect), at_ms)| Obs {
                    cause: cause.to_owned(),
                    effect: effect.to_owned(),
                    at_ms: *at_ms,
                }),
            _ => None,
        };
        let row = parsed.ok_or_else(|| {
            Error::new("each observation needs cause, effect, and unsigned-integer at_ms")
        })?;
        obs.push(row);
    }

    Ok(discover(&obs))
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
