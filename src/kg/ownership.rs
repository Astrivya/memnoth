//! Ownership inference core: candidates, attestation, drift, abstention.
//!
//! This module is a pure core. It proposes and never decides: an inferred
//! candidate is a routing suggestion backed by evidence, not a declared
//! owner, not an attested owner, and never by itself the holder of a
//! coverage duty. The three classes — declared, inferred, attested — are
//! always labelled and never merged, and nothing here grants access.
//!
//! The only path from candidate to attested is a named human accepting a
//! proposal made by someone else. Abstaining is a first-class outcome: when
//! the evidence is thin, bot-dominated, or identity-ambiguous, ranking
//! returns a reason instead of a guess. Every weight and threshold lives in
//! an explicit, versioned configuration so a stored basis stays replayable.

/// Strength of the identifier binding a person to evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IdentityStrength {
    /// Bound to an exact identifier (canonical address or signed-in id).
    Strong,
    /// A free-text display string only; never merged by display name.
    Weak,
}

/// Kind of evidence behind a candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EvidenceKind {
    /// Lines still attributed to the person.
    SurvivingAuthorship,
    /// A commit touching the subject.
    Touch,
    /// A test authored for the subject.
    TestAuthorship,
    /// A recorded decision on the subject.
    VaultDecision,
    /// An imported approval; present only when a review source exists.
    ReviewApproval,
}

/// One pinned piece of evidence behind a candidate.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EvidenceRef {
    /// What kind of evidence this is.
    pub kind: EvidenceKind,
    /// Opaque reference: a commit id, a path and line, or a record id.
    pub reference: String,
}

impl EvidenceRef {
    /// Build a reference from its kind and opaque reference string.
    pub fn new(kind: EvidenceKind, reference: impl Into<String>) -> Self {
        Self {
            kind,
            reference: reference.into(),
        }
    }
}

/// Per-signal counts behind a candidate, before any weighting.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Basis {
    /// Lines still attributed to the person.
    pub surviving_lines: u64,
    /// Distinct touching commits.
    pub touches: u64,
    /// Tests authored for the subject.
    pub tests_authored: u64,
    /// Typed decisions proposed or accepted on the subject.
    pub vault_decisions: u64,
    /// Imported approvals, or `None` when no review source was imported.
    /// Absent evidence is never treated as a zero count of approvals.
    pub review_approvals: Option<u64>,
    /// Days since the most recent touch at derivation time.
    pub last_touch_days: Option<u32>,
    /// Lines excluded before scoring (bot, generated, or vendored).
    pub excluded_lines: u64,
    /// How strongly the person identifier is bound to this evidence.
    pub identity_strength: IdentityStrength,
}

impl Basis {
    /// True when no signal at all was recorded.
    pub fn is_zero(&self) -> bool {
        self.surviving_lines == 0
            && self.touches == 0
            && self.tests_authored == 0
            && self.vault_decisions == 0
            && self.review_approvals.unwrap_or(0) == 0
    }

    /// Excluded share of attributed lines, in permille (0..=1000).
    pub fn excluded_permille(&self) -> u32 {
        let total = self.surviving_lines.saturating_add(self.excluded_lines);
        if total == 0 {
            return 0;
        }
        let per_mille = (self.excluded_lines as u128 * 1000) / total as u128;
        per_mille.min(1000) as u32
    }
}

/// Versioned scoring parameters. Changing any weight requires a new
/// version; the version is stamped on every candidate and replayed
/// against it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DerivationProfile {
    /// Algorithm and weights version.
    pub version: u32,
    /// Weight per surviving line.
    pub surviving_line_weight: u64,
    /// Weight per touching commit.
    pub touch_weight: u64,
    /// Weight per authored test.
    pub test_weight: u64,
    /// Weight per typed decision.
    pub vault_weight: u64,
    /// Weight per imported approval.
    pub review_weight: u64,
    /// Recency half-life in days; the score halves per elapsed half-life.
    pub half_life_days: u32,
}

/// Derivation version 1 parameters.
pub const DERIVATION_V1: DerivationProfile = DerivationProfile {
    version: 1,
    surviving_line_weight: 10,
    touch_weight: 25,
    test_weight: 40,
    vault_weight: 30,
    review_weight: 50,
    half_life_days: 180,
};

