//! Code-review jury core: sealed juror votes, an evidence-weighted
//! quorum, and dissent records that survive the verdict.
//!
//! This module is pure computation — no I/O, no clock reads, no storage.
//! Callers supply the votes, the path-scoped policies, and the current
//! time (`now_ms`); the same inputs always produce the same result, so a
//! verdict can be recomputed by hand from its printed weights.
//!
//! # Weighting
//!
//! A vote's weight is the product of three capped factors:
//! `evidence × calibration × independence`. A vote with no evidence refs
//! is inadmissible: its weight is zero and it is reported under
//! `withheld`, never silently dropped. [`evidence_strength_for_refs`]
//! maps ref kinds to the evidence factor (a lone file:line pointer is
//! weaker than a test receipt), and the factor ranges from the design
//! are enforced by clamping in [`JurorVote::weight`]; a non-finite
//! factor makes the vote weigh zero.
//!
//! # Quorum
//!
//! [`compute_quorum`] selects the first policy whose path globs match
//! the cluster's path (list stricter policies first; a policy with no
//! globs matches every path), sums admitted weights per verdict in a
//! deterministic order, and maps the plurality verdict weighted total,
//! the policy threshold, the minimum admitted-juror count, and the
//! dissent floor to one outcome. The floor is the load-bearing rule: on
//! a merge outcome, any dissenting vote at or above the floor severity
//! converts the result to `NoQuorum` (investigate) instead of letting
//! the weighted total outvote it. Dissenting votes are returned as
//! [`DissentRecord`]s in every outcome — preserved, not reconciled away.
//!
//! The preset thresholds and factor ranges are starting constants to be
//! tuned against outcomes, not measured values.
//!
//! # Runner
//!
//! [`run_jury`] is the pure single-panel entry point: it takes ballots
//! that are already cast (no model calls, no clock reads) plus one
//! already-selected policy, sorts the ballots into a deterministic
//! order, and wraps [`compute_quorum`] into the three-way gate-facing
//! [`JuryOutcome`]. The plurality verdict's weighted total, threshold,
//! admitted-juror minimum, and dissent floor decide `Merge` vs
//! `Block` vs `NoQuorum`; an investigate plurality collapses to
//! `NoQuorum`, because needing a closer look is neither a merge nor a
//! block. Every ballot is accounted for exactly once:
//! `offered == admitted.len() + withheld.len()`. Losing admitted
//! votes come back as dissent records in every outcome, stamped
//! `valid_from = 0` (the runner reads no clock; a caller that needs a
//! real timestamp uses [`compute_quorum`] with its own `now_ms`).
//! Ballots spanning more than one cluster are not a panel and fail
//! closed to `NoQuorum` with nothing admitted.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Severity of a vote or a dissent. `P0` is the most severe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Severity {
    /// Most severe.
    P0,
    /// Severe.
    P1,
    /// Minor.
    P2,
}

impl Severity {
    /// Numeric rank: lower is more severe (`P0` = 0, `P1` = 1, `P2` = 2).
    pub const fn rank(self) -> u8 {
        match self {
            Severity::P0 => 0,
            Severity::P1 => 1,
            Severity::P2 => 2,
        }
    }

    /// Short label, e.g. `"P1"`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Severity::P0 => "P0",
            Severity::P1 => "P1",
            Severity::P2 => "P2",
        }
    }

    /// True when this severity is at least as severe as `floor`.
    pub const fn at_or_above(self, floor: Severity) -> bool {
        self.rank() <= floor.rank()
    }
}

/// A single juror's verdict on one finding cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoteVerdict {
    /// The cluster may merge.
    Merge,
    /// The cluster blocks.
    Block,
    /// The cluster needs investigation before it can be decided.
    Investigate,
}

impl VoteVerdict {
    /// Short label: `"merge"`, `"block"`, or `"investigate"`.
    pub const fn as_str(self) -> &'static str {
        match self {
            VoteVerdict::Merge => "merge",
            VoteVerdict::Block => "block",
            VoteVerdict::Investigate => "investigate",
        }
    }

    const fn rank(self) -> u8 {
        match self {
            VoteVerdict::Merge => 0,
            VoteVerdict::Block => 1,
            VoteVerdict::Investigate => 2,
        }
    }
}

/// The kind of an evidence pointer carried by a vote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    /// A `file:line` pointer into the change under review.
    FileLine,
    /// A hop in the code graph (caller/callee chain witness).
    GraphHop,
    /// A citation of a stored rule or decision fact.
    VaultFact,
    /// A test receipt.
    TestReceipt,
    /// Tool or linter output.
    Linter,
}

/// A typed evidence pointer. The pointer is an opaque reference the
/// caller can resolve locally; raw diff text is never evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceRef {
    /// What kind of pointer this is.
    pub kind: EvidenceKind,
    /// The pointer itself, e.g. `"src/auth.rs:88"`.
    pub pointer: String,
}

const fn strength_of(kind: EvidenceKind) -> f64 {
    match kind {
        EvidenceKind::FileLine => 0.4,
        EvidenceKind::GraphHop => 0.7,
        EvidenceKind::VaultFact => 0.85,
        EvidenceKind::TestReceipt | EvidenceKind::Linter => 1.0,
    }
}

