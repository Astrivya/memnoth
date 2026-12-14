//! Wave-6 F06 - shared dreaming (fleet): many origins propose, merging never approves.
//!
//! Several members of a fleet can each propose a dream reflection. When the
//! same content arrives from more than one origin it is one idea said twice,
//! so [`merge`] folds those proposals into a single entry and keeps every
//! contributing origin in that entry's provenance. Distinct content is never
//! folded together and stays as its own entry, in arrival order.
//!
//! Folding is not approval. Every merged entry leaves as `Proposed` with
//! `approved = false`, no matter what a caller put in the input: an approval
//! flag in the arguments is not read and cannot be carried into the receipt.
//! Approving a merged proposal remains a person's separate decision.
//!
//! This module is the pure decision core: proposals arrive as values and a
//! receipt leaves as a value. It reads no files, opens no vault, touches no
//! network and holds no state between calls.
//!
//! # Integration left to the parent task (this file does not edit those files)
//!   * `src/lib.rs`: `pub mod shared_dreaming_fleet;`

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-shared-dreaming-fleet/1";

/// One dream proposal from one origin in the fleet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DreamProposal {
    /// Stable id of this proposal.
    pub id: String,
    /// The proposed reflection, stored verbatim; identical content folds.
    pub content: String,
    /// Who proposed it; provenance is kept per origin after a merge.
    pub origin: String,
}

/// One folded entry while [`merge`] is grouping proposals by content.
struct Group {
    /// Id of the first proposal that said this content.
    id: String,
    /// The shared content every proposal in the group stated.
    content: String,
    /// Every contributing proposal id, in arrival order.
    ids: Vec<String>,
    /// Every distinct contributing origin, in first-arrival order.
    origins: Vec<String>,
    /// One `{id, origin}` row per contributing proposal, in arrival order.
    provenance: Vec<Value>,
}

/// Fold proposals with identical content into single entries.
///
/// Duplicates merge into the entry created by their first arrival: the entry
/// keeps that first id, lists every contributing id, names every distinct
/// origin, and carries one provenance row per contributing proposal, so no
/// origin is lost when its words repeat another's. Distinct content stays
/// distinct and in arrival order.
///
/// Nothing here is approved. Every entry is emitted with
/// `"status": "Proposed"` and `"approved": false`, and the receipt reports
/// `"auto_approved": false` at the top level as well.
pub fn merge(proposals: &[DreamProposal]) -> Value {
    let mut groups: Vec<Group> = Vec::new();
    for proposal in proposals {
        if let Some(group) = groups
            .iter_mut()
            .find(|group| group.content == proposal.content)
        {
            group.ids.push(proposal.id.clone());
            if !group.origins.contains(&proposal.origin) {
                group.origins.push(proposal.origin.clone());
            }
            group.provenance.push(json!({
                "id": proposal.id,
                "origin": proposal.origin,
            }));
        } else {
            groups.push(Group {
                id: proposal.id.clone(),
                content: proposal.content.clone(),
                ids: vec![proposal.id.clone()],
                origins: vec![proposal.origin.clone()],
                provenance: vec![json!({
                    "id": proposal.id,
                    "origin": proposal.origin,
                })],
            });
        }
    }

    let rows: Vec<Value> = groups
        .iter()
        .map(|group| {
            json!({
                "id": group.id,
                "ids": group.ids,
                "content": group.content,
                "origin": group.origins.first().cloned().unwrap_or_default(),
                "origins": group.origins,
                "provenance": group.provenance,
                "status": "Proposed",
                "approved": false,
            })
        })
        .collect();

    json!({
        "schema": SCHEMA,
        "action": "merge",
        "status": "Proposed",
        "auto_approved": false,
        "count": rows.len(),
        "input_count": proposals.len(),
        "duplicates_merged": proposals.len() - rows.len(),
        "proposals": rows,
    })
}

fn parse_proposals(args: &Value) -> Result<Vec<DreamProposal>> {
    let rows = match args {
        Value::Array(rows) => rows,
        _ => args
            .get("proposals")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("shared dreaming fleet run needs a 'proposals' array"))?,
    };
    rows.iter()
        .map(|row| {
            let object = row
                .as_object()
                .ok_or_else(|| anyhow!("dream proposal must be an object"))?;
            let id = object
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("dream proposal needs an 'id' string"))?;
            let content = object
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("dream proposal needs a 'content' string"))?;
            let origin = object
                .get("origin")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("dream proposal needs an 'origin' string"))?;
            // Approval-shaped fields in the input are deliberately not read:
            // a merged proposal starts unapproved whoever submitted it.
            Ok(DreamProposal {
                id: id.to_string(),
                content: content.to_string(),
                origin: origin.to_string(),
            })
        })
        .collect()
}

/// CLI-shaped entry point: read `proposals` from a JSON object (or take a
/// bare array of proposals) and return the [`merge`] receipt.
///
/// An `action` field is accepted only when it reads `"merge"`; any other
/// action is refused rather than guessed at. A proposal row missing `id`,
/// `content` or `origin` is refused by name. Approval-shaped input fields
/// are ignored, so the receipt can never show a proposal as approved.
pub fn run(args: &Value) -> Result<Value> {
    if let Some(action) = args.get("action") {
        let action = action
            .as_str()
            .ok_or_else(|| anyhow!("shared dreaming fleet run 'action' must be a string"))?;
        if action != "merge" {
            return Err(anyhow!("unknown shared dreaming fleet action: {action}"));
        }
    }
    let proposals = parse_proposals(args)?;
    Ok(merge(&proposals))
}
