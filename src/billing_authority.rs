//! Wave-6 P0-03 — billing-authority core: grade a caller-supplied actor and
//! action against the narrow money gates.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence. It is not
//! the cloud enforcement path: it opens no order, contacts no provider, moves
//! no money and reads no session. The caller supplies the actor's stored role,
//! key scope and project binding, plus the action being attempted; this module
//! only reports the verdict those supplied facts imply and names the rule that
//! refused it.
//!
//! The narrow rules mirrored here are the ones the item and its receipt name:
//! money writes and settlement are an owner act; a read-only key or a
//! project-bound key cannot write money; owner and billing may read money; and
//! billing is excluded from project and team creation. A create pass means only
//! that the billing exclusion is satisfied, not that creation is authorized.
//!
//! This module owns no files, clock, network or process. It is a pure function
//! of the JSON value passed to [`run`].

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-p0-03-billing-authority/1";

/// Note carried by an honest empty receipt.
pub const EMPTY_NOTE: &str = "No actor or action supplied: no authority decision was made.";

const ROLES: &[&str] = &["owner", "member", "guest", "billing", "admin"];
const ACTIONS: &[&str] = &[
    "money_write",
    "money_read",
    "settlement",
    "project_create",
    "team_create",
];

struct Actor<'a> {
    role: &'a str,
    key_scope: Option<&'a str>,
    key_bound: bool,
}

/// Parse one caller-supplied actor. A missing or null `actor` or `action` means
/// no evidence and yields an honest empty receipt; a malformed one is an error.
fn evidence_from(args: &Value) -> Result<Option<(Actor<'_>, &str)>> {
    let raw = match (args.get("actor"), args.get("action")) {
        (None | Some(Value::Null), _) | (_, None | Some(Value::Null)) => return Ok(None),
        (Some(actor), Some(action)) => (actor, action),
    };
    let role = raw
        .0
        .get("role")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("billing authority needs an actor 'role'"))?;
    if !ROLES.contains(&role) {
        bail!("billing authority actor role is not one of the declared roles");
    }
    let key_scope = match raw.0.get("key_scope") {
        None | Some(Value::Null) => None,
        Some(scope)
            if scope
                .as_str()
                .is_some_and(|s| matches!(s, "read" | "write")) =>
        {
            scope.as_str()
        }
        Some(_) => bail!("billing authority 'key_scope' must be read, write or null"),
    };
    let key_bound = raw
        .0
        .get("key_bound")
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow!("billing authority needs a boolean 'key_bound'"))?;
    let action = raw
        .1
        .as_str()
        .ok_or_else(|| anyhow!("billing authority 'action' must be a string"))?;
    if !ACTIONS.contains(&action) {
        bail!("billing authority action is not one of the declared actions");
    }
    Ok(Some((
        Actor {
            role,
            key_scope,
            key_bound,
        },
        action,
    )))
}

/// Grade one supplied actor/action pair and return an authority receipt.
///
/// `args` is an object with an `actor` object (`role`, `key_scope`,
/// `key_bound`) and an `action` string. Absence of either yields an honest
/// empty receipt. `money_write` and `settlement` allow only an unbound owner
/// with a write-capable or session credential; `money_read` grades the role
/// cap only (a read-only key is not capped on reads); create actions check
/// only the billing exclusion. Every refused case carries named reasons.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("billing authority args must be a JSON object");
    }
    let Some((actor, action)) = evidence_from(args)? else {
        return Ok(json!({
            "schema": SCHEMA,
            "status": "empty",
            "empty": true,
            "green": false,
            "decision": null,
            "action": null,
            "role": null,
            "reasons": [],
            "note": EMPTY_NOTE,
        }));
    };

    let mut reasons: Vec<&'static str> = Vec::new();
    match action {
        "money_write" | "settlement" => {
            if actor.role != "owner" {
                reasons.push(if actor.role == "billing" {
                    "billing_cannot_write_money"
                } else {
                    "role_not_owner"
                });
            }
            if actor.key_scope == Some("read") {
                reasons.push("read_only_key");
            }
            if actor.key_bound {
                reasons.push("bound_key");
            }
        }
        "money_read" => {
            if !matches!(actor.role, "owner" | "billing") {
                reasons.push("role_not_a_money_reader");
            }
        }
        "project_create" | "team_create" => {
            if actor.role == "billing" {
                reasons.push("billing_excluded_from_create");
            }
        }
        _ => bail!("invalid_state_invariant: action was not a declared action"),
    }

    let allowed = reasons.is_empty();
    let note = match action {
        "money_write" | "settlement" => {
            "Only a supplied unbound owner with a write-capable credential passed; no money moved."
        }
        "money_read" => {
            "Only the role cap was graded; key binding and scope are not graded on reads here."
        }
        _ => "Pass means only the billing exclusion is satisfied; it is not creation authority.",
    };
    Ok(json!({
        "schema": SCHEMA,
        "status": if allowed { "pass" } else { "refusal" },
        "empty": false,
        "green": allowed,
        "decision": if allowed { "allow" } else { "deny" },
        "action": action,
        "role": actor.role,
        "key_scope": actor.key_scope,
        "key_bound": actor.key_bound,
        "reasons": reasons,
        "note": note,
    }))
}
