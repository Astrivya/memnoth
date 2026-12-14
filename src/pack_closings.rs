//! Wave-6 F58 — Enterprise evidence packs: the pilot-closing gate as a
//! bounded, I/O-free core.
//!
//! The proof gate for this item is two pilots closing using the packs, or the
//! item is killed. This module expresses only that much: callers supply pilot
//! rows with a `closed_using_pack` flag and [`run`] emits a receipt gating them
//! into `live` or `kill`. A kill names its gap, so a short pilot set can never
//! be read as a pass.
//!
//! # Fail closed
//!
//! A blank pilot name never counts, two rows for the same pilot count once,
//! and a non-boolean flag is an error that emits no receipt. A pilot is only
//! counted when it is explicitly marked as closing using the pack.
//!
//! # Standalone
//!
//! Std-only so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` is a small JSON-shaped enum that maps to
//! `serde_json::Value` at the crate edge. Caller state is never mutated and
//! no file, clock or network is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-pack-closings/1";

/// Minimum number of pilots closing using the pack for the gate to stay live.
pub const MIN_CLOSINGS: u64 = 2;

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// Build the `mn-pack-closings/1` receipt for one call.
///
/// `args` is either an array of pilot rows or an object with:
///
/// - `pilots`: array of `{id, closed_using_pack}` rows (default empty). `id` is
///   required and `closed_using_pack` defaults to false when absent;
/// - any other shape is an error and emits no receipt.
///
/// `closed` counts unique non-blank pilots marked as closing using the pack,
/// `total` counts all supplied rows, and `live` requires at least
/// [`MIN_CLOSINGS`] closures. `gaps` lists the failed gate and `reason` names
/// it on a kill (null on a pass).
pub fn run(args: &Value) -> Result<Value> {
    let rows = match args {
        Value::Arr(rows) => rows.clone(),
        Value::Obj(_) => match get(args, "pilots") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Arr(rows)) => rows.clone(),
            Some(_) => return Err("pack-closings.run 'pilots' must be an array".to_owned()),
        },
        _ => return Err("pack-closings.run needs an object or an array".to_owned()),
    };

    let pilots = parse_pilots(&rows)?;
    let total = pilots.len() as u64;
    let mut closed: Vec<String> = Vec::new();
    for (id, closed_using_pack) in &pilots {
        if *closed_using_pack && !id.is_empty() && !closed.iter().any(|known| known == id) {
            closed.push(id.clone());
        }
    }
    closed.sort();

    let gaps: Vec<&str> = if (closed.len() as u64) < MIN_CLOSINGS {
        vec!["insufficient_pilot_closings"]
    } else {
        Vec::new()
    };
    let live = gaps.is_empty();

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("verdict", s(if live { "live" } else { "kill" })),
        field("live", b(live)),
        field("closed", n(closed.len() as u64)),
        field("min_closings", n(MIN_CLOSINGS)),
        field("total", n(total)),
        field(
            "closed_pilots",
            Value::Arr(closed.iter().map(|id| s(id)).collect()),
        ),
        field("gaps", Value::Arr(gaps.iter().map(|gap| s(gap)).collect())),
        field(
            "reason",
            match gaps.as_slice() {
                [] => Value::Null,
                [only] => s(only),
                _ => s("insufficient_pilot_closings"),
            },
        ),
        field("effect", s("parsed pilots only; caller state unchanged")),
    ]))
}

/// Parse pilot rows into `(trimmed id, closed_using_pack)` pairs. Blank ids are
/// kept empty and never counted; malformed rows fail the call.
fn parse_pilots(rows: &[Value]) -> Result<Vec<(String, bool)>> {
    rows.iter()
        .map(|row| {
            let id = match get(row, "id") {
                Some(Value::Str(id)) => id.trim().to_owned(),
                _ => return Err("each pilot needs a string 'id'".to_owned()),
            };
            let closed_using_pack = match get(row, "closed_using_pack") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => {
                    return Err("pilot field 'closed_using_pack' must be a boolean".to_owned());
                }
            };
            Ok((id, closed_using_pack))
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
