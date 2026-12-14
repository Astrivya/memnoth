//! Wave-6 HA-50 — comparison pages engine core.
//!
//! A comparison page is only as honest as its weakest row, so
//! [`page`] renders a row as fact only when the caller marks it
//! `dated`. Each rendered row carries its `evidence` date string
//! exactly as given — never parsed, reformatted or replaced with a
//! fresher-looking date — alongside the row's `topic`, `winner` and
//! `loser`, in input order. A losing row (one whose `loser` is the
//! side a reader cares about) is rendered on the same terms as a
//! winning one: nothing is suppressed for being unfavourable.
//!
//! # Honesty fence
//!
//! An undated row is never rendered as fact. It is listed in
//! `undated_gaps` by `topic` only, with `dated: false` and
//! `status: "undated_gap"`; its `winner`, `loser` and `evidence` are
//! withheld, so a gap names the subject still awaiting dated
//! evidence without presenting the undated claim itself. Every
//! input row appears exactly once across `rows` and `undated_gaps`,
//! in input order within each list, and `counts` are derived from
//! those lists. An empty input yields empty lists and zero counts —
//! no row is invented to fill the page.
//!
//! This module is std-only so it compiles with a plain `rustc` and
//! its receipt tests run with `rustc --test`. `Value` is a small
//! JSON-shaped enum so a receipt can be rendered without a JSON
//! crate. The crate wires it in with `pub mod comparison_pages;` in
//! `src/lib.rs`. This module reads no files, clock or network and
//! holds no state; the caller supplies the rows and asserts `dated`
//! only when `evidence` is a real date string.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-comparison-pages/1";

/// Result type local to this module so [`run`] also compiles on its own
/// with plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// One comparison row: a topic, the side that won on it, the side
/// that lost, the evidence date string as given, and whether that
/// evidence is dated.
///
/// `dated` is the only gate [`page`] applies. A caller sets it only
/// when `evidence` is a real date; an undated row may still carry
/// the claim text, but the page withholds it and names the row as a
/// gap instead.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    /// The subject of the comparison.
    pub topic: String,
    /// The side that won on this topic, exactly as supplied.
    pub winner: String,
    /// The side that lost on this topic, exactly as supplied.
    pub loser: String,
    /// The evidence date string, carried verbatim when rendered.
    pub evidence: String,
    /// Whether `evidence` is dated. Only dated rows are rendered.
    pub dated: bool,
}

/// Render a comparison page from a row slice.
///
/// Dated rows become entries of `rows` — `{topic, winner, loser,
/// evidence, dated: true}` — in input order, with `evidence` carried
/// exactly as given, losing rows included. Undated rows become
/// entries of `undated_gaps` — `{topic, dated: false, status:
/// "undated_gap"}` — in input order, with their `winner`, `loser`
/// and `evidence` withheld. `counts` states `total`, `rendered` and
/// `undated_gaps` derived from the lists. An empty slice yields
/// empty lists and zero counts.
pub fn page(rows: &[Row]) -> Value {
    let mut rendered = Vec::new();
    let mut gaps = Vec::new();
    for row in rows {
        if row.dated {
            rendered.push(Value::Obj(vec![
                field("topic", s(&row.topic)),
                field("winner", s(&row.winner)),
                field("loser", s(&row.loser)),
                field("evidence", s(&row.evidence)),
                field("dated", b(true)),
            ]));
        } else {
            gaps.push(Value::Obj(vec![
                field("topic", s(&row.topic)),
                field("dated", b(false)),
                field("status", s("undated_gap")),
            ]));
        }
    }
    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("basis", s("dated-evidence")),
        field("rows", Value::Arr(rendered.clone())),
        field("undated_gaps", Value::Arr(gaps.clone())),
        field(
            "counts",
            Value::Obj(vec![
                field("total", n(rows.len() as u64)),
                field("rendered", n(rendered.len() as u64)),
                field("undated_gaps", n(gaps.len() as u64)),
            ]),
        ),
    ])
}

/// Build a comparison page for one call.
///
/// `args` is an object with an optional `rows` array, or the array
/// itself. Each row is an object with string fields `topic`,
/// `winner`, `loser` and `evidence` (each defaults to an empty
/// string when absent or null) and a boolean `dated` (defaults to
/// `false`, so an unmarked row is a gap, never a rendered fact). A
/// field of the wrong shape, a non-object row or a non-array `rows`
/// is an error and emits no page. Absent or null `rows` is an empty
/// slice, which renders as the honest empty page.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_) | Value::Arr(_)) {
        return Err("comparison-pages.run needs an object or an array".to_owned());
    }
    let raw = if matches!(args, Value::Arr(_)) {
        args
    } else {
        get(args, "rows").unwrap_or(&Value::Null)
    };
    match raw {
        Value::Null => Ok(page(&[])),
        Value::Arr(items) => {
            let mut rows = Vec::with_capacity(items.len());
            for item in items {
                rows.push(parse_row(item)?);
            }
            Ok(page(&rows))
        }
        _ => Err("comparison-pages.run 'rows' must be an array".to_owned()),
    }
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

/// Decode one row from `{topic, winner, loser, evidence, dated}`.
/// Absent and null strings default to an empty string; absent and
/// null `dated` defaults to `false`. A present field of the wrong
/// shape is an error, as is a non-object row.
fn parse_row(value: &Value) -> Result<Row> {
    if !matches!(value, Value::Obj(_)) {
        return Err("comparison-pages.run each row must be an object".to_owned());
    }
    Ok(Row {
        topic: string_field(value, "topic")?,
        winner: string_field(value, "winner")?,
        loser: string_field(value, "loser")?,
        evidence: string_field(value, "evidence")?,
        dated: bool_field(value, "dated")?,
    })
}

/// Parse an optional string field. Absent and null both mean an
/// empty string; any other non-string value is an error.
fn string_field(args: &Value, key: &str) -> Result<String> {
    match get(args, key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::Str(text)) => Ok(text.clone()),
        Some(_) => Err(format!("comparison-pages.run 'row.{key}' must be a string")),
    }
}

/// Parse an optional boolean field. Absent and null both mean
/// `false`, so an unmarked row is never rendered as fact; any other
/// non-boolean value is an error.
fn bool_field(args: &Value, key: &str) -> Result<bool> {
    match get(args, key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(format!(
            "comparison-pages.run 'row.{key}' must be a boolean"
        )),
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
