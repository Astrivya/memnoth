//! Wave-6 P0-02 — identity-denial core: grade caller-supplied principal
//! evidence against the narrow deny rules.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence. It is not
//! the cloud enforcement path: it performs no authentication, opens no
//! database, reads no token and provisions nothing on a read path. The caller
//! supplies the stored role, the lifecycle state, whether a grant is present,
//! and any roles claimed by a token; this module only reports the verdict those
//! supplied facts imply and names the rule that refused it.
//!
//! The narrow rules mirrored here are the ones the item states: an absent
//! principal denies, an expired guest denies, the stored role is the only role
//! source, a claimed role never promotes a stored guest, and a grant is not a
//! role. Claimed roles are recorded verbatim but are never used to allow.
//!
//! This module owns no files, clock, network or process. It is a pure function
//! of the JSON value passed to [`run`].

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-p0-02-identity-denial/1";

/// Note carried by an honest empty receipt.
pub const EMPTY_NOTE: &str = "No principal supplied: no identity decision was made.";

struct Principal<'a> {
    db_role: &'a str,
    state: &'a str,
    grant_present: bool,
    claimed_roles: Vec<&'a str>,
}

/// Parse one caller-supplied principal. A missing or null `principal` means no
/// evidence and yields an honest empty receipt; a malformed one is an error.
fn principal_from(args: &Value) -> Result<Option<Principal<'_>>> {
    let Some(raw) = args.get("principal") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let db_role = raw
        .get("db_role")
        .and_then(Value::as_str)
        .filter(|role| !role.trim().is_empty())
        .ok_or_else(|| anyhow!("identity denial needs a non-empty stored 'db_role'"))?;
    let state = raw
        .get("state")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("identity denial needs a 'state' string"))?;
    if !matches!(state, "active" | "absent" | "expired_guest") {
        bail!("identity denial state must be active, absent or expired_guest");
    }
    let grant_present = raw
        .get("grant_present")
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow!("identity denial needs a boolean 'grant_present'"))?;
    let claimed_roles = match raw.get("claimed_roles") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(rows)) => rows
            .iter()
            .map(|row| {
                row.as_str().ok_or_else(|| {
                    anyhow!("identity denial 'claimed_roles' entries must be strings")
                })
            })
            .collect::<Result<Vec<_>>>()?,
        Some(_) => bail!("identity denial 'claimed_roles' must be an array"),
    };
    Ok(Some(Principal {
        db_role,
        state,
        grant_present,
        claimed_roles,
    }))
}

/// Grade one supplied principal and return a named identity verdict.
///
/// `args` is an object with an optional `principal` object carrying `db_role`,
/// `state`, `grant_present` and optional `claimed_roles`. Absence yields an
/// honest empty receipt with no decision. Otherwise `decision` is `deny` with
/// every applicable named reason when a deny rule fires, or `allow` when the
/// stored role is a live non-guest role. A grant or a claimed role never lifts
/// a deny, and this function never invents a stored role.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("identity denial args must be a JSON object");
    }
    let Some(principal) = principal_from(args)? else {
        return Ok(json!({
            "schema": SCHEMA,
            "status": "empty",
            "empty": true,
            "green": false,
            "decision": null,
            "db_role": null,
            "state": null,
            "grant_present": false,
            "claimed_roles": [],
            "claimed_roles_used_to_allow": false,
            "reasons": [],
            "note": EMPTY_NOTE,
        }));
    };

    let mut reasons: Vec<&'static str> = Vec::new();
    match principal.state {
        "absent" => reasons.push("absent_principal"),
        "expired_guest" => reasons.push("expired_guest"),
        "active" => {}
        _ => bail!("invalid_state_invariant: state was not a declared state"),
    }
    if principal.db_role == "guest" {
        reasons.push("guest_role");
    }

    let allowed = reasons.is_empty();
    let claimed_roles: Vec<&str> = principal.claimed_roles.clone();
    Ok(json!({
        "schema": SCHEMA,
        "status": if allowed { "pass" } else { "refusal" },
        "empty": false,
        "green": allowed,
        "decision": if allowed { "allow" } else { "deny" },
        "db_role": principal.db_role,
        "state": principal.state,
        "grant_present": principal.grant_present,
        "claimed_roles": claimed_roles,
        "claimed_roles_used_to_allow": false,
        "reasons": reasons,
        "note": if allowed {
            "A live stored non-guest role was supplied; no token claim or grant was needed."
        } else {
            "A supplied deny rule fired; the stored role was the only role source consulted."
        },
    }))
}
