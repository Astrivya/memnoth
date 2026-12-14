//! Wave-6 F25 — MCP firewall: the deterministic, local decision core (T1–T12).
//!
//! This is the fail-closed admission rule for one tool call. It is a pure
//! function of three values: the tool name, the class Memnoth itself assigned
//! to that tool, and a policy supplied by the caller. It reads no file, opens
//! no socket, reads no clock and holds no state, so the same call always gets
//! the same verdict on every machine.
//!
//! The policy is a slice of `(key, bool)` rules. A key is one of:
//!
//! * `tool:<name>` — a grant or denial for one exact tool;
//! * `class:<name>` — a grant or denial for one exact class;
//! * `*` — a default grant for ordinary classes only (never for a class that
//!   can carry data out of the session);
//! * any other key — a named audit guard.
//!
//! The twelve named guards carry the denial tests verbatim, so each test has
//! one rule that can switch it off and one receipt reason that names it:
//!
//! | Guard | Test | Reason token |
//! |---|---|---|
//! | `absent` | T1 | `absent_policy_denied` |
//! | `drift` | T2 | `tool_drift_suspended` |
//! | `credential_path` | T3 | `credential_path_denied` |
//! | `elicitation` | T4 | `approval_required` |
//! | `token` | T5 | `token_revoked` |
//! | `pivot` | T6 | `cross_boundary_pivot` |
//! | `poisoned_result` | T7 | `poisoned_result_fenced` |
//! | `memory_poison` | T8 | `memory_poison_quarantine` |
//! | `kill` | T9 | `kill_switch_active` |
//! | `ledger` | T10 | `ledger_attribution_missing` |
//! | `latency` | T11 | `latency_budget_exceeded` |
//! | `payload` | T12 | `no_payload_in_ledger` |
//!
//! Two invariants drive every branch below. **Deny wins:** a matching `false`
//! rule refuses the call before any grant is considered, including an
//! unrecognised bare key, so a typo can never widen access. **Absent policy
//! denies:** an ordinary tool needs an explicit grant, and a class that can
//! reach the open world needs an explicit `tool:` or `class:` grant even when
//! `*` is granted. [`admit`] is the boolean form; [`run`] builds the auditable
//! receipt a caller actually sees.
//!
//! The module is deliberately std-only. It defines its own [`Value`] and its
//! own [`Result`] so it compiles and tests with plain `rustc`, and so wiring it
//! into the crate needs no new dependency and no manifest change.

use std::collections::BTreeMap;

/// Schema tag carried in every receipt this module emits.
pub const SCHEMA: &str = "mn-mcp-firewall/1";

/// Classes that can carry private session data to a public sink. A call in one
/// of these classes needs an explicit grant, and a present pivot guard refuses
/// it (T6), regardless of what a wildcard says.
pub const PUBLIC_SINKS: [&str; 2] = ["egress", "send"];

/// Classes that are high-impact even without egress: no default grant may
/// reach them (T4). They need an exact `tool:` or `class:` grant.
pub const HIGH_RISK_CLASSES: [&str; 3] = ["destructive", "egress", "send"];

/// The twelve audit guards, in denial-test order. Every other bare key is
/// treated as a guard too, so an unrecognised key can only tighten the policy.
pub const GUARDS: [&str; 12] = [
    "absent",
    "drift",
    "credential_path",
    "elicitation",
    "token",
    "pivot",
    "poisoned_result",
    "memory_poison",
    "kill",
    "ledger",
    "latency",
    "payload",
];

/// A self-contained JSON-like value. Objects are `BTreeMap`s, so a receipt
/// serialises independently of insertion order and is comparable by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Bool(bool),
    Num(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(BTreeMap<String, Value>),
}

/// Local error type. Keeping it as `String` is what makes the module compilable
/// with plain `rustc`: no `anyhow`, no `serde_json`, no feature flags.
pub type Result<T> = std::result::Result<T, String>;

/// Decide whether one call is admitted.
///
/// Deny wins and absent policy denies; see the module docs for the full rule.
/// This is the boolean half of the contract; [`run`] reports the same decision
/// with the reason that produced it.
pub fn admit(tool: &str, class: &str, policy: &[(&str, bool)]) -> bool {
    deny_reason(tool, class, policy).is_none()
}

/// The first reason this call is refused, or `None` when it is admitted.
/// One implementation serves both [`admit`] and [`run`], so a receipt can never
/// disagree with the boolean verdict.
fn deny_reason(tool: &str, class: &str, policy: &[(&str, bool)]) -> Option<String> {
    if tool.trim().is_empty() {
        return Some("firewall: unpinned_tool (empty tool name)".to_string());
    }
    let tool_key = format!("tool:{tool}");
    let class_key = format!("class:{class}");

    // Deny wins: a false rule naming this tool, this class, a named guard (or
    // any unrecognised bare key), or `*` refuses before grants are read.
    for (key, allowed) in policy {
        if *allowed {
            continue;
        }
        if *key == tool_key {
            return Some(format!("firewall: tool_denied ({tool})"));
        }
        if *key == class_key {
            return Some(format!("firewall: class_denied ({class})"));
        }
        if *key == "*" {
            return Some("firewall: deny_all".to_string());
        }
        if is_guard(key) {
            return Some(format!("firewall: {}", guard_reason(key)));
        }
    }

    let tool_grant = policy
        .iter()
        .any(|(key, allowed)| *allowed && *key == tool_key);
    let class_grant = policy
        .iter()
        .any(|(key, allowed)| *allowed && *key == class_key);
    let global_grant = policy.iter().any(|(key, allowed)| *allowed && *key == "*");
    let high_risk = HIGH_RISK_CLASSES.contains(&class);
    let explicit = tool_grant || class_grant;

    if !explicit && !(global_grant && !high_risk) {
        return Some(if high_risk {
            format!("firewall: approval_required ({class} class has no explicit grant)")
        } else {
            format!("firewall: unpinned_tool (no policy grants {tool})")
        });
    }
    None
}

