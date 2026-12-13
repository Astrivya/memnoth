//! Self-healing graph planning over in-memory edges.
//!
//! Pure core: given stored edges, fresh observations of the bytes and
//! scans behind them, and a policy, produce a deterministic plan — which
//! edges are suspect, how each is tainted, and the cheapest repair. No
//! filesystem, store, or extractor access happens here; callers supply
//! current content hashes and independent scan outcomes as observations.
//!
//! Invariants the plan upholds:
//!
//! * Suspect edges are tainted first and excluded from `exact` answers,
//!   never silently rewritten in place.
//! * Healing never upgrades a stamp: a re-derived or demoted edge is
//!   capped at the original tier and resolution, stepped down at most.
//! * Removal is tombstone-only — there is deliberately no delete action —
//!   and a tombstone requires both independent scans absent plus an
//!   explicit prune policy.
//! * Execution applies demote/quarantine/tombstone ops only, re-checks
//!   the prune gate, and never inserts a re-extracted edge: re-derivation
//!   surfaces as a candidate for a separate ingest step.
//! * Every stored row lands in exactly one receipt bucket, so the counts
//!   reconcile by construction.
//! * Input order never changes the plan: stored rows, observations, and
//!   outputs are all sorted before anything is decided.
//!
//! Per-edge detection priority is unreadable, then stale, then missing
//! definition, then unreproducible, then tier overclaim. Duplicates are
//! collapsed in a pre-pass; count incoherence is plan-level, not per-edge.

use std::cmp::Ordering;
use std::collections::BTreeMap;

/// One edge's identity: the join key every observation and row shares.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EdgeIdentity {
    /// Node the edge leaves (symbol or file identity, caller's spelling).
    pub source: String,
    /// Node the edge reaches.
    pub target: String,
    /// Relation kind label (`calls`, `references`, …).
    pub kind: String,
}

impl EdgeIdentity {
    /// An edge identity from its three parts.
    pub fn new(
        source: impl Into<String>,
        target: impl Into<String>,
        kind: impl Into<String>,
    ) -> Self {
        Self {
            source: source.into(),
            target: target.into(),
            kind: kind.into(),
        }
    }
}

/// Precision tier of an edge, weakest first.
///
/// Declared weakest-to-strongest so a mixed answer takes the weakest tier
/// it used. The labels are the established wire spellings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum HealPrecision {
    /// Name matching only; no resolved types.
    #[default]
    Lexical,
    /// Parsed scopes and call shapes; calls not type-resolved.
    TreeSitter,
    /// Definitions and references resolved by a language server.
    Lsp,
    /// Symbol identity taken from an imported per-commit index.
    Scip,
}

impl HealPrecision {
    /// Every tier, weakest first.
    pub const ALL: [Self; 4] = [Self::Lexical, Self::TreeSitter, Self::Lsp, Self::Scip];

    /// The stable wire label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Lexical => "lexical",
            Self::TreeSitter => "tree-sitter",
            Self::Lsp => "lsp",
            Self::Scip => "scip",
        }
    }

    /// Parse a wire label, accepting both spellings of the middle tier.
    pub fn parse(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "lexical" => Some(Self::Lexical),
            "tree-sitter" | "tree_sitter" | "treesitter" => Some(Self::TreeSitter),
            "lsp" => Some(Self::Lsp),
            "scip" => Some(Self::Scip),
            _ => None,
        }
    }

    /// The weaker of two tiers.
    pub fn weakest(self, other: Self) -> Self {
        self.min(other)
    }

    /// One step weaker, saturating at the weakest tier.
    pub fn step_down(self) -> Self {
        match self {
            Self::Scip => Self::Lsp,
            Self::Lsp => Self::TreeSitter,
            Self::TreeSitter | Self::Lexical => Self::Lexical,
        }
    }
}

/// How firmly an edge is resolved, weakest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum HealResolution {
    /// A candidate mention; the weakest claim an edge can carry.
    #[default]
    Candidate,
    /// Name-level evidence only; never promoted to a certain break.
    Likely,
    /// Resolved to this exact target.
    Resolved,
}

impl HealResolution {
    /// Every resolution, weakest first.
    pub const ALL: [Self; 3] = [Self::Candidate, Self::Likely, Self::Resolved];

    /// The stable wire label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::Likely => "likely",
            Self::Resolved => "resolved",
        }
    }

    /// Parse a wire label.
    pub fn parse(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "candidate" => Some(Self::Candidate),
            "likely" => Some(Self::Likely),
            "resolved" => Some(Self::Resolved),
            _ => None,
        }
    }

    /// The weaker of two resolutions.
    pub fn weakest(self, other: Self) -> Self {
        self.min(other)
    }

    /// One step weaker, saturating at `Candidate`.
    pub fn step_down(self) -> Self {
        match self {
            HealResolution::Resolved => HealResolution::Likely,
            HealResolution::Likely | HealResolution::Candidate => HealResolution::Candidate,
        }
    }
}

/// A stamp produced by re-derivation: what the stronger extractor run
/// actually earned, before any cap is applied.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DerivedStamp {
    /// Tier the re-deriving extractor actually ran at.
    pub tier: HealPrecision,
    /// Resolution the re-derivation actually earned.
    pub resolution: HealResolution,
    /// Extractor key (grammar/query version) that produced the stamp.
    pub extractor_key: String,
}

impl DerivedStamp {
    /// A derived stamp from its three parts.
    pub fn new(
        tier: HealPrecision,
        resolution: HealResolution,
        extractor_key: impl Into<String>,
    ) -> Self {
        Self {
            tier,
            resolution,
            extractor_key: extractor_key.into(),
        }
    }
}

/// The stamp a healed edge may carry: a derived stamp capped at the
/// original edge's stamp.
///
/// The fields are private and the only constructor is [`Self::cap`],
/// which takes the minimum on both axes. Code outside this module
/// therefore cannot mint a healed stamp stronger than the original
/// edge — the ceiling is a property of the type, not a convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CappedStamp {
    tier: HealPrecision,
    resolution: HealResolution,
}

impl CappedStamp {
    /// Cap a derived stamp at an original edge's tier and resolution.
    pub fn cap(
        original_tier: HealPrecision,
        original_resolution: HealResolution,
        derived: &DerivedStamp,
    ) -> Self {
        Self {
            tier: derived.tier.min(original_tier),
            resolution: derived.resolution.min(original_resolution),
        }
    }

    /// The original stamp itself, for a re-derivation that earned no
    /// stronger claim than the edge already carried.
    pub fn same_as(tier: HealPrecision, resolution: HealResolution) -> Self {
        Self { tier, resolution }
    }

    /// Tier this stamp may be stored at.
    pub fn tier(self) -> HealPrecision {
        self.tier
    }

    /// Resolution this stamp may be stored at.
    pub fn resolution(self) -> HealResolution {
        self.resolution
    }

    /// Whether this stamp stays within the given original stamp.
    pub fn within(self, tier: HealPrecision, resolution: HealResolution) -> bool {
        self.tier <= tier && self.resolution <= resolution
    }
}

/// Whether two hashes are both recorded and disagree.
///
/// A blank hash means "not recorded": it is neither evidence of
/// sameness (two unknowns do not match) nor evidence of drift.
fn recorded_hash_differs(mine: &str, other: &str) -> bool {
    !mine.is_empty() && !other.is_empty() && mine != other
}

/// The proof an edge was born with: which edge, the content hashes of
/// the bytes behind it, the generation that minted it, and the stamp
/// its extractor earned.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EdgeProof {
    /// The edge this proof belongs to.
    pub identity: EdgeIdentity,
    /// Content hash of the source leaf at proof generation; blank when
    /// not recorded.
    pub source_hash: String,
    /// Content hash of the target leaf at proof generation; blank when
    /// not recorded.
    pub target_hash: String,
    /// Generation that minted the edge.
    pub generation: u64,
    /// Extractor key (grammar/query version) that produced the edge.
    pub extractor_key: String,
    /// Tier the producing extractor earned.
    pub tier: HealPrecision,
    /// Resolution the producing extractor earned.
    pub resolution: HealResolution,
}

impl EdgeProof {
    /// A proof with no recorded hashes or extractor key yet.
    pub fn new(
        identity: EdgeIdentity,
        tier: HealPrecision,
        resolution: HealResolution,
        generation: u64,
    ) -> Self {
        Self {
            identity,
            source_hash: String::new(),
            target_hash: String::new(),
            generation,
            extractor_key: String::new(),
            tier,
            resolution,
        }
    }

    /// This proof with the content hashes recorded at generation.
    pub fn with_hashes(
        mut self,
        source_hash: impl Into<String>,
        target_hash: impl Into<String>,
    ) -> Self {
        self.source_hash = source_hash.into();
        self.target_hash = target_hash.into();
        self
    }

    /// This proof with its producing extractor key recorded.
    pub fn with_extractor_key(mut self, extractor_key: impl Into<String>) -> Self {
        self.extractor_key = extractor_key.into();
        self
    }

    /// The edge this proof belongs to.
    pub fn edge(&self) -> &EdgeIdentity {
        &self.identity
    }

    /// Whether current leaf hashes contradict this proof: either side
    /// recorded on both ends and different. Blank never contradicts —
    /// absence of a hash is "not checked", never proof of drift.
    pub fn contradicts(&self, current_source_hash: &str, current_target_hash: &str) -> bool {
        recorded_hash_differs(&self.source_hash, current_source_hash)
            || recorded_hash_differs(&self.target_hash, current_target_hash)
    }
}

/// Why an edge is suspect, in detection order.
///
/// The codes are the stable class labels callers report; the variants
/// are deliberately generic so a verdict never outruns what the checks
/// behind it actually establish.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SuspectReason {
    /// C1: current bytes no longer match the leaf hashes at proof time.
    StaleLeaf,
    /// C2: the edge names a target no longer declared.
    MissingDefinition,
    /// C3: no independent scan can reproduce the edge.
    Unreproducible,
    /// C4: the same edge was admitted more than once.
    Duplicate,
    /// C5: the stored stamp exceeds what its extractor earned.
    TierOverclaim,
    /// C6: the source cannot be read, so the edge answers from stale rows.
    UnreadableSource,
    /// C7: declared counts disagree with counted rows.
    CountIncoherence,
}

