//! Wave-6 F113 — Client interop handshake core for driving an external agent.
//!
//! The handshake is pure: no network, no files, no clock. An external
//! agent is attached only when the offered protocol is exactly `acp/1`
//! and the policy check passed. Every other offer is refused by name in
//! the receipt, so a caller can see which gate failed instead of
//! receiving a bare `false`.
//!
//! Agent names are input data only. This module hard-codes no list of
//! acceptable agents: an empty or blank agent is an unknown agent and
//! is refused, and any non-empty name is carried through verbatim.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-acp-handshake/1";

/// The only protocol string this handshake accepts.
pub const SUPPORTED_PROTOCOL: &str = "acp/1";

/// One handshake offer from an external agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handshake {
    /// Name of the external agent, as supplied by the caller.
    pub agent: String,
    /// Protocol the external agent offers.
    pub protocol: String,
    /// Whether the policy check for this agent passed.
    pub policy_ok: bool,
}

/// Attach an external agent under policy, or refuse by name.
///
/// `attached` is true only when `protocol` is exactly [`SUPPORTED_PROTOCOL`],
/// `policy_ok` is true, and `agent` is non-blank. Otherwise the receipt
/// is a refusal: `refusal` names each failed gate (`unknown_agent`,
/// `wrong_protocol`, `policy_not_ok`) and `reason` states them in words,
/// including the protocol that was expected. The receipt always carries
/// the offered `agent`, `protocol` and `policy_ok` verbatim.
pub fn attach(h: &Handshake) -> Value {
    let mut refusals: Vec<&str> = Vec::new();
    if h.agent.trim().is_empty() {
        refusals.push("unknown_agent");
    }
    if h.protocol != SUPPORTED_PROTOCOL {
        refusals.push("wrong_protocol");
    }
    if !h.policy_ok {
        refusals.push("policy_not_ok");
    }

    let attached = refusals.is_empty();
    let (status, refusal, reason) = if attached {
        (
            "attached",
            Value::Null,
            "protocol acp/1 and policy check passed; external agent attached".to_string(),
        )
    } else {
        let named = refusals.join(",");
        let mut words: Vec<String> = Vec::new();
        if refusals.contains(&"unknown_agent") {
            words.push("unknown agent (empty agent name)".to_string());
        }
        if refusals.contains(&"wrong_protocol") {
            words.push(format!(
                "wrong protocol '{}' (expected '{}')",
                h.protocol, SUPPORTED_PROTOCOL
            ));
        }
        if refusals.contains(&"policy_not_ok") {
            words.push("policy check did not pass".to_string());
        }
        (
            "refused",
            json!(named),
            format!("handshake refused: {}", words.join("; ")),
        )
    };

    json!({
        "schema": SCHEMA,
        "agent": h.agent,
        "protocol": h.protocol,
        "policy_ok": h.policy_ok,
        // Filled in by `run` from its input; `attach` has no receipt id.
        "policy_receipt_id": Value::Null,
        "attached": attached,
        "status": status,
        "refusal": refusal,
        "refusals": refusals,
        "reason": reason,
    })
}

/// Read an optional string field, refusing a present non-string value.
fn optional_string(args: &Value, key: &str) -> Result<Option<String>> {
    match args.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(|s| Some(s.to_string()))
            .ok_or_else(|| anyhow!("'{key}' must be a string")),
    }
}

/// CLI-shaped entry point: read a handshake offer from a JSON object and
/// return the [`attach`] receipt.
///
/// Accepted keys are `agent`, `protocol`, `policy_ok` (or `policyOk`) and
/// `policy_receipt_id` (or `policyReceiptId`). Missing fields fail closed
/// rather than erroring: an absent agent is refuseable as `unknown_agent`,
/// an absent protocol as `wrong_protocol`, and an absent `policy_ok` as
/// `policy_not_ok`. The returned receipt carries the `policy_receipt_id`
/// from the input verbatim (null when none was supplied), attached or
/// refused. Errors only when the input is not an object or a present
/// field has the wrong type.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        return Err(anyhow!("acp handshake arguments must be an object"));
    }

    let agent = optional_string(args, "agent")?.unwrap_or_default();
    let protocol = optional_string(args, "protocol")?.unwrap_or_default();
    let policy_receipt_id = match optional_string(args, "policy_receipt_id")? {
        Some(id) => Some(id),
        None => optional_string(args, "policyReceiptId")?,
    };

    let policy_raw = args.get("policy_ok").or_else(|| args.get("policyOk"));
    let policy_ok = match policy_raw {
        None => false,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| anyhow!("'policy_ok' must be a boolean"))?,
    };

    let handshake = Handshake {
        agent,
        protocol,
        policy_ok,
    };
    let mut receipt = attach(&handshake);
    receipt["policy_receipt_id"] = match &policy_receipt_id {
        Some(id) => json!(id),
        None => Value::Null,
    };
    Ok(receipt)
}
