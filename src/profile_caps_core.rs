//! Wave-6 F116 — Model profiles (per-model limits, honest price labels,
//! capability caps), as a bounded, I/O-free core.
//!
//! The proof gate asks that a profile mismatch refuse loudly and never
//! silently. This module resolves a requested model by exact match against a
//! caller-supplied profile list: an unknown, blank or duplicated model is a
//! named refusal that emits no receipt, and no profile is ever substituted.
//! Once resolved, the offered counts are bounded by the profile's declared
//! caps; an offer above a cap is clamped and named in `clamped_caps`, never
//! allowed to raise the cap.
//!
//! A price label is only ever relayed from the caller's `price_label` field.
//! This core computes no price and asserts no numeric price: an undeclared
//! label stays null, which is the honest representation.
//!
//! Std-only, so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` maps to `serde_json::Value` at the crate edge; no
//! file, clock or network is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-profile-caps/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// The capability dimensions a profile declares and an offer can exceed.
const CAPS: [&str; 4] = ["context", "output", "tools", "vision"];

/// Build the `mn-profile-caps/1` receipt for one model request.
///
/// `args` is an object with:
///
/// - `model`: the exact model id requested (required);
/// - `profiles`: an array of objects, each with `model` and optional
///   `context`, `output`, `tools` and `vision` non-negative caps, plus an
///   optional `price_label` string;
/// - `offered` (optional): an object with the same cap keys, giving the counts
///   the caller offers. A missing key offers zero.
///
/// The matched profile's effective cap for each dimension is the smaller of
/// the declared cap and the offer. A cap of zero is honoured as zero. A name
/// that does not match exactly, matches more than once, or is blank is a
/// named error and emits no receipt. The receipt relays `price_label`
/// verbatim and never computes a price.
pub fn run(args: &Value) -> Result<Value> {
    let requested = match get(args, "model") {
        Some(Value::Str(text)) if !text.trim().is_empty() => text.clone(),
        Some(Value::Str(_)) => return Err("'model' must not be blank".to_owned()),
        Some(_) => return Err("'model' must be a string".to_owned()),
        None => return Err("'model' is required".to_owned()),
    };

    let profiles = match get(args, "profiles") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Arr(rows)) => rows.clone(),
        Some(_) => return Err("'profiles' must be an array".to_owned()),
    };
    if profiles.is_empty() {
        return Err(format!(
            "no profiles configured; cannot resolve requested model '{requested}'"
        ));
    }

    let mut matches: Vec<&Value> = Vec::new();
    for profile in &profiles {
        match get(profile, "model") {
            Some(Value::Str(name)) if name == &requested => matches.push(profile),
            Some(Value::Str(_)) => {}
            Some(_) => return Err("each profile 'model' must be a string".to_owned()),
            None => return Err("each profile needs a 'model' string".to_owned()),
        }
    }
    match matches.len() {
        0 => {
            let known: Vec<&str> = profiles
                .iter()
                .filter_map(|profile| match get(profile, "model") {
                    Some(Value::Str(name)) => Some(name.as_str()),
                    _ => None,
                })
                .collect();
            return Err(format!(
                "unknown model '{requested}' (known: {}); refusing to substitute another profile",
                known.join(", ")
            ));
        }
        1 => {}
        count => {
            return Err(format!(
                "model '{requested}' has {count} profiles; ambiguous, refusing to pick one"
            ));
        }
    }
    let profile = matches[0];

    let offered: Option<&Value> = match get(args, "offered") {
        None | Some(Value::Null) => None,
        Some(object @ Value::Obj(_)) => Some(object),
        Some(_) => return Err("'offered' must be an object".to_owned()),
    };
    let mut effective: Vec<(String, Value)> = Vec::new();
    let mut clamped_caps: Vec<Value> = Vec::new();
    for cap in CAPS {
        let declared = cap_count(profile, cap)?;
        let offer = match offered {
            Some(object) => cap_count(object, cap)?,
            None => 0,
        };
        if offer > declared {
            clamped_caps.push(s(cap));
        }
        effective.push((cap.to_owned(), n(declared.min(offer))));
    }

    let price_label = match get(profile, "price_label") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::Str(label)) => s(label),
        Some(_) => return Err("'price_label' must be a string".to_owned()),
    };
    let price_labeled = price_label != Value::Null;

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("model", s(&requested)),
        field("caps", Value::Obj(effective)),
        field("clamped_caps", Value::Arr(clamped_caps)),
        field("price_label", price_label),
        field("price_labeled", b(price_labeled)),
        field("substituted", b(false)),
        field("status", s("resolved")),
        field(
            "effect",
            s("exact match only; caps bounded by the offered counts; no price computed"),
        ),
    ]))
}

/// Read one non-negative cap from a profile-like object; absent means zero.
fn cap_count(object: &Value, cap: &str) -> Result<u64> {
    match get(object, cap) {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Num(number)) => Ok(*number),
        Some(_) => Err(format!("'{cap}' must be a non-negative number")),
    }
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
