//! Dependency-closed parcel planning over in-memory edges.
//!
//! A parcel plan names its root targets, walks every edge that can honestly
//! be taken, and records a reason for each file it includes. Edges are
//! supplied by callers (manifest scans, reference scans, seam resolvers);
//! this module is the closure itself: a deterministic, cycle-safe
//! breadth-first walk that refuses to guess at a boundary.
//!
//! Honesty rules, in walk order:
//!
//! * A name-only edge never expands. It is recorded as an open crossing.
//! * An ambiguous edge abstains: its candidates are listed, no edge is
//!   taken, and the crossing stays open.
//! * An external dependency is closed only as a declared stub: the
//!   crossing is closed, the implementation is not included.
//! * A denied or unresolved target stays open.
//! * A depth or file budget cut is partial: the crossing that was not
//!   taken is named with the budget that stopped it, never dropped.
//!
//! A manifest rewrite is recorded only for an edge that was taken or
//! closed as a stub. A rewrite behind an open or partial crossing is not
//! provable yet, so it is not emitted.
//!
//! The receipt accounts for every edge examined from an included file:
//! each one is either offered (taken, or classified as a crossing) or
//! skipped with a reason, so `offered + skipped == total` by
//! construction. Edges from files outside the closure are never examined
//! and never counted.
//!
//! Materialisation is a pure projection of a finished plan: one copy op
//! per included file in sorted path order, one manifest rewrite op per
//! rewritten manifest carrying only the rewrites the plan recorded
//! (taken or stubbed edges), and a single receipt write last.
//! Verification checks a supplied file set against the plan: every
//! taken file and every declared stub identity must be present, while
//! open and partial crossings require nothing, by design.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::Serialize;

/// How an input edge was produced, in the order evidence is preferred.
///
/// Field order is the sort order used to make the walk deterministic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeRule {
    /// A manifest dependency declaration.
    Manifest,
    /// A reference or import edge at the caller's precision tier.
    Reference,
    /// A type-singleton refinement: exactly one candidate.
    TypeSingleton,
    /// Contract identity: the same contract hash or operation on both ends.
    Contract,
    /// A declared producer/consumer pair, such as an environment contract.
    EnvContract,
    /// A human-declared seam. Never upgraded by this module.
    DeclaredSeam,
    /// A name match with no link evidence. Never expands.
    NameOnly,
}

/// What sits at the far end of an edge, as decided by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeTargetKind {
    /// A file inside the source tree. Taken subject to budget.
    File,
    /// Outside the parcel: closed only by declaring a stub.
    ExternalStub,
    /// Visible to the walk, not permitted into the parcel. Stays open.
    Denied,
    /// More than one candidate matches. Abstains; stays open.
    Ambiguous,
    /// No target could be established. Stays open.
    Unresolved,
}

/// One manifest line to rewrite when its edge is taken or stubbed.
///
/// Recorded verbatim from the caller's manifest evidence; this module
/// never invents a rewrite of its own.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ManifestRewrite {
    /// Manifest file, workspace-relative.
    pub file: String,
    /// 1-based line of the declaration being rewritten.
    pub line: usize,
    /// Declaration as found.
    pub from: String,
    /// Declaration as it should read inside the parcel.
    pub to: String,
}

/// One dependency edge between two node identities.
///
/// For [`EdgeTargetKind::File`] both ends are file identities. For the
/// other kinds `to` names the external, denied, ambiguous or unresolved
/// target the caller could not (or must not) include.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct DependencyEdge {
    /// Node the edge leaves.
    pub from: String,
    /// Node or external name the edge reaches.
    pub to: String,
    /// Evidence rule that produced the edge.
    pub rule: EdgeRule,
    /// What sits at the far end.
    pub target: EdgeTargetKind,
    /// File carrying the evidence.
    pub evidence_file: String,
    /// 1-based evidence line.
    pub evidence_line: usize,
    /// Candidates for an ambiguous edge, empty for every other kind.
    pub candidates: Vec<String>,
    /// Manifest rewrite to record if this edge is taken or stubbed.
    pub rewrite: Option<ManifestRewrite>,
}

impl DependencyEdge {
    /// An edge with no candidates and no rewrite.
    pub fn new(
        from: impl Into<String>,
        to: impl Into<String>,
        rule: EdgeRule,
        target: EdgeTargetKind,
        evidence_file: impl Into<String>,
        evidence_line: usize,
    ) -> Self {
        Self {
            from: from.into(),
            to: to.into(),
            rule,
            target,
            evidence_file: evidence_file.into(),
            evidence_line,
            candidates: Vec::new(),
            rewrite: None,
        }
    }

    /// This edge with its ambiguous candidates attached.
    pub fn with_candidates(mut self, candidates: Vec<String>) -> Self {
        self.candidates = candidates;
        self
    }

    /// This edge with the manifest rewrite it would justify.
    pub fn with_rewrite(mut self, rewrite: ManifestRewrite) -> Self {
        self.rewrite = Some(rewrite);
        self
    }
}

/// Why a file is inside the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosureReason {
    /// A root target named by the caller.
    Root,
    /// Reached through a manifest dependency.
    ManifestDependency,
    /// Reached through a reference or import edge.
    Reference,
    /// Reached through a type-singleton refinement.
    TypeSingleton,
    /// Reached through contract identity.
    ContractIdentity,
    /// Reached through a declared producer/consumer pair.
    EnvContract,
    /// Reached through a human-declared seam.
    DeclaredSeam,
}

impl From<EdgeRule> for ClosureReason {
    fn from(rule: EdgeRule) -> Self {
        // `NameOnly` never takes an edge, so it never reaches a file; the
        // mapping is kept total so the conversion cannot panic.
        match rule {
            EdgeRule::Manifest => ClosureReason::ManifestDependency,
            EdgeRule::Reference => ClosureReason::Reference,
            EdgeRule::TypeSingleton => ClosureReason::TypeSingleton,
            EdgeRule::Contract => ClosureReason::ContractIdentity,
            EdgeRule::EnvContract => ClosureReason::EnvContract,
            EdgeRule::DeclaredSeam => ClosureReason::DeclaredSeam,
            EdgeRule::NameOnly => ClosureReason::Reference,
        }
    }
}

