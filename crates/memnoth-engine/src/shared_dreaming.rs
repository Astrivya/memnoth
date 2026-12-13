//! Shared dreaming fleet — pure proposal core.
//!
//! Sessions that ran a campaign each seal a slice of evidence and propose
//! consolidation candidates from it. A coordinator merges those candidates
//! into one reviewable proposal; a human decides per fact; only then may the
//! coordinator apply the approved facts to shared truth. This module is the
//! pure core of that flow: sealed slice references, one consolidated
//! proposal carrying per-fact approval states, the coordinator apply gate,
//! and a compounding guard that makes replaying a proposal idempotent.
//!
//! Everything here is data and predicates — no vault access, no I/O, no
//! clock, no model calls. Persistence, leasing, review surfaces and the
//! actual vault append land in later slices and consume these types.
//!
//! Fail-closed rules baked into the gate:
//!
//! * a slice with no sealed evidence hashes does not count as present;
//! * a fact with no approval state, or a `Pending`/`Edited` state, is
//!   withheld rather than applied;
//! * a duplicate slice, duplicate fact binding or approval naming an
//!   unknown fact blocks the whole proposal;
//! * an empty proposal — or one with nothing approved — is never ready.
//!
//! Rejected facts are decided and excluded: they stay on record as
//! evidence and never enter the apply set.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Wire-format identifier carried in the proposal-hash preimage.
pub const FLEET_DREAM_PROPOSAL_FORMAT: &str = "mn-fleet-dream-proposal/1";

/// One dreamer's leased slice of a campaign, sealed at proposal time.
///
/// A slice names the sessions it read and the evidence hashes sealed for
/// those sessions. It carries references and hashes only — never
/// transcripts — so a reviewer can verify what a proposal rests on without
/// holding the underlying session material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamSlice {
    /// Coordinator-assigned slice identifier.
    pub slice_id: String,
    /// Session references whose evidence this slice read.
    pub session_refs: Vec<String>,
    /// Sealed evidence hashes for the referenced sessions.
    pub sealed_evidence_hashes: Vec<String>,
}

impl DreamSlice {
    /// Build a slice from its identifier, session references and sealed
    /// evidence hashes.
    pub fn new(
        slice_id: impl Into<String>,
        session_refs: Vec<String>,
        sealed_evidence_hashes: Vec<String>,
    ) -> Self {
        DreamSlice {
            slice_id: slice_id.into(),
            session_refs,
            sealed_evidence_hashes,
        }
    }

    /// Whether the slice is sealed: it names at least one session and at
    /// least one evidence hash, with no blank entries. An unsealed slice
    /// does not count as present for the apply gate.
    pub fn is_sealed(&self) -> bool {
        !self.session_refs.is_empty()
            && !self.sealed_evidence_hashes.is_empty()
            && self
                .session_refs
                .iter()
                .all(|session| !session.trim().is_empty())
            && self
                .sealed_evidence_hashes
                .iter()
                .all(|hash| !hash.trim().is_empty())
    }

    /// SHA-256 (hex) of the sealed manifest: slice identifier plus the
    /// sorted, de-duplicated session references and evidence hashes.
    /// Reordering the inputs does not change the manifest hash.
    pub fn evidence_manifest_hash(&self) -> String {
        let mut preimage = String::from("mn-dream-slice/1\n");
        push_field(&mut preimage, "slice", &self.slice_id);
        for session in sorted_dedup(&self.session_refs) {
            push_field(&mut preimage, "session", session);
        }
        for hash in sorted_dedup(&self.sealed_evidence_hashes) {
            push_field(&mut preimage, "evidence", hash);
        }
        sha256_hex(&preimage)
    }
}

/// One fact's review state inside a proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FactApprovalState {
    /// No decision yet. Withheld from apply.
    Pending,
    /// A human approved this fact. Eligible to compound at apply time.
    Approved,
    /// A human rejected this fact. Decided, excluded from apply, kept as
    /// evidence.
    Rejected,
    /// A human edited this fact. The edited text needs a fresh decision,
    /// so the fact is withheld until it is approved.
    Edited,
}

