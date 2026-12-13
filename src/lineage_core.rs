//! Pure decision-lineage core: decision nodes, typed lineage edges, and
//! outcome verdicts, with graph helpers over plain slices.
//!
//! This module owns no storage, clock, or I/O. Timestamps are caller-supplied
//! `i64` values in whatever unit the caller uses consistently (for example
//! milliseconds since the Unix epoch); they are only ever compared with each
//! other. A node's valid range is half-open, `[from, to)`, and `to: None`
//! means the range is open-ended. `decided_at` is the instant the decision
//! was made and may differ from `valid.from`, so a decision can take effect
//! retroactively or in the future relative to when it was recorded.
//!
//! Successive versions are linked rather than rewritten: a newer decision
//! supersedes an older one, and a diverging decision forks from the origin
//! they share. Edge direction follows that reading for lineage edges —
//! `from` is the newer (superseding) or diverging (forking) decision and
//! `to` is the older decision it replaces or forked from. A `Related` edge
//! is a cross-link between decisions and is never treated as descent, so it
//! contributes to neither ancestry nor succession.
//!
//! Fork standing is reported, never resolved: when two branches descend
//! from one origin, or two accepted decisions overlap in valid time inside
//! one caller-scoped slice, the helpers name the conflict and leave any
//! reconciliation to the caller. This slice carries no governed-scope field
//! on a node, so overlap checks expect the caller to pass a slice already
//! scoped to the decisions being compared.
//!
//! Traversal helpers are deterministic and cycle-safe: neighbours are
//! reported in nearest-first breadth-first order following the edge slice's
//! order, each id is reported once, and endpoints absent from the node slice
//! are ignored.

use std::collections::VecDeque;

/// Identifier of a decision node.
pub type DecisionId = String;

/// Half-open interval `[from, to)` during which a decision is in effect.
///
/// `to: None` is open-ended. An empty or inverted interval (`to <= from`)
/// is invalid: it contains nothing and overlaps nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ValidRange {
    /// First instant (inclusive) at which the decision is in effect.
    pub from: i64,
    /// First instant (exclusive) at which it stops being in effect, if bounded.
    pub to: Option<i64>,
}

impl ValidRange {
    /// A bounded or open-ended range starting at `from`.
    pub fn new(from: i64, to: Option<i64>) -> Self {
        Self { from, to }
    }

    /// An open-ended range starting at `from`.
    pub fn open_ended(from: i64) -> Self {
        Self { from, to: None }
    }

    /// Whether the interval is non-empty.
    pub fn is_valid(&self) -> bool {
        self.to.is_none_or(|to| to > self.from)
    }

    /// Whether `instant` falls in `[from, to)`.
    pub fn contains(&self, instant: i64) -> bool {
        self.is_valid() && instant >= self.from && self.to.is_none_or(|to| instant < to)
    }

    /// Whether the two intervals share at least one instant.
    ///
    /// Ranges that only touch at a boundary, such as `[0, 10)` and
    /// `[10, 20)`, do not overlap. An invalid range overlaps nothing.
    pub fn overlaps(&self, other: &Self) -> bool {
        if !self.is_valid() || !other.is_valid() {
            return false;
        }
        let self_end = self.to.unwrap_or(i64::MAX);
        let other_end = other.to.unwrap_or(i64::MAX);
        self.from < other_end && other.from < self_end
    }
}

/// Lifecycle state of a decision node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DecisionState {
    /// Recorded but not yet accepted.
    Proposed,
    /// Accepted and in effect for its valid range unless superseded.
    Accepted,
    /// Replaced by a newer accepted decision.
    Superseded,
    /// Withdrawn without a successor taking its place.
    Deprecated,
}

/// One version of a decision. A later version is a new node linked back to
/// this one; this node is never edited to point at its replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionNode {
    /// Stable identifier for this decision version.
    pub id: DecisionId,
    /// Human-readable title of the decision.
    pub title: String,
    /// Instant the decision was made, in the caller's timestamp unit.
    pub decided_at: i64,
    /// Interval during which the decision is in effect.
    pub valid: ValidRange,
    /// Current lifecycle state.
    pub state: DecisionState,
}

impl DecisionNode {
    /// A decision node with the given fields.
    pub fn new(
        id: impl Into<DecisionId>,
        title: impl Into<String>,
        decided_at: i64,
        valid: ValidRange,
        state: DecisionState,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            decided_at,
            valid,
            state,
        }
    }

    /// Whether `instant` falls in this node's valid range.
    pub fn covers(&self, instant: i64) -> bool {
        self.valid.contains(instant)
    }

    /// Whether this node's valid range overlaps `other`'s.
    pub fn overlaps_valid(&self, other: &Self) -> bool {
        self.valid.overlaps(&other.valid)
    }
}

