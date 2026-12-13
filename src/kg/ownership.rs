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
    if halvings >= 64 {
        0
    } else {
        base >> halvings
    }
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

/// A compact snapshot of the attestation-relevant evidence behind a
/// candidate.
///
/// Pure projection of [`Basis`] onto the four counts a human weighs when
/// reviewing a proposal: touching commits, authored tests, recorded
/// decisions, and imported approvals. Absent review evidence is reported
/// as zero; no weighting, recency, or identity signal is carried here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EvidenceSummary {
    /// Distinct touching commits.
    pub touches: u64,
    /// Tests authored for the subject.
    pub tests_authored: u64,
    /// Typed decisions proposed or accepted on the subject.
    pub vault_decisions: u64,
    /// Imported approvals, or zero when no review source was imported.
    pub review_approvals: u64,
}

/// Summarise the attestation-relevant evidence counts of a candidate.
///
/// Pure projection of [`OwnerCandidate::basis`]: no scoring, no clock, no
/// I/O. Each count is read straight from the basis field of the same
/// name; an absent `review_approvals` (`None`) is reported as zero,
/// because absent evidence is never a negative count of approvals.
pub fn evidence_summary(candidate: &OwnerCandidate) -> EvidenceSummary {
    let basis = &candidate.basis;
    EvidenceSummary {
        touches: basis.touches,
        tests_authored: basis.tests_authored,
        vault_decisions: basis.vault_decisions,
        review_approvals: basis.review_approvals.unwrap_or(0),
    }
}

/// Kind of touch a [`TouchRecord`] records, mirroring the per-signal
/// counters on [`Basis`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TouchKind {
    /// A commit authoring or touching the subject.
    Author,
    /// A test authored for the subject.
    Test,
    /// A typed decision recorded on the subject.
    VaultDecision,
    /// An imported approval; present only when a review source exists.
    Review,
}

/// One touch of a subject by a person, as read from a single source.
///
/// A touch is raw input to derivation: it contributes to exactly one
/// [`Basis`] counter by its [`TouchKind::kind`], plus its line counts to
/// the surviving and excluded totals. Callers set the line fields to
/// `None` / 0 for kinds with no line attribution.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TouchRecord {
    /// Opaque record id, carried onto the candidate as an evidence ref.
    pub id: String,
    /// Canonical person identifier; never a merged display name.
    pub person_id: String,
    /// Path or symbol cohort touched.
    pub subject: String,
    /// What kind of touch this is.
    pub kind: TouchKind,
    /// When the touch happened, in milliseconds since the epoch.
    pub at_ms: i64,
    /// Lines from this touch still attributed to the person, or `None`
    /// when not measured for this touch. `None` contributes zero.
    pub lines_surviving: Option<u64>,
    /// Lines from this touch excluded before scoring (bot, generated,
    /// or vendored).
    pub excluded_lines: u64,
    /// How strongly the person identifier is bound to this touch.
    pub identity_strength: IdentityStrength,
}

const MS_PER_DAY: i64 = 86_400_000;

