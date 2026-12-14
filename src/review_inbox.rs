//! Wave-6 F102 — review inbox: approve, decline and undo inferred memories.
//!
//! An inferred memory is a claim nobody stated: a reflection, a consolidation
//! derive, a child-agent proposal, or a low-confidence extraction. It lands in
//! this inbox as `Pending` and is invisible to recall until a person decides.
//! This module is the pure decision core: an inbox arrives as a value and a
//! receipt leaves as a value. It reads no files, opens no vault, touches no
//! network and holds no state between calls.
//!
//! # Vocabulary
//!
//! `Pending` means "awaiting a person"; `Approved` means "the claim is now a
//! belief"; `Declined` means "the claim was rejected as a claim". Declining a
//! claim never deletes the memories it was derived from — that is a separate
//! graded-forget operation, not a triage side effect.
//!
//! # Actions
//!
//! * Approve moves `Pending -> Approved` and the claim becomes a belief.
//! * Decline moves `Pending -> Declined`; no belief is created.
//! * Undo appends a reversing receipt and returns the row to `Pending`: the
//!   prior belief before any decision. It never edits the decision it reverses;
//!   re-deciding after an undo is a fresh approve or decline with its own
//!   receipt.
//!
//! A row that is already decided is not silently overwritten: a second decide
//! returns an `already_decided` receipt naming the decision already recorded.
//! An unknown id returns `not_found`. Both are receipts, not exceptions, so a
//! caller can report the outcome without guessing.
//!
//! # Integration left to the parent task (this file does not edit those files)
//!   * `src/lib.rs`: `pub mod review_inbox;`
//!   * `src/cli.rs`: a hidden verb carrying a `Value` argument object
//!   * `src/commands.rs`: call `review_inbox::run(&args)?` and put the receipt
//!     in the verb's JSON answer
//!   * persist the returned inbox: `run` mutates only a local copy parsed from
//!     the arguments.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-review-inbox/1";

/// Where an inferred memory sits in the personal review queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// Awaiting a person. Nothing is believed yet.
    Pending,
    /// Approved: the claim has become a belief.
    Approved,
    /// Declined: the claim was rejected; its parents are untouched.
    Declined,
}

impl Disposition {
    /// The word stored in the inbox and written into receipts.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Declined => "declined",
        }
    }

    /// Parse a stored label. Exact match: a padded or mis-cased label names no
    /// state, so a typo in a stored inbox cannot quietly become a belief.
    pub fn from_label(label: &str) -> Result<Self> {
        match label {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "declined" => Ok(Self::Declined),
            _ => Err(anyhow!("unknown review disposition: {label}")),
        }
    }
}

impl std::fmt::Display for Disposition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Render the inbox as a JSON array, in order.
///
/// Every row carries its id and state: a decided row is not dropped, because a
/// declined claim stays auditable until its caller expires it.
pub fn render_inbox(inbox: &[(String, Disposition)]) -> Value {
    Value::Array(
        inbox
            .iter()
            .map(|(id, disposition)| json!({"id": id, "disposition": disposition.as_str()}))
            .collect(),
    )
}

/// Decide one inferred memory: approve it into a belief, or decline the claim.
///
/// The matching row is changed only when it is `Pending`. A missing id and a
/// row that was already decided both return a receipt that says so, rather
/// than a panic or a silent overwrite. The receipt carries the resulting inbox
/// alongside the transition, so a caller can persist exactly what it decided.
pub fn decide(inbox: &mut [(String, Disposition)], id: &str, approve: bool) -> Value {
    let action = if approve { "approve" } else { "decline" };
    let effect = if approve {
        "inferred memory approved: the claim is now a belief"
    } else {
        "inferred memory declined: no belief written, parents untouched"
    };
    let Some((_, current)) = inbox.iter_mut().find(|(candidate, _)| candidate == id) else {
        return json!({
            "schema": SCHEMA,
            "action": action,
            "id": id,
            "found": false,
            "status": "not_found",
            "reason": "no inferred memory with this id is in the inbox",
            "inbox": render_inbox(inbox),
        });
    };
    if *current != Disposition::Pending {
        return json!({
            "schema": SCHEMA,
            "action": action,
            "id": id,
            "found": true,
            "status": "already_decided",
            "reason": format!("this inferred memory is already {current}"),
            "from": current.as_str(),
            "to": current.as_str(),
            "applied": false,
            "rejected": false,
            "inbox": render_inbox(inbox),
        });
    }
    let from = *current;
    let to = if approve {
        Disposition::Approved
    } else {
        Disposition::Declined
    };
    *current = to;
    json!({
        "schema": SCHEMA,
        "action": action,
        "id": id,
        "found": true,
        "status": "decided",
        "from": from.as_str(),
        "to": to.as_str(),
        "applied": approve,
        "rejected": !approve,
        "effect": effect,
        "inbox": render_inbox(inbox),
    })
}

