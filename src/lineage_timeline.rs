//! Wave-6 F43 — Decision lineage timeline: decisions ordered by when they
//! were made, with outcome closure counted and reopening recorded.
//!
//! The proof gate for this item is outcome-closure plus reopen fixtures. A
//! decision is *closed* when it carries a non-blank recorded outcome and has
//! not been reopened. [`run`] reopens only a parsed copy; the outcome stays
//! as history while the decision counts as open again until it is closed anew.
//!
//! # Fail closed
//!
//! Reopening an unknown id through [`run`] is an error and emits no receipt,
//! so a mistyped id can never read as a recorded reopen.
//!
//! # Standalone
//!
//! Std-only so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` is a small JSON-shaped enum that maps to
//! `serde_json::Value` at the crate edge. Timestamps are caller-supplied
//! milliseconds since an epoch and are only ever compared with each other;
//! no file, clock or network is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-lineage-timeline/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// One recorded decision and, when it has one, its outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub id: String,
    pub at_ms: u64,
    pub outcome: Option<String>,
    pub reopened: bool,
}

impl Decision {
    /// Whether an outcome is recorded. Blank text is not an outcome.
    pub fn has_outcome(&self) -> bool {
        self.outcome
            .as_deref()
            .is_some_and(|outcome| !outcome.trim().is_empty())
    }

    /// Whether an outcome is recorded and no reopen has superseded it.
    pub fn is_closed(&self) -> bool {
        !self.reopened && self.has_outcome()
    }
}

/// Mark the decision named `id` reopened, keeping its outcome as history.
///
/// Returns `true` when such a decision exists (reopening an already reopened
/// decision is an idempotent `true`). An unknown or blank id returns `false`
/// and changes nothing.
pub fn reopen(ds: &mut [Decision], id: &str) -> bool {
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

/// Build the `mn-lineage-timeline/1` receipt for one call.
///
/// `args` is either an array of decisions or an object with:
///
/// - `decisions`: array of `{id, at_ms, outcome, reopened}`, where `outcome`
///   defaults to null and `reopened` to false;
/// - `reopen_id` (optional): a decision id to reopen in the parsed copy
///   before the timeline is counted. An unknown id is an error — no receipt
///   is emitted — so a refused reopen is never recorded as one.
///
/// Entries are sorted by `at_ms`, ties broken by id. The counts are `count`,
/// `closed`, `open`, `reopened_count` and `with_outcome`. Caller state is not
/// touched.
pub fn run(args: &Value) -> Result<Value> {
    let rows = match args {
        Value::Arr(rows) => rows.clone(),
        Value::Obj(_) => match get(args, "decisions") {
            Some(Value::Arr(rows)) => rows.clone(),
            _ => return Err("lineage-timeline.run needs a 'decisions' array".to_owned()),
        },
        _ => return Err("lineage-timeline.run needs an object or an array".to_owned()),
    };
    let mut decisions = parse_decisions(&rows)?;

    let reopened_id: Option<String> = match get(args, "reopen_id") {
        None | Some(Value::Null) => None,
        Some(Value::Str(id)) if !id.trim().is_empty() => Some(id.clone()),
        Some(Value::Str(_)) => {
            return Err("lineage-timeline.run 'reopen_id' must not be blank".to_owned());
        }
        Some(_) => return Err("lineage-timeline.run 'reopen_id' must be a string".to_owned()),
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

    decisions.sort_by(|a, b| a.at_ms.cmp(&b.at_ms).then_with(|| a.id.cmp(&b.id)));
    let closed = decisions.iter().filter(|d| d.is_closed()).count();
    let with_outcome = decisions.iter().filter(|d| d.has_outcome()).count();
    let reopened_count = decisions.iter().filter(|d| d.reopened).count();
    let rows = decisions
        .iter()
        .map(|decision| {
            Value::Obj(vec![
                field("id", s(&decision.id)),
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
        })
        .collect();

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("count", n(decisions.len() as u64)),
        field("closed", n(closed as u64)),
        field("open", n((decisions.len() - closed) as u64)),
        field("reopened_count", n(reopened_count as u64)),
        field("with_outcome", n(with_outcome as u64)),
        field("decisions", Value::Arr(rows)),
        field(
            "reopened_id",
            match &reopened_id {
                Some(id) => s(id),
                None => Value::Null,
            },
        ),
        field("reopen_recorded", b(reopen_recorded)),
        field("effect", s("parsed decisions only; caller state unchanged")),
    ]))
}

/// Parse one decision row. A malformed row fails the call; nothing is
/// guessed at.
fn parse_decisions(rows: &[Value]) -> Result<Vec<Decision>> {
    rows.iter()
        .map(|row| {
            let id = match get(row, "id") {
                Some(Value::Str(id)) if !id.trim().is_empty() => id.clone(),
                _ => return Err("each decision needs a non-empty 'id' string".to_owned()),
            };
            let at_ms = match get(row, "at_ms") {
                Some(Value::Num(at_ms)) => *at_ms,
                Some(_) => return Err(format!("decision '{id}' field 'at_ms' must be a number")),
                None => return Err(format!("decision '{id}' needs an 'at_ms' number")),
            };
            let outcome = match get(row, "outcome") {
                None | Some(Value::Null) => None,
                Some(Value::Str(text)) => Some(text.clone()),
                Some(_) => return Err(format!("decision '{id}' field 'outcome' must be a string")),
            };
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
                at_ms,
                outcome,
                reopened,
            })
        })
        .collect()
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
