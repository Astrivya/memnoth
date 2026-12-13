//! Breaking-change oracle: a pure core over surface snapshots.
//!
//! The inputs are plain structs this file owns: an exported surface per
//! revision (verbatim symbol strings paired with signature hashes) and
//! consumer snapshots (one cohort's recorded usages of those symbols, each
//! usage carrying a witness string such as `src/app.rs:88`). Nothing here
//! touches a store, a clock or the network, so the same inputs always
//! produce the same report and every list comes out sorted.
//!
//! Three things happen, in order. [`diff_surfaces`] classifies each symbol
//! identity as added, removed, changed or unchanged; an identity declared
//! more than once on either side is skipped with a reason rather than
//! guessed at. [`oracle_report`] then replays the breaking deltas
//! (removed and signature-changed) against every consumer snapshot and
//! issues one verdict per witnessed usage group: broken, warning, or
//! unknown. Finally the report counts both levels and predicts a version
//! bump from the worst delta present.
//!
//! [`gate_decision`] then applies a [`GatePolicy`] to a report: a broken
//! verdict — or a warning, when the policy's fail-on threshold is
//! `Warning` — fails the gate; an unknown fails it to the distinct
//! unknown outcome unless the policy allows unknowns; anything else
//! passes. [`exit_code_for`] maps the outcome to a process exit code:
//! pass 0, fail 2, unknown 5. A gate that could not verdict is a
//! different signal from a known break, and the codes keep them apart.
//! [`render_report_text`] then renders a report and a supplied outcome as
//! deterministic plain text: verdict counts, every broken, warning and
//! unknown row in report order, and a final gate line carrying the exit
//! code. [`worst_verdict`] is the policy-free summary of a report: broken
//! if any row is broken, else unknown if anything could not be verdicted,
//! else clear. [`render_gate_line`] renders that policy-free gate line on
//! its own, in the same form as the final line of the full text render.
//! [`verdict_counts`] counts the verdict rows by class straight from the
//! rows a report carries, independently of its precomputed counts.
//!
//! Two honesty rules are structural, not presentational:
//!
//! - Empty is not safe. A consumer cohort whose index is missing or whose
//!   package identity does not match yields `Unknown` verdicts, never an
//!   absence of rows, and a gate outcome of `Unknown`, not `Clear`.
//! - Accounting reconciles. `offered + skipped == total` over distinct
//!   symbol identities, by construction, on every report.
//!
//! A rename is not inferred: the old identity leaves as `removed` and the
//! new one arrives as `added`, no guessed match in between. Body-only
//! edits are likewise out of scope for this slice — a signature hash that
//! did not change reads as unchanged, so an empty diff predicts no bump.

use std::collections::{BTreeMap, BTreeSet};

/// Deterministic hash of a normalised signature string (FNV-1a, 64-bit).
///
/// Callers normalise a declaration signature (parameter names excluded,
/// parameter and return types included) however their indexer does and
/// store the result here; only equality of the hash is ever tested, so the
/// exact normalisation stays an indexer concern, per language.
pub fn hash_signature(normalised: &str) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for byte in normalised.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

/// One exported symbol in a surface snapshot.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ExportedSymbol {
    /// Verbatim symbol string: the join key across snapshots and against
    /// consumer usages. Stored raw, never re-derived from a display name.
    pub symbol: String,
    /// Declaration kind (`function`, `method`, `class`, ...), as reported
    /// by the indexer that produced the snapshot.
    pub kind: String,
    /// Hash of the normalised declaration signature; see [`hash_signature`].
    pub signature_hash: u64,
}

impl ExportedSymbol {
    /// One exported symbol from its parts.
    pub fn new(symbol: impl Into<String>, kind: impl Into<String>, signature_hash: u64) -> Self {
        Self {
            symbol: symbol.into(),
            kind: kind.into(),
            signature_hash,
        }
    }
}

/// The exported surface of one revision: every symbol a consumer may
/// legitimately name, with the hash of its signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedSurface {
    /// Caller-supplied revision label, carried into the report verbatim.
    pub revision: String,
    /// Monotonic snapshot generation, when the caller tracks one.
    pub generation: u64,
    /// Exported symbols, sorted by verbatim symbol string. Duplicates are
    /// kept, not dropped: a repeated identity is ambiguous, and the diff
    /// must be able to skip it with a reason instead of guessing.
    pub symbols: Vec<ExportedSymbol>,
}

impl ExportedSurface {
    /// Build a surface from parts, applying the canonical sort so input
    /// order cannot leak into a report.
    pub fn new(
        revision: impl Into<String>,
        generation: u64,
        mut symbols: Vec<ExportedSymbol>,
    ) -> Self {
        symbols.sort();
        Self {
            revision: revision.into(),
            generation,
            symbols,
        }
    }

    /// An empty surface: a revision that exported nothing.
    pub fn empty(revision: impl Into<String>) -> Self {
        Self::new(revision, 0, Vec::new())
    }

    /// Number of exported symbol rows, duplicates included.
    pub fn len(&self) -> usize {
        self.symbols.len()
    }

    /// Whether this surface exported nothing.
    pub fn is_empty(&self) -> bool {
        self.symbols.is_empty()
    }
}

/// One identity present on both sides whose signature hash or kind differs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedSymbol {
    /// The verbatim symbol string both sides share.
    pub symbol: String,
    /// The declaration as it stood in the base surface.
    pub before: ExportedSymbol,
    /// The declaration as it stands in the head surface.
    pub after: ExportedSymbol,
}

impl ChangedSymbol {
    /// Whether the signature hash itself moved (as opposed to only the
    /// recorded kind string).
    pub fn signature_changed(&self) -> bool {
        self.before.signature_hash != self.after.signature_hash
    }
}

/// Why an identity was not offered for classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// The verbatim symbol is declared more than once on one side, and
    /// nothing in the snapshot says which declaration the other side's
    /// row corresponds to.
    AmbiguousSymbol,
}

/// One identity counted in `total` but in no classification bucket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedSymbol {
    /// The ambiguous verbatim symbol string.
    pub symbol: String,
    /// Why it was skipped.
    pub reason: SkipReason,
    /// Declarations carrying this symbol in the base surface.
    pub base_count: usize,
    /// Declarations carrying this symbol in the head surface.
    pub head_count: usize,
}

/// The classification of two surfaces, identity by identity.
///
/// `added`, `removed`, `changed` and `unchanged` hold verbatim symbol
/// strings (or the rows behind them), each bucket sorted; `skipped`
/// holds the identities that could not be classified. Every distinct
/// identity in the union of both surfaces lands in exactly one bucket,
/// so `added + removed + changed + unchanged + skipped` is the total.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceDiff {
    /// Symbols only in the head surface, sorted.
    pub added: Vec<ExportedSymbol>,
    /// Symbols only in the base surface, sorted.
    pub removed: Vec<ExportedSymbol>,
    /// Symbols on both sides with a differing signature hash or kind.
    pub changed: Vec<ChangedSymbol>,
    /// Symbol strings identical on both sides, sorted.
    pub unchanged: Vec<String>,
    /// Identities declared more than once on a side, with their reason.
    pub skipped: Vec<SkippedSymbol>,
}

impl SurfaceDiff {
    /// Identities classified into exactly one bucket.
    pub fn offered(&self) -> usize {
        self.added.len() + self.removed.len() + self.changed.len() + self.unchanged.len()
    }

    /// Distinct identities in the union of both surfaces.
    /// Always `offered() + skipped.len()`.
    pub fn total(&self) -> usize {
        self.offered() + self.skipped.len()
    }

    /// The breaking deltas: removed symbols first, then signature-changed
    /// ones, each in sorted order.
    pub fn breaking(&self) -> Vec<BreakingDelta> {
        let removed: Vec<BreakingDelta> = self
            .removed
            .iter()
            .map(|symbol| BreakingDelta {
                symbol: symbol.symbol.clone(),
                kind: DeltaKind::Removed,
            })
            .collect();
        let changed: Vec<BreakingDelta> = self
            .changed
            .iter()
            .map(|entry| BreakingDelta {
                symbol: entry.symbol.clone(),
                kind: DeltaKind::Changed,
            })
            .collect();
        let mut breaking = removed;
        breaking.extend(changed);
        breaking
    }
}

/// How one symbol identity moved between two surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeltaKind {
    /// Present in the head surface only.
    Added,
    /// Present in the base surface only.
    Removed,
    /// Present on both sides; signature hash or kind differs.
    Changed,
}

impl DeltaKind {
    /// Stable lowercase label for reports.
    pub fn as_str(&self) -> &'static str {
        match self {
            DeltaKind::Added => "added",
            DeltaKind::Removed => "removed",
            DeltaKind::Changed => "signature-changed",
        }
    }
}

/// One breaking delta: a removed or signature-changed symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreakingDelta {
    /// The verbatim symbol string that broke.
    pub symbol: String,
    /// Whether it was removed or changed.
    pub kind: DeltaKind,
}

