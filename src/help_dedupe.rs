//! Wave-6 HA-12 — help build-once/dedupe core: one row per help id.
//!
//! The item lists several palette and overlay concerns. This module takes only
//! the one with a crisp, pure contract: help is built once and each id appears
//! once. The reconciliation gate belongs to its own core; the other concerns
//! stay with the surfaces that own them. Nothing here claims to implement
//! them.
//!
//! The build is pure. A caller supplies the help rows it gathered, each with
//! an id and its text, and gets a receipt naming the rows that were built and
//! how many repeats were folded. A repeated id with different text is refused
//! by name: a help surface may not silently keep one of two conflicting texts
//! for the same id. An empty input is reported as an empty receipt rather than
//! as a build with invented counts.

use std::fmt::Write as _;

/// Schema tag written into every receipt [`run`] emits.
pub const SCHEMA: &str = "mn-help-dedupe/1";

/// One help row gathered for the build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Stable id of the row; this is the dedupe key.
    pub id: String,
    /// Text shown for that id.
    pub text: String,
}

/// Build one row per id, keeping the first text seen for each.
///
/// A repeated id with the same text increments `duplicates`; a repeated id
/// with a different text is an error naming that id. Empty input builds
/// nothing. The caller owns rendering the returned rows.
pub fn build(rows: &[Row]) -> Result<(Vec<Row>, usize), String> {
    let mut built: Vec<Row> = Vec::new();
    let mut duplicates = 0usize;
    for row in rows {
        match built.iter_mut().find(|kept| kept.id == row.id) {
            None => built.push(row.clone()),
            Some(kept) if kept.text == row.text => duplicates += 1,
            Some(_) => return Err(format!("help id '{}' has conflicting text", row.id)),
        }
    }
    Ok((built, duplicates))
}

/// A dependency-free JSON value, rendered by [`Value::to_json_string`].
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON signed integer.
    Num(i64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// The field `key` of an object, or `None` for any other shape.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// This value as a string slice, when it is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    /// This value as an array slice, when it is an array.
    pub fn as_arr(&self) -> Option<&[Value]> {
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

/// CLI-shaped entry point: read the `rows` array and return the build receipt.
///
/// On success the receipt states the schema, how many rows were supplied and
/// built, how many repeats were folded, the built rows, and a non-empty reason.
/// A repeated id with conflicting text is an error naming that id. An empty
/// array yields an explicit empty receipt.
pub fn run(args: &Value) -> Result<Value, String> {
    let rows = rows(args)?;
    let (built, duplicates) = build(&rows)?;

    let reason = if rows.is_empty() {
        "no rows supplied: nothing built, no duplicates claimed"
    } else {
        "built once with one row per id"
    };
    let built_rows: Vec<Value> = built
        .into_iter()
        .map(|row| {
            Value::Obj(vec![
                ("id".to_owned(), Value::Str(row.id)),
                ("text".to_owned(), Value::Str(row.text)),
            ])
        })
        .collect();
    let built_count = built_rows.len();
    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("supplied".to_owned(), Value::Num(rows.len() as i64)),
        ("built".to_owned(), Value::Num(built_count as i64)),
        ("duplicates".to_owned(), Value::Num(duplicates as i64)),
        ("rows".to_owned(), Value::Arr(built_rows)),
        ("empty".to_owned(), Value::Bool(rows.is_empty())),
        ("reason".to_owned(), Value::Str(reason.to_owned())),
    ]))
}

/// Read the required `rows` array, naming the field or index on refusal.
fn rows(args: &Value) -> Result<Vec<Row>, String> {
    let items = args
        .get("rows")
        .and_then(Value::as_arr)
        .ok_or_else(|| "missing 'rows' array".to_owned())?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| format!("rows[{index}] needs a non-empty string 'id'"))?;
            let text = item
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("rows[{index}] needs a string 'text'"))?;
            Ok(Row {
                id: id.to_owned(),
                text: text.to_owned(),
            })
        })
        .collect()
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