impl SuspectReason {
    /// Every reason, in detection order.
    pub const ALL: [Self; 7] = [
        Self::StaleLeaf,
        Self::MissingDefinition,
        Self::Unreproducible,
        Self::Duplicate,
        Self::TierOverclaim,
        Self::UnreadableSource,
        Self::CountIncoherence,
    ];

    /// The stable class code (`C1`…`C7`).
    pub fn code(self) -> &'static str {
        match self {
            Self::StaleLeaf => "C1",
            Self::MissingDefinition => "C2",
            Self::Unreproducible => "C3",
            Self::Duplicate => "C4",
            Self::TierOverclaim => "C5",
            Self::UnreadableSource => "C6",
            Self::CountIncoherence => "C7",
        }
    }

    /// The stable snake-case label for reports.
    pub fn label(self) -> &'static str {
        match self {
            Self::StaleLeaf => "stale-leaf",
            Self::MissingDefinition => "missing-definition",
            Self::Unreproducible => "unreproducible",
            Self::Duplicate => "duplicate",
            Self::TierOverclaim => "tier-overclaim",
            Self::UnreadableSource => "unreadable-source",
            Self::CountIncoherence => "count-incoherence",
        }
    }
}

/// Taint state of an edge after a sweep, ordered by severity.
///
/// `Clean` is the only state that may feed an `exact` answer. `Tainted`
/// edges are listed but excluded; `Quarantined` edges answer from rows
/// the current bytes cannot back at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum TaintState {
    /// Proven against current bytes; may answer at full strength.
    #[default]
    Clean,
    /// Suspect; listed with its reason, excluded from `exact`.
    Tainted,
    /// Source unreadable; scoped degradation, never a silent answer.
    Quarantined,
}

impl TaintState {
    /// The stable snake-case label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Tainted => "tainted",
            Self::Quarantined => "quarantined",
        }
    }

    /// Parse a label back.
    pub fn parse(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "clean" => Some(Self::Clean),
            "tainted" => Some(Self::Tainted),
            "quarantined" => Some(Self::Quarantined),
            _ => None,
        }
    }

    /// Whether this state is `Clean`.
    pub fn is_clean(self) -> bool {
        self == Self::Clean
    }

    /// Whether an edge in this state must be excluded from `exact`.
    pub fn excludes_from_exact(self) -> bool {
        !self.is_clean()
    }
}

/// One stored edge with its proof and its taint as last recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEdge {
    /// Proof the edge was born with.
    pub proof: EdgeProof,
    /// Taint as last recorded by a prior sweep.
    pub taint: TaintState,
    /// Reason recorded with a non-clean taint, when known.
    pub reason: Option<SuspectReason>,
}

impl StoredEdge {
    /// A clean stored edge, never yet suspected.
    pub fn new(proof: EdgeProof) -> Self {
        Self {
            proof,
            taint: TaintState::Clean,
            reason: None,
        }
    }

    /// A stored edge already tainted, with the reason recorded then.
    pub fn suspect(proof: EdgeProof, reason: SuspectReason) -> Self {
        Self {
            proof,
            taint: TaintState::Tainted,
            reason: Some(reason),
        }
    }

    /// A stored edge already quarantined, with the reason recorded then.
    pub fn quarantined(proof: EdgeProof, reason: SuspectReason) -> Self {
        Self {
            proof,
            taint: TaintState::Quarantined,
            reason: Some(reason),
        }
    }

    /// The reason a suspect edge carries: the recorded one, or the
    /// fallback its taint implies when none was recorded.
    pub fn effective_reason(&self) -> Option<SuspectReason> {
        self.reason.or(match self.taint {
            TaintState::Clean => None,
            TaintState::Tainted => Some(SuspectReason::Unreproducible),
            TaintState::Quarantined => Some(SuspectReason::UnreadableSource),
        })
    }
}

/// Fresh evidence about one edge, gathered by the caller against the
/// bytes currently on disk.
///
/// Every check is optional except readability: `None` means "not
/// checked this sweep" and can neither convict nor clear an edge on
/// that axis. The two scan fields are the independent families — a
/// parser-tier scan and a lexical-tier scan — and neither is authored
/// by a suggestion mechanism: a scan that finds nothing in strings or
/// comments is a scan result, not an edge.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EdgeObservation {
    /// Edge this observation is about.
    pub identity: EdgeIdentity,
    /// Current source-leaf content hash; blank when not recorded.
    pub source_hash: String,
    /// Current target-leaf content hash; blank when not recorded.
    pub target_hash: String,
    /// Whether the target is still declared, when checked.
    pub target_declared: Option<bool>,
    /// Whether the parser-tier scan reproduces the edge, when run.
    pub parser_found: Option<bool>,
    /// Whether the lexical-tier scan reproduces the edge, when run.
    pub token_found: Option<bool>,
    /// Stamp earned by re-derivation, when an extractor actually ran.
    pub derived: Option<DerivedStamp>,
    /// Whether the source could be read at all.
    pub readable: bool,
}

impl EdgeObservation {
    /// An observation with nothing checked yet and a readable source.
    pub fn new(identity: EdgeIdentity) -> Self {
        Self {
            identity,
            source_hash: String::new(),
            target_hash: String::new(),
            target_declared: None,
            parser_found: None,
            token_found: None,
            derived: None,
            readable: true,
        }
    }

    /// This observation with current leaf hashes recorded.
    pub fn with_hashes(
        mut self,
        source_hash: impl Into<String>,
        target_hash: impl Into<String>,
    ) -> Self {
        self.source_hash = source_hash.into();
        self.target_hash = target_hash.into();
        self
    }

    /// This observation with the target-declared verdict recorded.
    pub fn with_target_declared(mut self, declared: bool) -> Self {
        self.target_declared = Some(declared);
        self
    }

    /// This observation with the parser-tier scan verdict recorded.
    pub fn with_parser_found(mut self, found: bool) -> Self {
        self.parser_found = Some(found);
        self
    }

    /// This observation with the lexical-tier scan verdict recorded.
    pub fn with_token_found(mut self, found: bool) -> Self {
        self.token_found = Some(found);
        self
    }

    /// This observation with the re-derived stamp recorded.
    pub fn with_derived(mut self, derived: DerivedStamp) -> Self {
        self.derived = Some(derived);
        self
    }

    /// This observation marked as coming from an unreadable source.
    pub fn mark_unreadable(mut self) -> Self {
        self.readable = false;
        self
    }

    /// Whether both independent scans ran and found nothing.
    pub fn dual_absent(&self) -> bool {
        self.parser_found == Some(false) && self.token_found == Some(false)
    }
}

/// Repair policy for one sweep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HealPolicy {
    /// Whether a dual-absent edge may be tombstoned. Off by default:
    /// detection, demotion, and quarantine need no opt-in; retiring an
    /// edge does.
    pub prune_with_tombstone: bool,
}

impl HealPolicy {
    /// Detect, demote, quarantine, and re-extract only — never tombstone
    /// a sole surviving edge. This is the default policy.
    pub fn detect_only() -> Self {
        Self {
            prune_with_tombstone: false,
        }
    }

    /// Allow tombstoning a sole surviving edge when both independent
    /// scans agree it is absent.
    pub fn with_prune() -> Self {
        Self {
            prune_with_tombstone: true,
        }
    }
}

/// One repair the plan instructs. There is deliberately no delete
/// variant: the strongest removal a plan can express is `Tombstone`,
/// which retires the row while keeping its tombstone record until the
/// retention policy collects it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepairAction {
    /// Lower the edge's stamp, never raise it. Both target stamps are
    /// at or below the `from` stamps by construction (see
    /// [`RepairAction::demote`]).
    Demote {
        /// Edge to demote.
        edge: EdgeIdentity,
        /// Why the edge is suspect.
        reason: SuspectReason,
        /// Stamp tier before the demotion.
        from_tier: HealPrecision,
        /// Stamp tier after the demotion; never above `from_tier`.
        to_tier: HealPrecision,
        /// Resolution before the demotion.
        from_resolution: HealResolution,
        /// Resolution after the demotion; never above `from_resolution`.
        to_resolution: HealResolution,
    },
    /// Quarantine the edge: its source cannot be read, so it stops
    /// answering until a readable sweep re-proves it.
    Quarantine {
        /// Edge to quarantine.
        edge: EdgeIdentity,
        /// Why the edge is suspect.
        reason: SuspectReason,
    },
    /// Re-extract the edge against current bytes. The result stamp is
    /// a [`CappedStamp`]: re-derivation can reproduce the original
    /// claim at most, never exceed it.
    Reextract {
        /// Edge to re-extract.
        edge: EdgeIdentity,
        /// Why the edge is suspect (or was, before re-proof).
        reason: SuspectReason,
        /// Capped stamp the re-extracted edge may carry.
        stamp: CappedStamp,
    },
    /// Retire the edge as a tombstone. Emitted only for a redundant
    /// duplicate row, or for a sole edge both independent scans found
    /// absent under a prune policy. The row survives the action.
    Tombstone {
        /// Edge to retire.
        edge: EdgeIdentity,
        /// Why the edge is suspect.
        reason: SuspectReason,
    },
}

impl RepairAction {
    /// The edge this action treats.
    pub fn edge(&self) -> &EdgeIdentity {
        match self {
            Self::Demote { edge, .. }
            | Self::Quarantine { edge, .. }
            | Self::Reextract { edge, .. }
            | Self::Tombstone { edge, .. } => edge,
        }
    }

    /// Why the treated edge is suspect.
    pub fn reason(&self) -> SuspectReason {
        match self {
            Self::Demote { reason, .. }
            | Self::Quarantine { reason, .. }
            | Self::Reextract { reason, .. }
            | Self::Tombstone { reason, .. } => *reason,
        }
    }

    /// Whether this action is a tombstone.
    pub fn is_tombstone(&self) -> bool {
        matches!(self, Self::Tombstone { .. })
    }

