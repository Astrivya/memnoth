//! Wave-6 HA-17 — the single decision point for a tool-calling loop: one pure
//! [`decide`] core that maps a consent tier and an autonomy level to
//! `deny`, `allow` or `ask`.
//!
//! The tier is the consent level of one concrete call:
//!
//! * `T0` denies, always.
//! * `T1` allows unasked, always.
//! * `T2` asks, unless the autonomy level waives the ask — `accept-edits`
//!   (also spelled `accept`) and `auto` allow it unasked.
//! * `T3` asks, always. No autonomy level waives it.
//!
//! Anything outside that vocabulary fails closed: an unknown tier or an
//! unknown autonomy word answers `deny`, even at `T1` where a recognised
//! word would allow. Validation comes first, so a mistyped word can never
//! ride in on a permissive tier.
//!
//! The autonomy words are the ones the crate already stores — `ask`,
//! `accept-edits`, `auto` — plus the spellings their parser accepts
//! (`manual`/`prompt`, `acceptedits`/`accept_edits`/`edits`,
//! `automatic`, and the bare `accept`). Words are matched trimmed and
//! case-insensitively, like that parser.
//!
//! This module is std-only and self-contained: it imports nothing from
//! the crate, reads no files, touches no network and holds no state.
//! [`run`] adapts the core to a JSON-shaped call and emits an
//! `mn-decision-point/1` receipt; `Value` is a small JSON-shaped enum
//! that maps to `serde_json::Value` at the crate edge. The crate wires
//! it in with `pub mod decision_point;` in `src/lib.rs`.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-decision-point/1";

/// Result type local to this module so [`run`] also compiles on its own
/// with plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// How an autonomy word treats a `T2` ask: waived, or still asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    /// The ask stands: `ask` and its spellings.
    Ask,
    /// The ask is waived: `accept-edits`/`accept` and `auto`.
    Waived,
}

/// Recognise an autonomy word. `None` means the word is not in the
/// vocabulary and the caller must fail closed.
fn level(autonomy: &str) -> Option<Level> {
    match autonomy.trim().to_ascii_lowercase().as_str() {
        "ask" | "manual" | "prompt" => Some(Level::Ask),
        "accept" | "accept-edits" | "acceptedits" | "accept_edits" | "edits" | "auto"
        | "automatic" => Some(Level::Waived),
        _ => None,
    }
}

/// Decide one tool call from its consent tier and the autonomy level.
///
/// `tier` is `0`..=3 (`T0`..=`T3`); `autonomy` is a stored autonomy word
/// such as `ask`, `accept-edits` or `auto`. The answer is one of
/// `"deny"`, `"allow"` or `"ask"`:
///
/// | tier | `ask` | `accept-edits` / `accept` | `auto` |
/// |---|---|---|---|
/// | `T0` | deny | deny | deny |
/// | `T1` | allow | allow | allow |
/// | `T2` | ask | allow | allow |
/// | `T3` | ask | ask | ask |
///
/// An unknown tier or autonomy word answers `"deny"` — fail closed,
/// before any tier rule runs.
pub fn decide(tier: u8, autonomy: &str) -> &'static str {
    let Some(level) = level(autonomy) else {
        return "deny";
    };
    match tier {
        0 => "deny",
        1 => "allow",
        2 => match level {
            Level::Waived => "allow",
            Level::Ask => "ask",
        },
        3 => "ask",
        _ => "deny",
    }
}

/// Build the `mn-decision-point/1` receipt for one call.
///
/// `args` is an object with:
///
/// - `tier`: the consent tier as a number (`0`..=3);
/// - `autonomy`: the autonomy word, as a string.
///
/// A missing or mistyped field is an error and emits no receipt. A
/// well-formed call that names an unknown tier or autonomy word still
/// gets a receipt — with `decision` set to `"deny"` and `valid` to
/// `false` — so the refusal is on the record rather than silent.
/// `waived` is true only when a `T2` ask was waived by the autonomy
/// level; `T3` is never waived.
pub fn run(args: &Value) -> Result<Value> {
    let tier = match get(args, "tier") {
        Some(Value::Num(tier)) => *tier,
        Some(_) => return Err("decision-point.run 'tier' must be a number".to_owned()),
        None => return Err("decision-point.run needs a 'tier' number".to_owned()),
    };
    let autonomy = match get(args, "autonomy") {
        Some(Value::Str(word)) => word.clone(),
        Some(_) => return Err("decision-point.run 'autonomy' must be a string".to_owned()),
        None => return Err("decision-point.run needs an 'autonomy' string".to_owned()),
    };

    let decision = if tier > u64::from(u8::MAX) {
        "deny"
    } else {
        decide(tier as u8, &autonomy)
    };
    let valid = tier <= 3 && level(&autonomy).is_some();
    let waived = tier == 2 && decision == "allow";

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("tier", Value::Num(tier)),
        field("autonomy", s(&autonomy)),
        field("decision", s(decision)),
        field("waived", b(waived)),
        field("valid", b(valid)),
    ]))
}

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// String and boolean shorthands for receipt construction.
fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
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
