//! Offline-replay retrieval experiments (ALG01–06 / ALG15).
//!
//! This module compares four retrieval arms on a fixed, committed fixture:
//!
//! * [`Arm::Bm25`] — lexical BM25 over document terms.
//! * [`Arm::Rrf`] — equal-weight reciprocal-rank fusion of the lexical and
//!   graph arms (`k = 60`), the honest baseline rather than proof of a win.
//! * [`Arm::WeightedFusion`] — weighted rank fusion whose two weights are
//!   **calibrated offline** from the tuning split only.
//! * [`Arm::Graph`] — a typed, bounded (two-hop) graph traversal seeded from
//!   the lexical best match, compared against a lexical-only control.
//!
//! Every arm is replayed through the **same** [`Budget`]: the same maximum
//! candidate count and the same maximum context-token count. The fixture gives
//! every document the same token cost so an equal budget produces an equal
//! context size; [`QueryRun::context_tokens`] is what would actually reach a
//! model, while [`QueryRun::total_tokens`] is cumulative *work* (a candidate
//! processed at two stages is counted twice, by design).
//!
//! Everything is pure and deterministic: `std` plus `serde` for report
//! serialization, **no model, no network, no API key, no file I/O**. There is
//! also a learned-routing fixture ([`learn_policy`] / [`route`]): a frozen
//! per-task-type policy derived from offline replay. It has no `update` method
//! and consumes no runtime feedback, so an online signal cannot change it.
//!
//! Honesty rule: [`decide`] always *names* the best arm on the tuning split,
//! but refuses to claim a win when the fixture carries no held-out split. A
//! number from a tuning-only replay is a hypothesis, not evidence.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt;

use serde::Serialize;

/// Fixture schema id. A change to the seed must change this string.
pub const FIXTURE_ID: &str = "mn-retrieval-experiments/1";
/// Reciprocal-rank fusion depth constant, shared with the shipping engine.
pub const RRF_K: f64 = 60.0;
/// Default maximum candidates every arm may return.
pub const DEFAULT_CANDIDATE_BUDGET: usize = 4;
/// Default maximum context tokens (`4 * 20`).
pub const DEFAULT_TOKEN_BUDGET: usize = 80;
/// Every seeded document costs exactly this many tokens.
pub const TOKEN_COST: usize = 20;
/// Number of lexical top hits used to seed the graph traversal.
pub const SEED_COUNT: usize = 1;
/// Maximum hops traversed from a seed.
pub const MAX_GRAPH_HOPS: usize = 2;
/// Floor added to a mode's quality before calibrating fusion weights.
const CALIBRATION_FLOOR: f64 = 0.05;
/// Tolerance used for score ties and win margins.
const EPSILON: f64 = 1e-9;

/// Fixed keyword-to-topic hints: a deterministic stand-in for the dense arm.
/// No embeddings are computed; this only simulates "semantically near" for the
/// replay fixture, and is labelled as such in any report that uses it.
const TOPIC_HINTS: &[(&str, &str)] = &[
    ("semantic", "vectors"),
    ("vector", "vectors"),
    ("embedding", "vectors"),
    ("ann", "vectors"),
    ("graph", "graphs"),
    ("traversal", "graphs"),
    ("edges", "graphs"),
    ("centrality", "graphs"),
    ("hub", "graphs"),
    ("parser", "parsing"),
    ("lexer", "parsing"),
    ("tokenize", "parsing"),
    ("ast", "parsing"),
    ("node", "parsing"),
    ("cache", "storage"),
    ("revision", "storage"),
    ("invalidation", "storage"),
    ("auth", "security"),
    ("session", "security"),
];

/// The equal budget every arm is replayed under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Budget {
    /// Maximum number of candidates packed into the context.
    pub candidates: usize,
    /// Maximum number of context tokens packed into the context.
    pub tokens: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            candidates: DEFAULT_CANDIDATE_BUDGET,
            tokens: DEFAULT_TOKEN_BUDGET,
        }
    }
}

/// The four compared retrieval arms. The declared order is the deterministic
/// reporting order; tie-breaking uses [`Arm::priority`], not declaration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Arm {
    Bm25,
    Rrf,
    WeightedFusion,
    Graph,
}

impl Arm {
    pub const ALL: [Arm; 4] = [Arm::Bm25, Arm::Rrf, Arm::WeightedFusion, Arm::Graph];

    pub fn as_str(self) -> &'static str {
        match self {
            Arm::Bm25 => "bm25",
            Arm::Rrf => "rrf",
            Arm::WeightedFusion => "weighted-calibrated-fusion",
            Arm::Graph => "graph",
        }
    }

    /// Fixed tie-break rank. Fusion is preferred on an exact score tie because
    /// it is the configuration under evaluation; the lexical control remains
    /// the baseline the decision report compares against.
    fn priority(self) -> u8 {
        match self {
            Arm::WeightedFusion => 4,
            Arm::Rrf => 3,
            Arm::Bm25 => 2,
            Arm::Graph => 1,
        }
    }
}

impl fmt::Display for Arm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Which side of the tuning / held-out split a query belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Split {
    Tuning,
    HeldOut,
}

/// The task type used by the learned-routing fixture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum TaskKind {
    Lexical,
    Graph,
    Dense,
}

impl TaskKind {
    pub const ALL: [TaskKind; 3] = [TaskKind::Lexical, TaskKind::Graph, TaskKind::Dense];

    pub fn as_str(self) -> &'static str {
        match self {
            TaskKind::Lexical => "lexical",
            TaskKind::Graph => "graph",
            TaskKind::Dense => "dense",
        }
    }
}

impl fmt::Display for TaskKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One seeded document. `tokens` is its context cost; `topic` drives the
/// model-free dense stand-in; `terms` drives BM25.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Document {
    pub id: String,
    pub terms: Vec<String>,
    pub tokens: usize,
    pub topic: String,
}

/// One replay query with hand-written ground truth (`relevant`), never derived
/// from any ranker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Query {
    pub id: String,
    pub text: String,
    pub kind: TaskKind,
    pub relevant: Vec<String>,
    pub split: Split,
}

/// The fixed fixture: documents, queries and an undirected graph edge list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Fixture {
    pub documents: Vec<Document>,
    pub queries: Vec<Query>,
    pub edges: Vec<(String, String)>,
}

fn doc(id: &str, terms: &[&str], topic: &str) -> Document {
    Document {
        id: id.to_string(),
        terms: terms.iter().map(|term| (*term).to_string()).collect(),
        tokens: TOKEN_COST,
        topic: topic.to_string(),
    }
}

fn query(id: &str, text: &str, kind: TaskKind, relevant: &[&str], split: Split) -> Query {
    Query {
        id: id.to_string(),
        text: text.to_string(),
        kind,
        relevant: relevant.iter().map(|value| (*value).to_string()).collect(),
        split,
    }
}

/// The committed replay fixture. The ground truth is written by hand from the
/// seed; it is a mechanism test, not a claim about real retrieval quality.
pub fn fixture() -> Fixture {
    Fixture {
        documents: vec![
            doc("d1", &["parser", "tokenize", "lexer"], "parsing"),
            doc("d2", &["graph", "traversal", "edges"], "graphs"),
            doc("d3", &["cache", "invalidation", "revision"], "storage"),
            doc("d4", &["embedding", "vector", "semantic"], "vectors"),
            doc("d5", &["auth", "token", "session"], "security"),
            doc("d6", &["parser", "ast", "node"], "parsing"),
            doc("d7", &["graph", "centrality", "hub"], "graphs"),
            doc("d8", &["vector", "index", "ann"], "vectors"),
            // Late ids: a lexical-only control cannot pack these into the top K
            // when they share no vocabulary with the query, but a graph hop can.
            doc("d9", &["blob", "store", "compaction"], "storage"),
            doc("d10", &["quota", "billing", "invoice"], "billing"),
            doc("d11", &["log", "sink", "buffer"], "logs"),
        ],
        queries: vec![
            query(
                "qt1",
                "parser tokenize",
                TaskKind::Lexical,
                &["d1", "d6"],
                Split::Tuning,
            ),
            // "graph traversal" matches d2/d7 lexically; the relevant d9 is
            // reached only through the d2 -> d9 edge.
            query(
                "qt2",
                "graph traversal",
                TaskKind::Graph,
                &["d9"],
                Split::Tuning,
            ),
            // "semantic" matches d4; the relevant d8 is a topic/graph neighbor.
            query("qt3", "semantic", TaskKind::Dense, &["d8"], Split::Tuning),
            query(
                "qh1",
                "lexer ast",
                TaskKind::Lexical,
                &["d1", "d6"],
                Split::HeldOut,
            ),
            query("qh2", "edges", TaskKind::Graph, &["d7"], Split::HeldOut),
            query("qh3", "ann", TaskKind::Dense, &["d4"], Split::HeldOut),
        ],
        edges: vec![
            ("d1", "d6"),
            ("d2", "d7"),
            ("d2", "d9"),
            ("d4", "d8"),
            ("d3", "d5"),
            ("d9", "d3"),
        ]
        .into_iter()
        .map(|(left, right)| (left.to_string(), right.to_string()))
        .collect(),
    }
}

/// A copy of the fixture with the held-out queries removed, used to prove the
/// decision report refuses to claim a win without a held-out split.
pub fn fixture_no_held_out() -> Fixture {
    let mut value = fixture();
    value.queries.retain(|item| item.split == Split::Tuning);
    value
}

/// Stable content hash (FNV-1a) of a fixture, so a silent seed edit shows up in
/// the report. Sorting makes the hash independent of declaration order.
pub fn fixture_hash(value: &Fixture) -> String {
    let mut lines: Vec<String> = value
        .documents
        .iter()
        .map(|item| {
            format!(
                "d|{}|{}|{}|{}",
                item.id,
                item.terms.join(","),
                item.tokens,
                item.topic
            )
        })
        .collect();
    lines.extend(value.queries.iter().map(|item| {
        format!(
            "q|{}|{}|{}|{}|{}",
            item.id,
            item.text,
            item.kind.as_str(),
            item.relevant.join(","),
            match item.split {
                Split::Tuning => "tuning",
                Split::HeldOut => "held-out",
            }
        )
    }));
    lines.extend(
        value
            .edges
            .iter()
            .map(|(left, right)| format!("e|{left}|{right}")),
    );
    lines.sort();

    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in lines.join("\n").bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn doc_by_id<'a>(value: &'a Fixture, id: &str) -> Option<&'a Document> {
    value.documents.iter().find(|item| item.id == id)
}

fn tokens_of(value: &Fixture, ids: &[String]) -> usize {
    ids.iter()
        .filter_map(|id| doc_by_id(value, id))
        .map(|item| item.tokens)
        .sum()
}

/// Full BM25 ordering (best first), over all documents. Deterministic: score
/// ties break by document id. No external search library is involved.
fn bm25_rank(value: &Fixture, item: &Query) -> Vec<String> {
    let n_docs = value.documents.len() as f64;
    if n_docs == 0.0 {
        return Vec::new();
    }
    let total_terms: usize = value.documents.iter().map(|entry| entry.terms.len()).sum();
    let avgdl = (total_terms as f64 / n_docs).max(1.0);
    let terms: Vec<&str> = item.text.split_whitespace().collect();
    let (k1, b) = (1.2_f64, 0.75_f64);

    let mut scored: Vec<(String, f64)> = value
        .documents
        .iter()
        .map(|entry| {
            let dl = entry.terms.len() as f64;
            let mut score = 0.0;
            for term in &terms {
                let tf = entry
                    .terms
                    .iter()
                    .filter(|candidate| candidate.as_str() == *term)
                    .count() as f64;
                if tf == 0.0 {
                    continue;
                }
                let df = value
                    .documents
                    .iter()
                    .filter(|other| {
                        other
                            .terms
                            .iter()
                            .any(|candidate| candidate.as_str() == *term)
                    })
                    .count() as f64;
                let idf = ((n_docs - df + 0.5) / (df + 0.5) + 1.0).ln();
                score += idf * (tf * (k1 + 1.0)) / (tf + k1 * (1.0 - b + b * dl / avgdl));
            }
            (entry.id.clone(), score)
        })
        .collect();
    scored.sort_by(|left, right| {
        right
            .1
            .partial_cmp(&left.1)
            .unwrap_or(Ordering::Equal)
            .then_with(|| left.0.cmp(&right.0))
    });
    scored.into_iter().map(|(id, _)| id).collect()
}