/// Group one surface's rows by verbatim symbol string.
fn group_by_symbol(symbols: &[ExportedSymbol]) -> BTreeMap<&str, Vec<&ExportedSymbol>> {
    let mut groups: BTreeMap<&str, Vec<&ExportedSymbol>> = BTreeMap::new();
    for symbol in symbols {
        groups
            .entry(symbol.symbol.as_str())
            .or_default()
            .push(symbol);
    }
    groups
}

/// Classify two surfaces identity by identity, joining on the verbatim
/// symbol string. Pure: sorted output, no I/O, no guessed matches.
pub fn diff_surfaces(base: &ExportedSurface, head: &ExportedSurface) -> SurfaceDiff {
    let base_groups = group_by_symbol(&base.symbols);
    let head_groups = group_by_symbol(&head.symbols);
    let identities: BTreeSet<&str> = base_groups
        .keys()
        .chain(head_groups.keys())
        .copied()
        .collect();

    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut changed = Vec::new();
    let mut unchanged = Vec::new();
    let mut skipped = Vec::new();

    for symbol in identities {
        let before: &[&ExportedSymbol] = base_groups.get(symbol).map_or(&[], Vec::as_slice);
        let after: &[&ExportedSymbol] = head_groups.get(symbol).map_or(&[], Vec::as_slice);

        if before.len() > 1 || after.len() > 1 {
            skipped.push(SkippedSymbol {
                symbol: symbol.to_string(),
                reason: SkipReason::AmbiguousSymbol,
                base_count: before.len(),
                head_count: after.len(),
            });
            continue;
        }

        match (before.first(), after.first()) {
            (Some(before_row), Some(after_row)) => {
                if before_row.signature_hash != after_row.signature_hash
                    || before_row.kind != after_row.kind
                {
                    changed.push(ChangedSymbol {
                        symbol: symbol.to_string(),
                        before: (*before_row).clone(),
                        after: (*after_row).clone(),
                    });
                } else {
                    unchanged.push(symbol.to_string());
                }
            }
            (Some(before_row), None) => removed.push((*before_row).clone()),
            (None, Some(after_row)) => added.push((*after_row).clone()),
            (None, None) => {}
        }
    }

    SurfaceDiff {
        added,
        removed,
        changed,
        unchanged,
        skipped,
    }
}

/// How a consumer's edge to a symbol was established.
///
/// Relevance (which deltas break which edge kinds) and confidence are
/// kept apart on purpose: the delta kind decides whether a usage breaks
/// or merely warns, the confidence decides whether that verdict may be
/// stated at full strength.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    /// The edge was resolved to this exact symbol.
    Exact,
    /// Name-level evidence only; never promoted to a certain break.
    Likely,
}

impl Confidence {
    /// Stable lowercase label for reports.
    pub fn as_str(&self) -> &'static str {
        match self {
            Confidence::Exact => "exact",
            Confidence::Likely => "likely",
        }
    }
}

/// The labelled relation a consumer usage has to its target symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EdgeKind {
    /// The consumer calls the target.
    Calls,
    /// The consumer mentions the target by name.
    References,
    /// The consumer uses the target as a type.
    TypeUses,
    /// The consumer implements or satisfies the target.
    Implements,
    /// The consumer imports the target's module or file.
    Imports,
    /// The consumer routes to the target as a handler.
    Routes,
    /// The consumer names the target in configuration.
    Config,
}

impl EdgeKind {
    /// Stable lowercase label for reports.
    pub fn as_str(&self) -> &'static str {
        match self {
            EdgeKind::Calls => "calls",
            EdgeKind::References => "references",
            EdgeKind::TypeUses => "type_uses",
            EdgeKind::Implements => "implements",
            EdgeKind::Imports => "imports",
            EdgeKind::Routes => "routes",
            EdgeKind::Config => "config",
        }
    }
}

/// Whether one breaking-delta kind breaks, warns on, or is silent for
/// one edge kind, at exact confidence. Likely-confidence usages are
/// downgraded one step by the caller.
///
/// | delta    | broken on                                    | warning on          |
/// |----------|----------------------------------------------|---------------------|
/// | removed  | calls, references, type_uses, implements,    | imports, config     |
/// |          | routes                                       |                     |
/// | changed  | calls, type_uses, implements                 | everything else     |
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relevance {
    Broken,
    Warning,
    Silent,
}

fn relevance(delta: DeltaKind, edge: EdgeKind) -> Relevance {
    match delta {
        DeltaKind::Removed => match edge {
            EdgeKind::Calls
            | EdgeKind::References
            | EdgeKind::TypeUses
            | EdgeKind::Implements
            | EdgeKind::Routes => Relevance::Broken,
            EdgeKind::Imports | EdgeKind::Config => Relevance::Warning,
        },
        DeltaKind::Changed => match edge {
            EdgeKind::Calls | EdgeKind::TypeUses | EdgeKind::Implements => Relevance::Broken,
            EdgeKind::References | EdgeKind::Imports | EdgeKind::Routes | EdgeKind::Config => {
                Relevance::Warning
            }
        },
        DeltaKind::Added => Relevance::Silent,
    }
}

/// Why a consumer cohort could not be verdicted at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownReason {
    /// The cohort has no usable index over its usages.
    MissingIndex,
    /// The cohort's index joins on a package identity that does not
    /// match the surface's, so its usages cannot be joined by symbol
    /// string.
    PackageMismatch,
}

impl UnknownReason {
    /// Stable snake_case label for reports.
    pub fn as_str(&self) -> &'static str {
        match self {
            UnknownReason::MissingIndex => "no-index",
            UnknownReason::PackageMismatch => "package-mismatch",
        }
    }
}

/// Whether a consumer cohort's usages may be joined against the surface
/// at all. Anything other than `Indexed` means every breaking delta is
/// `Unknown` for that cohort — never silently safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexStatus {
    /// Usages are joined by verbatim symbol string.
    Indexed,
    /// No usable index exists for this cohort.
    MissingIndex,
    /// An index exists but its package identity does not match.
    PackageMismatch,
}

impl IndexStatus {
    /// The unknown reason this status produces, or `None` when indexed.
    pub fn unknown_reason(&self) -> Option<UnknownReason> {
        match self {
            IndexStatus::Indexed => None,
            IndexStatus::MissingIndex => Some(UnknownReason::MissingIndex),
            IndexStatus::PackageMismatch => Some(UnknownReason::PackageMismatch),
        }
    }
}

/// One recorded use of a surface symbol by one consumer cohort.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ConsumerUsage {
    /// The using declaration, qualified name or cohort-local label.
    pub consumer: String,
    /// Verbatim symbol string of the used target.
    pub target_symbol: String,
    /// How the consumer relates to the target.
    pub edge_kind: EdgeKind,
    /// How certainly the edge was established.
    pub confidence: Confidence,
    /// Where the use was witnessed, e.g. `src/app.rs:88`. One usage, one
    /// witness; the verdict groups usages and collects every witness.
    pub witness: String,
}

impl ConsumerUsage {
    /// One recorded use from its parts.
    pub fn new(
        consumer: impl Into<String>,
        target_symbol: impl Into<String>,
        edge_kind: EdgeKind,
        confidence: Confidence,
        witness: impl Into<String>,
    ) -> Self {
        Self {
            consumer: consumer.into(),
            target_symbol: target_symbol.into(),
            edge_kind,
            confidence,
            witness: witness.into(),
        }
    }
}

/// One consumer cohort: a repository or package whose usages of the
/// surface are replayed against a diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerSnapshot {
    /// Cohort label carried into unknown verdicts verbatim.
    pub cohort: String,
    /// Whether this cohort's usages may be joined at all.
    pub status: IndexStatus,
    /// Recorded usages. Ignored unless `status` is `Indexed`: an
    /// unjoinable cohort contributes unknowns, not verdicts, whatever
    /// rows it happens to carry.
    pub usages: Vec<ConsumerUsage>,
}

impl ConsumerSnapshot {
    /// An indexed cohort with the given usages, canonically sorted.
    pub fn indexed(cohort: impl Into<String>, mut usages: Vec<ConsumerUsage>) -> Self {
        usages.sort();
        Self {
            cohort: cohort.into(),
            status: IndexStatus::Indexed,
            usages,
        }
    }

    /// A cohort with no usable index.
    pub fn missing_index(cohort: impl Into<String>) -> Self {
        Self {
            cohort: cohort.into(),
            status: IndexStatus::MissingIndex,
            usages: Vec::new(),
        }
    }

    /// A cohort whose package identity does not match the surface's.
    pub fn package_mismatch(cohort: impl Into<String>) -> Self {
        Self {
            cohort: cohort.into(),
            status: IndexStatus::PackageMismatch,
            usages: Vec::new(),
        }
    }
}

