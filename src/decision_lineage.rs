//! Wave-6 F43 — decision lineage timeline: decisions ordered by when they were
//! made, with outcome closure counted and reopening recorded.
//!
//! A decision is *closed* when it carries a recorded outcome and has not
//! been reopened. [`reopen`] marks a decision reopened without erasing its
//! outcome: the outcome stays as history, but the decision counts as open
//! again until it is closed anew. [`timeline`] renders the resulting order
//! and counts; [`run`] parses caller-held decisions, applies an optional
//! reopen to its own parsed copy, and emits an `mn-decision-lineage/1`
//! receipt.
//!
//! # Fail closed
//!
//! Reopening an unknown id through [`run`] is an error and emits no
//! receipt, so a mistyped id can never read as a recorded reopen. The
//! direct [`reopen`] helper answers `false` for the same case and changes
//! nothing.
//!
//! # Standalone
//!
//! This module is std-only so it compiles with a plain `rustc` and its
//! receipt tests run with `rustc --test`. `Value` is a small JSON-shaped
//! enum that maps to `serde_json::Value` at the crate edge. The crate
//! wires it in with `pub mod decision_lineage;` in `src/lib.rs`. Timestamps
//! are caller-supplied milliseconds since the Unix epoch; they are only
//! ever compared with each other. This module reads no files, clock or
//! network.

use std::collections::BTreeMap;

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-decision-lineage/1";

/// Result type local to this module so [`run`] also compiles on its own
/// with plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// One recorded decision and, when it has one, its outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// Stable identifier of this decision. Unique within a timeline.
    pub id: String,
    /// Human-readable title of the decision.
    pub title: String,
    /// When the decision was made, in milliseconds since the Unix epoch.
    pub at_ms: u64,
    /// The recorded outcome, when one has been registered. A blank outcome
    /// is kept verbatim but never counts as closure.
    pub outcome: Option<String>,
    /// Whether this decision was reopened after its outcome was recorded.
    /// Reopening preserves the outcome as history but reopens the decision.
    pub reopened: bool,
}

impl Decision {
    /// A decision with the given fields.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        at_ms: u64,
        outcome: Option<String>,
        reopened: bool,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            at_ms,
            outcome,
            reopened,
        }
    }

    /// Whether an outcome is recorded. Blank text is not an outcome.
    pub fn has_outcome(&self) -> bool {
        self.outcome
            .as_deref()
            .is_some_and(|outcome| !outcome.trim().is_empty())
    }

    /// Whether this decision is closed: an outcome is recorded and the
    /// decision has not been reopened since.
    pub fn is_closed(&self) -> bool {
        !self.reopened && self.has_outcome()
    }
}

/// Decisions in timeline order: `at_ms` ascending, ties broken by id then
/// title, so the same set always yields the same order.
fn sorted(ds: &[Decision]) -> Vec<&Decision> {
    let mut ordered: Vec<&Decision> = ds.iter().collect();
    ordered.sort_by(|a, b| {
        a.at_ms
            .cmp(&b.at_ms)
            .then_with(|| a.id.cmp(&b.id))
            .then_with(|| a.title.cmp(&b.title))
    });
    ordered
}

/// One decision as JSON, in timeline-row shape.
fn render_decision(decision: &Decision) -> Value {
    Value::Obj(vec![
        field("id", s(&decision.id)),
        field("title", s(&decision.title)),
        field("at_ms", n(decision.at_ms)),
        field(
            "outcome",
            match &decision.outcome {
                Some(outcome) => s(outcome),
                None => Value::Null,
            },
        ),
        field("reopened", b(decision.reopened)),
        field("closed", b(decision.is_closed())),
    ])
}

/// Render the lineage timeline for `ds` as a JSON-shaped value.
///
/// Entries are sorted by `at_ms` (see module docs for tie-breaking). The
/// counts are: `count` decisions in total, `closed` with an outcome and
/// not reopened, `open` everything else, `reopened_count` marked reopened,
/// `with_outcome` carrying any non-blank outcome whether reopened or not,
/// and `by_outcome` tallying non-blank outcomes by name in sorted order.
/// The input slice is borrowed, never reordered.
pub fn timeline(ds: &[Decision]) -> Value {
    let ordered = sorted(ds);
    let closed = ordered.iter().filter(|d| d.is_closed()).count();
    let with_outcome = ordered.iter().filter(|d| d.has_outcome()).count();
    let reopened_count = ordered.iter().filter(|d| d.reopened).count();

    let mut by_outcome: BTreeMap<String, u64> = BTreeMap::new();
    for decision in &ordered {
        if let Some(outcome) = decision.outcome.as_deref().filter(|o| !o.trim().is_empty()) {
            *by_outcome.entry(outcome.to_owned()).or_insert(0) += 1;
        }
    }

    Value::Obj(vec![
        field("count", n(ordered.len() as u64)),
        field("closed", n(closed as u64)),
        field("open", n((ordered.len() - closed) as u64)),
        field("reopened_count", n(reopened_count as u64)),
        field("with_outcome", n(with_outcome as u64)),
        field(
            "by_outcome",
            Value::Obj(
                by_outcome
                    .into_iter()
                    .map(|(outcome, tally)| field(&outcome, n(tally)))
                    .collect(),
            ),
        ),
        field(
            "decisions",
            Value::Arr(ordered.iter().map(|d| render_decision(d)).collect()),
        ),
    ])
}

