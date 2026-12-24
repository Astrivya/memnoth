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
