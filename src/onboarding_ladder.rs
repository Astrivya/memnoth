//! Wave-6 F44 — Onboarding-in-a-day: the mission ladder as a bounded,
//! I/O-free core.
//!
//! The proof gate for this item is a day-1 PR receipt produced unaided in a
//! pilot. The core expresses only the receipt mechanics: callers supply named
//! missions with a done flag, and [`run`] mints a day-1 PR receipt only when
//! every supplied mission is done. It never asserts what the missions are and
//! never mints the receipt on an empty or forced request, so a receipt could
//! only reflect work the caller actually recorded.
//!
//! # Fail closed
//!
//! A `force` request, a duplicate mission id, or a malformed mission is an
//! error and emits no receipt, so a fabricated receipt can never appear as a
//! recorded one.
//!
//! # Standalone
//!
//! Std-only so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` is a small JSON-shaped enum that maps to
//! `serde_json::Value` at the crate edge. Caller state is never mutated and
//! no file, clock or network is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-onboarding-ladder/1";

/// Schema tag carried only by a minted day-1 PR receipt.
pub const PR_SCHEMA: &str = "mn-day1-pr/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// One named mission on the ladder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mission {
    pub id: String,
    pub done: bool,
}

/// Build the `mn-onboarding-ladder/1` receipt for one call.
///
/// `args` is either an array of missions or an object with:
///
/// - `missions`: array of `{id, done}`, where `done` defaults to false;
/// - `force` (optional): a boolean. `true` is refused — the receipt cannot be
///   forced from missions that are not all done.
///
/// `ready` is true only when at least one mission was supplied and every one
/// is done. `pr_receipt` is a nested `mn-day1-pr/1` object exactly then, and
/// null otherwise; an empty ladder therefore reports an honest "no PR". The
/// caller's input is never changed.
pub fn run(args: &Value) -> Result<Value> {
    let rows = match args {
        Value::Arr(rows) => rows.clone(),
        Value::Obj(_) => match get(args, "missions") {
            Some(Value::Arr(rows)) => rows.clone(),
            _ => return Err("onboarding-ladder.run needs a 'missions' array".to_owned()),
        },
        _ => return Err("onboarding-ladder.run needs an object or an array".to_owned()),
    };

    let forced = match get(args, "force") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err("onboarding-ladder.run 'force' must be a boolean".to_owned()),
    };
    if forced {
        return Err(
            "force refused: a day-1 PR receipt cannot be minted from forced missions".to_owned(),
        );
    }

    let missions = parse_missions(&rows)?;
    let done = missions.iter().filter(|m| m.done).count();
    let remaining: Vec<Value> = missions
        .iter()
        .filter(|m| !m.done)
        .map(|m| s(&m.id))
        .collect();
    let ready = !missions.is_empty() && remaining.is_empty();

    let pr_receipt = if ready {
        Value::Obj(vec![
            field("schema", s(PR_SCHEMA)),
            field("missions", n(missions.len() as u64)),
            field("basis", s("all supplied missions done")),
        ])
    } else {
        Value::Null
    };

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("missions", n(missions.len() as u64)),
        field("done", n(done as u64)),
        field("remaining", Value::Arr(remaining)),
        field("ready", b(ready)),
        field("pr_receipt", pr_receipt),
        field("effect", s("parsed missions only; caller state unchanged")),
    ]))
}

/// Parse the mission rows, refusing duplicate ids so one named mission cannot
/// be counted twice.
fn parse_missions(rows: &[Value]) -> Result<Vec<Mission>> {
    let mut seen: Vec<String> = Vec::new();
    rows.iter()
        .map(|row| {
            let id = match get(row, "id") {
                Some(Value::Str(id)) if !id.trim().is_empty() => id.clone(),
                _ => return Err("each mission needs a non-empty 'id' string".to_owned()),
            };
            if seen.contains(&id) {
                return Err(format!("duplicate mission id '{id}': ladder refused"));
            }
            seen.push(id.clone());
            let done = match get(row, "done") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => return Err(format!("mission '{id}' field 'done' must be a boolean")),
            };
            Ok(Mission { id, done })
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
