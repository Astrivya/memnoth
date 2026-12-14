//! `mn watchdog` — propose-only evaluation of watch signals.
//!
//! This is the wiring layer over the pure [`watchdog`] core. It takes a batch
//! of typed signals, runs a deterministic sweep, and returns a **receipt**: a
//! JSON value describing what would be proposed, what was held back by the
//! precision bar, and which kinds auto-suspended on futility evidence.
//!
//! The verb never acts. It does not accept or dismiss a proposal, does not
//! execute a `suggested_action`, and does not mutate the caller's proposal
//! pool — `run` borrows its arguments immutably and works on a private copy.
//! Every emitted packet stays `proposed` and carries no callable action; a
//! named human owns the decision about what happens next. A futility
//! suspension is only a gate on *emission* for that sweep: the reason and the
//! re-enable requirement are written into the receipt as data.
//!
//! The core is included by source path so this module compiles both inside the
//! crate and standalone through `#[path]` in an integration test, before any
//! dispatcher wiring lands.

use anyhow::{Result, bail};
use serde_json::{Value, json};

// The core exports more pure helpers than this verb calls; including it by
// path in a standalone build would otherwise warn about the unused ones.
// `rustfmt::skip` keeps formatting this new file from rewriting the existing
// core file through the path include.
#[allow(dead_code)]
#[rustfmt::skip]
use crate::watchdog as watchdog_mod;

pub use watchdog_mod::{
    ConfidenceRank, EvidenceRef, FutilityPolicy, FutilitySuggestion, ProposalKind, ProposalSpec,
    ProposalState, Signal, TickPolicy, WatchProposal, futility_suggestion, tick,
};

/// Schema tag carried by every receipt this module emits.
pub const RECEIPT_SCHEMA: &str = "mn-watchdog-eval/1";

/// Inputs to one propose-only evaluation sweep.
///
/// `existing` is the caller's proposal history for this watchdog, in
/// chronological order. Decided entries feed the futility snapshot; open
/// entries take part in dedupe and may be refreshed by a fresher sighting.
/// `run` never writes back to it.
#[derive(Debug, Clone)]
pub struct WatchdogArgs {
    /// Identity of the watchdog contract being evaluated.
    pub watchdog_id: String,
    /// Typed observations to fold into proposals.
    pub signals: Vec<Signal>,
    /// Existing proposal pool, oldest first. Read-only here.
    pub existing: Vec<WatchProposal>,
    /// Precision bar for admitting a *new* proposal.
    pub precision_floor: ConfidenceRank,
    /// Futility thresholds applied per kind to decided history.
    pub futility: FutilityPolicy,
    /// Distinct evidence rows needed to derive `Medium` confidence.
    pub medium_min_evidence_refs: usize,
    /// Distinct evidence rows needed to derive `High` confidence.
    pub high_min_evidence_refs: usize,
    /// When true, a kind with a futility suggestion emits nothing this sweep.
    pub auto_suspend: bool,
    /// Sweep timestamp, echoed on the receipt. No clock is read here.
    pub now_ms: i64,
}

impl Default for WatchdogArgs {
    fn default() -> Self {
        let base = TickPolicy::new("watchdog");
        Self {
            watchdog_id: base.watchdog_id.clone(),
            signals: Vec::new(),
            existing: Vec::new(),
            precision_floor: base.confidence_floor,
            futility: base.futility,
            medium_min_evidence_refs: base.medium_min_evidence_refs,
            high_min_evidence_refs: base.high_min_evidence_refs,
            auto_suspend: true,
            now_ms: 0,
        }
    }
}

