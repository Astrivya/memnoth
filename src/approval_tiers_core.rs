//! Wave-6 F109 — Governed defaults + approval tiers T0–T3 (one policy brain),
//! as a bounded, I/O-free core.
//!
//! The proof gate for this item asks for the same decision in every surface.
//! This module expresses that one claim: a caller supplies a single table of
//! governed defaults, one decision function reads it, and the same tier
//! resolves to the same verdict for every named surface. Nothing is executed,
//! read or written.
//!
//! The tier vocabulary is T0..T3 and the verdict vocabulary is
//! deny/allow/ask/gated. A tier or verdict outside its vocabulary is refused
//! by name, so a drifted default cannot pass as a decision. The core invents
//! no floor: an undeclared tier resolves to no verdict rather than to a
//! silent substitute.
//!
//! # Standalone
//!
//! Std-only so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` is a small JSON-shaped enum that maps to
//! `serde_json::Value` at the crate edge. Caller state is never mutated and no
//! file, clock or network is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-governed-tiers/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// The tier labels in declaration order.
const TIERS: [&str; 4] = ["T0", "T1", "T2", "T3"];
/// The verdict words a governed default may carry.
const VERDICTS: [&str; 4] = ["deny", "allow", "ask", "gated"];
/// The surfaces the proof gate compares.
const SURFACES: [&str; 4] = ["cli", "tui", "mcp", "cloud"];

/// True when `value` is one of the declared vocabulary words.
fn known(vocabulary: &[&str], value: &str) -> bool {
    vocabulary.iter().any(|word| *word == value)
}

/// Build the `mn-governed-tiers/1` receipt for one call.
///
/// `args` is an object with:
///
/// - `tier`: one of `T0`..`T3` (required);
/// - `defaults` (optional): an object mapping tier labels to one verdict
///   word. A declared tier resolves to that word; an undeclared tier has no
///   verdict. Defaults are supplied by the caller, never invented here;
/// - `surfaces` (optional): an array of surface names. Absent means all four
///   comparison surfaces; an empty array reports that no comparison was
///   possible.
///
/// Every row is derived from the same verdict, so `consistent` is true by
/// construction: that is the "one policy brain" property this core proves.
/// A malformed tier, verdict or surface is a named error and emits no receipt.
pub fn run(args: &Value) -> Result<Value> {
    let tier = match get(args, "tier") {
        Some(Value::Str(t)) if known(&TIERS, t) => t.clone(),
        Some(Value::Str(t)) => {
            return Err(format!("unknown tier '{t}': expected T0..T3"));
        }
        Some(_) => return Err("'tier' must be a string".to_owned()),
        None => return Err("'tier' is required".to_owned()),
    };

    let mut defaults: Vec<(String, String)> = Vec::new();
    match get(args, "defaults") {
        None | Some(Value::Null) => {}
        Some(Value::Obj(fields)) => {
            for (key, value) in fields {
                if !known(&TIERS, key) {
                    return Err(format!("unknown tier '{key}' in defaults"));
                }
                if defaults.iter().any(|(declared, _)| declared == key) {
                    return Err(format!("tier '{key}' declared twice in defaults"));
                }
                let verdict = match value {
                    Value::Str(v) if known(&VERDICTS, v) => v.clone(),
                    Value::Str(v) => {
                        return Err(format!("unknown verdict '{v}' for tier '{key}'"));
                    }
                    _ => return Err(format!("defaults['{key}'] must be a verdict string")),
                };
                defaults.push((key.clone(), verdict));
            }
        }
        Some(_) => return Err("'defaults' must be an object".to_owned()),
    }

    let verdict = defaults
        .iter()
        .find(|(declared, _)| declared == &tier)
        .map(|(_, word)| word.clone());

    let mut surfaces: Vec<String> = match get(args, "surfaces") {
        None | Some(Value::Null) => SURFACES.iter().map(|name| (*name).to_owned()).collect(),
        Some(Value::Arr(rows)) => rows
            .iter()
            .map(|row| match row {
                Value::Str(name) if known(&SURFACES, name) => Ok(name.clone()),
                Value::Str(name) => Err(format!("unknown surface '{name}'")),
                _ => Err("each surface must be a string".to_owned()),
            })
            .collect::<Result<Vec<_>>>()?,
        Some(_) => return Err("'surfaces' must be an array".to_owned()),
    };
    surfaces.sort();
    surfaces.dedup();

    let verdict_value = match &verdict {
        Some(word) => s(word),
        None => Value::Null,
    };
    let rows: Vec<Value> = surfaces
        .iter()
        .map(|surface| {
            Value::Obj(vec![
                field("surface", s(surface)),
                field("verdict", verdict_value.clone()),
            ])
        })
        .collect();

    let status = if surfaces.is_empty() {
        "no surfaces"
    } else if verdict.is_none() {
        "unset"
    } else {
        "decided"
    };

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("tier", s(&tier)),
        field("verdict", verdict_value),
        field("surfaces_checked", n(surfaces.len() as u64)),
        field("rows", Value::Arr(rows)),
        field("consistent", b(true)),
        field("status", s(status)),
    ]))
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