/// Mark the decision named `id` reopened, keeping its outcome as history.
///
/// Returns `true` when such a decision exists (reopening an already
/// reopened decision is an idempotent `true`). An unknown or blank id
/// returns `false` and changes nothing.
pub fn reopen(ds: &mut Vec<Decision>, id: &str) -> bool {
    if id.trim().is_empty() {
        return false;
    }
    match ds.iter_mut().find(|decision| decision.id == id) {
        Some(decision) => {
            decision.reopened = true;
            true
        }
        None => false,
    }
}

/// Build the `mn-decision-lineage/1` receipt for one call.
///
/// `args` is either an array of decisions or an object with:
///
/// - `decisions`: array of `{id, title, at_ms, outcome, reopened}`, where
///   `title` defaults to empty, `outcome` to null and `reopened` to false;
/// - `reopen_id` (optional): a decision id to reopen in the parsed copy
///   before the timeline is counted. An unknown id is an error — no
///   receipt is emitted — so a refused reopen is never recorded as one.
///
/// The receipt carries the [`timeline`] counts and entries plus `schema`,
/// `reopened_id` (null when no reopen was asked for), `reopen_recorded`,
/// and an `effect` stating that only the parsed copy was touched.
pub fn run(args: &Value) -> Result<Value> {
    let rows = match args {
        Value::Arr(rows) => rows.clone(),
        Value::Obj(_) => match get(args, "decisions") {
            Some(Value::Arr(rows)) => rows.clone(),
            _ => return Err("decision-lineage.run needs a 'decisions' array".to_owned()),
        },
        _ => return Err("decision-lineage.run needs an object or an array".to_owned()),
    };
    let mut decisions: Vec<Decision> = rows.iter().map(parse_decision).collect::<Result<_>>()?;

    let reopened_id: Option<String> = match get(args, "reopen_id") {
        None | Some(Value::Null) => None,
        Some(Value::Str(id)) if !id.trim().is_empty() => Some(id.clone()),
        Some(Value::Str(_)) => {
            return Err("decision-lineage.run 'reopen_id' must not be blank".to_owned());
        }
        Some(_) => return Err("decision-lineage.run 'reopen_id' must be a string".to_owned()),
    };

    let reopen_recorded = match &reopened_id {
        None => false,
        Some(id) => {
            if reopen(&mut decisions, id) {
                true
            } else {
                return Err(format!(
                    "unknown decision id '{id}': reopen refused, no receipt emitted"
                ));
            }
        }
    };

    let Value::Obj(mut fields) = timeline(&decisions) else {
        return Err("timeline did not render as an object".to_owned());
    };
    let mut receipt = vec![field("schema", s(SCHEMA))];
    receipt.append(&mut fields);
    receipt.push(field(
        "reopened_id",
        match &reopened_id {
            Some(id) => s(id),
            None => Value::Null,
        },
    ));
    receipt.push(field("reopen_recorded", b(reopen_recorded)));
    receipt.push(field(
        "effect",
        s("parsed decisions only; caller state unchanged"),
    ));
    Ok(Value::Obj(receipt))
}

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// String, number and boolean shorthands for receipt construction.
fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn n(value: u64) -> Value {
    Value::Num(value)
}

fn b(value: bool) -> Value {
    Value::Bool(value)
}

/// Read an object field by name.
fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

/// An optional string field; null and absent both mean "not supplied".
fn optional_string(value: &Value, key: &str) -> Result<Option<String>> {
    match get(value, key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Str(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("decision field '{key}' must be a string or null")),
    }
}

/// Parse one decision row. A malformed row fails the call; nothing is
/// guessed at.
fn parse_decision(row: &Value) -> Result<Decision> {
    let id = match get(row, "id") {
        Some(Value::Str(id)) if !id.trim().is_empty() => id.clone(),
        _ => return Err("each decision needs a non-empty 'id' string".to_owned()),
    };
    let title = optional_string(row, "title")?.unwrap_or_default();
    let at_ms = match get(row, "at_ms") {
        Some(Value::Num(at_ms)) => *at_ms,
        Some(_) => return Err(format!("decision '{id}' field 'at_ms' must be a number")),
        None => return Err(format!("decision '{id}' needs an 'at_ms' number")),
    };
    let outcome = optional_string(row, "outcome")?;
    let reopened = match get(row, "reopened") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err(format!(
                "decision '{id}' field 'reopened' must be a boolean"
            ));
        }
    };
    Ok(Decision {
        id,
        title,
        at_ms,
        outcome,
        reopened,
    })
}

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
    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(number) => {
            use std::fmt::Write as _;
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
            c if c < '\u{20}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}
