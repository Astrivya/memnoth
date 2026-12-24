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
/// Outcome of offering one fleet proposal to [`apply_ready`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyOutcome {
    /// Whether approved facts were compounded into the proposal queue in
    /// this call. False when the gate blocked the proposal, or when the
    /// compounding guard skipped it as a replay.
    pub applied: bool,
    /// Whether the compounding guard skipped this proposal as a replay of
    /// an already-applied content hash. Nothing was written in that case.
    pub replay_skipped: bool,
    /// Content hash of the proposal this outcome binds to.
    pub proposal_hash: String,
    /// Engine proposal ids newly created by this call, in gate (diff)
    /// order. A fact that joined an identical already-open card
    /// contributes no id here; that card is findable through the engine's
    /// proposal list.
    pub created_proposal_ids: Vec<i64>,
    /// Facts the gate approved, in diff order. On a blocked call this is
    /// the gate's accounting only — none of them were written.
    pub approved_fact_ids: Vec<String>,
    /// Facts the gate withheld: no approval, a `Pending`/`Edited` state,
    /// or a blank identifier.
    pub withheld_fact_ids: Vec<String>,
    /// Facts the gate recorded as rejected: decided, excluded from apply,
    /// retained as evidence of the decision.
    pub rejected_fact_ids: Vec<String>,
}