impl FactApprovalState {
    /// Stable string form of the state.
    pub fn as_str(&self) -> &'static str {
        match self {
            FactApprovalState::Pending => "pending",
            FactApprovalState::Approved => "approved",
            FactApprovalState::Rejected => "rejected",
            FactApprovalState::Edited => "edited",
        }
    }

    /// Whether this state approves the fact for apply.
    pub fn is_approved(&self) -> bool {
        matches!(self, FactApprovalState::Approved)
    }

    /// Whether this state is a final decision. `Edited` is not final: the
    /// new text still needs its own approval.
    pub fn is_decided(&self) -> bool {
        matches!(
            self,
            FactApprovalState::Approved | FactApprovalState::Rejected
        )
    }
}

/// The review binding for one proposed fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactApproval {
    /// Identifier of the consolidated diff entry this state binds to.
    pub fact_id: String,
    /// The fact's review state.
    pub state: FactApprovalState,
}

impl FactApproval {
    /// Build the review binding for one fact.
    pub fn new(fact_id: impl Into<String>, state: FactApprovalState) -> Self {
        FactApproval {
            fact_id: fact_id.into(),
            state,
        }
    }
}

/// One consolidated fleet proposal: the sealed slices it rests on, the
/// consolidated diff references the coordinator merged from them, and the
/// per-fact approval state for each diff entry.
///
/// The proposal is untrusted input until the apply gate passes. Sessions
/// propose; only a passing gate lets the coordinator compound approved
/// facts into shared truth.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetDreamProposal {
    /// Human-facing proposal identifier. Identity for replay purposes is
    /// the content hash (see [`proposal_hash`]), not this label: the same
    /// sealed evidence, diff and approvals under a fresh label are still
    /// the same proposal.
    pub proposal_id: String,
    /// Sealed slices this proposal was built from.
    pub slices: Vec<DreamSlice>,
    /// Consolidated diff references, one per proposed fact.
    pub consolidated_diff_refs: Vec<String>,
    /// Per-fact approval states, bound by fact identifier.
    pub fact_approvals: Vec<FactApproval>,
}

impl FleetDreamProposal {
    /// Build a proposal from its identifier, slices, consolidated diff
    /// references and per-fact approvals.
    pub fn new(
        proposal_id: impl Into<String>,
        slices: Vec<DreamSlice>,
        consolidated_diff_refs: Vec<String>,
        fact_approvals: Vec<FactApproval>,
    ) -> Self {
        FleetDreamProposal {
            proposal_id: proposal_id.into(),
            slices,
            consolidated_diff_refs,
            fact_approvals,
        }
    }

    /// SHA-256 (hex) content hash of this proposal. Equivalent to the
    /// free [`proposal_hash`] function.
    pub fn content_hash(&self) -> String {
        proposal_hash(self)
    }
}

