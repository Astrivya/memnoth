//! Wave-6 MC-06 — stdio-only refusal core.
//!
//! Only the `stdio` transport is admitted. Any other transport is refused
//! with a named reason instead of being silently accepted or dropped:
//!
//! * `http` is refused with the reason `http-not-supported`;
//! * every other transport is refused with a reason that names the
//!   transport as supplied.
//!
//! Trust is never granted by this core. The `trust_flag` a caller passes in
//! is deliberately ignored for the output: the `trust` field in every
//! receipt is `false`, whether the transport is admitted or refused and
//! whether the caller asked for trust or not. A caller-supplied `true`
//! therefore cannot leak into a receipt.
//!
//! The module is deliberately std-only. It defines its own [`Value`] and
//! its own [`Result`] so it compiles and tests with plain `rustc`, and so
//! wiring it into the crate needs no new dependency and no manifest change.

use std::collections::BTreeMap;

/// Schema tag carried in every receipt this module emits.
pub const SCHEMA: &str = "mn-stdio-only/1";

/// Named refusal reason for the `http` transport.
pub const HTTP_REASON: &str = "http-not-supported";

/// A self-contained JSON-like value. Objects are `BTreeMap`s, so a receipt
/// serialises independently of insertion order and is comparable by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Bool(bool),
    Str(String),
    Obj(BTreeMap<String, Value>),
}

/// Local error type. Keeping it as `String` is what makes the module
/// compilable with plain `rustc`: no external crates, no feature flags.
pub type Result<T> = std::result::Result<T, String>;

/// Decide whether `transport` may run, and build the receipt for the call.
///
/// `stdio` (ignoring surrounding whitespace and case) is admitted; `http`
/// is refused with [`HTTP_REASON`]; every other transport is refused with
/// a reason naming it. `trust_flag` is accepted for call-site compatibility
/// and ignored for the verdict: every receipt carries `trust: false`, so
/// `trust_flag: true` never propagates `true` into the output.
pub fn decide(transport: &str, trust_flag: bool) -> Value {
    // Deliberately unused: a caller asking for trust must not be able to
    // turn it on through this core. The receipt below always says `false`.
    let _ = trust_flag;

    let supplied = transport.trim();
    let normalized = supplied.to_ascii_lowercase();
    let (admitted, reason) = if normalized == "stdio" {
        (true, "stdio: admitted".to_string())
    } else if normalized == "http" {
        (false, HTTP_REASON.to_string())
    } else if supplied.is_empty() {
        (false, "transport-not-supported: <empty>".to_string())
    } else {
        (false, format!("transport-not-supported: {supplied}"))
    };

    let mut out = BTreeMap::new();
    out.insert("schema".to_string(), Value::Str(SCHEMA.to_string()));
    out.insert("transport".to_string(), Value::Str(supplied.to_string()));
    out.insert("admitted".to_string(), Value::Bool(admitted));
    out.insert(
        "outcome".to_string(),
        Value::Str(if admitted { "admitted" } else { "refused" }.to_string()),
    );
    out.insert("reason".to_string(), Value::Str(reason));
    out.insert("trust".to_string(), Value::Bool(false));
    Value::Obj(out)
}

/// CLI-shaped entry point: read one transport from a JSON object and return
/// its receipt, via [`decide`].
///
/// `transport` (string) is required. `trust_flag` (boolean, also accepted
/// as `trust`) is optional and defaults to `false`; either way it never
/// reaches the receipt as `true`. Any missing or wrongly typed field is an
/// error, never a silent admission.
pub fn run(args: &Value) -> Result<Value> {
    let Value::Obj(fields) = args else {
        return Err("stdio-only arguments must be an object".to_string());
    };
    let transport = match fields.get("transport") {
        Some(Value::Str(text)) => text.clone(),
        Some(_) => return Err("'transport' must be a string".to_string()),
        None => return Err("missing 'transport' string".to_string()),
    };
    let trust_flag = match fields.get("trust_flag").or_else(|| fields.get("trust")) {
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err("'trust_flag' must be a boolean".to_string()),
        None => false,
    };
    Ok(decide(&transport, trust_flag))
}
