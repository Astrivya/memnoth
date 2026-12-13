//! Staged revival of symbols proven unreachable.
//!
//! A symbol that reachability analysis proved dead may be walked back to
//! live only through ordered, owner-gated stages: characterise its current
//! behaviour before any wiring, quarantine it as a bookkeeping root, run it
//! in shadow, and promote it only on owner approval by someone other than
//! the proposer. There is no auto-promotion — every transition is an
//! explicit, validated call. Rollback from a post-shadow stage
//! de-registers the revival root and returns the symbol to the candidate
//! pool with its characterization corpus retained.
//!
//! Timestamps are caller-supplied milliseconds since the Unix epoch, so
//! derivation stays pure and replayable. Burn-down accounting keeps the
//! receipt discipline: `offered + skipped == total` at every ledger read.

use std::fmt;

/// Stage of a revival, in walking order. `RolledBack` is terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RevivalStage {
    /// Proven unreachable by a completed reachability gate; eligible to plan.
    ProvenDead,
    /// A characterization suite pins current behaviour (not specification).
    Characterized,
    /// Registered as a revival root visible to receipts, not to production.
    Quarantined,
    /// Wired behind a disabled-by-default shim; parity workloads only.
    Shadow,
    /// Owner-approved and activated by someone other than the proposer.
    OwnerPromoted,
    /// Revival revoked. Terminal: no outgoing transition.
    RolledBack,
}

impl RevivalStage {
    /// Stable wire label.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProvenDead => "proven_dead",
            Self::Characterized => "characterized",
            Self::Quarantined => "quarantined",
            Self::Shadow => "shadow",
            Self::OwnerPromoted => "owner_promoted",
            Self::RolledBack => "rolled_back",
        }
    }

    /// True only for `RolledBack`, which has no outgoing transition.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::RolledBack)
    }

    /// Forward-walk position, `None` for the terminal stage. Stages may be
    /// advanced only to the immediate successor.
    pub fn forward_rank(self) -> Option<u8> {
        match self {
            Self::ProvenDead => Some(0),
            Self::Characterized => Some(1),
            Self::Quarantined => Some(2),
            Self::Shadow => Some(3),
            Self::OwnerPromoted => Some(4),
            Self::RolledBack => None,
        }
    }

    /// The only legal forward successor, if any.
    pub fn next_forward(self) -> Option<Self> {
        match self {
            Self::ProvenDead => Some(Self::Characterized),
            Self::Characterized => Some(Self::Quarantined),
            Self::Quarantined => Some(Self::Shadow),
            Self::Shadow => Some(Self::OwnerPromoted),
            Self::OwnerPromoted | Self::RolledBack => None,
        }
    }

    /// Rollback de-registers the root, so it is defined only once the
    /// revival is post-shadow: from `Shadow` or `OwnerPromoted`.
    pub fn can_rollback(self) -> bool {
        matches!(self, Self::Shadow | Self::OwnerPromoted)
    }
}

impl fmt::Display for RevivalStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Identity of the revived symbol: where it lives, its qualified name, and
/// the fingerprint the reachability verdict was computed against.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SymbolIdentity {
    /// Source path containing the symbol.
    pub path: String,
    /// Qualified (container-scoped) symbol name.
    pub qualified_name: String,
    /// Fingerprint keying the verdict this record derives from.
    pub fingerprint: String,
}

/// Why a record could not be constructed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevivalRecordError {
    /// A required identity field was empty or blank.
    EmptyIdentity(&'static str),
    /// Owner was empty or blank.
    EmptyOwner,
    /// Proposer was empty or blank.
    EmptyProposer,
    /// No evidence references were supplied.
    MissingEvidence,
    /// An evidence reference was empty or blank.
    EmptyEvidenceRef,
    /// A timestamp input was negative.
    NegativeTimestamp,
}

impl fmt::Display for RevivalRecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyIdentity(field) => write!(f, "symbol identity field is empty: {field}"),
            Self::EmptyOwner => f.write_str("revival owner is empty"),
            Self::EmptyProposer => f.write_str("revival proposer is empty"),
            Self::MissingEvidence => f.write_str("revival requires at least one evidence ref"),
            Self::EmptyEvidenceRef => f.write_str("evidence ref is empty"),
            Self::NegativeTimestamp => f.write_str("timestamp input is negative"),
        }
    }
}