/// One file in the closure, with the evidence that brought it in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClosureFileRef {
    /// File identity, as supplied by the caller.
    pub path: String,
    /// Why this file is included.
    pub reason: ClosureReason,
    /// File carrying the evidence, `None` for a root.
    pub evidence_file: Option<String>,
    /// 1-based evidence line, `None` for a root.
    pub evidence_line: Option<usize>,
    /// Breadth-first depth from the nearest root; roots are depth 0.
    pub depth: usize,
}

/// How far one boundary crossing got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CrossingClassification {
    /// Taken inside the closure, or closed as a declared stub.
    Closed,
    /// Not taken, and no budget explains the cut: denied, ambiguous,
    /// name-only, or unresolved.
    Open,
    /// Not taken because a stated budget stopped the walk.
    Partial,
}

/// Why a crossing carries its classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CrossingReason {
    /// Closed as a declared external stub; no implementation included.
    ExternalStub,
    /// The target is denied to this parcel.
    Denied,
    /// Several candidates match; the walk abstained.
    Ambiguous,
    /// A name match with no link evidence.
    NameOnly,
    /// No target could be established.
    Unresolved,
    /// The depth budget stopped expansion on this edge.
    DepthLimit,
    /// The file budget stopped expansion on this edge.
    FileBudget,
}

/// One edge the walk could not (or would not) take into the closure,
/// with its classification. Taken edges are not crossings; they appear
/// as [`ClosureFileRef`] rows instead.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct BoundaryCrossing {
    /// Included node the edge leaves.
    pub from: String,
    /// Target the walk stopped at.
    pub to: String,
    /// Evidence rule that produced the edge.
    pub rule: EdgeRule,
    /// How far this crossing got.
    pub classification: CrossingClassification,
    /// Why it carries that classification.
    pub reason: CrossingReason,
    /// File carrying the evidence.
    pub evidence_file: String,
    /// 1-based evidence line.
    pub evidence_line: usize,
    /// Ambiguous candidates, sorted; empty unless `reason` is ambiguous.
    pub candidates: Vec<String>,
}

/// Why an examined edge was not offered for classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// The identical edge was already examined from the same included
    /// file. Counted so duplicate input cannot inflate the totals.
    DuplicateEdge,
    /// An endpoint is empty. There is nothing to classify.
    InvalidEdge,
}

/// An examined edge counted in `skipped`, with its reason.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct SkippedEdge {
    /// Node the edge leaves, as supplied.
    pub from: String,
    /// Target, as supplied.
    pub to: String,
    /// Evidence rule, as supplied.
    pub rule: EdgeRule,
    /// File carrying the evidence, as supplied.
    pub evidence_file: String,
    /// 1-based evidence line, as supplied.
    pub evidence_line: usize,
    /// Why it was skipped.
    pub reason: SkipReason,
}

/// The counts every receipt carries beside its rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ParcelReceiptCounts {
    /// Distinct edges offered: taken edges plus classified crossings.
    pub offered: usize,
    /// Examined edges skipped with a reason.
    pub skipped: usize,
    /// Distinct identities examined. Always `offered + skipped`.
    pub total: usize,
    /// Classified crossings that are closed.
    pub crossings_closed: usize,
    /// Classified crossings that are open.
    pub crossings_open: usize,
    /// Classified crossings that are partial.
    pub crossings_partial: usize,
    /// Edges taken into the closure, including edges to a file already
    /// inside it (a cycle back edge is taken, not a crossing).
    pub edges_taken: usize,
    /// Files in the closure, roots included.
    pub files: usize,
    /// Manifest rewrites recorded.
    pub rewrites: usize,
}

/// The honesty receipt for one plan: the classification of every
/// crossing, the reason for every skip, and the accounting that proves
/// nothing examined went uncounted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParcelHonestyReceipt {
    /// Every boundary crossing, sorted by origin, target and evidence.
    /// Identical to the plan's `crossings` at the moment of planning.
    pub crossings: Vec<BoundaryCrossing>,
    /// Examined edges that were skipped, each with its reason.
    pub skipped: Vec<SkippedEdge>,
    /// Row counts and the offered/skipped accounting.
    pub counts: ParcelReceiptCounts,
}

impl ParcelHonestyReceipt {
    /// The aggregate verdict: open dominates partial dominates closed.
    /// A plan with no crossings is closed, vacuously.
    pub fn closure_status(&self) -> CrossingClassification {
        aggregate_status(self.crossings.iter().map(|c| c.classification))
    }

    /// Whether the accounting covers every examined edge.
    pub fn accounts_for_all(&self) -> bool {
        self.counts.offered + self.counts.skipped == self.counts.total
    }
}

/// The closure a caller asked for: roots expanded along taken edges,
/// crossings classified, rewrites recorded, receipt attached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParcelPlan {
    /// Root targets, sorted and deduplicated. Empty roots are dropped.
    pub root_targets: Vec<String>,
    /// Included files in breadth-first discovery order, each with its
    /// reason and evidence.
    pub files: Vec<ClosureFileRef>,
    /// Boundary crossings, sorted by origin, target and evidence.
    pub crossings: Vec<BoundaryCrossing>,
    /// Manifest rewrites justified by taken or stubbed edges, sorted
    /// and deduplicated.
    pub rewrites: Vec<ManifestRewrite>,
    /// Per-crossing classification and offered/skipped accounting.
    pub receipt: ParcelHonestyReceipt,
}

impl ParcelPlan {
    /// The aggregate verdict of the plan's crossings: open dominates
    /// partial dominates closed.
    pub fn closure_status(&self) -> CrossingClassification {
        self.receipt.closure_status()
    }

    /// Whether every crossing is closed.
    pub fn is_closed(&self) -> bool {
        self.closure_status() == CrossingClassification::Closed
    }
}

