//! Wave-6 F65 — Poisoned-memory quarantine service as a bounded, I/O-free
//! core.
//!
//! The proof gate for this item is a propagation gain against a local-only
//! baseline. This module does exactly that much: callers supply one score per
//! key under two conditions — `local` with no hosted propagation admitted and
//! `hosted` with it admitted — and [`run`] emits a gate receipt. A higher
//! score is better; the gain is `hosted_mean - local_mean` over the keys
//! present in both slices. Ship happens only on a strictly positive gain;
//! zero, negative or no shared keys keep propagation quarantined.
//!
//! This module never reads memory text and never reads memory state: it only
//! decides whether hosting propagation may ship at all. A score is a caller
//! input, not a claim this module makes about any item.
//!
//! # Standalone
//!
//! Std-only so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` is a small JSON-shaped enum that maps to
//! `serde_json::Value` at the crate edge. Caller state is never mutated and
//! no file, clock or network is read.

use std::collections::BTreeMap;

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-poison-quarantine/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// Ship only on a strictly positive gain. Zero, negative and NaN gains all
/// kill, so an absent measurement can never pass the gate.
fn verdict(gain: f64) -> &'static str {
    if gain > 0.0 { "ship" } else { "kill" }
}

/// Index `entries` by key. The last score for a key wins; keys are sorted so
/// the receipt is deterministic.
fn index(entries: &[(String, f64)]) -> BTreeMap<String, f64> {
    let mut map = BTreeMap::new();
    for (key, score) in entries {
        map.insert(key.clone(), *score);
    }
    map
}

/// A non-finite aggregate (reachable only by overflow of finite inputs) is
/// emitted as zero so the receipt stays numeric and the gate kills.
fn finite_or_zero(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

/// Read score pairs from `raw`, named `field` in errors.
///
/// An array of `[key, score]` pairs or an object of `key: score` are both
/// accepted. A malformed pair, a non-string key, a non-numeric score or a
/// non-finite score is an error, never a silent skip.
fn scored_value(raw: &Value, field: &str) -> Result<Vec<(String, f64)>> {
    match raw {
        Value::Arr(entries) => entries
            .iter()
            .map(|entry| {
                let pair = match entry {
                    Value::Arr(pair) => pair,
                    _ => return Err(format!("'{field}' entries must be [key, score] arrays")),
                };
                if pair.len() != 2 {
                    return Err(format!("'{field}' entry must have exactly two fields"));
                }
                let key = match &pair[0] {
                    Value::Str(key) => key.clone(),
                    _ => return Err(format!("'{field}' entry key must be a string")),
                };
                let score = match &pair[1] {
                    Value::Num(number) => *number as f64,
                    Value::Float(number) => *number,
                    _ => return Err(format!("'{field}' entry score must be a number")),
                };
                if !score.is_finite() {
                    return Err(format!("'{field}' entry score must be finite"));
                }
                Ok((key, score))
            })
            .collect(),
        Value::Obj(fields) => fields
            .iter()
            .map(|(key, value)| {
                let score = match value {
                    Value::Num(number) => *number as f64,
                    Value::Float(number) => *number,
                    _ => return Err(format!("'{field}' score must be a number")),
                };
                if !score.is_finite() {
                    return Err(format!("'{field}' score must be finite"));
                }
                Ok((key.clone(), score))
            })
            .collect(),
        _ => Err(format!("'{field}' must be an array of [key, score] pairs")),
    }
}

/// First present field among `names`, named by that field in errors.
fn pick<'a>(args: &'a Value, names: &[&'static str]) -> Result<(&'static str, &'a Value)> {
    for name in names {
        if let Some(value) = get(args, name) {
            return Ok((name, value));
        }
    }
    Err(format!("missing '{}' array", names[0]))
}

/// Build the `mn-poison-quarantine/1` gate receipt.
pub fn run(args: &Value) -> Result<Value> {
    if let Some(action) = get(args, "action") {
        let action = match action {
            Value::Str(action) => action,
            _ => return Err("'action' must be a string".to_owned()),
        };
        if action != "evaluate" {
            return Err(format!("unknown quarantine action '{action}'"));
        }
    }

    let (local_field, local_raw) =
        pick(args, &["local", "local_only", "baseline", "local_scores"])?;
    let local = scored_value(local_raw, local_field)?;
    let (hosted_field, hosted_raw) = pick(
        args,
        &["hosted", "hosted_scores", "propagated", "with_hosted"],
    )?;
    let hosted = scored_value(hosted_raw, hosted_field)?;

    let local_map = index(&local);
    let hosted_map = index(&hosted);

    let mut local_common_sum = 0.0;
    let mut hosted_common_sum = 0.0;
    let mut common_count = 0u64;
    for (key, local_score) in &local_map {
        if let Some(hosted_score) = hosted_map.get(key) {
            local_common_sum += local_score;
            hosted_common_sum += hosted_score;
            common_count += 1;
        }
    }

    let denominator = common_count as f64;
    let local_mean = if common_count > 0 {
        local_common_sum / denominator
    } else {
        0.0
    };
    let hosted_mean = if common_count > 0 {
        hosted_common_sum / denominator
    } else {
        0.0
    };
    let gain = finite_or_zero(hosted_mean - local_mean);
    let decision = verdict(gain);

    let local_only_keys: Vec<Value> = local_map
        .keys()
        .filter(|key| !hosted_map.contains_key(*key))
        .map(|key| Value::Str(key.clone()))
        .collect();
    let hosted_only_keys: Vec<Value> = hosted_map
        .keys()
        .filter(|key| !local_map.contains_key(*key))
        .map(|key| Value::Str(key.clone()))
        .collect();

    let note = if common_count == 0 {
        "no shared keys: propagation stays quarantined"
    } else {
        "gain is hosted mean minus local-only mean over shared keys"
    };

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("action", s("evaluate")),
        field("local_count", num(local.len() as u64)),
        field("hosted_count", num(hosted.len() as u64)),
        field("local_distinct_count", num(local_map.len() as u64)),
        field("hosted_distinct_count", num(hosted_map.len() as u64)),
        field("common_count", num(common_count)),
        field("local_denominator", num(common_count)),
        field("hosted_denominator", num(common_count)),
        field("local_mean", flt(finite_or_zero(local_mean))),
        field("local_baseline", flt(finite_or_zero(local_mean))),
        field("hosted_mean", flt(finite_or_zero(hosted_mean))),
        field("gain", flt(gain)),
        field("propagation_gain", flt(gain)),
        field("verdict", s(decision)),
        field("ship", Value::Bool(decision == "ship")),
        field("local_only_keys", Value::Arr(local_only_keys)),
        field("hosted_only_keys", Value::Arr(hosted_only_keys)),
        field("note", s(note)),
    ]))
}

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// String, unsigned-number and float shorthands for receipt construction.
fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn num(value: u64) -> Value {
    Value::Num(value)
}

fn flt(value: f64) -> Value {
    Value::Float(value)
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
    Null,
    Bool(bool),
    Num(u64),
    Float(f64),
    Str(String),
    Arr(Vec<Value>),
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
        Value::Float(number) => {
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