/// The verdict for one consumer cohort against one breaking delta.
///
/// Every variant carries its witness path: the sorted, deduplicated
/// witness strings of the usages behind the verdict. `Unknown` rows have
/// an empty path by construction — there is no witnessed usage, and
/// claiming one would be fabrication; the `reason` says what is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsumerVerdict {
    /// The delta breaks this usage group; witnesses attached.
    Broken {
        /// Sorted witness strings (`path:line` or equivalent).
        witness_path: Vec<String>,
    },
    /// The delta endangers this usage group but does not certainly break
    /// it (weak edge kind for the delta, or likely-only evidence).
    Warning {
        /// Sorted witness strings (`path:line` or equivalent).
        witness_path: Vec<String>,
    },
    /// No verdict is possible for this cohort against this delta.
    Unknown {
        /// Why not: missing index or package-identity mismatch.
        reason: UnknownReason,
        /// Always empty for unknowns in this slice.
        witness_path: Vec<String>,
    },
}

impl ConsumerVerdict {
    /// Stable lowercase label for reports.
    pub fn as_str(&self) -> &'static str {
        match self {
            ConsumerVerdict::Broken { .. } => "broken",
            ConsumerVerdict::Warning { .. } => "warning",
            ConsumerVerdict::Unknown { .. } => "unknown",
        }
    }

    /// The witness path behind this verdict (empty for unknowns).
    pub fn witness_path(&self) -> &[String] {
        match self {
            ConsumerVerdict::Broken { witness_path }
            | ConsumerVerdict::Warning { witness_path }
            | ConsumerVerdict::Unknown { witness_path, .. } => witness_path,
        }
    }

    /// Whether this verdict is an unknown.
    pub fn is_unknown(&self) -> bool {
        matches!(self, ConsumerVerdict::Unknown { .. })
    }
}

/// One verdict row: a consumer cohort, a breaking delta, and the outcome.
///
/// Indexed cohorts produce rows with `edge_kind` and `confidence` set,
/// one per (consumer, target, edge kind, confidence) group. Unindexed
/// cohorts produce one row per breaking delta with both set to `None`
/// and the cohort label in `consumer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerVerdictRow {
    /// Using declaration, or the cohort label for unknown rows.
    pub consumer: String,
    /// Verbatim symbol string that broke.
    pub target_symbol: String,
    /// Whether the symbol was removed or signature-changed.
    pub delta: DeltaKind,
    /// The usage relation, when the cohort was indexed.
    pub edge_kind: Option<EdgeKind>,
    /// The usage confidence, when the cohort was indexed.
    pub confidence: Option<Confidence>,
    /// The outcome, with its witness path.
    pub verdict: ConsumerVerdict,
}

/// The version bump a surface diff honestly predicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PredictedBump {
    /// No delta at all.
    None,
    /// Only behaviour behind an unchanged signature could justify this;
    /// this slice cannot tell body-only edits from no edit, so it never
    /// predicts `Patch`.
    Patch,
    /// Additive-only: new exported symbols, nothing removed or changed.
    Minor,
    /// Any removed or signature-changed exported symbol, witnessed or
    /// not: consumers outside this snapshot may exist, and removing
    /// exported surface is major by definition.
    Major,
}

impl PredictedBump {
    /// Stable lowercase label for reports.
    pub fn as_str(&self) -> &'static str {
        match self {
            PredictedBump::None => "none",
            PredictedBump::Patch => "patch",
            PredictedBump::Minor => "minor",
            PredictedBump::Major => "major",
        }
    }
}

/// Counts at both levels of a report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OracleCounts {
    /// Symbols only in the head surface.
    pub added: usize,
    /// Symbols only in the base surface.
    pub removed: usize,
    /// Symbols on both sides with a differing signature or kind.
    pub changed: usize,
    /// Symbols identical on both sides.
    pub unchanged: usize,
    /// Identities classified into exactly one bucket above.
    pub offered: usize,
    /// Identities skipped with a reason.
    pub skipped: usize,
    /// Distinct identities in the union of both surfaces.
    /// Always `offered + skipped`.
    pub total: usize,
    /// Verdict rows that are broken.
    pub broken: usize,
    /// Verdict rows that are warnings.
    pub warning: usize,
    /// Verdict rows that are unknown.
    pub unknown: usize,
}

impl OracleCounts {
    /// Whether the surface-level accounting reconciles.
    pub fn reconciles(&self) -> bool {
        self.offered + self.skipped == self.total
    }
}

/// What a gate may conclude from a report. [`OracleReport::gate_outcome`]
/// reports the raw fact; [`gate_decision`] applies a [`GatePolicy`] on
/// top. As exit codes: `Clear` is the pass (0), `Broken` the fail (2),
/// `Unknown` the could-not-verdict signal (5) — see [`exit_code_for`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateOutcome {
    /// No verdict at or above the policy's fail-on threshold and nothing
    /// unallowed-unknown: every breaking delta's consumers were actually
    /// traversed, or the policy accepted what could not be verdicted.
    Clear,
    /// At least one verdict at or above the policy's fail-on threshold:
    /// a broken verdict, or any warning under a `Warning` threshold.
    Broken,
    /// No threshold-breaching verdict, but something could not be
    /// verdicted: an unknown row, or a skipped ambiguous identity, and
    /// the policy does not allow unknowns. Never clear.
    Unknown,
}

impl GateOutcome {
    /// Stable lowercase label for reports.
    pub fn as_str(&self) -> &'static str {
        match self {
            GateOutcome::Clear => "clear",
            GateOutcome::Broken => "broken",
            GateOutcome::Unknown => "unknown",
        }
    }

    /// Severity rank: `Clear` 0, `Unknown` 1, `Broken` 2.
    ///
    /// Higher is worse, so outcomes can be ordered or maximised without
    /// re-deriving the precedence [`worst_verdict`] applies.
    pub fn severity_rank(&self) -> u8 {
        match self {
            GateOutcome::Clear => 0,
            GateOutcome::Unknown => 1,
            GateOutcome::Broken => 2,
        }
    }

    /// Whether this outcome is the pass.
    pub fn is_pass(&self) -> bool {
        matches!(self, GateOutcome::Clear)
    }

    /// Whether this outcome is the fail: a known break at or above the
    /// policy's threshold.
    pub fn is_fail(&self) -> bool {
        matches!(self, GateOutcome::Broken)
    }

    /// Whether this outcome is the could-not-verdict signal.
    pub fn is_unknown(&self) -> bool {
        matches!(self, GateOutcome::Unknown)
    }
}

/// The prediction report for one surface pair and consumer set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OracleReport {
    /// Base revision label, as supplied by the caller.
    pub from_revision: String,
    /// Head revision label, as supplied by the caller.
    pub to_revision: String,
    /// Base snapshot generation.
    pub from_generation: u64,
    /// Head snapshot generation.
    pub to_generation: u64,
    /// The surface classification behind every verdict.
    pub diff: SurfaceDiff,
    /// One row per witnessed usage group, plus one unknown row per
    /// (unindexed cohort, breaking delta) pair. Sorted by consumer,
    /// then target symbol, then edge kind and confidence.
    pub verdicts: Vec<ConsumerVerdictRow>,
    /// Worst delta present, as a version-bump prediction.
    pub predicted_bump: PredictedBump,
    /// Counts at surface and verdict level.
    pub counts: OracleCounts,
}

impl OracleReport {
    /// Whether any verdict row is broken.
    pub fn has_breaks(&self) -> bool {
        self.counts.broken > 0
    }

    /// Whether anything in scope could not be verdicted: an unknown
    /// verdict row, or a surface identity skipped as ambiguous.
    pub fn has_unknowns(&self) -> bool {
        self.counts.unknown > 0 || !self.diff.skipped.is_empty()
    }

    /// The gate conclusion. `Clear` requires every breaking delta's
    /// consumers actually traversed: no breaks, no unknowns, no skips.
    pub fn gate_outcome(&self) -> GateOutcome {
        if self.has_breaks() {
            GateOutcome::Broken
        } else if self.has_unknowns() {
            GateOutcome::Unknown
        } else {
            GateOutcome::Clear
        }
    }

    /// Whether the surface accounting reconciles
    /// (`offered + skipped == total`). True by construction; exposed so
    /// renderers can assert it instead of assuming it.
    pub fn reconciles(&self) -> bool {
        self.counts.reconciles()
    }
}

/// Group key for merging usages into one verdict row.
type UsageGroup = (String, String, EdgeKind, Confidence);

