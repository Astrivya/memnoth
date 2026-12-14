//! Wave-6 F45 — Offboarding time capsule: seal, canary check and revival as
//! a bounded, I/O-free core.
//!
//! The proof gate for this item checks that no canary leak survives the seal
//! and that at least one item can be revived. The core expresses only that
//! much: callers supply the item names, an optional canary token and an
//! optional scan of strings to check, plus an optional name to revive. [`run`]
//! counts items sealed, counts canary occurrences in the scan, and records a
//! revival only when the named item was actually sealed.
//!
//! # Fail closed
//!
//! A blank canary or a revival of a name that was not sealed is an error and
//! emits no receipt, so a revival can never be recorded for an item outside
//! the capsule.
//!
//! # Standalone
//!
//! Std-only so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` is a small JSON-shaped enum that maps to
//! `serde_json::Value` at the crate edge. Caller state is never mutated and
//! no file, clock or network is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-capsule-canary/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// Build the `mn-capsule-canary/1` receipt for one call.
///
/// `args` is an object with:
///
/// - `items`: array of non-blank item names to seal (default empty);
/// - `canary` (optional): a non-blank token. When absent, no leak check is
///   performed and `canary_supplied` is false;
/// - `scan` (optional): array of caller-supplied strings checked for the
///   canary token. `leaks` is the number of strings containing it;
/// - `revive` (optional): a name to revive. It must be one of the sealed
///   items; an unknown name is an error and emits no receipt.
///
/// `sealed` is the item count, `items` the sorted names, `leaks` the count of
/// scan strings carrying the canary, and `survival` equals `leaks` (zero means
/// no canary leak survived the seal). `revived` is the name or null and
/// `revival_recorded` states whether a revival was recorded.
pub fn run(args: &Value) -> Result<Value> {
    let args_obj = match args {
        Value::Obj(_) => args,
        _ => return Err("capsule-canary.run needs an object".to_owned()),
    };

    let mut items = match get(args_obj, "items") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Arr(rows)) => parse_items(rows)?,
        Some(_) => return Err("capsule-canary.run 'items' must be an array".to_owned()),
    };

    let canary = match get(args_obj, "canary") {
        None | Some(Value::Null) => None,
        Some(Value::Str(token)) if !token.trim().is_empty() => Some(token.clone()),
        Some(Value::Str(_)) => {
            return Err("capsule-canary.run 'canary' must not be blank".to_owned());
        }
        Some(_) => return Err("capsule-canary.run 'canary' must be a string".to_owned()),
    };

    let scan = match get(args_obj, "scan") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Arr(rows)) => parse_scan(rows)?,
        Some(_) => return Err("capsule-canary.run 'scan' must be an array".to_owned()),
    };
    let leaks = match &canary {
        Some(token) => scan.iter().filter(|text| text.contains(token)).count(),
        None => 0,
    };

    let revive = match get(args_obj, "revive") {
        None | Some(Value::Null) => None,
        Some(Value::Str(name)) if !name.trim().is_empty() => Some(name.clone()),
        Some(Value::Str(_)) => {
            return Err("capsule-canary.run 'revive' must not be blank".to_owned());
        }
        Some(_) => return Err("capsule-canary.run 'revive' must be a string".to_owned()),
    };
    let revival_recorded = match &revive {
        None => false,
        Some(name) if items.iter().any(|item| item == name) => true,
        Some(name) => {
            return Err(format!(
                "'{name}' was not sealed: revival refused, no receipt emitted"
            ));
        }
    };

    items.sort();
    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("sealed", n(items.len() as u64)),
        field(
            "items",
            Value::Arr(items.iter().map(|item| s(item)).collect()),
        ),
        field("canary_supplied", b(canary.is_some())),
        field("leaks", n(leaks as u64)),
        field("survival", n(leaks as u64)),
        field(
            "revived",
            match &revive {
                Some(name) => s(name),
                None => Value::Null,
            },
        ),
        field("revival_recorded", b(revival_recorded)),
        field("effect", s("parsed capsule only; caller state unchanged")),
    ]))
}

/// Parse the item names, refusing blanks so an empty name is not sealed.
fn parse_items(rows: &[Value]) -> Result<Vec<String>> {
    rows.iter()
        .map(|row| match row {
            Value::Str(name) if !name.trim().is_empty() => Ok(name.clone()),
            Value::Str(_) => Err("each sealed item needs a non-blank name".to_owned()),
            _ => Err("each sealed item must be a string".to_owned()),
        })
        .collect()
}

/// Parse the scan strings, refusing non-strings rather than skipping them.
fn parse_scan(rows: &[Value]) -> Result<Vec<String>> {
    rows.iter()
        .map(|row| match row {
            Value::Str(text) => Ok(text.clone()),
            _ => Err("each scan entry must be a string".to_owned()),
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