/// Kind of a typed edge between two decision nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineageEdgeKind {
    /// `from` replaces `to`: the newer decision supersedes the older one.
    Supersedes,
    /// `from` diverges from `to`, the origin both branches share.
    Forks,
    /// `from` and `to` are linked but neither descends from the other.
    Related,
}

/// A typed link from one decision node to another.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LineageEdge {
    /// What the link means.
    pub kind: LineageEdgeKind,
    /// Source decision: the superseding or diverging decision for lineage
    /// edges.
    pub from: DecisionId,
    /// Target decision: the superseded or common-origin decision for
    /// lineage edges.
    pub to: DecisionId,
}

impl LineageEdge {
    /// An edge of `kind` from `from` to `to`.
    pub fn new(
        kind: LineageEdgeKind,
        from: impl Into<DecisionId>,
        to: impl Into<DecisionId>,
    ) -> Self {
        Self {
            kind,
            from: from.into(),
            to: to.into(),
        }
    }

    /// Whether this edge expresses descent (`supersedes` or `forks`).
    ///
    /// Only lineage steps contribute to ancestry, succession, and fork
    /// detection; a `Related` edge never does.
    pub fn is_lineage_step(&self) -> bool {
        matches!(
            self.kind,
            LineageEdgeKind::Supersedes | LineageEdgeKind::Forks
        )
    }

    /// Whether the edge starts and ends at the same decision.
    pub fn is_self_edge(&self) -> bool {
        self.from == self.to
    }
}

/// Reading of an outcome verdict, derived from the recorded observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutcomeKind {
    /// Observed evidence is present and matches the expectation.
    Held,
    /// Observed evidence is present and does not match the expectation.
    Failed,
    /// No usable observation backs the verdict yet.
    Inconclusive,
}

/// The outcome expected when a decision was accepted, what was observed
/// afterwards, and whether the observation matched the expectation.
///
/// `matches` is the judgement recorded alongside the observation; this type
/// only derives [`OutcomeKind`](OutcomeVerdict::kind) from it, so an empty
/// observation can never read as a held outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutcomeVerdict {
    /// Outcome recorded as expected at acceptance time.
    pub expected: String,
    /// Outcome actually observed, or empty while still pending.
    pub observed: String,
    /// Whether the observation matched the expectation.
    pub matches: bool,
}

impl OutcomeVerdict {
    /// A verdict comparing `expected` with `observed`.
    pub fn new(expected: impl Into<String>, observed: impl Into<String>, matches: bool) -> Self {
        Self {
            expected: expected.into(),
            observed: observed.into(),
            matches,
        }
    }

    /// The verdict implied by the recorded fields.
    ///
    /// A blank expectation or a blank observation is always
    /// [`Inconclusive`](OutcomeKind::Inconclusive), even if `matches` is
    /// set; otherwise the outcome was held exactly when it matched.
    pub fn kind(&self) -> OutcomeKind {
        if self.expected.trim().is_empty() || self.observed.trim().is_empty() {
            OutcomeKind::Inconclusive
        } else if self.matches {
            OutcomeKind::Held
        } else {
            OutcomeKind::Failed
        }
    }
}

/// A point where lineage diverges: one origin with two or more direct
/// successor branches. Reported for reconciliation by a named human;
/// never merged by the helpers here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fork {
    /// The shared origin decision.
    pub origin: DecisionId,
    /// Direct successors of the origin, in edge-slice order.
    pub branches: Vec<DecisionId>,
}

/// Whether `id` names a node in the slice.
fn known(id: &DecisionId, nodes: &[DecisionNode]) -> bool {
    nodes.iter().any(|node| &node.id == id)
}

/// Direct lineage predecessors of `of`: the decisions it supersedes or
/// forked from, in edge-slice order. Empty when `of` is not in `nodes`.
pub fn direct_ancestors(
    of: &DecisionId,
    nodes: &[DecisionNode],
    edges: &[LineageEdge],
) -> Vec<DecisionId> {
    if !known(of, nodes) {
        return Vec::new();
    }
    let mut out: Vec<DecisionId> = Vec::new();
    for edge in edges {
        if edge.is_lineage_step()
            && !edge.is_self_edge()
            && &edge.from == of
            && known(&edge.to, nodes)
            && !out.contains(&edge.to)
        {
            out.push(edge.to.clone());
        }
    }
    out
}