/// Aggregate touches into ownership candidates, one per `(subject,
/// person)` pair, under [`DERIVATION_V1`].
///
/// Pure function of its input: no clock, no I/O. The derivation
/// reference time is the latest `at_ms` across the whole slice, so
/// `last_touch_days` is the whole days between a group's most recent
/// touch and that reference. Per group: `Author` touches count towards
/// `touches`, `Test` towards `tests_authored`, `VaultDecision` towards
/// `vault_decisions`; every touch adds its surviving and excluded lines
/// to those totals. `review_approvals` is `Some(count)` only when the
/// group holds at least one `Review` touch — absent evidence is never a
/// zero count. Identity strength is `Strong` when any touch in the
/// group is `Strong`, otherwise `Weak`.
///
/// Each touch becomes one [`EvidenceRef`] carrying its record id:
/// `Author` touches with surviving lines are `SurvivingAuthorship`,
/// other `Author` touches are `Touch`, and the remaining kinds map to
/// their matching evidence kinds. Evidence is sorted by kind, then
/// reference. Candidates are sorted by subject, then person identifier,
/// because grouping uses a `BTreeMap` keyed on exactly that pair.
/// Empty input yields no candidates.
pub fn generate_candidates(touches: &[TouchRecord]) -> Vec<OwnerCandidate> {
    use std::collections::BTreeMap;

    let Some(reference_ms) = touches.iter().map(|touch| touch.at_ms).max() else {
        return Vec::new();
    };
    let mut groups: BTreeMap<(&str, &str), Vec<&TouchRecord>> = BTreeMap::new();
    for touch in touches {
        groups
            .entry((touch.subject.as_str(), touch.person_id.as_str()))
            .or_default()
            .push(touch);
    }

    groups
        .into_iter()
        .map(|((subject, person_id), group)| {
            let count = |kind: TouchKind| {
                group
                    .iter()
                    .filter(|touch| touch.kind == kind)
                    .fold(0u64, |count, _| count.saturating_add(1))
            };
            let review_count = count(TouchKind::Review);
            let last_touch_ms = group
                .iter()
                .map(|touch| touch.at_ms)
                .max()
                .unwrap_or(reference_ms);
            let days_since_touch = reference_ms.saturating_sub(last_touch_ms).max(0) / MS_PER_DAY;

            let mut evidence: Vec<EvidenceRef> = group
                .iter()
                .map(|touch| {
                    let kind = match touch.kind {
                        TouchKind::Author if touch.lines_surviving.unwrap_or(0) > 0 => {
                            EvidenceKind::SurvivingAuthorship
                        }
                        TouchKind::Author => EvidenceKind::Touch,
                        TouchKind::Test => EvidenceKind::TestAuthorship,
                        TouchKind::VaultDecision => EvidenceKind::VaultDecision,
                        TouchKind::Review => EvidenceKind::ReviewApproval,
                    };
                    EvidenceRef::new(kind, touch.id.clone())
                })
                .collect();
            evidence.sort_by(|a, b| {
                a.kind
                    .cmp(&b.kind)
                    .then_with(|| a.reference.cmp(&b.reference))
            });

            OwnerCandidate {
                subject: subject.to_string(),
                person_id: person_id.to_string(),
                evidence,
                basis: Basis {
                    surviving_lines: group.iter().fold(0u64, |total, touch| {
                        total.saturating_add(touch.lines_surviving.unwrap_or(0))
                    }),
                    touches: count(TouchKind::Author),
                    tests_authored: count(TouchKind::Test),
                    vault_decisions: count(TouchKind::VaultDecision),
                    review_approvals: (review_count > 0).then_some(review_count),
                    last_touch_days: Some(u32::try_from(days_since_touch).unwrap_or(u32::MAX)),
                    excluded_lines: group.iter().fold(0u64, |total, touch| {
                        total.saturating_add(touch.excluded_lines)
                    }),
                    identity_strength: if group
                        .iter()
                        .any(|touch| touch.identity_strength == IdentityStrength::Strong)
                    {
                        IdentityStrength::Strong
                    } else {
                        IdentityStrength::Weak
                    },
                },
                derivation_version: DERIVATION_V1.version,
            }
        })
        .collect()
}

/// Why ranking abstained instead of returning candidates.
///
/// Stored on the answer, never on an edge: abstention creates nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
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

/// Majority-excluded share, in permille, above which a candidate is
/// bot-dominated for the config-free classification in
/// [`ranked_candidates`]: more than half of its attributed lines were
/// excluded. The configured bar in [`candidate_rank`] still governs
/// eligibility there; this constant only mirrors "excluded lines
/// dominate" when no configuration is in scope.
const BOT_DOMINATED_PERMILLE: u32 = 500;

/// How a candidate stands in [`ranked_candidates`]: eligible with its
/// 1-based rank and score, or abstained with the reason.
///
/// The derived ordering puts every `Eligible` before every `Abstain`,
/// then orders eligible rows by rank and abstained rows by
/// [`AbstainReason`] declaration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OwnerRank {
    /// Clears the intrinsic abstentions; `rank` is the 1-based
    /// position among eligible candidates in [`ranked_candidates`]
    /// output.
    Eligible {
        /// 1-based position among eligible candidates.
        rank: usize,
        /// Deterministic score under [`DERIVATION_V1`].
        score_micros: u64,
    },
    /// No ranking emitted for this candidate; the reason is the answer.
    Abstain(AbstainReason),
}

impl OwnerRank {
    /// True when the candidate was ranked eligible.
    pub const fn is_eligible(&self) -> bool {
        matches!(self, OwnerRank::Eligible { .. })
    }