/// Undo the last decision on one card, restoring the prior belief.
///
/// An approval returns to `Pending`, so the claim stops being a belief; a
/// decline returns to `Pending`, so the claim can be decided again. The receipt
/// names the decision it reverses and appends a new entry — it never rewrites
/// the decision it reverses. A card that is still `Pending` has no decision to
/// undo and is reported as a named no-op.
pub fn undo(inbox: &mut [(String, Disposition)], id: &str) -> Value {
    let Some((_, current)) = inbox.iter_mut().find(|(candidate, _)| candidate == id) else {
        return json!({
            "schema": SCHEMA,
            "action": "undo",
            "id": id,
            "found": false,
            "status": "not_found",
            "reason": "no inferred memory with this id is in the inbox",
            "inbox": render_inbox(inbox),
        });
    };
    let prior = *current;
    let reversed = match prior {
        Disposition::Pending => {
            return json!({
                "schema": SCHEMA,
                "action": "undo",
                "id": id,
                "found": true,
                "status": "nothing_to_undo",
                "reason": "this inferred memory is still pending; no decision to reverse",
                "from": Disposition::Pending.as_str(),
                "to": Disposition::Pending.as_str(),
                "restored": false,
                "inbox": render_inbox(inbox),
            });
        }
        Disposition::Approved => "approve",
        Disposition::Declined => "decline",
    };
    *current = Disposition::Pending;
    json!({
        "schema": SCHEMA,
        "action": "undo",
        "id": id,
        "found": true,
        "status": "undone",
        "reversed": reversed,
        "from": prior.as_str(),
        "to": Disposition::Pending.as_str(),
        "restored": true,
        "reason": format!("reversed {reversed}: the inference is pending again and invisible to recall"),
        "inbox": render_inbox(inbox),
    })
}

fn parse_inbox(args: &Value) -> Result<Vec<(String, Disposition)>> {
    let rows = args
        .get("inbox")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("review-inbox.run needs an 'inbox' array"))?;
    rows.iter()
        .map(|row| {
            let (id, label) = if let Some(object) = row.as_object() {
                let id = object
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("inbox row needs an 'id' string"))?;
                let label = object
                    .get("disposition")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("inbox row needs a 'disposition' string"))?;
                (id, label)
            } else if let Some(pair) = row.as_array() {
                if pair.len() != 2 {
                    return Err(anyhow!("inbox pair needs exactly [id, disposition]"));
                }
                let id = pair[0]
                    .as_str()
                    .ok_or_else(|| anyhow!("inbox pair needs a string id"))?;
                let label = pair[1]
                    .as_str()
                    .ok_or_else(|| anyhow!("inbox pair needs a string disposition"))?;
                (id, label)
            } else {
                return Err(anyhow!(
                    "inbox row must be an object or an [id, disposition] pair"
                ));
            };
            Ok((id.to_string(), Disposition::from_label(label)?))
        })
        .collect()
}

/// CLI-shaped entry point: read `action`, `id` and `inbox` from a JSON object
/// and return one receipt. Supported actions are `approve`, `decline` and
/// `undo`; an unknown action is an error, not a guessed decision.
///
/// The inbox may be an array of `{"id", "disposition"}` objects or of
/// `[id, disposition]` pairs. `run` decides over a local copy parsed from the
/// arguments: the caller persists the `inbox` array in the receipt.
pub fn run(args: &Value) -> Result<Value> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("review-inbox.run needs an 'action' string"))?;
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("review-inbox.run needs an 'id' string"))?;
    let mut inbox = parse_inbox(args)?;
    let receipt = match action {
        "approve" => decide(&mut inbox, id, true),
        "decline" => decide(&mut inbox, id, false),
        "undo" => undo(&mut inbox, id),
        other => return Err(anyhow!("unknown review inbox action: {other}")),
    };
    Ok(receipt)
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|error| anyhow!("invalid review inbox arguments: {error}"))?;
    run(&args)
}

/// One-line human rendering of a receipt, for the text half of an `Outcome`.
/// Every label is read from the receipt itself; nothing is invented here.
pub fn render_review_inbox_receipt(receipt: &Value) -> String {
    let field = |key: &str| {
        receipt
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("unknown")
    };
    let detail = receipt
        .get("reason")
        .or_else(|| receipt.get("effect"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if detail.is_empty() {
        format!(
            "{} {} {}: {}",
            SCHEMA,
            field("action"),
            field("id"),
            field("status")
        )
    } else {
        format!(
            "{} {} {}: {} — {}",
            SCHEMA,
            field("action"),
            field("id"),
            field("status"),
            detail
        )
    }
}