/// Direct lineage successors of `of`: the decisions that supersede it or
/// forked from it, in edge-slice order. Empty when `of` is not in `nodes`.
pub fn direct_successors(
    of: &DecisionId,
    nodes: &[DecisionNode],
    edges: &[LineageEdge],
) -> Vec<DecisionId> {
    if !known(of, nodes) {
        return Vec::new();
    }
    let mut out: Vec<DecisionId> = Vec::new();
    for edge in edges {
        if edge.is_lineage_step()
            && !edge.is_self_edge()
            && &edge.to == of
            && known(&edge.from, nodes)
            && !out.contains(&edge.from)
        {
            out.push(edge.from.clone());
        }
    }
    out
}

/// All lineage ancestors of `of`, nearest first, following `supersedes`
/// and `forks` edges towards older decisions. `Related` edges are not
/// followed. Cycle-safe: every id is reported at most once and `of` itself
/// is never reported.
pub fn ancestors(
    of: &DecisionId,
    nodes: &[DecisionNode],
    edges: &[LineageEdge],
) -> Vec<DecisionId> {
    walk(of, nodes, edges, direct_ancestors)
}

/// All lineage successors of `of`, nearest first, following `supersedes`
/// and `forks` edges towards newer decisions. `Related` edges are not
/// followed. Cycle-safe: every id is reported at most once and `of` itself
/// is never reported.
pub fn successors(
    of: &DecisionId,
    nodes: &[DecisionNode],
    edges: &[LineageEdge],
) -> Vec<DecisionId> {
    walk(of, nodes, edges, direct_successors)
}

/// Breadth-first walk from `of` over a direct-neighbour step.
fn walk(
    of: &DecisionId,
    nodes: &[DecisionNode],
    edges: &[LineageEdge],
    step: fn(&DecisionId, &[DecisionNode], &[LineageEdge]) -> Vec<DecisionId>,
) -> Vec<DecisionId> {
    if !known(of, nodes) {
        return Vec::new();
    }
    let mut visited: Vec<DecisionId> = vec![of.clone()];
    let mut out: Vec<DecisionId> = Vec::new();
    let mut queue: VecDeque<DecisionId> = VecDeque::new();
    queue.push_back(of.clone());
    while let Some(current) = queue.pop_front() {
        for next in step(&current, nodes, edges) {
            if !visited.contains(&next) {
                visited.push(next.clone());
                out.push(next.clone());
                queue.push_back(next);
            }
        }
    }
    out
}

/// Decisions linked to `of` by a `Related` edge, in either direction, in
/// edge-slice order. Empty when `of` is not in `nodes`.
pub fn related_peers(
    of: &DecisionId,
    nodes: &[DecisionNode],
    edges: &[LineageEdge],
) -> Vec<DecisionId> {
    if !known(of, nodes) {
        return Vec::new();
    }
    let mut out: Vec<DecisionId> = Vec::new();
    for edge in edges {
        if edge.kind != LineageEdgeKind::Related || edge.is_self_edge() {
            continue;
        }
        let peer = if &edge.from == of {
            &edge.to
        } else if &edge.to == of {
            &edge.from
        } else {
            continue;
        };
        if known(peer, nodes) && !out.contains(peer) {
            out.push(peer.clone());
        }
    }
    out
}

/// Every origin in `nodes` with at least two direct successor branches,
/// in node-slice order. Such an origin is a fork point: its branches are
/// reported together so a reconciler can close the fork explicitly.
pub fn detect_forks(nodes: &[DecisionNode], edges: &[LineageEdge]) -> Vec<Fork> {
    let mut forks: Vec<Fork> = Vec::new();
    let mut seen: Vec<DecisionId> = Vec::new();
    for node in nodes {
        if seen.contains(&node.id) {
            continue;
        }
        seen.push(node.id.clone());
        let branches = direct_successors(&node.id, nodes, edges);
        if branches.len() >= 2 {
            forks.push(Fork {
                origin: node.id.clone(),
                branches,
            });
        }
    }
    forks
}

/// Whether `of` has more than one direct successor branch.
pub fn is_forked(of: &DecisionId, nodes: &[DecisionNode], edges: &[LineageEdge]) -> bool {
    direct_successors(of, nodes, edges).len() >= 2
}