/// Evidence-strength factor for a set of refs: the strongest ref kind
/// present wins. No refs means strength `0.0` (inadmissible).
pub fn evidence_strength_for_refs(refs: &[EvidenceRef]) -> f64 {
    refs.iter().map(|r| strength_of(r.kind)).fold(0.0, f64::max)
}

/// One juror's sealed vote on one finding cluster, with the three
/// weight inputs kept as separate inspectable fields so any reviewer
/// can recompute the weight by hand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JurorVote {
    /// Juror identifier (roster id, not a display name requirement).
    pub juror: String,
    /// Finding cluster this vote is about.
    pub cluster_id: String,
    /// The juror's verdict on the cluster.
    pub verdict: VoteVerdict,
    /// Severity the juror assigns to the cluster.
    pub severity: Severity,
    /// Typed evidence pointers behind the vote. Empty means the vote
    /// is inadmissible and weighs zero.
    pub evidence_refs: Vec<EvidenceRef>,
    /// Evidence-strength factor in `[0, 1]`.
    pub evidence: f64,
    /// Calibration factor, clamped to `[0.25, 1.25]` when weighed.
    pub calibration: f64,
    /// Independence factor in `[0, 1]`; jurors sharing a bloc with
    /// others are discounted here by the caller.
    pub independence: f64,
}

impl JurorVote {
    /// Build a vote, deriving the evidence factor from the strongest
    /// ref kind in `evidence_refs` via [`evidence_strength_for_refs`].
    pub fn new(
        juror: impl Into<String>,
        cluster_id: impl Into<String>,
        verdict: VoteVerdict,
        severity: Severity,
        evidence_refs: Vec<EvidenceRef>,
        calibration: f64,
        independence: f64,
    ) -> Self {
        let evidence = evidence_strength_for_refs(&evidence_refs);
        JurorVote {
            juror: juror.into(),
            cluster_id: cluster_id.into(),
            verdict,
            severity,
            evidence_refs,
            evidence,
            calibration,
            independence,
        }
    }

    /// Deterministic weight: `evidence × calibration × independence`
    /// with each factor clamped to its documented range. A vote with
    /// no evidence refs, a zero product, or any non-finite factor
    /// weighs exactly `0.0`.
    pub fn weight(&self) -> f64 {
        if self.evidence_refs.is_empty() {
            return 0.0;
        }
        if !(self.evidence.is_finite()
            && self.calibration.is_finite()
            && self.independence.is_finite())
        {
            return 0.0;
        }
        self.evidence.clamp(0.0, 1.0)
            * self.calibration.clamp(0.25, 1.25)
            * self.independence.clamp(0.0, 1.0)
    }

    /// True when the vote carries evidence and weighs more than zero.
    pub fn is_admitted(&self) -> bool {
        self.weight() > 0.0
    }
}

/// Lifecycle state of a preserved dissent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DissentStatus {
    /// Recorded and not yet answered.
    Open,
    /// Answered by a code change.
    Addressed,
    /// Answered by an explicit, named risk acceptance.
    RiskAccepted,
}

impl DissentStatus {
    /// Short label: `"open"`, `"addressed"`, or `"risk-accepted"`.
    pub const fn as_str(self) -> &'static str {
        match self {
            DissentStatus::Open => "open",
            DissentStatus::Addressed => "addressed",
            DissentStatus::RiskAccepted => "risk-accepted",
        }
    }
}

/// A minority report preserved alongside the verdict it dissented
/// from. Dissent is never deleted by a verdict; it is closed by
/// supersession (`superseded_by`) or by recording a resolution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DissentRecord {
    /// Stable record id, unique within its session.
    pub id: String,
    /// Juror who dissented.
    pub juror: String,
    /// Cluster the dissent is about.
    pub cluster_id: String,
    /// The dissenting claim, in the juror's words when supplied.
    pub claim: String,
    /// Typed evidence pointers behind the claim.
    pub evidence_refs: Vec<EvidenceRef>,
    /// Severity of the dissent.
    pub severity: Severity,
    /// Lifecycle state.
    pub status: DissentStatus,
    /// Why the dissent was closed (`addressed`, `risk-accepted`, …);
    /// `None` while open.
    pub resolution_reason: Option<String>,
    /// Who closed or accepted the dissent, when applicable.
    pub resolved_by: Option<String>,
    /// Bi-temporal validity start (ms since epoch, caller-supplied).
    pub valid_from: i64,
    /// Id of the record that supersedes this one, when rewritten.
    pub superseded_by: Option<String>,
}

impl DissentRecord {
    /// Preserve a vote as a dissent record with caller-supplied id,
    /// claim text, and validity start. Starts `Open`.
    pub fn from_vote(
        id: impl Into<String>,
        vote: &JurorVote,
        claim: impl Into<String>,
        valid_from: i64,
    ) -> Self {
        DissentRecord {
            id: id.into(),
            juror: vote.juror.clone(),
            cluster_id: vote.cluster_id.clone(),
            claim: claim.into(),
            evidence_refs: vote.evidence_refs.clone(),
            severity: vote.severity,
            status: DissentStatus::Open,
            resolution_reason: None,
            resolved_by: None,
            valid_from,
            superseded_by: None,
        }
    }

    /// True while the dissent has not been answered.
    pub fn is_open(&self) -> bool {
        self.status == DissentStatus::Open
    }
}

