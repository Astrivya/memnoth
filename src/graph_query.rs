//! Wave-6 HA-33 — graph-query precision floor core.
//!
//! One small IR for answering a graph query against in-memory rows: a
//! caller supplies [`Row`]s, a `floor`, and optionally a `cap` and a
//! revision scope, and [`run_query`] / [`run`] return a receipt holding
//! only the rows at or above the floor.
//!
//! # Precision ranking
//!
//! Labels are ranked, after trimming and lower-casing:
//!
//! * `precise` — rank 3, the highest tier;
//! * `lexical` — rank 2;
//! * `unknown` — rank 1, the lowest named tier.
//!
//! Any other label is unranked and is treated as `unknown` (rank 1), so
//! a row can never gain precision by inventing a new label. Likewise an
//! unrecognized floor ranks as `unknown`: it admits every row rather
//! than silently admitting none. The label stored on an output row is
//! always the row's own, verbatim (trimmed); ranking never relabels a
//! row.
//!
//! # Caps are labelled, never silent
//!
//! A receipt always carries `capped` (and its alias `truncated`), the
//! `cap` that was applied, and the counts `input_count`,
//! `eligible_count` (rows at/above the floor, before the cap) and
//! `returned_count`. When the eligible rows exceed the cap the receipt
//! keeps the first `cap` of them, in input order, and sets
//! `capped: true`. [`run_query`] applies [`DEFAULT_CAP`];
//! [`run_query_capped`] takes an explicit cap, and the [`run`] IR takes
//! an optional `cap` field.
//!
//! # Revision scope and witnesses
//!
//! A [`Row`] carries no revision of its own, so a revision scope is
//! recorded on the receipt — never invented per row. The [`run`] IR
//! accepts an optional `revision` string and echoes it as the receipt's
//! `revision` field (`null` when absent); [`run_query_scoped`] does the
//! same for direct callers. Every output row names its `witness`
//! verbatim, so a returned term always says what backs it.
//!
//! std-only so it can be compiled and tested on its own; the crate wires
//! it in with `pub mod graph_query;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-graph-query/1";

/// Row cap applied by [`run_query`] when the caller names no cap.
pub const DEFAULT_CAP: usize = 100;

/// The highest precision tier name.
pub const PRECISE: &str = "precise";
/// The middle precision tier name.
pub const LEXICAL: &str = "lexical";
/// The lowest precision tier name, also the rank of any unrecognized label.
pub const UNKNOWN: &str = "unknown";

/// One graph-query row: a `term`, its `precision` label, and the
/// `witness` that backs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The term this row answers for.
    pub term: String,
    /// The row's own precision label, kept verbatim on output.
    pub precision: String,
    /// What backs this row, named verbatim on every output row.
    pub witness: String,
}

impl Row {
    /// Build a row from a term, a precision label, and a witness.
    pub fn new(
        term: impl Into<String>,
        precision: impl Into<String>,
        witness: impl Into<String>,
    ) -> Self {
        Self {
            term: term.into(),
            precision: precision.into(),
            witness: witness.into(),
        }
    }
}

/// Rank a precision label: `precise` (3) > `lexical` (2) > `unknown`
/// (1). Matching trims surrounding whitespace and ignores letter case
/// (underscores fold to hyphens first). `unknown` and every
/// unrecognized label rank 1.
pub fn precision_rank(label: &str) -> u8 {
    match label.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "precise" => 3,
        "lexical" => 2,
        _ => 1,
    }
}

/// The canonical tier name for a label's rank: rank 3 is `precise`,
/// rank 2 is `lexical`, anything else is `unknown`.
pub fn canonical_precision(label: &str) -> &'static str {
    match precision_rank(label) {
        3 => PRECISE,
        2 => LEXICAL,
        _ => UNKNOWN,
    }
}

/// Answer a graph query against `rows` at precision `floor` under
/// [`DEFAULT_CAP`]: only rows ranked at or above the floor are
/// returned, in input order, each with its term, precision label, and
/// witness named. When the eligible rows exceed the cap the receipt
/// says so with `capped: true` instead of truncating silently.
pub fn run_query(rows: &[Row], floor: &str) -> Value {
    receipt(rows, floor, DEFAULT_CAP, None)
}

/// [`run_query`] with an explicit row `cap`.
pub fn run_query_capped(rows: &[Row], floor: &str, cap: usize) -> Value {
    receipt(rows, floor, cap, None)
}