/// Deterministic integer score for a basis under a profile.
///
/// Integer arithmetic only, so the result is identical on every platform.
/// The weighted sum is halved once per elapsed half-life; a basis with no
/// recorded touch date scores zero.
pub fn candidate_score(basis: &Basis, profile: &DerivationProfile) -> u64 {
    let Some(days_since_touch) = basis.last_touch_days else {
        return 0;
    };
    let half_life = u64::from(profile.half_life_days.max(1));
    let halvings = u64::from(days_since_touch) / half_life;
    let base = basis
        .surviving_lines
        .saturating_mul(profile.surviving_line_weight)
        .saturating_add(basis.touches.saturating_mul(profile.touch_weight))
        .saturating_add(basis.tests_authored.saturating_mul(profile.test_weight))
        .saturating_add(basis.vault_decisions.saturating_mul(profile.vault_weight))
        .saturating_add(
            basis
                .review_approvals
                .unwrap_or(0)
                .saturating_mul(profile.review_weight),
        );
    if halvings >= 64 { 0 } else { base >> halvings }
}

/// A person proposed, from evidence, for a subject (path or symbol cohort).
///
/// A candidate is a suggestion to a human or agent. It is not a declared
/// owner and not proof of any duty; only attestation promotes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerCandidate {
    /// Path or symbol cohort the candidate is proposed for.
    pub subject: String,
    /// Canonical person identifier; never a merged display name.
    pub person_id: String,
    /// Evidence behind the proposal.
    pub evidence: Vec<EvidenceRef>,
    /// Per-signal counts behind the proposal.
    pub basis: Basis,
    /// Derivation version the basis was computed under.
    pub derivation_version: u32,
}

impl OwnerCandidate {
    /// True when excluded lines dominate the attributed lines.
    pub fn is_bot_dominated(&self, max_excluded_permille: u32) -> bool {
        self.basis.excluded_permille() > max_excluded_permille
    }

    /// True when weak-identity decision records are the only evidence:
    /// corroboration, never a standalone basis for a candidate.
    pub fn has_only_weak_vault_evidence(&self) -> bool {
        let basis = &self.basis;
        basis.identity_strength == IdentityStrength::Weak
            && basis.surviving_lines == 0
            && basis.touches == 0
            && basis.tests_authored == 0
            && basis.review_approvals.unwrap_or(0) == 0
            && basis.vault_decisions > 0
    }
}

/// Why ranking abstained instead of returning candidates.
///
/// Stored on the answer, never on an edge: abstention creates nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AbstainReason {
    /// Too little history to derive anyone.
    InsufficientHistory,
    /// The cohort is dominated by excluded (bot/generated) lines.
    BotDominated,
    /// The only evidence binds weakly to an ambiguous identity.
    IdentityAmbiguous,
    /// Layers disagree; shown to a human, never merged into an answer.
    LayersConflicted,
    /// The graph snapshot behind the evidence is stale.
    StaleGraph,
    /// No usable decision-record link for the subject.
    NoVaultLink,
}

impl AbstainReason {
    /// Stable machine-readable code for receipts.
    pub fn as_str(self) -> &'static str {
        match self {
            AbstainReason::InsufficientHistory => "insufficient-history",
            AbstainReason::BotDominated => "bot-dominated",
            AbstainReason::IdentityAmbiguous => "identity-ambiguous",
            AbstainReason::LayersConflicted => "layers-conflicted",
            AbstainReason::StaleGraph => "stale-graph",
            AbstainReason::NoVaultLink => "no-vault-link",
        }
    }
}

/// Ranking bars and output size. Bars are configuration set with the
/// teams being measured, never defaults presented as findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RankConfig {
    /// Scoring parameters to apply.
    pub profile: DerivationProfile,
    /// Minimum touching commits for eligibility.
    pub min_touches: u64,
    /// Minimum surviving lines for eligibility.
    pub min_surviving_lines: u64,
    /// Maximum excluded share, in permille, before a candidate is dropped.
    pub max_excluded_permille: u32,
    /// Maximum candidates returned; values below 1 are read as 1.
    pub top_k: usize,
}

/// One ranked candidate with its score and 1-based rank.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankedCandidate {
    /// The candidate, unchanged.
    pub candidate: OwnerCandidate,
    /// Deterministic score under the profile in use.
    pub score_micros: u64,
    /// 1-based position in the ranking.
    pub rank: usize,
}