    /// The abstention reason, or `None` when eligible.
    pub const fn abstain_reason(&self) -> Option<AbstainReason> {
        match self {
            OwnerRank::Abstain(reason) => Some(*reason),
            OwnerRank::Eligible { .. } => None,
        }
    }

    /// Stable text token for this rank: the 1-based rank for an
    /// eligible row, or `abstain:<reason>` for an abstained row, where
    /// `<reason>` is the [`AbstainReason::as_str`] code. This is a
    /// debug-free label, suitable for plain-text rendering.
    pub fn label(&self) -> String {
        match self {
            OwnerRank::Eligible { rank, .. } => rank.to_string(),
            OwnerRank::Abstain(reason) => format!("abstain:{}", reason.as_str()),
        }
    }
}

/// One candidate with its [`OwnerRank`], as returned by
/// [`ranked_candidates`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankedOwner {
    /// The candidate, unchanged.
    pub candidate: OwnerCandidate,
    /// Eligible rank or abstention flag.
    pub rank: OwnerRank,
}

/// Rank a mixed-subject candidate list, eligible first, abstained last.
///
/// Pure function of its input: no clock, no I/O, no iteration-order
/// dependence for distinct `(subject, person)` pairs. Unlike
/// [`candidate_rank`], which ranks one subject under configured bars,
/// this function takes no subject or [`RankConfig`]: it flags only the
/// intrinsic abstentions, in `candidate_rank`'s precedence order —
/// bot-dominated (excluded share above half), weak-identity decision
/// records as the only evidence, then a zero basis — and leaves
/// configured bars to `candidate_rank`. Abstained candidates are
/// kept, flagged by [`OwnerRank::Abstain`], never dropped.
///
/// Eligible candidates are ordered by the `candidate_rank` comparator
/// under [`DERIVATION_V1`] (the derivation [`generate_candidates`]
/// stamps): score descending, surviving lines, touches, recency, then
/// subject and person ascending; that position is the 1-based rank.
/// The output is then sorted by rank ordering — eligible before
/// abstain — then subject, then person. Exact `(subject, person)`
/// duplicates keep input order under the stable sort. Empty input
/// yields an empty list.
pub fn ranked_candidates(candidates: &[OwnerCandidate]) -> Vec<RankedOwner> {
    let abstain_reason = |candidate: &OwnerCandidate| {
        if candidate.is_bot_dominated(BOT_DOMINATED_PERMILLE) {
            Some(AbstainReason::BotDominated)
        } else if candidate.has_only_weak_vault_evidence() {
            Some(AbstainReason::IdentityAmbiguous)
        } else if candidate.basis.is_zero() {
            Some(AbstainReason::InsufficientHistory)
        } else {
            None
        }
    };

    let mut eligible: Vec<(u64, &OwnerCandidate)> = Vec::new();
    let mut abstained: Vec<RankedOwner> = Vec::new();
    for candidate in candidates {
        match abstain_reason(candidate) {
            Some(reason) => abstained.push(RankedOwner {
                candidate: candidate.clone(),
                rank: OwnerRank::Abstain(reason),
            }),
            None => eligible.push((candidate_score(&candidate.basis, &DERIVATION_V1), candidate)),
        }
    }

    eligible.sort_by(|(score_a, a), (score_b, b)| {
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
            .then_with(|| a.subject.cmp(&b.subject))
            .then_with(|| a.person_id.cmp(&b.person_id))
    });

    let mut ranked: Vec<RankedOwner> = eligible
        .into_iter()
        .enumerate()
        .map(|(index, (score_micros, candidate))| RankedOwner {
            candidate: candidate.clone(),
            rank: OwnerRank::Eligible {
                rank: index + 1,
                score_micros,
            },
        })
        .collect();
    ranked.extend(abstained);
    ranked.sort_by(|a, b| {
        a.rank
            .cmp(&b.rank)
            .then_with(|| a.candidate.subject.cmp(&b.candidate.subject))
            .then_with(|| a.candidate.person_id.cmp(&b.candidate.person_id))
    });
    ranked
}