/// A path-scoped quorum policy. The first policy in the caller's list
/// whose globs match the path applies, so stricter path policies must
/// be listed before catch-all ones. A policy with no globs matches
/// every path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuorumPolicy {
    /// Policy identifier, echoed into the result.
    pub id: String,
    /// Path globs this policy covers (`*` within a segment, `?` one
    /// character, `**` any number of segments). Empty matches all paths.
    pub path_globs: Vec<String>,
    /// Weighted total the plurality verdict must reach to pass.
    pub threshold: f64,
    /// Dissent floor: a dissenting vote at or above this severity
    /// converts a merge outcome to `NoQuorum`. `None` disables the floor.
    pub dissent_floor: Option<Severity>,
    /// Minimum admitted (positive-weight) jurors required to decide.
    pub min_admitted_jurors: usize,
}

impl QuorumPolicy {
    /// Low-stakes preset: 2 jurors, threshold 1.0, floor `P0` only.
    pub fn lean() -> Self {
        QuorumPolicy {
            id: "lean".to_string(),
            path_globs: Vec::new(),
            threshold: 1.0,
            dissent_floor: Some(Severity::P0),
            min_admitted_jurors: 2,
        }
    }

    /// Default preset: 3 jurors, threshold 2.0, floor `P1`.
    pub fn auto() -> Self {
        QuorumPolicy {
            id: "auto".to_string(),
            path_globs: Vec::new(),
            threshold: 2.0,
            dissent_floor: Some(Severity::P1),
            min_admitted_jurors: 3,
        }
    }

    /// Strict preset for sensitive paths: 4 jurors, threshold 3.0,
    /// floor `P1`.
    pub fn strict() -> Self {
        QuorumPolicy {
            id: "strict".to_string(),
            path_globs: Vec::new(),
            threshold: 3.0,
            dissent_floor: Some(Severity::P1),
            min_admitted_jurors: 4,
        }
    }

    /// Restrict this policy to the given path globs.
    pub fn with_path_globs(mut self, path_globs: Vec<String>) -> Self {
        self.path_globs = path_globs;
        self
    }

    /// True when this policy applies to `path` (empty globs match all).
    pub fn matches_path(&self, path: &str) -> bool {
        self.path_globs.is_empty() || self.path_globs.iter().any(|g| path_matches(g, path))
    }
}

/// First policy in `policies` whose globs match `path`, if any.
/// Callers list stricter (more specific) policies first.
pub fn policy_for_path<'a>(policies: &'a [QuorumPolicy], path: &str) -> Option<&'a QuorumPolicy> {
    policies.iter().find(|p| p.matches_path(path))
}

/// The outcome of a quorum computation for one cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QuorumOutcome {
    /// Weighted merge quorum reached and no floor-level dissent.
    Merge,
    /// Weighted block quorum reached.
    Block,
    /// Weighted investigate quorum reached.
    Investigate,
    /// No decision: no policy matched, too few admitted jurors, the
    /// plurality weighted total missed the threshold, a weighted tie,
    /// or a floor-level dissent against a merge plurality.
    NoQuorum,
}

impl QuorumOutcome {
    /// Short label: `"merge"`, `"block"`, `"investigate"`, or `"no-quorum"`.
    pub const fn as_str(self) -> &'static str {
        match self {
            QuorumOutcome::Merge => "merge",
            QuorumOutcome::Block => "block",
            QuorumOutcome::Investigate => "investigate",
            QuorumOutcome::NoQuorum => "no-quorum",
        }
    }

    /// Gate-style exit code: `0` merge, `2` block, `1` anything that
    /// requires a human or agent to look closer.
    pub const fn gate_exit_code(self) -> i32 {
        match self {
            QuorumOutcome::Merge => 0,
            QuorumOutcome::Block => 2,
            QuorumOutcome::Investigate | QuorumOutcome::NoQuorum => 1,
        }
    }
}

/// An admitted vote with its computed weight, in deterministic order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeightedVote {
    /// Juror who cast the vote.
    pub juror: String,
    /// Verdict cast.
    pub verdict: VoteVerdict,
    /// Severity assigned.
    pub severity: Severity,
    /// `evidence × calibration × independence`, clamped per factor.
    pub weight: f64,
}

/// The result of running [`compute_quorum`] over one cluster's votes.
/// Receipt invariant: `offered + withheld.len() == total`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuorumResult {
    /// Cluster the quorum was computed for.
    pub cluster_id: String,
    /// Final outcome.
    pub outcome: QuorumOutcome,
    /// Selected policy id; `None` when no policy matched the path.
    pub policy_id: Option<String>,
    /// Threshold applied (policy value when finite and non-negative,
    /// else `0.0` — an invalid threshold always fails closed).
    pub threshold: f64,
    /// Sum of admitted merge weights.
    pub weighted_merge: f64,
    /// Sum of admitted block weights.
    pub weighted_block: f64,
    /// Sum of admitted investigate weights.
    pub weighted_investigate: f64,
    /// Admitted votes with weights, sorted deterministically.
    pub admitted: Vec<WeightedVote>,
    /// Zero-weight votes (no evidence or a zero factor), preserved
    /// verbatim, sorted deterministically.
    pub withheld: Vec<JurorVote>,
    /// Preserved dissent: admitted votes that did not vote with the
    /// weighted plurality (all admitted votes when the panel tied).
    pub dissent: Vec<DissentRecord>,
    /// Number of admitted votes (`admitted.len()`).
    pub offered: usize,
    /// Total votes cast on this cluster (`offered + withheld.len()`).
    pub total: usize,
}

