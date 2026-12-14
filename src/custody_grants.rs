//! Wave-6 F98 — local custody: a drift board for named grants.
//!
//! The item's proof gate has two halves: no secret is held in a central
//! place, and drift suspends the grants that depended on the drifted
//! secret. This module is the bounded, I/O-free core of that gate.
//!
//! A [`Grant`] names a secret slot and carries two comparison digests
//! supplied by the caller: `pinned` (the value the grant was bound to) and
//! `observed` (the value seen now). A grant is `active` only when the two
//! agree; any difference is drift and the grant reads `suspended`. The
//! receipt carries names, digests and verdicts only — never a secret
//! value — and `central_secrets` is always zero because the board stores
//! no secret, only names and digests.
//!
//! A grant object that carries a literal secret field (a value, token or
//! key where a slot *name* belongs) is refused by the grant's name. The
//! refusal echoes the field name but never the literal value.
//!
//! Pure over its arguments: no files, keyring, network, clock or model.
//! Only `anyhow` and `serde_json` are used, so a test includes this file by
//! path and compiles it with plain `rustc --test` before `lib.rs` wiring.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-custody-grants/1";

/// Fields that would place a literal secret where a slot name belongs.
const LITERAL_FIELDS: [&str; 4] = ["value", "secret_value", "token", "api_key"];

/// One named grant under local custody.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grant {
    /// The grant's own name, carried into every verdict.
    pub name: String,
    /// The name of the secret slot the grant depends on.
    pub secret: String,
    /// The digest the grant was pinned to.
    pub pinned: String,
    /// The digest observed now.
    pub observed: String,
}

fn req_str(raw: &Value, key: &str) -> Result<String> {
    match raw.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => bail!("`{key}` must be a string"),
    }
}

/// Read one grant; a literal-secret field is refused by grant name and
/// field name only, echoing no value.
fn parse_grant(raw: &Value) -> Result<Grant> {
    if !raw.is_object() {
        bail!("each grant must be an object");
    }
    for field in LITERAL_FIELDS {
        if raw.get(field).is_some_and(|v| !v.is_null()) {
            let name = req_str(raw, "name")?;
            bail!("grant `{name}` refused: `{field}` holds a literal secret; name the slot only");
        }
    }
    Ok(Grant {
        name: req_str(raw, "name")?,
        secret: req_str(raw, "secret")?,
        pinned: req_str(raw, "pinned")?,
        observed: req_str(raw, "observed")?,
    })
}

/// The custody verdict for one grant. Drift (pin differs from what is
/// observed) suspends the grant; agreement leaves it active.
#[must_use]
pub fn verdict(grant: &Grant) -> Value {
    let drifted = grant.pinned != grant.observed;
    let status = if drifted { "suspended" } else { "active" };
    json!({
        "name": grant.name,
        "secret": grant.secret,
        "status": status,
        "drifted": drifted,
        "values_reported": false,
    })
}

/// CLI-shaped entry point: a drift board for a set of grants.
///
/// Accepted shapes share the grant list:
///
/// - `{"grants": [{...}, ...]}` — the list form; null is an empty list.
/// - `{"grant": {...}}` — a single grant.
/// - `{...one grant...}` — a bare grant.
///
/// The receipt carries `schema`, one [`verdict`] per grant, counts,
/// `central_secrets: 0` and `values_reported: false`. With no grants it
/// carries `empty: true` and claims no healthy state.
///
/// # Errors
///
/// Refuses a grant carrying a literal secret field, naming the grant and
/// field but echoing no value, and refuses a wrongly-typed field by name.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("a custody-grants call needs a JSON object");
    }
    let mut grants: Vec<Grant> = Vec::new();
    if let Some(raw) = input.get("grants") {
        match raw {
            Value::Null => {}
            Value::Array(items) => {
                for item in items {
                    grants.push(parse_grant(item)?);
                }
            }
            _ => bail!("`grants` must be an array"),
        }
    } else if let Some(raw) = input.get("grant") {
        if !raw.is_null() {
            grants.push(parse_grant(raw)?);
        }
    } else {
        grants.push(parse_grant(input)?);
    }

    let verdicts: Vec<Value> = grants.iter().map(verdict).collect();
    let suspended = verdicts
        .iter()
        .filter(|v| v["status"].as_str() == Some("suspended"))
        .count();
    let count = verdicts.len();
    let empty = count == 0;
    Ok(json!({
        "schema": SCHEMA,
        "grants": verdicts,
        "count": count,
        "active_count": count - suspended,
        "suspended_count": suspended,
        "central_secrets": 0,
        "values_reported": false,
        "empty": empty,
    }))
}