/// Walk budgets. `None` means unbounded on that axis.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ParcelOptions {
    /// Deepest file depth to include; roots are depth 0. An internal
    /// edge past this depth becomes a partial crossing. Edges to a file
    /// already inside the closure need no expansion and are unaffected.
    pub max_depth: Option<usize>,
    /// Most files to include, roots counted first. An internal edge to a
    /// new file past this cap becomes a partial crossing.
    pub max_files: Option<usize>,
}

/// Open dominates partial dominates closed, over however many crossings
/// the walk classified.
fn aggregate_status(
    classifications: impl Iterator<Item = CrossingClassification>,
) -> CrossingClassification {
    let mut status = CrossingClassification::Closed;
    for classification in classifications {
        match classification {
            CrossingClassification::Open => return CrossingClassification::Open,
            CrossingClassification::Partial => status = CrossingClassification::Partial,
            CrossingClassification::Closed => {}
        }
    }
    status
}

/// Compute the dependency closure from `roots` over `edges`.
///
/// Deterministic and cycle-safe: roots are sorted, each file's outgoing
/// edges are examined in sorted order, and a file already inside the
/// closure is never queued twice. Input order cannot change the plan.
pub fn plan_parcel(
    roots: &[String],
    edges: &[DependencyEdge],
    options: &ParcelOptions,
) -> ParcelPlan {
    let mut root_targets: Vec<String> = roots
        .iter()
        .filter(|root| !root.is_empty())
        .cloned()
        .collect();
    root_targets.sort();
    root_targets.dedup();

    let mut adjacency: BTreeMap<String, Vec<DependencyEdge>> = BTreeMap::new();
    for edge in edges {
        adjacency
            .entry(edge.from.clone())
            .or_default()
            .push(edge.clone());
    }
    for outgoing in adjacency.values_mut() {
        outgoing.sort();
    }

    let mut files: Vec<ClosureFileRef> = Vec::new();
    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    for root in &root_targets {
        if visited.insert(root.clone()) {
            files.push(ClosureFileRef {
                path: root.clone(),
                reason: ClosureReason::Root,
                evidence_file: None,
                evidence_line: None,
                depth: 0,
            });
            queue.push_back((root.clone(), 0));
        }
    }

    let mut crossings: Vec<BoundaryCrossing> = Vec::new();
    let mut skipped: Vec<SkippedEdge> = Vec::new();
    let mut rewrites: BTreeSet<ManifestRewrite> = BTreeSet::new();
    let mut seen_edges: BTreeSet<DependencyEdge> = BTreeSet::new();
    let mut edges_taken = 0usize;

    while let Some((from, depth)) = queue.pop_front() {
        let outgoing = adjacency.get(&from).cloned().unwrap_or_default();
        for edge in outgoing {
            if edge.from.is_empty() || edge.to.is_empty() {
                skipped.push(SkippedEdge {
                    from: edge.from.clone(),
                    to: edge.to.clone(),
                    rule: edge.rule,
                    evidence_file: edge.evidence_file.clone(),
                    evidence_line: edge.evidence_line,
                    reason: SkipReason::InvalidEdge,
                });
                continue;
            }
            if !seen_edges.insert(edge.clone()) {
                skipped.push(SkippedEdge {
                    from: edge.from.clone(),
                    to: edge.to.clone(),
                    rule: edge.rule,
                    evidence_file: edge.evidence_file.clone(),
                    evidence_line: edge.evidence_line,
                    reason: SkipReason::DuplicateEdge,
                });
                continue;
            }

            let mut recorded = |classification, reason, candidates| {
                crossings.push(BoundaryCrossing {
                    from: edge.from.clone(),
                    to: edge.to.clone(),
                    rule: edge.rule,
                    classification,
                    reason,
                    evidence_file: edge.evidence_file.clone(),
                    evidence_line: edge.evidence_line,
                    candidates,
                });
            };

            // Name-only evidence never expands, whatever the target kind:
            // a matching name is a candidate for a human, not an edge.
            if edge.rule == EdgeRule::NameOnly {
                recorded(
                    CrossingClassification::Open,
                    CrossingReason::NameOnly,
                    Vec::new(),
                );
                continue;
            }

            match edge.target {
                EdgeTargetKind::ExternalStub => {
                    recorded(
                        CrossingClassification::Closed,
                        CrossingReason::ExternalStub,
                        Vec::new(),
                    );
                    if let Some(rewrite) = &edge.rewrite {
                        rewrites.insert(rewrite.clone());
                    }
                }
                EdgeTargetKind::Denied => {
                    recorded(
                        CrossingClassification::Open,
                        CrossingReason::Denied,
                        Vec::new(),
                    );
                }
                EdgeTargetKind::Ambiguous => {
                    let mut candidates = edge.candidates.clone();
                    candidates.sort();
                    candidates.dedup();
                    recorded(
                        CrossingClassification::Open,
                        CrossingReason::Ambiguous,
                        candidates,
                    );
                }
                EdgeTargetKind::Unresolved => {
                    recorded(
                        CrossingClassification::Open,
                        CrossingReason::Unresolved,
                        Vec::new(),
                    );
                }
                EdgeTargetKind::File => {
                    // Already inside: the edge is satisfied without any
                    // expansion, so neither budget can cut it. This is
                    // also what makes cycles terminate as taken edges.
                    if visited.contains(&edge.to) {
                        edges_taken += 1;
                        if let Some(rewrite) = &edge.rewrite {
                            rewrites.insert(rewrite.clone());
                        }
                        continue;
                    }
                    if options.max_depth.is_some_and(|max| depth + 1 > max) {
                        recorded(
                            CrossingClassification::Partial,
                            CrossingReason::DepthLimit,
                            Vec::new(),
                        );
                        continue;
                    }
                    if options.max_files.is_some_and(|max| files.len() >= max) {
                        recorded(
                            CrossingClassification::Partial,
                            CrossingReason::FileBudget,
                            Vec::new(),
                        );
                        continue;
                    }
                    edges_taken += 1;
                    if let Some(rewrite) = &edge.rewrite {
                        rewrites.insert(rewrite.clone());
                    }
                    visited.insert(edge.to.clone());
                    files.push(ClosureFileRef {
                        path: edge.to.clone(),
                        reason: ClosureReason::from(edge.rule),
                        evidence_file: Some(edge.evidence_file.clone()),
                        evidence_line: Some(edge.evidence_line),
                        depth: depth + 1,
                    });
                    queue.push_back((edge.to.clone(), depth + 1));
                }
            }
        }
    }

    crossings.sort();
    skipped.sort();
    let rewrites: Vec<ManifestRewrite> = rewrites.into_iter().collect();

    let offered = edges_taken + crossings.len();
    let counts = ParcelReceiptCounts {
        offered,
        skipped: skipped.len(),
        total: offered + skipped.len(),
        crossings_closed: crossings
            .iter()
            .filter(|c| c.classification == CrossingClassification::Closed)
            .count(),
        crossings_open: crossings
            .iter()
            .filter(|c| c.classification == CrossingClassification::Open)
            .count(),
        crossings_partial: crossings
            .iter()
            .filter(|c| c.classification == CrossingClassification::Partial)
            .count(),
        edges_taken,
        files: files.len(),
        rewrites: rewrites.len(),
    };
    let receipt = ParcelHonestyReceipt {
        crossings: crossings.clone(),
        skipped,
        counts,
    };

    ParcelPlan {
        root_targets,
        files,
        crossings,
        rewrites,
        receipt,
    }
}