/// SHA-256 (hex) of the proposal's content: sealed slices, consolidated
/// diff references and per-fact approval states, each in canonical
/// (sorted) order. The proposal identifier is excluded on purpose — the
/// hash is the proposal's identity for replay, so re-running on the same
/// sealed manifest reproduces the same hash and must not compound twice.
pub fn proposal_hash(proposal: &FleetDreamProposal) -> String {
    let mut preimage = String::new();
    preimage.push_str(FLEET_DREAM_PROPOSAL_FORMAT);
    preimage.push('\n');

    let mut slices: Vec<&DreamSlice> = proposal.slices.iter().collect();
    slices.sort_by(|left, right| {
        left.slice_id
            .cmp(&right.slice_id)
            .then_with(|| sorted_dedup(&left.session_refs).cmp(&sorted_dedup(&right.session_refs)))
            .then_with(|| {
                sorted_dedup(&left.sealed_evidence_hashes)
                    .cmp(&sorted_dedup(&right.sealed_evidence_hashes))
            })
    });
    for slice in slices {
        push_field(&mut preimage, "slice", &slice.slice_id);
        for session in sorted_dedup(&slice.session_refs) {
            push_field(&mut preimage, "session", session);
        }
        for hash in sorted_dedup(&slice.sealed_evidence_hashes) {
            push_field(&mut preimage, "evidence", hash);
        }
    }

    let mut diff_refs: Vec<&str> = proposal
        .consolidated_diff_refs
        .iter()
        .map(String::as_str)
        .collect();
    diff_refs.sort_unstable();
    for diff_ref in diff_refs {
        push_field(&mut preimage, "diff", diff_ref);
    }

    let mut approvals: Vec<&FactApproval> = proposal.fact_approvals.iter().collect();
    approvals.sort_by(|left, right| {
        left.fact_id
            .cmp(&right.fact_id)
            .then_with(|| left.state.as_str().cmp(right.state.as_str()))
    });
    for approval in approvals {
        push_field(
            &mut preimage,
            "approval",
            &format!("{}={}", approval.fact_id, approval.state.as_str()),
        );
    }

    sha256_hex(&preimage)
}

/// The coordinator apply gate's verdict on one proposal.
///
/// `apply_ready` is true only when every expected slice is present and
/// sealed, every consolidated diff entry carries an approved state, and
/// no binding is duplicate, blank or unknown. Approved facts are the
/// apply set; withheld facts name exactly what is missing a decision;
/// rejected facts are decided and excluded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyGateDecision {
    /// Whether the coordinator may apply the approved facts now.
    pub apply_ready: bool,
    /// Expected slices with no slice of that identifier in the proposal.
    pub missing_slice_ids: Vec<String>,
    /// Expected slices present in the proposal but not sealed (no session
    /// references and/or no sealed evidence hashes, or duplicated).
    pub unsealed_slice_ids: Vec<String>,
    /// Slice identifiers in the proposal that were not expected. A slice
    /// outside its lease is scope widening, so it blocks the gate.
    pub unexpected_slice_ids: Vec<String>,
    /// Slice identifiers appearing more than once in the proposal.
    pub duplicate_slice_ids: Vec<String>,
    /// Facts approved and eligible to compound at apply time, in diff
    /// order.
    pub approved_fact_ids: Vec<String>,
    /// Facts withheld: no approval entry, a `Pending` or `Edited` state,
    /// or a blank identifier.
    pub withheld_fact_ids: Vec<String>,
    /// Facts rejected by a human: decided, excluded from the apply set,
    /// retained as evidence.
    pub rejected_fact_ids: Vec<String>,
    /// Approval entries naming facts that are not consolidated diff
    /// entries.
    pub unknown_approval_fact_ids: Vec<String>,
    /// Fact identifiers bound more than once — either duplicated in the
    /// diff references or carrying multiple approval entries.
    pub duplicate_fact_ids: Vec<String>,
}

impl ApplyGateDecision {
    /// Whether the coordinator may apply the approved facts now.
    pub fn is_apply_ready(&self) -> bool {
        self.apply_ready
    }
}

