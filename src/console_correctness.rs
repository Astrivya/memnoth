//! Console/web correctness pack (F154): switch-org fix-or-hide, transcript
//! visibility narrowing, and audit-read auditing.
//!
//! Three console behaviours, one pure decision module:
//!
//! * **Switch-org is shown only when both lanes verify.** The console route
//!   and the CLI lane behind it must both respond. One lane answering is not
//!   evidence the other works, so a partial success hides the control with a
//!   named reason instead of offering a switch that only half exists.
//! * **A private transcript is hidden from other roles.** Only the `owner`
//!   role sees a transcript marked private; `admin`, `member`, `guest` and
//!   every other role are other roles for this purpose. A transcript that is
//!   not private stays visible to any named role. No role at all sees nothing.
//! * **Reading is audited, including a denied read.** Every [`run`] receipt
//!   carries an `audit_read` block recording the role, the privacy flag, the
//!   visibility outcome and the switch-org decision. A hidden transcript
//!   leaves a `deny` row rather than no row, so the audit trail has no hole
//!   where a refused read happened.
//!
//! Pure: no files, no network, no clock, no model. The caller supplies the
//! two lane probe results and the viewer's authenticated role; this module
//! authenticates nobody and makes no claim about either lane beyond the
//! probe results it is handed.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-console-correctness/1";

/// Action recorded in the `audit_read` block of every receipt.
pub const AUDIT_ACTION: &str = "console.read";

/// Decide whether the switch-org control stays visible: `"keep"` only when
/// both the route lane and the CLI lane respond.
///
/// Any other combination hides the control and says which lane failed:
/// `"hide: route lane does not respond"`, `"hide: cli lane does not
/// respond"`, or `"hide: neither route nor cli lane responds"`. The string
/// after the prefix is the reason a caller shows instead of the control.
pub fn switch_org_decision(route_responds: bool, cli_responds: bool) -> &'static str {
    match (route_responds, cli_responds) {
        (true, true) => "keep",
        (false, true) => "hide: route lane does not respond",
        (true, false) => "hide: cli lane does not respond",
        (false, false) => "hide: neither route nor cli lane responds",
    }
}

/// Normalize a role name the way the org surface does: trimmed, lowercased.
fn normalized_role(role: &str) -> String {
    role.trim().to_ascii_lowercase()
}

/// Whether `role` may see a transcript, given `target_private_to_role`.
///
/// `target_private_to_role` is true when the transcript is marked private —
/// restricted away from other roles. A private transcript is visible only to
/// the `owner` role; admin, member, guest and any other role are hidden from
/// it. A transcript that is not private is visible to any named role. An
/// empty role sees nothing either way: no role is not a role that may read.
pub fn visible_transcript(role: &str, target_private_to_role: bool) -> bool {
    let role = normalized_role(role);
    if role.is_empty() {
        return false;
    }
    if !target_private_to_role {
        return true;
    }
    role == "owner"
}

/// Read a required boolean field. Missing or wrongly typed is an error, not
/// a default: an unprobed lane must not be assumed to respond, and an
/// unmarked transcript must not be assumed public.
fn bool_field(args: &Value, name: &str) -> Result<bool> {
    args.get(name)
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow!("missing '{name}' boolean"))
}

/// CLI-shaped entry point: read `route_responds`, `cli_responds`, `role` and
/// `target_private_to_role` from a JSON object and return the receipt.
///
/// The receipt states the switch-org decision and its reason, the transcript
/// visibility outcome, and an `audit_read` block recording this read — a
/// denied visibility is recorded as `decision: "deny"`, never omitted.
pub fn run(args: &Value) -> Result<Value> {
    let route_responds = bool_field(args, "route_responds")?;
    let cli_responds = bool_field(args, "cli_responds")?;
    let role_raw = args
        .get("role")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'role' string"))?;
    let target_private_to_role = bool_field(args, "target_private_to_role")?;

    let role = normalized_role(role_raw);
    let decision = switch_org_decision(route_responds, cli_responds);
    let kept = decision == "keep";
    let reason = if kept {
        "both route and cli lanes respond"
    } else {
        decision.strip_prefix("hide: ").unwrap_or(decision)
    };
    let visible = visible_transcript(&role, target_private_to_role);

    Ok(json!({
        "schema": SCHEMA,
        "switch_org": decision,
        "switch_org_kept": kept,
        "switch_org_reason": reason,
        "route_responds": route_responds,
        "cli_responds": cli_responds,
        "role": role,
        "target_private_to_role": target_private_to_role,
        "transcript_visible": visible,
        "audit_read": {
            "recorded": true,
            "action": AUDIT_ACTION,
            "actor_role": role,
            "target_private_to_role": target_private_to_role,
            "transcript_visible": visible,
            "switch_org": decision,
            "decision": if visible { "allow" } else { "deny" },
        },
    }))
}