/// Outcome of [`candidate_rank`]: a ranking, or an abstention with reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RankOutcome {
    /// Eligible candidates, best first.
    Ranked(Vec<RankedCandidate>),
    /// No ranking emitted; the reason is the answer.
    Abstain(AbstainReason),
}

/// Rank the candidates for one subject, deterministically.
///
/// Pure function of its inputs: no clock, no I/O, no iteration-order
/// dependence. Candidates for other subjects are ignored. Ordering is
/// score descending, then surviving lines, touches, recency, and finally
/// person identifier ascending, so the result is a total order.
///
/// Abstention precedence: no candidates for the subject yields
/// `InsufficientHistory`; a cohort where every candidate is
/// bot-dominated yields `BotDominated`; a cohort whose only non-bot
/// evidence is weak-identity decision records yields
/// `IdentityAmbiguous`; otherwise, if nobody clears the configured bars,
/// `InsufficientHistory`. `LayersConflicted`, `StaleGraph`, and
/// `NoVaultLink` are answer-level reasons produced by later layers.
pub fn candidate_rank(
    candidates: &[OwnerCandidate],
    subject: &str,
    config: &RankConfig,
) -> RankOutcome {
    let for_subject: Vec<&OwnerCandidate> = candidates
        .iter()
        .filter(|candidate| candidate.subject == subject)
        .collect();
    if for_subject.is_empty() {
        return RankOutcome::Abstain(AbstainReason::InsufficientHistory);
    }
    if for_subject
        .iter()
        .all(|candidate| candidate.is_bot_dominated(config.max_excluded_permille))
    {
        return RankOutcome::Abstain(AbstainReason::BotDominated);
    }

    let kept: Vec<&OwnerCandidate> = for_subject
        .iter()
        .copied()
        .filter(|candidate| !candidate.is_bot_dominated(config.max_excluded_permille))
        .collect();
    let mut saw_weak_vault_only = false;
    let mut eligible: Vec<&OwnerCandidate> = Vec::new();
    for candidate in kept {
        if candidate.has_only_weak_vault_evidence() {
            saw_weak_vault_only = true;
            continue;
        }
        if candidate.basis.touches >= config.min_touches
            && candidate.basis.surviving_lines >= config.min_surviving_lines
        {
            eligible.push(candidate);
        }
    }
    if eligible.is_empty() {
        return RankOutcome::Abstain(if saw_weak_vault_only {
            AbstainReason::IdentityAmbiguous
        } else {
            AbstainReason::InsufficientHistory
        });
    }

    let mut scored: Vec<(u64, &OwnerCandidate)> = eligible
        .into_iter()
        .map(|candidate| {
            (
                candidate_score(&candidate.basis, &config.profile),
                candidate,
            )
        })
        .collect();
    scored.sort_by(|(score_a, a), (score_b, b)| {
        score_b
            .cmp(score_a)
            .then_with(|| b.basis.surviving_lines.cmp(&a.basis.surviving_lines))
            .then_with(|| b.basis.touches.cmp(&a.basis.touches))
            .then_with(|| {
                a.basis
                    .last_touch_days
                    .unwrap_or(u32::MAX)
                    .cmp(&b.basis.last_touch_days.unwrap_or(u32::MAX))
            })
            .then_with(|| a.person_id.cmp(&b.person_id))
            .then_with(|| a.subject.cmp(&b.subject))
    });

    let top_k = config.top_k.max(1);
    let ranked = scored
        .into_iter()
        .take(top_k)
        .enumerate()
        .map(|(index, (score_micros, candidate))| RankedCandidate {
            candidate: candidate.clone(),
            score_micros,
            rank: index + 1,
        })
        .collect();
    RankOutcome::Ranked(ranked)
}

/// Attestation lifecycle: an inferred candidate, an accepted proposal,
/// then stale pending evidence-anchored review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttestationState {
    /// Derived, not yet accepted by a named human.
    Inferred,
    /// Accepted by a named human other than the proposer.
    Attested,
    /// Review due: a later touch, a superseding declaration, or no touch.
    Stale,
}

impl AttestationState {
    /// The only legal transitions: Inferred to Attested, Attested to Stale.
    pub const fn can_transition(from: AttestationState, to: AttestationState) -> bool {
        matches!(
            (from, to),
            (AttestationState::Inferred, AttestationState::Attested)
                | (AttestationState::Attested, AttestationState::Stale)
        )
    }
}

