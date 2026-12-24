//! Wave-6 F02 — human-gated dreaming: a proposed dream stays invisible to recall
//! until a person approves it.
//!
//! A dream is a candidate reflection that nobody has accepted yet. [`propose`]
//! records one as an unapproved draft; [`recallable`] is the only read path and
//! it returns approved drafts only. The gate is deliberate: an unapproved draft
//! cannot reach recall by accident, because recall never sees it. Approval is a
//! person's decision, never an inference made on their behalf.
//!
//! This module is the pure decision core: drafts arrive as a vector and a
//! receipt leaves as a value. It reads no files, opens no vault, touches no
//! network and holds no state between calls. Refusals are named errors, so a
//! caller can report them without guessing: an unknown id is not silently
//! created and an unknown action is not quietly treated as a recall.
//!
//! # Integration left to the parent task (this file does not edit those files)
//!   * `src/lib.rs`: `pub mod dreaming;`
//!   * `src/cli.rs`: a hidden verb carrying a `Value` argument object
//!   * `src/commands.rs`: call `dreaming::run(&args)?` and put the receipt in
//!     the verb's JSON answer
//!   * persist the returned `drafts`: [`run`] mutates only a local copy parsed
//!     from the arguments.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-dreaming/1";

/// One proposed dream and the state of the human gate on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    /// Stable id a person uses to approve this draft.
    pub id: String,
    /// The candidate reflection, stored verbatim.
    pub content: String,
    /// False while the draft is invisible to recall; true after approval.
    pub approved: bool,
}

/// Generate the next stable id, skipping any id already present in `drafts`.
fn next_id(drafts: &[Draft]) -> String {
    let mut ordinal = drafts.len() + 1;
    loop {
        let id = format!("dream/{ordinal:04}");
        if !drafts.iter().any(|draft| draft.id == id) {
            return id;
        }
        ordinal += 1;
    }
}

/// Propose a dream as an unapproved draft.
///
/// A proposal never makes the content recallable: the new draft starts with
/// `approved = false` and only [`approve`] can open the gate. The caller finds
/// the generated id on the appended row.
pub fn propose(drafts: &mut Vec<Draft>, content: &str) {
    let id = next_id(drafts);
    drafts.push(Draft {
        id,
        content: content.to_string(),
        approved: false,
    });
}

/// Open the human gate on one draft.
///
/// An unknown id is refused with an error naming that id, and the vector is
/// left untouched. Approving an already approved draft is a harmless no-op —
/// the gate is open, not stacked.
pub fn approve(drafts: &mut [Draft], id: &str) -> Result<()> {
    let Some(draft) = drafts.iter_mut().find(|draft| draft.id == id) else {
        return Err(anyhow!("dreaming approval refused: no draft with id {id}"));
    };
    draft.approved = true;
    Ok(())
}

/// The recall view: approved drafts only, in insertion order.
///
/// This is the single read path for dreaming. Unapproved drafts are not
/// filtered out at display time — they are absent here, so no caller can
/// surface a dream a person has not approved.
pub fn recallable(drafts: &[Draft]) -> Vec<&Draft> {
    drafts.iter().filter(|draft| draft.approved).collect()
}

/// Render drafts as a JSON array for a receipt.
pub fn render_drafts(drafts: &[Draft]) -> Value {
    Value::Array(
        drafts
            .iter()
            .map(|draft| {
                json!({
                    "id": draft.id,
                    "content": draft.content,
                    "approved": draft.approved,
                })
            })
            .collect(),
    )
}

fn parse_drafts(args: &Value) -> Result<Vec<Draft>> {
    let rows = args
        .get("drafts")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("dreaming.run needs a 'drafts' array"))?;
    rows.iter()
        .map(|row| {
            let object = row
                .as_object()
                .ok_or_else(|| anyhow!("dream draft must be an object"))?;
            let id = object
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("dream draft needs an 'id' string"))?;
            let content = object
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("dream draft needs a 'content' string"))?;
            let approved = match object.get("approved") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => return Err(anyhow!("dream draft 'approved' must be a boolean")),
            };
            Ok(Draft {
                id: id.to_string(),
                content: content.to_string(),
                approved,
            })
        })
        .collect()
}

/// CLI-shaped entry point: read `action` and `drafts` from a JSON object and
/// return one receipt. Supported actions are `propose`, `approve` and `recall`.
///
/// `propose` also needs a `content` string; `approve` also needs an `id`.
/// `run` decides over a local copy parsed from the arguments: the caller
/// persists the `drafts` array in the receipt. A `recall` receipt carries only
/// approved drafts, and reports how many drafts remain hidden behind the gate.
pub fn run(args: &Value) -> Result<Value> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("dreaming.run needs an 'action' string"))?;
    let mut drafts = parse_drafts(args)?;
    match action {
        "propose" => {
            let content = args
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("dreaming.run propose needs a 'content' string"))?;
            propose(&mut drafts, content);
            let id = drafts
                .last()
                .map(|draft| draft.id.clone())
                .ok_or_else(|| anyhow!("dreaming.run propose did not record a draft"))?;
            Ok(json!({
                "schema": SCHEMA,
                "action": "propose",
                "status": "proposed",
                "id": id,
                "approved": false,
                "effect": "draft is invisible to recall until a person approves it",
                "drafts": render_drafts(&drafts),
            }))
        }
        "approve" => {
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("dreaming.run approve needs an 'id' string"))?;
            approve(&mut drafts, id)?;
            Ok(json!({
                "schema": SCHEMA,
                "action": "approve",
                "status": "approved",
                "id": id,
                "approved": true,
                "drafts": render_drafts(&drafts),
            }))
        }
        "recall" => {
            let visible = recallable(&drafts);
            let rows: Vec<Value> = visible
                .iter()
                .map(|draft| json!({"id": draft.id, "content": draft.content}))
                .collect();
            Ok(json!({
                "schema": SCHEMA,
                "action": "recall",
                "status": "recalled",
                "count": rows.len(),
                "recallable": rows,
                "hidden": drafts.len() - visible.len(),
            }))
        }
        other => Err(anyhow!("unknown dreaming action: {other}")),
    }
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|error| anyhow!("invalid dreaming arguments: {error}"))?;
    run(&args)
}