/// Evaluate one sweep and return a receipt describing the proposals it would
/// emit. No proposal is decided or executed, and `args` is never mutated.
///
/// An empty watchdog id is a caller error: every proposal would carry an
/// identity that cannot own a decision, so the sweep refuses instead of
/// minting unowned packets. Everything else is reported, not rejected —
/// invalid, below-bar and suspended signals all appear in the counters.
pub fn run(args: &WatchdogArgs) -> Result<Value> {
    if args.watchdog_id.trim().is_empty() {
        bail!("watchdog id must not be empty");
    }

    let policy = TickPolicy {
        watchdog_id: args.watchdog_id.clone(),
        confidence_floor: args.precision_floor,
        medium_min_evidence_refs: args.medium_min_evidence_refs,
        high_min_evidence_refs: args.high_min_evidence_refs,
        futility: args.futility,
    };

    // Futility is judged from decided history *before* the sweep, so a
    // suspension cannot be caused by packets this sweep is about to create.
    let mut suspensions: Vec<(ProposalKind, FutilitySuggestion)> = Vec::new();
    for kind in ProposalKind::ALL {
        let history: Vec<ProposalState> = args
            .existing
            .iter()
            .filter(|packet| packet.kind == kind && packet.is_decided())
            .map(|packet| packet.state)
            .collect();
        if let Some(suggestion) = futility_suggestion(&history, &policy.futility) {
            suspensions.push((kind, suggestion));
        }
    }
    let suspended_kinds: Vec<ProposalKind> = suspensions.iter().map(|(kind, _)| *kind).collect();

    let mut admitted = Vec::new();
    let mut suspended_dropped = 0usize;
    for signal in &args.signals {
        if args.auto_suspend && suspended_kinds.contains(&signal.kind) {
            suspended_dropped += 1;
        } else {
            admitted.push(signal.clone());
        }
    }

    // A private copy: the caller's pool is read-only, so no sighting here can
    // become an action on the caller's behalf.
    let mut pool = args.existing.clone();
    let report = tick(&admitted, &mut pool, &policy);

    let proposals: Vec<Value> = report
        .created
        .iter()
        .filter_map(|id| pool.iter().find(|packet| packet.id == *id))
        .map(proposal_json)
        .collect();
    let updated_proposals: Vec<Value> = report
        .updated
        .iter()
        .filter_map(|id| pool.iter().find(|packet| packet.id == *id))
        .map(|packet| {
            json!({
                "id": packet.id,
                "state": packet.state.as_str(),
                "sightings": packet.sightings,
            })
        })
        .collect();
    let suspended: Vec<Value> = suspensions
        .iter()
        .map(|(kind, suggestion)| suggestion_json(*kind, suggestion))
        .collect();

    Ok(json!({
        "schema": RECEIPT_SCHEMA,
        "watchdog_id": args.watchdog_id,
        "evaluated_at_ms": args.now_ms,
        "precision_bar": {
            "confidence_floor": policy.confidence_floor.as_str(),
            "futility_precision_floor_percent": policy.futility.precision_floor_percent,
            "futility_min_decisions": policy.futility.min_decisions,
            "futility_max_consecutive_dismissals": policy.futility.max_consecutive_dismissals,
        },
        "auto_suspend": args.auto_suspend,
        "suspended": suspended,
        "signals_in": args.signals.len(),
        "proposed_count": report.created.len(),
        "proposals": proposals,
        "updated_proposals": updated_proposals,
        "counters": {
            "created": report.created.len(),
            "updated": report.updated.len(),
            "stale_ignored": report.stale_ignored,
            "below_confidence_floor": report.below_confidence_floor,
            "invalid_signals": report.invalid_signals,
            "decided_ignored": report.decided_ignored,
            "suspended_dropped": suspended_dropped,
        },
        // The propose-only contract, written into every receipt so a caller
        // can assert it without reading this module's source.
        "auto_acted": false,
        "accepted": 0,
        "dismissed": 0,
        "executed": [],
        "requires": "named human decision",
    }))
}

/// Render one emitted proposal as receipt data. `suggested_action` is carried
/// from the core as `None` — the verb never drafts or runs an action.
fn proposal_json(proposal: &WatchProposal) -> Value {
    let evidence: Vec<Value> = proposal
        .evidence
        .iter()
        .map(|item| {
            json!({
                "source": item.source,
                "reference": item.reference,
                "hash": item.hash,
                "observed_at_ms": item.observed_at_ms,
            })
        })
        .collect();
    json!({
        "id": proposal.id,
        "watchdog_id": proposal.watchdog_id,
        "kind": proposal.kind.as_str(),
        "subject_refs": proposal.subject_refs,
        "evidence": evidence,
        "confidence": proposal.confidence.as_str(),
        "state": proposal.state.as_str(),
        "dedupe_key": proposal.dedupe_key,
        "suggested_action": proposal.suggested_action,
        "first_seen_at_ms": proposal.first_seen_at_ms,
        "last_seen_at_ms": proposal.last_seen_at_ms,
        "sightings": proposal.sightings,
    })
}

/// Render a futility suggestion as receipt data, including how a human can
/// reverse a suspension: by editing the contract, never by this verb.
fn suggestion_json(kind: ProposalKind, suggestion: &FutilitySuggestion) -> Value {
    let (reason, detail) = match suggestion {
        FutilitySuggestion::ConsecutiveDismissals { count, threshold } => (
            "consecutive_dismissals",
            json!({"count": count, "threshold": threshold}),
        ),
        FutilitySuggestion::PrecisionBelowFloor {
            percent,
            floor_percent,
            decided,
            min_decisions,
        } => (
            "precision_below_floor",
            json!({
                "percent": percent,
                "floor_percent": floor_percent,
                "decided": decided,
                "min_decisions": min_decisions,
            }),
        ),
    };
    json!({
        "kind": kind.as_str(),
        "reason": reason,
        "detail": detail,
        "reenable": "human contract edit required",
    })
}