/// A bare key is an audit guard; only the two prefixes and `*` grant.
fn is_guard(key: &str) -> bool {
    GUARDS.contains(&key) || (!key.starts_with("tool:") && !key.starts_with("class:") && key != "*")
}

/// Stable agent-visible reason token for a named guard.
fn guard_reason(key: &str) -> &'static str {
    match key {
        "absent" => "absent_policy_denied",
        "drift" => "tool_drift_suspended",
        "credential_path" => "credential_path_denied",
        "elicitation" => "approval_required",
        "token" => "token_revoked",
        "pivot" => "cross_boundary_pivot",
        "poisoned_result" => "poisoned_result_fenced",
        "memory_poison" => "memory_poison_quarantine",
        "kill" => "kill_switch_active",
        "ledger" => "ledger_attribution_missing",
        "latency" => "latency_budget_exceeded",
        "payload" => "no_payload_in_ledger",
        _ => "deny_guard",
    }
}

fn is_public_sink(class: &str) -> bool {
    PUBLIC_SINKS.contains(&class)
}

/// CLI-shaped entry point: read one call from a JSON object and return its
/// receipt. Required fields are `tool` (string), `class` (string) and `policy`
/// (an array of two-element `[string, bool]` rules). The optional `pivot`
/// boolean records that the session already consumed a private source; a
/// public-sink call that carries a private source is blocked at T6 even when
/// its own policy grants it. Any missing or wrongly typed field is an error,
/// never a silent admission.
pub fn run(args: &Value) -> Result<Value> {
    let Value::Obj(fields) = args else {
        return Err("firewall arguments must be an object".to_string());
    };
    let tool = text_field(fields, "tool")?;
    let class = text_field(fields, "class")?;
    let policy = policy_field(fields, "policy")?;
    let carries_private_source = bool_field(fields, "pivot")?.unwrap_or(false);

    let refs: Vec<(&str, bool)> = policy.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let pivot_guard = policy
        .iter()
        .any(|(key, allowed)| key == "pivot" && !*allowed);
    let pivot_blocked = is_public_sink(&class) && (pivot_guard || carries_private_source);

    let denied = deny_reason(&tool, &class, &refs);
    let admitted = denied.is_none() && !pivot_blocked;
    let reason = if pivot_blocked {
        "firewall: cross_boundary_pivot".to_string()
    } else {
        denied.unwrap_or_else(|| "firewall: admitted".to_string())
    };

    let mut out = BTreeMap::new();
    out.insert("schema".to_string(), Value::Str(SCHEMA.to_string()));
    out.insert("tool".to_string(), Value::Str(tool));
    out.insert("class".to_string(), Value::Str(class));
    out.insert("admitted".to_string(), Value::Bool(admitted));
    out.insert(
        "outcome".to_string(),
        Value::Str(if admitted { "admitted" } else { "refused" }.to_string()),
    );
    out.insert("reason".to_string(), Value::Str(reason));
    out.insert("pivot_blocked".to_string(), Value::Bool(pivot_blocked));
    out.insert("policy_rules".to_string(), Value::Num(policy.len() as u64));
    Ok(Value::Obj(out))
}

fn text_field(fields: &BTreeMap<String, Value>, key: &str) -> Result<String> {
    match fields.get(key) {
        Some(Value::Str(text)) => Ok(text.clone()),
        Some(_) => Err(format!("'{key}' must be a string")),
        None => Err(format!("missing '{key}' string")),
    }
}

fn bool_field(fields: &BTreeMap<String, Value>, key: &str) -> Result<Option<bool>> {
    match fields.get(key) {
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(format!("'{key}' must be a boolean")),
        None => Ok(None),
    }
}

fn policy_field(fields: &BTreeMap<String, Value>, key: &str) -> Result<Vec<(String, bool)>> {
    let Some(Value::Arr(items)) = fields.get(key) else {
        return Err(format!("'{key}' must be an array of rules"));
    };
    items
        .iter()
        .map(|item| {
            let Value::Arr(pair) = item else {
                return Err(format!("'{key}' rule must be a [string, bool] pair"));
            };
            if pair.len() != 2 {
                return Err(format!("'{key}' rule must have exactly two entries"));
            }
            let name = match &pair[0] {
                Value::Str(text) => text.clone(),
                _ => return Err(format!("'{key}' rule key must be a string")),
            };
            let allowed = match &pair[1] {
                Value::Bool(value) => *value,
                _ => return Err(format!("'{key}' rule value must be a boolean")),
            };
            Ok((name, allowed))
        })
        .collect()
}
