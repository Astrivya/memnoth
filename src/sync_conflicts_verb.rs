//! Wave-6 F145 — offline team sync that merges safely.
//!
//! The conflict core (`crate::sync_conflicts`) is pure: it never touches keys,
//! ciphertext, the network or the filesystem. This module is its CLI-facing
//! wiring. A caller supplies the log written while this machine was offline and
//! the log pulled from teammates; `run` unions them by event id, asks the core
//! which beliefs disagree, and returns a **merge decision receipt**.
//!
//! The receipt is read-only. A divergence is always reported with every side
//! intact and `current` null. No wall clock, origin name or arrival order picks
//! a winner, and no correction is silently overwritten. A single current value
//! appears only when the caller supplies an explicit `ReviewDecision` naming a
//! person or policy; the core records that decision as a `Resolve` event
//! alongside — never in place of — the corrections it covers.
//!
//! Wiring: the hidden `sync-conflicts` verb carries [`SyncConflictsArgs`]
//! (paths to JSON logs); dispatch loads each log as a [`ConflictLog`] and
//! calls [`run`], so this module itself still performs no I/O.

use std::collections::BTreeSet;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Args;
use serde::Serialize;
use serde_json::{Value, json};

use crate::sync_conflicts::{
    Change, ConflictLog, ConflictReason, EventId, ReviewDecision, Validity, VectorClock,
    render_sync_conflicts,
};

/// The schema this build writes. Bump the major when a field changes meaning.
pub const SCHEMA: &str = "mn-sync-conflicts/1";

/// Stated in every receipt. It is a fact about the merge performed, not a mode
/// a caller can switch to a destructive behaviour.
pub const STRATEGY: &str = "merge-by-event-id";

/// Command-line arguments for `mn sync-conflicts`: JSON files holding a
/// [`ConflictLog`] each. An omitted file is an empty log. No review decision
/// is taken from the command line; a divergence is reported, never resolved.
#[derive(Debug, Clone, Default, Args)]
pub struct SyncConflictsArgs {
    /// JSON file with the offline log written on this machine.
    #[arg(long = "offline", value_name = "PATH")]
    pub offline: Option<PathBuf>,
    /// JSON file with the incoming log pulled from teammates.
    #[arg(long = "incoming", value_name = "PATH")]
    pub incoming: Option<PathBuf>,
    /// Report only this belief key; repeat for more than one.
    #[arg(long = "key", value_name = "KEY")]
    pub keys: Vec<String>,
}

/// Inputs to one offline merge. Both logs come from the caller (the sync layer
/// reads them from the offline pack); this module performs no I/O and reads no
/// clock. Timestamps in events are audit metadata only.
#[derive(Debug, Clone, Default)]
pub struct SyncConflictArgs {
    /// Events written on this machine while it was offline.
    pub offline: ConflictLog,
    /// Events pulled from teammates and not yet folded into `offline`.
    pub incoming: ConflictLog,
    /// Report only these belief keys. Empty means every key.
    pub keys: Vec<String>,
    /// An explicit, named decision. `None` means "not reviewed yet"; the engine
    /// never constructs one from timestamps or arrival order.
    pub decision: Option<ReviewDecision>,
}

/// One side of a disagreement as it appears in the receipt.
#[derive(Debug, Clone, Serialize)]
struct SideRow {
    id: EventId,
    text: String,
    validity: Validity,
    provenance: String,
    origin: String,
    seq: u64,
    clock: VectorClock,
}

/// One divergent belief, with all of its kept sides.
#[derive(Debug, Clone, Serialize)]
struct ConflictRow {
    key: String,
    reasons: Vec<String>,
    sides: Vec<SideRow>,
    /// Null while review is pending; the kept text only after a named decision.
    current: Option<String>,
    status: &'static str,
}

/// The decision the receipt records. It is never inferred from event metadata.
#[derive(Debug, Clone, Serialize)]
struct DecisionRow {
    status: &'static str,
    keep: Option<EventId>,
    reviewer: Option<String>,
    reason: Option<String>,
    at_ms: Option<u64>,
    covered: Vec<EventId>,
}

impl DecisionRow {
    fn pending() -> Self {
        Self {
            status: "pending",
            keep: None,
            reviewer: None,
            reason: None,
            at_ms: None,
            covered: Vec::new(),
        }
    }
}

/// The event-id union this receipt describes.
#[derive(Debug, Clone, Serialize)]
struct BasisRow {
    offline: usize,
    incoming: usize,
    merged: usize,
    added: usize,
    event_ids: Vec<EventId>,
}