/// The top candidate for one subject in a [`ranked_candidates`] list.
///
/// Pure filter over the ranked list: no scoring and no re-ordering, so
/// the caller's [`OwnerRank`] ordering is reused as-is. The result is
/// the first eligible row for `subject` — that subject's best eligible
/// candidate (its per-subject rank 1; its global rank in the list need
/// not be 1). Abstained rows are skipped, never promoted. Returns
/// `None` when the subject is unknown, when every row for the subject
/// abstained, or when `ranked` is empty.
pub fn top_owner_for_subject(ranked: &[RankedOwner], subject: &str) -> Option<OwnerCandidate> {
    ranked
        .iter()
        .find(|row| row.candidate.subject == subject && row.rank.is_eligible())
        .map(|row| row.candidate.clone())
}

/// Subjects in a [`ranked_candidates`] list that have an eligible top.
///
/// Pure filter over the ranked list, as in [`top_owner_for_subject`]:
/// a subject qualifies when at least one of its rows is eligible.
/// Subjects are returned distinct (duplicates collapsed) and sorted
/// ascending. Abstain-only subjects are omitted; empty input yields an
/// empty list.
pub fn subjects_with_owners(ranked: &[RankedOwner]) -> Vec<String> {
    let mut subjects: Vec<String> = ranked
        .iter()
        .filter(|row| row.rank.is_eligible())
        .map(|row| row.candidate.subject.clone())
        .collect();
    subjects.sort();
    subjects.dedup();
    subjects
}