impl QuorumResult {
    /// True when the receipt counts reconcile:
    /// `offered + withheld == total`.
    pub fn receipt_reconciles(&self) -> bool {
        self.offered == self.admitted.len() && self.offered + self.withheld.len() == self.total
    }

    /// Gate-style exit code for this outcome (see
    /// [`QuorumOutcome::gate_exit_code`]).
    pub fn gate_exit_code(&self) -> i32 {
        self.outcome.gate_exit_code()
    }
}

fn compare_votes(a: &JurorVote, b: &JurorVote) -> Ordering {
    a.juror
        .cmp(&b.juror)
        .then_with(|| a.verdict.rank().cmp(&b.verdict.rank()))
        .then_with(|| a.severity.rank().cmp(&b.severity.rank()))
}

/// Compute the quorum outcome for one cluster from sealed votes.
///
/// Only votes whose `cluster_id` equals `cluster_id` are considered.
/// Admitted votes are summed in a fixed sorted order, so the weighted
/// totals are bit-for-bit reproducible from the same vote multiset
/// regardless of input order. Fails closed: no matching policy, too
/// few admitted jurors, a weighted tie, or a plurality total below
/// the threshold all yield [`QuorumOutcome::NoQuorum`], with every
/// vote still accounted for in `admitted`, `withheld`, and `dissent`.
/// `now_ms` stamps the generated dissent records' `valid_from`.
pub fn compute_quorum(
    votes: &[JurorVote],
    cluster_id: &str,
    path: &str,
    policies: &[QuorumPolicy],
    now_ms: i64,
) -> QuorumResult {
    let policy = policy_for_path(policies, path);

    let mut admitted_raw: Vec<JurorVote> = Vec::new();
    let mut withheld: Vec<JurorVote> = Vec::new();
    let mut total = 0usize;
    for vote in votes.iter().filter(|v| v.cluster_id == cluster_id) {
        total += 1;
        if vote.is_admitted() {
            admitted_raw.push(vote.clone());
        } else {
            withheld.push(vote.clone());
        }
    }
    admitted_raw
        .sort_by(|a, b| compare_votes(a, b).then_with(|| a.weight().total_cmp(&b.weight())));
    withheld.sort_by(compare_votes);

    let (mut weighted_merge, mut weighted_block, mut weighted_investigate) = (0.0, 0.0, 0.0);
    let mut admitted: Vec<WeightedVote> = Vec::with_capacity(admitted_raw.len());
    for vote in &admitted_raw {
        let weight = vote.weight();
        match vote.verdict {
            VoteVerdict::Merge => weighted_merge += weight,
            VoteVerdict::Block => weighted_block += weight,
            VoteVerdict::Investigate => weighted_investigate += weight,
        }
        admitted.push(WeightedVote {
            juror: vote.juror.clone(),
            verdict: vote.verdict,
            severity: vote.severity,
            weight,
        });
    }

    let totals = [
        (VoteVerdict::Merge, weighted_merge),
        (VoteVerdict::Block, weighted_block),
        (VoteVerdict::Investigate, weighted_investigate),
    ];
    let plurality = plurality_verdict(&totals);

    let valid_threshold = policy.is_some_and(|p| p.threshold.is_finite() && p.threshold >= 0.0);
    let threshold = match policy {
        Some(p) if p.threshold.is_finite() && p.threshold >= 0.0 => p.threshold,
        _ => 0.0,
    };

    let outcome = match (policy, plurality) {
        (Some(p), Some((winner, winner_weight))) => {
            let floor_tripped = winner == VoteVerdict::Merge
                && p.dissent_floor.is_some_and(|floor| {
                    admitted_raw
                        .iter()
                        .any(|v| v.verdict != VoteVerdict::Merge && v.severity.at_or_above(floor))
                });
            if admitted_raw.len() < p.min_admitted_jurors
                || !valid_threshold
                || winner_weight < threshold
                || floor_tripped
            {
                QuorumOutcome::NoQuorum
            } else {
                match winner {
                    VoteVerdict::Merge => QuorumOutcome::Merge,
                    VoteVerdict::Block => QuorumOutcome::Block,
                    VoteVerdict::Investigate => QuorumOutcome::Investigate,
                }
            }
        }
        _ => QuorumOutcome::NoQuorum,
    };

    let dissenting: Vec<&JurorVote> = match plurality {
        Some((winner, _)) => admitted_raw
            .iter()
            .filter(|v| v.verdict != winner)
            .collect(),
        None => admitted_raw.iter().collect(),
    };
    let dissent = dissenting
        .iter()
        .enumerate()
        .map(|(i, vote)| {
            DissentRecord::from_vote(
                format!("dissent-{}-{}-{}", cluster_id, vote.juror, i),
                vote,
                format!(
                    "{} vote at severity {} preserved as dissent",
                    vote.verdict.as_str(),
                    vote.severity.as_str()
                ),
                now_ms,
            )
        })
        .collect();

    QuorumResult {
        cluster_id: cluster_id.to_string(),
        outcome,
        policy_id: policy.map(|p| p.id.clone()),
        threshold,
        weighted_merge,
        weighted_block,
        weighted_investigate,
        admitted,
        withheld,
        dissent,
        offered: admitted_raw.len(),
        total,
    }
}