#[derive(Debug, Clone, Serialize)]
struct MergeReceipt {
    schema: &'static str,
    strategy: &'static str,
    last_write_wins: bool,
    /// Corrections supplied by the caller but absent after the merge. It is
    /// measured, not asserted: any non-zero value is a lost side.
    silent_overwrites: usize,
    summary: String,
    divergence_detected: bool,
    basis: BasisRow,
    decision: DecisionRow,
    conflicts: Vec<ConflictRow>,
}

fn reason_name(reason: &ConflictReason) -> String {
    match reason {
        ConflictReason::DivergentText => "DivergentText".to_string(),
        ConflictReason::OverlappingValidity => "OverlappingValidity".to_string(),
        ConflictReason::Concurrent => "Concurrent".to_string(),
        ConflictReason::MissingEvent(gap) => {
            format!("MissingEvent({}#{})", gap.origin, gap.seq)
        }
    }
}

/// Merge two offline logs and produce the decision receipt.
///
/// The divergence queue is captured *before* a decision is recorded: a
/// `Resolve` closes a review but must not hide the sides that were reviewed.
pub fn run(args: &SyncConflictArgs) -> Result<Value> {
    let mut merged = args.offline.clone();
    let added = merged
        .merge(&args.incoming)
        .context("unioning offline and incoming logs")?;
    let queue = merged.review_queue();

    let mut decision = DecisionRow::pending();
    if let Some(requested) = &args.decision {
        let event = merged
            .accept(requested.clone())
            .context("recording the review decision")?;
        let Change::Resolve {
            keep,
            reviewer,
            reason,
            covered,
            ..
        } = &event.change
        else {
            bail!("accept() produced an event that is not a Resolve");
        };
        decision = DecisionRow {
            status: "accepted",
            keep: Some(keep.clone()),
            reviewer: Some(reviewer.clone()),
            reason: Some(reason.clone()),
            at_ms: Some(event.at_ms),
            covered: covered.clone(),
        };
    }

    let state = merged.replay();
    let keys: BTreeSet<&str> = args.keys.iter().map(String::as_str).collect();
    let conflicts: Vec<ConflictRow> = queue
        .into_iter()
        .filter(|item| keys.is_empty() || keys.contains(item.key.as_str()))
        .map(|item| {
            let resolved = decision.status == "accepted"
                && decision
                    .keep
                    .as_deref()
                    .is_some_and(|keep| item.sides.iter().any(|side| side.event_id == keep));
            let current = if resolved {
                state.current(&item.key).map(str::to_string)
            } else {
                None
            };
            ConflictRow {
                key: item.key,
                reasons: item.reasons.iter().map(reason_name).collect(),
                sides: item
                    .sides
                    .into_iter()
                    .map(|side| SideRow {
                        id: side.event_id,
                        text: side.text,
                        validity: side.validity,
                        provenance: side.provenance,
                        origin: side.origin,
                        seq: side.seq,
                        clock: side.clock,
                    })
                    .collect(),
                current,
                status: if resolved {
                    "resolved"
                } else {
                    "pending_review"
                },
            }
        })
        .collect();

    // Every correct event handed in must still be present after the union. A
    // missing one would be an overwrite the caller never agreed to.
    let supplied: BTreeSet<EventId> = args
        .offline
        .events()
        .iter()
        .chain(args.incoming.events().iter())
        .filter(|event| matches!(event.change, Change::Correct { .. }))
        .map(|event| event.id.clone())
        .collect();
    let retained: BTreeSet<EventId> = merged
        .events()
        .iter()
        .map(|event| event.id.clone())
        .collect();
    let silent_overwrites = supplied
        .iter()
        .filter(|id| !retained.contains(id.as_str()))
        .count();

    let resolved = conflicts
        .iter()
        .filter(|item| item.status == "resolved")
        .count();
    let receipt = MergeReceipt {
        schema: SCHEMA,
        strategy: STRATEGY,
        last_write_wins: false,
        silent_overwrites,
        summary: render_sync_conflicts(conflicts.len(), resolved),
        divergence_detected: !conflicts.is_empty(),
        basis: BasisRow {
            offline: args.offline.len(),
            incoming: args.incoming.len(),
            merged: merged.len(),
            added,
            event_ids: retained.into_iter().collect(),
        },
        decision,
        conflicts,
    };

    let mut value = serde_json::to_value(receipt).context("serialising the merge receipt")?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"memnoth-sync-conflicts/receipt/v1\0");
    hasher.update(&serde_json::to_vec(&value).context("canonicalising the merge receipt")?);
    value["receipt_id"] = json!(format!("sync-conflicts/{}", hasher.finalize().to_hex()));
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_and_strategy_are_stable() {
        assert_eq!(SCHEMA, "mn-sync-conflicts/1");
        assert_eq!(STRATEGY, "merge-by-event-id");
        assert_eq!(DecisionRow::pending().status, "pending");
    }
}
