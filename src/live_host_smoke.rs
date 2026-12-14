//! Wave-6 MC-55 — live-host smoke harness, core only.
//!
//! This module is the decision core of the smoke harness and nothing more:
//! it decides whether a live run is permitted, and it checks whether the
//! real home directory was left untouched. It spawns no host process, reads
//! no files and touches no network. Spawning real hosts against a synthetic
//! home is a later step that consumes the receipt this core returns.
//!
//! Two rules keep the core honest:
//!
//! * **The gate is opt-in and named.** A live run is allowed only when the
//!   caller supplies `MN_HOST_SMOKE=1`. Without it the answer is `skipped`
//!   with a named reason — never a pass, because nothing ran. Permission
//!   from this gate is not a pass either: [`gate`] always reports
//!   `passed: false`, since the core itself runs no host.
//! * **The home-hash guard is exact.** [`guard_ok`] is true exactly when
//!   the real-home hash measured after a run equals the hash measured
//!   before it. Any difference fails the guard; there is no tolerance and
//!   no partial credit.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Receipt schema tag.
pub const SCHEMA: &str = "mn-live-host-smoke/1";

/// Scope tag stating what this module is: the decision core, with no live
/// host spawning.
pub const SCOPE: &str = "core_only_no_live_host_spawning";

/// The environment variable that opens the live gate.
pub const GATE_ENV: &str = "MN_HOST_SMOKE";

/// The only value that opens the gate.
pub const GATE_VALUE: &str = "1";

/// Decision when the gate is open.
pub const DECISION_LIVE: &str = "live";

/// Decision when the gate is closed.
pub const DECISION_SKIPPED: &str = "skipped";

/// Decide whether a live smoke run is permitted, from `env` pairs.
///
/// Live only when some pair sets `MN_HOST_SMOKE` to `1` (besides surrounding
/// whitespace). Every other case is `skipped` with a named reason: the
/// variable absent, or present with a different value. A skipped receipt
/// never reports a pass, and neither does a live one — this core spawns no
/// host, so there is no result to pass yet.
pub fn gate(env: &[(String, String)]) -> Value {
    let mut present = false;
    let mut open = false;
    for (key, value) in env {
        if key == GATE_ENV {
            present = true;
            if value.trim() == GATE_VALUE {
                open = true;
            }
        }
    }
    let (decision, live, reason_code, reason) = if open {
        (
            DECISION_LIVE,
            true,
            "gate_open",
            format!("{GATE_ENV}={GATE_VALUE} is set"),
        )
    } else if present {
        (
            DECISION_SKIPPED,
            false,
            "gate_closed_wrong_value",
            format!("{GATE_ENV} is set but not to '{GATE_VALUE}'"),
        )
    } else {
        (
            DECISION_SKIPPED,
            false,
            "gate_closed_missing_env",
            format!("{GATE_ENV} is not set to '{GATE_VALUE}'"),
        )
    };
    json!({
        "schema": SCHEMA,
        "scope": SCOPE,
        "live_host_spawning": false,
        "gate_env": GATE_ENV,
        "decision": decision,
        "live": live,
        "allowed": live,
        "skipped": !live,
        "passed": false,
        "reason_code": reason_code,
        "reason": reason,
    })
}

/// Whether the real home was left untouched: true exactly when the hash
/// measured after a run equals the hash measured before it.
pub fn guard_ok(before_hash: &str, after_hash: &str) -> bool {
    before_hash == after_hash
}

/// Read the `env` pairs from `args`: either an object of name to value, or
/// an array of `[name, value]` pairs. A missing field reads as no pairs —
/// the gate then closes with its named reason rather than an error.
fn env_pairs(args: &Value) -> Result<Vec<(String, String)>> {
    let Some(env) = args.get("env") else {
        return Ok(Vec::new());
    };
    if let Some(object) = env.as_object() {
        let mut pairs = Vec::with_capacity(object.len());
        for (key, value) in object {
            let Some(value) = value.as_str() else {
                return Err(anyhow!("'env.{key}' must be a string"));
            };
            pairs.push((key.clone(), value.to_string()));
        }
        return Ok(pairs);
    }
    if let Some(rows) = env.as_array() {
        let mut pairs = Vec::with_capacity(rows.len());
        for row in rows {
            let name = row.get(0).and_then(Value::as_str);
            let value = row.get(1).and_then(Value::as_str);
            match (name, value) {
                (Some(name), Some(value)) => pairs.push((name.to_string(), value.to_string())),
                _ => return Err(anyhow!("each 'env' pair must be [name, value] strings")),
            }
        }
        return Ok(pairs);
    }
    Err(anyhow!(
        "'env' must be an object or an array of [name, value] pairs"
    ))
}

/// Read one optional hash field. Present-but-not-a-string is an error
/// rather than a silent skip: a guard that cannot read its input must not
/// report itself satisfied.
fn hash_field<'a>(args: &'a Value, name: &str) -> Result<Option<&'a str>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(_) => Err(anyhow!("'{name}' must be a string")),
    }
}

/// CLI-shaped entry point: read `env` and the optional `before_hash` /
/// `after_hash` pair from a JSON object and return the gate receipt,
/// extended with the home-hash guard result when both hashes are supplied.
///
/// Exactly one hash is an error, never a guess at the other. With no
/// hashes the guard fields are `null` (not measured), so an unmeasured
/// guard can never read as a satisfied one. The receipt never reports a
/// pass: running a live host is a later step beyond this core.
pub fn run(args: &Value) -> Result<Value> {
    let mut receipt = gate(&env_pairs(args)?);
    let before = hash_field(args, "before_hash")?;
    let after = hash_field(args, "after_hash")?;
    let object = receipt
        .as_object_mut()
        .expect("gate receipt is a JSON object");
    match (before, after) {
        (Some(before), Some(after)) => {
            let ok = guard_ok(before, after);
            object.insert("guard_checked".to_string(), json!(true));
            object.insert("before_hash".to_string(), json!(before));
            object.insert("after_hash".to_string(), json!(after));
            object.insert("guard_ok".to_string(), json!(ok));
            object.insert("real_home_untouched".to_string(), json!(ok));
            object.insert(
                "guard_reason".to_string(),
                json!(if ok {
                    "real-home hash unchanged"
                } else {
                    "real-home hash changed: guard failed"
                }),
            );
        }
        (None, None) => {
            object.insert("guard_checked".to_string(), json!(false));
            object.insert("before_hash".to_string(), Value::Null);
            object.insert("after_hash".to_string(), Value::Null);
            object.insert("guard_ok".to_string(), Value::Null);
            object.insert("real_home_untouched".to_string(), Value::Null);
            object.insert(
                "guard_reason".to_string(),
                json!("not measured: before_hash and after_hash were not supplied"),
            );
        }
        _ => {
            return Err(anyhow!(
                "'before_hash' and 'after_hash' must be supplied together"
            ));
        }
    }
    Ok(receipt)
}