/// Replay the breaking deltas of `base` -> `head` against every consumer
/// snapshot, and predict the version bump.
///
/// Indexed cohorts: usages are grouped by (consumer, target symbol, edge
/// kind, confidence) and every witness in the group is collected, sorted
/// and deduplicated. A group targeting a removed or changed symbol
/// becomes a `Broken` or `Warning` row by the relevance table above,
/// with likely-confidence broken groups downgraded to `Warning`. Groups
/// targeting added, unchanged or unknown symbols produce no row — the
/// diff did not break them.
///
/// Unindexed cohorts (missing index, package mismatch): one `Unknown`
/// row per breaking delta, usages ignored entirely. With no breaking
/// deltas there is nothing to be unknown about, so an unindexed cohort
/// against an additive-only diff contributes no rows.
///
/// Pure: same inputs, same report, regardless of input ordering.
pub fn oracle_report(
    base: &ExportedSurface,
    head: &ExportedSurface,
    consumers: &[ConsumerSnapshot],
) -> OracleReport {
    let diff = diff_surfaces(base, head);
    let breaking: BTreeMap<String, DeltaKind> = diff
        .breaking()
        .into_iter()
        .map(|delta| (delta.symbol, delta.kind))
        .collect();

    let mut verdicts: Vec<ConsumerVerdictRow> = Vec::new();
    for cohort in consumers {
        match cohort.status.unknown_reason() {
            Some(reason) => {
                for delta in diff.breaking() {
                    verdicts.push(ConsumerVerdictRow {
                        consumer: cohort.cohort.clone(),
                        target_symbol: delta.symbol,
                        delta: delta.kind,
                        edge_kind: None,
                        confidence: None,
                        verdict: ConsumerVerdict::Unknown {
                            reason,
                            witness_path: Vec::new(),
                        },
                    });
                }
            }
            None => {
                let mut groups: BTreeMap<UsageGroup, BTreeSet<String>> = BTreeMap::new();
                for usage in &cohort.usages {
                    let key = (
                        usage.consumer.clone(),
                        usage.target_symbol.clone(),
                        usage.edge_kind,
                        usage.confidence,
                    );
                    groups.entry(key).or_default().insert(usage.witness.clone());
                }
                for ((consumer, target, edge_kind, confidence), witnesses) in groups {
                    let Some(delta_kind) = breaking.get(target.as_str()).copied() else {
                        continue;
                    };
                    let witness_path: Vec<String> = witnesses.into_iter().collect();
                    let verdict = match (relevance(delta_kind, edge_kind), confidence) {
                        (Relevance::Broken, Confidence::Exact) => {
                            ConsumerVerdict::Broken { witness_path }
                        }
                        (Relevance::Broken, Confidence::Likely) | (Relevance::Warning, _) => {
                            ConsumerVerdict::Warning { witness_path }
                        }
                        (Relevance::Silent, _) => continue,
                    };
                    verdicts.push(ConsumerVerdictRow {
                        consumer,
                        target_symbol: target,
                        delta: delta_kind,
                        edge_kind: Some(edge_kind),
                        confidence: Some(confidence),
                        verdict,
                    });
                }
            }
        }
    }
    verdicts.sort_by(|a, b| {
        a.consumer
            .cmp(&b.consumer)
            .then_with(|| a.target_symbol.cmp(&b.target_symbol))
            .then_with(|| a.edge_kind.cmp(&b.edge_kind))
            .then_with(|| a.confidence.cmp(&b.confidence))
            .then_with(|| a.delta.cmp(&b.delta))
    });

    let predicted_bump = if !diff.removed.is_empty() || !diff.changed.is_empty() {
        PredictedBump::Major
    } else if !diff.added.is_empty() {
        PredictedBump::Minor
    } else {
        PredictedBump::None
    };

    let counts = OracleCounts {
        added: diff.added.len(),
        removed: diff.removed.len(),
        changed: diff.changed.len(),
        unchanged: diff.unchanged.len(),
        offered: diff.offered(),
        skipped: diff.skipped.len(),
        total: diff.total(),
        broken: verdicts
            .iter()
            .filter(|row| matches!(row.verdict, ConsumerVerdict::Broken { .. }))
            .count(),
        warning: verdicts
            .iter()
            .filter(|row| matches!(row.verdict, ConsumerVerdict::Warning { .. }))
            .count(),
        unknown: verdicts
            .iter()
            .filter(|row| row.verdict.is_unknown())
            .count(),
    };

    OracleReport {
        from_revision: base.revision.clone(),
        to_revision: head.revision.clone(),
        from_generation: base.generation,
        to_generation: head.generation,
        diff,
        verdicts,
        predicted_bump,
        counts,
    }
}

/// Which verdict class trips the gate. Severities are ordered: a
/// `Warning` threshold fails on warnings and broken verdicts alike; a
/// `Broken` threshold fails only on broken verdicts, so a warnings-only
/// report passes under it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum GateFailOn {
    /// Only broken verdicts fail the gate. This is the default.
    #[default]
    Broken,
    /// Warnings fail the gate too, as do broken verdicts.
    Warning,
}

impl GateFailOn {
    /// Stable lowercase label for reports.
    pub fn as_str(&self) -> &'static str {
        match self {
            GateFailOn::Broken => "broken",
            GateFailOn::Warning => "warning",
        }
    }
}

/// The caller's gate policy: which verdicts fail, and whether unknowns
/// are tolerated.
///
/// The default is strict about unknowns and lenient about warnings:
/// fail only on broken verdicts, and let any unknown hold the gate at
/// the unknown outcome. Construct one directly with struct syntax, e.g.
/// `GatePolicy { fail_on: GateFailOn::Warning, ..GatePolicy::default() }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GatePolicy {
    /// The verdict class at or above which the gate fails.
    pub fail_on: GateFailOn,
    /// Whether unknown verdicts (and skipped ambiguous identities) may
    /// pass instead of holding the gate at the unknown outcome.
    pub allow_unknown: bool,
}

impl Default for GatePolicy {
    fn default() -> Self {
        Self {
            fail_on: GateFailOn::Broken,
            allow_unknown: false,
        }
    }
}

/// Apply `policy` to a report and conclude the gate outcome. Pure.
///
/// Precedence, strongest signal first:
///
/// 1. **Fail** (`Broken`): any broken verdict, plus any warning verdict
///    when `policy.fail_on` is `Warning`. A warnings-only report
///    therefore passes under the default `Broken` threshold and fails
///    under `Warning`.
/// 2. **Unknown**: no threshold-breaching verdict, but an unknown verdict
///    row — or a skipped ambiguous surface identity, the same rule
///    [`OracleReport::has_unknowns`] uses — is present and
///    `policy.allow_unknown` is false.
/// 3. **Pass** (`Clear`): everything else, including unknowns the policy
///    explicitly allows.
///
/// Unknowns never downgrade a fail: a known break outranks a cohort that
/// could not be verdicted, because the break is certain either way.
pub fn gate_decision(report: &OracleReport, policy: &GatePolicy) -> GateOutcome {
    let has_broken = report
        .verdicts
        .iter()
        .any(|row| matches!(row.verdict, ConsumerVerdict::Broken { .. }));
    let has_warning = report
        .verdicts
        .iter()
        .any(|row| matches!(row.verdict, ConsumerVerdict::Warning { .. }));
    let has_unknown = !report.diff.skipped.is_empty()
        || report.verdicts.iter().any(|row| row.verdict.is_unknown());

    let threshold_breached = has_broken || (policy.fail_on == GateFailOn::Warning && has_warning);
    if threshold_breached {
        return GateOutcome::Broken;
    }
    if has_unknown && !policy.allow_unknown {
        return GateOutcome::Unknown;
    }
    GateOutcome::Clear
}

/// The worst outcome present in a report, with no policy applied. Pure.
///
/// Precedence, matching [`gate_decision`] under its default policy:
///
/// 1. `Broken`: any broken verdict row.
/// 2. `Unknown`: no broken row, but an unknown verdict row — or a skipped
///    ambiguous surface identity (`report.diff.skipped` non-empty) — is
///    present.
/// 3. `Clear`: everything else, including a warnings-only report.
///
/// Rows are read directly, not via the precomputed counts, so a
/// hand-built report is judged by the verdicts it actually carries.
/// Unlike [`gate_decision`], no threshold or allowance can soften the
/// result: a warning never raises it, and an unknown never passes.
pub fn worst_verdict(report: &OracleReport) -> GateOutcome {
    let has_broken = report
        .verdicts
        .iter()
        .any(|row| matches!(row.verdict, ConsumerVerdict::Broken { .. }));
    if has_broken {
        return GateOutcome::Broken;
    }
    let has_unknown = !report.diff.skipped.is_empty()
        || report.verdicts.iter().any(|row| row.verdict.is_unknown());
    if has_unknown {
        return GateOutcome::Unknown;
    }
    GateOutcome::Clear
}

/// Verdict-row counts read directly from a report's rows.
///
/// Unlike the `broken`, `warning` and `unknown` fields of [`OracleCounts`],
/// which are precomputed when [`oracle_report`] builds a report, these are
/// derived purely from the verdict rows a report actually carries, so a
/// hand-built report is counted by its rows, not by its stored counts.
/// Every row lands in exactly one bucket: broken, warning, or unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VerdictCounts {
    /// Verdict rows that are broken.
    pub broken: usize,
    /// Verdict rows that are warnings.
    pub warning: usize,
    /// Verdict rows that are unknown.
    pub unknown: usize,
}

/// Count verdict rows by class, read directly from `report.verdicts`.
///
/// Pure: no I/O, no clock, and independent of the precomputed
/// [`OracleCounts`] carried by the report. Every row is counted in exactly
/// one bucket — broken, warning or unknown — so
/// `broken + warning + unknown == report.verdicts.len()`. Unknown rows are
/// counted in their own bucket, not silently skipped.
pub fn verdict_counts(report: &OracleReport) -> VerdictCounts {
    let mut counts = VerdictCounts::default();
    for row in &report.verdicts {
        match &row.verdict {
            ConsumerVerdict::Broken { .. } => counts.broken += 1,
            ConsumerVerdict::Warning { .. } => counts.warning += 1,
            ConsumerVerdict::Unknown { .. } => counts.unknown += 1,
        }
    }
    counts
}

