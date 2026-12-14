//! Wave-6 F138 — bounded task-context provenance manifest core.
//!
//! The item asks for a load manifest with `loaded-from`, `as-of` and trim
//! reasons, available on request for every task. This module builds exactly
//! that manifest from data a caller supplies. It loads no context, reads no
//! files and calls no model; it only records the provenance the caller already
//! has and renders a receipt.
//!
//! An item without a `loaded_from` or `as_of` value is refused, naming the
//! index and field: a manifest entry that cannot say where it came from or how
//! current it is must not be shown as if it could. Trim reasons are optional
//! but, when present, must be strings. An empty item list produces an explicit
//! empty manifest instead of an answer that implies context was loaded.

use std::fmt::Write as _;

/// Schema tag written into every receipt [`run`] emits.
pub const SCHEMA: &str = "mn-task-context-manifest/1";

/// One recorded context load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestItem {
    /// Where the context was loaded from.
    pub loaded_from: String,
    /// The anchor or version the load is stated as of.
    pub as_of: String,
    /// Why parts of the context were trimmed, when any were.
    pub trim_reasons: Vec<String>,
}

impl ManifestItem {
    /// Read a manifest item from a JSON object, naming bad fields on refusal.
    pub fn from_value(value: &Value, index: usize) -> Result<Self, String> {
        let loaded_from = value
            .get("loaded_from")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("items[{index}]: 'loaded_from' must be a string"))?
            .to_owned();
        let as_of = value
            .get("as_of")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("items[{index}]: 'as_of' must be a string"))?
            .to_owned();
        let mut trim_reasons = Vec::new();
        if let Some(raw) = value.get("trim_reasons") {
            let values = raw.as_arr().ok_or_else(|| {
                format!("items[{index}]: 'trim_reasons' must be an array of strings")
            })?;
            for (position, reason) in values.iter().enumerate() {
                trim_reasons.push(
                    reason
                        .as_str()
                        .ok_or_else(|| {
                            format!("items[{index}].trim_reasons[{position}] must be a string")
                        })?
                        .to_owned(),
                );
            }
        }
        Ok(Self {
            loaded_from,
            as_of,
            trim_reasons,
        })
    }

    /// Render this item as a JSON object in the manifest.
    pub fn to_value(&self) -> Value {
        Value::Obj(vec![
            (
                "loaded_from".to_owned(),
                Value::Str(self.loaded_from.clone()),
            ),
            ("as_of".to_owned(), Value::Str(self.as_of.clone())),
            (
                "trim_reasons".to_owned(),
                Value::Arr(
                    self.trim_reasons
                        .iter()
                        .map(|reason| Value::Str(reason.clone()))
                        .collect(),
                ),
            ),
        ])
    }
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

/// CLI-shaped entry point: read a `task` id and an `items` array and return
/// the load manifest receipt.
///
/// The receipt states the schema, the task it belongs to, the number of
/// recorded loads, each load's provenance fields, and a non-empty `reason`.
/// Missing task ids, missing item provenance and wrongly typed trim reasons
/// are errors naming the offending field or index.
pub fn run(args: &Value) -> Result<Value, String> {
    let task = args
        .get("task")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing 'task' string".to_string())?;
    if task.trim().is_empty() {
        return Err("'task' must be a non-empty string".to_string());
    }
    let raw_items = args
        .get("items")
        .and_then(Value::as_arr)
        .ok_or_else(|| "missing 'items' array".to_string())?;
    let items = raw_items
        .iter()
        .enumerate()
        .map(|(index, item)| ManifestItem::from_value(item, index))
        .collect::<Result<Vec<_>, _>>()?;
    let empty = items.is_empty();
    let reason = if empty {
        "no context loaded; manifest is empty"
    } else {
        "manifest reports loaded_from, as_of and trim reasons for each recorded load"
    };
    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("task".to_owned(), Value::Str(task.to_owned())),
        ("items".to_owned(), Value::Num(items.len() as i64)),
        (
            "entries".to_owned(),
            Value::Arr(items.iter().map(ManifestItem::to_value).collect()),
        ),
        ("empty".to_owned(), Value::Bool(empty)),
        ("reason".to_owned(), Value::Str(reason.to_owned())),
    ]))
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