/// Bounded graph traversal from the lexical seed(s), then a deterministic
/// fill of unvisited documents by id. Every hop is typed only by the seeded
/// edge list; there is no global summary and no unbounded walk.
fn graph_rank(value: &Fixture, item: &Query) -> Vec<String> {
    let mut visited = BTreeSet::new();
    let mut frontier: Vec<String> = bm25_rank(value, item)
        .into_iter()
        .take(SEED_COUNT)
        .collect();
    let mut ordered: Vec<String> = Vec::new();

    for _ in 0..=MAX_GRAPH_HOPS {
        let mut layer: Vec<String> = frontier
            .into_iter()
            .filter(|id| visited.insert(id.clone()))
            .collect();
        layer.sort();
        ordered.extend(layer.iter().cloned());

        let mut next: Vec<String> = Vec::new();
        for id in &layer {
            for (left, right) in &value.edges {
                let neighbor = if left == id {
                    Some(right)
                } else if right == id {
                    Some(left)
                } else {
                    None
                };
                if let Some(neighbor) = neighbor
                    && !visited.contains(neighbor)
                {
                    next.push(neighbor.clone());
                }
            }
        }
        next.sort();
        next.dedup();
        frontier = next;
    }

    for entry in &value.documents {
        if visited.insert(entry.id.clone()) {
            ordered.push(entry.id.clone());
        }
    }
    ordered
}

fn topic_for(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    for (hint, topic) in TOPIC_HINTS {
        if lower.contains(hint) {
            return Some(*topic);
        }
    }
    None
}

/// Model-free dense stand-in: rank by a fixed keyword-to-topic mapping, then
/// by id. This is a replay fixture only; it does not embed anything.
fn dense_rank(value: &Fixture, item: &Query) -> Vec<String> {
    let topic = topic_for(&item.text);
    let mut scored: Vec<(String, u8)> = value
        .documents
        .iter()
        .map(|entry| {
            let match_topic = match topic {
                Some(value) if entry.topic == value => 1,
                _ => 0,
            };
            (entry.id.clone(), match_topic)
        })
        .collect();
    scored.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    scored.into_iter().map(|(id, _)| id).collect()
}

/// Equal-weight RRF. `arms[0]` is ranked first, `arms[1]` second; scores are
/// `sum(1 / (k + rank))` with rank starting at 1. Ties break by id.
pub fn rrf_fuse(arms: &[Vec<String>], k: f64) -> Vec<(String, f64)> {
    let mut scores: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    for arm in arms {
        for (index, id) in arm.iter().enumerate() {
            let contribution = 1.0 / (k + index as f64 + 1.0);
            *scores.entry(id.clone()).or_insert(0.0) += contribution;
        }
    }
    let mut ranked: Vec<(String, f64)> = scores.into_iter().collect();
    ranked.sort_by(|left, right| {
        right
            .1
            .partial_cmp(&left.1)
            .unwrap_or(Ordering::Equal)
            .then_with(|| left.0.cmp(&right.0))
    });
    ranked
}

/// Weights for the calibrated fusion arm. They are always normalized to 1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct FusionWeights {
    pub lexical: f64,
    pub graph: f64,
}

impl Default for FusionWeights {
    fn default() -> Self {
        Self {
            lexical: 0.5,
            graph: 0.5,
        }
    }
}

fn round6(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

/// Calibrate two non-negative fusion weights from offline mode qualities.
/// Pure: the same qualities always give the same weights, and the floor keeps
/// a zero-quality arm from being discarded entirely. The lexical weight is
/// rounded and the graph weight is its complement so they sum to exactly 1.
pub fn calibrate_weights(lexical_quality: f64, graph_quality: f64) -> FusionWeights {
    let lexical = (lexical_quality + CALIBRATION_FLOOR).max(CALIBRATION_FLOOR);
    let graph = (graph_quality + CALIBRATION_FLOOR).max(CALIBRATION_FLOOR);
    let lexical = round6(lexical / (lexical + graph));
    FusionWeights {
        lexical,
        graph: round6(1.0 - lexical),
    }
}

/// Weighted rank fusion: `sum(weight * 1 / rank)`, rank starting at 1.
/// Unlike [`rrf_fuse`] it needs no depth constant because the weights are
/// normalized from tuning-split quality rather than assumed equal.
pub fn weighted_fuse(arms: &[Vec<String>], weights: &FusionWeights) -> Vec<(String, f64)> {
    let by_arm = [weights.lexical, weights.graph];
    let mut scores: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    for (arm_index, arm) in arms.iter().enumerate() {
        let weight = by_arm.get(arm_index).copied().unwrap_or(0.0);
        for (index, id) in arm.iter().enumerate() {
            *scores.entry(id.clone()).or_insert(0.0) += weight / (index as f64 + 1.0);
        }
    }
    let mut ranked: Vec<(String, f64)> = scores.into_iter().collect();
    ranked.sort_by(|left, right| {
        right
            .1
            .partial_cmp(&left.1)
            .unwrap_or(Ordering::Equal)
            .then_with(|| left.0.cmp(&right.0))
    });
    ranked
}

/// Pack a full ranking into the equal budget, preserving rank order.
fn pack(ranked: &[String], value: &Fixture, budget: &Budget) -> (Vec<String>, usize) {
    let mut packed = Vec::new();
    let mut tokens = 0;
    for id in ranked {
        if packed.len() >= budget.candidates {
            break;
        }
        let cost = doc_by_id(value, id).map_or(0, |entry| entry.tokens);
        if tokens + cost > budget.tokens {
            continue;
        }
        tokens += cost;
        packed.push(id.clone());
    }
    (packed, tokens)
}

fn recall_at_k(packed: &[String], relevant: &[String]) -> f64 {
    if relevant.is_empty() {
        return 1.0;
    }
    let hits = relevant.iter().filter(|id| packed.contains(id)).count();
    hits as f64 / relevant.len() as f64
}

fn reciprocal_rank(packed: &[String], relevant: &[String]) -> f64 {
    packed
        .iter()
        .position(|id| relevant.contains(id))
        .map_or(0.0, |index| 1.0 / (index as f64 + 1.0))
}

/// One stage's work. `tokens` counts candidates processed at this stage, so
/// the same candidate can contribute to more than one stage's total.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct StageAccount {
    pub stage: Stage,
    /// Candidates emitted by this stage.
    pub emitted: usize,
    /// Context tokens of the emitted candidates.
    pub tokens: usize,
}

/// Which retrieval stage an [`StageAccount`] accounts for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Stage {
    Lexical,
    Graph,
    Fusion,
    Budget,
}

fn account(stage: Stage, ids: &[String], tokens: usize) -> StageAccount {
    StageAccount {
        stage,
        emitted: ids.len(),
        tokens,
    }
}

/// One arm's replay of one query.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QueryRun {
    pub query_id: String,
    pub task: TaskKind,
    pub arm: Arm,
    pub split: Split,
    /// The packed candidates, in rank order (at most `budget.candidates`).
    pub ranked: Vec<String>,
    /// Context tokens actually used by the packed candidates.
    pub context_tokens: usize,
    /// Per-stage work accounting.
    pub stages: Vec<StageAccount>,
    /// Sum of every stage's `tokens` (work, not context size).
    pub total_tokens: usize,
    /// Candidates emitted by the final stage.
    pub final_candidates: usize,
    pub recall_at_k: f64,
    pub reciprocal_rank: f64,
}

impl QueryRun {
    /// True when the stored totals agree with the per-stage rows and the final
    /// stage is the budget pack. Keeping this as an invariant makes a silent
    /// accounting regression visible without changing any caller.
    pub fn is_consistent(&self) -> bool {
        let sum: usize = self.stages.iter().map(|item| item.tokens).sum();
        let last = self.stages.last();
        self.total_tokens == sum
            && self.final_candidates == last.map_or(0, |item| item.emitted)
            && self.context_tokens == last.map_or(0, |item| item.tokens)
            && last.map(|item| item.stage) == Some(Stage::Budget)
    }
}

/// All arms, all queries, under one shared budget.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Experiment {
    pub fixture_id: String,
    pub fixture_hash: String,
    pub budget: Budget,
    /// Offline-calibrated fusion weights; a function of tuning data only.
    pub weights: FusionWeights,
    pub runs: Vec<QueryRun>,
}

/// A one-line summary of labelled counts.
///
/// Pure and deterministic: every label and count is supplied by the caller
/// from real fields, so nothing is inferred, no I/O or clock is read, and no
/// metric is invented. The total uses saturating arithmetic, so a corrupt
/// count cannot wrap into a small, plausible-looking value. The result never
/// contains a newline; the labels are the module's real report labels (arm,
/// task and route mode, split), carried through verbatim.
pub fn count_summary_line(parts: &[(&str, usize)]) -> String {
    let mut total = 0usize;
    let mut rendered = Vec::with_capacity(parts.len());
    for &(label, count) in parts {
        total = total.saturating_add(count);
        rendered.push(format!("{label}={count}"));
    }
    format!("{} runs [{}]", total, rendered.join(" "))
}

/// Saturating sum of one arm's per-experiment run counts. Kept as its own
/// reduction so the overflow behaviour is directly testable: an impossible
/// count must not wrap into a small, plausible-looking total.
fn saturating_total(counts: &[usize]) -> usize {
    counts
        .iter()
        .fold(0usize, |sum, &count| sum.saturating_add(count))
}

/// Total run counts per real [`Arm`] label across several experiments.
///
/// Pure and deterministic: labels come only from [`Arm::ALL`] / [`Arm::as_str`]
/// and counts come only from stored [`QueryRun::arm`] fields — no I/O, no clock,
/// no model and no invented label. Arms with a zero total are omitted; the
/// remaining rows follow [`Arm::ALL`] declaration order. Addition saturates via
/// [`saturating_total`], so a corrupt count cannot wrap into a small,
/// plausible-looking value.
pub fn arm_totals(experiments: &[Experiment]) -> Vec<(&'static str, usize)> {
    Arm::ALL
        .iter()
        .filter_map(|&arm| {
            let counts: Vec<usize> = experiments
                .iter()
                .map(|experiment| experiment.runs.iter().filter(|run| run.arm == arm).count())
                .collect();
            let total = saturating_total(&counts);
            (total > 0).then(|| (arm.as_str(), total))
        })
        .collect()
}

/// Total run counts per real [`TaskKind`] label across several experiments.
///
/// Pure and deterministic: labels come only from [`TaskKind::ALL`] /
/// [`TaskKind::as_str`] and counts come only from stored [`QueryRun::task`]
/// fields — no I/O, no clock, no model and no invented label. Tasks with a
/// zero total are omitted; the remaining rows follow [`TaskKind::ALL`]
/// declaration order. Addition saturates via [`saturating_total`], so a
/// corrupt count cannot wrap into a small, plausible-looking value.
pub fn task_totals(experiments: &[Experiment]) -> Vec<(&'static str, usize)> {
    TaskKind::ALL
        .iter()
        .filter_map(|&kind| {
            let counts: Vec<usize> = experiments
                .iter()
                .map(|experiment| {
                    experiment
                        .runs
                        .iter()
                        .filter(|run| run.task == kind)
                        .count()
                })
                .collect();
            let total = saturating_total(&counts);
            (total > 0).then(|| (kind.as_str(), total))
        })
        .collect()
}