    /// A demotion, or `None` when either target stamp exceeds its
    /// `from` stamp. A request to upgrade by healing is rejected here,
    /// at construction, rather than clamped silently.
    pub fn demote(
        edge: EdgeIdentity,
        reason: SuspectReason,
        from_tier: HealPrecision,
        to_tier: HealPrecision,
        from_resolution: HealResolution,
        to_resolution: HealResolution,
    ) -> Option<Self> {
        if to_tier > from_tier || to_resolution > from_resolution {
            return None;
        }
        Some(Self::Demote {
            edge,
            reason,
            from_tier,
            to_tier,
            from_resolution,
            to_resolution,
        })
    }
}

/// One suspect edge after the sweep: its identity, its primary reason,
/// and its taint once the planned action (if any) is applied. A
/// tombstoned edge is reported `Tainted` here — the taint it carried
/// into retirement; the action itself records the tombstone.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SuspectEdge {
    /// The suspect edge.
    pub edge: EdgeIdentity,
    /// Primary detection class.
    pub reason: SuspectReason,
    /// Taint after the planned repair.
    pub taint: TaintState,
}

/// Counts for one sweep. Every stored row lands in exactly one bucket,
/// so `clean + carried_over + carried + demoted + quarantined +
/// reextracted + tombstoned == total` by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HealReceipt {
    /// Stored rows examined.
    pub total: usize,
    /// Canonical edges verified clean this sweep.
    pub clean: usize,
    /// Clean edges with no observation this sweep; carried over
    /// unverified, and labelled as such rather than called proven.
    pub carried_over: usize,
    /// Suspect edges already in their healed state; no new action.
    pub carried: usize,
    /// Edges demoted.
    pub demoted: usize,
    /// Edges newly quarantined.
    pub quarantined: usize,
    /// Edges sent for re-extraction against current bytes.
    pub reextracted: usize,
    /// Rows retired as tombstones (duplicate copies and, under a prune
    /// policy, dual-absent sole edges).
    pub tombstoned: usize,
}

impl HealReceipt {
    /// Sum of every bucket except `total` itself.
    pub fn accounted(&self) -> usize {
        self.clean
            + self.carried_over
            + self.carried
            + self.demoted
            + self.quarantined
            + self.reextracted
            + self.tombstoned
    }

    /// Whether every examined row is accounted for exactly once.
    pub fn reconciles(&self) -> bool {
        self.accounted() == self.total
    }
}

/// The outcome of one sweep: suspects with their post-repair taint, the
/// repairs to apply, the verified-clean edges, and the receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealPlan {
    /// Every suspect edge, sorted by identity then reason.
    pub suspects: Vec<SuspectEdge>,
    /// Repairs to apply, in deterministic edge order. At most one
    /// action per suspect row; duplicate rows carry their own
    /// tombstone.
    pub actions: Vec<RepairAction>,
    /// Canonical edges verified clean against current bytes.
    pub clean: Vec<EdgeIdentity>,
    /// Clean edges no observation covered this sweep.
    pub carried_over: Vec<EdgeIdentity>,
    /// Whether the caller's declared row count disagreed with the
    /// stored rows actually examined (C7). The receipt counts are
    /// recomputed from the rows, so they still reconcile; the flag is
    /// what a caller must surface instead of trusting the declared
    /// count.
    pub count_incoherent: bool,
    /// Policy the plan was built under. Execution re-reads the prune
    /// flag from here, so a stale or hand-built plan cannot tombstone
    /// a sole edge under a prune-off policy.
    pub policy: HealPolicy,
    /// Bucket counts for the sweep.
    pub receipt: HealReceipt,
}

impl HealPlan {
    /// Whether the receipt accounts for every examined row exactly once.
    pub fn reconciles(&self) -> bool {
        self.receipt.reconciles()
    }

    /// Suspect edges still suspect after their planned repair,
    /// tombstoned rows included.
    pub fn suspect_count(&self) -> usize {
        self.suspects.len()
    }
}

/// Destination for executed heal repairs.
///
/// Execution is a translation from a [`HealPlan`] to these three ops
/// plus state queries; there is deliberately no insert or upsert op,
/// so a re-extracted edge can never enter the store through execution
/// — [`execute_plan`] reports it as a [`ReextractCandidate`] instead.
/// Ops are keyed by edge identity, not by stored row.
///
/// No store adapter exists yet: implementing this trait over the
/// durable store (transactional demote/quarantine/tombstone plus the
/// state queries below) is the follow-up that wires execution to
/// storage. Until then a sink is an in-memory translation target.
///
/// Methods take `&self` so the trait is usable as `&dyn EdgeSink`;
/// implementations need interior mutability or locking. A mutator
/// returns `false` when it could not apply the op (for example the
/// edge is absent), which the report records as failed rather than
/// applied. The `is_*` queries default to `false`: a sink that does
/// not answer them gets no executor-level idempotency, so its
/// mutators must themselves tolerate re-application.
pub trait EdgeSink {
    /// Lower an edge's stamp to the given targets. Never called with
    /// a target above the `from` stamp: [`execute_plan`] rejects an
    /// upgrade-shaped demote before calling.
    fn demote(
        &self,
        edge: &EdgeIdentity,
        reason: SuspectReason,
        from_tier: HealPrecision,
        to_tier: HealPrecision,
        from_resolution: HealResolution,
        to_resolution: HealResolution,
    ) -> bool;

    /// Quarantine an edge under the given reason.
    fn quarantine(&self, edge: &EdgeIdentity, reason: SuspectReason) -> bool;

    /// Retire an edge as a tombstone under the given reason. The row
    /// survives; there is no delete op.
    fn tombstone(&self, edge: &EdgeIdentity, reason: SuspectReason) -> bool;

    /// Whether this exact demotion is already in effect.
    fn is_demoted(
        &self,
        _edge: &EdgeIdentity,
        _to_tier: HealPrecision,
        _to_resolution: HealResolution,
    ) -> bool {
        false
    }

    /// Whether this edge is already quarantined under this reason.
    fn is_quarantined(&self, _edge: &EdgeIdentity, _reason: SuspectReason) -> bool {
        false
    }

    /// Whether this edge is already tombstoned under this reason.
    fn is_tombstoned(&self, _edge: &EdgeIdentity, _reason: SuspectReason) -> bool {
        false
    }
}

/// An edge the plan sent for re-extraction, reported for a separate
/// ingest step. Execution never inserts it: the candidate carries the
/// capped stamp it may be stored at once a caller actually extracts
/// and admits it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReextractCandidate {
    /// Edge awaiting re-extraction.
    pub edge: EdgeIdentity,
    /// Why the edge was sent for re-extraction.
    pub reason: SuspectReason,
    /// Capped stamp the re-extracted edge may carry.
    pub stamp: CappedStamp,
}

/// Outcome of one [`execute_plan`] run. Every action in the plan is
/// accounted exactly once across the applied ops (also recorded in
/// `applied_ops`), `already_applied`, `blocked_tombstones`, `failed`,
/// and `reextract_candidates`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HealReport {
    /// Edges demoted by this run.
    pub demoted: usize,
    /// Edges quarantined by this run.
    pub quarantined: usize,
    /// Edges tombstoned by this run.
    pub tombstoned: usize,
    /// Mutating ops applied by this run, in execution (plan) order.
    /// The three counts above are the per-kind totals of this list;
    /// `render_heal_report` lists it in this order.
    pub applied_ops: Vec<RepairAction>,
    /// Actions already in effect in the sink; the mutating op was
    /// not called again.
    pub already_applied: usize,
    /// Sole-edge tombstones refused because the plan's policy has
    /// pruning off. Duplicate-copy tombstones are not prunes and are
    /// never blocked here.
    pub blocked_tombstones: Vec<RepairAction>,
    /// Actions the sink could not apply, plus upgrade-shaped demotes
    /// refused before the sink was called.
    pub failed: Vec<RepairAction>,
    /// Re-extraction candidates, reported separately and never
    /// inserted by execution.
    pub reextract_candidates: Vec<ReextractCandidate>,
}

impl HealReport {
    /// Mutating ops applied by this run; equals `applied_ops.len()`
    /// for a report produced by [`execute_plan`].
    pub fn applied(&self) -> usize {
        self.demoted + self.quarantined + self.tombstoned
    }

    /// Actions accounted for in any bucket, candidates included.
    pub fn accounted(&self) -> usize {
        self.applied()
            + self.already_applied
            + self.blocked_tombstones.len()
            + self.failed.len()
            + self.reextract_candidates.len()
    }

    /// Whether every planned action is accounted for exactly once.
    pub fn reconciles(&self, plan: &HealPlan) -> bool {
        self.accounted() == plan.actions.len()
    }
}

/// Render one [`HealReport`] as deterministic plain text.
///
/// Every line is newline-terminated. The first line is the header
/// `heal applied=<n> skipped=<n> candidates=<n>`: `applied` is
/// [`HealReport::applied`], `skipped` is every action not applied this
/// run — `already_applied` plus `blocked_tombstones` and `failed` — so
/// the three counts partition [`HealReport::accounted`] together, and
/// `candidates` is the number of re-extraction candidates.
///
/// One line per applied op follows in execution (plan) order, as
/// `<kind> <target>`: the lower-case op kind (`demote`, `quarantine`,
/// `tombstone`, or `reextract`) and the target node of the edge it
/// acted on. Then one line per re-extraction candidate in report order,
/// as `candidate <id>` where `<id>` is the edge subject
/// `source->target:kind`. An empty report renders exactly the header
/// with three zeroes and no rows.
///
/// Pure: no I/O, no clock, and no mutation of the report.
pub fn render_heal_report(report: &HealReport) -> String {
    fn kind(action: &RepairAction) -> &'static str {
        match action {
            RepairAction::Demote { .. } => "demote",
            RepairAction::Quarantine { .. } => "quarantine",
            RepairAction::Reextract { .. } => "reextract",
            RepairAction::Tombstone { .. } => "tombstone",
        }
    }

    let skipped = report.already_applied + report.blocked_tombstones.len() + report.failed.len();
    let mut out = format!(
        "heal applied={} skipped={} candidates={}\n",
        report.applied(),
        skipped,
        report.reextract_candidates.len()
    );
    for action in &report.applied_ops {
        out.push_str(&format!("{} {}\n", kind(action), action.edge().target));
    }
    for candidate in &report.reextract_candidates {
        out.push_str(&format!(
            "candidate {}->{}:{}\n",
            candidate.edge.source, candidate.edge.target, candidate.edge.kind
        ));
    }
    out
}