/// Why an attestation transition was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttestationError {
    /// The requested move is not in the lifecycle.
    InvalidTransition {
        /// State the attestation was in.
        from: AttestationState,
        /// State the caller attempted.
        to: AttestationState,
    },
    /// The proposer cannot accept their own proposal.
    SelfAttestation,
    /// A required actor or evidence field was empty.
    EmptyField(&'static str),
}

/// One step in the attestation lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttestationEvent<'a> {
    /// A named human accepts the proposal, with evidence-anchored review.
    Attest {
        /// Person accepting; must differ from the proposer.
        accepted_by: &'a str,
        /// What evidence will make this review due.
        review_due_evidence: &'a str,
    },
    /// Review has come due; the attestation no longer routes as current.
    MarkStale {
        /// The evidence that triggered review.
        trigger: &'a str,
    },
}

/// A candidate carried through proposal and attestation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attestation {
    /// Path or symbol cohort the attestation covers.
    pub subject: String,
    /// Canonical person identifier attested for the subject.
    pub person_id: String,
    /// Person who proposed the candidate.
    pub proposer_id: String,
    /// Person who accepted, once attested.
    pub accepted_by: Option<String>,
    /// Current lifecycle state.
    pub state: AttestationState,
    /// Derivation version the underlying candidate was computed under.
    pub derivation_version: u32,
    /// Evidence that will make this attestation review due, once attested.
    pub review_due_evidence: Option<String>,
    /// Evidence that made it stale, once stale.
    pub stale_trigger: Option<String>,
}

impl Attestation {
    /// Open an attestation in the inferred state.
    pub fn new(
        subject: impl Into<String>,
        person_id: impl Into<String>,
        proposer_id: impl Into<String>,
        derivation_version: u32,
    ) -> Self {
        Self {
            subject: subject.into(),
            person_id: person_id.into(),
            proposer_id: proposer_id.into(),
            accepted_by: None,
            state: AttestationState::Inferred,
            derivation_version,
            review_due_evidence: None,
            stale_trigger: None,
        }
    }

    /// Apply one lifecycle event. Refusals leave the state unchanged.
    pub fn apply(&mut self, event: AttestationEvent<'_>) -> Result<(), AttestationError> {
        match event {
            AttestationEvent::Attest {
                accepted_by,
                review_due_evidence,
            } => {
                if !AttestationState::can_transition(self.state, AttestationState::Attested) {
                    return Err(AttestationError::InvalidTransition {
                        from: self.state,
                        to: AttestationState::Attested,
                    });
                }
                let accepted_by = non_empty(accepted_by, "accepted_by")?;
                let review_due = non_empty(review_due_evidence, "review_due_evidence")?;
                if accepted_by == self.proposer_id {
                    return Err(AttestationError::SelfAttestation);
                }
                self.accepted_by = Some(accepted_by.to_string());
                self.review_due_evidence = Some(review_due.to_string());
                self.state = AttestationState::Attested;
                Ok(())
            }
            AttestationEvent::MarkStale { trigger } => {
                if !AttestationState::can_transition(self.state, AttestationState::Stale) {
                    return Err(AttestationError::InvalidTransition {
                        from: self.state,
                        to: AttestationState::Stale,
                    });
                }
                let trigger = non_empty(trigger, "trigger")?;
                self.stale_trigger = Some(trigger.to_string());
                self.state = AttestationState::Stale;
                Ok(())
            }
        }
    }

    /// True only while attested and not yet stale.
    pub fn is_current(&self) -> bool {
        self.state == AttestationState::Attested
    }
}

fn non_empty<'a>(value: &'a str, field: &'static str) -> Result<&'a str, AttestationError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(AttestationError::EmptyField(field))
    } else {
        Ok(trimmed)
    }
}

/// A recorded rejection: anti-evidence for a derivation version, kept
/// rather than deleted so a later version can be judged against it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttestationRejection {
    /// Path or symbol cohort the candidate covered.
    pub subject: String,
    /// Canonical person identifier that was rejected.
    pub person_id: String,
    /// Person who proposed the candidate.
    pub proposer_id: String,
    /// Person who rejected it.
    pub rejected_by: String,
    /// Reason given at rejection.
    pub reason: String,
    /// Derivation version the candidate was computed under.
    pub derivation_version: u32,
}

