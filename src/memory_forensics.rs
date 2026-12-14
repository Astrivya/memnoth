//! Wave-6 F05 — memory forensics replay.
//!
//! The item's proof gate is "clean-fixture re-derivation exact; redaction
//! closure". This module is the bounded, I/O-free core of that gate: replay an
//! ordered fact-operation log, re-derive the final fact state, then check two
//! things — that the derived state equals the supplied clean fixture exactly,
//! and that redacted keys and values are *closed* (they appear nowhere in the
//! derived state).
//!
//! An operation is one of `set` (write a string fact), `del` (drop a key), or
//! `redact` (drop a key and remember its key and last value so the closure
//! check can look for them later). Exact re-derivation means the derived
//! string-to-string state is byte-for-byte the expected fixture; no trimming,
//! case folding or partial matching is applied. Redaction closure is a scan of
//! the serialized derived state for every redacted key and value: a match
//! fails closed rather than being explained away as a harmless mention.
//!
//! [`run`] is the JSON entry point. It reads `{"ops": [...], "expected": {...}}`
//! and returns a named receipt on success, or an error — never a partial
//! receipt — when re-derivation differs or redaction closure is violated.
//!
//! Pure over its arguments: no files, network, clock or model. The module is
//! self-contained (only `anyhow` and `serde_json`) so a test can include it by
//! path before any `lib.rs` wiring is applied.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-memory-forensics/1";

/// The state re-derived by a replay, plus what was redacted along the way.
#[derive(Debug, Clone)]
struct Derived {
    /// Final string-to-string fact state, in deterministic key order.
    state: BTreeMap<String, String>,
    /// Keys that were redacted (removed from the state).
    redacted_keys: Vec<String>,
    /// Last values of keys that were redacted while present.
    redacted_values: Vec<String>,
}

/// Replay an ordered operation log into a derived state.
///
/// Each entry must be an object with a string `key` and a string `op` of
/// `set`, `del` or `redact`; `set` additionally needs a string `value`. A
/// blank key or an unknown op is a named error rather than a skipped entry.
fn replay(ops: &[Value]) -> Result<Derived> {
    let mut state = BTreeMap::new();
    let mut redacted_keys = Vec::new();
    let mut redacted_values = Vec::new();

    for (index, op) in ops.iter().enumerate() {
        let object = op
            .as_object()
            .ok_or_else(|| anyhow!("ops[{index}] must be an object"))?;
        let kind = object
            .get("op")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("ops[{index}] missing 'op'"))?;
        let key = object
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("ops[{index}] missing 'key'"))?;
        if key.trim().is_empty() {
            bail!("ops[{index}] has a blank key");
        }

        match kind {
            "set" => {
                let value = object
                    .get("value")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("ops[{index}] set missing 'value'"))?;
                state.insert(key.to_string(), value.to_string());
            }
            "del" => {
                state.remove(key);
            }
            "redact" => {
                if let Some(value) = state.remove(key) {
                    redacted_values.push(value);
                }
                redacted_keys.push(key.to_string());
            }
            other => bail!("ops[{index}] has unknown op '{other}'"),
        }
    }

    Ok(Derived {
        state,
        redacted_keys,
        redacted_values,
    })
}

/// Whether redaction is closed over the derived state.
///
/// A redacted key must be absent from the state and a non-empty redacted value
/// must not appear anywhere in the serialized state. Fails closed: a
/// serialization error returns `false`.
fn redaction_closure(derived: &Derived) -> bool {
    let Ok(state_text) = serde_json::to_string(&derived.state) else {
        return false;
    };
    if derived
        .redacted_keys
        .iter()
        .any(|key| derived.state.contains_key(key))
    {
        return false;
    }
    !derived
        .redacted_values
        .iter()
        .any(|value| !value.is_empty() && state_text.contains(value))
}

/// Replay a fact log and return the exact-rederivation / redaction-closure
/// receipt.
///
/// Accepted shape: `{"ops": [...], "expected": {"key": "value", ...}}`.
///
/// # Errors
///
/// Returns an error and emits no receipt when `ops` is missing, `expected` is
/// missing or has a non-string value, an operation is malformed, the derived
/// state differs from the expected fixture (`re-derivation mismatch`), or a
/// redacted key or value survives in the derived state (`redaction closure
/// violation`).
pub fn run(args: &Value) -> Result<Value> {
    let ops = args
        .get("ops")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'ops' array"))?;
    let expected = args
        .get("expected")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow!("missing 'expected' object"))?;

    let derived = replay(ops)?;

    let mut expected_state = BTreeMap::new();
    for (key, value) in expected {
        let value = value
            .as_str()
            .ok_or_else(|| anyhow!("expected['{key}'] must be a string"))?;
        expected_state.insert(key.clone(), value.to_string());
    }

    if expected_state != derived.state {
        bail!("re-derivation mismatch: derived state differs from the expected fixture");
    }
    if !redaction_closure(&derived) {
        bail!("redaction closure violation: a redacted key or value survives in the derived state");
    }

    let empty = ops.is_empty();
    let keys: Vec<&str> = derived.state.keys().map(String::as_str).collect();

    Ok(json!({
        "schema": SCHEMA,
        "empty": empty,
        "matches": true,
        "redaction_closure": true,
        "fact_count": derived.state.len(),
        "keys": keys,
    }))
}