/// Total run counts per real [`RouteChoice`] label across several experiments.
///
/// Pure and deterministic: labels come only from [`RouteChoice::ALL`] /
/// [`RouteChoice::as_str`] and counts come only from stored [`QueryRun::task`]
/// fields mapped through [`preferred_choice`] (the frozen, named mode for each
/// task type) — no I/O, no clock, no model and no invented label. Routes with a
/// zero total are omitted; the remaining rows follow [`RouteChoice::ALL`]
/// declaration order. Addition saturates via [`saturating_total`], so a corrupt
/// count cannot wrap into a small, plausible-looking value.
pub fn route_totals(experiments: &[Experiment]) -> Vec<(&'static str, usize)> {
    RouteChoice::ALL
        .iter()
        .filter_map(|&choice| {
            let counts: Vec<usize> = experiments
                .iter()
                .map(|experiment| {
                    experiment
                        .runs
                        .iter()
                        .filter(|run| preferred_choice(run.task) == choice)
                        .count()
                })
                .collect();
            let total = saturating_total(&counts);
            (total > 0).then(|| (choice.as_str(), total))
        })
        .collect()
}

/// Total number of stored [`QueryRun`]s across several experiments.
///
/// Pure and deterministic: counts come only from stored [`Experiment::runs`]
/// lengths — no I/O, no clock, no model and no invented metric. Addition
/// saturates via [`saturating_total`], so a corrupt count cannot wrap into a
/// small, plausible-looking value.
pub fn run_count(experiments: &[Experiment]) -> usize {
    let counts: Vec<usize> = experiments
        .iter()
        .map(|experiment| experiment.runs.len())
        .collect();
    saturating_total(&counts)
}

/// Total number of [`Experiment`]s in a slice.
///
/// Pure and deterministic: this is a composition of the slice's own length —
/// `experiments.len()` — with no I/O, no clock, no model and no invented
/// metric. Every element counts once, including experiments with zero runs.
pub fn experiment_count(experiments: &[Experiment]) -> usize {
    experiments.len()
}

/// The module's real precision labels, in declaration order.
///
/// This module has no dedicated `Precision` type: recall/precision values are
/// always labelled by the arm (retrieval configuration) that produced them, so
/// the only honest source is [`Arm::ALL`] / [`Arm::as_str`]. Falling back to the
/// arms keeps every label sourced from this module's own declaration — no
/// invented label, no I/O, no clock and no model. Each call builds a fresh
/// vector, so a caller cannot mutate a shared copy.
pub fn precision_labels() -> Vec<&'static str> {
    Arm::ALL.iter().map(|&arm| arm.as_str()).collect()
}

/// Exact, case-sensitive membership test against the module's real precision
/// labels (see [`precision_labels`]).
///
/// Pure and deterministic: the only source is [`precision_labels`], so a label
/// qualifies only when it is byte-for-byte one of the arms declared in this
/// module — no I/O, no clock, no model, no case folding and no invented label.
pub fn has_arm(label: &str) -> bool {
    precision_labels().contains(&label)
}

/// Declaration index of an exact, case-sensitive precision label.
///
/// Pure and deterministic: returns the position of `label` in [`precision_labels`]
/// when it is byte-for-byte one of the arms declared in this module, otherwise
/// `None`. No I/O, no clock, no model, no case folding and no invented label.
/// The labels are distinct, so a match maps to exactly one index. Agreement
/// with [`has_arm`] is exact: `arm_index(l).is_some() == has_arm(l)`.
pub fn arm_index(label: &str) -> Option<usize> {
    precision_labels()
        .iter()
        .position(|&candidate| candidate == label)
}

/// The precision label at a declaration index, when one exists.
///
/// Pure and deterministic: this is exactly the composition
/// `precision_labels().get(index).copied()` — the label comes only from
/// [`precision_labels`], the module's own declared source at that position, so
/// no label is invented, normalized or reordered, and there is no I/O, clock,
/// model or metric. An out-of-range index yields `None`. Each returned label
/// agrees with [`arm_index`]: `arm_label(i).and_then(arm_index) == Some(i)`.
pub fn arm_label(index: usize) -> Option<&'static str> {
    precision_labels().get(index).copied()
}

/// In-range precision-label pairs for a sequence of declaration indices.
///
/// Pure and deterministic: every `index` is mapped through [`arm_label`], the
/// module's own declared source, so a pair is emitted only when that index is
/// in range. Out-of-range indices (including [`usize::MAX`]) are skipped, while
/// the order and duplicates of `indices` are preserved: a repeated in-range
/// index yields a repeated pair. No I/O, no clock, no model and no invented
/// label. Each returned vector is freshly built, so a caller cannot mutate a
/// shared copy.
pub fn arm_pairs(indices: &[usize]) -> Vec<(usize, &'static str)> {
    indices
        .iter()
        .filter_map(|&index| arm_label(index).map(|label| (index, label)))
        .collect()
}

/// Number of precision-label pairs emitted by [`arm_pairs`] for a sequence of
/// declaration indices.
///
/// Pure and deterministic: this is exactly the composition
/// `arm_pairs(indices).len()` — the count comes only from [`arm_pairs`], the
/// module's own declared source, so every in-range index counts once
/// (duplicates included) and every out-of-range index is skipped, with no I/O,
/// no clock, no model and no invented metric.
pub fn arm_total(indices: &[usize]) -> usize {
    arm_pairs(indices).len()
}

/// Number of distinct in-range precision-label indices for a sequence of
/// declaration indices.
///
/// Pure and deterministic: this composes [`arm_pairs`] (the module's own
/// declared source) with first-occurrence deduplication. Every in-range index
/// is counted once no matter how often it repeats, and every out-of-range index
/// is skipped, with no I/O, no clock, no model and no invented metric. The
/// result never exceeds the number of declared arms.
pub fn arm_unique_count(indices: &[usize]) -> usize {
    let mut seen = BTreeSet::new();
    let mut count = 0;
    for (index, _) in arm_pairs(indices) {
        if seen.insert(index) {
            count += 1;
        }
    }
    count
}

/// Precision labels whose declaration index is absent from a sequence of
/// declaration indices.
///
/// Pure and deterministic: an arm is emitted only when its declaration index
/// is not present among the **in-range** entries of `indices`. Out-of-range
/// indices (including [`usize::MAX`]) are skipped, so they can never make an
/// arm look present; a repeated in-range index marks that arm present once and
/// never emits a duplicate row. Rows follow [`precision_labels`] declaration
/// order, and every label comes only from that declared source — no I/O, no
/// clock, no model and no invented label. Each call builds a fresh vector, so
/// a caller cannot mutate a shared copy.
pub fn missing_arms(indices: &[usize]) -> Vec<&'static str> {
    let present: BTreeSet<usize> = indices
        .iter()
        .copied()
        .filter(|&index| arm_label(index).is_some())
        .collect();
    precision_labels()
        .into_iter()
        .enumerate()
        .filter_map(|(index, label)| (!present.contains(&index)).then_some(label))
        .collect()
}

/// Integer percentage of declared arms present in a sequence of declaration
/// indices.
///
/// Pure and deterministic: this composes [`precision_labels`] (the total number
/// of declared arms) with [`missing_arms`] (the declared arms still absent once
/// out-of-range indices are skipped and in-range repeats collapse). The present
/// count is `total - missing`, and the percentage is `present * 100 / total`
/// computed in `u128` so the multiplication cannot overflow. It is `0` when
/// there are no declared arms, clamped to `100`, and never uses I/O, a clock,
/// floats or an invented metric.
pub fn arm_coverage(indices: &[usize]) -> u32 {
    let total = precision_labels().len();
    if total == 0 {
        return 0;
    }
    let present = total.saturating_sub(missing_arms(indices).len());
    let percent = (present as u128) * 100 / (total as u128);
    percent.min(100) as u32
}

/// One-line `coverage=<pct>%` rendering of [`arm_coverage`] for a sequence of
/// declaration indices.
///
/// Pure and deterministic: this is exactly
/// `format!("coverage={}%", arm_coverage(indices))`. The percentage comes only
/// from [`arm_coverage`], the module's own declared source, with no I/O, no
/// clock, no model, no new math and no invented metric. The result never
/// contains a newline.
pub fn render_arm_coverage(indices: &[usize]) -> String {
    format!("coverage={}%", arm_coverage(indices))
}

/// Coarse label for [`arm_coverage`]: `none` at 0%, `full` at 100%, and
/// `partial` for every value in between (1..99%).
///
/// Pure and deterministic: the only input is `indices`, the only source is
/// [`arm_coverage`] (the module's own declared coverage), and the three labels
/// are fixed strings — no I/O, no clock, no model, no new math and no invented
/// metric. Because [`arm_coverage`] is an integer percentage clamped to 0..=100,
/// these three cases are exhaustive and mutually exclusive.
pub fn coverage_label(indices: &[usize]) -> &'static str {
    match arm_coverage(indices) {
        0 => "none",
        100 => "full",
        _ => "partial",
    }
}

/// One-line `coverage: <label>` rendering of [`coverage_label`] for a sequence
/// of declaration indices.
///
/// Pure and deterministic: this is exactly
/// `format!("coverage: {}", coverage_label(indices))`. The label comes only from
/// [`coverage_label`], the module's own declared bucketing of [`arm_coverage`],
/// with no I/O, no clock, no model, no new math and no invented label. It is a
/// deliberately different wire shape from [`render_arm_coverage`]
/// (`coverage=<pct>%`): this line carries the coarse bucket instead of the
/// numeric percentage. The result never contains a newline and is always one
/// of `coverage: none`, `coverage: partial` or `coverage: full`.
pub fn render_coverage_label(indices: &[usize]) -> String {
    format!("coverage: {}", coverage_label(indices))
}

/// One-line `present=<n>/<total> missing=<m> state=<label>` coverage summary
/// for a sequence of declaration indices.
///
/// Pure and deterministic: `present` comes only from [`arm_total`] (the number
/// of in-range pairs, duplicates included), `total` only from
/// [`precision_labels`] (the declared arms), `missing` only from
/// [`missing_arms`] and `state` only from [`coverage_label`] — no I/O, no clock,
/// no new math and no invented label. Because [`arm_total`] counts every
/// in-range entry, `present` can exceed `total` when indices repeat; the two
/// are reported as stored rather than reconciled. Each of the four numbers and
/// the label is carried through verbatim, and the result never contains a
/// newline.
pub fn coverage_summary(indices: &[usize]) -> String {
    format!(
        "present={}/{} missing={} state={}",
        arm_total(indices),
        precision_labels().len(),
        missing_arms(indices).len(),
        coverage_label(indices)
    )
}

/// One count per [`coverage_label`] bucket, as returned by
/// [`coverage_state_count`].
///
/// Pure value snapshot: the three `usize` fields are counts only — no I/O, no
/// clock, no model and no invented label. Each field is named after a real
/// [`coverage_label`] bucket (`none`, `partial`, `full`), carried through
/// verbatim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CoverageStateCounts {
    pub none: usize,
    pub partial: usize,
    pub full: usize,
}

