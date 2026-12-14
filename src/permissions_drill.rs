//! Wave-6 MC-17 mcps permissions drill-down core: per-tool allow/ask/deny with
//! floor locks, so a mutating tool is never reachable via auto-approve.
//!
//! Each tool carries two answers: the per-tool `decision` someone picked for
//! it, and the `floor` — the lowest permission a policy floor allows that
//! tool to rise to. The effective permission is the stricter of the two:
//!
//! * `deny` on either side wins outright. In particular a `floor` of
//!   `"deny"` locks the tool even when its `decision` is `"allow"`: an
//!   allow picked for one tool cannot override a floor that forbids it.
//! * otherwise `ask` on either side makes the effective answer `"ask"`.
//! * only `allow` on both sides is effective `"allow"`.
//!
//! A mutating tool — a `mem_` tool whose verb writes: `add`, `forget`,
//! `ingest`, `supersede`, `delete` — must never be reachable by
//! auto-approve. So when a mutating tool's effective answer is `"allow"`
//! arriving from a `floor` of `"allow"`, [`drill`] flags it by name as a
//! `floor_breach`: the floor itself opened the door to a write. Read tools
//! allowed by both sides are clean and flag nothing.
//!
//! Unknown permission words fail closed to `"deny"` in [`drill`]; [`run`]
//! rejects them by name instead. This module is pure: no files, no network,
//! no clock, no state.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt tag emitted by [`drill`] and [`run`].
pub const SCHEMA: &str = "mn-permissions-drill/1";

/// Permission that lets a tool run without asking.
pub const ALLOW: &str = "allow";
/// Permission that asks before a tool runs.
pub const ASK: &str = "ask";
/// Permission that forbids a tool outright.
pub const DENY: &str = "deny";

/// The write verbs that make a `mem_` tool mutating.
pub const MUTATING_VERBS: [&str; 5] = ["add", "forget", "ingest", "supersede", "delete"];

/// One tool's permission pair: the per-tool `decision` and the policy
/// `floor` it may not rise above. Both are one of `"allow"`, `"ask"`,
/// `"deny"` (compared trimmed and lowercased).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPerm {
    pub tool: String,
    pub decision: String,
    pub floor: String,
}

/// Normalise a permission word: trim and lowercase.
fn normalise(permission: &str) -> String {
    permission.trim().to_ascii_lowercase()
}

/// Whether a permission word is one of the three known answers.
fn known(permission: &str) -> bool {
    matches!(permission, ALLOW | ASK | DENY)
}

/// Whether `tool` mutates: it is a `mem_` tool whose verb is a write verb
/// ([`MUTATING_VERBS`]), so `mem_add_fact`, `mem_forget`, `mem_ingest`,
/// `mem_supersede` and `mem_delete` mutate while `mem_search` does not.
///
/// The verb must end the first segment after `mem_`: `mem_add` and
/// `mem_add_fact` mutate, a name that merely starts with the letters of a
/// verb does not. The comparison trims and lowercases the name.
pub fn is_mutating(tool: &str) -> bool {
    let lowered = tool.trim().to_ascii_lowercase();
    let Some(rest) = lowered.strip_prefix("mem_") else {
        return false;
    };
    MUTATING_VERBS
        .iter()
        .any(|verb| rest == *verb || rest.starts_with(&format!("{verb}_")))
}

/// The effective permission for one pair: `deny` if either side denies (or
/// is not a known word — fail closed), else `ask` if either side asks,
/// else `allow`. Floor locks therefore win over an `allow` decision.
fn effective(decision: &str, floor: &str) -> &'static str {
    if !known(decision) || !known(floor) || decision == DENY || floor == DENY {
        DENY
    } else if decision == ASK || floor == ASK {
        ASK
    } else {
        ALLOW
    }
}

