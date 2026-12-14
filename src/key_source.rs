//! Wave-6 HA-29 — key-source precedence core: check values, not metadata.
//!
//! The item bundles several credential concerns. This module takes only the
//! one with a crisp, pure rule: the usable key source is the first source in
//! the caller's read order that carries a value, and a source that reports
//! presence without a value is refused by name. The other concerns stay with
//! the surfaces that own them; nothing here claims to implement them.
//!
//! The rule is pure. A caller supplies candidate sources in the order it reads
//! them, each with a name, a presence flag and an optional value. The receipt
//! names the selected source, or states honestly that no source supplied a
//! value. A source that claims presence with no value is an error naming it:
//! a metadata-only hit must never be mistaken for a usable key.

use std::fmt::Write as _;

/// Schema tag written into every receipt [`run`] emits.
pub const SCHEMA: &str = "mn-key-source/1";

/// One candidate credential source, in the caller's read order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// Stable name of the source, reported in the receipt and refusals.
    pub name: String,
    /// Whether this source reports that it holds an entry for the key.
    pub present: bool,
    /// The value it holds, when it holds one.
    pub value: Option<String>,
}

/// Select the first source in read order that carries a non-empty value.
///
/// A present source with no value is an error naming that source. Sources
/// that are not present are skipped. Returns `None` when no source supplied
/// a value, so the caller can report an honest empty state.
pub fn select(sources: &[Source]) -> Result<Option<&str>, String> {
    for source in sources {
        if !source.present {
            continue;
        }
        match source.value.as_deref() {
            Some(value) if !value.trim().is_empty() => return Ok(Some(&source.name)),
            _ => {
                return Err(format!(
                    "source '{}' reports presence but has no value; check values not metadata",
                    source.name
                ));
            }
        }
    }
    Ok(None)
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

/// CLI-shaped entry point: read the `sources` array and return the key-source
/// receipt.
///
/// On success the receipt states the schema, the selected source (or `null`),
/// how many sources were examined, and a non-empty reason. A source that
/// reports presence without a value is an error naming that source. A set
/// with no usable value yields an explicit empty receipt.
pub fn run(args: &Value) -> Result<Value, String> {
    let sources = sources(args)?;
    let chosen = select(&sources)?;
    let empty = chosen.is_none();
    let reason = if empty {
        "no source supplied a value: nothing selected"
    } else {
        "selected the first source in read order with a value"
    };
    let source = chosen.map_or(Value::Null, |name| Value::Str(name.to_owned()));
    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("source".to_owned(), source),
        ("examined".to_owned(), Value::Num(sources.len() as i64)),
        ("empty".to_owned(), Value::Bool(empty)),
        ("reason".to_owned(), Value::Str(reason.to_owned())),
    ]))
}

/// Read the required `sources` array, naming the field or index on refusal.
fn sources(args: &Value) -> Result<Vec<Source>, String> {
    let items = args
        .get("sources")
        .and_then(Value::as_arr)
        .ok_or_else(|| "missing 'sources' array".to_owned())?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("sources[{index}] needs a string 'name'"))?;
            let present = match item.get("present") {
                Some(Value::Bool(flag)) => *flag,
                _ => return Err(format!("sources[{index}] needs a boolean 'present'")),
            };
            let value = match item.get("value") {
                None | Some(Value::Null) => None,
                Some(Value::Str(text)) => Some(text.clone()),
                _ => return Err(format!("sources[{index}] 'value' must be a string or null")),
            };
            Ok(Source {
                name: name.to_owned(),
                present,
                value,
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