/// Per-state counts of [`coverage_label`] for a sequence of declaration
/// indices.
///
/// Pure and deterministic: the state comes only from [`coverage_label`], the
/// module's own bucketing of [`arm_coverage`] and the value carried in
/// [`coverage_summary`]'s `state=` field, so for a single input slice exactly
/// one bucket is `1` and the other two are `0` — no I/O, no clock, no model,
/// no new math and no invented label. The catch-all arm mirrors
/// [`coverage_label`]'s `partial` bucket, so that invariant holds for every
/// possible label. The returned struct is a plain copyable value, so a caller
/// can sum several results to aggregate states across slices.
pub fn coverage_state_count(indices: &[usize]) -> CoverageStateCounts {
    match coverage_label(indices) {
        "none" => CoverageStateCounts {
            none: 1,
            partial: 0,
            full: 0,
        },
        "full" => CoverageStateCounts {
            none: 0,
            partial: 0,
            full: 1,
        },
        _ => CoverageStateCounts {
            none: 0,
            partial: 1,
            full: 0,
        },
    }
}

/// Total number of bucketed coverage states in one [`CoverageStateCounts`]
/// snapshot.
///
/// Pure and deterministic: the only input is the caller-supplied value snapshot,
/// and the total is the saturating sum of its three real-bucket fields (`none`,
/// `partial`, `full`) — no I/O, no clock, no model and no invented metric. The
/// fields are widened to `u128` before summing so the addition cannot overflow,
/// and the result is clamped to `u32::MAX`, so a corrupt count cannot wrap into
/// a small, plausible-looking total.
pub fn coverage_state_total(counts: &CoverageStateCounts) -> u32 {
    (counts.none as u128)
        .saturating_add(counts.partial as u128)
        .saturating_add(counts.full as u128)
        .min(u32::MAX as u128) as u32
}

impl Experiment {
    /// One-line summary built only from this experiment's stored runs: one
    /// count per real [`Arm`] label. Same purity contract as
    /// [`count_summary_line`] — no I/O, no clock, no model, no invented metric.
    pub fn summary_line(&self) -> String {
        let parts: Vec<(&str, usize)> = Arm::ALL
            .iter()
            .map(|&arm| {
                (
                    arm.as_str(),
                    self.runs.iter().filter(|run| run.arm == arm).count(),
                )
            })
            .collect();
        count_summary_line(&parts)
    }
}

/// The retrieval mode a learned-routing decision can select.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum RouteChoice {
    Lexical,
    Graph,
    Dense,
}

impl RouteChoice {
    pub const ALL: [RouteChoice; 3] =
        [RouteChoice::Lexical, RouteChoice::Graph, RouteChoice::Dense];

    pub fn as_str(self) -> &'static str {
        match self {
            RouteChoice::Lexical => "lexical",
            RouteChoice::Graph => "graph",
            RouteChoice::Dense => "dense",
        }
    }
}

impl fmt::Display for RouteChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A frozen policy: one mode per task type. Derived offline, never updated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RoutingPolicy {
    pub lexical: RouteChoice,
    pub graph: RouteChoice,
    pub dense: RouteChoice,
}

/// Recall@k of a single mode on one query, under the shared budget. Used by
/// the offline policy learner and available to tests for an independent check.
pub fn mode_recall(value: &Fixture, budget: &Budget, item: &Query, choice: RouteChoice) -> f64 {
    let full = mode_ranking(value, item, choice);
    let (packed, _) = pack(&full, value, budget);
    recall_at_k(&packed, &item.relevant)
}

fn mode_ranking(value: &Fixture, item: &Query, choice: RouteChoice) -> Vec<String> {
    match choice {
        RouteChoice::Lexical => bm25_rank(value, item),
        RouteChoice::Graph => graph_rank(value, item),
        RouteChoice::Dense => dense_rank(value, item),
    }
}

fn preferred_choice(kind: TaskKind) -> RouteChoice {
    match kind {
        TaskKind::Lexical => RouteChoice::Lexical,
        TaskKind::Graph => RouteChoice::Graph,
        TaskKind::Dense => RouteChoice::Dense,
    }
}

/// Pick the best mode, breaking exact ties toward the mode named for the task.
fn best_choice(scores: &[(RouteChoice, f64)], kind: TaskKind) -> RouteChoice {
    let preferred = preferred_choice(kind);
    let mut best = scores[0].0;
    let mut best_score = scores[0].1;
    for &(choice, score) in &scores[1..] {
        if score > best_score + EPSILON
            || ((score - best_score).abs() <= EPSILON && choice == preferred)
        {
            best = choice;
            best_score = score;
        }
    }
    best
}

/// Learn a routing policy from the **tuning split only**. There is no runtime
/// feedback path: the returned value is a plain snapshot, and `route` is a
/// read-only lookup. Changing held-out queries cannot change the result.
pub fn learn_policy(value: &Fixture, budget: &Budget) -> RoutingPolicy {
    let mut policy = RoutingPolicy {
        lexical: RouteChoice::Lexical,
        graph: RouteChoice::Graph,
        dense: RouteChoice::Dense,
    };
    for kind in TaskKind::ALL {
        let tuning: Vec<&Query> = value
            .queries
            .iter()
            .filter(|item| item.split == Split::Tuning && item.kind == kind)
            .collect();
        let scores: Vec<(RouteChoice, f64)> = RouteChoice::ALL
            .iter()
            .map(|&choice| {
                let mean = if tuning.is_empty() {
                    0.0
                } else {
                    tuning
                        .iter()
                        .map(|item| mode_recall(value, budget, item, choice))
                        .sum::<f64>()
                        / tuning.len() as f64
                };
                (choice, mean)
            })
            .collect();
        let best = best_choice(&scores, kind);
        match kind {
            TaskKind::Lexical => policy.lexical = best,
            TaskKind::Graph => policy.graph = best,
            TaskKind::Dense => policy.dense = best,
        }
    }
    policy
}

/// Pure lookup into a frozen policy. No online signal is read or written.
pub fn route(policy: &RoutingPolicy, kind: TaskKind) -> RouteChoice {
    match kind {
        TaskKind::Lexical => policy.lexical,
        TaskKind::Graph => policy.graph,
        TaskKind::Dense => policy.dense,
    }
}

fn mean_score(runs: &[&QueryRun], arm: Arm) -> f64 {
    let values: Vec<f64> = runs
        .iter()
        .filter(|run| run.arm == arm)
        .map(|run| run.recall_at_k)
        .collect();
    if values.is_empty() {
        0.0
    } else {
        values.iter().sum::<f64>() / values.len() as f64
    }
}

fn arm_scores(runs: &[&QueryRun]) -> Vec<(Arm, f64)> {
    Arm::ALL
        .iter()
        .map(|&arm| (arm, mean_score(runs, arm)))
        .collect()
}

/// Deterministic best arm: highest mean recall, then fixed priority.
fn best_arm(scores: &[(Arm, f64)]) -> Arm {
    let mut best = scores[0].0;
    let mut best_score = scores[0].1;
    for &(arm, score) in &scores[1..] {
        if score > best_score + EPSILON
            || ((score - best_score).abs() <= EPSILON && arm.priority() > best.priority())
        {
            best = arm;
            best_score = score;
        }
    }
    best
}

/// The decision: a win only when a held-out split exists and the held-out
/// best arm strictly beats the lexical baseline there.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum DecisionVerdict {
    /// A best arm is named from tuning, but no win may be claimed.
    RefusedNoHeldOut { best_on_tuning: Arm },
    /// Held-out confirmation: the named arm beat the lexical baseline.
    Win { arm: Arm, margin: f64 },
    /// Held-out ran, but no arm beat the baseline there.
    NoWin { arm: Arm },
}

impl DecisionVerdict {
    /// True only for a confirmed held-out win.
    pub fn claims_win(&self) -> bool {
        matches!(self, DecisionVerdict::Win { .. })
    }
}

/// A report that names the best arm but never overstates the evidence.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DecisionReport {
    pub fixture_id: String,
    pub fixture_hash: String,
    pub budget: Budget,
    /// The best arm on the tuning split. Always named, even on refusal.
    pub tuning_best: Arm,
    pub tuning_scores: Vec<(Arm, f64)>,
    /// Empty when the fixture has no held-out queries.
    pub held_out_scores: Vec<(Arm, f64)>,
    pub held_out_best: Option<Arm>,
    pub verdict: DecisionVerdict,
    pub summary: String,
}

/// Replay every arm on every query under one shared, equal budget.
///
/// Fusion weights are calibrated from tuning queries only, then frozen before
/// any held-out query is touched. The returned runs are already budget-packed
/// and metric-scored, with per-stage accounting attached.
pub fn run_experiment(value: &Fixture, budget: &Budget) -> Experiment {
    // Calibration sees tuning data only.
    let tuning: Vec<&Query> = value
        .queries
        .iter()
        .filter(|item| item.split == Split::Tuning)
        .collect();
    let lexical_quality = if tuning.is_empty() {
        0.0
    } else {
        tuning
            .iter()
            .map(|item| mode_recall(value, budget, item, RouteChoice::Lexical))
            .sum::<f64>()
            / tuning.len() as f64
    };
    let graph_quality = if tuning.is_empty() {
        0.0
    } else {
        tuning
            .iter()
            .map(|item| mode_recall(value, budget, item, RouteChoice::Graph))
            .sum::<f64>()
            / tuning.len() as f64
    };
    let weights = calibrate_weights(lexical_quality, graph_quality);

    let mut runs = Vec::new();
    for item in &value.queries {
        let lexical = bm25_rank(value, item);
        let graph = graph_rank(value, item);
        let rrf: Vec<String> = rrf_fuse(&[lexical.clone(), graph.clone()], RRF_K)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let weighted: Vec<String> = weighted_fuse(&[lexical.clone(), graph.clone()], &weights)
            .into_iter()
            .map(|(id, _)| id)
            .collect();

        for arm in Arm::ALL {
            let full = match arm {
                Arm::Bm25 => &lexical,
                Arm::Graph => &graph,
                Arm::Rrf => &rrf,
                Arm::WeightedFusion => &weighted,
            };
            let (packed, context_tokens) = pack(full, value, budget);
            let stages = match arm {
                Arm::Bm25 => vec![
                    account(Stage::Lexical, full, tokens_of(value, full)),
                    account(Stage::Budget, &packed, context_tokens),
                ],
                Arm::Graph => vec![
                    account(Stage::Graph, full, tokens_of(value, full)),
                    account(Stage::Budget, &packed, context_tokens),
                ],
                Arm::Rrf | Arm::WeightedFusion => vec![
                    account(Stage::Lexical, &lexical, tokens_of(value, &lexical)),
                    account(Stage::Graph, &graph, tokens_of(value, &graph)),
                    account(Stage::Fusion, full, tokens_of(value, full)),
                    account(Stage::Budget, &packed, context_tokens),
                ],
            };
            let total_tokens = stages.iter().map(|item| item.tokens).sum();
            let final_candidates = packed.len();
            runs.push(QueryRun {
                query_id: item.id.clone(),
                task: item.kind,
                arm,
                split: item.split,
                ranked: packed.clone(),
                context_tokens,
                stages,
                total_tokens,
                final_candidates,
                recall_at_k: recall_at_k(&packed, &item.relevant),
                reciprocal_rank: reciprocal_rank(&packed, &item.relevant),
            });
        }
    }

    Experiment {
        fixture_id: FIXTURE_ID.to_string(),
        fixture_hash: fixture_hash(value),
        budget: *budget,
        weights,
        runs,
    }
}