/// Apply a plan to a sink, in plan order, and report what happened.
///
/// Only demote, quarantine, and tombstone ops reach the sink.
/// A `Reextract` action becomes a [`ReextractCandidate`] in the
/// report and is never inserted — the trait has no insert op, so
/// execution structurally cannot admit a re-derived edge; a caller
/// that actually re-extracts owns that separate ingest step, at the
/// candidate's capped stamp.
///
/// A sole-edge tombstone is a prune and is re-gated here against
/// `plan.policy`: under a prune-off policy it is recorded in
/// `blocked_tombstones` and the sink is not called. A tombstone for
/// a redundant duplicate copy is not a prune — the canonical row
/// survives — so it executes under either policy, matching the
/// planner. An upgrade-shaped demote (a target stamp above its
/// `from` stamp, only reachable via a hand-built action) is refused
/// the same way and lands in `failed`.
///
/// Re-applying the same plan to the same sink is idempotent when the
/// sink answers the `is_*` state queries: the second report counts
/// every applicable op as `already_applied` and calls no mutator.
/// Reextract candidates are re-reported on every run — they are
/// never applied, so there is nothing to deduplicate against.
pub fn execute_plan(plan: &HealPlan, sink: &dyn EdgeSink) -> HealReport {
    let mut report = HealReport::default();
    for action in &plan.actions {
        match action {
            RepairAction::Demote {
                edge,
                reason,
                from_tier,
                to_tier,
                from_resolution,
                to_resolution,
            } => {
                if *to_tier > *from_tier || *to_resolution > *from_resolution {
                    report.failed.push(action.clone());
                } else if sink.is_demoted(edge, *to_tier, *to_resolution) {
                    report.already_applied += 1;
                } else if sink.demote(
                    edge,
                    *reason,
                    *from_tier,
                    *to_tier,
                    *from_resolution,
                    *to_resolution,
                ) {
                    report.demoted += 1;
                    report.applied_ops.push(action.clone());
                } else {
                    report.failed.push(action.clone());
                }
            }
            RepairAction::Quarantine { edge, reason } => {
                if sink.is_quarantined(edge, *reason) {
                    report.already_applied += 1;
                } else if sink.quarantine(edge, *reason) {
                    report.quarantined += 1;
                    report.applied_ops.push(action.clone());
                } else {
                    report.failed.push(action.clone());
                }
            }
            RepairAction::Reextract {
                edge,
                reason,
                stamp,
            } => {
                report.reextract_candidates.push(ReextractCandidate {
                    edge: edge.clone(),
                    reason: *reason,
                    stamp: *stamp,
                });
            }
            RepairAction::Tombstone { edge, reason } => {
                let is_prune = *reason != SuspectReason::Duplicate;
                if is_prune && !plan.policy.prune_with_tombstone {
                    report.blocked_tombstones.push(action.clone());
                } else if sink.is_tombstoned(edge, *reason) {
                    report.already_applied += 1;
                } else if sink.tombstone(edge, *reason) {
                    report.tombstoned += 1;
                    report.applied_ops.push(action.clone());
                } else {
                    report.failed.push(action.clone());
                }
            }
        }
    }
    report
}

/// What one canonical edge needs, before receipt accounting.
enum Outcome {
    /// Verified clean, no action.
    Clean,
    /// No observation and stored clean; carried over unverified.
    CarriedOver,
    /// Re-proven against current bytes at a capped stamp; not suspect.
    VerifiedByReextract(RepairAction),
    /// Suspect after the sweep, with its action when the sweep changes
    /// anything; `None` means already healed and carried unchanged.
    Suspect(SuspectEdge, Option<RepairAction>),
}

/// Demote targets for a proof: the derived stamp capped at the
/// originals, optionally with the resolution stepped one further down.
/// Both results are at or below the originals by construction.
fn demote_targets(
    proof: &EdgeProof,
    derived: Option<&DerivedStamp>,
    step_resolution: bool,
) -> (HealPrecision, HealResolution) {
    let tier = derived.map_or(proof.tier, |d| d.tier.min(proof.tier));
    let resolution = derived.map_or(proof.resolution, |d| d.resolution.min(proof.resolution));
    let resolution = if step_resolution {
        resolution.step_down()
    } else {
        resolution
    };
    (tier, resolution)
}

/// Build a demote outcome for a suspect canonical edge. The action is
/// emitted only when it changes something — the stamps move, or the
/// taint escalates from clean — otherwise the edge is carried.
fn demote_outcome(
    stored: &StoredEdge,
    reason: SuspectReason,
    to_tier: HealPrecision,
    to_resolution: HealResolution,
) -> Outcome {
    let suspect = SuspectEdge {
        edge: stored.proof.identity.clone(),
        reason,
        taint: TaintState::Tainted,
    };
    let changed = stored.taint != TaintState::Tainted
        || to_tier != stored.proof.tier
        || to_resolution != stored.proof.resolution;
    if !changed {
        return Outcome::Suspect(suspect, None);
    }
    let action = RepairAction::demote(
        stored.proof.identity.clone(),
        reason,
        stored.proof.tier,
        to_tier,
        stored.proof.resolution,
        to_resolution,
    )
    .unwrap_or(RepairAction::Demote {
        edge: stored.proof.identity.clone(),
        reason,
        from_tier: stored.proof.tier,
        to_tier: stored.proof.tier,
        from_resolution: stored.proof.resolution,
        to_resolution: stored.proof.resolution,
    });
    Outcome::Suspect(suspect, Some(action))
}

/// Cap a derived stamp at a proof's stamps, falling back to the
/// proof's own stamps when no extractor ran.
fn capped_for(proof: &EdgeProof, derived: Option<&DerivedStamp>) -> CappedStamp {
    derived.map_or_else(
        || CappedStamp::same_as(proof.tier, proof.resolution),
        |d| CappedStamp::cap(proof.tier, proof.resolution, d),
    )
}

/// Classify one canonical edge against its observation, if any.
fn classify(
    stored: &StoredEdge,
    observation: Option<&EdgeObservation>,
    policy: HealPolicy,
) -> Outcome {
    let proof = &stored.proof;
    let Some(observation) = observation else {
        return match stored.taint {
            TaintState::Clean => Outcome::CarriedOver,
            taint => Outcome::Suspect(
                SuspectEdge {
                    edge: proof.identity.clone(),
                    reason: stored
                        .effective_reason()
                        .unwrap_or(SuspectReason::Unreproducible),
                    taint,
                },
                None,
            ),
        };
    };

    // C6: an unreadable source outranks every other check — nothing
    // else about the edge can be established this sweep.
    if !observation.readable {
        let suspect = SuspectEdge {
            edge: proof.identity.clone(),
            reason: SuspectReason::UnreadableSource,
            taint: TaintState::Quarantined,
        };
        let changed = stored.taint != TaintState::Quarantined
            || stored.effective_reason() != Some(SuspectReason::UnreadableSource);
        let action = changed.then(|| RepairAction::Quarantine {
            edge: proof.identity.clone(),
            reason: SuspectReason::UnreadableSource,
        });
        return Outcome::Suspect(suspect, action);
    }

    // C1: bytes moved under the proof. Re-extract; when a re-derivation
    // already ran it reproduced the edge at a capped stamp, otherwise
    // the edge stays suspect until extraction lands.
    if proof.contradicts(&observation.source_hash, &observation.target_hash) {
        let action = RepairAction::Reextract {
            edge: proof.identity.clone(),
            reason: SuspectReason::StaleLeaf,
            stamp: capped_for(proof, observation.derived.as_ref()),
        };
        return match observation.derived {
            Some(_) => Outcome::VerifiedByReextract(action),
            None => Outcome::Suspect(
                SuspectEdge {
                    edge: proof.identity.clone(),
                    reason: SuspectReason::StaleLeaf,
                    taint: TaintState::Tainted,
                },
                Some(action),
            ),
        };
    }

    // C2: the target declaration is gone. Demote, and tombstone only
    // when both scans also agree the edge itself is absent.
    if observation.target_declared == Some(false) {
        let reason = SuspectReason::MissingDefinition;
        if observation.dual_absent() && policy.prune_with_tombstone {
            return Outcome::Suspect(
                SuspectEdge {
                    edge: proof.identity.clone(),
                    reason,
                    taint: TaintState::Tainted,
                },
                Some(RepairAction::Tombstone {
                    edge: proof.identity.clone(),
                    reason,
                }),
            );
        }
        let (to_tier, to_resolution) = demote_targets(proof, observation.derived.as_ref(), true);
        return demote_outcome(stored, reason, to_tier, to_resolution);
    }

    // C3: at least one independent family cannot reproduce the edge.
    // One family alone may demote; tombstoning needs both absent.
    let any_absent =
        observation.parser_found == Some(false) || observation.token_found == Some(false);
    if any_absent {
        let reason = SuspectReason::Unreproducible;
        if observation.dual_absent() && policy.prune_with_tombstone {
            return Outcome::Suspect(
                SuspectEdge {
                    edge: proof.identity.clone(),
                    reason,
                    taint: TaintState::Tainted,
                },
                Some(RepairAction::Tombstone {
                    edge: proof.identity.clone(),
                    reason,
                }),
            );
        }
        let (to_tier, to_resolution) = demote_targets(proof, observation.derived.as_ref(), true);
        return demote_outcome(stored, reason, to_tier, to_resolution);
    }

    // C5: the scans reproduce the edge, but the stamp it carries
    // exceeds what re-derivation earned. Demote to the derived stamp,
    // capped — never the other way.
    if let Some(derived) = &observation.derived
        && (derived.tier < proof.tier || derived.resolution < proof.resolution)
    {
        let (to_tier, to_resolution) = demote_targets(proof, Some(derived), false);
        return demote_outcome(stored, SuspectReason::TierOverclaim, to_tier, to_resolution);
    }

    // Nothing contradicts the edge. A previously tainted edge is
    // re-proven by this observation and cleared at a capped stamp; a
    // clean edge simply stays clean.
    if stored.taint != TaintState::Clean {
        let reason = stored
            .effective_reason()
            .unwrap_or(SuspectReason::Unreproducible);
        return Outcome::VerifiedByReextract(RepairAction::Reextract {
            edge: proof.identity.clone(),
            reason,
            stamp: capped_for(proof, observation.derived.as_ref()),
        });
    }
    Outcome::Clean
}