/// Evaluate the coordinator apply gate for one proposal against the
/// slice identifiers the coordinator leased for the campaign.
///
/// Apply-ready requires all of:
///
/// * every expected slice present exactly once and sealed;
/// * no unexpected slices;
/// * every consolidated diff entry approved — a missing, `Pending` or
///   `Edited` state withholds that fact and blocks the gate, while a
///   `Rejected` fact is excluded without blocking;
/// * no duplicate, blank or unknown fact bindings;
/// * a non-empty proposal with at least one approved fact.
///
/// The decision is pure: it reads the proposal and the expected slice
/// list and returns the full accounting, naming each withheld, missing
/// or invalid item.
pub fn evaluate_apply_gate<S: AsRef<str>>(
    proposal: &FleetDreamProposal,
    expected_slice_ids: &[S],
) -> ApplyGateDecision {
    let expected: Vec<String> =
        dedup_preserve_order(expected_slice_ids.iter().map(|id| id.as_ref().to_string()));
    let expected_set: BTreeSet<&str> = expected.iter().map(String::as_str).collect();

    let mut slice_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut sealed_unique: BTreeSet<&str> = BTreeSet::new();
    for slice in &proposal.slices {
        let count = slice_counts.entry(slice.slice_id.as_str()).or_insert(0);
        *count += 1;
    }
    for slice in &proposal.slices {
        if slice_counts[slice.slice_id.as_str()] == 1 && slice.is_sealed() {
            sealed_unique.insert(slice.slice_id.as_str());
        }
    }

    let mut missing_slice_ids = Vec::new();
    let mut unsealed_slice_ids = Vec::new();
    for expected_id in &expected {
        if !slice_counts.contains_key(expected_id.as_str()) {
            missing_slice_ids.push(expected_id.clone());
        } else if !sealed_unique.contains(expected_id.as_str()) {
            unsealed_slice_ids.push(expected_id.clone());
        }
    }
    let duplicate_slice_ids: Vec<String> = slice_counts
        .iter()
        .filter(|(_, count)| **count > 1)
        .map(|(id, _)| (*id).to_string())
        .collect();
    let unexpected_slice_ids: Vec<String> = dedup_preserve_order(
        proposal
            .slices
            .iter()
            .map(|slice| slice.slice_id.clone())
            .filter(|id| !expected_set.contains(id.as_str())),
    );

    let mut diff_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for diff_ref in &proposal.consolidated_diff_refs {
        *diff_counts.entry(diff_ref.as_str()).or_insert(0) += 1;
    }
    let mut approval_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut approval_by_fact: BTreeMap<&str, FactApprovalState> = BTreeMap::new();
    for approval in &proposal.fact_approvals {
        *approval_counts
            .entry(approval.fact_id.as_str())
            .or_insert(0) += 1;
        approval_by_fact
            .entry(approval.fact_id.as_str())
            .or_insert(approval.state);
    }
    let duplicate_fact_ids: Vec<String> = diff_counts
        .keys()
        .chain(approval_counts.keys())
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|fact_id| {
            diff_counts.get(fact_id).copied().unwrap_or(0) > 1
                || approval_counts.get(fact_id).copied().unwrap_or(0) > 1
        })
        .map(str::to_string)
        .collect();

    let diff_set: BTreeSet<&str> = diff_counts.keys().copied().collect();
    let unknown_approval_fact_ids: Vec<String> = dedup_preserve_order(
        proposal
            .fact_approvals
            .iter()
            .map(|approval| approval.fact_id.clone())
            .filter(|fact_id| !diff_set.contains(fact_id.as_str())),
    );

    let mut approved_fact_ids = Vec::new();
    let mut withheld_fact_ids = Vec::new();
    let mut rejected_fact_ids = Vec::new();
    for fact_id in dedup_preserve_order(proposal.consolidated_diff_refs.iter().cloned()) {
        if fact_id.trim().is_empty() {
            withheld_fact_ids.push(fact_id);
            continue;
        }
        match approval_by_fact.get(fact_id.as_str()) {
            Some(FactApprovalState::Approved) => approved_fact_ids.push(fact_id),
            Some(FactApprovalState::Rejected) => rejected_fact_ids.push(fact_id),
            Some(FactApprovalState::Pending | FactApprovalState::Edited) | None => {
                withheld_fact_ids.push(fact_id);
            }
        }
    }

    let apply_ready = missing_slice_ids.is_empty()
        && unsealed_slice_ids.is_empty()
        && unexpected_slice_ids.is_empty()
        && duplicate_slice_ids.is_empty()
        && duplicate_fact_ids.is_empty()
        && unknown_approval_fact_ids.is_empty()
        && withheld_fact_ids.is_empty()
        && !proposal.slices.is_empty()
        && !proposal.consolidated_diff_refs.is_empty()
        && !approved_fact_ids.is_empty();

    ApplyGateDecision {
        apply_ready,
        missing_slice_ids,
        unsealed_slice_ids,
        unexpected_slice_ids,
        duplicate_slice_ids,
        approved_fact_ids,
        withheld_fact_ids,
        rejected_fact_ids,
        unknown_approval_fact_ids,
        duplicate_fact_ids,
    }
}

