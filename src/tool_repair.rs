//! Wave-6 F22 — autonomous tool repair: propose a canary-verified, human-approved
//! adapter for a broken or drifted tool.
//!
//! The machine detects, classifies, drafts and proves; a named human approves.
//! This module is deliberately data-only. [`propose`] drafts a declarative
//! adapter shim (never a program, never a shell line); [`run`] is the single
//! gate that can turn that draft into an approved receipt, and it never
//! installs, applies or writes anything. A proposal is bound to a digest of
//! the two definitions it was drafted from, so a third change invalidates it.
//!
//! Two gates are load-bearing and are recorded on every receipt:
//!
//! * **Canary.** A draft is `not-run` until a sandboxed observation with at
//!   least two launches (`observed-clean`) is supplied through [`run`]. A
//!   single launch cannot rule out a sleeper, so it never makes a proposal
//!   ready. No enforcement backend means no observation and no claim of
//!   safety.
//! * **Human hash approval.** Approval needs a named human and a typed hash
//!   prefix that matches the proposal digest. Model, server, agent and other
//!   machine principals are refused: a suspect definition cannot approve its
//!   own repair.
//!
//! Even after both gates pass the result is `approved-pending-human-apply`:
//! `applied` and `installed` stay false. Application is a separate, human
//! action outside this module.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Declared schema of the receipt document.
pub const SCHEMA: &str = "mn-tool-repair/1";

/// Minimum number of hex characters a human types to approve a proposal.
pub const HASH_PREFIX_LEN: usize = 8;

/// A canary must be observed on at least two launches (sleeper check).
const CANARY_MIN_LAUNCHES: u64 = 2;

/// Principals that may never approve a repair: no model/server self-approval.
const MACHINE_PRINCIPALS: [&str; 5] = ["model", "server", "agent", "auto", "system"];

/// Deterministic, dependency-free FNV-1a 64-bit digest, hex encoded.
///
/// A field separator is folded in after each part so `("ab", "c")` and
/// `("a", "bc")` cannot collide. This is a binding digest for the receipt,
/// not a signature: it detects accidental drift, not a forging adversary.
fn digest(parts: &[&str]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in part.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// A required string field, named in the error when absent or of the wrong
/// type. No plausible default is ever substituted.
fn required_str<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing or non-string '{key}'"))
}

/// Draft a declarative adapter proposal for `broken` → `candidate`.
///
/// The returned value is data only: a canary is `not-run`, approval is
/// `pending`, and `auto_install` / `applied` are false. Nothing is written,
/// spawned or contacted. [`run`] is the only path that advances the draft.
pub fn propose(broken: &str, candidate: &str) -> Value {
    let spec_hash = digest(&[SCHEMA, broken, candidate]);
    let proposal_hash = digest(&[SCHEMA, broken, candidate, &spec_hash]);
    json!({
        "schema": SCHEMA,
        "broken": broken,
        "candidate": candidate,
        "remedy": {
            "kind": "R2-adapter-shim",
            "declarative": true,
            "executable_code": false,
            "spec": {
                "source": broken,
                "target": candidate,
                "mapping": "declarative-rename",
            },
            "spec_hash": spec_hash,
        },
        "canary": {
            "required": true,
            "verdict": "not-run",
            "status": "not-run",
            "launches": 0,
            "ready": false,
            "reason": "canary verification is required before a proposal is ready",
        },
        "approval": {
            "required": true,
            "kind": "named-human-hash-prefix",
            "approver": Value::Null,
            "hash_prefix": Value::Null,
            "status": "pending",
        },
        "auto_install": false,
        "applied": false,
        "status": "draft",
        "proposal_hash": proposal_hash,
        "note": "Data only. Never installs, applies or approves on its own.",
    })
}