/// One declaration replacement inside a manifest rewrite op, as found
/// and as it should read inside the parcel.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ManifestEdit {
    /// Declaration as found.
    pub from: String,
    /// Declaration as it should read inside the parcel.
    pub to: String,
}

/// One step of turning a plan into parcel contents.
///
/// Variant order is the execution order: copy the included files, then
/// rewrite the manifests, then write the receipt last, so the receipt
/// describes a parcel that already holds the files it accounts for.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MaterialiseOp {
    /// Copy one included file into the parcel at the same path.
    CopyFile {
        /// Included file identity.
        from: String,
        /// Parcel-relative destination; the same path as `from`.
        to: String,
    },
    /// Apply every recorded rewrite for one manifest file.
    RewriteManifest {
        /// Manifest file, workspace-relative.
        path: String,
        /// Replacements for this manifest, sorted and deduplicated.
        edits: Vec<ManifestEdit>,
    },
    /// Write the plan's honesty receipt. Always emitted exactly once,
    /// as the final op, even for an empty plan.
    WriteReceipt,
}

/// Project a finished plan into the deterministic op list that
/// materialises it.
///
/// Pure and IO-free: the caller executes the ops. Copy ops cover the
/// plan's included files in sorted path order (discovery order does not
/// leak through), rewrite ops group `plan.rewrites` by manifest file in
/// sorted path order with sorted edits, and the receipt write is last.
/// Because the ops are built only from what the plan already recorded,
/// a rewrite behind an open or partial crossing can never appear here:
/// the plan never recorded it.
pub fn materialise_plan(plan: &ParcelPlan) -> Vec<MaterialiseOp> {
    let mut copy_paths: BTreeSet<&str> = BTreeSet::new();
    for file in &plan.files {
        if !file.path.is_empty() {
            copy_paths.insert(file.path.as_str());
        }
    }
    let mut ops: Vec<MaterialiseOp> = copy_paths
        .into_iter()
        .map(|path| MaterialiseOp::CopyFile {
            from: path.to_string(),
            to: path.to_string(),
        })
        .collect();

    let mut edits_by_path: BTreeMap<String, BTreeSet<ManifestEdit>> = BTreeMap::new();
    for rewrite in &plan.rewrites {
        edits_by_path
            .entry(rewrite.file.clone())
            .or_default()
            .insert(ManifestEdit {
                from: rewrite.from.clone(),
                to: rewrite.to.clone(),
            });
    }
    for (path, edits) in edits_by_path {
        ops.push(MaterialiseOp::RewriteManifest {
            path,
            edits: edits.into_iter().collect(),
        });
    }

    ops.push(MaterialiseOp::WriteReceipt);
    ops
}

/// Render materialisation ops as plain text, one line per copy, per
/// manifest edit, and per receipt write, in slice order.
///
/// Pure formatting: no re-ordering, grouping, or I/O, so the order
/// `materialise_plan` produced is the order rendered. A copy renders as
/// `copy <from> -> <to>`, each edit of a rewrite op as
/// `rewrite <manifest>: <from> -> <to>` (a rewrite op with no edits
/// renders nothing), and the receipt write as `write receipt`. Lines
/// are joined by `\n` with no trailing newline; empty input yields an
/// empty string.
pub fn render_materialise_ops(ops: &[MaterialiseOp]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for op in ops {
        match op {
            MaterialiseOp::CopyFile { from, to } => {
                lines.push(format!("copy {from} -> {to}"));
            }
            MaterialiseOp::RewriteManifest { path, edits } => {
                for edit in edits {
                    lines.push(format!("rewrite {path}: {} -> {}", edit.from, edit.to));
                }
            }
            MaterialiseOp::WriteReceipt => lines.push("write receipt".to_string()),
        }
    }
    lines.join("\n")
}

/// How a required file entered the closure, for a [`Missing`] report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingKind {
    /// A file taken into the closure; its contents must be present.
    Taken,
    /// A declared external stub identity; the stub must be present.
    /// The implementation behind the stub is not required.
    Stubbed,
}

/// One required file absent from a supplied file set.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Missing {
    /// The taken file or stub identity that is absent.
    pub path: String,
    /// Whether the absent file was taken or stubbed.
    pub kind: MissingKind,
}