/// Outcome of offering a proposal to the compounding guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompoundingOutcome {
    /// First sighting of this proposal hash: the caller may compound it.
    Apply(String),
    /// This exact proposal hash was already offered. Replaying it must
    /// not compound a second time.
    ReplaySkipped(String),
}

impl CompoundingOutcome {
    /// The proposal hash this outcome binds to.
    pub fn hash(&self) -> &str {
        match self {
            CompoundingOutcome::Apply(hash) | CompoundingOutcome::ReplaySkipped(hash) => hash,
        }
    }

    /// Whether this outcome permits compounding.
    pub fn is_apply(&self) -> bool {
        matches!(self, CompoundingOutcome::Apply(_))
    }
}

/// Pure compounding guard: remembers the content hashes already offered
/// for compounding and admits each distinct proposal exactly once.
///
/// Re-running a dream on the same sealed manifest, or re-delivering the
/// same proposal, reproduces the same [`proposal_hash`] and is skipped —
/// approved facts compound once, never twice. Persistence of the seen
/// set across processes belongs to the caller; this guard is the pure
/// decision.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompoundingGuard {
    applied_hashes: BTreeSet<String>,
}

impl CompoundingGuard {
    /// An empty guard with nothing admitted yet.
    pub fn new() -> Self {
        CompoundingGuard {
            applied_hashes: BTreeSet::new(),
        }
    }

    /// Offer a proposal for compounding. The first sighting of its
    /// content hash records the hash and returns
    /// [`CompoundingOutcome::Apply`]; any replay of the same content
    /// returns [`CompoundingOutcome::ReplaySkipped`] and records nothing.
    pub fn apply_once(&mut self, proposal: &FleetDreamProposal) -> CompoundingOutcome {
        let hash = proposal_hash(proposal);
        if self.applied_hashes.insert(hash.clone()) {
            CompoundingOutcome::Apply(hash)
        } else {
            CompoundingOutcome::ReplaySkipped(hash)
        }
    }

    /// Whether this proposal's content hash was already admitted.
    pub fn has_applied(&self, proposal: &FleetDreamProposal) -> bool {
        self.applied_hashes.contains(&proposal_hash(proposal))
    }

    /// Whether a raw content hash was already admitted.
    pub fn has_applied_hash(&self, hash: &str) -> bool {
        self.applied_hashes.contains(hash)
    }

    /// Number of distinct proposal hashes admitted so far.
    pub fn len(&self) -> usize {
        self.applied_hashes.len()
    }

    /// Whether no proposal has been admitted yet.
    pub fn is_empty(&self) -> bool {
        self.applied_hashes.is_empty()
    }
}

/// De-duplicate proposals by content hash, keeping the first occurrence
/// of each distinct proposal and preserving order. Replays of the same
/// sealed proposal collapse to one entry, so a batch containing a
/// re-delivery compounds each distinct proposal exactly once.
pub fn dedupe_proposals_by_hash(proposals: &[FleetDreamProposal]) -> Vec<FleetDreamProposal> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for proposal in proposals {
        if seen.insert(proposal_hash(proposal)) {
            out.push(proposal.clone());
        }
    }
    out
}

fn sha256_hex(preimage: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(preimage.as_bytes());
    hex::encode(hasher.finalize())
}

fn push_field(out: &mut String, label: &str, value: &str) {
    out.push_str(label);
    out.push('=');
    out.push_str(&serde_json::to_string(value).unwrap_or_default());
    out.push('\n');
}

fn sorted_dedup(values: &[String]) -> Vec<&str> {
    let mut sorted: Vec<&str> = values.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    sorted.dedup();
    sorted
}