/// Validate a proposal and return its receipt.
///
/// Two input shapes are accepted:
///
/// * a bare proposal (the output of [`propose`]) — it is validated and
///   returned with canary `not-run` and approval `pending`; no observation or
///   approval can be smuggled in by adding fields to a bare proposal;
/// * an envelope `{ "proposal": …, "canary": …, "approve": … }` — `canary`
///   is an observation (`verdict`, `launches`) and `approve` is a human
///   decision (`approver`, `hash_prefix`).
///
/// Security-relevant fields are rebuilt from scratch here, so a tampered
/// `canary.ready` or `approval.status` on the draft cannot survive the gate.
pub fn run(args: &Value) -> Result<Value> {
    // Only an object carrying a proposal_hash is treated as an envelope. A
    // bare proposal's own `canary` field is never read back as an observation.
    let wrapped = args
        .get("proposal")
        .filter(|p| p.get("proposal_hash").is_some());
    let envelope = wrapped.is_some();
    let proposal = wrapped.unwrap_or(args);
    let canary_observation = if envelope { args.get("canary") } else { None };
    let approval_input = if envelope { args.get("approve") } else { None };

    let broken = required_str(proposal, "broken")?;
    let candidate = required_str(proposal, "candidate")?;
    let stored_hash = required_str(proposal, "proposal_hash")?;

    // Binding: recompute from the definitions and refuse a stale or mutated
    // proposal. The spec hash is checked separately so a changed spec cannot
    // be relabelled without failing.
    let spec_hash = digest(&[SCHEMA, broken, candidate]);
    let expected_hash = digest(&[SCHEMA, broken, candidate, &spec_hash]);
    if stored_hash != expected_hash {
        bail!("tool-repair proposal binding is invalid: proposal_hash does not match its fields");
    }
    let stored_spec = proposal
        .get("remedy")
        .and_then(|remedy| required_str(remedy, "spec_hash").ok());
    if stored_spec != Some(spec_hash.as_str()) {
        bail!("tool-repair proposal binding is invalid: spec_hash does not match its definition");
    }

    let mut result = proposal.clone();

    // Canary is authoritative here: the draft's own canary fields are ignored.
    let mut canary = json!({
        "required": true,
        "verdict": "not-run",
        "status": "not-run",
        "launches": 0,
        "ready": false,
        "reason": "canary verification is required before a proposal is ready",
    });
    let mut ready = false;
    if let Some(observation) = canary_observation {
        let verdict = required_str(observation, "verdict")?;
        let launches = observation
            .get("launches")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        match verdict {
            "observed-clean" if launches >= CANARY_MIN_LAUNCHES => {
                canary["verdict"] = json!("observed-clean");
                canary["status"] = json!("observed");
                canary["launches"] = json!(launches);
                canary["ready"] = json!(true);
                canary["reason"] = json!("sandboxed canary clean over at least two launches");
                ready = true;
            }
            "observed-clean" => {
                canary["verdict"] = json!("observed-under-canary");
                canary["status"] = json!("observed");
                canary["launches"] = json!(launches);
                canary["reason"] =
                    json!("canary needs at least two launches to rule out a sleeper");
            }
            other => {
                canary["verdict"] = json!(other);
                canary["status"] = json!("observed");
                canary["launches"] = json!(launches);
                canary["reason"] = json!("canary did not pass; proposal cannot be ready");
            }
        }
    }

    // Approval is authoritative here too, and can only follow a passing canary.
    let mut approval = json!({
        "required": true,
        "kind": "named-human-hash-prefix",
        "approver": Value::Null,
        "hash_prefix": Value::Null,
        "status": "pending",
    });
    if let Some(decision) = approval_input {
        if !ready {
            bail!("canary verification is required before a repair can be approved");
        }
        let approver = required_str(decision, "approver")?;
        let approver_lower = approver.to_ascii_lowercase();
        if approver.trim().is_empty() || MACHINE_PRINCIPALS.contains(&approver_lower.as_str()) {
            bail!(
                "human hash approval required: approver must be a named human, not a machine principal"
            );
        }
        let prefix = required_str(decision, "hash_prefix")?;
        if prefix.len() < HASH_PREFIX_LEN {
            bail!(
                "human hash approval required: hash_prefix must be at least {HASH_PREFIX_LEN} hex characters"
            );
        }
        if !stored_hash
            .to_ascii_lowercase()
            .starts_with(&prefix.to_ascii_lowercase())
        {
            bail!("human hash approval required: hash_prefix does not match this proposal");
        }
        approval["status"] = json!("approved");
        approval["approver"] = json!(approver);
        approval["hash_prefix"] = json!(prefix);
    }

    result["canary"] = canary;
    result["approval"] = approval;
    result["ready"] = json!(ready);
    result["auto_install"] = json!(false);
    result["applied"] = json!(false);
    result["installed"] = json!(false);
    result["status"] = json!(if approval_input.is_some() {
        "approved-pending-human-apply"
    } else {
        "draft-verified"
    });
    result["action"] = json!(if approval_input.is_some() {
        "proposal-approved-not-installed"
    } else {
        "proposal-checked-not-installed"
    });
    Ok(result)
}
