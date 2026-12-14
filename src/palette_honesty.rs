//! Wave-6 F123 — bounded palette-honesty core from the UX correctness pack.
//!
//! The item lists several user-facing correctness concerns. This module takes
//! only the one with a crisp gate: every command the palette offers must be a
//! command that actually runs. The other concerns are left to their owning
//! surfaces; nothing here claims to implement them.
//!
//! The check is pure. A caller supplies the command names it offers and the
//! command names it can run, and gets a receipt stating how many offered names
//! matched, which (if any) did not, and why. An offered name with no runnable
//! counterpart is refused, naming that name: a palette must not advertise a
//! command that cannot run. An empty offer list is reported as an empty
//! receipt rather than as a vacuous success with invented counts.

use std::collections::BTreeSet;
use std::fmt::Write as _;

/// Schema tag written into every receipt [`run`] emits.
pub const SCHEMA: &str = "mn-palette-honesty/1";

/// Compare the offered names against the runnable names.
///
/// Returns the count of unique offered names, how many of those matched a
/// runnable command, and the sorted names that did not match. Duplicate names
/// in either list are counted once.
pub fn reconcile(offered: &[&str], runnable: &[&str]) -> (usize, usize, Vec<String>) {
    let runnable_set: BTreeSet<&str> = runnable.iter().copied().collect();
    let offered_set: BTreeSet<&str> = offered.iter().copied().collect();
    let mut unmatched = Vec::new();
    let mut matched = 0usize;
    for name in &offered_set {
        if runnable_set.contains(name) {
            matched += 1;
        } else {
            unmatched.push((*name).to_owned());
        }
    }
    (offered_set.len(), matched, unmatched)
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

/// CLI-shaped entry point: read `offered` and `runnable` arrays of command
/// names and return the palette-honesty receipt.
///
/// On success the receipt states the schema, the number of unique offered
/// names, how many matched a runnable command, an empty `unrunnable` list,
/// and a non-empty reason. An unrunable offer is an error naming that name.
/// An empty offer list yields an explicit empty receipt.
pub fn run(args: &Value) -> Result<Value, String> {
    let offered = names(args, "offered")?;
    let runnable = names(args, "runnable")?;
    let (offered_count, matched, unmatched) = reconcile(&offered, &runnable);

    if let Some(name) = unmatched.first() {
        return Err(format!("palette offers command '{name}' that does not run"));
    }

    let reason = if offered_count == 0 {
        "no commands offered: nothing to verify, no matches claimed"
    } else {
        "every offered command matched a runnable command"
    };
    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("offered".to_owned(), Value::Num(offered_count as i64)),
        ("matched".to_owned(), Value::Num(matched as i64)),
        (
            "unrunnable".to_owned(),
            Value::Arr(unmatched.into_iter().map(Value::Str).collect()),
        ),
        ("empty".to_owned(), Value::Bool(offered_count == 0)),
        ("reason".to_owned(), Value::Str(reason.to_owned())),
    ]))
}

/// Read a required array-of-strings field, naming the field on refusal.
fn names<'a>(args: &'a Value, key: &str) -> Result<Vec<&'a str>, String> {
    let items = args
        .get(key)
        .and_then(Value::as_arr)
        .ok_or_else(|| format!("missing '{key}' array of command names"))?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| match item {
            Value::Str(text) => Ok(text.as_str()),
            _ => Err(format!("{key}[{index}] must be a string")),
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