/// The unique weighted plurality verdict, or `None` on a tie (or when
/// every total is zero). Exact `f64` equality decides ties; totals are
/// built from the same clamped products the result prints, so the
/// comparison is reproducible from the artefact.
fn plurality_verdict(totals: &[(VoteVerdict, f64); 3]) -> Option<(VoteVerdict, f64)> {
    let mut best: Option<(VoteVerdict, f64)> = None;
    let mut tied = false;
    for &(verdict, weight) in totals {
        match best {
            None if weight > 0.0 => best = Some((verdict, weight)),
            Some((_, best_weight)) if weight > best_weight => {
                best = Some((verdict, weight));
                tied = false;
            }
            Some((_, best_weight)) if weight == best_weight && weight > 0.0 => tied = true,
            _ => {}
        }
    }
    if tied { None } else { best }
}

/// Runner-level decision for one panel of ballots, collapsed from
/// [`QuorumOutcome`] to the three gate-facing results. An investigate
/// quorum is not a merge or a block, so it lands in `NoQuorum`: the
/// cluster needs a closer look before it can be decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JuryOutcomeKind {
    /// Weighted merge quorum reached, with no floor-level dissent.
    Merge,
    /// Weighted block quorum reached.
    Block,
    /// No decision: tie, investigate plurality, too few admitted
    /// jurors, a missed threshold, a tripped dissent floor, an empty
    /// panel, or ballots that do not form a single cluster.
    NoQuorum,
}

impl JuryOutcomeKind {
    /// Short label: `"merge"`, `"block"`, or `"no-quorum"`.
    pub const fn as_str(self) -> &'static str {
        match self {
            JuryOutcomeKind::Merge => "merge",
            JuryOutcomeKind::Block => "block",
            JuryOutcomeKind::NoQuorum => "no-quorum",
        }
    }

    /// Gate-style exit code: `0` merge, `2` block, `1` look closer.
    pub const fn gate_exit_code(self) -> i32 {
        match self {
            JuryOutcomeKind::Merge => 0,
            JuryOutcomeKind::Block => 2,
            JuryOutcomeKind::NoQuorum => 1,
        }
    }
}

impl From<QuorumOutcome> for JuryOutcomeKind {
    fn from(outcome: QuorumOutcome) -> Self {
        match outcome {
            QuorumOutcome::Merge => JuryOutcomeKind::Merge,
            QuorumOutcome::Block => JuryOutcomeKind::Block,
            QuorumOutcome::Investigate | QuorumOutcome::NoQuorum => JuryOutcomeKind::NoQuorum,
        }
    }
}

/// The result of [`run_jury`] over one panel of ballots: the collapsed
/// [`JuryOutcomeKind`], the admitted weighted votes, the ballots that
/// were withheld, and the dissent records assembled from the losing
/// admitted votes.
///
/// Receipt invariant: `offered == admitted.len() + withheld.len()`.
/// Every ballot cast on the panel is accounted for exactly once, in
/// deterministic order, whatever the decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JuryOutcome {
    /// Collapsed gate-facing decision.
    pub outcome: JuryOutcomeKind,
    /// Cluster the panel voted on. Empty when the panel was empty or
    /// spanned more than one cluster (which fails closed).
    pub cluster_id: String,
    /// Identifier of the policy that was applied.
    pub policy_id: String,
    /// Threshold applied (the policy value when finite and
    /// non-negative, else `0.0` — an invalid threshold fails closed).
    pub threshold: f64,
    /// Sum of admitted merge weights.
    pub weighted_merge: f64,
    /// Sum of admitted block weights.
    pub weighted_block: f64,
    /// Sum of admitted investigate weights.
    pub weighted_investigate: f64,
    /// Total ballots offered on this panel:
    /// `admitted.len() + withheld.len()`.
    pub offered: usize,
    /// Admitted votes with weights, in deterministic order.
    pub admitted: Vec<WeightedVote>,
    /// Withheld ballots (zero weight: no evidence or a zero factor),
    /// preserved verbatim in deterministic order. On the
    /// mixed-cluster fail-closed path every ballot is withheld,
    /// because no ballot was admitted to a decision.
    pub withheld: Vec<JurorVote>,
    /// Dissent records assembled from the losing admitted votes (all
    /// admitted votes when the panel tied), preserved in every
    /// outcome alongside the decision they dissented from.
    pub dissent: Vec<DissentRecord>,
}

impl JuryOutcome {
    /// True when the receipt counts reconcile:
    /// `offered == admitted.len() + withheld.len()`.
    pub fn receipt_reconciles(&self) -> bool {
        self.offered == self.admitted.len() + self.withheld.len()
    }

    /// Number of admitted votes (`admitted.len()`).
    pub fn admitted_count(&self) -> usize {
        self.admitted.len()
    }

    /// Number of withheld ballots (`withheld.len()`).
    pub fn withheld_count(&self) -> usize {
        self.withheld.len()
    }

    /// Gate-style exit code for this outcome (see
    /// [`JuryOutcomeKind::gate_exit_code`]).
    pub fn gate_exit_code(&self) -> i32 {
        self.outcome.gate_exit_code()
    }
}

const fn evidence_kind_rank(kind: EvidenceKind) -> u8 {
    match kind {
        EvidenceKind::FileLine => 0,
        EvidenceKind::GraphHop => 1,
        EvidenceKind::VaultFact => 2,
        EvidenceKind::TestReceipt => 3,
        EvidenceKind::Linter => 4,
    }
}