/// Kind of divergence between declared ownership and derived evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriftKind {
    /// The declared holder has no basis while a candidate clears the bar.
    DeclaredHolderInactive,
    /// A hot subject has a clearing candidate and no declared holder.
    UnownedHotPath,
    /// An attestation has gone stale and awaits review.
    ExpiredAttestation,
    /// Exactly one expert and no attested deputy.
    SingleExpertSilo,
}

/// One declared-ownership fact, as read from the declared source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredOwnership {
    /// Path or symbol cohort.
    pub subject: String,
    /// Declared holder identifier, or `None` when unowned.
    pub person_id: Option<String>,
    /// Pinned source references for the declaration.
    pub evidence: Vec<EvidenceRef>,
}

/// A single drift finding: a proposal to review, never a reassignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriftFinding {
    /// Path or symbol cohort the finding covers.
    pub subject: String,
    /// What kind of divergence this is.
    pub kind: DriftKind,
    /// Declared holder, when the subject has one.
    pub declared_person_id: Option<String>,
    /// Top derived candidate, when the finding carries one.
    pub candidate_person_id: Option<String>,
    /// Basis snapshot behind the candidate, when present.
    pub candidate_basis: Option<Basis>,
    /// Derivation version the basis was computed under.
    pub derivation_version: u32,
    /// Evidence behind the finding.
    pub evidence: Vec<EvidenceRef>,
}