impl std::error::Error for RevivalRecordError {}

fn non_blank(s: &str) -> bool {
    !s.trim().is_empty()
}

impl SymbolIdentity {
    /// Build an identity; every field must be non-blank.
    pub fn new(
        path: impl Into<String>,
        qualified_name: impl Into<String>,
        fingerprint: impl Into<String>,
    ) -> Result<Self, RevivalRecordError> {
        let identity = Self {
            path: path.into(),
            qualified_name: qualified_name.into(),
            fingerprint: fingerprint.into(),
        };
        for (field, value) in [
            ("path", &identity.path),
            ("qualified_name", &identity.qualified_name),
            ("fingerprint", &identity.fingerprint),
        ] {
            if !non_blank(value) {
                return Err(RevivalRecordError::EmptyIdentity(field));
            }
        }
        Ok(identity)
    }
}

/// One symbol's revival ledger entry, from proof of death to promotion or
/// rollback. `promoted_at_ms` is retained after a later rollback so the
/// ledger keeps the full history in one record.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RevivalRecord {
    /// Symbol being revived.
    pub symbol: SymbolIdentity,
    /// Current stage.
    pub stage: RevivalStage,
    /// Evidence refs backing the proof of death (receipt or record ids).
    pub evidence_refs: Vec<String>,
    /// Characterization test refs pinning current behaviour.
    pub characterization_test_refs: Vec<String>,
    /// CODEOWNERS-resolved owner accountable for promotion.
    pub owner: String,
    /// Who proposed the revival; may not approve its own promotion.
    pub proposer: String,
    /// Approver recorded at promotion; `None` until then.
    pub approved_by: Option<String>,
    /// Creation time, ms since the Unix epoch (caller input).
    pub created_at_ms: i64,
    /// Last transition time, ms since the Unix epoch (caller input).
    pub updated_at_ms: i64,
    /// Promotion time, if promoted. Retained across a later rollback.
    pub promoted_at_ms: Option<i64>,
    /// Rollback time, if rolled back.
    pub rolled_back_at_ms: Option<i64>,
}

impl RevivalRecord {
    /// Open a record at `ProvenDead`. Evidence is mandatory: a revival
    /// without the receipt that proved the symbol dead does not start.
    pub fn new(
        symbol: SymbolIdentity,
        owner: impl Into<String>,
        proposer: impl Into<String>,
        evidence_refs: Vec<String>,
        now_ms: i64,
    ) -> Result<Self, RevivalRecordError> {
        let owner = owner.into();
        let proposer = proposer.into();
        if !non_blank(&owner) {
            return Err(RevivalRecordError::EmptyOwner);
        }
        if !non_blank(&proposer) {
            return Err(RevivalRecordError::EmptyProposer);
        }
        if evidence_refs.is_empty() {
            return Err(RevivalRecordError::MissingEvidence);
        }
        if evidence_refs.iter().any(|r| !non_blank(r)) {
            return Err(RevivalRecordError::EmptyEvidenceRef);
        }
        if now_ms < 0 {
            return Err(RevivalRecordError::NegativeTimestamp);
        }
        Ok(Self {
            symbol,
            stage: RevivalStage::ProvenDead,
            evidence_refs,
            characterization_test_refs: Vec::new(),
            owner,
            proposer,
            approved_by: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            promoted_at_ms: None,
            rolled_back_at_ms: None,
        })
    }

    /// Advance or roll back this record. See [`transition`].
    pub fn transition_to(
        &mut self,
        target: RevivalStage,
        input: &TransitionInput<'_>,
        now_ms: i64,
    ) -> Result<(), RevivalTransitionError> {
        transition(self, target, input, now_ms)
    }

    /// Number of pinned characterization tests.
    pub fn characterization_count(&self) -> usize {
        self.characterization_test_refs.len()
    }
}

