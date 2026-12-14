//! Wave-6 F57 — Toll-free inference router: the written-refusal policy as a
//! bounded, I/O-free core.
//!
//! The proof gate for this item is a team refusing token tolls in writing.
//! This module expresses only that much: callers supply lane requests and a
//! `toll_refused_in_writing` flag, and [`run`] emits a receipt. When the
//! refusal is in writing every request is forced onto the local lane, whatever
//! lane was requested, so a written refusal can never be overruled by a caller
//! naming another lane. The receipt names the reason for each decision.
//!
//! No charge amounts are modelled here: this is the refusal policy plane, not
//! a meter. A lane is only ever `local` or `hosted`, and an unknown lane is an
//! error rather than a guessed route.
//!
//! # Fail closed
//!
//! A non-boolean refusal flag or an unknown lane is an error and emits no
//! receipt, so a typo can never be routed somewhere by guesswork.
//!
//! # Standalone
//!
//! Std-only so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` is a small JSON-shaped enum that maps to
//! `serde_json::Value` at the crate edge. Caller state is never mutated and
//! no file, clock or network is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-toll-refusal/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// Build the `mn-toll-refusal/1` receipt for one call.
///
/// `args` is an object with:
///
/// - `requests`: array of `{lane}` rows (default empty), where `lane` is
///   `local` or `hosted`;
/// - `toll_refused_in_writing` (optional, default false): when true, every
///   request is forced local. Any other type is an error.
///
/// The receipt carries the request count, the forced-local count, the local
/// and hosted totals, and one decision row per request. `scope` states that
/// this is a refusal policy plane and carries no charge amounts.
pub fn run(args: &Value) -> Result<Value> {
    let args_obj = match args {
        Value::Obj(_) => args,
        _ => return Err("toll-refusal.run needs an object".to_owned()),
    };

    let refused = match get(args_obj, "toll_refused_in_writing") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err("toll-refusal.run 'toll_refused_in_writing' must be a boolean".to_owned());
        }
    };

    let rows = match get(args_obj, "requests") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Arr(rows)) => rows.clone(),
        Some(_) => return Err("toll-refusal.run 'requests' must be an array".to_owned()),
    };
    let lanes = parse_lanes(&rows)?;
    let requests = lanes.len() as u64;

    let mut decisions = Vec::new();
    let mut forced_local = 0u64;
    let mut local = 0u64;
    let mut hosted = 0u64;
    for requested in lanes {
        if refused {
            forced_local += 1;
            local += 1;
            decisions.push(Value::Obj(vec![
                field("requested", s(&requested)),
                field("lane", s("local")),
                field("forced_local", b(true)),
                field("reason", s("toll_refused_in_writing")),
            ]));
        } else if requested == "hosted" {
            hosted += 1;
            decisions.push(Value::Obj(vec![
                field("requested", s(&requested)),
                field("lane", s("hosted")),
                field("forced_local", b(false)),
                field("reason", s("requested_lane_honored")),
            ]));
        } else {
            local += 1;
            decisions.push(Value::Obj(vec![
                field("requested", s(&requested)),
                field("lane", s("local")),
                field("forced_local", b(false)),
                field("reason", s("requested_lane_honored")),
            ]));
        }
    }

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("requests", n(requests)),
        field("toll_refused_in_writing", b(refused)),
        field("forced_local", n(forced_local)),
        field("local", n(local)),
        field("hosted", n(hosted)),
        field("decisions", Value::Arr(decisions)),
        field("scope", s("written refusal policy only; no charge amounts")),
        field("effect", s("parsed requests only; caller state unchanged")),
    ]))
}

/// Parse lane names. Surrounding whitespace and letter case are ignored;
/// anything other than local or hosted fails the call.
fn parse_lanes(rows: &[Value]) -> Result<Vec<String>> {
    rows.iter()
        .map(|row| {
            let name = match get(row, "lane") {
                Some(Value::Str(name)) => name.trim(),
                _ => return Err("each request needs a string 'lane'".to_owned()),
            };
            if name.eq_ignore_ascii_case("local") {
                Ok("local".to_owned())
            } else if name.eq_ignore_ascii_case("hosted") {
                Ok("hosted".to_owned())
            } else {
                Err(format!("unknown lane '{name}': expected local or hosted"))
            }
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