/// Drill down a slice of per-tool permissions into a receipt.
///
/// Every row names its tool, normalised `decision` and `floor`, the
/// `effective` permission (see the module docs: a floor of `"deny"` locks
/// an `"allow"` decision), whether the tool `mutating`, and whether it is a
/// `floor_breach` — a mutating tool whose effective `"allow"` comes from a
/// `floor` of `"allow"`, i.e. a write reachable via auto-approve.
///
/// The receipt is `ok` only when no tool breaches: `floor_breach` (also
/// `floor_breaches`) and `flagged` list the breaching tool names, and
/// `status` is `"floor_breach"` when any breach is present, `"empty"` for
/// no tools, else `"ok"`.
pub fn drill(tools: &[ToolPerm]) -> Value {
    let mut rows: Vec<Value> = Vec::with_capacity(tools.len());
    let mut breaching: Vec<Value> = Vec::new();
    let mut locked_count = 0usize;
    for perm in tools {
        let decision = normalise(&perm.decision);
        let floor = normalise(&perm.floor);
        let effective = effective(&decision, &floor);
        let mutating = is_mutating(&perm.tool);
        let floor_locked = floor == DENY;
        if floor_locked {
            locked_count += 1;
        }
        // Auto-approve reaching a write is the breach: the tool mutates,
        // the effective answer allows it, and the floor itself allowed it.
        let floor_breach = mutating && effective == ALLOW && floor == ALLOW;
        if floor_breach {
            breaching.push(json!(perm.tool));
        }
        rows.push(json!({
            "tool": perm.tool,
            "name": perm.tool,
            "decision": decision,
            "floor": floor,
            "effective": effective,
            "effective_decision": effective,
            "mutating": mutating,
            "is_mutating": mutating,
            "floor_locked": floor_locked,
            "locked": floor_locked,
            "floor_breach": floor_breach,
            "breach": floor_breach,
            "flagged": floor_breach,
        }));
    }
    let breach_count = breaching.len();
    json!({
        "schema": SCHEMA,
        "ok": breach_count == 0,
        "status": if breach_count > 0 {
            "floor_breach"
        } else if rows.is_empty() {
            "empty"
        } else {
            "ok"
        },
        "total": rows.len(),
        "tool_count": rows.len(),
        "locked_count": locked_count,
        "breach_count": breach_count,
        "floor_breach_count": breach_count,
        "floor_breach": breaching,
        "floor_breaches": breaching,
        "flagged": breaching,
        "rows": rows,
        "tools": rows,
    })
}

/// Read the tool permissions for [`run`] from a JSON value.
///
/// Accepted item shape is an object with a `tool` (or `name`) string and
/// `decision` / `floor` permission strings. A missing `decision` or
/// `floor` defaults to `"ask"` — absence is never read as consent to
/// auto-approve — while a present but unknown permission word is an error
/// naming the tool, never silently normalised into an allow.
fn tools_from_value(value: &Value) -> Result<Vec<ToolPerm>> {
    let items = value
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("'tools' must be an array"))?;
    let mut tools = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let tool = item
            .get("tool")
            .or_else(|| item.get("name"))
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("tools[{index}] must name a 'tool' string"))?
            .to_string();
        let permission = |key: &str| -> Result<String> {
            match item.get(key) {
                None => Ok(ASK.to_string()),
                Some(raw) => {
                    let raw = raw.as_str().ok_or_else(|| {
                        anyhow::anyhow!("tools[{index}] ({tool}) '{key}' must be a string")
                    })?;
                    let normalised = normalise(raw);
                    if known(&normalised) {
                        Ok(normalised)
                    } else {
                        bail!(
                            "tools[{index}] ({tool}) '{key}' must be allow, ask, or deny, got {raw:?}"
                        )
                    }
                }
            }
        };
        let decision = permission("decision")?;
        let floor = permission("floor")?;
        tools.push(ToolPerm {
            tool,
            decision,
            floor,
        });
    }
    Ok(tools)
}

/// JSON-shaped entry point: `{"tools": [...]}` (or `"rows": [...]`, or a
/// top-level array of tool objects) drills down exactly as [`drill`] does.
/// See [`tools_from_value`] for the item shape. Shapeless input is an error
/// naming the problem, never an empty-looking clean receipt.
pub fn run(args: &Value) -> Result<Value> {
    if let Some(tools) = args.get("tools").or_else(|| args.get("rows")) {
        return Ok(drill(&tools_from_value(tools)?));
    }
    if args.is_array() {
        return Ok(drill(&tools_from_value(args)?));
    }
    bail!("permissions drill args must be a JSON object with a 'tools' array, or a tools array")
}
