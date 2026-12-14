//! Wave-6 F55 — Data trusts: the charter gate as a bounded, I/O-free core.
//!
//! The proof gate for this item is a charter signed by at least two
//! organisations and a funded pool. This module expresses only that much:
//! callers supply charter rows (`org`, `signed`, `funded`) and [`run`] emits a
//! receipt gating them into `live` or `kill`. A `kill` always names its gap —
//! too few distinct signers, an unfunded pool, or both — so a refused trust is
//! auditable rather than silent.
//!
//! # Fail closed
//!
//! A blank organisation never counts as a signer, two rows for the same
//! organisation count once, and funding counts only on a signed row. A
//! malformed row is an error and emits no receipt, so an unsigned charter can
//! never be mistaken for a signed one.
//!
//! # Standalone
//!
//! Std-only so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` is a small JSON-shaped enum that maps to
//! `serde_json::Value` at the crate edge. Caller state is never mutated and
//! no file, clock or network is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-charter-gate/1";

/// Minimum number of distinct signed organisations for a trust to stay live.
pub const MIN_SIGNED_ORGS: u64 = 2;

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// Build the `mn-charter-gate/1` receipt for one call.
///
/// `args` is either an array of charter rows or an object with:
///
/// - `charters`: array of `{org, signed, funded}` rows (default empty).
///   `signed` and `funded` default to false when absent; `org` is required;
/// - any other shape is an error and emits no receipt.
///
/// `distinct_signed_orgs` counts unique non-blank signed organisations and
/// `pool_funded` is true when at least one of them funded the pool. `live`
/// requires both gates; `gaps` lists each failed gate and `reason` names the
/// combined gap on a kill (null on a pass).
pub fn run(args: &Value) -> Result<Value> {
    let rows = match args {
        Value::Arr(rows) => rows.clone(),
        Value::Obj(_) => match get(args, "charters") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Arr(rows)) => rows.clone(),
            Some(_) => return Err("charter-gate.run 'charters' must be an array".to_owned()),
        },
        _ => return Err("charter-gate.run needs an object or an array".to_owned()),
    };

    let charters = parse_charters(&rows)?;
    let mut signed_orgs: Vec<String> = Vec::new();
    let mut funded_orgs: Vec<String> = Vec::new();
    for (org, signed, funded) in &charters {
        if !signed || org.is_empty() {
            continue;
        }
        if !signed_orgs.iter().any(|known| known == org) {
            signed_orgs.push(org.clone());
        }
        if *funded && !funded_orgs.iter().any(|known| known == org) {
            funded_orgs.push(org.clone());
        }
    }
    signed_orgs.sort();
    funded_orgs.sort();

    let pool_funded = !funded_orgs.is_empty();
    let mut gaps: Vec<&str> = Vec::new();
    if (signed_orgs.len() as u64) < MIN_SIGNED_ORGS {
        gaps.push("insufficient_signers");
    }
    if !pool_funded {
        gaps.push("pool_unfunded");
    }
    let live = gaps.is_empty();
    let reason = match gaps.as_slice() {
        [] => Value::Null,
        [only] => s(only),
        _ => s("insufficient_signers_and_pool_unfunded"),
    };

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("verdict", s(if live { "live" } else { "kill" })),
        field("live", b(live)),
        field("distinct_signed_orgs", n(signed_orgs.len() as u64)),
        field("min_signed_orgs", n(MIN_SIGNED_ORGS)),
        field(
            "signed_orgs",
            Value::Arr(signed_orgs.iter().map(|org| s(org)).collect()),
        ),
        field("pool_funded", b(pool_funded)),
        field(
            "funded_orgs",
            Value::Arr(funded_orgs.iter().map(|org| s(org)).collect()),
        ),
        field("gaps", Value::Arr(gaps.iter().map(|gap| s(gap)).collect())),
        field("reason", reason),
        field("effect", s("parsed charters only; caller state unchanged")),
    ]))
}

/// Parse charter rows into `(trimmed org, signed, funded)` triples. Blank names
/// are kept as empty strings and never counted; malformed rows fail the call.
fn parse_charters(rows: &[Value]) -> Result<Vec<(String, bool, bool)>> {
    rows.iter()
        .map(|row| {
            let org = match get(row, "org") {
                Some(Value::Str(org)) => org.trim().to_owned(),
                _ => return Err("each charter needs a string 'org'".to_owned()),
            };
            let signed = match get(row, "signed") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => return Err("charter field 'signed' must be a boolean".to_owned()),
            };
            let funded = match get(row, "funded") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => return Err("charter field 'funded' must be a boolean".to_owned()),
            };
            Ok((org, signed, funded))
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
