//! Wave-6 F03 — consolidation scheduler: a deterministic proposal order for
//! consolidation work, with a hard propose-only boundary.
//!
//! A scheduler proposes *what to look at next*; it never decides what becomes
//! a belief. [`schedule`] takes `(id, score)` rows and a named policy and
//! returns the rows in that policy's order. [`run`] wraps that order in a JSON
//! receipt naming every proposal, flagging team/org rows as held, and stating
//! explicitly that nothing was committed.
//!
//! # Propose-only
//!
//! There is no apply path in this module. `run` borrows its arguments and
//! writes no state; `committed` is always empty and `auto_commit` is always
//! false. Team and org rows are *never* auto-commit candidates: even when the
//! caller names an "auto" policy, that policy chooses an order only. A named
//! human decides what, if anything, a consolidation pass applies.
//!
//! # Fail closed
//!
//! A policy this module does not name is not guessed. [`schedule`] returns an
//! empty order and [`run`] returns an error, so an unknown policy cannot turn
//! into an arbitrary ranking or a silent commit.
//!
//! # Standalone
//!
//! This module is std-only so it compiles with a plain `rustc` and its receipt
//! tests run with `rustc --test`. `Value` is a small JSON-shaped enum that maps
//! to `serde_json::Value` at the crate edge. The crate wires it in with
//! `pub mod consolidation_scheduler;` in `src/lib.rs`.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-consolidation-schedule/1";

/// Whose memory a row belongs to. Shared scopes carry the propose-only gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// A personal row. It is still only proposed here, never applied.
    Personal,
    /// A team row. Never an auto-commit candidate.
    Team,
    /// An org row. Never an auto-commit candidate.
    Org,
}

impl Scope {
    /// Scope of an item id. Prefixes `team/`, `team:`, `org/` and `org:` are
    /// case-insensitive; everything else is personal. An empty or malformed id
    /// is personal by default, so a stray prefix cannot reclassify a row.
    pub fn from_id(id: &str) -> Self {
        let lower = id.to_ascii_lowercase();
        if lower.starts_with("team/") || lower.starts_with("team:") {
            Self::Team
        } else if lower.starts_with("org/") || lower.starts_with("org:") {
            Self::Org
        } else {
            Self::Personal
        }
    }

    /// The word written into receipts.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Team => "team",
            Self::Org => "org",
        }
    }

    /// Whether this row is held for a named human decision.
    pub const fn is_shared(self) -> bool {
        matches!(self, Self::Team | Self::Org)
    }
}

/// How [`schedule`] ranks rows. Every ordering breaks ties by id, so the same
/// input set always yields the same order regardless of the order it arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Higher score first, then id ascending.
    Descending,
    /// Lower score first, then id ascending.
    Ascending,
    /// Id ascending, then score ascending.
    Lexical,
}

/// Resolve a policy name to an order. Unknown names resolve to `None`.
///
/// `priority`, `salience`, `weight`, `score`, `confidence`, `recency`,
/// `newest`, `newest-first`, `default`, `auto` and `auto-apply-deterministic`
/// all rank higher scores first. Naming an auto policy changes the *order*
/// only: it grants no commit authority. `age`, `oldest`, `oldest-first`, `fifo`
/// and `least-recent` rank lower scores first. `id`, `lexical`,
/// `lexicographic`, `alphabetical` and `name` rank by id.
pub fn policy_order(policy: &str) -> Option<Order> {
    match policy {
        "priority"
        | "salience"
        | "weight"
        | "score"
        | "confidence"
        | "recency"
        | "newest"
        | "newest-first"
        | "default"
        | "auto"
        | "auto-apply-deterministic" => Some(Order::Descending),
        "age" | "oldest" | "oldest-first" | "fifo" | "least-recent" => Some(Order::Ascending),
        "id" | "lexical" | "lexicographic" | "alphabetical" | "name" => Some(Order::Lexical),
        _ => None,
    }
}

/// Whether a policy name is one this scheduler understands.
pub fn is_known_policy(policy: &str) -> bool {
    policy_order(policy).is_some()
}

/// Order consolidation proposals by `policy`.
///
/// Pure and total: the input slice is borrowed, never mutated, and every
/// comparison ends in an id comparison, so two permutations of the same rows
/// produce the same vector. An unknown policy fails closed with an empty
/// vector — it never falls back to a guessed order.
pub fn schedule(items: &[(String, u64)], policy: &str) -> Vec<(String, u64)> {
    let Some(order) = policy_order(policy) else {
        return Vec::new();
    };
    let mut planned = items.to_vec();
    planned.sort_by(|a, b| match order {
        Order::Descending => b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)),
        Order::Ascending => a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)),
        Order::Lexical => a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)),
    });
    planned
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