/// The process exit code for a gate outcome: pass 0, fail 2, unknown 5.
///
/// Exit 5 is reserved for "could not verdict" so automation can tell a
/// known break (2) from missing or mismatched consumer evidence (5)
/// without parsing the report, and so an unverdictable gate is never
/// confused with a pass.
pub fn exit_code_for(outcome: GateOutcome) -> i32 {
    match outcome {
        GateOutcome::Clear => 0,
        GateOutcome::Broken => 2,
        GateOutcome::Unknown => 5,
    }
}

/// Render only the final gate line for a report, with no policy applied.
///
/// The line is `gate: <label> (exit <n>)`, where the label is
/// [`GateOutcome::as_str`] and the code is [`exit_code_for`] for
/// [`worst_verdict`], so each mapping has a single source. For a report
/// rendered with its worst verdict, this is exactly the final line of
/// [`render_report_text`]. Pure: no I/O, no clock.
pub fn render_gate_line(report: &OracleReport) -> String {
    let outcome = worst_verdict(report);
    format!(
        "gate: {} (exit {})",
        outcome.as_str(),
        exit_code_for(outcome)
    )
}

/// Render a report and a gate outcome as deterministic plain text.
///
/// Layout (no ANSI styling, no trailing newline):
///
/// ```text
/// oracle report: v1 -> v2 (generations 1 -> 2)
/// predicted bump: major
/// verdicts: broken=1 warning=0 unknown=0
/// surface: added=1 removed=1 changed=1 unchanged=1 offered=4 skipped=0 total=4
/// broken:
/// - lib::old (removed) consumer=app::main witness=src/main.rs:88
/// warning:
/// - (none)
/// unknown:
/// - (none)
/// gate: broken (exit 2)
/// ```
///
/// Ordering is input order preserved: rows are listed in the order they
/// appear in `report.verdicts`, never re-sorted by this renderer. Reports
/// built by [`oracle_report`] already carry verdicts in canonical sorted
/// order, so their rendering is fully deterministic; a hand-built report
/// renders in exactly the order its rows were supplied.
///
/// `outcome` is rendered as supplied — typically the result of
/// [`gate_decision`] — rather than recomputed from the report, and the
/// final line carries [`exit_code_for`] for that outcome. Empty sections
/// render as a single `- (none)` row. Pure: no I/O, no clock.
pub fn render_report_text(report: &OracleReport, outcome: GateOutcome) -> String {
    let counts = &report.counts;
    let mut lines: Vec<String> = vec![
        format!(
            "oracle report: {} -> {} (generations {} -> {})",
            report.from_revision, report.to_revision, report.from_generation, report.to_generation
        ),
        format!("predicted bump: {}", report.predicted_bump.as_str()),
        format!(
            "verdicts: broken={} warning={} unknown={}",
            counts.broken, counts.warning, counts.unknown
        ),
        format!(
            "surface: added={} removed={} changed={} unchanged={} offered={} skipped={} total={}",
            counts.added,
            counts.removed,
            counts.changed,
            counts.unchanged,
            counts.offered,
            counts.skipped,
            counts.total
        ),
    ];

    lines.push("broken:".to_string());
    let mut listed = false;
    for row in &report.verdicts {
        if matches!(row.verdict, ConsumerVerdict::Broken { .. }) {
            listed = true;
            let witnesses = row.verdict.witness_path();
            let witness = if witnesses.is_empty() {
                "-".to_string()
            } else {
                witnesses.join(", ")
            };
            lines.push(format!(
                "- {} ({}) consumer={} witness={}",
                row.target_symbol,
                row.delta.as_str(),
                row.consumer,
                witness
            ));
        }
    }
    if !listed {
        lines.push("- (none)".to_string());
    }

    lines.push("warning:".to_string());
    let mut listed = false;
    for row in &report.verdicts {
        if matches!(row.verdict, ConsumerVerdict::Warning { .. }) {
            listed = true;
            let witnesses = row.verdict.witness_path();
            let witness = if witnesses.is_empty() {
                "-".to_string()
            } else {
                witnesses.join(", ")
            };
            lines.push(format!(
                "- {} ({}) consumer={} witness={}",
                row.target_symbol,
                row.delta.as_str(),
                row.consumer,
                witness
            ));
        }
    }
    if !listed {
        lines.push("- (none)".to_string());
    }

    lines.push("unknown:".to_string());
    let mut listed = false;
    for row in &report.verdicts {
        if let ConsumerVerdict::Unknown { reason, .. } = &row.verdict {
            listed = true;
            lines.push(format!(
                "- {} ({}) consumer={} reason={}",
                row.target_symbol,
                row.delta.as_str(),
                row.consumer,
                reason.as_str()
            ));
        }
    }
    if !listed {
        lines.push("- (none)".to_string());
    }

    lines.push(format!(
        "gate: {} (exit {})",
        outcome.as_str(),
        exit_code_for(outcome)
    ));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sym(symbol: &str, kind: &str, hash: u64) -> ExportedSymbol {
        ExportedSymbol::new(symbol, kind, hash)
    }

    fn usage(
        consumer: &str,
        target: &str,
        edge: EdgeKind,
        confidence: Confidence,
        witness: &str,
    ) -> ConsumerUsage {
        ConsumerUsage::new(consumer, target, edge, confidence, witness)
    }

    /// Base surface: `old()` removed downstream, `render()` re-signed,
    /// `stable()` untouched. Head adds `extra()`.
    fn base() -> ExportedSurface {
        ExportedSurface::new(
            "v1",
            1,
            vec![
                sym("lib::stable", "function", 10),
                sym("lib::old", "function", 20),
                sym("lib::render", "function", 30),
            ],
        )
    }

    fn head() -> ExportedSurface {
        ExportedSurface::new(
            "v2",
            2,
            vec![
                sym("lib::extra", "function", 40),
                sym("lib::render", "function", 31),
                sym("lib::stable", "function", 10),
            ],
        )
    }

    /// A report with exactly one broken verdict: an exact call to the
    /// removed symbol.
    fn broken_report() -> OracleReport {
        let consumers = vec![ConsumerSnapshot::indexed(
            "app",
            vec![usage(
                "app::main",
                "lib::old",
                EdgeKind::Calls,
                Confidence::Exact,
                "src/main.rs:88",
            )],
        )];
        oracle_report(&base(), &head(), &consumers)
    }

    /// A report whose only verdict is a warning: an exact reference to
    /// the signature-changed symbol.
    fn warning_only_report() -> OracleReport {
        let consumers = vec![ConsumerSnapshot::indexed(
            "app",
            vec![usage(
                "app::view",
                "lib::render",
                EdgeKind::References,
                Confidence::Exact,
                "src/view.rs:7",
            )],
        )];
        oracle_report(&base(), &head(), &consumers)
    }

    /// A report whose only verdicts are unknown: a cohort with no index
    /// against two breaking deltas.
    fn unknown_report() -> OracleReport {
        let consumers = vec![ConsumerSnapshot::missing_index("cohort-c")];
        oracle_report(&base(), &head(), &consumers)
    }

    #[test]
    fn signature_hash_is_stable_and_discriminating() {
        assert_eq!(hash_signature(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(hash_signature("fn f(i32)"), hash_signature("fn f(i32)"));
        assert_ne!(hash_signature("fn f(i32)"), hash_signature("fn f(i64)"));
    }

    #[test]
    fn diff_classifies_added_removed_changed_and_unchanged_sorted() {
        let diff = diff_surfaces(&base(), &head());

        let added: Vec<&str> = diff.added.iter().map(|s| s.symbol.as_str()).collect();
        assert_eq!(added, ["lib::extra"]);
        let removed: Vec<&str> = diff.removed.iter().map(|s| s.symbol.as_str()).collect();
        assert_eq!(removed, ["lib::old"]);
        assert_eq!(diff.changed.len(), 1);
        assert_eq!(diff.changed[0].symbol, "lib::render");
        assert!(diff.changed[0].signature_changed());
        assert_eq!(diff.changed[0].before.signature_hash, 30);
        assert_eq!(diff.changed[0].after.signature_hash, 31);
        assert_eq!(diff.unchanged, ["lib::stable"]);
        assert!(diff.skipped.is_empty());
        assert_eq!(diff.offered(), 4);
        assert_eq!(diff.total(), 4);

        let breaking = diff.breaking();
        assert_eq!(breaking.len(), 2);
        assert_eq!(breaking[0].symbol, "lib::old");
        assert_eq!(breaking[0].kind, DeltaKind::Removed);
        assert_eq!(breaking[1].symbol, "lib::render");
        assert_eq!(breaking[1].kind, DeltaKind::Changed);
        assert_eq!(breaking[1].kind.as_str(), "signature-changed");
    }

    #[test]
    fn kind_only_change_counts_as_changed_not_unchanged() {
        let before = ExportedSurface::new("v1", 1, vec![sym("lib::f", "function", 7)]);
        let after = ExportedSurface::new("v2", 1, vec![sym("lib::f", "method", 7)]);
        let diff = diff_surfaces(&before, &after);
        assert_eq!(diff.changed.len(), 1);
        assert!(!diff.changed[0].signature_changed());
        assert!(diff.unchanged.is_empty());
    }

    #[test]
    fn duplicate_symbol_is_skipped_and_accounting_reconciles() {
        let before = ExportedSurface::new(
            "v1",
            1,
            vec![
                sym("lib::dup", "function", 1),
                sym("lib::dup", "function", 2),
                sym("lib::ok", "function", 3),
            ],
        );
        let after = ExportedSurface::new(
            "v2",
            1,
            vec![
                sym("lib::dup", "function", 1),
                sym("lib::ok", "function", 3),
            ],
        );

        let report = oracle_report(&before, &after, &[]);

        assert_eq!(report.diff.skipped.len(), 1);
        let skipped = &report.diff.skipped[0];
        assert_eq!(skipped.symbol, "lib::dup");
        assert_eq!(skipped.reason, SkipReason::AmbiguousSymbol);
        assert_eq!(skipped.base_count, 2);
        assert_eq!(skipped.head_count, 1);
        // The ambiguous identity is in no classification bucket.
        assert!(report.diff.added.is_empty());
        assert!(report.diff.removed.is_empty());
        assert!(report.diff.changed.is_empty());
        assert_eq!(report.diff.unchanged, ["lib::ok"]);
        assert_eq!(report.counts.offered, 1);
        assert_eq!(report.counts.skipped, 1);
        assert_eq!(report.counts.total, 2);
        assert!(report.reconciles());
        // A skip means something could not be verdicted: never clear.
        assert!(report.has_unknowns());
        assert_eq!(report.gate_outcome(), GateOutcome::Unknown);
    }

    #[test]
    fn removed_symbol_exact_call_breaks_with_merged_witness_path() {
        let consumers = vec![ConsumerSnapshot::indexed(
            "app",
            vec![
                usage(
                    "app::main",
                    "lib::old",
                    EdgeKind::Calls,
                    Confidence::Exact,
                    "src/main.rs:88",
                ),
                usage(
                    "app::main",
                    "lib::old",
                    EdgeKind::Calls,
                    Confidence::Exact,
                    "src/main.rs:41",
                ),
                // Duplicate witness collapses; the path stays sorted.
                usage(
                    "app::main",
                    "lib::old",
                    EdgeKind::Calls,
                    Confidence::Exact,
                    "src/main.rs:88",
                ),
                // Usages of untouched or not-yet-existing symbols: no row.
                usage(
                    "app::main",
                    "lib::stable",
                    EdgeKind::Calls,
                    Confidence::Exact,
                    "src/main.rs:9",
                ),
                usage(
                    "app::main",
                    "lib::extra",
                    EdgeKind::Calls,
                    Confidence::Exact,
                    "src/main.rs:12",
                ),
            ],
        )];

        let report = oracle_report(&base(), &head(), &consumers);

        assert_eq!(report.verdicts.len(), 1);
        let row = &report.verdicts[0];
        assert_eq!(row.consumer, "app::main");
        assert_eq!(row.target_symbol, "lib::old");
        assert_eq!(row.delta, DeltaKind::Removed);
        assert_eq!(row.edge_kind, Some(EdgeKind::Calls));
        assert_eq!(row.confidence, Some(Confidence::Exact));
        assert_eq!(row.verdict.as_str(), "broken");
        assert_eq!(
            row.verdict.witness_path(),
            ["src/main.rs:41", "src/main.rs:88"]
        );
        assert_eq!(report.counts.broken, 1);
        assert_eq!(report.counts.warning, 0);
        assert_eq!(report.counts.unknown, 0);
        assert_eq!(report.gate_outcome(), GateOutcome::Broken);
        assert_eq!(report.predicted_bump, PredictedBump::Major);
        assert!(report.reconciles());
    }

    #[test]
    fn changed_symbol_breaks_calls_but_only_warns_on_references() {
        let consumers = vec![ConsumerSnapshot::indexed(
            "app",
            vec![
                usage(
                    "app::view",
                    "lib::render",
                    EdgeKind::References,
                    Confidence::Exact,
                    "src/view.rs:7",
                ),
                usage(
                    "app::screen",
                    "lib::render",
                    EdgeKind::Calls,
                    Confidence::Exact,
                    "src/screen.rs:19",
                ),
            ],
        )];

        let report = oracle_report(&base(), &head(), &consumers);

        assert_eq!(report.verdicts.len(), 2);
        let broken = &report.verdicts[0];
        assert_eq!(broken.consumer, "app::screen");
        assert_eq!(broken.delta, DeltaKind::Changed);
        assert!(matches!(broken.verdict, ConsumerVerdict::Broken { .. }));
        let warning = &report.verdicts[1];
        assert_eq!(warning.consumer, "app::view");
        assert_eq!(warning.verdict.as_str(), "warning");
        assert_eq!(warning.verdict.witness_path(), ["src/view.rs:7"]);
        assert_eq!(report.counts.broken, 1);
        assert_eq!(report.counts.warning, 1);
    }

    #[test]
    fn likely_evidence_downgrades_a_break_to_a_warning() {
        let consumers = vec![ConsumerSnapshot::indexed(
            "app",
            vec![usage(
                "app::legacy",
                "lib::old",
                EdgeKind::Calls,
                Confidence::Likely,
                "src/legacy.rs:41",
            )],
        )];

        let report = oracle_report(&base(), &head(), &consumers);

        assert_eq!(report.verdicts.len(), 1);
        assert_eq!(report.verdicts[0].verdict.as_str(), "warning");
        assert_eq!(report.verdicts[0].confidence, Some(Confidence::Likely));
        assert_eq!(report.counts.broken, 0);
        // The surface delta alone still predicts major.
        assert_eq!(report.predicted_bump, PredictedBump::Major);
    }

    #[test]
    fn missing_index_is_unknown_per_breaking_delta_not_safe() {
        // Even carrying a usage row, an unindexed cohort must not produce
        // a broken verdict: its usages cannot be joined, so they are
        // ignored and every breaking delta reads unknown.
        let mut ghost = ConsumerSnapshot::missing_index("cohort-c");
        ghost.usages = vec![usage(
            "cohort-c::run",
            "lib::old",
            EdgeKind::Calls,
            Confidence::Exact,
            "elsewhere/run.rs:3",
        )];
        let consumers = vec![ghost];

        let report = oracle_report(&base(), &head(), &consumers);

        assert_eq!(report.verdicts.len(), 2);
        assert_eq!(report.counts.broken, 0);
        assert_eq!(report.counts.unknown, 2);
        for row in &report.verdicts {
            assert_eq!(row.consumer, "cohort-c");
            assert_eq!(row.edge_kind, None);
            assert_eq!(row.confidence, None);
            assert!(row.verdict.witness_path().is_empty());
            match &row.verdict {
                ConsumerVerdict::Unknown { reason, .. } => {
                    assert_eq!(*reason, UnknownReason::MissingIndex);
                    assert_eq!(reason.as_str(), "no-index");
                }
                other => panic!("expected unknown, got {other:?}"),
            }
        }
        let targets: Vec<&str> = report
            .verdicts
            .iter()
            .map(|row| row.target_symbol.as_str())
            .collect();
        assert_eq!(targets, ["lib::old", "lib::render"]);
        assert_eq!(report.gate_outcome(), GateOutcome::Unknown);
        assert!(!report.has_breaks());
    }

    #[test]
    fn package_mismatch_is_unknown_with_its_own_reason() {
        let consumers = vec![ConsumerSnapshot::package_mismatch("cohort-d")];
        let report = oracle_report(&base(), &head(), &consumers);

        assert_eq!(report.counts.unknown, 2);
        assert!(report.verdicts.iter().all(|row| matches!(
            &row.verdict,
            ConsumerVerdict::Unknown {
                reason: UnknownReason::PackageMismatch,
                ..
            }
        )));
        assert_eq!(report.gate_outcome(), GateOutcome::Unknown);
    }

    #[test]
    fn additive_only_predicts_minor_and_needs_no_verdicts() {
        let before = ExportedSurface::new("v1", 1, vec![sym("lib::stable", "function", 10)]);
        let after = ExportedSurface::new(
            "v2",
            1,
            vec![
                sym("lib::stable", "function", 10),
                sym("lib::extra", "function", 40),
            ],
        );
        // An unindexed cohort against an additive-only diff has nothing
        // breaking to be unknown about.
        let consumers = vec![
            ConsumerSnapshot::indexed(
                "app",
                vec![usage(
                    "app::main",
                    "lib::extra",
                    EdgeKind::Calls,
                    Confidence::Exact,
                    "src/main.rs:5",
                )],
            ),
            ConsumerSnapshot::missing_index("cohort-c"),
        ];

        let report = oracle_report(&before, &after, &consumers);

        assert!(report.verdicts.is_empty());
        assert_eq!(report.predicted_bump, PredictedBump::Minor);
        assert_eq!(report.predicted_bump.as_str(), "minor");
        assert_eq!(report.gate_outcome(), GateOutcome::Clear);
        assert!(report.reconciles());
        assert_eq!(report.from_revision, "v1");
        assert_eq!(report.to_revision, "v2");
        assert_eq!((report.from_generation, report.to_generation), (1, 1));
    }

    #[test]
    fn identical_surfaces_predict_no_bump_and_clear() {
        let report = oracle_report(&base(), &base(), &[]);

        assert_eq!(report.predicted_bump, PredictedBump::None);
        assert_eq!(report.counts.total, 3);
        assert_eq!(report.counts.offered, 3);
        assert_eq!(report.counts.skipped, 0);
        assert_eq!(report.gate_outcome(), GateOutcome::Clear);
        assert!(report.reconciles());
    }

    #[test]
    fn removed_without_consumers_still_predicts_major() {
        // Consumers outside this snapshot may exist; removing exported
        // surface is major whether or not this cohort list witnessed it.
        let report = oracle_report(&base(), &head(), &[]);

        assert!(report.verdicts.is_empty());
        assert_eq!(report.predicted_bump, PredictedBump::Major);
        assert_eq!(report.counts.removed, 1);
        assert_eq!(report.counts.changed, 1);
    }

    #[test]
    fn report_is_independent_of_input_ordering() {
        let consumers = |usages: Vec<ConsumerUsage>| vec![ConsumerSnapshot::indexed("app", usages)];
        let usages = vec![
            usage(
                "app::main",
                "lib::old",
                EdgeKind::Calls,
                Confidence::Exact,
                "src/main.rs:88",
            ),
            usage(
                "app::view",
                "lib::render",
                EdgeKind::References,
                Confidence::Exact,
                "src/view.rs:7",
            ),
        ];

        let first = oracle_report(&base(), &head(), &consumers(usages.clone()));
        let mut reversed = usages;
        reversed.reverse();
        let second = oracle_report(&base(), &head(), &consumers(reversed));

        assert_eq!(first, second);
    }

    #[test]
    fn gate_policy_default_fails_on_broken_and_disallows_unknown() {
        let policy = GatePolicy::default();

        assert_eq!(policy.fail_on, GateFailOn::Broken);
        assert_eq!(policy.fail_on.as_str(), "broken");
        assert_eq!(GateFailOn::Warning.as_str(), "warning");
        assert!(!policy.allow_unknown);
    }

    #[test]
    fn gate_decision_clean_report_passes_with_exit_0() {
        let report = oracle_report(&base(), &base(), &[]);

        let outcome = gate_decision(&report, &GatePolicy::default());

        assert_eq!(outcome, GateOutcome::Clear);
        assert!(outcome.is_pass());
        assert!(!outcome.is_fail());
        assert!(!outcome.is_unknown());
        assert_eq!(exit_code_for(outcome), 0);
    }

    #[test]
    fn gate_decision_broken_verdict_fails_with_exit_2() {
        let report = broken_report();
        assert_eq!(report.counts.broken, 1);

        for fail_on in [GateFailOn::Broken, GateFailOn::Warning] {
            let policy = GatePolicy {
                fail_on,
                ..GatePolicy::default()
            };
            let outcome = gate_decision(&report, &policy);

            assert_eq!(outcome, GateOutcome::Broken);
            assert!(outcome.is_fail());
            assert_eq!(exit_code_for(outcome), 2);
        }
    }

    #[test]
    fn gate_decision_warning_only_passes_by_default_and_fails_on_warning() {
        let report = warning_only_report();
        assert_eq!(report.counts.broken, 0);
        assert_eq!(report.counts.warning, 1);

        // Default threshold is Broken: warnings alone do not fail.
        let outcome = gate_decision(&report, &GatePolicy::default());
        assert_eq!(outcome, GateOutcome::Clear);
        assert_eq!(exit_code_for(outcome), 0);

        // A Warning threshold makes the same report fail.
        let policy = GatePolicy {
            fail_on: GateFailOn::Warning,
            ..GatePolicy::default()
        };
        let outcome = gate_decision(&report, &policy);
        assert_eq!(outcome, GateOutcome::Broken);
        assert_eq!(exit_code_for(outcome), 2);
    }

    #[test]
    fn gate_decision_unknown_is_exit_5_unless_policy_allows_it() {
        let report = unknown_report();
        assert_eq!(report.counts.unknown, 2);
        assert_eq!(report.counts.broken, 0);

        // Default policy: an unknown cohort is never a pass.
        let outcome = gate_decision(&report, &GatePolicy::default());
        assert_eq!(outcome, GateOutcome::Unknown);
        assert!(outcome.is_unknown());
        assert_eq!(exit_code_for(outcome), 5);

        // Allowing unknowns lets the same report pass.
        let policy = GatePolicy {
            allow_unknown: true,
            ..GatePolicy::default()
        };
        let outcome = gate_decision(&report, &policy);
        assert_eq!(outcome, GateOutcome::Clear);
        assert_eq!(exit_code_for(outcome), 0);
    }

    #[test]
    fn gate_decision_package_mismatch_unknown_respects_allow_unknown() {
        let consumers = vec![ConsumerSnapshot::package_mismatch("cohort-d")];
        let report = oracle_report(&base(), &head(), &consumers);
        assert_eq!(report.counts.unknown, 2);

        let outcome = gate_decision(&report, &GatePolicy::default());
        assert_eq!(outcome, GateOutcome::Unknown);
        assert_eq!(exit_code_for(outcome), 5);

        let policy = GatePolicy {
            allow_unknown: true,
            ..GatePolicy::default()
        };
        assert_eq!(gate_decision(&report, &policy), GateOutcome::Clear);
    }

    #[test]
    fn gate_decision_skipped_identity_is_unknown_unless_allowed() {
        let before = ExportedSurface::new(
            "v1",
            1,
            vec![
                sym("lib::dup", "function", 1),
                sym("lib::dup", "function", 2),
                sym("lib::ok", "function", 3),
            ],
        );
        let after = ExportedSurface::new(
            "v2",
            1,
            vec![
                sym("lib::dup", "function", 1),
                sym("lib::ok", "function", 3),
            ],
        );
        let report = oracle_report(&before, &after, &[]);
        assert_eq!(report.diff.skipped.len(), 1);
        assert_eq!(report.counts.unknown, 0);

        let outcome = gate_decision(&report, &GatePolicy::default());
        assert_eq!(outcome, GateOutcome::Unknown);
        assert_eq!(exit_code_for(outcome), 5);

        let policy = GatePolicy {
            allow_unknown: true,
            ..GatePolicy::default()
        };
        assert_eq!(gate_decision(&report, &policy), GateOutcome::Clear);
    }

    #[test]
    fn gate_decision_broken_outranks_unknown() {
        // A known break beside an unverdictable cohort is a fail, not an
        // unknown: the break is certain either way.
        let consumers = vec![
            ConsumerSnapshot::indexed(
                "app",
                vec![usage(
                    "app::main",
                    "lib::old",
                    EdgeKind::Calls,
                    Confidence::Exact,
                    "src/main.rs:88",
                )],
            ),
            ConsumerSnapshot::missing_index("cohort-c"),
        ];
        let report = oracle_report(&base(), &head(), &consumers);
        assert_eq!(report.counts.broken, 1);
        assert!(report.counts.unknown > 0);

        let outcome = gate_decision(&report, &GatePolicy::default());
        assert_eq!(outcome, GateOutcome::Broken);
        assert_eq!(exit_code_for(outcome), 2);
    }

    #[test]
    fn exit_code_for_maps_pass_fail_and_unknown() {
        assert_eq!(exit_code_for(GateOutcome::Clear), 0);
        assert_eq!(exit_code_for(GateOutcome::Broken), 2);
        assert_eq!(exit_code_for(GateOutcome::Unknown), 5);
        assert_eq!(GateOutcome::Clear.as_str(), "clear");
        assert_eq!(GateOutcome::Broken.as_str(), "broken");
        assert_eq!(GateOutcome::Unknown.as_str(), "unknown");
    }

    #[test]
    fn render_report_text_clean_report_is_exact_and_plain() {
        let report = oracle_report(&base(), &base(), &[]);
        let outcome = gate_decision(&report, &GatePolicy::default());

        let text = render_report_text(&report, outcome);

        assert_eq!(
            text,
            "oracle report: v1 -> v1 (generations 1 -> 1)\n\
             predicted bump: none\n\
             verdicts: broken=0 warning=0 unknown=0\n\
             surface: added=0 removed=0 changed=0 unchanged=3 offered=3 skipped=0 total=3\n\
             broken:\n\
             - (none)\n\
             warning:\n\
             - (none)\n\
             unknown:\n\
             - (none)\n\
             gate: clear (exit 0)"
        );
        assert!(!text.contains('\u{1b}'));
    }

    #[test]
    fn render_report_text_broken_row_lists_symbol_kind_and_exit_2() {
        let report = broken_report();
        let outcome = gate_decision(&report, &GatePolicy::default());
        assert_eq!(outcome, GateOutcome::Broken);

        let text = render_report_text(&report, outcome);

        assert!(
            text.contains("verdicts: broken=1 warning=0 unknown=0"),
            "{}",
            text
        );
        assert!(
            text.contains("- lib::old (removed) consumer=app::main witness=src/main.rs:88"),
            "{}",
            text
        );
        assert_eq!(text.lines().last(), Some("gate: broken (exit 2)"));
        assert!(!text.contains('\u{1b}'));
    }

    #[test]
    fn render_report_text_unknown_rows_end_with_exit_5() {
        let report = unknown_report();
        let outcome = gate_decision(&report, &GatePolicy::default());
        assert_eq!(outcome, GateOutcome::Unknown);

        let text = render_report_text(&report, outcome);

        assert!(
            text.contains("verdicts: broken=0 warning=0 unknown=2"),
            "{}",
            text
        );
        assert!(
            text.contains("- lib::old (removed) consumer=cohort-c reason=no-index"),
            "{}",
            text
        );
        assert!(
            text.contains("- lib::render (signature-changed) consumer=cohort-c reason=no-index"),
            "{}",
            text
        );
        assert_eq!(text.lines().last(), Some("gate: unknown (exit 5)"));
        assert!(!text.contains('\u{1b}'));
    }

    #[test]
    fn render_report_text_preserves_input_order_of_rows() {
        // Two broken rows; reversing the verdicts vector must reverse
        // their rendered order — the renderer never re-sorts.
        let consumers = vec![ConsumerSnapshot::indexed(
            "app",
            vec![
                usage(
                    "app::main",
                    "lib::old",
                    EdgeKind::Calls,
                    Confidence::Exact,
                    "src/main.rs:88",
                ),
                usage(
                    "app::screen",
                    "lib::render",
                    EdgeKind::Calls,
                    Confidence::Exact,
                    "src/screen.rs:19",
                ),
            ],
        )];
        let mut report = oracle_report(&base(), &head(), &consumers);
        assert_eq!(report.counts.broken, 2);
        report.verdicts.reverse();

        let text = render_report_text(&report, GateOutcome::Broken);

        let old_at = text.find("- lib::old (removed)").expect("broken old row");
        let render_at = text
            .find("- lib::render (signature-changed)")
            .expect("broken render row");
        assert!(render_at < old_at, "{}", text);
    }

    #[test]
    fn worst_verdict_empty_report_is_clear() {
        let report = oracle_report(&base(), &base(), &[]);
        assert!(report.verdicts.is_empty());
        assert!(report.diff.skipped.is_empty());

        assert_eq!(worst_verdict(&report), GateOutcome::Clear);
    }

    #[test]
    fn worst_verdict_warning_only_report_is_clear() {
        let report = warning_only_report();
        assert_eq!(report.counts.broken, 0);
        assert_eq!(report.counts.warning, 1);
        assert_eq!(report.counts.unknown, 0);

        // Policy-free: warnings alone never raise the worst verdict.
        assert_eq!(worst_verdict(&report), GateOutcome::Clear);
    }

    #[test]
    fn worst_verdict_broken_row_is_broken() {
        let report = broken_report();
        assert_eq!(report.counts.broken, 1);

        assert_eq!(worst_verdict(&report), GateOutcome::Broken);
    }

    #[test]
    fn worst_verdict_unknown_row_is_unknown() {
        let report = unknown_report();
        assert_eq!(report.counts.broken, 0);
        assert_eq!(report.counts.unknown, 2);

        assert_eq!(worst_verdict(&report), GateOutcome::Unknown);
    }

    #[test]
    fn worst_verdict_skipped_identity_is_unknown() {
        let before = ExportedSurface::new(
            "v1",
            1,
            vec![
                sym("lib::dup", "function", 1),
                sym("lib::dup", "function", 2),
                sym("lib::ok", "function", 3),
            ],
        );
        let after = ExportedSurface::new(
            "v2",
            1,
            vec![
                sym("lib::dup", "function", 1),
                sym("lib::ok", "function", 3),
            ],
        );
        let report = oracle_report(&before, &after, &[]);
        assert_eq!(report.diff.skipped.len(), 1);
        assert!(report.verdicts.is_empty());

        assert_eq!(worst_verdict(&report), GateOutcome::Unknown);
    }

    #[test]
    fn worst_verdict_broken_outranks_unknown() {
        let consumers = vec![
            ConsumerSnapshot::indexed(
                "app",
                vec![usage(
                    "app::main",
                    "lib::old",
                    EdgeKind::Calls,
                    Confidence::Exact,
                    "src/main.rs:88",
                )],
            ),
            ConsumerSnapshot::missing_index("cohort-c"),
        ];
        let report = oracle_report(&base(), &head(), &consumers);
        assert_eq!(report.counts.broken, 1);
        assert!(report.counts.unknown > 0);

        assert_eq!(worst_verdict(&report), GateOutcome::Broken);
    }

    #[test]
    fn severity_rank_orders_clear_unknown_broken() {
        assert_eq!(GateOutcome::Clear.severity_rank(), 0);
        assert_eq!(GateOutcome::Unknown.severity_rank(), 1);
        assert_eq!(GateOutcome::Broken.severity_rank(), 2);
        assert!(GateOutcome::Clear.severity_rank() < GateOutcome::Unknown.severity_rank());
        assert!(GateOutcome::Unknown.severity_rank() < GateOutcome::Broken.severity_rank());
    }

    #[test]
    fn render_gate_line_clear_is_exact_and_matches_final_render_line() {
        let report = oracle_report(&base(), &base(), &[]);
        assert_eq!(worst_verdict(&report), GateOutcome::Clear);

        let line = render_gate_line(&report);

        assert_eq!(line, "gate: clear (exit 0)");
        let text = render_report_text(&report, worst_verdict(&report));
        assert_eq!(text.lines().last(), Some(line.as_str()));
    }

    #[test]
    fn render_gate_line_broken_is_exact_and_matches_final_render_line() {
        let report = broken_report();
        assert_eq!(worst_verdict(&report), GateOutcome::Broken);

        let line = render_gate_line(&report);

        assert_eq!(line, "gate: broken (exit 2)");
        let text = render_report_text(&report, worst_verdict(&report));
        assert_eq!(text.lines().last(), Some(line.as_str()));
    }

    #[test]
    fn render_gate_line_unknown_is_exact_and_matches_final_render_line() {
        let report = unknown_report();
        assert_eq!(worst_verdict(&report), GateOutcome::Unknown);

        let line = render_gate_line(&report);

        assert_eq!(line, "gate: unknown (exit 5)");
        let text = render_report_text(&report, worst_verdict(&report));
        assert_eq!(text.lines().last(), Some(line.as_str()));
    }

    #[test]
    fn verdict_counts_counts_all_three_classes_from_rows() {
        let consumers = vec![
            ConsumerSnapshot::indexed(
                "app",
                vec![
                    usage(
                        "app::main",
                        "lib::old",
                        EdgeKind::Calls,
                        Confidence::Exact,
                        "src/main.rs:88",
                    ),
                    usage(
                        "app::view",
                        "lib::render",
                        EdgeKind::References,
                        Confidence::Exact,
                        "src/view.rs:7",
                    ),
                    usage(
                        "app::legacy",
                        "lib::old",
                        EdgeKind::Calls,
                        Confidence::Likely,
                        "src/legacy.rs:41",
                    ),
                ],
            ),
            ConsumerSnapshot::missing_index("cohort-c"),
        ];
        let report = oracle_report(&base(), &head(), &consumers);

        let counts = verdict_counts(&report);

        assert_eq!(counts.broken, 1);
        assert_eq!(counts.warning, 2);
        assert_eq!(counts.unknown, 2);
        assert_eq!(
            counts.broken + counts.warning + counts.unknown,
            report.verdicts.len()
        );
        // Read from rows, so it agrees with the precomputed counts on a
        // report built by oracle_report, and is stable across calls.
        assert_eq!(counts.broken, report.counts.broken);
        assert_eq!(counts.warning, report.counts.warning);
        assert_eq!(counts.unknown, report.counts.unknown);
        assert_eq!(verdict_counts(&report), counts);
    }

    #[test]
    fn verdict_counts_clean_report_counts_warning_only() {
        let report = warning_only_report();

        let counts = verdict_counts(&report);

        assert_eq!(counts.broken, 0);
        assert_eq!(counts.warning, 1);
        assert_eq!(counts.unknown, 0);
        assert_eq!(
            counts.broken + counts.warning + counts.unknown,
            report.verdicts.len()
        );
    }

    #[test]
    fn verdict_counts_empty_report_is_all_zero() {
        let report = oracle_report(&base(), &base(), &[]);
        assert!(report.verdicts.is_empty());

        let counts = verdict_counts(&report);

        assert_eq!(counts, VerdictCounts::default());
        assert_eq!(counts.broken, 0);
        assert_eq!(counts.warning, 0);
        assert_eq!(counts.unknown, 0);
    }
}