/// Caller-supplied inputs for one transition. `proposer` and `approver`
/// are separate inputs by design: promotion refuses `approver == proposer`.
#[derive(Debug, Clone, Copy)]
pub struct TransitionInput<'a> {
    /// Who proposes/drives this transition.
    pub proposer: &'a str,
    /// Promotion approver; required only when targeting `OwnerPromoted`.
    pub approver: Option<&'a str>,
    /// Characterization refs to merge into the record on this transition.
    pub characterization_test_refs: &'a [String],
}

impl<'a> TransitionInput<'a> {
    /// Input carrying no new characterization refs.
    pub fn new(proposer: &'a str) -> Self {
        Self {
            proposer,
            approver: None,
            characterization_test_refs: &[],
        }
    }

    /// Input carrying an approver for owner promotion.
    pub fn with_approver(proposer: &'a str, approver: &'a str) -> Self {
        Self {
            proposer,
            approver: Some(approver),
            characterization_test_refs: &[],
        }
    }

    /// Input carrying characterization refs to pin on this transition.
    pub fn with_characterization(proposer: &'a str, refs: &'a [String]) -> Self {
        Self {
            proposer,
            approver: None,
            characterization_test_refs: refs,
        }
    }
}

/// Why a transition was refused. A refused transition mutates nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevivalTransitionError {
    /// Source stage is terminal (`RolledBack`).
    Terminal { from: RevivalStage },
    /// Target is not the immediate forward successor of the source.
    OutOfOrder {
        from: RevivalStage,
        to: RevivalStage,
    },
    /// Rollback target from a stage that cannot roll back.
    RollbackNotAllowed { from: RevivalStage },
    /// Proposer input was empty or blank.
    EmptyProposer,
    /// Promotion without an approver input.
    MissingApprover,
    /// Approver is the proposer: no self-approval.
    SelfApproval { proposer: String },
    /// Approver is not the record owner.
    ApproverNotOwner { approver: String, owner: String },
    /// No characterization refs on the record or in the input.
    MissingCharacterization,
    /// The record carries no evidence refs.
    MissingEvidence,
    /// `now_ms` predates the record's last transition.
    NonMonotonicTimestamp { now_ms: i64, updated_at_ms: i64 },
}

impl fmt::Display for RevivalTransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Terminal { from } => write!(f, "stage {from} is terminal"),
            Self::OutOfOrder { from, to } => {
                write!(
                    f,
                    "illegal transition {from} -> {to}: stages advance one step"
                )
            }
            Self::RollbackNotAllowed { from } => {
                write!(f, "rollback is not allowed from {from}")
            }
            Self::EmptyProposer => f.write_str("transition proposer is empty"),
            Self::MissingApprover => f.write_str("promotion requires an approver"),
            Self::SelfApproval { proposer } => {
                write!(f, "proposer {proposer} may not approve own promotion")
            }
            Self::ApproverNotOwner { approver, owner } => {
                write!(f, "approver {approver} is not the revival owner {owner}")
            }
            Self::MissingCharacterization => f.write_str("no characterization test refs pinned"),
            Self::MissingEvidence => f.write_str("revival record carries no evidence refs"),
            Self::NonMonotonicTimestamp {
                now_ms,
                updated_at_ms,
            } => write!(
                f,
                "timestamp {now_ms} predates last transition at {updated_at_ms}"
            ),
        }
    }
}

impl std::error::Error for RevivalTransitionError {}