/// Detect drift between a declared holder and the top derived candidate.
///
/// Returns `UnownedHotPath` when the subject is unowned and the candidate
/// clears the bar, and `DeclaredHolderInactive` when the declared holder
/// has no basis (or a zero basis) while the candidate clears the bar.
/// Every other case — no candidate, candidate below the bar, or a holder
/// with a live basis — yields `None`. Expired attestations and silos are
/// findings constructed by their callers from attestation state and
/// candidate counts.
pub fn detect_drift(
    declared: &DeclaredOwnership,
    declared_basis: Option<&Basis>,
    candidate: Option<&OwnerCandidate>,
    candidate_clears_bar: bool,
) -> Option<DriftFinding> {
    let candidate = candidate?;
    if !candidate_clears_bar {
        return None;
    }
    let kind = match &declared.person_id {
        None => DriftKind::UnownedHotPath,
        Some(_) => {
            let holder_inactive = declared_basis.is_none_or(Basis::is_zero);
            if !holder_inactive {
                return None;
            }
            DriftKind::DeclaredHolderInactive
        }
    };
    let mut evidence = declared.evidence.clone();
    evidence.extend(candidate.evidence.iter().cloned());
    Some(DriftFinding {
        subject: declared.subject.clone(),
        kind,
        declared_person_id: declared.person_id.clone(),
        candidate_person_id: Some(candidate.person_id.clone()),
        candidate_basis: Some(candidate.basis.clone()),
        derivation_version: candidate.derivation_version,
        evidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn basis(
        surviving_lines: u64,
        touches: u64,
        tests_authored: u64,
        vault_decisions: u64,
        last_touch_days: Option<u32>,
        excluded_lines: u64,
        identity_strength: IdentityStrength,
    ) -> Basis {
        Basis {
            surviving_lines,
            touches,
            tests_authored,
            vault_decisions,
            review_approvals: None,
            last_touch_days,
            excluded_lines,
            identity_strength,
        }
    }

    fn candidate(subject: &str, person_id: &str, basis: Basis) -> OwnerCandidate {
        OwnerCandidate {
            subject: subject.to_string(),
            person_id: person_id.to_string(),
            evidence: vec![EvidenceRef::new(
                EvidenceKind::SurvivingAuthorship,
                "commit:abc123",
            )],
            basis,
            derivation_version: DERIVATION_V1.version,
        }
    }

    fn rank_config() -> RankConfig {
        RankConfig {
            profile: DERIVATION_V1,
            min_touches: 3,
            min_surviving_lines: 10,
            max_excluded_permille: 500,
            top_k: 5,
        }
    }

    #[test]
    fn ranks_by_score_and_breaks_ties_deterministically() {
        let strong = candidate(
            "src/a.rs",
            "person-b",
            basis(100, 10, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let tied = candidate(
            "src/a.rs",
            "person-a",
            basis(100, 10, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let other_subject = candidate(
            "src/b.rs",
            "person-c",
            basis(999, 99, 9, 9, Some(0), 0, IdentityStrength::Strong),
        );
        let outcome = candidate_rank(
            &[strong, tied.clone(), other_subject],
            "src/a.rs",
            &rank_config(),
        );
        let RankOutcome::Ranked(ranked) = outcome else {
            panic!("expected a ranking, got {outcome:?}");
        };
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].candidate.person_id, "person-a");
        assert_eq!(ranked[1].candidate.person_id, "person-b");
        assert_eq!(ranked[0].rank, 1);
        assert_eq!(ranked[1].rank, 2);
        assert_eq!(ranked[0].score_micros, ranked[1].score_micros);
    }

    #[test]
    fn abstains_when_history_is_thin_or_bot_dominated() {
        let thin = candidate(
            "src/a.rs",
            "person-a",
            basis(5, 1, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        assert_eq!(
            candidate_rank(&[thin], "src/a.rs", &rank_config()),
            RankOutcome::Abstain(AbstainReason::InsufficientHistory)
        );

        let bot = candidate(
            "src/a.rs",
            "person-bot",
            basis(10, 50, 0, 0, Some(0), 990, IdentityStrength::Strong),
        );
        assert_eq!(
            candidate_rank(&[bot], "src/a.rs", &rank_config()),
            RankOutcome::Abstain(AbstainReason::BotDominated)
        );
        assert_eq!(AbstainReason::BotDominated.as_str(), "bot-dominated");
    }

    #[test]
    fn weak_vault_only_evidence_never_creates_a_candidate() {
        let weak = candidate(
            "src/a.rs",
            "person-weak",
            basis(0, 0, 0, 4, Some(0), 0, IdentityStrength::Weak),
        );
        assert_eq!(
            candidate_rank(&[weak], "src/a.rs", &rank_config()),
            RankOutcome::Abstain(AbstainReason::IdentityAmbiguous)
        );
    }

    #[test]
    fn attestation_requires_a_second_named_human_then_goes_stale() {
        let mut attestation =
            Attestation::new("src/a.rs", "person-a", "proposer", DERIVATION_V1.version);
        assert_eq!(attestation.state, AttestationState::Inferred);
        assert!(!attestation.is_current());

        assert_eq!(
            attestation.apply(AttestationEvent::Attest {
                accepted_by: "proposer",
                review_due_evidence: "next touch on src/a.rs",
            }),
            Err(AttestationError::SelfAttestation)
        );
        assert_eq!(attestation.state, AttestationState::Inferred);

        attestation
            .apply(AttestationEvent::Attest {
                accepted_by: "approver",
                review_due_evidence: "next touch on src/a.rs",
            })
            .expect("a second named human attests");
        assert!(attestation.is_current());

        attestation
            .apply(AttestationEvent::MarkStale {
                trigger: "commit touching src/a.rs",
            })
            .expect("an attested row goes stale");
        assert_eq!(attestation.state, AttestationState::Stale);
        assert!(!attestation.is_current());

        assert!(matches!(
            attestation.apply(AttestationEvent::MarkStale { trigger: "again" }),
            Err(AttestationError::InvalidTransition { .. })
        ));
    }

    #[test]
    fn drift_flags_an_inactive_declared_holder_only_above_the_bar() {
        let declared = DeclaredOwnership {
            subject: "src/a.rs".to_string(),
            person_id: Some("declared-holder".to_string()),
            evidence: vec![],
        };
        let candidate = candidate(
            "src/a.rs",
            "person-a",
            basis(100, 10, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let zero = basis(0, 0, 0, 0, None, 0, IdentityStrength::Strong);

        let finding = detect_drift(&declared, Some(&zero), Some(&candidate), true)
            .expect("inactive holder plus clearing candidate is drift");
        assert_eq!(finding.kind, DriftKind::DeclaredHolderInactive);
        assert_eq!(
            finding.declared_person_id.as_deref(),
            Some("declared-holder")
        );
        assert_eq!(finding.candidate_person_id.as_deref(), Some("person-a"));

        assert!(detect_drift(&declared, Some(&zero), Some(&candidate), false).is_none());
        let live = basis(50, 5, 0, 0, Some(3), 0, IdentityStrength::Strong);
        assert!(detect_drift(&declared, Some(&live), Some(&candidate), true).is_none());
    }
}