fn compare_evidence_refs(a: &[EvidenceRef], b: &[EvidenceRef]) -> Ordering {
    for (x, y) in a.iter().zip(b.iter()) {
        match x.pointer.cmp(&y.pointer) {
            Ordering::Equal => {}
            non_equal => return non_equal,
        }
        match evidence_kind_rank(x.kind).cmp(&evidence_kind_rank(y.kind)) {
            Ordering::Equal => {}
            non_equal => return non_equal,
        }
    }
    a.len().cmp(&b.len())
}

/// Full deterministic ballot order: the [`compare_votes`] key first
/// (juror, verdict, severity), then weight and the individual weight
/// factors, then the evidence pointers. Sorting the panel by this key
/// before [`compute_quorum`] runs makes its stable sorts reproduce
/// the same admitted, withheld, and dissent order from any input
/// permutation of the same ballot multiset.
fn compare_ballots(a: &JurorVote, b: &JurorVote) -> Ordering {
    a.cluster_id
        .cmp(&b.cluster_id)
        .then_with(|| compare_votes(a, b))
        .then_with(|| a.weight().total_cmp(&b.weight()))
        .then_with(|| a.evidence.total_cmp(&b.evidence))
        .then_with(|| a.calibration.total_cmp(&b.calibration))
        .then_with(|| a.independence.total_cmp(&b.independence))
        .then_with(|| compare_evidence_refs(&a.evidence_refs, &b.evidence_refs))
}

/// Run one sealed panel of ballots to a gate-facing decision.
///
/// Pure: the ballots are inputs, there are no model calls and no
/// clock reads. The given `policy` is applied directly — its path
/// globs are ignored, because selecting the policy for a path is the
/// caller's job ([`policy_for_path`] does that selection) — and the
/// weighted plurality, threshold, admitted-juror minimum, and dissent
/// floor are decided by [`compute_quorum`]. An investigate plurality
/// collapses to [`JuryOutcomeKind::NoQuorum`].
///
/// The ballots must form a single cluster's panel. A panel spanning
/// more than one `cluster_id` is not one decision, so it fails closed:
/// `NoQuorum`, nothing admitted, every ballot withheld verbatim in
/// deterministic order, and no dissent (dissent records are assembled
/// only from admitted losing votes). An empty panel is likewise
/// `NoQuorum` with zero counts. Dissent records produced here carry
/// `valid_from = 0`; use [`compute_quorum`] directly when a real
/// timestamp is needed.
pub fn run_jury(ballots: &[JurorVote], policy: &QuorumPolicy) -> JuryOutcome {
    let mut sorted: Vec<JurorVote> = ballots.to_vec();
    sorted.sort_by(compare_ballots);

    let mixed_clusters = sorted
        .windows(2)
        .any(|pair| pair[0].cluster_id != pair[1].cluster_id);
    if mixed_clusters {
        return JuryOutcome {
            outcome: JuryOutcomeKind::NoQuorum,
            cluster_id: String::new(),
            policy_id: policy.id.clone(),
            threshold: if policy.threshold.is_finite() && policy.threshold >= 0.0 {
                policy.threshold
            } else {
                0.0
            },
            weighted_merge: 0.0,
            weighted_block: 0.0,
            weighted_investigate: 0.0,
            offered: sorted.len(),
            admitted: Vec::new(),
            withheld: sorted,
            dissent: Vec::new(),
        };
    }

    let cluster_id = sorted.first().map_or("", |v| v.cluster_id.as_str());
    let mut applied = policy.clone();
    applied.path_globs.clear();
    let quorum = compute_quorum(&sorted, cluster_id, "", &[applied], 0);
    let QuorumResult {
        cluster_id,
        outcome,
        policy_id,
        threshold,
        weighted_merge,
        weighted_block,
        weighted_investigate,
        admitted,
        withheld,
        dissent,
        ..
    } = quorum;

    JuryOutcome {
        outcome: JuryOutcomeKind::from(outcome),
        cluster_id,
        // The applied policy always matches (its globs were cleared
        // above), so `None` is unreachable; fall back to empty rather
        // than panic if that ever changes.
        policy_id: policy_id.unwrap_or_default(),
        threshold,
        weighted_merge,
        weighted_block,
        weighted_investigate,
        offered: ballots.len(),
        admitted,
        withheld,
        dissent,
    }
}

/// Render a gate-facing text receipt for a [`JuryOutcome`]: one header
/// line, `<kind label> admitted=<n> withheld=<n>`, followed by one
/// `<juror> <reason>` line per dissent record in stored order. The
/// reason is the record's preserved dissenting claim.
///
/// Pure: it only formats fields already present on `outcome` — no I/O,
/// no clock reads, no recomputation. Lines are joined with `\n` and
/// there is no trailing newline, so an outcome with no dissent is a
/// single header line.
pub fn render_jury_text(outcome: &JuryOutcome) -> String {
    let mut lines = Vec::with_capacity(1 + outcome.dissent.len());
    lines.push(format!(
        "{} admitted={} withheld={}",
        outcome.outcome.as_str(),
        outcome.admitted_count(),
        outcome.withheld_count()
    ));
    lines.extend(
        outcome
            .dissent
            .iter()
            .map(|record| format!("{} {}", record.juror, record.claim)),
    );
    lines.join("\n")
}