/// Canonical-row preference among duplicates: stronger tier, then
/// stronger resolution, then later generation, then the
/// lexicographically smaller hashes and extractor key.
fn cmp_canonical(a: &StoredEdge, b: &StoredEdge) -> Ordering {
    a.proof
        .tier
        .cmp(&b.proof.tier)
        .then_with(|| a.proof.resolution.cmp(&b.proof.resolution))
        .then_with(|| a.proof.generation.cmp(&b.proof.generation))
        .then_with(|| b.proof.source_hash.cmp(&a.proof.source_hash))
        .then_with(|| b.proof.target_hash.cmp(&a.proof.target_hash))
        .then_with(|| b.proof.extractor_key.cmp(&a.proof.extractor_key))
}

/// Build the heal plan for one sweep over in-memory edge lists.
///
/// `stored` rows are grouped by edge identity: the strongest proof is
/// canonical and every redundant copy is tombstoned as a duplicate.
/// `observations` are matched by identity; duplicates resolve
/// deterministically to the first in sorted order, and observations
/// naming no stored edge are ignored. `declared_count`, when given, is
/// the caller's row count for the C7 coherence check against the rows
/// actually examined.
pub fn heal_plan(
    stored: &[StoredEdge],
    observations: &[EdgeObservation],
    declared_count: Option<usize>,
    policy: HealPolicy,
) -> HealPlan {
    let total = stored.len();
    let count_incoherent = declared_count.is_some_and(|declared| declared != total);

    let mut sorted_observations: Vec<&EdgeObservation> = observations.iter().collect();
    sorted_observations.sort();
    let mut observation_by: BTreeMap<&EdgeIdentity, &EdgeObservation> = BTreeMap::new();
    for observation in sorted_observations {
        observation_by
            .entry(&observation.identity)
            .or_insert(observation);
    }

    let mut groups: BTreeMap<&EdgeIdentity, Vec<usize>> = BTreeMap::new();
    for (index, row) in stored.iter().enumerate() {
        groups.entry(&row.proof.identity).or_default().push(index);
    }

    let mut suspects: Vec<SuspectEdge> = Vec::new();
    let mut actions: Vec<RepairAction> = Vec::new();
    let mut clean: Vec<EdgeIdentity> = Vec::new();
    let mut carried_over: Vec<EdgeIdentity> = Vec::new();
    let mut carried = 0usize;

    for (identity, indices) in &groups {
        let canonical = *indices
            .iter()
            .max_by(|&&a, &&b| cmp_canonical(&stored[a], &stored[b]))
            .expect("groups are never empty");

        // C4 pre-pass: every non-canonical copy is a redundant row.
        // Tombstoning it retires the copy, not the edge — the canonical
        // row survives — so no prune policy gates this.
        for _duplicate in indices.iter().filter(|&&i| i != canonical) {
            suspects.push(SuspectEdge {
                edge: (*identity).clone(),
                reason: SuspectReason::Duplicate,
                taint: TaintState::Tainted,
            });
            actions.push(RepairAction::Tombstone {
                edge: (*identity).clone(),
                reason: SuspectReason::Duplicate,
            });
        }

        let row = &stored[canonical];
        match classify(row, observation_by.get(identity).copied(), policy) {
            Outcome::Clean => clean.push((*identity).clone()),
            Outcome::CarriedOver => carried_over.push((*identity).clone()),
            Outcome::VerifiedByReextract(action) => actions.push(action),
            Outcome::Suspect(suspect, action) => {
                suspects.push(suspect);
                match action {
                    Some(action) => actions.push(action),
                    None => carried += 1,
                }
            }
        }
    }

    suspects.sort();
    actions.sort_by(|a, b| {
        a.edge()
            .cmp(b.edge())
            .then_with(|| a.reason().cmp(&b.reason()))
            .then_with(|| a.is_tombstone().cmp(&b.is_tombstone()))
    });
    clean.sort();
    carried_over.sort();

    let mut receipt = HealReceipt {
        total,
        clean: clean.len(),
        carried_over: carried_over.len(),
        carried,
        demoted: 0,
        quarantined: 0,
        reextracted: 0,
        tombstoned: 0,
    };
    for action in &actions {
        match action {
            RepairAction::Demote { .. } => receipt.demoted += 1,
            RepairAction::Quarantine { .. } => receipt.quarantined += 1,
            RepairAction::Reextract { .. } => receipt.reextracted += 1,
            RepairAction::Tombstone { .. } => receipt.tombstoned += 1,
        }
    }

    HealPlan {
        suspects,
        actions,
        clean,
        carried_over,
        count_incoherent,
        policy,
        receipt,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeSet;

    fn identity(source: &str, target: &str) -> EdgeIdentity {
        EdgeIdentity::new(source, target, "calls")
    }

    fn proof(
        source: &str,
        target: &str,
        tier: HealPrecision,
        resolution: HealResolution,
    ) -> EdgeProof {
        EdgeProof::new(identity(source, target), tier, resolution, 1)
            .with_hashes(format!("src-{source}"), format!("tgt-{target}"))
            .with_extractor_key("extractor-v1")
    }

    fn clean_observation(edge: &StoredEdge) -> EdgeObservation {
        EdgeObservation::new(edge.proof.identity.clone())
            .with_hashes(
                edge.proof.source_hash.as_str(),
                edge.proof.target_hash.as_str(),
            )
            .with_target_declared(true)
            .with_parser_found(true)
            .with_token_found(true)
    }

    fn derived(tier: HealPrecision, resolution: HealResolution) -> DerivedStamp {
        DerivedStamp::new(tier, resolution, "extractor-v1")
    }

    #[test]
    fn labels_codes_and_parses_are_stable() {
        assert_eq!(SuspectReason::ALL.len(), 7);
        let expected = [
            (SuspectReason::StaleLeaf, "C1", "stale-leaf"),
            (SuspectReason::MissingDefinition, "C2", "missing-definition"),
            (SuspectReason::Unreproducible, "C3", "unreproducible"),
            (SuspectReason::Duplicate, "C4", "duplicate"),
            (SuspectReason::TierOverclaim, "C5", "tier-overclaim"),
            (SuspectReason::UnreadableSource, "C6", "unreadable-source"),
            (SuspectReason::CountIncoherence, "C7", "count-incoherence"),
        ];
        for (reason, code, label) in expected {
            assert_eq!(reason.code(), code);
            assert_eq!(reason.label(), label);
        }
        for tier in HealPrecision::ALL {
            assert_eq!(HealPrecision::parse(tier.label()), Some(tier));
        }
        assert_eq!(
            HealPrecision::parse("tree_sitter"),
            Some(HealPrecision::TreeSitter)
        );
        assert_eq!(HealPrecision::parse("nonsense"), None);
        assert_eq!(HealPrecision::Lexical.step_down(), HealPrecision::Lexical);
        assert_eq!(HealPrecision::Scip.step_down(), HealPrecision::Lsp);
        for resolution in HealResolution::ALL {
            assert_eq!(HealResolution::parse(resolution.label()), Some(resolution));
        }
        assert_eq!(HealResolution::Resolved.step_down(), HealResolution::Likely);
        assert_eq!(
            HealResolution::Candidate.step_down(),
            HealResolution::Candidate
        );
        assert_eq!(TaintState::Clean.label(), "clean");
        assert_eq!(TaintState::Tainted.label(), "tainted");
        assert_eq!(TaintState::Quarantined.label(), "quarantined");
        assert_eq!(TaintState::parse(" tainted "), Some(TaintState::Tainted));
        assert!(TaintState::Quarantined.excludes_from_exact());
        assert!(!TaintState::Clean.excludes_from_exact());
        assert!(TaintState::Clean < TaintState::Tainted);
        assert!(TaintState::Tainted < TaintState::Quarantined);
    }

    #[test]
    fn blank_hash_never_matches_and_never_contradicts() {
        let recorded = proof("a", "b", HealPrecision::Lexical, HealResolution::Likely);
        assert!(!recorded.contradicts("src-a", "tgt-b"));
        assert!(recorded.contradicts("src-other", "tgt-b"));
        assert!(recorded.contradicts("src-a", "tgt-other"));
        assert!(!recorded.contradicts("", ""));
        assert!(recorded.contradicts("src-other", ""));
        let unrecorded = EdgeProof::new(
            identity("a", "b"),
            HealPrecision::Lexical,
            HealResolution::Likely,
            1,
        );
        assert!(!unrecorded.contradicts("anything", "something"));
    }

    #[test]
    fn capped_stamp_never_exceeds_the_original_for_any_pair() {
        for original_tier in HealPrecision::ALL {
            for original_resolution in HealResolution::ALL {
                for derived_tier in HealPrecision::ALL {
                    for derived_resolution in HealResolution::ALL {
                        let stamp = CappedStamp::cap(
                            original_tier,
                            original_resolution,
                            &derived(derived_tier, derived_resolution),
                        );
                        assert!(stamp.tier() <= original_tier);
                        assert!(stamp.resolution() <= original_resolution);
                        assert!(stamp.within(original_tier, original_resolution));
                        assert_eq!(stamp.tier(), derived_tier.min(original_tier));
                        assert_eq!(
                            stamp.resolution(),
                            derived_resolution.min(original_resolution)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn demote_constructor_rejects_any_upgrade() {
        let edge = identity("a", "b");
        assert!(
            RepairAction::demote(
                edge.clone(),
                SuspectReason::TierOverclaim,
                HealPrecision::Lexical,
                HealPrecision::TreeSitter,
                HealResolution::Likely,
                HealResolution::Likely,
            )
            .is_none()
        );
        assert!(
            RepairAction::demote(
                edge.clone(),
                SuspectReason::TierOverclaim,
                HealPrecision::Lexical,
                HealPrecision::Lexical,
                HealResolution::Likely,
                HealResolution::Resolved,
            )
            .is_none()
        );
        assert!(
            RepairAction::demote(
                edge.clone(),
                SuspectReason::TierOverclaim,
                HealPrecision::Lsp,
                HealPrecision::Lexical,
                HealResolution::Resolved,
                HealResolution::Resolved,
            )
            .is_some()
        );
        assert!(
            RepairAction::demote(
                edge,
                SuspectReason::TierOverclaim,
                HealPrecision::Lexical,
                HealPrecision::Lexical,
                HealResolution::Likely,
                HealResolution::Likely,
            )
            .is_some()
        );
    }

    #[test]
    fn stale_leaf_reproves_at_capped_stamp_never_above_original() {
        // Bytes moved; re-derivation claims the strongest stamp there
        // is. The healed edge may keep at most its original stamp.
        let row = StoredEdge::new(proof(
            "a",
            "b",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let observation = EdgeObservation::new(row.proof.identity.clone())
            .with_hashes("src-changed", "tgt-b")
            .with_derived(derived(HealPrecision::Scip, HealResolution::Resolved));
        let plan = heal_plan(&[row], &[observation], None, HealPolicy::default());
        assert!(plan.suspects.is_empty());
        assert_eq!(plan.receipt.reextracted, 1);
        assert!(plan.reconciles());
        let RepairAction::Reextract { stamp, reason, .. } = &plan.actions[0] else {
            panic!("expected reextract, got {:?}", plan.actions[0]);
        };
        assert_eq!(*reason, SuspectReason::StaleLeaf);
        assert_eq!(stamp.tier(), HealPrecision::Lexical);
        assert_eq!(stamp.resolution(), HealResolution::Likely);
    }

    #[test]
    fn stale_leaf_without_derivation_stays_suspect_pending_reextract() {
        let row = StoredEdge::new(proof(
            "a",
            "b",
            HealPrecision::TreeSitter,
            HealResolution::Resolved,
        ));
        let observation =
            EdgeObservation::new(row.proof.identity.clone()).with_hashes("src-changed", "tgt-b");
        let plan = heal_plan(&[row], &[observation], None, HealPolicy::default());
        assert_eq!(plan.suspect_count(), 1);
        assert_eq!(plan.suspects[0].reason, SuspectReason::StaleLeaf);
        assert_eq!(plan.suspects[0].taint, TaintState::Tainted);
        assert_eq!(plan.receipt.reextracted, 1);
        assert!(plan.reconciles());
    }

    #[test]
    fn missing_definition_demotes_and_never_prunes_by_default() {
        let row = StoredEdge::new(proof(
            "a",
            "b",
            HealPrecision::TreeSitter,
            HealResolution::Resolved,
        ));
        let observation = clean_observation(&row)
            .with_target_declared(false)
            .with_parser_found(false)
            .with_token_found(false);
        let plan = heal_plan(&[row], &[observation], None, HealPolicy::default());
        assert_eq!(plan.receipt.demoted, 1);
        assert_eq!(plan.receipt.tombstoned, 0);
        assert_eq!(plan.suspects[0].reason, SuspectReason::MissingDefinition);
        let RepairAction::Demote {
            to_tier,
            to_resolution,
            ..
        } = &plan.actions[0]
        else {
            panic!("expected demote, got {:?}", plan.actions[0]);
        };
        assert_eq!(*to_tier, HealPrecision::TreeSitter);
        assert_eq!(*to_resolution, HealResolution::Likely);
        assert!(plan.reconciles());
    }

    #[test]
    fn tombstone_requires_dual_absence_and_prune_policy() {
        let make = |parser: bool, token: bool| {
            let row = StoredEdge::new(proof(
                "a",
                "b",
                HealPrecision::TreeSitter,
                HealResolution::Resolved,
            ));
            let observation = clean_observation(&row)
                .with_parser_found(parser)
                .with_token_found(token);
            (row, observation)
        };

        // Both families absent + prune policy: tombstone.
        let (row, observation) = make(false, false);
        let plan = heal_plan(&[row], &[observation], None, HealPolicy::with_prune());
        assert_eq!(plan.receipt.tombstoned, 1);
        assert!(plan.actions[0].is_tombstone());
        assert!(plan.reconciles());

        // One family finds the edge + prune policy: demote only.
        let (row, observation) = make(false, true);
        let plan = heal_plan(&[row], &[observation], None, HealPolicy::with_prune());
        assert_eq!(plan.receipt.tombstoned, 0);
        assert_eq!(plan.receipt.demoted, 1);
        assert_eq!(plan.suspects[0].reason, SuspectReason::Unreproducible);
        assert!(plan.reconciles());

        // Both absent, policy off: demote only.
        let (row, observation) = make(false, false);
        let plan = heal_plan(&[row], &[observation], None, HealPolicy::detect_only());
        assert_eq!(plan.receipt.tombstoned, 0);
        assert_eq!(plan.receipt.demoted, 1);
        assert!(plan.reconciles());
    }

    #[test]
    fn tier_overclaim_demotes_to_the_derived_stamp() {
        let row = StoredEdge::new(proof(
            "a",
            "b",
            HealPrecision::Lsp,
            HealResolution::Resolved,
        ));
        let observation = clean_observation(&row)
            .with_derived(derived(HealPrecision::Lexical, HealResolution::Likely));
        let plan = heal_plan(&[row], &[observation], None, HealPolicy::default());
        assert_eq!(plan.suspects[0].reason, SuspectReason::TierOverclaim);
        let RepairAction::Demote {
            to_tier,
            to_resolution,
            ..
        } = &plan.actions[0]
        else {
            panic!("expected demote, got {:?}", plan.actions[0]);
        };
        assert_eq!(*to_tier, HealPrecision::Lexical);
        assert_eq!(*to_resolution, HealResolution::Likely);
        assert!(plan.reconciles());
    }

    #[test]
    fn unreadable_source_quarantines_then_carries_when_already_quarantined() {
        let row = StoredEdge::new(proof(
            "a",
            "b",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let observation = EdgeObservation::new(row.proof.identity.clone()).mark_unreadable();
        let plan = heal_plan(
            std::slice::from_ref(&row),
            std::slice::from_ref(&observation),
            None,
            HealPolicy::default(),
        );
        assert_eq!(plan.receipt.quarantined, 1);
        assert_eq!(plan.suspects[0].reason, SuspectReason::UnreadableSource);
        assert_eq!(plan.suspects[0].taint, TaintState::Quarantined);
        assert!(plan.reconciles());

        let stored = StoredEdge::quarantined(row.proof.clone(), SuspectReason::UnreadableSource);
        let plan = heal_plan(&[stored], &[observation], None, HealPolicy::default());
        assert_eq!(plan.receipt.quarantined, 0);
        assert_eq!(plan.receipt.carried, 1);
        assert!(plan.actions.is_empty());
        assert_eq!(plan.suspects[0].taint, TaintState::Quarantined);
        assert!(plan.reconciles());
        assert_eq!(plan.clean, Vec::<EdgeIdentity>::new());
    }

    #[test]
    fn duplicate_rows_collapse_to_the_strongest_proof_with_one_tombstone() {
        let weak = StoredEdge::new(
            EdgeProof::new(
                identity("a", "b"),
                HealPrecision::Lexical,
                HealResolution::Candidate,
                5,
            )
            .with_hashes("old-src", "old-tgt"),
        );
        let strong = StoredEdge::new(
            EdgeProof::new(
                identity("a", "b"),
                HealPrecision::TreeSitter,
                HealResolution::Likely,
                3,
            )
            .with_hashes("src-a", "tgt-b"),
        );
        let observation = clean_observation(&strong);
        let plan = heal_plan(&[weak, strong], &[observation], None, HealPolicy::default());
        assert_eq!(plan.clean, vec![identity("a", "b")]);
        assert_eq!(plan.receipt.tombstoned, 1);
        assert_eq!(plan.receipt.reextracted, 0);
        assert_eq!(plan.suspects.len(), 1);
        assert_eq!(plan.suspects[0].reason, SuspectReason::Duplicate);
        assert!(plan.actions.iter().all(|action| action.is_tombstone()));
        assert_eq!(plan.receipt.total, 2);
        assert!(plan.reconciles());
    }

    #[test]
    fn tainted_edge_reproven_by_observation_reextracts_clean() {
        let stored = StoredEdge::suspect(
            proof("a", "b", HealPrecision::Lexical, HealResolution::Likely),
            SuspectReason::Unreproducible,
        );
        let observation = clean_observation(&stored);
        let plan = heal_plan(&[stored], &[observation], None, HealPolicy::default());
        assert!(plan.suspects.is_empty());
        assert_eq!(plan.receipt.reextracted, 1);
        assert!(plan.reconciles());
    }

    #[test]
    fn tainted_edge_without_observation_carries_with_recorded_reason() {
        let stored = StoredEdge::suspect(
            proof("a", "b", HealPrecision::Lexical, HealResolution::Likely),
            SuspectReason::MissingDefinition,
        );
        let plan = heal_plan(&[stored], &[], None, HealPolicy::default());
        assert!(plan.actions.is_empty());
        assert_eq!(plan.receipt.carried, 1);
        assert_eq!(plan.suspects[0].reason, SuspectReason::MissingDefinition);
        assert_eq!(plan.suspects[0].taint, TaintState::Tainted);
        assert!(plan.reconciles());
    }

    #[test]
    fn clean_edge_without_observation_is_carried_over_not_proven() {
        let row = StoredEdge::new(proof(
            "a",
            "b",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let plan = heal_plan(&[row], &[], Some(1), HealPolicy::default());
        assert_eq!(plan.clean.len(), 0);
        assert_eq!(plan.carried_over, vec![identity("a", "b")]);
        assert_eq!(plan.receipt.carried_over, 1);
        assert!(!plan.count_incoherent);
        assert!(plan.reconciles());
    }

    #[test]
    fn declared_count_mismatch_flags_count_incoherence() {
        let row = StoredEdge::new(proof(
            "a",
            "b",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let observation = clean_observation(&row);
        let plan = heal_plan(
            std::slice::from_ref(&row),
            &[observation],
            Some(99),
            HealPolicy::default(),
        );
        assert!(plan.count_incoherent);
        assert!(plan.reconciles());
    }

    #[test]
    fn mixed_sweep_receipt_reconciles_and_plan_is_input_order_independent() {
        let clean_row = StoredEdge::new(proof(
            "clean",
            "x",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let stale_row = StoredEdge::new(proof(
            "stale",
            "x",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let ghost_row = StoredEdge::new(proof(
            "ghost",
            "x",
            HealPrecision::TreeSitter,
            HealResolution::Resolved,
        ));
        let unreadable_row = StoredEdge::new(proof(
            "unreadable",
            "x",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let unexamined_row = StoredEdge::new(proof(
            "unexamined",
            "x",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let duplicate_row = StoredEdge::new(proof(
            "clean",
            "x",
            HealPrecision::Lexical,
            HealResolution::Candidate,
        ));

        let mut stored = vec![
            clean_row.clone(),
            stale_row.clone(),
            ghost_row.clone(),
            unreadable_row.clone(),
            unexamined_row.clone(),
            duplicate_row,
        ];
        let mut observations = vec![
            clean_observation(&clean_row),
            EdgeObservation::new(stale_row.proof.identity.clone())
                .with_hashes("src-moved", "tgt-x"),
            clean_observation(&ghost_row).with_target_declared(false),
            EdgeObservation::new(unreadable_row.proof.identity.clone()).mark_unreadable(),
        ];

        let plan = heal_plan(&stored, &observations, Some(6), HealPolicy::default());
        assert!(plan.reconciles(), "{:?}", plan.receipt);
        assert_eq!(plan.receipt.total, 6);
        assert_eq!(plan.receipt.clean, 1);
        assert_eq!(plan.receipt.carried_over, 1);
        assert_eq!(plan.receipt.demoted, 1);
        assert_eq!(plan.receipt.quarantined, 1);
        assert_eq!(plan.receipt.reextracted, 1);
        assert_eq!(plan.receipt.tombstoned, 1);
        assert_eq!(plan.receipt.carried, 0);
        assert!(!plan.count_incoherent);

        stored.reverse();
        observations.reverse();
        let reversed = heal_plan(&stored, &observations, Some(6), HealPolicy::default());
        assert_eq!(plan, reversed);
    }

    #[test]
    fn duplicate_observations_resolve_deterministically() {
        let row = StoredEdge::new(proof(
            "a",
            "b",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let present = clean_observation(&row);
        let absent = clean_observation(&row)
            .with_parser_found(false)
            .with_token_found(false);
        let forward = heal_plan(
            std::slice::from_ref(&row),
            &[present.clone(), absent.clone()],
            None,
            HealPolicy::default(),
        );
        let backward = heal_plan(
            std::slice::from_ref(&row),
            &[absent, present],
            None,
            HealPolicy::default(),
        );
        assert_eq!(forward, backward);
        assert!(forward.reconciles());
    }

    #[test]
    fn empty_sweep_reconciles_at_zero() {
        let plan = heal_plan(&[], &[], Some(0), HealPolicy::default());
        assert_eq!(plan.receipt.total, 0);
        assert!(plan.reconciles());
        assert!(!plan.count_incoherent);
        assert!(plan.suspects.is_empty());
        assert!(plan.actions.is_empty());
    }

    /// In-memory `EdgeSink` seeded with the edges that exist.
    /// Mutators record state, refuse unknown edges, and count calls
    /// so tests can prove a re-run made no further mutations.
    #[derive(Default)]
    struct MemorySink {
        present: RefCell<BTreeSet<EdgeIdentity>>,
        demoted: RefCell<BTreeMap<EdgeIdentity, (HealPrecision, HealResolution, SuspectReason)>>,
        quarantined: RefCell<BTreeMap<EdgeIdentity, SuspectReason>>,
        tombstoned: RefCell<BTreeSet<(EdgeIdentity, SuspectReason)>>,
        calls: RefCell<Vec<&'static str>>,
    }

    impl MemorySink {
        fn seeded(edges: &[EdgeIdentity]) -> Self {
            Self {
                present: RefCell::new(edges.iter().cloned().collect()),
                ..Self::default()
            }
        }

        fn present_count(&self) -> usize {
            self.present.borrow().len()
        }

        fn call_count(&self) -> usize {
            self.calls.borrow().len()
        }
    }

    impl EdgeSink for MemorySink {
        fn demote(
            &self,
            edge: &EdgeIdentity,
            reason: SuspectReason,
            _from_tier: HealPrecision,
            to_tier: HealPrecision,
            _from_resolution: HealResolution,
            to_resolution: HealResolution,
        ) -> bool {
            self.calls.borrow_mut().push("demote");
            if !self.present.borrow().contains(edge) {
                return false;
            }
            self.demoted
                .borrow_mut()
                .insert(edge.clone(), (to_tier, to_resolution, reason));
            true
        }

        fn quarantine(&self, edge: &EdgeIdentity, reason: SuspectReason) -> bool {
            self.calls.borrow_mut().push("quarantine");
            if !self.present.borrow().contains(edge) {
                return false;
            }
            self.quarantined.borrow_mut().insert(edge.clone(), reason);
            true
        }

        fn tombstone(&self, edge: &EdgeIdentity, reason: SuspectReason) -> bool {
            self.calls.borrow_mut().push("tombstone");
            if !self.present.borrow().contains(edge) {
                return false;
            }
            self.tombstoned.borrow_mut().insert((edge.clone(), reason));
            true
        }

        fn is_demoted(
            &self,
            edge: &EdgeIdentity,
            to_tier: HealPrecision,
            to_resolution: HealResolution,
        ) -> bool {
            self.demoted
                .borrow()
                .get(edge)
                .is_some_and(|(tier, resolution, _)| {
                    *tier == to_tier && *resolution == to_resolution
                })
        }

        fn is_quarantined(&self, edge: &EdgeIdentity, reason: SuspectReason) -> bool {
            self.quarantined.borrow().get(edge) == Some(&reason)
        }

        fn is_tombstoned(&self, edge: &EdgeIdentity, reason: SuspectReason) -> bool {
            self.tombstoned.borrow().contains(&(edge.clone(), reason))
        }
    }

    #[test]
    fn execute_plan_applies_each_op_kind_and_counts_it() {
        let ghost = StoredEdge::new(proof(
            "ghost",
            "x",
            HealPrecision::TreeSitter,
            HealResolution::Resolved,
        ));
        let unreadable = StoredEdge::new(proof(
            "unreadable",
            "x",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let pruned = StoredEdge::new(proof(
            "pruned",
            "x",
            HealPrecision::TreeSitter,
            HealResolution::Resolved,
        ));
        let strong = StoredEdge::new(proof(
            "dup",
            "x",
            HealPrecision::TreeSitter,
            HealResolution::Likely,
        ));
        let weak_duplicate = StoredEdge::new(proof(
            "dup",
            "x",
            HealPrecision::Lexical,
            HealResolution::Candidate,
        ));
        let stored = vec![
            ghost.clone(),
            unreadable.clone(),
            pruned.clone(),
            strong.clone(),
            weak_duplicate,
        ];
        let observations = vec![
            clean_observation(&ghost).with_target_declared(false),
            EdgeObservation::new(unreadable.proof.identity.clone()).mark_unreadable(),
            clean_observation(&pruned)
                .with_parser_found(false)
                .with_token_found(false),
            clean_observation(&strong),
        ];
        let plan = heal_plan(&stored, &observations, None, HealPolicy::with_prune());
        let sink = MemorySink::seeded(&[
            ghost.proof.identity.clone(),
            unreadable.proof.identity.clone(),
            pruned.proof.identity.clone(),
            identity("dup", "x"),
        ]);
        let report = execute_plan(&plan, &sink);
        assert_eq!(report.demoted, 1);
        assert_eq!(report.quarantined, 1);
        assert_eq!(report.tombstoned, 2);
        assert_eq!(report.already_applied, 0);
        assert!(report.blocked_tombstones.is_empty());
        assert!(report.failed.is_empty());
        assert!(report.reextract_candidates.is_empty());
        assert!(report.reconciles(&plan), "{:?}", report);
        assert_eq!(
            sink.demoted.borrow().get(&identity("ghost", "x")),
            Some(&(
                HealPrecision::TreeSitter,
                HealResolution::Likely,
                SuspectReason::MissingDefinition,
            ))
        );
        assert_eq!(
            sink.quarantined.borrow().get(&identity("unreadable", "x")),
            Some(&SuspectReason::UnreadableSource)
        );
        assert!(
            sink.tombstoned
                .borrow()
                .contains(&(identity("pruned", "x"), SuspectReason::Unreproducible))
        );
        assert!(
            sink.tombstoned
                .borrow()
                .contains(&(identity("dup", "x"), SuspectReason::Duplicate))
        );
        assert_eq!(sink.call_count(), 4);
    }

    #[test]
    fn prune_off_policy_blocks_sole_tombstone_at_execution_not_duplicate_copy() {
        let pruned = StoredEdge::new(proof(
            "pruned",
            "x",
            HealPrecision::TreeSitter,
            HealResolution::Resolved,
        ));
        let strong = StoredEdge::new(proof(
            "dup",
            "x",
            HealPrecision::TreeSitter,
            HealResolution::Likely,
        ));
        let weak_duplicate = StoredEdge::new(proof(
            "dup",
            "x",
            HealPrecision::Lexical,
            HealResolution::Candidate,
        ));
        let observations = vec![
            clean_observation(&pruned)
                .with_parser_found(false)
                .with_token_found(false),
            clean_observation(&strong),
        ];
        let mut plan = heal_plan(
            &[pruned.clone(), strong, weak_duplicate],
            &observations,
            None,
            HealPolicy::with_prune(),
        );
        assert_eq!(plan.receipt.tombstoned, 2);
        // Policy revoked between planning and execution, as with a
        // stale or hand-built plan: the sole-edge prune is refused,
        // the duplicate copy still retires.
        plan.policy = HealPolicy::detect_only();
        let sink = MemorySink::seeded(&[pruned.proof.identity.clone(), identity("dup", "x")]);
        let report = execute_plan(&plan, &sink);
        assert_eq!(report.tombstoned, 1);
        assert_eq!(report.blocked_tombstones.len(), 1);
        assert!(report.blocked_tombstones[0].is_tombstone());
        assert_eq!(
            report.blocked_tombstones[0].edge(),
            &identity("pruned", "x")
        );
        assert!(report.reconciles(&plan), "{:?}", report);
        assert!(
            sink.tombstoned
                .borrow()
                .contains(&(identity("dup", "x"), SuspectReason::Duplicate))
        );
        assert!(
            !sink
                .tombstoned
                .borrow()
                .iter()
                .any(|(edge, _)| edge == &identity("pruned", "x"))
        );
    }

    #[test]
    fn reextract_candidates_are_reported_never_inserted() {
        let row = StoredEdge::new(proof(
            "a",
            "b",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let observation = EdgeObservation::new(row.proof.identity.clone())
            .with_hashes("src-changed", "tgt-b")
            .with_derived(derived(HealPrecision::Scip, HealResolution::Resolved));
        let plan = heal_plan(&[row], &[observation], None, HealPolicy::default());
        let sink = MemorySink::seeded(&[identity("a", "b")]);
        let report = execute_plan(&plan, &sink);
        assert_eq!(report.applied(), 0);
        assert_eq!(report.already_applied, 0);
        assert_eq!(report.reextract_candidates.len(), 1);
        let candidate = &report.reextract_candidates[0];
        assert_eq!(candidate.edge, identity("a", "b"));
        assert_eq!(candidate.reason, SuspectReason::StaleLeaf);
        assert_eq!(candidate.stamp.tier(), HealPrecision::Lexical);
        assert_eq!(candidate.stamp.resolution(), HealResolution::Likely);
        assert!(report.reconciles(&plan), "{:?}", report);
        // Nothing reached the sink: no mutator ran, no edge was
        // inserted, and the seeded edge set is unchanged.
        assert_eq!(sink.call_count(), 0);
        assert_eq!(sink.present_count(), 1);
        assert!(sink.demoted.borrow().is_empty());
        assert!(sink.quarantined.borrow().is_empty());
        assert!(sink.tombstoned.borrow().is_empty());

        // A second run re-reports the candidate and still inserts
        // nothing — candidates are never applied, so there is no
        // already-applied state to reconcile them against.
        let second = execute_plan(&plan, &sink);
        assert_eq!(second.reextract_candidates.len(), 1);
        assert_eq!(second.applied(), 0);
        assert_eq!(second.already_applied, 0);
        assert_eq!(sink.call_count(), 0);
        assert_eq!(sink.present_count(), 1);
    }

    #[test]
    fn execute_plan_second_run_is_all_already_applied() {
        let ghost = StoredEdge::new(proof(
            "ghost",
            "x",
            HealPrecision::TreeSitter,
            HealResolution::Resolved,
        ));
        let unreadable = StoredEdge::new(proof(
            "unreadable",
            "x",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let pruned = StoredEdge::new(proof(
            "pruned",
            "x",
            HealPrecision::TreeSitter,
            HealResolution::Resolved,
        ));
        let stored = vec![ghost.clone(), unreadable.clone(), pruned.clone()];
        let observations = vec![
            clean_observation(&ghost).with_target_declared(false),
            EdgeObservation::new(unreadable.proof.identity.clone()).mark_unreadable(),
            clean_observation(&pruned)
                .with_parser_found(false)
                .with_token_found(false),
        ];
        let plan = heal_plan(&stored, &observations, None, HealPolicy::with_prune());
        let sink = MemorySink::seeded(&[
            ghost.proof.identity.clone(),
            unreadable.proof.identity.clone(),
            pruned.proof.identity.clone(),
        ]);

        let first = execute_plan(&plan, &sink);
        assert_eq!(first.demoted, 1);
        assert_eq!(first.quarantined, 1);
        assert_eq!(first.tombstoned, 1);
        assert_eq!(first.already_applied, 0);
        assert!(first.reconciles(&plan), "{:?}", first);
        assert_eq!(sink.call_count(), 3);

        let second = execute_plan(&plan, &sink);
        assert_eq!(second.applied(), 0);
        assert_eq!(second.demoted, 0);
        assert_eq!(second.quarantined, 0);
        assert_eq!(second.tombstoned, 0);
        assert_eq!(second.already_applied, 3);
        assert!(second.blocked_tombstones.is_empty());
        assert!(second.failed.is_empty());
        assert!(second.reconciles(&plan), "{:?}", second);
        // No mutator ran on the second pass.
        assert_eq!(sink.call_count(), 3);
    }

    #[test]
    fn execute_plan_refuses_an_upgrade_shaped_demote() {
        // Hand-built past the `RepairAction::demote` constructor: the
        // executor still refuses to call the sink with a stamp above
        // the `from` stamps.
        let plan = HealPlan {
            suspects: Vec::new(),
            actions: vec![RepairAction::Demote {
                edge: identity("a", "b"),
                reason: SuspectReason::TierOverclaim,
                from_tier: HealPrecision::Lexical,
                to_tier: HealPrecision::Scip,
                from_resolution: HealResolution::Likely,
                to_resolution: HealResolution::Resolved,
            }],
            clean: Vec::new(),
            carried_over: Vec::new(),
            count_incoherent: false,
            policy: HealPolicy::default(),
            receipt: HealReceipt::default(),
        };
        let sink = MemorySink::seeded(&[identity("a", "b")]);
        let report = execute_plan(&plan, &sink);
        assert_eq!(report.demoted, 0);
        assert_eq!(report.failed.len(), 1);
        assert!(report.reconciles(&plan), "{:?}", report);
        assert_eq!(sink.call_count(), 0);
        assert!(sink.demoted.borrow().is_empty());
    }

    #[test]
    fn render_heal_report_empty_is_exact_zeros() {
        assert_eq!(
            render_heal_report(&HealReport::default()),
            "heal applied=0 skipped=0 candidates=0\n"
        );
    }

    #[test]
    fn render_heal_report_lists_applied_ops_in_plan_order() {
        let ghost = StoredEdge::new(proof(
            "ghost",
            "tgt-ghost",
            HealPrecision::TreeSitter,
            HealResolution::Resolved,
        ));
        let unreadable = StoredEdge::new(proof(
            "unreadable",
            "tgt-unreadable",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let pruned = StoredEdge::new(proof(
            "pruned",
            "tgt-pruned",
            HealPrecision::TreeSitter,
            HealResolution::Resolved,
        ));
        let strong = StoredEdge::new(proof(
            "dup",
            "tgt-dup",
            HealPrecision::TreeSitter,
            HealResolution::Likely,
        ));
        let weak_duplicate = StoredEdge::new(proof(
            "dup",
            "tgt-dup",
            HealPrecision::Lexical,
            HealResolution::Candidate,
        ));
        let stored = vec![
            ghost.clone(),
            unreadable.clone(),
            pruned.clone(),
            strong.clone(),
            weak_duplicate,
        ];
        let observations = vec![
            clean_observation(&ghost).with_target_declared(false),
            EdgeObservation::new(unreadable.proof.identity.clone()).mark_unreadable(),
            clean_observation(&pruned)
                .with_parser_found(false)
                .with_token_found(false),
            clean_observation(&strong),
        ];
        let plan = heal_plan(&stored, &observations, None, HealPolicy::with_prune());
        let sink = MemorySink::seeded(&[
            ghost.proof.identity.clone(),
            unreadable.proof.identity.clone(),
            pruned.proof.identity.clone(),
            identity("dup", "tgt-dup"),
        ]);
        let report = execute_plan(&plan, &sink);
        assert_eq!(report.applied_ops.len(), report.applied());
        assert_eq!(
            render_heal_report(&report),
            "heal applied=4 skipped=0 candidates=0\n\
             tombstone tgt-dup\n\
             demote tgt-ghost\n\
             tombstone tgt-pruned\n\
             quarantine tgt-unreadable\n"
        );
    }

    #[test]
    fn render_heal_report_lists_reextract_candidates() {
        let row = StoredEdge::new(proof(
            "a",
            "b",
            HealPrecision::Lexical,
            HealResolution::Likely,
        ));
        let observation = EdgeObservation::new(row.proof.identity.clone())
            .with_hashes("src-changed", "tgt-b")
            .with_derived(derived(HealPrecision::Scip, HealResolution::Resolved));
        let plan = heal_plan(&[row], &[observation], None, HealPolicy::default());
        let sink = MemorySink::seeded(&[identity("a", "b")]);
        let report = execute_plan(&plan, &sink);
        assert_eq!(
            render_heal_report(&report),
            "heal applied=0 skipped=0 candidates=1\ncandidate a->b:calls\n"
        );
    }

    #[test]
    fn render_heal_report_counts_skipped_actions() {
        let pruned = StoredEdge::new(proof(
            "pruned",
            "x",
            HealPrecision::TreeSitter,
            HealResolution::Resolved,
        ));
        let strong = StoredEdge::new(proof(
            "dup",
            "x",
            HealPrecision::TreeSitter,
            HealResolution::Likely,
        ));
        let weak_duplicate = StoredEdge::new(proof(
            "dup",
            "x",
            HealPrecision::Lexical,
            HealResolution::Candidate,
        ));
        let observations = vec![
            clean_observation(&pruned)
                .with_parser_found(false)
                .with_token_found(false),
            clean_observation(&strong),
        ];
        let mut plan = heal_plan(
            &[pruned.clone(), strong, weak_duplicate],
            &observations,
            None,
            HealPolicy::with_prune(),
        );
        plan.policy = HealPolicy::detect_only();
        let sink = MemorySink::seeded(&[pruned.proof.identity.clone(), identity("dup", "x")]);
        let report = execute_plan(&plan, &sink);
        // The duplicate copy applied; the sole-edge prune was blocked.
        assert_eq!(
            render_heal_report(&report),
            "heal applied=1 skipped=1 candidates=0\ntombstone x\n"
        );

        // A second run of an all-applied plan counts every op as
        // skipped (already applied) and renders no op rows.
        let ghost = StoredEdge::new(proof(
            "ghost",
            "x",
            HealPrecision::TreeSitter,
            HealResolution::Resolved,
        ));
        let stored = vec![ghost.clone()];
        let observations = vec![clean_observation(&ghost).with_target_declared(false)];
        let plan = heal_plan(&stored, &observations, None, HealPolicy::default());
        let sink = MemorySink::seeded(&[ghost.proof.identity.clone()]);
        assert_eq!(execute_plan(&plan, &sink).applied(), 1);
        let second = execute_plan(&plan, &sink);
        assert_eq!(
            render_heal_report(&second),
            "heal applied=0 skipped=1 candidates=0\n"
        );
    }
}