/// Validate and apply one stage transition.
///
/// Forward moves advance exactly one stage. Entering `Characterized`
/// requires characterization refs (on the record or in the input); every
/// later forward stage requires the record to carry them. Entering
/// `OwnerPromoted` additionally requires an approver who is the record
/// owner and not the proposer. `RolledBack` is allowed only from a
/// post-shadow stage (`Shadow` or `OwnerPromoted`). On success the
/// record's stage and `updated_at_ms` advance, input characterization
/// refs are merged without duplicates, and promotion/rollback stamps
/// are set. On refusal nothing is mutated.
pub fn transition(
    record: &mut RevivalRecord,
    target: RevivalStage,
    input: &TransitionInput<'_>,
    now_ms: i64,
) -> Result<(), RevivalTransitionError> {
    let from = record.stage;
    if now_ms < record.updated_at_ms {
        return Err(RevivalTransitionError::NonMonotonicTimestamp {
            now_ms,
            updated_at_ms: record.updated_at_ms,
        });
    }
    if from.is_terminal() {
        return Err(RevivalTransitionError::Terminal { from });
    }
    if !non_blank(input.proposer) {
        return Err(RevivalTransitionError::EmptyProposer);
    }
    if record.evidence_refs.is_empty() {
        return Err(RevivalTransitionError::MissingEvidence);
    }

    let has_characterization = !record.characterization_test_refs.is_empty()
        || input
            .characterization_test_refs
            .iter()
            .any(|r| non_blank(r));

    let mut approver: Option<String> = None;
    if target == RevivalStage::RolledBack {
        if !from.can_rollback() {
            return Err(RevivalTransitionError::RollbackNotAllowed { from });
        }
    } else {
        if from.next_forward() != Some(target) {
            return Err(RevivalTransitionError::OutOfOrder { from, to: target });
        }
        if target != RevivalStage::ProvenDead && !has_characterization {
            return Err(RevivalTransitionError::MissingCharacterization);
        }
        if target == RevivalStage::OwnerPromoted {
            let candidate = input
                .approver
                .map(str::trim)
                .filter(|a| !a.is_empty())
                .ok_or(RevivalTransitionError::MissingApprover)?;
            if candidate == input.proposer.trim() {
                return Err(RevivalTransitionError::SelfApproval {
                    proposer: input.proposer.trim().to_string(),
                });
            }
            if candidate != record.owner {
                return Err(RevivalTransitionError::ApproverNotOwner {
                    approver: candidate.to_string(),
                    owner: record.owner.clone(),
                });
            }
            approver = Some(candidate.to_string());
        }
    }

    for reference in input.characterization_test_refs {
        if non_blank(reference) && !record.characterization_test_refs.contains(reference) {
            record.characterization_test_refs.push(reference.clone());
        }
    }
    record.stage = target;
    record.updated_at_ms = now_ms;
    match target {
        RevivalStage::OwnerPromoted => {
            record.promoted_at_ms = Some(now_ms);
            record.approved_by = approver;
        }
        RevivalStage::RolledBack => record.rolled_back_at_ms = Some(now_ms),
        _ => {}
    }
    Ok(())
}

/// Burn-down accounting over a revival scope: everything in scope is
/// either offered (in the pipeline or presented) or skipped (abstained),
/// and the two always reconcile against the in-scope total.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct RevivalBurnDown {
    /// Records still offered in the revival pipeline.
    pub offered: u64,
    /// Records skipped: abstained, refused, or rolled back out of flight.
    pub skipped: u64,
}

impl RevivalBurnDown {
    /// Empty accounting.
    pub const EMPTY: Self = Self {
        offered: 0,
        skipped: 0,
    };

    /// Build from presented counts.
    pub fn new(offered: u64, skipped: u64) -> Self {
        Self { offered, skipped }
    }

    /// In-scope total. Saturates rather than wrapping on absurd inputs.
    pub fn total(self) -> u64 {
        self.offered.saturating_add(self.skipped)
    }

    /// True when `offered + skipped` reconciles with the in-scope total.
    pub fn reconciles(self, total: u64) -> bool {
        self.total() == total
    }

    /// Fold another accounting period into this one.
    pub fn add(&mut self, other: Self) {
        self.offered = self.offered.saturating_add(other.offered);
        self.skipped = self.skipped.saturating_add(other.skipped);
    }

    /// Tally records: offered counts every record still in flight
    /// (any stage except `RolledBack`); skipped counts rolled-back
    /// records, which have left the pipeline but stay in the ledger.
    pub fn tally(records: &[RevivalRecord]) -> Self {
        let mut tally = Self::EMPTY;
        for record in records {
            if record.stage == RevivalStage::RolledBack {
                tally.skipped += 1;
            } else {
                tally.offered += 1;
            }
        }
        tally
    }
}