fn path_matches(pattern: &str, path: &str) -> bool {
    let pat = pattern.replace('\\', "/");
    let pth = path.replace('\\', "/");
    let pat_segs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
    let path_segs: Vec<&str> = pth.split('/').filter(|s| !s.is_empty()).collect();
    segments_match(&pat_segs, &path_segs)
}

fn segments_match(pattern: &[&str], path: &[&str]) -> bool {
    if pattern.is_empty() {
        return path.is_empty();
    }
    if pattern[0] == "**" {
        return (0..=path.len()).any(|skip| segments_match(&pattern[1..], &path[skip..]));
    }
    !path.is_empty()
        && segment_matches(pattern[0], path[0])
        && segments_match(&pattern[1..], &path[1..])
}

/// Wildcard match within one path segment: `*` matches any run of
/// characters (never `/`, since segments contain none), `?` exactly one.
fn segment_matches(pattern: &str, segment: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let s: Vec<char> = segment.chars().collect();
    let (mut pi, mut si) = (0usize, 0usize);
    let (mut star, mut retry) = (usize::MAX, 0usize);
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = pi;
            retry = si;
            pi += 1;
        } else if star != usize::MAX {
            pi = star + 1;
            retry += 1;
            si = retry;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A weight-1.0 admitted vote on `cluster-1`: test-receipt
    /// evidence (strength 1.0) at calibration and independence 1.0.
    fn vote(juror: &str, verdict: VoteVerdict, severity: Severity) -> JurorVote {
        JurorVote::new(
            juror,
            "cluster-1",
            verdict,
            severity,
            vec![EvidenceRef {
                kind: EvidenceKind::TestReceipt,
                pointer: format!("tests/{juror}.rs:1"),
            }],
            1.0,
            1.0,
        )
    }

    /// A ballot with no evidence refs: inadmissible, weighs zero.
    fn unevidenced(juror: &str, verdict: VoteVerdict) -> JurorVote {
        JurorVote::new(
            juror,
            "cluster-1",
            verdict,
            Severity::P2,
            Vec::new(),
            1.0,
            1.0,
        )
    }

    fn assert_receipt(outcome: &JuryOutcome, offered: usize) {
        assert_eq!(outcome.offered, offered);
        assert_eq!(
            outcome.offered,
            outcome.admitted.len() + outcome.withheld.len()
        );
        assert!(outcome.receipt_reconciles());
    }

    #[test]
    fn unanimous_merge() {
        let ballots = vec![
            vote("ana", VoteVerdict::Merge, Severity::P2),
            vote("ben", VoteVerdict::Merge, Severity::P2),
            vote("cy", VoteVerdict::Merge, Severity::P2),
        ];
        let outcome = run_jury(&ballots, &QuorumPolicy::auto());

        assert_eq!(outcome.outcome, JuryOutcomeKind::Merge);
        assert_eq!(outcome.outcome.as_str(), "merge");
        assert_eq!(outcome.gate_exit_code(), 0);
        assert_eq!(outcome.cluster_id, "cluster-1");
        assert_eq!(outcome.policy_id, "auto");
        assert_eq!(outcome.weighted_merge, 3.0);
        assert_eq!(outcome.admitted_count(), 3);
        assert_eq!(outcome.withheld_count(), 0);
        assert!(outcome.dissent.is_empty());
        assert_receipt(&outcome, 3);
    }

    #[test]
    fn split_block() {
        let ballots = vec![
            vote("ana", VoteVerdict::Block, Severity::P1),
            vote("ben", VoteVerdict::Block, Severity::P1),
            vote("cy", VoteVerdict::Block, Severity::P1),
            vote("dee", VoteVerdict::Merge, Severity::P2),
        ];
        let outcome = run_jury(&ballots, &QuorumPolicy::auto());

        assert_eq!(outcome.outcome, JuryOutcomeKind::Block);
        assert_eq!(outcome.gate_exit_code(), 2);
        assert_eq!(outcome.weighted_block, 3.0);
        assert_eq!(outcome.weighted_merge, 1.0);
        assert_eq!(outcome.dissent.len(), 1);
        assert_eq!(outcome.dissent[0].juror, "dee");
        assert_eq!(outcome.dissent[0].severity, Severity::P2);
        assert!(outcome.dissent[0].is_open());
        assert_receipt(&outcome, 4);
    }

    #[test]
    fn tie_no_quorum() {
        let ballots = vec![
            vote("ana", VoteVerdict::Merge, Severity::P2),
            vote("ben", VoteVerdict::Merge, Severity::P2),
            vote("cy", VoteVerdict::Block, Severity::P2),
            vote("dee", VoteVerdict::Block, Severity::P2),
        ];
        let outcome = run_jury(&ballots, &QuorumPolicy::auto());

        assert_eq!(outcome.outcome, JuryOutcomeKind::NoQuorum);
        assert_eq!(outcome.gate_exit_code(), 1);
        assert_eq!(outcome.weighted_merge, outcome.weighted_block);
        // No plurality: every admitted vote is preserved as dissent.
        assert_eq!(outcome.dissent.len(), 4);
        assert_receipt(&outcome, 4);
    }

    #[test]
    fn dissent_preserved_on_merge() {
        // The block vote sits below the auto preset's P1 dissent
        // floor, so the merge stands — but the dissent is kept.
        let ballots = vec![
            vote("ana", VoteVerdict::Merge, Severity::P2),
            vote("ben", VoteVerdict::Merge, Severity::P2),
            vote("cy", VoteVerdict::Merge, Severity::P2),
            vote("dee", VoteVerdict::Block, Severity::P2),
        ];
        let outcome = run_jury(&ballots, &QuorumPolicy::auto());

        assert_eq!(outcome.outcome, JuryOutcomeKind::Merge);
        assert_eq!(outcome.dissent.len(), 1);
        let dissent = &outcome.dissent[0];
        assert_eq!(dissent.juror, "dee");
        assert_eq!(dissent.cluster_id, "cluster-1");
        assert_eq!(dissent.severity, Severity::P2);
        assert!(dissent.is_open());
        // The pure runner reads no clock and stamps valid_from 0.
        assert_eq!(dissent.valid_from, 0);
        assert_receipt(&outcome, 4);
    }

    #[test]
    fn withheld_ballots_still_receipt() {
        let ballots = vec![
            vote("ana", VoteVerdict::Merge, Severity::P2),
            vote("ben", VoteVerdict::Merge, Severity::P2),
            vote("cy", VoteVerdict::Merge, Severity::P2),
            unevidenced("dee", VoteVerdict::Merge),
        ];
        let outcome = run_jury(&ballots, &QuorumPolicy::auto());

        assert_eq!(outcome.outcome, JuryOutcomeKind::Merge);
        assert_eq!(outcome.admitted_count(), 3);
        assert_eq!(outcome.withheld_count(), 1);
        assert_eq!(outcome.withheld[0].juror, "dee");
        assert_receipt(&outcome, 4);
    }

    #[test]
    fn input_order_does_not_change_outcome() {
        let ballots = vec![
            vote("dee", VoteVerdict::Block, Severity::P2),
            unevidenced("eli", VoteVerdict::Merge),
            vote("cy", VoteVerdict::Merge, Severity::P2),
            vote("ana", VoteVerdict::Merge, Severity::P2),
            vote("ben", VoteVerdict::Merge, Severity::P2),
        ];
        let mut reversed = ballots.clone();
        reversed.reverse();

        let forward = run_jury(&ballots, &QuorumPolicy::auto());
        let backward = run_jury(&reversed, &QuorumPolicy::auto());

        assert_eq!(forward, backward);
        assert_eq!(forward.outcome, JuryOutcomeKind::Merge);
        assert_receipt(&forward, 5);
    }

    #[test]
    fn empty_panel_no_quorum() {
        let outcome = run_jury(&[], &QuorumPolicy::auto());

        assert_eq!(outcome.outcome, JuryOutcomeKind::NoQuorum);
        assert_eq!(outcome.gate_exit_code(), 1);
        assert!(outcome.admitted.is_empty());
        assert!(outcome.withheld.is_empty());
        assert!(outcome.dissent.is_empty());
        assert_receipt(&outcome, 0);
    }

    #[test]
    fn mixed_clusters_fail_closed() {
        let mut stray = vote("cy", VoteVerdict::Merge, Severity::P2);
        stray.cluster_id = "cluster-2".to_string();
        let ballots = vec![
            vote("ana", VoteVerdict::Merge, Severity::P2),
            vote("ben", VoteVerdict::Merge, Severity::P2),
            stray,
        ];
        let outcome = run_jury(&ballots, &QuorumPolicy::auto());

        assert_eq!(outcome.outcome, JuryOutcomeKind::NoQuorum);
        assert_eq!(outcome.cluster_id, "");
        assert!(outcome.admitted.is_empty());
        assert_eq!(outcome.withheld.len(), 3);
        assert!(outcome.dissent.is_empty());
        assert_receipt(&outcome, 3);
    }

    #[test]
    fn render_jury_text_unanimous() {
        // Same ballots as `unanimous_merge`: no dissent, so a single
        // header line with the exact counts.
        let ballots = vec![
            vote("ana", VoteVerdict::Merge, Severity::P2),
            vote("ben", VoteVerdict::Merge, Severity::P2),
            vote("cy", VoteVerdict::Merge, Severity::P2),
        ];
        let outcome = run_jury(&ballots, &QuorumPolicy::auto());

        assert_eq!(render_jury_text(&outcome), "merge admitted=3 withheld=0");
    }

    #[test]
    fn render_jury_text_split() {
        // A 3-2 merge split: the two block votes sit below the auto
        // preset's P1 dissent floor, so the merge stands and both are
        // preserved as dissent. This checks the per-dissent lines and
        // that they follow the stored (juror-sorted) order.
        let ballots = vec![
            vote("ana", VoteVerdict::Merge, Severity::P2),
            vote("ben", VoteVerdict::Merge, Severity::P2),
            vote("cy", VoteVerdict::Merge, Severity::P2),
            vote("dee", VoteVerdict::Block, Severity::P2),
            vote("eli", VoteVerdict::Block, Severity::P2),
        ];
        let outcome = run_jury(&ballots, &QuorumPolicy::auto());

        assert_eq!(
            render_jury_text(&outcome),
            "merge admitted=5 withheld=0\n\
             dee block vote at severity P2 preserved as dissent\n\
             eli block vote at severity P2 preserved as dissent"
        );
    }

    #[test]
    fn render_jury_text_empty() {
        let outcome = run_jury(&[], &QuorumPolicy::auto());

        assert_eq!(
            render_jury_text(&outcome),
            "no-quorum admitted=0 withheld=0"
        );
    }
}