/// Parse one `items` row: either `["id", score]` or
/// `{"id": "...", "score": 7}` (`weight` is accepted as an alias).
fn parse_item(row: &Value) -> Result<(String, u64), Error> {
    match row {
        Value::Arr(pair) if pair.len() == 2 => match (&pair[0], &pair[1]) {
            (Value::Str(id), Value::Num(score)) => Ok((id.clone(), *score)),
            _ => Err(Error::new("item pair needs a string id and a number score")),
        },
        Value::Obj(_) => {
            let id = match get(row, "id") {
                Some(Value::Str(id)) if !id.trim().is_empty() => id.clone(),
                _ => return Err(Error::new("item object needs a non-empty 'id' string")),
            };
            let score = match get(row, "score").or_else(|| get(row, "weight")) {
                Some(Value::Num(score)) => *score,
                _ => return Err(Error::new("item object needs a 'score' number")),
            };
            Ok((id, score))
        }
        _ => Err(Error::new("item must be an [id, score] pair or an object")),
    }
}

/// Build the propose-only receipt for one scheduling call.
///
/// `args` is an object with an `items` array and a `policy` string. An unknown
/// policy, a missing field or a malformed row is an error — no receipt is
/// emitted, so a bad call cannot read as an empty successful plan. On success
/// the receipt carries the ordered plan, the held team/org rows and a record
/// of the propose-only contract: `auto_commit: false`, `committed: []`.
pub fn run(args: &Value) -> Result<Value, Error> {
    let policy = match get(args, "policy") {
        Some(Value::Str(policy)) => policy.as_str(),
        _ => {
            return Err(Error::new(
                "consolidation-scheduler.run needs a 'policy' string",
            ));
        }
    };
    if !is_known_policy(policy) {
        return Err(Error::new(format!(
            "unknown consolidation policy: {policy}"
        )));
    }
    let rows = match get(args, "items") {
        Some(Value::Arr(rows)) => rows,
        _ => {
            return Err(Error::new(
                "consolidation-scheduler.run needs an 'items' array",
            ));
        }
    };
    let items: Vec<(String, u64)> = rows.iter().map(parse_item).collect::<Result<_, _>>()?;
    let planned = schedule(&items, policy);

    let plan: Vec<Value> = planned
        .iter()
        .map(|(id, score)| {
            let scope = Scope::from_id(id);
            Value::Obj(vec![
                field("id", s(id)),
                field("score", n(*score)),
                field("scope", s(scope.as_str())),
                // A proposal is not a write. The flag is on every row so a
                // reader cannot mistake a ranked row for an applied one.
                field("auto_commit", b(false)),
            ])
        })
        .collect();

    let held: Vec<Value> = planned
        .iter()
        .filter(|(id, _)| Scope::from_id(id).is_shared())
        .map(|(id, score)| {
            Value::Obj(vec![
                field("id", s(id)),
                field("score", n(*score)),
                field("scope", s(Scope::from_id(id).as_str())),
                field(
                    "reason",
                    s("team/org scope: propose only; never auto-commit"),
                ),
            ])
        })
        .collect();

    let shared_count = held.len();
    let personal_count = planned.len() - shared_count;

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("policy", s(policy)),
        field("count", n(planned.len() as u64)),
        field("personal_count", n(personal_count as u64)),
        field("shared_count", n(shared_count as u64)),
        field("plan", Value::Arr(plan)),
        field("held", Value::Arr(held)),
        // The propose-only contract, written into every receipt so a caller
        // can assert it without reading this module's source.
        field("auto_commit", b(false)),
        field("committed", Value::Arr(Vec::new())),
        field("accepted", n(0)),
        field("executed", Value::Arr(Vec::new())),
        field("requires", s("named human decision")),
        field("effect", s("ordered proposals only; no state written")),
    ]))
}

/// One-line human rendering of a receipt, for the text half of an `Outcome`.
/// Every label is read from the receipt itself; nothing is invented here.
pub fn render_receipt(receipt: &Value) -> String {
    let text = |key: &str| match get(receipt, key) {
        Some(Value::Str(value)) => value.as_str(),
        _ => "unknown",
    };
    let count = match get(receipt, "count") {
        Some(Value::Num(value)) => *value,
        _ => 0,
    };
    let held = match get(receipt, "shared_count") {
        Some(Value::Num(value)) => *value,
        _ => 0,
    };
    let auto_commit = match get(receipt, "auto_commit") {
        Some(Value::Bool(value)) => value.to_string(),
        _ => "unknown".to_owned(),
    };
    format!(
        "{} {}: {} proposal(s), {} held, auto_commit={}, requires {}",
        text("schema"),
        text("policy"),
        count,
        held,
        auto_commit,
        text("requires")
    )
}

/// Error returned on a bad call to [`run`].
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