/// Render ranked owners as plain text, one row per line, in input order.
///
/// Pure formatting over a [`ranked_candidates`] list: no scoring, no
/// re-ordering, and no I/O. Each row is
/// `<rank-or-abstain> <subject> <person_id>`, where an eligible row
/// shows its 1-based rank and an abstained row shows
/// `abstain:<reason>` via [`OwnerRank::label`]. Lines are joined by
/// `\n` with no trailing newline; empty input yields an empty string.
pub fn render_ranked_text(ranked: &[RankedOwner]) -> String {
    ranked
        .iter()
        .map(|row| {
            format!(
                "{} {} {}",
                row.rank.label(),
                row.candidate.subject,
                row.candidate.person_id
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Render the top owner per subject as plain text, one line per subject.
///
/// Pure formatting over a [`ranked_candidates`] list: no scoring and no
/// re-ordering beyond [`subjects_with_owners`], which supplies the
/// subjects sorted ascending. Each line is `<subject>: <person_id>`,
/// where the person is that subject's top eligible candidate from
/// [`top_owner_for_subject`]; ranking is reused, never duplicated.
/// Subjects whose rows all abstained are omitted. Lines are joined by
/// `\n` with no trailing newline; when no subject has an eligible top
/// (including empty input), the result is `no owners`.
pub fn render_top_owners_text(ranked: &[RankedOwner]) -> String {
    let lines: Vec<String> = subjects_with_owners(ranked)
        .iter()
        .filter_map(|subject| {
            top_owner_for_subject(ranked, subject)
                .map(|top| format!("{subject}: {}", top.person_id))
        })
        .collect();
    if lines.is_empty() {
        "no owners".to_string()
    } else {
        lines.join("\n")
    }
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

    fn touch_record(
        id: &str,
        person_id: &str,
        subject: &str,
        kind: TouchKind,
        at_ms: i64,
        lines_surviving: Option<u64>,
    ) -> TouchRecord {
        TouchRecord {
            id: id.to_string(),
            person_id: person_id.to_string(),
            subject: subject.to_string(),
            kind,
            at_ms,
            lines_surviving,
            excluded_lines: 0,
            identity_strength: IdentityStrength::Strong,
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
    fn generate_candidates_aggregates_touches_per_subject_and_person() {
        const DAY_MS: i64 = 86_400_000;
        // Latest touch overall is day 20, so it is the derivation
        // reference: day-19 touches report one day since touch.
        let touches = vec![
            touch_record(
                "b1",
                "person-b",
                "src/a.rs",
                TouchKind::Author,
                20 * DAY_MS,
                Some(5),
            ),
            touch_record(
                "a2",
                "person-a",
                "src/a.rs",
                TouchKind::Author,
                19 * DAY_MS,
                Some(60),
            ),
            TouchRecord {
                excluded_lines: 10,
                ..touch_record(
                    "a1",
                    "person-a",
                    "src/a.rs",
                    TouchKind::Author,
                    10 * DAY_MS,
                    Some(40),
                )
            },
            touch_record(
                "a3",
                "person-a",
                "src/a.rs",
                TouchKind::Test,
                11 * DAY_MS,
                None,
            ),
            TouchRecord {
                identity_strength: IdentityStrength::Weak,
                ..touch_record(
                    "a4",
                    "person-a",
                    "src/a.rs",
                    TouchKind::VaultDecision,
                    12 * DAY_MS,
                    None,
                )
            },
            touch_record(
                "a5",
                "person-a",
                "src/a.rs",
                TouchKind::Review,
                13 * DAY_MS,
                None,
            ),
            touch_record(
                "a6",
                "person-a",
                "src/a.rs",
                TouchKind::Review,
                14 * DAY_MS,
                None,
            ),
            touch_record(
                "c1",
                "person-a",
                "src/b.rs",
                TouchKind::Author,
                20 * DAY_MS,
                Some(7),
            ),
        ];

        let candidates = generate_candidates(&touches);
        // Sorted by subject, then person, regardless of input order.
        let keys: Vec<(&str, &str)> = candidates
            .iter()
            .map(|candidate| (candidate.subject.as_str(), candidate.person_id.as_str()))
            .collect();
        assert_eq!(
            keys,
            [
                ("src/a.rs", "person-a"),
                ("src/a.rs", "person-b"),
                ("src/b.rs", "person-a"),
            ]
        );

        let mut reversed = touches.clone();
        reversed.reverse();
        assert_eq!(generate_candidates(&reversed), candidates);

        let first = &candidates[0];
        assert_eq!(first.derivation_version, DERIVATION_V1.version);
        assert_eq!(
            first.basis,
            Basis {
                surviving_lines: 100,
                touches: 2,
                tests_authored: 1,
                vault_decisions: 1,
                review_approvals: Some(2),
                last_touch_days: Some(1),
                excluded_lines: 10,
                identity_strength: IdentityStrength::Strong,
            }
        );
        let evidence_kinds: Vec<(EvidenceKind, &str)> = first
            .evidence
            .iter()
            .map(|reference| (reference.kind, reference.reference.as_str()))
            .collect();
        assert_eq!(
            evidence_kinds,
            [
                (EvidenceKind::SurvivingAuthorship, "a1"),
                (EvidenceKind::SurvivingAuthorship, "a2"),
                (EvidenceKind::TestAuthorship, "a3"),
                (EvidenceKind::VaultDecision, "a4"),
                (EvidenceKind::ReviewApproval, "a5"),
                (EvidenceKind::ReviewApproval, "a6"),
            ]
        );

        // No review touch in this group: absent, never a zero count.
        assert_eq!(candidates[1].basis.review_approvals, None);
        assert_eq!(candidates[1].basis.last_touch_days, Some(0));
        assert_eq!(
            candidates[2].basis.identity_strength,
            IdentityStrength::Strong
        );
    }

    #[test]
    fn generated_bot_dominated_candidate_abstains_in_ranking() {
        const DAY_MS: i64 = 86_400_000;
        let mut touches = vec![
            touch_record(
                "bot-1",
                "person-bot",
                "src/a.rs",
                TouchKind::Author,
                20 * DAY_MS,
                Some(10),
            ),
            touch_record(
                "bot-2",
                "person-bot",
                "src/a.rs",
                TouchKind::Author,
                20 * DAY_MS,
                Some(10),
            ),
            touch_record(
                "bot-3",
                "person-bot",
                "src/a.rs",
                TouchKind::Author,
                20 * DAY_MS,
                Some(10),
            ),
        ];
        for touch in &mut touches {
            touch.excluded_lines = 330;
        }

        let candidates = generate_candidates(&touches);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].basis.surviving_lines, 30);
        assert_eq!(candidates[0].basis.excluded_lines, 990);
        assert!(candidates[0].basis.excluded_permille() > 500);

        assert_eq!(
            candidate_rank(&candidates, "src/a.rs", &rank_config()),
            RankOutcome::Abstain(AbstainReason::BotDominated)
        );
    }

    #[test]
    fn generate_candidates_from_empty_input_is_empty() {
        assert!(generate_candidates(&[]).is_empty());
    }

    #[test]
    fn evidence_summary_projects_counts_from_a_generated_candidate() {
        const DAY_MS: i64 = 86_400_000;
        let touches = vec![
            touch_record(
                "a1",
                "person-a",
                "src/a.rs",
                TouchKind::Author,
                10 * DAY_MS,
                Some(40),
            ),
            touch_record(
                "a2",
                "person-a",
                "src/a.rs",
                TouchKind::Author,
                11 * DAY_MS,
                Some(60),
            ),
            touch_record(
                "a3",
                "person-a",
                "src/a.rs",
                TouchKind::Test,
                12 * DAY_MS,
                None,
            ),
            touch_record(
                "a4",
                "person-a",
                "src/a.rs",
                TouchKind::VaultDecision,
                13 * DAY_MS,
                None,
            ),
            touch_record(
                "a5",
                "person-a",
                "src/a.rs",
                TouchKind::Review,
                14 * DAY_MS,
                None,
            ),
            touch_record(
                "a6",
                "person-a",
                "src/a.rs",
                TouchKind::Review,
                15 * DAY_MS,
                None,
            ),
        ];

        let candidates = generate_candidates(&touches);
        assert_eq!(candidates.len(), 1);
        assert_eq!(
            evidence_summary(&candidates[0]),
            EvidenceSummary {
                touches: 2,
                tests_authored: 1,
                vault_decisions: 1,
                review_approvals: 2,
            }
        );
    }

    #[test]
    fn evidence_summary_of_a_zero_or_absent_candidate_is_all_zero() {
        let zero = candidate(
            "src/a.rs",
            "person-zero",
            basis(0, 0, 0, 0, None, 0, IdentityStrength::Strong),
        );
        assert_eq!(
            evidence_summary(&zero),
            EvidenceSummary {
                touches: 0,
                tests_authored: 0,
                vault_decisions: 0,
                review_approvals: 0,
            }
        );

        // Other signals present but no review source imported: the
        // absent `review_approvals` (`None`) still projects to zero.
        let no_review = candidate(
            "src/b.rs",
            "person-b",
            basis(10, 3, 1, 2, Some(0), 0, IdentityStrength::Strong),
        );
        assert_eq!(
            evidence_summary(&no_review),
            EvidenceSummary {
                touches: 3,
                tests_authored: 1,
                vault_decisions: 2,
                review_approvals: 0,
            }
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

    #[test]
    fn ranked_candidates_puts_eligible_before_abstained_across_subjects() {
        let best = candidate(
            "src/a.rs",
            "person-a",
            basis(100, 10, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let second = candidate(
            "src/b.rs",
            "person-b",
            basis(10, 3, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let zero = candidate(
            "src/c.rs",
            "person-zero",
            basis(0, 0, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let bot = candidate(
            "src/a.rs",
            "person-bot",
            basis(10, 50, 0, 0, Some(0), 990, IdentityStrength::Strong),
        );
        let weak = candidate(
            "src/b.rs",
            "person-weak",
            basis(0, 0, 0, 4, Some(0), 0, IdentityStrength::Weak),
        );

        let ranked = ranked_candidates(&[
            weak.clone(),
            bot.clone(),
            second.clone(),
            zero.clone(),
            best.clone(),
        ]);
        assert_eq!(ranked.len(), 5);

        // Eligible first, by the candidate_rank ordering under DERIVATION_V1.
        assert_eq!(
            ranked[0].rank,
            OwnerRank::Eligible {
                rank: 1,
                score_micros: 1250
            }
        );
        assert_eq!(ranked[0].candidate, best);
        assert_eq!(
            ranked[1].rank,
            OwnerRank::Eligible {
                rank: 2,
                score_micros: 175
            }
        );
        assert_eq!(ranked[1].candidate, second);
        assert!(ranked[0].rank.is_eligible() && ranked[1].rank.is_eligible());

        // Abstained kept at the tail, flagged, ordered by reason.
        assert_eq!(
            ranked[2].rank,
            OwnerRank::Abstain(AbstainReason::InsufficientHistory)
        );
        assert_eq!(ranked[2].candidate, zero);
        assert_eq!(
            ranked[3].rank,
            OwnerRank::Abstain(AbstainReason::BotDominated)
        );
        assert_eq!(ranked[3].candidate, bot);
        assert_eq!(
            ranked[4].rank,
            OwnerRank::Abstain(AbstainReason::IdentityAmbiguous)
        );
        assert_eq!(ranked[4].candidate, weak);
        assert_eq!(
            ranked[4].rank.abstain_reason(),
            Some(AbstainReason::IdentityAmbiguous)
        );

        // The rank ordering itself places eligible before abstain.
        assert!(
            OwnerRank::Eligible {
                rank: 2,
                score_micros: 0
            } < OwnerRank::Abstain(AbstainReason::BotDominated)
        );
    }

    #[test]
    fn bot_dominated_candidate_stays_at_tail_despite_a_large_basis() {
        let eligible = candidate(
            "src/a.rs",
            "person-a",
            basis(10, 3, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let bot = candidate(
            "src/a.rs",
            "person-bot",
            basis(1000, 999, 0, 0, Some(0), 99_000, IdentityStrength::Strong),
        );
        let ranked = ranked_candidates(&[bot, eligible]);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].candidate.person_id, "person-a");
        assert!(ranked[0].rank.is_eligible());
        assert_eq!(ranked[1].candidate.person_id, "person-bot");
        assert_eq!(
            ranked[1].rank,
            OwnerRank::Abstain(AbstainReason::BotDominated)
        );
    }

    #[test]
    fn ranked_candidates_breaks_equal_scores_by_subject_then_person() {
        let tied = |subject: &str, person_id: &str| {
            candidate(
                subject,
                person_id,
                basis(100, 10, 0, 0, Some(0), 0, IdentityStrength::Strong),
            )
        };
        let input = vec![
            tied("src/b.rs", "person-a"),
            tied("src/a.rs", "person-z"),
            tied("src/a.rs", "person-a"),
        ];
        let ranked = ranked_candidates(&input);
        let keys: Vec<(&str, &str, OwnerRank)> = ranked
            .iter()
            .map(|row| {
                (
                    row.candidate.subject.as_str(),
                    row.candidate.person_id.as_str(),
                    row.rank,
                )
            })
            .collect();
        assert_eq!(
            keys,
            [
                (
                    "src/a.rs",
                    "person-a",
                    OwnerRank::Eligible {
                        rank: 1,
                        score_micros: 1250
                    }
                ),
                (
                    "src/a.rs",
                    "person-z",
                    OwnerRank::Eligible {
                        rank: 2,
                        score_micros: 1250
                    }
                ),
                (
                    "src/b.rs",
                    "person-a",
                    OwnerRank::Eligible {
                        rank: 3,
                        score_micros: 1250
                    }
                ),
            ]
        );

        let mut reversed = input;
        reversed.reverse();
        assert_eq!(ranked_candidates(&reversed), ranked);
    }

    #[test]
    fn ranked_candidates_from_empty_input_is_empty() {
        assert!(ranked_candidates(&[]).is_empty());
    }

    #[test]
    fn top_owner_for_subject_picks_each_subjects_best_eligible_candidate() {
        let a_best = candidate(
            "src/a.rs",
            "person-a",
            basis(100, 10, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let a_second = candidate(
            "src/a.rs",
            "person-a2",
            basis(10, 3, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let b_best = candidate(
            "src/b.rs",
            "person-b",
            basis(50, 5, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let b_second = candidate(
            "src/b.rs",
            "person-b2",
            basis(10, 3, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let abstain_only = candidate(
            "src/c.rs",
            "person-bot",
            basis(10, 50, 0, 0, Some(0), 990, IdentityStrength::Strong),
        );

        let ranked = ranked_candidates(&[
            b_second,
            abstain_only,
            a_second,
            b_best.clone(),
            a_best.clone(),
        ]);

        assert_eq!(
            top_owner_for_subject(&ranked, "src/a.rs"),
            Some(a_best.clone())
        );
        // Per-subject top: not the global rank-1 row, but src/b.rs's own
        // best eligible candidate.
        assert_eq!(
            top_owner_for_subject(&ranked, "src/b.rs"),
            Some(b_best.clone())
        );
        // A subject whose only rows abstained has no owner.
        assert_eq!(top_owner_for_subject(&ranked, "src/c.rs"), None);
        // An unknown subject has no owner.
        assert_eq!(top_owner_for_subject(&ranked, "src/unknown.rs"), None);
    }

    #[test]
    fn subjects_with_owners_lists_sorted_subjects_with_an_eligible_top() {
        // src/z.rs holds the global rank-1 row, so ranked order differs
        // from alphabetical order; the result must still be sorted.
        let z_best = candidate(
            "src/z.rs",
            "person-z",
            basis(100, 10, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let z_second = candidate(
            "src/z.rs",
            "person-z2",
            basis(10, 3, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let a_only = candidate(
            "src/a.rs",
            "person-a",
            basis(10, 3, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let abstain_only = candidate(
            "src/c.rs",
            "person-bot",
            basis(10, 50, 0, 0, Some(0), 990, IdentityStrength::Strong),
        );

        let ranked = ranked_candidates(&[abstain_only, a_only, z_second, z_best]);
        assert_eq!(
            subjects_with_owners(&ranked),
            ["src/a.rs".to_string(), "src/z.rs".to_string()]
        );

        assert!(subjects_with_owners(&[]).is_empty());
        assert_eq!(top_owner_for_subject(&[], "src/a.rs"), None);
    }

    #[test]
    fn render_ranked_text_shows_rank_or_abstain_in_input_order() {
        let basis = || basis(10, 3, 0, 0, Some(0), 0, IdentityStrength::Strong);
        // Deliberately not in rank order: rendering preserves input order.
        let ranked = vec![
            RankedOwner {
                candidate: candidate("src/b.rs", "person-b", basis()),
                rank: OwnerRank::Eligible {
                    rank: 2,
                    score_micros: 175,
                },
            },
            RankedOwner {
                candidate: candidate("src/a.rs", "person-bot", basis()),
                rank: OwnerRank::Abstain(AbstainReason::BotDominated),
            },
            RankedOwner {
                candidate: candidate("src/a.rs", "person-a", basis()),
                rank: OwnerRank::Eligible {
                    rank: 1,
                    score_micros: 1250,
                },
            },
            RankedOwner {
                candidate: candidate("src/c.rs", "person-zero", basis()),
                rank: OwnerRank::Abstain(AbstainReason::InsufficientHistory),
            },
        ];
        assert_eq!(
            render_ranked_text(&ranked),
            "2 src/b.rs person-b\nabstain:bot-dominated src/a.rs person-bot\n1 src/a.rs person-a\nabstain:insufficient-history src/c.rs person-zero"
        );

        // The label behind each leading token, pinned directly.
        assert_eq!(
            OwnerRank::Eligible {
                rank: 3,
                score_micros: 0
            }
            .label(),
            "3"
        );
        assert_eq!(
            OwnerRank::Abstain(AbstainReason::IdentityAmbiguous).label(),
            "abstain:identity-ambiguous"
        );
    }

    #[test]
    fn render_ranked_text_from_empty_input_is_empty() {
        assert_eq!(render_ranked_text(&[]), "");
    }

    #[test]
    fn render_top_owners_text_lists_sorted_subjects_with_their_top_person() {
        // z holds the global rank-1 row, so ranked order differs from
        // alphabetical order; the rendering must still be sorted by
        // subject and show each subject's own best eligible candidate.
        let z_best = candidate(
            "src/z.rs",
            "person-z",
            basis(100, 10, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let z_second = candidate(
            "src/z.rs",
            "person-z2",
            basis(10, 3, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let a_only = candidate(
            "src/a.rs",
            "person-a",
            basis(10, 3, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );

        let ranked = ranked_candidates(&[z_second, a_only, z_best]);
        assert_eq!(
            render_top_owners_text(&ranked),
            "src/a.rs: person-a\nsrc/z.rs: person-z"
        );
    }

    #[test]
    fn render_top_owners_text_omits_abstain_only_subjects() {
        let a_only = candidate(
            "src/a.rs",
            "person-a",
            basis(10, 3, 0, 0, Some(0), 0, IdentityStrength::Strong),
        );
        let bot_only = candidate(
            "src/b.rs",
            "person-bot",
            basis(10, 50, 0, 0, Some(0), 990, IdentityStrength::Strong),
        );

        let ranked = ranked_candidates(&[bot_only.clone(), a_only]);
        assert_eq!(render_top_owners_text(&ranked), "src/a.rs: person-a");

        // When no subject has an eligible top, abstain-only included.
        assert_eq!(
            render_top_owners_text(&ranked_candidates(&[bot_only])),
            "no owners"
        );
    }

    #[test]
    fn render_top_owners_text_from_empty_input_is_no_owners() {
        assert_eq!(render_top_owners_text(&[]), "no owners");
    }
}