fn dedup_preserve_order<I: IntoIterator<Item = String>>(values: I) -> Vec<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for value in values {
        if seen.insert(value.clone()) {
            out.push(value);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    fn sealed_slice(slice_id: &str) -> DreamSlice {
        DreamSlice::new(
            slice_id,
            strings(&[&format!("session-{slice_id}")]),
            strings(&[&format!("hash-{slice_id}")]),
        )
    }

    fn approved(fact_id: &str) -> FactApproval {
        FactApproval::new(fact_id, FactApprovalState::Approved)
    }

    fn proposal(
        slices: Vec<DreamSlice>,
        diff_refs: &[&str],
        approvals: Vec<FactApproval>,
    ) -> FleetDreamProposal {
        FleetDreamProposal::new("proposal-1", slices, strings(diff_refs), approvals)
    }

    #[test]
    fn sealed_slice_requires_refs_and_hashes() {
        assert!(sealed_slice("a").is_sealed());
        assert!(!DreamSlice::new("a", vec![], strings(&["h"])).is_sealed());
        assert!(!DreamSlice::new("a", strings(&["s"]), vec![]).is_sealed());
        assert!(!DreamSlice::new("a", strings(&[" "]), strings(&["h"])).is_sealed());
        assert!(!DreamSlice::new("a", strings(&["s"]), strings(&[""])).is_sealed());
    }

    #[test]
    fn manifest_hash_ignores_input_order() {
        let left = DreamSlice::new("a", strings(&["s2", "s1"]), strings(&["h2", "h1"]));
        let right = DreamSlice::new("a", strings(&["s1", "s2"]), strings(&["h1", "h2"]));
        assert_eq!(
            left.evidence_manifest_hash(),
            right.evidence_manifest_hash()
        );
    }

    #[test]
    fn gate_ready_when_slices_present_and_facts_approved() {
        let proposal = proposal(
            vec![sealed_slice("a"), sealed_slice("b")],
            &["f1", "f2"],
            vec![approved("f1"), approved("f2")],
        );
        let decision = evaluate_apply_gate(&proposal, &["a", "b"]);
        assert!(decision.is_apply_ready());
        assert_eq!(decision.approved_fact_ids, strings(&["f1", "f2"]));
        assert!(decision.withheld_fact_ids.is_empty());
        assert!(decision.missing_slice_ids.is_empty());
    }

    #[test]
    fn gate_withholds_missing_pending_and_edited_approvals() {
        let proposal = proposal(
            vec![sealed_slice("a")],
            &["f1", "f2", "f3", "f4"],
            vec![
                approved("f1"),
                FactApproval::new("f2", FactApprovalState::Pending),
                FactApproval::new("f3", FactApprovalState::Edited),
            ],
        );
        let decision = evaluate_apply_gate(&proposal, &["a"]);
        assert!(!decision.is_apply_ready());
        assert_eq!(decision.withheld_fact_ids, strings(&["f2", "f3", "f4"]));
        assert_eq!(decision.approved_fact_ids, strings(&["f1"]));
    }

    #[test]
    fn gate_blocks_on_missing_unsealed_and_unexpected_slices() {
        let unsealed = DreamSlice::new("b", strings(&["session-b"]), vec![]);
        let proposal = proposal(
            vec![sealed_slice("a"), unsealed, sealed_slice("extra")],
            &["f1"],
            vec![approved("f1")],
        );
        let decision = evaluate_apply_gate(&proposal, &["a", "b", "c"]);
        assert!(!decision.is_apply_ready());
        assert_eq!(decision.missing_slice_ids, strings(&["c"]));
        assert_eq!(decision.unsealed_slice_ids, strings(&["b"]));
        assert_eq!(decision.unexpected_slice_ids, strings(&["extra"]));
    }

    #[test]
    fn gate_excludes_rejected_without_withholding() {
        let proposal = proposal(
            vec![sealed_slice("a")],
            &["f1", "f2"],
            vec![
                approved("f1"),
                FactApproval::new("f2", FactApprovalState::Rejected),
            ],
        );
        let decision = evaluate_apply_gate(&proposal, &["a"]);
        assert!(decision.is_apply_ready());
        assert_eq!(decision.approved_fact_ids, strings(&["f1"]));
        assert_eq!(decision.rejected_fact_ids, strings(&["f2"]));
        assert!(decision.withheld_fact_ids.is_empty());
    }

    #[test]
    fn gate_blocks_on_unknown_and_duplicate_bindings() {
        let proposal = proposal(
            vec![sealed_slice("a")],
            &["f1", "f1"],
            vec![approved("f1"), approved("ghost")],
        );
        let decision = evaluate_apply_gate(&proposal, &["a"]);
        assert!(!decision.is_apply_ready());
        assert_eq!(decision.unknown_approval_fact_ids, strings(&["ghost"]));
        assert_eq!(decision.duplicate_fact_ids, strings(&["f1"]));
    }

    #[test]
    fn gate_never_ready_on_empty_or_all_rejected() {
        let empty = proposal(vec![], &[], vec![]);
        assert!(!evaluate_apply_gate(&empty, &[] as &[&str]).is_apply_ready());

        let all_rejected = proposal(
            vec![sealed_slice("a")],
            &["f1"],
            vec![FactApproval::new("f1", FactApprovalState::Rejected)],
        );
        let decision = evaluate_apply_gate(&all_rejected, &["a"]);
        assert!(!decision.is_apply_ready());
        assert!(decision.withheld_fact_ids.is_empty());
        assert_eq!(decision.rejected_fact_ids, strings(&["f1"]));
    }

    #[test]
    fn proposal_hash_ignores_label_and_input_order_but_not_content() {
        let base = proposal(
            vec![sealed_slice("a"), sealed_slice("b")],
            &["f1", "f2"],
            vec![approved("f1"), approved("f2")],
        );
        let mut relabelled = base.clone();
        relabelled.proposal_id = "proposal-2".to_string();
        relabelled.slices.reverse();
        relabelled.consolidated_diff_refs.reverse();
        relabelled.fact_approvals.reverse();
        assert_eq!(proposal_hash(&base), proposal_hash(&relabelled));
        assert_eq!(base.content_hash(), relabelled.content_hash());

        let mut changed = base.clone();
        changed.fact_approvals[0].state = FactApprovalState::Rejected;
        assert_ne!(proposal_hash(&base), proposal_hash(&changed));
    }

    #[test]
    fn compounding_guard_admits_each_proposal_once() {
        let first = proposal(vec![sealed_slice("a")], &["f1"], vec![approved("f1")]);
        let replay = {
            let mut copy = first.clone();
            copy.proposal_id = "replay-label".to_string();
            copy
        };
        let different = proposal(
            vec![sealed_slice("a")],
            &["f1", "f2"],
            vec![approved("f1"), approved("f2")],
        );

        let mut guard = CompoundingGuard::new();
        assert!(guard.is_empty());
        let admitted = guard.apply_once(&first);
        assert!(admitted.is_apply());
        assert!(guard.has_applied(&first));

        let replayed = guard.apply_once(&replay);
        assert!(!replayed.is_apply());
        assert_eq!(replayed.hash(), admitted.hash());
        assert_eq!(guard.len(), 1);

        assert!(guard.apply_once(&different).is_apply());
        assert_eq!(guard.len(), 2);
    }

    #[test]
    fn dedupe_collapses_replays_keeping_first() {
        let first = proposal(vec![sealed_slice("a")], &["f1"], vec![approved("f1")]);
        let other = proposal(vec![sealed_slice("b")], &["f2"], vec![approved("f2")]);
        let batch = vec![first.clone(), other.clone(), first.clone()];
        let deduped = dedupe_proposals_by_hash(&batch);
        assert_eq!(deduped, vec![first, other]);
    }
}