/// Build a decision report from a replay. A best arm is always named from the
/// tuning split, but a `Win` requires a non-empty held-out split where that
/// story survives; otherwise the report says so in plain language.
pub fn decide(experiment: &Experiment) -> DecisionReport {
    let tuning: Vec<&QueryRun> = experiment
        .runs
        .iter()
        .filter(|run| run.split == Split::Tuning)
        .collect();
    let held_out: Vec<&QueryRun> = experiment
        .runs
        .iter()
        .filter(|run| run.split == Split::HeldOut)
        .collect();

    // An absent split stays absent in the report: do not manufacture four
    // zero-score rows that could be mistaken for a measured held-out result.
    let tuning_scores = if tuning.is_empty() {
        Vec::new()
    } else {
        arm_scores(&tuning)
    };
    let held_out_scores = if held_out.is_empty() {
        Vec::new()
    } else {
        arm_scores(&held_out)
    };
    let tuning_best = if tuning.is_empty() {
        Arm::Bm25
    } else {
        best_arm(&tuning_scores)
    };

    let (held_out_best, verdict, summary) = if held_out.is_empty() {
        (
            None,
            DecisionVerdict::RefusedNoHeldOut {
                best_on_tuning: tuning_best,
            },
            format!(
                "best on tuning is {tuning_best}, but the fixture has no held-out split; \
                 refusing to claim a win from tuning data alone"
            ),
        )
    } else {
        let best = best_arm(&held_out_scores);
        let baseline = mean_score(&held_out, Arm::Bm25);
        let best_score = mean_score(&held_out, best);
        let margin = best_score - baseline;
        let verdict = if margin > EPSILON {
            DecisionVerdict::Win { arm: best, margin }
        } else {
            DecisionVerdict::NoWin { arm: best }
        };
        let summary = format!(
            "held-out best is {best} (mean recall@{} {best_score:.3} vs lexical baseline \
             {baseline:.3}); tuning nominee was {tuning_best}",
            experiment.budget.candidates
        );
        (Some(best), verdict, summary)
    };

    DecisionReport {
        fixture_id: experiment.fixture_id.clone(),
        fixture_hash: experiment.fixture_hash.clone(),
        budget: experiment.budget,
        tuning_best,
        tuning_scores,
        held_out_scores,
        held_out_best,
        verdict,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type CountCase<'a> = (&'a str, Vec<(&'a str, usize)>, String);
    type ExperimentCase<'a> = (&'a str, Vec<Experiment>, Vec<(&'static str, usize)>);
    type PairCase<'a> = (&'a str, Vec<usize>, Vec<(usize, &'static str)>);

    #[test]
    fn count_summary_line_is_exact_for_zero_mixed_and_overflow() {
        let max = usize::MAX;
        let cases: Vec<CountCase<'_>> = vec![
            ("zero", Vec::new(), "0 runs []".to_string()),
            (
                "mixed",
                vec![("bm25", 2), ("graph", 1)],
                "3 runs [bm25=2 graph=1]".to_string(),
            ),
            (
                "overflow",
                vec![("bm25", max), ("graph", max)],
                format!("{max} runs [bm25={max} graph={max}]"),
            ),
        ];
        for (name, parts, expected) in cases {
            let line = count_summary_line(&parts);
            assert_eq!(line, expected, "{name}");
            assert!(!line.contains('\n'), "{name}: a summary must be one line");
        }
    }

    #[test]
    fn count_summary_line_uses_each_real_precision_label() {
        // Recall/precision in this module is always labelled by the mode that
        // produced it. Every real label is passed through verbatim, never
        // renamed or invented.
        let labels = Arm::ALL
            .iter()
            .map(|arm| arm.as_str())
            .chain(TaskKind::ALL.iter().map(|kind| kind.as_str()))
            .chain(RouteChoice::ALL.iter().map(|choice| choice.as_str()))
            .chain(["tuning", "held-out"]);
        for label in labels {
            assert_eq!(
                count_summary_line(&[(label, 7)]),
                format!("7 runs [{label}=7]"),
                "label {label}"
            );
        }
    }

    #[test]
    fn experiment_summary_line_counts_each_real_arm_from_stored_runs() {
        let experiment = run_experiment(&fixture(), &Budget::default());
        assert_eq!(
            experiment.summary_line(),
            "24 runs [bm25=6 rrf=6 weighted-calibrated-fusion=6 graph=6]"
        );
        assert_eq!(experiment.summary_line(), experiment.summary_line());
    }

    #[test]
    fn arm_totals_are_exact_for_empty_single_and_mixed_experiments() {
        let full = run_experiment(&fixture(), &Budget::default());

        // Clone a stored run per chosen arm so a synthetic experiment carries
        // only those arms: zero omission and declaration order are checked,
        // not just the arithmetic.
        fn only_arms(template: &Experiment, arms: &[Arm]) -> Experiment {
            let runs = arms
                .iter()
                .map(|&arm| {
                    let mut run = template.runs[0].clone();
                    run.arm = arm;
                    run
                })
                .collect();
            Experiment {
                runs,
                ..template.clone()
            }
        }

        let cases: Vec<ExperimentCase<'_>> = vec![
            ("empty", Vec::new(), Vec::new()),
            (
                "single",
                vec![full.clone()],
                vec![
                    ("bm25", 6),
                    ("rrf", 6),
                    ("weighted-calibrated-fusion", 6),
                    ("graph", 6),
                ],
            ),
            (
                "mixed",
                vec![
                    only_arms(&full, &[Arm::Bm25, Arm::Rrf, Arm::Graph]),
                    only_arms(&full, &[Arm::Rrf, Arm::WeightedFusion, Arm::WeightedFusion]),
                ],
                vec![
                    ("bm25", 1),
                    ("rrf", 2),
                    ("weighted-calibrated-fusion", 2),
                    ("graph", 1),
                ],
            ),
        ];
        for (name, experiments, expected) in cases {
            let totals = arm_totals(&experiments);
            assert_eq!(totals, expected, "{name}");
            // Labels are real arm labels, never invented and never repeated.
            let distinct: BTreeSet<&str> = totals.iter().map(|&(label, _)| label).collect();
            assert_eq!(distinct.len(), totals.len(), "{name}: duplicate label");
            for &(label, _) in &totals {
                assert!(
                    Arm::ALL.iter().any(|arm| arm.as_str() == label),
                    "{name}: invented label {label}"
                );
            }
        }
    }

    #[test]
    fn arm_totals_reduction_saturates_instead_of_wrapping() {
        let max = usize::MAX;
        let cases: Vec<(&str, Vec<usize>, usize)> = vec![
            ("exact", vec![1, 2, 3], 6),
            ("equal-to-max", vec![max - 1, 1], max),
            ("overflow", vec![max, max, 1], max),
        ];
        for (name, counts, expected) in cases {
            assert_eq!(saturating_total(&counts), expected, "{name}");
        }
    }

    #[test]
    fn task_totals_are_exact_for_empty_single_mixed_and_overflow() {
        let full = run_experiment(&fixture(), &Budget::default());

        // Clone a stored run per chosen task so a synthetic experiment carries
        // only those task kinds: zero omission and declaration order are
        // checked, not just the arithmetic.
        fn only_tasks(template: &Experiment, tasks: &[TaskKind]) -> Experiment {
            let runs = tasks
                .iter()
                .map(|&kind| {
                    let mut run = template.runs[0].clone();
                    run.task = kind;
                    run
                })
                .collect();
            Experiment {
                runs,
                ..template.clone()
            }
        }

        let cases: Vec<ExperimentCase<'_>> = vec![
            ("empty", Vec::new(), Vec::new()),
            (
                "single",
                vec![full.clone()],
                vec![("lexical", 8), ("graph", 8), ("dense", 8)],
            ),
            (
                "mixed",
                vec![
                    only_tasks(
                        &full,
                        &[TaskKind::Lexical, TaskKind::Dense, TaskKind::Dense],
                    ),
                    only_tasks(&full, &[TaskKind::Graph, TaskKind::Graph]),
                ],
                vec![("lexical", 1), ("graph", 2), ("dense", 2)],
            ),
        ];
        for (name, experiments, expected) in cases {
            let totals = task_totals(&experiments);
            assert_eq!(totals, expected, "{name}");
            // Labels are real task labels, never invented and never repeated.
            let distinct: BTreeSet<&str> = totals.iter().map(|&(label, _)| label).collect();
            assert_eq!(distinct.len(), totals.len(), "{name}: duplicate label");
            for &(label, _) in &totals {
                assert!(
                    TaskKind::ALL.iter().any(|kind| kind.as_str() == label),
                    "{name}: invented label {label}"
                );
            }
        }

        // A task count cannot realistically reach usize::MAX through real
        // runs, so the saturation path is exercised at the shared reduction
        // that task_totals folds its per-experiment counts through.
        let max = usize::MAX;
        let overflow_cases: Vec<(&str, Vec<usize>, usize)> = vec![
            ("exact", vec![2, 3, 3], 8),
            ("equal-to-max", vec![max - 1, 1], max),
            ("overflow", vec![max, max, 1], max),
        ];
        for (name, counts, expected) in overflow_cases {
            assert_eq!(saturating_total(&counts), expected, "{name}");
        }
    }

    #[test]
    fn route_totals_are_exact_for_empty_single_mixed_and_overflow() {
        let full = run_experiment(&fixture(), &Budget::default());

        // The frozen policy names one mode per task type, so a synthetic run's
        // route is determined by its stored task. Clone a stored run per chosen
        // route so zero omission and declaration order are checked, not just
        // the arithmetic.
        fn task_for_choice(choice: RouteChoice) -> TaskKind {
            match choice {
                RouteChoice::Lexical => TaskKind::Lexical,
                RouteChoice::Graph => TaskKind::Graph,
                RouteChoice::Dense => TaskKind::Dense,
            }
        }

        fn only_routes(template: &Experiment, choices: &[RouteChoice]) -> Experiment {
            let runs = choices
                .iter()
                .map(|&choice| {
                    let mut run = template.runs[0].clone();
                    run.task = task_for_choice(choice);
                    run
                })
                .collect();
            Experiment {
                runs,
                ..template.clone()
            }
        }

        let cases: Vec<ExperimentCase<'_>> = vec![
            ("empty", Vec::new(), Vec::new()),
            (
                "single",
                vec![full.clone()],
                vec![("lexical", 8), ("graph", 8), ("dense", 8)],
            ),
            (
                "mixed",
                vec![
                    only_routes(
                        &full,
                        &[RouteChoice::Lexical, RouteChoice::Dense, RouteChoice::Dense],
                    ),
                    only_routes(&full, &[RouteChoice::Graph, RouteChoice::Graph]),
                ],
                vec![("lexical", 1), ("graph", 2), ("dense", 2)],
            ),
        ];
        for (name, experiments, expected) in cases {
            let totals = route_totals(&experiments);
            assert_eq!(totals, expected, "{name}");
            // Labels are real route labels, never invented and never repeated.
            let distinct: BTreeSet<&str> = totals.iter().map(|&(label, _)| label).collect();
            assert_eq!(distinct.len(), totals.len(), "{name}: duplicate label");
            for &(label, _) in &totals {
                assert!(
                    RouteChoice::ALL
                        .iter()
                        .any(|choice| choice.as_str() == label),
                    "{name}: invented label {label}"
                );
            }
        }

        // A route count cannot realistically reach usize::MAX through real
        // runs, so the saturation path is exercised at the shared reduction
        // that route_totals folds its per-experiment counts through.
        let max = usize::MAX;
        let overflow_cases: Vec<(&str, Vec<usize>, usize)> = vec![
            ("exact", vec![2, 3, 3], 8),
            ("equal-to-max", vec![max - 1, 1], max),
            ("overflow", vec![max, max, 1], max),
        ];
        for (name, counts, expected) in overflow_cases {
            assert_eq!(saturating_total(&counts), expected, "{name}");
        }
    }

    #[test]
    fn run_count_is_exact_for_empty_single_mixed_and_overflow() {
        let full = run_experiment(&fixture(), &Budget::default());

        // Clone stored runs so a synthetic experiment carries only a chosen
        // number of runs; the total must be the sum of the stored lengths.
        fn with_run_count(template: &Experiment, count: usize) -> Experiment {
            let runs = (0..count).map(|_| template.runs[0].clone()).collect();
            Experiment {
                runs,
                ..template.clone()
            }
        }

        let cases: Vec<(&str, Vec<Experiment>, usize)> = vec![
            ("empty", Vec::new(), 0),
            ("single", vec![full.clone()], full.runs.len()),
            (
                "mixed",
                vec![
                    with_run_count(&full, 3),
                    with_run_count(&full, 5),
                    with_run_count(&full, 0),
                ],
                8,
            ),
        ];
        for (name, experiments, expected) in cases {
            assert_eq!(run_count(&experiments), expected, "{name}");
        }

        // A run count cannot realistically reach usize::MAX through stored
        // runs, so the saturation path is exercised at the shared reduction
        // that run_count folds its per-experiment counts through.
        let max = usize::MAX;
        let overflow_cases: Vec<(&str, Vec<usize>, usize)> = vec![
            ("exact", vec![2, 3, 3], 8),
            ("equal-to-max", vec![max - 1, 1], max),
            ("overflow", vec![max, max, 1], max),
        ];
        for (name, counts, expected) in overflow_cases {
            assert_eq!(saturating_total(&counts), expected, "{name}");
        }
    }

    #[test]
    fn experiment_count_is_exact_for_empty_single_mixed_and_large() {
        let full = run_experiment(&fixture(), &Budget::default());

        // Clone a stored experiment, optionally emptied of runs, so a slice
        // can mix full and zero-run experiments. The count is the number of
        // experiments — including zero-run ones — not the number of runs.
        fn without_runs(template: &Experiment) -> Experiment {
            Experiment {
                runs: Vec::new(),
                ..template.clone()
            }
        }

        let cases: Vec<(&str, Vec<Experiment>, usize)> = vec![
            ("empty", Vec::new(), 0),
            ("single", vec![full.clone()], 1),
            (
                "mixed",
                vec![
                    full.clone(),
                    without_runs(&full),
                    without_runs(&full),
                    full.clone(),
                ],
                4,
            ),
            (
                "large",
                (0..10_000).map(|_| without_runs(&full)).collect(),
                10_000,
            ),
        ];
        for (name, experiments, expected) in cases {
            assert_eq!(experiment_count(&experiments), expected, "{name}");
            // Counting experiments must equal the slice's own length, whatever
            // number of runs each experiment happens to hold.
            assert_eq!(
                experiment_count(&experiments),
                experiments.len(),
                "{name}: must equal the slice length"
            );
        }
    }

    #[test]
    fn precision_labels_are_exact_and_sourced_from_real_arms() {
        // This module has no Precision type; precision is labelled by the arm
        // that produced it, so Arm::ALL / Arm::as_str is the only real source.
        let declared: Vec<&'static str> = Arm::ALL.iter().map(|&arm| arm.as_str()).collect();
        let cases: Vec<(&str, Vec<&'static str>)> = vec![
            (
                "exact-list",
                vec!["bm25", "rrf", "weighted-calibrated-fusion", "graph"],
            ),
            ("declaration-order", declared.clone()),
        ];
        for (name, expected) in cases {
            let labels = precision_labels();
            assert_eq!(labels, expected, "{name}");
            // Every label must be a real arm label, never invented or repeated.
            let distinct: BTreeSet<&str> = labels.iter().copied().collect();
            assert_eq!(distinct.len(), labels.len(), "{name}: duplicate label");
            for label in labels {
                assert!(
                    Arm::ALL.iter().any(|arm| arm.as_str() == label),
                    "{name}: invented label {label}"
                );
            }
        }
    }

    #[test]
    fn precision_labels_return_a_fresh_vector_each_call() {
        let mut first = precision_labels();
        first[0] = "mutated";
        first.push("invented");
        let second = precision_labels();
        assert_eq!(
            second,
            vec!["bm25", "rrf", "weighted-calibrated-fusion", "graph"]
        );
        // Distinct heap allocations prove each call owns its own vector, so a
        // caller mutating one result cannot corrupt a later one.
        let third = precision_labels();
        assert_ne!(first.as_ptr(), third.as_ptr(), "must be a fresh vector");
    }

    #[test]
    fn has_arm_is_case_sensitive_exact_membership() {
        // Table-driven: only the four real precision labels are accepted. Every
        // other spelling — unknown text, blank/whitespace, case variants and
        // near-misses — is rejected. Membership comes from precision_labels(),
        // the module's own declared source, with no normalization, I/O or clock.
        let cases: Vec<(&str, bool)> = vec![
            ("bm25", true),
            ("rrf", true),
            ("weighted-calibrated-fusion", true),
            ("graph", true),
            ("unknown", false),
            ("", false),
            (" ", false),
            ("BM25", false),
            ("RRF", false),
            ("Weighted-Calibrated-Fusion", false),
            ("Graph", false),
            ("bm25 ", false),
            (" bm25", false),
        ];
        for &(label, expected) in &cases {
            assert_eq!(has_arm(label), expected, "label {label:?}");
        }
        // Cross-check every real label against the declared source so the table
        // cannot silently drift from precision_labels().
        for label in precision_labels() {
            assert!(has_arm(label), "real label {label} must be accepted");
        }
    }

    #[test]
    fn arm_index_is_exact_case_sensitive_declaration_index() {
        // Table-driven: the four real precision labels map to their declaration
        // index in precision_labels(); every other spelling — unknown text,
        // blank/whitespace, case variants and near-misses — maps to None. The
        // index comes only from precision_labels(), the module's own declared
        // source, with no normalization, I/O or clock.
        let cases: Vec<(&str, Option<usize>)> = vec![
            ("bm25", Some(0)),
            ("rrf", Some(1)),
            ("weighted-calibrated-fusion", Some(2)),
            ("graph", Some(3)),
            ("unknown", None),
            ("", None),
            (" ", None),
            ("   ", None),
            ("BM25", None),
            ("RRF", None),
            ("Weighted-Calibrated-Fusion", None),
            ("Graph", None),
            ("bm25 ", None),
            (" bm25", None),
        ];
        for &(label, expected) in &cases {
            assert_eq!(arm_index(label), expected, "label {label:?}");
        }
    }

    #[test]
    fn arm_index_agrees_with_has_arm() {
        // A label has an index exactly when has_arm accepts it; the two helpers
        // are two views of the same declared source.
        let cases: Vec<&str> = vec![
            "bm25",
            "rrf",
            "weighted-calibrated-fusion",
            "graph",
            "unknown",
            "",
            " ",
            "BM25",
            "RRF",
            "Graph",
            "bm25 ",
        ];
        for label in cases {
            assert_eq!(
                arm_index(label).is_some(),
                has_arm(label),
                "label {label:?}"
            );
        }
        // Every real label resolves to its own declaration index, and the
        // indices are exactly the declared positions 0..labels.len().
        let labels = precision_labels();
        let mut indices: Vec<usize> = labels
            .iter()
            .map(|&label| arm_index(label).expect("real label must have an index"))
            .collect();
        indices.sort_unstable();
        assert_eq!(indices, (0..labels.len()).collect::<Vec<_>>());
    }

    #[test]
    fn arm_label_is_exact_for_all_real_indices_and_out_of_range() {
        // Table-driven: each real declaration index maps to exactly that arm's
        // label, and every index past the end — including usize::MAX — is None.
        // The label comes only from precision_labels().get(index).copied().
        let cases: Vec<(usize, Option<&'static str>)> = vec![
            (0, Some("bm25")),
            (1, Some("rrf")),
            (2, Some("weighted-calibrated-fusion")),
            (3, Some("graph")),
            (4, None),
            (5, None),
            (usize::MAX, None),
        ];
        for &(index, expected) in &cases {
            assert_eq!(arm_label(index), expected, "index {index}");
        }
        // Cross-check the table against the declared source so it cannot drift:
        // every declared position resolves to its own label, and the first
        // index past the end has no label.
        let labels = precision_labels();
        for (index, &label) in labels.iter().enumerate() {
            assert_eq!(arm_label(index), Some(label), "declared index {index}");
        }
        assert_eq!(arm_label(labels.len()), None, "first out-of-range index");
    }

    #[test]
    fn arm_label_agrees_with_arm_index() {
        // arm_label and arm_index are inverse views of the same declared source:
        // a real label round-trips label -> index -> label, and its declaration
        // index round-trips index -> label -> index.
        let labels = precision_labels();
        for (index, &label) in labels.iter().enumerate() {
            assert_eq!(
                arm_index(label).and_then(arm_label),
                Some(label),
                "label {label}"
            );
            assert_eq!(
                arm_label(index).and_then(arm_index),
                Some(index),
                "index {index}"
            );
        }
        // A non-label has no index to label, and an out-of-range index has no
        // label to index; both directions stay None.
        for label in ["unknown", "", " ", "BM25", "Graph", "bm25 "] {
            assert_eq!(
                arm_index(label).and_then(arm_label),
                None,
                "label {label:?}"
            );
        }
        for index in [labels.len(), labels.len() + 1, usize::MAX] {
            assert_eq!(arm_label(index).and_then(arm_index), None, "index {index}");
        }
    }

    #[test]
    fn arm_pairs_is_exact_for_empty_valid_mixed_all_invalid_and_duplicates() {
        // Table-driven: each input slice maps through arm_label() only for
        // in-range indices. Out-of-range indices are skipped while order and
        // duplicates are preserved, so a repeated in-range index appears more
        // than once in the output. Labels come only from the declared source —
        // no I/O, no clock, no model and no invented label.
        let cases: Vec<PairCase<'_>> = vec![
            ("empty", Vec::new(), Vec::new()),
            (
                "valid",
                vec![0, 1, 2, 3],
                vec![
                    (0, "bm25"),
                    (1, "rrf"),
                    (2, "weighted-calibrated-fusion"),
                    (3, "graph"),
                ],
            ),
            (
                "mixed",
                vec![3, 0, 4, 1, usize::MAX, 2],
                vec![
                    (3, "graph"),
                    (0, "bm25"),
                    (1, "rrf"),
                    (2, "weighted-calibrated-fusion"),
                ],
            ),
            ("all-invalid", vec![4, 5, 99, usize::MAX], Vec::new()),
            (
                "duplicates",
                vec![1, 1, 0, 1, 4, 4, 0],
                vec![(1, "rrf"), (1, "rrf"), (0, "bm25"), (1, "rrf"), (0, "bm25")],
            ),
        ];
        for (name, indices, expected) in cases {
            let pairs = arm_pairs(&indices);
            assert_eq!(pairs, expected, "{name}");
            // Every emitted label must be the real label at that index, and
            // no pair may carry an invented label.
            for &(index, label) in &pairs {
                assert_eq!(arm_label(index), Some(label), "{name}: index {index}");
                assert!(has_arm(label), "{name}: invented label {label}");
            }
            // Exactly the in-range indices survive: none skipped, none added.
            // Order and duplicates are already pinned by the exact equality.
            let in_range = indices.iter().filter(|&&i| arm_label(i).is_some()).count();
            assert_eq!(pairs.len(), in_range, "{name}: in-range index count");
        }

        // The result is a fresh vector per call: mutating one result cannot
        // corrupt a later one.
        let mut first = arm_pairs(&[0, 1]);
        first[0] = (99, "invented");
        assert_eq!(
            arm_pairs(&[0, 1]),
            vec![(0, "bm25"), (1, "rrf")],
            "must be a fresh vector"
        );
    }

    #[test]
    fn arm_total_is_exact_for_empty_valid_mixed_duplicates_and_all_invalid() {
        // Table-driven: arm_total is exactly arm_pairs(...).len(), so it counts
        // the surviving (in-range) pairs — duplicates included, out-of-range
        // skipped. Every case is cross-checked against arm_pairs so the table
        // cannot drift from the declared source; no I/O, clock or model.
        let cases: Vec<(&str, Vec<usize>, usize)> = vec![
            ("empty", Vec::new(), 0),
            ("valid", vec![0, 1, 2, 3], 4),
            ("mixed", vec![3, 0, 4, 1, usize::MAX, 2], 4),
            ("duplicates", vec![1, 1, 0, 1, 4, 4, 0], 5),
            ("all-invalid", vec![4, 5, 99, usize::MAX], 0),
        ];
        for (name, indices, expected) in cases {
            let total = arm_total(&indices);
            assert_eq!(total, expected, "{name}");
            assert_eq!(total, arm_pairs(&indices).len(), "{name}: composition");
        }

        // Boundary: every declared index counts once; appending indices past
        // the end (including usize::MAX) contributes nothing.
        let labels = precision_labels();
        let all: Vec<usize> = (0..labels.len()).collect();
        assert_eq!(arm_total(&all), labels.len());
        let mut with_invalid = all;
        with_invalid.push(labels.len());
        with_invalid.push(usize::MAX);
        assert_eq!(arm_total(&with_invalid), labels.len());
    }

    #[test]
    fn arm_unique_count_is_exact_for_empty_valid_mixed_duplicates_and_all_invalid() {
        // Table-driven: arm_unique_count composes arm_pairs() with
        // first-occurrence deduplication, so it counts each distinct in-range
        // index once. Out-of-range indices are skipped; repeats of an in-range
        // index collapse to one. Every case is cross-checked against the
        // declared source so the table cannot drift; no I/O, clock or model.
        let cases: Vec<(&str, Vec<usize>, usize)> = vec![
            ("empty", Vec::new(), 0),
            ("valid", vec![0, 1, 2, 3], 4),
            ("mixed", vec![3, 0, 4, 1, usize::MAX, 2], 4),
            ("duplicates", vec![1, 1, 0, 1, 4, 4, 0], 2),
            ("all-invalid", vec![4, 5, 99, usize::MAX], 0),
        ];
        for (name, indices, expected) in cases {
            let unique = arm_unique_count(&indices);
            assert_eq!(unique, expected, "{name}");
            // Independent cross-check: the distinct in-range indices are
            // exactly the indices arm_pairs() emits, deduplicated.
            let distinct: BTreeSet<usize> = arm_pairs(&indices)
                .into_iter()
                .map(|(index, _)| index)
                .collect();
            assert_eq!(unique, distinct.len(), "{name}: distinct in-range indices");
            // Counting distinct can never exceed counting every pair.
            assert!(unique <= arm_total(&indices), "{name}: bound by arm_total");
        }

        // Boundary: all declared indices count once, and appending invalid
        // indices (including usize::MAX) cannot raise the distinct count, which
        // never exceeds the number of declared arms.
        let labels = precision_labels();
        let all: Vec<usize> = (0..labels.len()).collect();
        assert_eq!(arm_unique_count(&all), labels.len());
        let mut with_invalid = all;
        with_invalid.push(labels.len());
        with_invalid.push(usize::MAX);
        assert_eq!(arm_unique_count(&with_invalid), labels.len());
        assert!(arm_unique_count(&with_invalid) <= labels.len());
    }

    #[test]
    fn missing_arms_is_exact_for_empty_all_present_partial_duplicates_and_invalid_only() {
        // Table-driven: an arm is missing exactly when its declaration index is
        // absent from the in-range indices. Out-of-range indices are skipped,
        // repeats mark an arm present once, and rows follow precision_labels()
        // declaration order with no invented or duplicate label.
        let all: Vec<usize> = (0..precision_labels().len()).collect();
        let all_labels = vec!["bm25", "rrf", "weighted-calibrated-fusion", "graph"];
        let cases: Vec<(&str, Vec<usize>, Vec<&'static str>)> = vec![
            ("empty", Vec::new(), all_labels.clone()),
            ("all-present", all.clone(), Vec::new()),
            ("partial", vec![0, 2], vec!["rrf", "graph"]),
            (
                "duplicates",
                vec![1, 1, 3, 3, 1],
                vec!["bm25", "weighted-calibrated-fusion"],
            ),
            (
                "invalid-only",
                vec![4, 5, 99, usize::MAX],
                all_labels.clone(),
            ),
        ];
        for (name, indices, expected) in cases {
            let missing = missing_arms(&indices);
            assert_eq!(missing, expected, "{name}");
            // Independent cross-check against arm_pairs(): the present indices
            // are exactly the distinct in-range ones it emits, so the result
            // must be the declared labels at every other declared position.
            let present: BTreeSet<usize> = arm_pairs(&indices)
                .into_iter()
                .map(|(index, _)| index)
                .collect();
            let from_source: Vec<&'static str> = precision_labels()
                .into_iter()
                .enumerate()
                .filter_map(|(index, label)| (!present.contains(&index)).then_some(label))
                .collect();
            assert_eq!(missing, from_source, "{name}: declared source");
            // No invented or duplicated label, and the two views partition all
            // declared arms: present + missing == every declared label once.
            let distinct: BTreeSet<&str> = missing.iter().copied().collect();
            assert_eq!(distinct.len(), missing.len(), "{name}: duplicate label");
            for label in &missing {
                assert!(has_arm(label), "{name}: invented label {label}");
            }
            assert_eq!(
                missing.len() + arm_unique_count(&indices),
                precision_labels().len(),
                "{name}: present + missing == declared"
            );
        }

        // Fresh vector per call: mutating one result cannot corrupt another.
        let mut first = missing_arms(&[0]);
        first[0] = "mutated";
        first.push("invented");
        assert_eq!(
            missing_arms(&[0]),
            vec!["rrf", "weighted-calibrated-fusion", "graph"],
            "must be a fresh vector"
        );
        let second = missing_arms(&[0]);
        assert_ne!(first.as_ptr(), second.as_ptr(), "must be a fresh vector");
    }

    #[test]
    fn arm_coverage_is_exact_for_empty_all_partial_duplicates_and_invalid_only() {
        // Table-driven: coverage is present/declared as an integer percent,
        // composed only from precision_labels() and missing_arms(). Out-of-range
        // indices are skipped, in-range repeats count once, and every case is
        // cross-checked against the two source helpers so the table cannot drift.
        // No I/O, clock, floats or invented metric.
        let all: Vec<usize> = (0..precision_labels().len()).collect();
        let cases: Vec<(&str, Vec<usize>, u32)> = vec![
            ("empty", Vec::new(), 0),
            ("all-present", all.clone(), 100),
            ("partial", vec![0, 2], 50),
            ("single", vec![1], 25),
            ("three", vec![0, 1, 3], 75),
            ("duplicates", vec![1, 1, 3, 3, 1], 50),
            ("invalid-only", vec![4, 5, 99, usize::MAX], 0),
        ];
        for (name, indices, expected) in cases {
            let coverage = arm_coverage(&indices);
            assert_eq!(coverage, expected, "{name}");
            assert!(coverage <= 100, "{name}: clamped to 100");
            // Independent cross-check: present arms are the complement of
            // missing_arms() over the total declared by precision_labels().
            let total = precision_labels().len();
            let present = total - missing_arms(&indices).len();
            let from_source = ((present as u128) * 100 / total as u128).min(100) as u32;
            assert_eq!(coverage, from_source, "{name}: composition");
            // Present arms equal the distinct in-range indices, so the same
            // percentage must come from that independent reduction.
            assert_eq!(
                coverage,
                (arm_unique_count(&indices) as u128 * 100 / total as u128).min(100) as u32,
                "{name}: via unique count"
            );
        }

        // More distinct present arms never lowers coverage, and appending
        // invalid indices cannot change it.
        let mut ordered = Vec::new();
        for count in 0..=all.len() {
            let coverage = arm_coverage(&all[..count]);
            assert!(coverage <= 100);
            assert!(
                coverage >= ordered.last().copied().unwrap_or(0),
                "monotonic"
            );
            ordered.push(coverage);
            let mut with_invalid = all[..count].to_vec();
            with_invalid.push(usize::MAX);
            assert_eq!(arm_coverage(&with_invalid), coverage, "invalid is inert");
        }
        assert_eq!(ordered, vec![0, 25, 50, 75, 100]);
    }

    #[test]
    fn render_arm_coverage_is_exact_for_empty_all_partial_duplicates_and_invalid_only() {
        // Table-driven: the rendered line is exactly "coverage=<pct>%" where the
        // percentage comes only from arm_coverage(), the module's own declared
        // source. No I/O, clock, new math or invented metric; every result is a
        // single line.
        let all: Vec<usize> = (0..precision_labels().len()).collect();
        let cases: Vec<(&str, Vec<usize>, &str)> = vec![
            ("empty", Vec::new(), "coverage=0%"),
            ("all", all.clone(), "coverage=100%"),
            ("partial", vec![0, 2], "coverage=50%"),
            ("duplicates", vec![1, 1, 3, 3, 1], "coverage=50%"),
            ("invalid-only", vec![4, 5, 99, usize::MAX], "coverage=0%"),
        ];
        for (name, indices, expected) in cases {
            let line = render_arm_coverage(&indices);
            assert_eq!(line, expected, "{name}");
            assert!(!line.contains('\n'), "{name}: must be one line");
            assert_eq!(
                line,
                format!("coverage={}%", arm_coverage(&indices)),
                "{name}: composition"
            );
        }
    }

    #[test]
    fn coverage_label_is_exact_for_empty_all_partial_duplicates_and_invalid_only() {
        // Table-driven: the label is a three-way bucketing of arm_coverage():
        // "none" at 0%, "full" at 100%, "partial" for 1..99%. The percentage
        // comes only from arm_coverage(), the module's own declared source, so
        // there is no I/O, clock, new math or invented metric.
        let all: Vec<usize> = (0..precision_labels().len()).collect();
        let cases: Vec<(&str, Vec<usize>, &'static str)> = vec![
            ("empty", Vec::new(), "none"),
            ("all", all.clone(), "full"),
            ("partial", vec![0, 2], "partial"),
            ("duplicates", vec![1, 1, 3, 3, 1], "partial"),
            ("invalid-only", vec![4, 5, 99, usize::MAX], "none"),
        ];
        for (name, indices, expected) in cases {
            let label = coverage_label(&indices);
            assert_eq!(label, expected, "{name}");
            // The label must be one of the three declared buckets, and it must
            // agree exactly with the coverage that produced it.
            assert!(
                matches!(label, "none" | "partial" | "full"),
                "{name}: invented label {label}"
            );
            let pct = arm_coverage(&indices);
            assert!(pct <= 100, "{name}: coverage clamped");
            let from_source = match pct {
                0 => "none",
                100 => "full",
                _ => "partial",
            };
            assert_eq!(label, from_source, "{name}: composition");
        }

        // Walking every distinct coverage value in arm_coverage's real range
        // pins the boundaries: only 0% is "none", only 100% is "full", and
        // every value in 1..99 is "partial". No coverage math is re-derived.
        let total = precision_labels().len();
        let mut none_count = 0usize;
        let mut full_count = 0usize;
        for count in 0..=total {
            let label = coverage_label(&all[..count]);
            let pct = arm_coverage(&all[..count]);
            match label {
                "none" => {
                    assert_eq!(pct, 0, "none only at 0%");
                    none_count += 1;
                }
                "full" => {
                    assert_eq!(pct, 100, "full only at 100%");
                    full_count += 1;
                }
                "partial" => assert!((1..100).contains(&pct), "partial only at 1..99%"),
                other => panic!("invented label {other}"),
            }
        }
        assert_eq!(none_count, 1, "exactly one 0% point");
        assert_eq!(full_count, 1, "exactly one 100% point");
    }

    #[test]
    fn render_coverage_label_is_exact_for_empty_all_partial_duplicates_and_invalid_only() {
        // Table-driven: the rendered line is exactly "coverage: <label>" where
        // the label comes only from coverage_label(), the module's own declared
        // bucketing of arm_coverage(). This is a distinct wire shape from
        // render_arm_coverage() ("coverage=<pct>%"): it carries the coarse
        // bucket, not the number. No I/O, clock, new math or invented label;
        // every result is a single line.
        let all: Vec<usize> = (0..precision_labels().len()).collect();
        let cases: Vec<(&str, Vec<usize>, &str)> = vec![
            ("empty", Vec::new(), "coverage: none"),
            ("all", all.clone(), "coverage: full"),
            ("partial", vec![0, 2], "coverage: partial"),
            ("duplicates", vec![1, 1, 3, 3, 1], "coverage: partial"),
            ("invalid-only", vec![4, 5, 99, usize::MAX], "coverage: none"),
        ];
        for (name, indices, expected) in cases {
            let line = render_coverage_label(&indices);
            assert_eq!(line, expected, "{name}");
            assert!(!line.contains('\n'), "{name}: must be one line");
            // Composition: the line is exactly the formatting of the declared
            // bucket, so the table cannot drift from coverage_label().
            assert_eq!(
                line,
                format!("coverage: {}", coverage_label(&indices)),
                "{name}: composition"
            );
            // The bucket word is one of the three declared labels, never an
            // invented one, and the line is not the numeric wire shape.
            let label = coverage_label(&indices);
            assert!(
                matches!(label, "none" | "partial" | "full"),
                "{name}: invented label {label}"
            );
            assert_ne!(
                line,
                render_arm_coverage(&indices),
                "{name}: distinct from the numeric rendering"
            );
        }
    }

    #[test]
    fn coverage_summary_is_exact_for_empty_all_partial_duplicates_and_invalid_only() {
        // Table-driven: the line is exactly
        // "present=<n>/<total> missing=<m> state=<label>", with n from arm_total(),
        // total from precision_labels(), m from missing_arms().len() and the
        // label from coverage_label(). No I/O, clock, new math or invented label;
        // every result is a single line. Duplicates are counted by arm_total(),
        // so `present` may exceed `total` while `missing` stays distinct-aware.
        let all: Vec<usize> = (0..precision_labels().len()).collect();
        let total = precision_labels().len();
        let cases: Vec<(&str, Vec<usize>, &str)> = vec![
            ("empty", Vec::new(), "present=0/4 missing=4 state=none"),
            ("all", all.clone(), "present=4/4 missing=0 state=full"),
            ("partial", vec![0, 2], "present=2/4 missing=2 state=partial"),
            (
                "duplicates",
                vec![1, 1, 3, 3, 1],
                "present=5/4 missing=2 state=partial",
            ),
            (
                "invalid-only",
                vec![4, 5, 99, usize::MAX],
                "present=0/4 missing=4 state=none",
            ),
        ];
        for (name, indices, expected) in cases {
            let line = coverage_summary(&indices);
            assert_eq!(line, expected, "{name}");
            assert!(!line.contains('\n'), "{name}: must be one line");
            // Composition: the line is exactly the formatting of the three
            // declared helpers plus the declared total, so the table cannot
            // drift from them.
            assert_eq!(
                line,
                format!(
                    "present={}/{} missing={} state={}",
                    arm_total(&indices),
                    total,
                    missing_arms(&indices).len(),
                    coverage_label(&indices)
                ),
                "{name}: composition"
            );
            // Hard-code the declared total in the table expectations so a seed
            // change cannot silently pass: the `total` field must be the real
            // declared arm count, and `missing` must be distinct-aware.
            assert_eq!(total, 4, "{name}: declared arm count");
            assert_eq!(
                missing_arms(&indices).len() + arm_unique_count(&indices),
                total,
                "{name}: present + missing == declared"
            );
            assert!(
                matches!(coverage_label(&indices), "none" | "partial" | "full"),
                "{name}: invented state label"
            );
        }
    }

    #[test]
    fn coverage_state_count_is_exact_for_empty_all_partial_duplicates_and_invalid_only() {
        // Table-driven: for a single input slice exactly one bucket is 1 and the
        // other two are 0, and that bucket is the one named by coverage_label()
        // (the `state=` field of coverage_summary()). Out-of-range indices are
        // skipped by arm_coverage(), so an invalid-only slice is "none"; in-range
        // repeats do not create a new state, so a duplicate-heavy slice stays
        // "partial". No I/O, clock, new math or invented label.
        let all: Vec<usize> = (0..precision_labels().len()).collect();
        let cases: Vec<(&str, Vec<usize>, CoverageStateCounts)> = vec![
            (
                "empty",
                Vec::new(),
                CoverageStateCounts {
                    none: 1,
                    partial: 0,
                    full: 0,
                },
            ),
            (
                "all",
                all.clone(),
                CoverageStateCounts {
                    none: 0,
                    partial: 0,
                    full: 1,
                },
            ),
            (
                "partial",
                vec![0, 2],
                CoverageStateCounts {
                    none: 0,
                    partial: 1,
                    full: 0,
                },
            ),
            (
                "duplicates",
                vec![1, 1, 3, 3, 1],
                CoverageStateCounts {
                    none: 0,
                    partial: 1,
                    full: 0,
                },
            ),
            (
                "invalid-only",
                vec![4, 5, 99, usize::MAX],
                CoverageStateCounts {
                    none: 1,
                    partial: 0,
                    full: 0,
                },
            ),
        ];
        for (name, indices, expected) in cases {
            let counts = coverage_state_count(&indices);
            assert_eq!(counts, expected, "{name}");
            // The three buckets partition exactly one for every input slice.
            assert_eq!(counts.none + counts.partial + counts.full, 1, "{name}");
            // Composition with both declared sources: coverage_label() and the
            // summary's `state=` field must name the one set bucket.
            let label = coverage_label(&indices);
            assert!(
                matches!(label, "none" | "partial" | "full"),
                "{name}: invented label {label}"
            );
            assert_eq!(counts.none, usize::from(label == "none"), "{name}: none");
            assert_eq!(
                counts.partial,
                usize::from(label == "partial"),
                "{name}: partial"
            );
            assert_eq!(counts.full, usize::from(label == "full"), "{name}: full");
            let state = coverage_summary(&indices)
                .split("state=")
                .nth(1)
                .expect("state field present")
                .to_string();
            assert_eq!(state, label, "{name}: summary state field");
        }
    }

    #[test]
    fn coverage_state_counts_aggregate_across_slices_and_are_value_snapshots() {
        // The struct is a plain snapshot: summing several single-slice results
        // gives one count per real state across all slices, so the helper is a
        // composable building block rather than a stateful accumulator.
        let all: Vec<usize> = (0..precision_labels().len()).collect();
        let slices: Vec<Vec<usize>> = vec![
            Vec::new(),  // none
            all.clone(), // full
            vec![0, 2],  // partial
            vec![0, 2],  // partial
            vec![4, 5],  // none
        ];
        let mut sum = CoverageStateCounts {
            none: 0,
            partial: 0,
            full: 0,
        };
        for indices in &slices {
            let counts = coverage_state_count(indices);
            assert_eq!(counts.none + counts.partial + counts.full, 1);
            sum.none += counts.none;
            sum.partial += counts.partial;
            sum.full += counts.full;
        }
        assert_eq!(
            sum,
            CoverageStateCounts {
                none: 2,
                partial: 2,
                full: 1,
            }
        );
        assert_eq!(sum.none + sum.partial + sum.full, slices.len());

        // Walking every declared prefix pins the bucket boundaries against the
        // real coverage values: only the empty prefix is "none", only the full
        // prefix is "full", and the in-between prefixes are "partial".
        let mut seen = CoverageStateCounts {
            none: 0,
            partial: 0,
            full: 0,
        };
        for count in 0..=all.len() {
            let counts = coverage_state_count(&all[..count]);
            assert_eq!(
                counts.none + counts.partial + counts.full,
                1,
                "prefix {count}"
            );
            match coverage_label(&all[..count]) {
                "none" => assert_eq!(counts.none, 1, "prefix {count}: none"),
                "full" => assert_eq!(counts.full, 1, "prefix {count}: full"),
                "partial" => assert_eq!(counts.partial, 1, "prefix {count}: partial"),
                other => panic!("invented label {other}"),
            }
            seen.none += counts.none;
            seen.partial += counts.partial;
            seen.full += counts.full;
        }
        assert_eq!(
            seen,
            CoverageStateCounts {
                none: 1,
                partial: all.len() - 1,
                full: 1,
            }
        );

        // Copy semantics: mutating one result cannot change an earlier one.
        let mut first = coverage_state_count(&[]);
        first.none = 99;
        assert_eq!(
            coverage_state_count(&[]),
            CoverageStateCounts {
                none: 1,
                partial: 0,
                full: 0,
            }
        );
        assert_eq!(first.none, 99);
    }

    #[test]
    fn coverage_state_total_is_exact_for_empty_single_mixed_and_overflow() {
        // Table-driven: the total is the saturating sum of the three real-bucket
        // fields, clamped to u32::MAX. `empty` is 0, each single-state snapshot
        // is 1, `mixed` is the plain arithmetic sum, and both overflow cases
        // saturate to u32::MAX rather than wrapping into a small total. No I/O,
        // clock, model, new math or invented metric.
        let u32_max = u32::MAX as usize;
        let usize_max = usize::MAX;
        let cases: Vec<(&str, CoverageStateCounts, u32)> = vec![
            (
                "empty",
                CoverageStateCounts {
                    none: 0,
                    partial: 0,
                    full: 0,
                },
                0,
            ),
            (
                "single-none",
                CoverageStateCounts {
                    none: 1,
                    partial: 0,
                    full: 0,
                },
                1,
            ),
            (
                "single-partial",
                CoverageStateCounts {
                    none: 0,
                    partial: 1,
                    full: 0,
                },
                1,
            ),
            (
                "single-full",
                CoverageStateCounts {
                    none: 0,
                    partial: 0,
                    full: 1,
                },
                1,
            ),
            (
                "mixed",
                CoverageStateCounts {
                    none: 2,
                    partial: 3,
                    full: 5,
                },
                10,
            ),
            (
                "at-u32-max",
                CoverageStateCounts {
                    none: u32_max,
                    partial: 0,
                    full: 0,
                },
                u32::MAX,
            ),
            (
                "overflow-u32",
                CoverageStateCounts {
                    none: u32_max,
                    partial: 1,
                    full: 0,
                },
                u32::MAX,
            ),
            (
                "overflow-usize",
                CoverageStateCounts {
                    none: usize_max,
                    partial: usize_max,
                    full: usize_max,
                },
                u32::MAX,
            ),
        ];
        for (name, counts, expected) in cases {
            assert_eq!(coverage_state_total(&counts), expected, "{name}");
        }
    }

    #[test]
    fn coverage_state_total_equals_number_of_aggregated_single_slice_states() {
        // Each single-slice snapshot from coverage_state_count() sets exactly
        // one bucket, so aggregating several of them and taking the total must
        // equal the number of slices. This ties the helper to the module's real
        // declared source rather than an invented metric.
        let all: Vec<usize> = (0..precision_labels().len()).collect();
        let slices: Vec<Vec<usize>> = vec![
            Vec::new(),  // none
            all.clone(), // full
            vec![0, 2],  // partial
            vec![4, 5],  // none
        ];
        let mut sum = CoverageStateCounts {
            none: 0,
            partial: 0,
            full: 0,
        };
        for indices in &slices {
            let counts = coverage_state_count(indices);
            assert_eq!(counts.none + counts.partial + counts.full, 1);
            sum.none += counts.none;
            sum.partial += counts.partial;
            sum.full += counts.full;
        }
        assert_eq!(coverage_state_total(&sum), slices.len() as u32);
        assert_eq!(
            coverage_state_total(&sum),
            (sum.none + sum.partial + sum.full) as u32
        );
    }
}
