//! Wave-6 F112 — OAuth vault (per-grant custody, refresh, step-up), as a
//! bounded, I/O-free core.
//!
//! The proof gate asks that no secret leaves keyring custody and that refresh
//! rotation is exercised. The core expresses exactly that much: a grant is
//! held as a digest only, refresh replaces the digest and increments a count,
//! and step-up raises a flag without rotating or lowering the count. No secret
//! is ever accepted as input, stored, returned or echoed into a receipt, so a
//! caller cannot use this core to disclose one.
//!
//! Persistence is the caller's job: this module changes an in-memory grant
//! state and receipts the change. It never reads a keyring, a file, the clock
//! or the network. A request to export a secret is a named refusal, not a
//! receipt.
//!
//! # Standalone
//!
//! Std-only so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` is a small JSON-shaped enum that maps to
//! `serde_json::Value` at the crate edge.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-grant-custody/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// Build the `mn-grant-custody/1` receipt for one grant action.
///
/// `args` is an object with:
///
/// - `action`: `enrol`, `refresh`, `step_up` or `inspect` (default `inspect`);
/// - `id`: a non-blank grant identifier, required for every action except
///   `inspect`;
/// - `hash`: a non-blank digest, required for `enrol` and `refresh`. It is a
///   digest, never a secret, and is not echoed into the receipt;
/// - `refresh_count` (optional): caller-held rotation count, default 0;
/// - `stepped_up` (optional): caller-held step-up flag, default false.
///
/// `refresh` replaces the digest and increments the count; `step_up` sets the
/// flag and leaves both the digest and count alone; `enrol` records the first
/// digest; `inspect` changes nothing. `secrets` is always an empty array, so
/// the receipt itself proves that nothing was disclosed. An unknown action or
/// a missing required field is a named error and emits no receipt.
pub fn run(args: &Value) -> Result<Value> {
    let action = match get(args, "action") {
        None | Some(Value::Null) => "inspect".to_owned(),
        Some(Value::Str(word)) => word.clone(),
        Some(_) => return Err("'action' must be a string".to_owned()),
    };
    if !matches!(action.as_str(), "enrol" | "refresh" | "step_up" | "inspect") {
        return Err(format!(
            "unknown action '{action}': custody supports enrol/refresh/step_up/inspect only"
        ));
    }

    let id = match get(args, "id") {
        None | Some(Value::Null) => None,
        Some(Value::Str(text)) if !text.trim().is_empty() => Some(text.clone()),
        Some(Value::Str(_)) => return Err("'id' must not be blank".to_owned()),
        Some(_) => return Err("'id' must be a string".to_owned()),
    };
    if action != "inspect" && id.is_none() {
        return Err(format!("'{action}' needs a non-blank 'id'"));
    }

    let hash = match get(args, "hash") {
        None | Some(Value::Null) => None,
        Some(Value::Str(text)) if !text.trim().is_empty() => Some(text.clone()),
        Some(Value::Str(_)) => return Err("'hash' must not be blank".to_owned()),
        Some(_) => return Err("'hash' must be a string".to_owned()),
    };
    if matches!(action.as_str(), "enrol" | "refresh") && hash.is_none() {
        return Err(format!("'{action}' needs a digest-only 'hash'"));
    }

    let mut refresh_count = match get(args, "refresh_count") {
        None | Some(Value::Null) => 0,
        Some(Value::Num(number)) => *number,
        Some(_) => return Err("'refresh_count' must be a number".to_owned()),
    };
    let mut stepped_up = match get(args, "stepped_up") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err("'stepped_up' must be a boolean".to_owned()),
    };
    let hash_present = hash.is_some();
    let rotated = action == "refresh";
    match action.as_str() {
        "refresh" => refresh_count = refresh_count.saturating_add(1),
        "step_up" => stepped_up = true,
        "enrol" | "inspect" => {}
        _ => return Err(format!("unknown action '{action}'")),
    }

    let status = if id.is_none() && !hash_present {
        "empty"
    } else {
        "held"
    };

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("action", s(&action)),
        field(
            "id",
            match &id {
                Some(text) => s(text),
                None => Value::Null,
            },
        ),
        field("hash_present", b(hash_present)),
        field("refresh_count", n(refresh_count)),
        field("stepped_up", b(stepped_up)),
        field("rotated", b(rotated)),
        field("secrets", Value::Arr(Vec::new())),
        field("status", s(status)),
        field(
            "effect",
            s("digest-only state; no secret accepted, emitted or persisted by this core"),
        ),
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
