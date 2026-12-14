//! Wave-6 F42 — Expert routing graph: the consent loop as a bounded,
//! I/O-free core.
//!
//! The proof gate for this item is a consent loop with accept/decline
//! receipts and no leaderboards. This module does exactly that much: callers
//! supply routing proposals, each with a named candidate and a consent
//! decision, and [`run`] emits a receipt recording those decisions. It never
//! ranks candidates and never emits a leaderboard; a request to do so is
//! refused with no receipt.
//!
//! # Fail closed
//!
//! An unknown consent value, an unknown mode, or a malformed proposal is an
//! error and emits no receipt, so a refused decision can never read as a
//! recorded one.
//!
//! # Standalone
//!
//! Std-only so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` is a small JSON-shaped enum that maps to
//! `serde_json::Value` at the crate edge. Caller state is never mutated and
//! no file, clock or network is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-routing-consent/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// The three states a consent decision can be in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    Accept,
    Decline,
    Pending,
}

impl Consent {
    /// Stable wire spelling of this decision.
    pub fn as_str(self) -> &'static str {
        match self {
            Consent::Accept => "accept",
            Consent::Decline => "decline",
            Consent::Pending => "pending",
        }
    }

    /// Parse a caller-supplied consent value. Anything outside the three
    /// recorded states is refused rather than counted as a decision.
    fn parse(raw: &str) -> Result<Self> {
        match raw {
            "accept" => Ok(Consent::Accept),
            "decline" => Ok(Consent::Decline),
            "pending" => Ok(Consent::Pending),
            other => Err(format!(
                "unknown consent '{other}': only accept/decline/pending are recorded"
            )),
        }
    }
}

/// One routing proposal and the consent state it currently carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub id: String,
    pub candidate: String,
    pub consent: Consent,
}

/// Build the `mn-routing-consent/1` receipt for one call.
///
/// `args` is either an array of proposals or an object with:
///
/// - `proposals`: array of `{id, candidate, consent}`, where `consent` is
///   `accept`, `decline` or `pending` (default `pending`);
/// - `mode` (optional): `route` (the default). Any other mode, including a
///   request for a leaderboard, is refused — no receipt is emitted.
///
/// The receipt carries the proposal counts and a decision row per proposal.
/// It has no ranking or leaderboard field: `scope` states that explicitly.
pub fn run(args: &Value) -> Result<Value> {
    let rows = match args {
        Value::Arr(rows) => rows.clone(),
        Value::Obj(_) => match get(args, "proposals") {
            Some(Value::Arr(rows)) => rows.clone(),
            _ => return Err("routing-consent.run needs a 'proposals' array".to_owned()),
        },
        _ => return Err("routing-consent.run needs an object or an array".to_owned()),
    };

    let mode = match get(args, "mode") {
        None | Some(Value::Null) => "route".to_owned(),
        Some(Value::Str(mode)) => mode.clone(),
        Some(_) => return Err("routing-consent.run 'mode' must be a string".to_owned()),
    };
    if mode != "route" {
        return Err(format!(
            "mode '{mode}' refused: this core records consent, it does not rank or publish leaderboards"
        ));
    }

    let proposals = parse_proposals(&rows)?;
    let accepted = proposals
        .iter()
        .filter(|p| p.consent == Consent::Accept)
        .count();
    let declined = proposals
        .iter()
        .filter(|p| p.consent == Consent::Decline)
        .count();
    let pending = proposals
        .iter()
        .filter(|p| p.consent == Consent::Pending)
        .count();

    let decisions = proposals
        .iter()
        .map(|proposal| {
            Value::Obj(vec![
                field("id", s(&proposal.id)),
                field("candidate", s(&proposal.candidate)),
                field("consent", s(proposal.consent.as_str())),
            ])
        })
        .collect();

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("proposals", n(proposals.len() as u64)),
        field("accepted", n(accepted as u64)),
        field("declined", n(declined as u64)),
        field("pending", n(pending as u64)),
        field("decisions", Value::Arr(decisions)),
        field("scope", s("consent decisions only; no leaderboards")),
        field("effect", s("parsed proposals only; caller state unchanged")),
    ]))
}

/// Parse one proposal row. A malformed row fails the call; nothing is
/// guessed at.
fn parse_proposals(rows: &[Value]) -> Result<Vec<Proposal>> {
    rows.iter()
        .map(|row| {
            let id = match get(row, "id") {
                Some(Value::Str(id)) if !id.trim().is_empty() => id.clone(),
                _ => return Err("each proposal needs a non-empty 'id' string".to_owned()),
            };
            let candidate = match get(row, "candidate") {
                Some(Value::Str(candidate)) if !candidate.trim().is_empty() => candidate.clone(),
                _ => {
                    return Err(format!(
                        "proposal '{id}' needs a non-empty 'candidate' string"
                    ));
                }
            };
            let consent = match get(row, "consent") {
                None | Some(Value::Null) => Consent::Pending,
                Some(Value::Str(raw)) => Consent::parse(raw)?,
                Some(_) => {
                    return Err(format!("proposal '{id}' field 'consent' must be a string"));
                }
            };
            Ok(Proposal {
                id,
                candidate,
                consent,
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