/// Pairs of accepted decisions whose valid ranges overlap, in node-slice
/// order. Inside a slice already scoped to one governed concern, such a
/// pair is a candidate fork: two decisions in effect at the same time
/// rather than one succeeding the other.
pub fn detect_overlapping_forks(nodes: &[DecisionNode]) -> Vec<(DecisionId, DecisionId)> {
    let mut pairs: Vec<(DecisionId, DecisionId)> = Vec::new();
    for (index, left) in nodes.iter().enumerate() {
        if left.state != DecisionState::Accepted {
            continue;
        }
        for right in &nodes[index + 1..] {
            if right.state == DecisionState::Accepted && left.overlaps_valid(right) {
                pairs.push((left.id.clone(), right.id.clone()));
            }
        }
    }
    pairs
}

/// Render the single-line lineage summary for a set of nodes and edges.
pub fn render_lineage_summary(nodes: usize, edges: usize) -> String {
    format!("lineage nodes={nodes} edges={edges}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, from: i64, to: Option<i64>, state: DecisionState) -> DecisionNode {
        DecisionNode::new(id, id, from, ValidRange::new(from, to), state)
    }

    fn accepted(id: &str, from: i64, to: Option<i64>) -> DecisionNode {
        node(id, from, to, DecisionState::Accepted)
    }

    /// A <- B <- C supersession chain, E forks from A, D merely relates to A.
    fn fixture() -> (Vec<DecisionNode>, Vec<LineageEdge>) {
        let nodes = vec![
            accepted("A", 0, Some(10)),
            accepted("B", 10, Some(20)),
            accepted("C", 20, None),
            node("D", 0, None, DecisionState::Proposed),
            accepted("E", 10, None),
        ];
        let edges = vec![
            LineageEdge::new(LineageEdgeKind::Supersedes, "B", "A"),
            LineageEdge::new(LineageEdgeKind::Supersedes, "C", "B"),
            LineageEdge::new(LineageEdgeKind::Forks, "E", "A"),
            LineageEdge::new(LineageEdgeKind::Related, "A", "D"),
        ];
        (nodes, edges)
    }

    #[test]
    fn ancestors_walk_towards_older_decisions() {
        let (nodes, edges) = fixture();
        assert_eq!(ancestors(&"C".to_string(), &nodes, &edges), ["B", "A"]);
        assert_eq!(direct_ancestors(&"C".to_string(), &nodes, &edges), ["B"]);
        assert!(ancestors(&"A".to_string(), &nodes, &edges).is_empty());
    }

    #[test]
    fn successors_walk_towards_newer_decisions() {
        let (nodes, edges) = fixture();
        assert_eq!(
            successors(&"A".to_string(), &nodes, &edges),
            ["B", "E", "C"]
        );
        assert_eq!(
            direct_successors(&"A".to_string(), &nodes, &edges),
            ["B", "E"]
        );
        assert!(successors(&"C".to_string(), &nodes, &edges).is_empty());
    }

    #[test]
    fn related_edges_are_not_descent() {
        let (nodes, edges) = fixture();
        assert_eq!(related_peers(&"A".to_string(), &nodes, &edges), ["D"]);
        assert_eq!(related_peers(&"D".to_string(), &nodes, &edges), ["A"]);
        assert!(!ancestors(&"A".to_string(), &nodes, &edges).contains(&"D".to_string()));
        assert!(!successors(&"A".to_string(), &nodes, &edges).contains(&"D".to_string()));
    }

    #[test]
    fn fork_at_shared_origin_is_detected() {
        let (nodes, edges) = fixture();
        assert_eq!(
            detect_forks(&nodes, &edges),
            [Fork {
                origin: "A".to_string(),
                branches: vec!["B".to_string(), "E".to_string()],
            }]
        );
        assert!(is_forked(&"A".to_string(), &nodes, &edges));
        assert!(!is_forked(&"B".to_string(), &nodes, &edges));
    }

    #[test]
    fn overlapping_accepted_pairs_are_candidate_forks() {
        let nodes = vec![
            accepted("X", 0, Some(10)),
            accepted("Y", 5, Some(15)),
            accepted("Z", 10, Some(20)),
            node("W", 0, None, DecisionState::Proposed),
        ];
        // X and Z only touch at the boundary 10; W is not accepted.
        assert_eq!(
            detect_overlapping_forks(&nodes),
            [
                ("X".to_string(), "Y".to_string()),
                ("Y".to_string(), "Z".to_string()),
            ]
        );
    }

    #[test]
    fn valid_range_boundaries_are_half_open() {
        let range = ValidRange::new(10, Some(20));
        assert!(range.is_valid());
        assert!(range.contains(10));
        assert!(range.contains(19));
        assert!(!range.contains(20));
        assert!(!range.contains(9));
        assert!(!range.overlaps(&ValidRange::new(20, Some(30))));
        assert!(range.overlaps(&ValidRange::new(19, None)));
        assert!(ValidRange::open_ended(5).contains(i64::MAX));
    }

    #[test]
    fn invalid_range_contains_and_overlaps_nothing() {
        let inverted = ValidRange::new(20, Some(10));
        assert!(!inverted.is_valid());
        assert!(!inverted.contains(15));
        assert!(!inverted.overlaps(&ValidRange::open_ended(0)));
    }

    #[test]
    fn cycles_terminate_without_reporting_the_start() {
        let nodes = vec![accepted("P", 0, None), accepted("Q", 0, None)];
        let edges = vec![
            LineageEdge::new(LineageEdgeKind::Supersedes, "P", "Q"),
            LineageEdge::new(LineageEdgeKind::Supersedes, "Q", "P"),
        ];
        assert_eq!(ancestors(&"P".to_string(), &nodes, &edges), ["Q"]);
        assert_eq!(successors(&"P".to_string(), &nodes, &edges), ["Q"]);
    }

    #[test]
    fn unknown_and_dangling_ids_are_ignored() {
        let (mut nodes, mut edges) = fixture();
        edges.push(LineageEdge::new(LineageEdgeKind::Supersedes, "C", "GHOST"));
        edges.push(LineageEdge::new(LineageEdgeKind::Supersedes, "GHOST", "A"));
        assert!(ancestors(&"GHOST".to_string(), &nodes, &edges).is_empty());
        assert!(successors(&"GHOST".to_string(), &nodes, &edges).is_empty());
        assert_eq!(ancestors(&"C".to_string(), &nodes, &edges), ["B", "A"]);
        nodes.push(accepted("A", 0, Some(10)));
        assert_eq!(detect_forks(&nodes, &edges).len(), 1);
    }

    #[test]
    fn self_edges_do_not_create_descent() {
        let nodes = vec![accepted("A", 0, None)];
        let edges = vec![LineageEdge::new(LineageEdgeKind::Supersedes, "A", "A")];
        assert!(ancestors(&"A".to_string(), &nodes, &edges).is_empty());
        assert!(successors(&"A".to_string(), &nodes, &edges).is_empty());
        assert!(!is_forked(&"A".to_string(), &nodes, &edges));
    }

    #[test]
    fn verdict_kind_requires_an_observation() {
        let held = OutcomeVerdict::new("no sev2 backlog incidents", "none recorded", true);
        assert_eq!(held.kind(), OutcomeKind::Held);
        let failed = OutcomeVerdict::new("no sev2 backlog incidents", "two recorded", false);
        assert_eq!(failed.kind(), OutcomeKind::Failed);
        let pending = OutcomeVerdict::new("no sev2 backlog incidents", "", true);
        assert_eq!(pending.kind(), OutcomeKind::Inconclusive);
        let unjudged = OutcomeVerdict::new("", "none recorded", true);
        assert_eq!(unjudged.kind(), OutcomeKind::Inconclusive);
    }

    #[test]
    fn node_covers_its_valid_range() {
        let decision = accepted("A", 10, Some(20));
        assert!(decision.covers(10));
        assert!(!decision.covers(20));
        assert_eq!(decision.decided_at, 10);
        assert_eq!(decision.state, DecisionState::Accepted);
    }

    #[test]
    fn render_lineage_summary_exact_cases() {
        assert_eq!(render_lineage_summary(0, 0), "lineage nodes=0 edges=0");
        assert_eq!(render_lineage_summary(5, 4), "lineage nodes=5 edges=4");
        assert_eq!(render_lineage_summary(1, 0), "lineage nodes=1 edges=0");
        assert_eq!(render_lineage_summary(0, 1), "lineage nodes=0 edges=1");
        assert_eq!(render_lineage_summary(12, 9), "lineage nodes=12 edges=9");
    }

    #[test]
    fn render_lineage_summary_is_single_line() {
        let text = render_lineage_summary(12, 9);
        assert_eq!(text, "lineage nodes=12 edges=9");
        assert!(!text.contains('\n'));
        assert!(!text.contains('\r'));
    }
}