/// Check a plan against the files actually present.
///
/// Required are the plan's taken files and its declared stub identities
/// (closed external-stub crossings). Open and partial crossings require
/// nothing: a denied, ambiguous, name-only, unresolved or budget-cut
/// target is absent from the parcel by design, not by accident, so it
/// is never reported missing. The result is sorted by path, with a taken
/// file winning over a stub identity of the same path.
pub fn verify_closure(plan: &ParcelPlan, present_files: &BTreeSet<String>) -> Vec<Missing> {
    let mut required: BTreeMap<String, MissingKind> = BTreeMap::new();
    for file in &plan.files {
        if !file.path.is_empty() {
            required
                .entry(file.path.clone())
                .or_insert(MissingKind::Taken);
        }
    }
    for crossing in &plan.crossings {
        if crossing.classification == CrossingClassification::Closed
            && crossing.reason == CrossingReason::ExternalStub
            && !crossing.to.is_empty()
        {
            required
                .entry(crossing.to.clone())
                .or_insert(MissingKind::Stubbed);
        }
    }
    required
        .into_iter()
        .filter(|(path, _)| !present_files.contains(path))
        .map(|(path, kind)| Missing { path, kind })
        .collect()
}

/// Render a closure verification report as plain text.
///
/// Pure formatting over [`verify_closure`]: the first line is
/// `closure ok=<bool>`, where `ok` is true exactly when nothing is missing.
/// Each missing entry then renders as `missing <kind> <path>` with the
/// snake_case kind name (`taken` or `stubbed`), in the sorted order
/// [`verify_closure`] returns. An empty missing set renders as the header
/// alone with `ok=true`. Lines are joined by `\n` with no trailing newline.
pub fn render_closure_report(plan: &ParcelPlan, present: &BTreeSet<String>) -> String {
    let missing = verify_closure(plan, present);
    let ok = missing.is_empty();
    let mut lines = Vec::with_capacity(missing.len() + 1);
    lines.push(format!("closure ok={ok}"));
    for missing_file in &missing {
        let kind = match missing_file.kind {
            MissingKind::Taken => "taken",
            MissingKind::Stubbed => "stubbed",
        };
        lines.push(format!("missing {kind} {}", missing_file.path));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(from: &str, to: &str, rule: EdgeRule, target: EdgeTargetKind) -> DependencyEdge {
        DependencyEdge::new(from, to, rule, target, format!("{from}.rs"), 1)
    }

    fn rw(line: usize, from: &str, to: &str) -> ManifestRewrite {
        ManifestRewrite {
            file: "Cargo.toml".into(),
            line,
            from: from.into(),
            to: to.into(),
        }
    }

    fn rwf(file: &str, line: usize, from: &str, to: &str) -> ManifestRewrite {
        ManifestRewrite {
            file: file.into(),
            line,
            from: from.into(),
            to: to.into(),
        }
    }

    fn edit(from: &str, to: &str) -> ManifestEdit {
        ManifestEdit {
            from: from.into(),
            to: to.into(),
        }
    }

    fn roots(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    /// The accounting invariant every plan must carry, checked whole.
    fn assert_accounted(plan: &ParcelPlan) {
        let counts = plan.receipt.counts;
        assert_eq!(counts.offered + counts.skipped, counts.total);
        assert!(plan.receipt.accounts_for_all());
        assert_eq!(
            counts.crossings_closed + counts.crossings_open + counts.crossings_partial,
            plan.crossings.len()
        );
        assert_eq!(counts.offered, counts.edges_taken + plan.crossings.len());
        assert_eq!(counts.files, plan.files.len());
        assert_eq!(counts.rewrites, plan.rewrites.len());
        assert_eq!(plan.receipt.crossings, plan.crossings);
        assert_eq!(counts.skipped, plan.receipt.skipped.len());
    }

    #[test]
    fn manifest_edge_taken_and_external_stub_closed_with_rewrites() {
        let edges = vec![
            e("auth", "core", EdgeRule::Manifest, EdgeTargetKind::File)
                .with_rewrite(rw(3, "../core", "core")),
            e(
                "core",
                "payments.Client",
                EdgeRule::Manifest,
                EdgeTargetKind::ExternalStub,
            )
            .with_rewrite(rw(5, "../payments", "stubs/payments")),
        ];

        let plan = plan_parcel(&roots(&["auth"]), &edges, &ParcelOptions::default());

        assert_eq!(plan.root_targets, ["auth"]);
        let paths: Vec<&str> = plan.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["auth", "core"]);
        assert_eq!(plan.files[0].reason, ClosureReason::Root);
        assert_eq!(plan.files[1].reason, ClosureReason::ManifestDependency);
        assert_eq!(plan.files[1].evidence_file.as_deref(), Some("auth.rs"));
        assert_eq!(plan.files[1].depth, 1);

        assert_eq!(plan.crossings.len(), 1);
        let crossing = &plan.crossings[0];
        assert_eq!(crossing.classification, CrossingClassification::Closed);
        assert_eq!(crossing.reason, CrossingReason::ExternalStub);
        assert_eq!(crossing.to, "payments.Client");

        // Both justified rewrites recorded, in sorted order.
        assert_eq!(plan.rewrites.len(), 2);
        assert_eq!(plan.rewrites[0].line, 3);
        assert_eq!(plan.rewrites[1].to, "stubs/payments");

        assert!(plan.is_closed());
        assert_eq!(plan.closure_status(), CrossingClassification::Closed);
        assert_accounted(&plan);
    }

    #[test]
    fn cycle_terminates_and_input_order_cannot_change_the_plan() {
        let edges = vec![
            e("a", "b", EdgeRule::Reference, EdgeTargetKind::File),
            e("b", "a", EdgeRule::Reference, EdgeTargetKind::File),
            e("b", "c", EdgeRule::Reference, EdgeTargetKind::File),
            e("c", "b", EdgeRule::Reference, EdgeTargetKind::File),
            e("c", "c", EdgeRule::Reference, EdgeTargetKind::File),
        ];
        let mut reversed = edges.clone();
        reversed.reverse();

        let first = plan_parcel(&roots(&["a"]), &edges, &ParcelOptions::default());
        let second = plan_parcel(&roots(&["a"]), &reversed, &ParcelOptions::default());

        assert_eq!(first, second);
        let paths: Vec<&str> = first.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a", "b", "c"]);
        // Back edges and the self-loop are taken inside the closure,
        // never crossings.
        assert!(first.crossings.is_empty());
        assert_eq!(first.receipt.counts.edges_taken, 5);
        assert!(first.is_closed());
        assert_accounted(&first);
    }

    #[test]
    fn ambiguous_and_name_only_edges_abstain_and_stay_open() {
        let edges = vec![
            e(
                "auth",
                "Client",
                EdgeRule::TypeSingleton,
                EdgeTargetKind::Ambiguous,
            )
            .with_candidates(roots(&["pay.Client", "auth.Client", "pay.Client"]))
            .with_rewrite(rw(9, "../pay", "pay")),
            e("auth", "Client", EdgeRule::NameOnly, EdgeTargetKind::File),
        ];

        let plan = plan_parcel(&roots(&["auth"]), &edges, &ParcelOptions::default());

        // Nothing was guessed into the closure.
        let paths: Vec<&str> = plan.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["auth"]);
        assert_eq!(plan.crossings.len(), 2);
        // Sorted by origin, target, then rule: `TypeSingleton` sorts
        // before `NameOnly` in evidence-preference order.
        let ambiguous = &plan.crossings[0];
        assert_eq!(ambiguous.classification, CrossingClassification::Open);
        assert_eq!(ambiguous.reason, CrossingReason::Ambiguous);
        assert_eq!(ambiguous.candidates, ["auth.Client", "pay.Client"]);
        let name_only = &plan.crossings[1];
        assert_eq!(name_only.reason, CrossingReason::NameOnly);
        assert!(name_only.candidates.is_empty());

        // The ambiguous edge's rewrite stays unrecorded: unprovable.
        assert!(plan.rewrites.is_empty());
        assert_eq!(plan.closure_status(), CrossingClassification::Open);
        assert!(!plan.is_closed());
        assert_accounted(&plan);
    }

    #[test]
    fn denied_and_unresolved_targets_stay_open_stub_stays_closed() {
        let edges = vec![
            e("api", "secrets", EdgeRule::Manifest, EdgeTargetKind::Denied),
            e(
                "api",
                "mystery",
                EdgeRule::Reference,
                EdgeTargetKind::Unresolved,
            ),
            e(
                "api",
                "ext.tool",
                EdgeRule::Manifest,
                EdgeTargetKind::ExternalStub,
            ),
        ];

        let plan = plan_parcel(&roots(&["api"]), &edges, &ParcelOptions::default());

        let by_target: Vec<(&str, CrossingClassification, CrossingReason)> = plan
            .crossings
            .iter()
            .map(|c| (c.to.as_str(), c.classification, c.reason))
            .collect();
        assert_eq!(
            by_target,
            [
                (
                    "ext.tool",
                    CrossingClassification::Closed,
                    CrossingReason::ExternalStub
                ),
                (
                    "mystery",
                    CrossingClassification::Open,
                    CrossingReason::Unresolved
                ),
                (
                    "secrets",
                    CrossingClassification::Open,
                    CrossingReason::Denied
                ),
            ]
        );
        assert_eq!(plan.closure_status(), CrossingClassification::Open);
        assert_accounted(&plan);
    }

    #[test]
    fn depth_budget_cuts_are_named_partial_not_open_or_closed() {
        let edges = vec![
            e("a", "b", EdgeRule::Reference, EdgeTargetKind::File),
            e("b", "c", EdgeRule::Reference, EdgeTargetKind::File).with_rewrite(rw(2, "../c", "c")),
            // Back edge to an included file: taken, not a crossing, even
            // though its target is past the depth budget (no expansion
            // is needed to satisfy it).
            e("b", "a", EdgeRule::Reference, EdgeTargetKind::File),
        ];
        let options = ParcelOptions {
            max_depth: Some(1),
            max_files: None,
        };

        let plan = plan_parcel(&roots(&["a"]), &edges, &options);

        let paths: Vec<&str> = plan.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a", "b"]);
        assert_eq!(plan.crossings.len(), 1);
        let crossing = &plan.crossings[0];
        assert_eq!(crossing.from, "b");
        assert_eq!(crossing.to, "c");
        assert_eq!(crossing.classification, CrossingClassification::Partial);
        assert_eq!(crossing.reason, CrossingReason::DepthLimit);
        // The cut edge justifies no rewrite yet.
        assert!(plan.rewrites.is_empty());
        assert_eq!(plan.closure_status(), CrossingClassification::Partial);
        assert_accounted(&plan);
    }

    #[test]
    fn file_budget_cuts_are_named_partial() {
        let edges = vec![
            e("a", "b", EdgeRule::Reference, EdgeTargetKind::File),
            e("a", "c", EdgeRule::Reference, EdgeTargetKind::File),
            e("b", "d", EdgeRule::Reference, EdgeTargetKind::File),
        ];
        let options = ParcelOptions {
            max_depth: None,
            max_files: Some(2),
        };

        let plan = plan_parcel(&roots(&["a"]), &edges, &options);

        let paths: Vec<&str> = plan.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a", "b"]);
        assert_eq!(plan.crossings.len(), 2);
        assert!(
            plan.crossings
                .iter()
                .all(|c| c.classification == CrossingClassification::Partial
                    && c.reason == CrossingReason::FileBudget)
        );
        assert_eq!(plan.closure_status(), CrossingClassification::Partial);
        assert_accounted(&plan);
    }

    #[test]
    fn duplicate_and_invalid_edges_are_skipped_with_reasons() {
        let taken = e("a", "b", EdgeRule::Reference, EdgeTargetKind::File);
        let edges = vec![
            taken.clone(),
            taken,
            e("a", "", EdgeRule::Reference, EdgeTargetKind::File),
            // From a file outside the closure: never examined, never
            // counted, so it cannot disturb the accounting.
            e("outside", "b", EdgeRule::Reference, EdgeTargetKind::File),
        ];

        let plan = plan_parcel(&roots(&["a"]), &edges, &ParcelOptions::default());

        assert_eq!(plan.files.len(), 2);
        assert_eq!(plan.receipt.counts.offered, 1);
        assert_eq!(plan.receipt.counts.skipped, 2);
        assert_eq!(plan.receipt.counts.total, 3);
        let reasons: Vec<SkipReason> = plan.receipt.skipped.iter().map(|s| s.reason).collect();
        assert_eq!(
            reasons,
            [SkipReason::InvalidEdge, SkipReason::DuplicateEdge]
        );
        assert_accounted(&plan);
    }

    #[test]
    fn empty_roots_and_unreached_edges_make_an_empty_closed_plan() {
        let edges = vec![e("a", "b", EdgeRule::Reference, EdgeTargetKind::File)];

        let plan = plan_parcel(&roots(&["", ""]), &edges, &ParcelOptions::default());

        assert!(plan.root_targets.is_empty());
        assert!(plan.files.is_empty());
        assert!(plan.crossings.is_empty());
        assert!(plan.rewrites.is_empty());
        assert_eq!(plan.receipt.counts.total, 0);
        assert!(plan.is_closed());
        assert_accounted(&plan);
    }

    #[test]
    fn duplicate_roots_are_deduplicated_and_sorted() {
        let plan = plan_parcel(&roots(&["b", "a", "b"]), &[], &ParcelOptions::default());

        assert_eq!(plan.root_targets, ["a", "b"]);
        let paths: Vec<&str> = plan.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a", "b"]);
        assert_eq!(plan.receipt.counts.files, 2);
        assert_accounted(&plan);
    }

    #[test]
    fn materialise_ops_are_sorted_copies_grouped_rewrites_then_receipt() {
        let edges = vec![
            e("zeta", "mid", EdgeRule::Reference, EdgeTargetKind::File).with_rewrite(rwf(
                "ws/Cargo.toml",
                7,
                "../mid",
                "mid",
            )),
            e("mid", "alpha", EdgeRule::Manifest, EdgeTargetKind::File).with_rewrite(rwf(
                "ws/Cargo.toml",
                3,
                "../alpha",
                "alpha",
            )),
            e(
                "alpha",
                "ext.tool",
                EdgeRule::Manifest,
                EdgeTargetKind::ExternalStub,
            )
            .with_rewrite(rwf("other.toml", 11, "../ext", "stubs/ext")),
        ];

        let plan = plan_parcel(&roots(&["zeta", "beta"]), &edges, &ParcelOptions::default());
        // Discovery order reaches `mid` and `alpha` after both roots;
        // the ops must not inherit it.
        let discovered: Vec<&str> = plan.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(discovered, ["beta", "zeta", "mid", "alpha"]);

        let ops = materialise_plan(&plan);

        assert_eq!(
            ops,
            [
                MaterialiseOp::CopyFile {
                    from: "alpha".into(),
                    to: "alpha".into(),
                },
                MaterialiseOp::CopyFile {
                    from: "beta".into(),
                    to: "beta".into(),
                },
                MaterialiseOp::CopyFile {
                    from: "mid".into(),
                    to: "mid".into(),
                },
                MaterialiseOp::CopyFile {
                    from: "zeta".into(),
                    to: "zeta".into(),
                },
                // Manifests in sorted path order; edits grouped per
                // file and sorted by their `from` text.
                MaterialiseOp::RewriteManifest {
                    path: "other.toml".into(),
                    edits: vec![edit("../ext", "stubs/ext")],
                },
                MaterialiseOp::RewriteManifest {
                    path: "ws/Cargo.toml".into(),
                    edits: vec![edit("../alpha", "alpha"), edit("../mid", "mid")],
                },
                MaterialiseOp::WriteReceipt,
            ]
        );
        // The projection is deterministic: re-deriving it changes nothing.
        assert_eq!(materialise_plan(&plan), ops);
    }

    #[test]
    fn materialise_rewrites_cover_only_taken_or_stubbed_edges() {
        let edges = vec![
            // Taken: recorded.
            e("a", "b", EdgeRule::Manifest, EdgeTargetKind::File).with_rewrite(rw(2, "../b", "b")),
            // Back edge to an included file: taken, recorded.
            e("b", "a", EdgeRule::Manifest, EdgeTargetKind::File).with_rewrite(rw(4, "../a", "a")),
            // Closed as a declared stub: recorded.
            e(
                "b",
                "ext.tool",
                EdgeRule::Manifest,
                EdgeTargetKind::ExternalStub,
            )
            .with_rewrite(rw(6, "../ext", "stubs/ext")),
            // Open crossings: their rewrites stay unrecorded, so no
            // rewrite op may carry them.
            e("b", "secrets", EdgeRule::Manifest, EdgeTargetKind::Denied).with_rewrite(rw(
                8,
                "../secrets",
                "secrets",
            )),
            e(
                "b",
                "Client",
                EdgeRule::TypeSingleton,
                EdgeTargetKind::Ambiguous,
            )
            .with_candidates(roots(&["x.Client", "y.Client"]))
            .with_rewrite(rw(10, "../x", "x")),
            e("b", "Client", EdgeRule::NameOnly, EdgeTargetKind::File)
                .with_rewrite(rw(12, "../n", "n")),
            e(
                "b",
                "mystery",
                EdgeRule::Reference,
                EdgeTargetKind::Unresolved,
            )
            .with_rewrite(rw(14, "../m", "m")),
            // Cut by the depth budget below: partial, not recorded.
            e("b", "c", EdgeRule::Manifest, EdgeTargetKind::File).with_rewrite(rw(16, "../c", "c")),
        ];
        let options = ParcelOptions {
            max_depth: Some(1),
            max_files: None,
        };

        let plan = plan_parcel(&roots(&["a"]), &edges, &options);
        assert_eq!(plan.closure_status(), CrossingClassification::Open);

        let ops = materialise_plan(&plan);
        let rewrites: Vec<&MaterialiseOp> = ops
            .iter()
            .filter(|op| matches!(op, MaterialiseOp::RewriteManifest { .. }))
            .collect();

        // One grouped op, holding exactly the taken and stubbed edits.
        let expected = MaterialiseOp::RewriteManifest {
            path: "Cargo.toml".into(),
            edits: vec![
                edit("../a", "a"),
                edit("../b", "b"),
                edit("../ext", "stubs/ext"),
            ],
        };
        assert_eq!(rewrites, [&expected]);
    }

    #[test]
    fn verify_reports_missing_taken_and_stubbed_files_only() {
        let edges = vec![
            e("auth", "core", EdgeRule::Reference, EdgeTargetKind::File),
            e(
                "core",
                "ext.tool",
                EdgeRule::Manifest,
                EdgeTargetKind::ExternalStub,
            ),
            // Absent by design: never reported missing.
            e(
                "auth",
                "secrets",
                EdgeRule::Manifest,
                EdgeTargetKind::Denied,
            ),
            e(
                "auth",
                "mystery",
                EdgeRule::Reference,
                EdgeTargetKind::Unresolved,
            ),
        ];

        let plan = plan_parcel(&roots(&["auth"]), &edges, &ParcelOptions::default());

        let present: BTreeSet<String> = ["auth"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            verify_closure(&plan, &present),
            [
                Missing {
                    path: "core".into(),
                    kind: MissingKind::Taken,
                },
                Missing {
                    path: "ext.tool".into(),
                    kind: MissingKind::Stubbed,
                },
            ]
        );

        // Present taken files with the stub absent reports only the stub.
        let present: BTreeSet<String> = ["auth", "core"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            verify_closure(&plan, &present),
            [Missing {
                path: "ext.tool".into(),
                kind: MissingKind::Stubbed,
            }]
        );

        // Everything required present verifies clean, however much
        // else the set also holds.
        let present: BTreeSet<String> = ["auth", "core", "ext.tool", "unrelated"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(verify_closure(&plan, &present).is_empty());
    }

    #[test]
    fn empty_plan_materialises_to_receipt_only_and_verifies_clean() {
        let plan = plan_parcel(&roots(&[]), &[], &ParcelOptions::default());

        assert_eq!(materialise_plan(&plan), [MaterialiseOp::WriteReceipt]);
        assert!(verify_closure(&plan, &BTreeSet::new()).is_empty());
        assert_accounted(&plan);
    }

    #[test]
    fn render_materialise_ops_of_fixture_plan_is_exact_text() {
        let edges = vec![
            e("a", "b", EdgeRule::Manifest, EdgeTargetKind::File).with_rewrite(rw(3, "../b", "b")),
            e(
                "a",
                "ext.tool",
                EdgeRule::Manifest,
                EdgeTargetKind::ExternalStub,
            )
            .with_rewrite(rw(5, "../ext", "stubs/ext")),
        ];

        let plan = plan_parcel(&roots(&["a"]), &edges, &ParcelOptions::default());
        let ops = materialise_plan(&plan);

        assert_eq!(
            render_materialise_ops(&ops),
            "copy a -> a
copy b -> b
rewrite Cargo.toml: ../b -> b
rewrite Cargo.toml: ../ext -> stubs/ext
write receipt"
        );
    }

    #[test]
    fn render_materialise_ops_of_empty_slice_is_empty_string() {
        assert_eq!(render_materialise_ops(&[]), "");
    }

    #[test]
    fn render_materialise_ops_preserves_slice_order_with_receipt_last() {
        // Deliberately unsorted: copies, edits, and destinations in an
        // order a sorting render would change. Receipt stays last.
        let ops = vec![
            MaterialiseOp::CopyFile {
                from: "zeta.rs".into(),
                to: "parcel/zeta.rs".into(),
            },
            MaterialiseOp::RewriteManifest {
                path: "ws/Cargo.toml".into(),
                edits: vec![edit("../zeta", "zeta"), edit("../alpha", "alpha")],
            },
            MaterialiseOp::CopyFile {
                from: "alpha.rs".into(),
                to: "parcel/alpha.rs".into(),
            },
            MaterialiseOp::WriteReceipt,
        ];

        let rendered = render_materialise_ops(&ops);

        assert_eq!(
            rendered,
            "copy zeta.rs -> parcel/zeta.rs
rewrite ws/Cargo.toml: ../zeta -> zeta
rewrite ws/Cargo.toml: ../alpha -> alpha
copy alpha.rs -> parcel/alpha.rs
write receipt"
        );
        assert_eq!(rendered.lines().last(), Some("write receipt"));
    }

    #[test]
    fn render_closure_report_of_clean_plan_is_header_only() {
        let edges = vec![
            e("auth", "core", EdgeRule::Reference, EdgeTargetKind::File),
            e(
                "core",
                "ext.tool",
                EdgeRule::Manifest,
                EdgeTargetKind::ExternalStub,
            ),
        ];
        let plan = plan_parcel(&roots(&["auth"]), &edges, &ParcelOptions::default());
        let present: BTreeSet<String> = ["auth", "core", "ext.tool"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        assert_eq!(render_closure_report(&plan, &present), "closure ok=true");
        // An empty plan with an empty present set verifies clean as well.
        let empty = plan_parcel(&roots(&[]), &[], &ParcelOptions::default());
        assert_eq!(
            render_closure_report(&empty, &BTreeSet::new()),
            "closure ok=true"
        );
    }

    #[test]
    fn render_closure_report_lists_missing_lines_in_sorted_order() {
        let edges = vec![
            e("auth", "core", EdgeRule::Reference, EdgeTargetKind::File),
            e(
                "core",
                "ext.tool",
                EdgeRule::Manifest,
                EdgeTargetKind::ExternalStub,
            ),
            // Absent by design: open crossings are never reported missing.
            e(
                "auth",
                "secrets",
                EdgeRule::Manifest,
                EdgeTargetKind::Denied,
            ),
            e(
                "auth",
                "mystery",
                EdgeRule::Reference,
                EdgeTargetKind::Unresolved,
            ),
        ];
        let plan = plan_parcel(&roots(&["auth"]), &edges, &ParcelOptions::default());
        let present: BTreeSet<String> = ["auth"].iter().map(|s| s.to_string()).collect();

        assert_eq!(
            render_closure_report(&plan, &present),
            "closure ok=false\nmissing taken core\nmissing stubbed ext.tool"
        );
    }
}