/// [`run_query_capped`] with a revision scope recorded on the receipt.
/// `None` records `revision: null`; `Some(scope)` echoes `scope`
/// verbatim. The scope labels the receipt as a whole, because a
/// [`Row`] carries no revision of its own.
pub fn run_query_scoped(rows: &[Row], floor: &str, cap: usize, revision: Option<&str>) -> Value {
    receipt(rows, floor, cap, revision)
}

fn receipt(rows: &[Row], floor: &str, cap: usize, revision: Option<&str>) -> Value {
    let floor_rank = precision_rank(floor);
    let floor_name = canonical_precision(floor);
    let eligible: Vec<&Row> = rows
        .iter()
        .filter(|row| precision_rank(&row.precision) >= floor_rank)
        .collect();
    let capped = eligible.len() > cap;
    let returned: Vec<Value> = eligible
        .iter()
        .take(cap)
        .map(|row| {
            Value::Obj(vec![
                field("term", Value::Str(row.term.trim().to_owned())),
                field("precision", Value::Str(row.precision.trim().to_owned())),
                field("witness", Value::Str(row.witness.clone())),
            ])
        })
        .collect();

    let mut out = vec![
        field("schema", Value::Str(SCHEMA.to_owned())),
        field("status", Value::Str("ok".to_owned())),
        field("floor", Value::Str(floor_name.to_owned())),
        field("precision_floor", Value::Str(floor_name.to_owned())),
        field(
            "revision",
            match revision {
                Some(scope) => Value::Str(scope.to_owned()),
                None => Value::Null,
            },
        ),
        field("capped", Value::Bool(capped)),
        field("truncated", Value::Bool(capped)),
        field("cap", Value::Num(cap as u64)),
        field("input_count", Value::Num(rows.len() as u64)),
        field("eligible_count", Value::Num(eligible.len() as u64)),
        field("returned_count", Value::Num(returned.len() as u64)),
        field("rows", Value::Arr(returned)),
    ];
    if capped {
        out.push(field(
            "label",
            Value::Str("capped: eligible rows exceed cap".to_owned()),
        ));
    }
    Value::Obj(out)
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
    /// Read an object field by name, if this value is an object holding it.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow the string of a [`Value::Str`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Read the boolean of a [`Value::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Read the number of a [`Value::Num`].
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// Borrow the items of a [`Value::Arr`].
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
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

fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// Error returned when a query cannot be produced safely.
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

/// JSON-shaped entry point. Reads an optional `floor` (or
/// `precision_floor`) string, an optional `cap` number, an optional
/// `revision` string, and a `rows` array of `{term, precision,
/// witness}` objects, and returns the scoped [`run_query_capped`]
/// receipt.
///
/// Fails closed: a non-array `rows`, a row missing any of its three
/// string fields, or a non-number `cap` / non-string `revision` is an
/// error naming the problem, so a caller can never mistake a malformed
/// query for an empty answer.
pub fn run(args: &Value) -> Result<Value> {
    let floor = args
        .get("floor")
        .or_else(|| args.get("precision_floor"))
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| Error::new("'floor' must be a string"))
        })
        .transpose()?
        .unwrap_or(UNKNOWN);

    let cap = match args.get("cap") {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| Error::new("'cap' must be a number"))? as usize,
        None => DEFAULT_CAP,
    };

    let revision = match args.get("revision") {
        Some(value) => Some(
            value
                .as_str()
                .ok_or_else(|| Error::new("'revision' must be a string"))?,
        ),
        None => None,
    };

    let mut rows: Vec<Row> = Vec::new();
    if let Some(raw_rows) = args.get("rows") {
        let items = raw_rows
            .as_array()
            .ok_or_else(|| Error::new("'rows' must be an array of {term, precision, witness}"))?;
        for (position, item) in items.iter().enumerate() {
            rows.push(parse_row(item).ok_or_else(|| {
                Error::new(format!(
                    "row {position} must be an object with string 'term', 'precision', and 'witness'"
                ))
            })?);
        }
    }

    Ok(receipt(&rows, floor, cap, revision))
}

fn parse_row(item: &Value) -> Option<Row> {
    Some(Row {
        term: item.get("term")?.as_str()?.to_owned(),
        precision: item.get("precision")?.as_str()?.to_owned(),
        witness: item.get("witness")?.as_str()?.to_owned(),
    })
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(n) => {
            let _ = write!(out, "{n}");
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
