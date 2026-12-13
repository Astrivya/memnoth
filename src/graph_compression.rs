//! ALG19 — compact graph storage experiments.
//!
//! This module is an *experiment*, not the default graph store. The shipped
//! graph keeps its on-disk format (`<root>/.memnoth/graph.db`, a SQLite database
//! owned by [`memnoth_codegraph::Store`]); nothing here writes to that file, and
//! nothing here is compiled into the default binary until the `graph-compression`
//! Cargo feature is wired in (see the wiring diff in the hand-off report).
//!
//! Four ideas are explored independently so each can be A/B-tested:
//!
//! * **partitioning by scope** — nodes are bucketed by the directory component
//!   of their qualified name, so one scope can be re-indexed without touching
//!   another ([`GraphSnapshot::partition_by_scope`]);
//! * **compact integer indexes** — node ids are `u32` and scope ids `u16`
//!   rather than the store's `i64`, and the qname→id index is a sorted,
//!   binary-searchable table ([`CompactIndex`]);
//! * **memory-mapped reads** — the compact sidecar is a byte buffer mapped once
//!   and read through zero-copy slices ([`MmapView`], [`decode_snapshot`]). In
//!   this dependency-free experiment the mapping is an `Arc<[u8]>`; swapping in
//!   `memmap2` is a one-line change once the feature is wired in;
//! * **delta snapshots** — a compact change is stored as adds/removes against a
//!   base generation and replayed with [`apply_delta`].
//!
//! Safety gate. Enabling is a two-step decision, never implicit:
//!
//! 1. [`CompactConfig::enabled`] is `false` by default — this is the runtime
//!    feature flag. The compile-time `graph-compression` Cargo feature is the
//!    outer gate (wiring diff in the report).
//! 2. Even when enabled, [`try_enable`] round-trips the existing store through
//!    the compact codec and compares it to a committed fixture
//!    ([`check_compatibility`]). A mismatch returns
//!    [`EnableError::Incompatible`] and no compact store is produced.
//!
//! The compact representation is written only to a sidecar whose path is chosen
//! by the caller (`<store path> + ".compact"` by convention, see
//! [`sidecar_path`]). The original `graph.db` bytes are never modified.

use anyhow::{anyhow, bail, Context, Result};
use memnoth_codegraph::Store as ExistingStore;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Name of the Cargo feature that gates the compile-time integration surface.
pub const FEATURE_NAME: &str = "graph-compression";
/// Default suffix appended to the store path for the compact sidecar.
pub const SIDECAR_SUFFIX: &str = ".compact";
/// Magic prefix of the compact sidecar format. Distinct from a SQLite header so
/// a compact file can never be mistaken for the existing `graph.db`.
pub const FORMAT_MAGIC: &[u8; 8] = b"MNTHCMP1";
/// Version of the compact sidecar wire format.
pub const FORMAT_VERSION: u32 = 1;

/// An integer-only summary of a before/after byte-size change. Every field is
/// an integer so the report is stable and free of floating-point rounding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressionSummary {
    /// Size before the change, in bytes.
    pub before: u64,
    /// Size after the change, in bytes.
    pub after: u64,
    /// Bytes saved, saturating at zero when the data grew.
    pub saved: u64,
    /// Whole percentage of `before` that was saved (0 when `before` is zero).
    pub ratio_percent: u64,
}

/// Summarise a before/after byte-size change with pure integer arithmetic.
///
/// `saved` saturates at zero, so growth never underflows. `ratio_percent` is
/// `saved / before * 100` truncated to a whole percent; a zero `before` yields
/// zero instead of dividing. The `u128` intermediate cannot overflow for any
/// pair of `u64` inputs, and no floating point is used anywhere.
pub fn compression_summary(before: u64, after: u64) -> CompressionSummary {
    let saved = before.saturating_sub(after);
    let ratio_percent = if before == 0 {
        0
    } else {
        ((saved as u128) * 100 / (before as u128)) as u64
    };
    CompressionSummary {
        before,
        after,
        saved,
        ratio_percent,
    }
}

/// Render a [`CompressionSummary`] as one stable, single-line report.
///
/// Pure: it reads only the summary's fields and performs no I/O and no clock
/// read. The layout is `compression before=<b> after=<a> saved=<s> ratio=<r>%`.
pub fn render_compression_summary(summary: &CompressionSummary) -> String {
    format!(
        "compression before={} after={} saved={} ratio={}%",
        summary.before, summary.after, summary.saved, summary.ratio_percent
    )
}

/// Direction of a before/after byte-size change. Derived only from the real
/// `before` and `after` fields of a [`CompressionSummary`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The size shrank (`before > after`).
    Shrunk,
    /// The size did not change (`before == after`).
    Unchanged,
    /// The size grew (`before < after`).
    Grew,
}

impl Verdict {
    /// A stable, lowercase label for this verdict. Pure and clock-free.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shrunk => "shrunk",
            Self::Unchanged => "unchanged",
            Self::Grew => "grew",
        }
    }
}

/// Classify a [`CompressionSummary`] by comparing its real `before` and
/// `after` fields.
///
/// Pure: it reads only those two fields, performs no I/O and no clock read,
/// and needs no saturating arithmetic — a direct comparison decides the
/// verdict. The derived `saved` and `ratio_percent` are deliberately ignored
/// so the verdict always reflects the raw sizes.
pub fn compression_verdict(summary: &CompressionSummary) -> Verdict {
    match summary.before.cmp(&summary.after) {
        std::cmp::Ordering::Greater => Verdict::Shrunk,
        std::cmp::Ordering::Equal => Verdict::Unchanged,
        std::cmp::Ordering::Less => Verdict::Grew,
    }
}

/// Render a [`CompressionSummary`]'s verdict as one stable, single-line report.
///
/// Pure: it composes [`compression_verdict`] with [`Verdict::as_str`] and does
/// no comparison of its own, performs no I/O, and reads no clock. The layout is
/// `compression verdict=<label>`.
pub fn render_compression_verdict(summary: &CompressionSummary) -> String {
    format!(
        "compression verdict={}",
        compression_verdict(summary).as_str()
    )
}

/// Sum the `saved` bytes of several [`CompressionSummary`] values.
///
/// Pure: it reads only each summary's `saved` field, performs no I/O and no
/// clock read, and uses saturating addition so the total never overflows. An
/// empty slice sums to zero.
pub fn total_saved(summaries: &[CompressionSummary]) -> u64 {
    summaries
        .iter()
        .fold(0u64, |total, summary| total.saturating_add(summary.saved))
}

/// Average the `saved` bytes of several [`CompressionSummary`] values.
///
/// Pure: it composes [`total_saved`] with integer division by the slice length,
/// performs no I/O and no clock read, and uses no floating point. An empty
/// slice has an average of zero, so division by zero is never attempted.
pub fn average_saved(summaries: &[CompressionSummary]) -> u64 {
    if summaries.is_empty() {
        0
    } else {
        total_saved(summaries) / summaries.len() as u64
    }
}

/// Find the largest `saved` value among several [`CompressionSummary`] values.
///
/// Pure: it reads only each summary's `saved` field, performs no I/O and no
/// clock read, and uses an integer `max` fold so the largest value is returned
/// unchanged — no floating point is involved. An empty slice has a maximum of
/// zero, which also seeds the fold so growth (saved zero) never skews it.
pub fn max_saved(summaries: &[CompressionSummary]) -> u64 {
    summaries
        .iter()
        .fold(0u64, |maximum, summary| maximum.max(summary.saved))
}

/// Find the smallest `saved` value among several [`CompressionSummary`] values.
///
/// Pure: it reads only each summary's `saved` field, performs no I/O and no
/// clock read, and uses an integer `min` so the smallest value is returned
/// unchanged — no floating point is involved. An empty slice has a minimum of
/// zero, matching [`max_saved`]. The fold cannot simply be seeded with zero,
/// because zero would mask every strictly positive saving, so the empty case is
/// handled explicitly instead.
pub fn min_saved(summaries: &[CompressionSummary]) -> u64 {
    summaries
        .iter()
        .map(|summary| summary.saved)
        .min()
        .unwrap_or(0)
}

/// Report the `saved` range of several [`CompressionSummary`] values as
/// `(minimum, maximum)`.
///
/// Pure: it composes [`min_saved`] and [`max_saved`] with no fold or comparison
/// of its own, performs no I/O and no clock read, and reads no field other than
/// what those helpers read. An empty slice yields `(0, 0)` because both helpers
/// return zero for an empty slice.
pub fn saved_range(summaries: &[CompressionSummary]) -> (u64, u64) {
    (min_saved(summaries), max_saved(summaries))
}

/// Report the spread of the `saved` values of several [`CompressionSummary`]
/// values as `maximum - minimum`, saturating at zero.
///
/// Pure: it composes [`max_saved`] and [`min_saved`] with
/// [`u64::saturating_sub`] and performs no comparison or fold of its own, no
/// I/O and no clock read, and reads no field other than what those helpers
/// read. The maximum is never below the minimum, so the subtraction cannot
/// underflow for a non-empty slice; saturation keeps the composition total in
/// every case. An empty slice yields zero because both helpers return zero.
pub fn saved_spread(summaries: &[CompressionSummary]) -> u64 {
    max_saved(summaries).saturating_sub(min_saved(summaries))
}

/// Compute the median of the `saved` bytes among several
/// [`CompressionSummary`] values.
///
/// Pure: it reads only each summary's `saved` field, sorts a private copy of
/// those values, performs no I/O and no clock read, and uses no floating
/// point. An empty slice has a median of zero. For an odd count the middle
/// value is returned unchanged; for an even count the two middle values are
/// averaged and floored with integer arithmetic — `low + (high - low) / 2`
/// with `low <= high` — so the sum never overflows even when both values are
/// near [`u64::MAX`].
pub fn median_saved(summaries: &[CompressionSummary]) -> u64 {
    let mut values: Vec<u64> = summaries.iter().map(|summary| summary.saved).collect();
    values.sort_unstable();
    let count = values.len();
    if count == 0 {
        return 0;
    }
    let middle = count / 2;
    if count % 2 == 1 {
        values[middle]
    } else {
        let low = values[middle - 1];
        let high = values[middle];
        low + (high - low) / 2
    }
}

/// Report the total saved alongside the largest single saving as
/// `(total, maximum)`.
///
/// Pure: it composes [`total_saved`] with the maximum half of [`saved_range`]
/// and performs no fold or comparison of its own, no I/O and no clock read,
/// and reads no field other than what those helpers read. An empty slice
/// yields `(0, 0)` because both composed helpers return zero for an empty
/// slice.
pub fn saved_total_range(summaries: &[CompressionSummary]) -> (u64, u64) {
    (total_saved(summaries), saved_range(summaries).1)
}

/// Count the number of [`CompressionSummary`] values in a slice.
///
/// Pure: it is a composition of the slice's own `len`, reads no summary field,
/// performs no I/O and no clock read, and needs no arithmetic beyond what `len`
/// already provides. The count is exact for any slice: an empty slice yields
/// zero, a single summary yields one, and no overflow is possible because the
/// length is already a [`usize`].
pub fn summary_count(summaries: &[CompressionSummary]) -> usize {
    summaries.len()
}

/// Count the [`CompressionSummary`] values whose `saved` field is strictly
/// positive.
///
/// Pure: it reads only each summary's `saved` field, performs no I/O and no
/// clock read, and needs no arithmetic beyond the single `saved > 0`
/// comparison per element — the standard iterator `count` tallies the matches.
/// An empty slice yields zero; growth and no-change summaries (`saved == 0`)
/// are not counted.
pub fn nonempty_count(summaries: &[CompressionSummary]) -> usize {
    summaries.iter().filter(|summary| summary.saved > 0).count()
}

/// Count the [`CompressionSummary`] values whose `saved` field is exactly zero.
///
/// Pure: it reads only each summary's `saved` field, performs no I/O and no
/// clock read, and needs no arithmetic beyond the single `saved == 0`
/// comparison per element — the standard iterator `count` tallies the matches.
/// It is the exact complement of [`nonempty_count`] within a slice: every
/// summary has either `saved == 0` or `saved > 0`, never both and never
/// neither, so `zero_count(s) + nonempty_count(s) == summary_count(s)` for any
/// slice. An empty slice yields zero; growth and no-change summaries
/// (`saved == 0`) are counted.
pub fn zero_count(summaries: &[CompressionSummary]) -> usize {
    summaries
        .iter()
        .filter(|summary| summary.saved == 0)
        .count()
}

/// Classify a [`CompressionSummary`]'s saving ratio into a stable bucket.
///
/// Pure: it reads only the summary's `ratio_percent` field, performs no I/O
/// and no clock read, and uses only comparisons — no arithmetic. A ratio of
/// zero is `none`, anything below 100 is `partial`, and 100 or more is `full`.
/// Values above 100 are therefore clamped to `full`.
pub fn ratio_bucket(summary: &CompressionSummary) -> &'static str {
    if summary.ratio_percent == 0 {
        "none"
    } else if summary.ratio_percent < 100 {
        "partial"
    } else {
        "full"
    }
}

/// Counts of [`CompressionSummary`] values grouped by [`ratio_bucket`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BucketCounts {
    /// Summaries whose bucket is `none` (`ratio_percent == 0`).
    pub none: usize,
    /// Summaries whose bucket is `partial` (`0 < ratio_percent < 100`).
    pub partial: usize,
    /// Summaries whose bucket is `full` (`ratio_percent >= 100`).
    pub full: usize,
}

/// Count [`CompressionSummary`] values by their [`ratio_bucket`] classification.
///
/// Pure: it reads every summary only through [`ratio_bucket`], performs no I/O
/// and no clock read, and uses saturating addition so no counter can overflow.
/// An empty slice yields an all-zero result. Every summary lands in exactly one
/// bucket, so `none + partial + full == summaries.len()`; saturation keeps the
/// helper total even if that identity were ever pushed past `usize::MAX`.
pub fn bucket_counts(summaries: &[CompressionSummary]) -> BucketCounts {
    let mut counts = BucketCounts::default();
    for summary in summaries {
        match ratio_bucket(summary) {
            "none" => counts.none = counts.none.saturating_add(1),
            "partial" => counts.partial = counts.partial.saturating_add(1),
            "full" => counts.full = counts.full.saturating_add(1),
            _ => unreachable!("ratio_bucket returns only none, partial, or full"),
        }
    }
    counts
}

/// Sum the three buckets of a [`BucketCounts`] into a single total.
///
/// Pure: it reads only the counts' fields, performs no I/O and no clock read,
/// and uses saturating addition so the total never overflows. An all-zero
/// result sums to zero. Because every summary lands in exactly one bucket,
/// this total equals the number of summaries that produced the counts;
/// saturation keeps the helper total even if that number were ever pushed
/// past `usize::MAX`.
pub fn bucket_total(counts: &BucketCounts) -> usize {
    counts
        .none
        .saturating_add(counts.partial)
        .saturating_add(counts.full)
}

/// Report the whole percentage of summaries that landed in the `full` bucket.
///
/// Pure: it composes [`bucket_total`] with the counts' `full` field, reads no
/// other state, and performs no I/O and no clock read. The division is carried
/// out in `u128` so `full * 100` cannot overflow on any [`usize`] inputs, and no
/// floating point is used. A zero total (an all-zero [`BucketCounts`]) yields
/// zero instead of dividing. The result is clamped to 100, so it is always a
/// whole percent in `0..=100`: saturation in [`bucket_total`] can only leave the
/// total at least as large as `full`, never smaller, but the clamp keeps the
/// helper total in every case.
pub fn bucket_ratio(counts: &BucketCounts) -> u32 {
    let total = bucket_total(counts);
    if total == 0 {
        return 0;
    }
    ((counts.full as u128) * 100 / (total as u128)).min(100) as u32
}

/// Render a [`BucketCounts`] as one stable, single-line report.
///
/// Pure: it reads only the counts' fields and performs no I/O and no clock
/// read. The layout is `buckets none=<n> partial=<p> full=<f>`.
pub fn render_bucket_counts(counts: &BucketCounts) -> String {
    format!(
        "buckets none={} partial={} full={}",
        counts.none, counts.partial, counts.full
    )
}

/// Render the `full`-bucket percentage of a [`BucketCounts`] as one stable,
/// single-line report.
///
/// Pure: it composes [`bucket_ratio`] with a single `format!` and performs no
/// comparison or arithmetic of its own, performs no I/O, and reads no clock.
/// The layout is `bucket-ratio=<pct>%`, where `<pct>` is the whole percent
/// returned by [`bucket_ratio`] — always in `0..=100`. An all-zero
/// [`BucketCounts`] renders `bucket-ratio=0%`.
pub fn render_bucket_ratio(counts: &BucketCounts) -> String {
    format!("bucket-ratio={}%", bucket_ratio(counts))
}

/// Classify a [`BucketCounts`] by which non-empty buckets it contains.
///
/// Pure: it reads only the counts' `partial` and `full` fields, performs no I/O
/// and no clock read, and uses only comparisons — no arithmetic. `full` wins
/// when `full > 0`, even if `partial` is also positive; otherwise `partial`
/// when `partial > 0`; otherwise `none`. The `none` field is deliberately not
/// consulted, so an all-zero (including empty) result is `none`.
pub fn bucket_state(counts: &BucketCounts) -> &'static str {
    if counts.full > 0 {
        "full"
    } else if counts.partial > 0 {
        "partial"
    } else {
        "none"
    }
}

/// Render a [`BucketCounts`]'s state as one stable, single-line report.
///
/// Pure: it composes [`bucket_state`] with a single `format!` and performs no
/// comparison or arithmetic of its own, performs no I/O, and reads no clock.
/// The layout is `bucket: <state>`, where `<state>` is the lowercase label
/// returned by [`bucket_state`] — one of `none`, `partial`, or `full`.
pub fn bucket_label_text(counts: &BucketCounts) -> String {
    format!("bucket: {}", bucket_state(counts))
}

/// Runtime feature flag and strictness knobs for the compact experiment.
///
/// `enabled` defaults to `false`: constructing a [`CompactConfig`] with
/// [`Default::default`] cannot change the on-disk format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactConfig {
    /// Master switch. Must be explicitly true before any compact store exists.
    pub enabled: bool,
    /// When true (the default), a compatibility mismatch refuses to enable.
    pub strict_compatibility: bool,
}

impl Default for CompactConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            strict_compatibility: true,
        }
    }
}

impl CompactConfig {
    /// The off switch — identical to `Default`.
    pub fn off() -> Self {
        Self::default()
    }

    /// An enabled, strict configuration (still subject to the A/B gate).
    pub fn on() -> Self {
        Self {
            enabled: true,
            ..Self::default()
        }
    }
}

/// A compact node index. `u32` halves the width of the store's `i64` ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub u32);

/// A compact scope index. `u16` keeps a partition key in two bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScopeId(pub u16);

/// One symbol in the compact graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactNode {
    pub id: NodeId,
    pub scope: ScopeId,
    pub qname: String,
    pub kind: String,
}

/// One edge in the compact graph, referencing nodes by compact id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CompactEdge {
    pub src: NodeId,
    pub dst: NodeId,
    pub kind: String,
}

/// A complete, in-memory compact graph — the unit both A/B sides are built on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GraphSnapshot {
    pub nodes: Vec<CompactNode>,
    pub edges: Vec<CompactEdge>,
    pub generation: u64,
}

impl GraphSnapshot {
    /// Bucket node ids by scope. Each returned vector contains only ids whose
    /// node carries that scope, so partitions are disjoint by construction.
    pub fn partition_by_scope(&self) -> BTreeMap<ScopeId, Vec<NodeId>> {
        let mut partitions: BTreeMap<ScopeId, Vec<NodeId>> = BTreeMap::new();
        for node in &self.nodes {
            partitions.entry(node.scope).or_default().push(node.id);
        }
        partitions
    }

    /// Build the compact qname→id index for this snapshot.
    pub fn compact_index(&self) -> CompactIndex {
        CompactIndex::build(self)
    }

    /// The set of distinct scope ids present, in ascending order.
    pub fn scopes(&self) -> Vec<ScopeId> {
        self.partition_by_scope().into_keys().collect()
    }
}

/// A sorted qname→`NodeId` table. Lookups are binary searches; ids are `u32`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompactIndex {
    /// Sorted by qname so `get` can binary-search.
    entries: Vec<(String, NodeId)>,
}

impl CompactIndex {
    /// Build an index from a snapshot, sorting by qualified name.
    pub fn build(snapshot: &GraphSnapshot) -> Self {
        let mut entries: Vec<(String, NodeId)> = snapshot
            .nodes
            .iter()
            .map(|node| (node.qname.clone(), node.id))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        Self { entries }
    }

    /// Look up a node id by qualified name.
    pub fn get(&self, qname: &str) -> Option<NodeId> {
        self.entries
            .binary_search_by(|(candidate, _)| candidate.as_str().cmp(qname))
            .ok()
            .map(|position| self.entries[position].1)
    }

    /// Reverse lookup: the qualified name for a node id.
    pub fn id_to_qname(&self, id: NodeId) -> Option<&str> {
        self.entries
            .iter()
            .find(|(_, candidate)| *candidate == id)
            .map(|(qname, _)| qname.as_str())
    }

    /// Number of indexed symbols.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when the index holds no symbols.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Encode the index into the compact sidecar byte format.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        push_u32(&mut out, self.entries.len() as u32);
        for (qname, id) in &self.entries {
            push_str(&mut out, qname);
            push_u32(&mut out, id.0);
        }
        out
    }

    /// Decode an index previously written by [`CompactIndex::to_bytes`].
    pub fn from_mmap(view: &MmapView) -> Result<Self> {
        let mut reader = Reader::new(view.as_slice());
        let count = reader.u32()? as usize;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let qname = reader.str()?;
            let id = NodeId(reader.u32()?);
            entries.push((qname, id));
        }
        Ok(Self { entries })
    }
}

/// A read-only byte mapping over a compact sidecar.
///
/// The experiment models mmap as a shared `Arc<[u8]>` so reads are zero-copy
/// slices; a real OS mapping can replace `Arc<[u8]>` with `memmap2::Mmap` once
/// the `graph-compression` feature is wired in. The API is unchanged.
#[derive(Debug, Clone)]
pub struct MmapView {
    bytes: Arc<[u8]>,
}

impl MmapView {
    /// Map an already-loaded byte buffer.
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self {
            bytes: Arc::from(bytes),
        }
    }

    /// Map a compact sidecar file from disk.
    pub fn open(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path)
            .with_context(|| format!("mapping compact sidecar {}", path.display()))?;
        Ok(Self::from_bytes(bytes))
    }

    /// The mapped bytes.
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes
    }

    /// Length of the mapping in bytes.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// True when the mapping is empty.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

/// A delta: changes from a base generation to a target generation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeltaSnapshot {
    pub base_generation: u64,
    pub target_generation: u64,
    pub added_nodes: Vec<CompactNode>,
    pub removed_node_ids: Vec<NodeId>,
    pub added_edges: Vec<CompactEdge>,
    pub removed_edges: Vec<(NodeId, NodeId)>,
}

/// Compute the delta that turns `base` into `target`.
pub fn diff_snapshots(base: &GraphSnapshot, target: &GraphSnapshot) -> DeltaSnapshot {
    let base_nodes: HashMap<NodeId, &CompactNode> =
        base.nodes.iter().map(|node| (node.id, node)).collect();
    let target_nodes: HashMap<NodeId, &CompactNode> =
        target.nodes.iter().map(|node| (node.id, node)).collect();

    let mut added_nodes: Vec<CompactNode> = target
        .nodes
        .iter()
        .filter(|node| !base_nodes.contains_key(&node.id))
        .cloned()
        .collect();
    added_nodes.sort_by_key(|node| node.id);

    let mut removed_node_ids: Vec<NodeId> = base
        .nodes
        .iter()
        .filter(|node| !target_nodes.contains_key(&node.id))
        .map(|node| node.id)
        .collect();
    removed_node_ids.sort_unstable();

    let base_edges: std::collections::BTreeSet<(NodeId, NodeId)> =
        base.edges.iter().map(|edge| (edge.src, edge.dst)).collect();
    let target_edges: std::collections::BTreeSet<(NodeId, NodeId)> = target
        .edges
        .iter()
        .map(|edge| (edge.src, edge.dst))
        .collect();

    let mut added_edges: Vec<CompactEdge> = target
        .edges
        .iter()
        .filter(|edge| !base_edges.contains(&(edge.src, edge.dst)))
        .cloned()
        .collect();
    added_edges.sort();

    let mut removed_edges: Vec<(NodeId, NodeId)> =
        base_edges.difference(&target_edges).copied().collect();
    removed_edges.sort();

    DeltaSnapshot {
        base_generation: base.generation,
        target_generation: target.generation,
        added_nodes,
        removed_node_ids,
        added_edges,
        removed_edges,
    }
}

/// Replay `delta` against `base`, reproducing the target snapshot exactly.
pub fn apply_delta(base: &GraphSnapshot, delta: &DeltaSnapshot) -> Result<GraphSnapshot> {
    if delta.base_generation != base.generation {
        bail!(
            "delta generation {} does not apply to base generation {}",
            delta.base_generation,
            base.generation
        );
    }

    let mut nodes: BTreeMap<NodeId, CompactNode> = base
        .nodes
        .iter()
        .cloned()
        .map(|node| (node.id, node))
        .collect();
    for id in &delta.removed_node_ids {
        nodes.remove(id);
    }
    for node in &delta.added_nodes {
        if nodes.contains_key(&node.id) {
            bail!("delta adds node {:?} which already exists", node.id);
        }
        nodes.insert(node.id, node.clone());
    }

    let removed_edges: std::collections::BTreeSet<(NodeId, NodeId)> =
        delta.removed_edges.iter().copied().collect();
    let mut edges: Vec<CompactEdge> = base
        .edges
        .iter()
        .filter(|edge| !removed_edges.contains(&(edge.src, edge.dst)))
        .cloned()
        .collect();
    edges.extend(delta.added_edges.iter().cloned());
    edges.sort();
    edges.dedup();

    Ok(GraphSnapshot {
        nodes: nodes.into_values().collect(),
        edges,
        generation: delta.target_generation,
    })
}

/// Result of the A/B compatibility check between the existing store, its
/// compact round-trip, and the committed fixture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatibilityReport {
    /// The compact codec reproduced the existing snapshot byte-for-byte.
    pub round_trip_identical: bool,
    /// The existing snapshot matches the committed fixture.
    pub matches_fixture: bool,
    /// Scope partitions of the compact graph equal those of the fixture.
    pub partitions_equal: bool,
    pub existing_nodes: usize,
    pub compact_nodes: usize,
    pub fixture_nodes: usize,
    pub existing_edges: usize,
    pub compact_edges: usize,
}

impl CompatibilityReport {
    /// True only when every A/B signal agrees.
    pub fn is_compatible(&self) -> bool {
        self.round_trip_identical && self.matches_fixture && self.partitions_equal
    }
}

/// Compare the existing store snapshot, its compact round-trip, and the fixture.
pub fn check_compatibility(
    existing: &GraphSnapshot,
    compact: &GraphSnapshot,
    fixture: &GraphSnapshot,
) -> CompatibilityReport {
    CompatibilityReport {
        round_trip_identical: existing == compact,
        matches_fixture: existing == fixture,
        partitions_equal: compact.partition_by_scope() == fixture.partition_by_scope(),
        existing_nodes: existing.nodes.len(),
        compact_nodes: compact.nodes.len(),
        fixture_nodes: fixture.nodes.len(),
        existing_edges: existing.edges.len(),
        compact_edges: compact.edges.len(),
    }
}

/// Why enabling the compact store was refused.
#[derive(Debug)]
pub enum EnableError {
    /// The runtime feature flag is off (the default). No format change.
    FeatureDisabled,
    /// The A/B compatibility check failed; the fixture disagrees.
    Incompatible(CompatibilityReport),
    /// The compact codec could not read its own sidecar.
    InvalidSnapshot(String),
}

impl std::fmt::Display for EnableError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FeatureDisabled => write!(f, "graph-compression feature is disabled"),
            Self::Incompatible(report) => {
                write!(f, "compact graph incompatible with fixture: {report:?}")
            }
            Self::InvalidSnapshot(message) => write!(f, "invalid compact snapshot: {message}"),
        }
    }
}

impl std::error::Error for EnableError {}

/// A compact store that passed the enable gate. Holds only memory; persistence
/// goes to the sidecar, never to the original SQLite store.
#[derive(Debug, Clone)]
pub struct CompactStore {
    pub snapshot: GraphSnapshot,
    pub index: CompactIndex,
    pub partitions: BTreeMap<ScopeId, Vec<NodeId>>,
    pub sidecar: PathBuf,
    pub config: CompactConfig,
}

impl CompactStore {
    /// Write the compact representation to its sidecar. This is the only write
    /// the experiment performs, and it targets `sidecar`, not the store path.
    pub fn persist(&self) -> Result<()> {
        std::fs::write(&self.sidecar, encode_snapshot(&self.snapshot))
            .with_context(|| format!("writing compact sidecar {}", self.sidecar.display()))
    }
}

/// Default sidecar path for a store path (e.g. `graph.db` -> `graph.db.compact`).
pub fn sidecar_path(store_path: &Path) -> PathBuf {
    let mut name = store_path.as_os_str().to_os_string();
    name.push(SIDECAR_SUFFIX);
    PathBuf::from(name)
}

/// Enable the compact store only if the runtime flag is on AND the existing
/// snapshot round-trips through the compact codec and matches the fixture.
pub fn try_enable(
    config: &CompactConfig,
    existing: &GraphSnapshot,
    fixture: &GraphSnapshot,
    sidecar: &Path,
) -> std::result::Result<CompactStore, EnableError> {
    if !config.enabled {
        return Err(EnableError::FeatureDisabled);
    }

    let bytes = encode_snapshot(existing);
    let view = MmapView::from_bytes(bytes);
    let compact =
        decode_snapshot(&view).map_err(|error| EnableError::InvalidSnapshot(error.to_string()))?;

    let report = check_compatibility(existing, &compact, fixture);
    if config.strict_compatibility && !report.is_compatible() {
        return Err(EnableError::Incompatible(report));
    }

    Ok(CompactStore {
        index: compact.compact_index(),
        partitions: compact.partition_by_scope(),
        snapshot: compact,
        sidecar: sidecar.to_path_buf(),
        config: *config,
    })
}

/// Read the existing store's symbols and relations into a compact snapshot.
/// Node ids are re-numbered densely from zero as `u32`; scope ids are assigned
/// in sorted directory-name order as `u16`.
pub fn snapshot_from_store(store: &ExistingStore) -> Result<GraphSnapshot> {
    let mut scope_by_name: BTreeMap<String, ScopeId> = BTreeMap::new();
    let mut next_scope = 0u16;
    let mut old_to_new: HashMap<i64, NodeId> = HashMap::new();
    let mut nodes = Vec::new();

    {
        let mut statement = store
            .conn()
            .prepare("SELECT id, qname, kind FROM symbols ORDER BY id")
            .context("preparing symbol scan")?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .context("scanning symbols")?;
        for row in rows {
            let (old_id, qname, kind) = row.context("reading symbol row")?;
            let scope_name = scope_key(&qname);
            let scope = match scope_by_name.get(&scope_name) {
                Some(scope) => *scope,
                None => {
                    let scope = ScopeId(next_scope);
                    next_scope = next_scope
                        .checked_add(1)
                        .ok_or_else(|| anyhow!("too many scopes for a u16 compact index"))?;
                    scope_by_name.insert(scope_name, scope);
                    scope
                }
            };
            let id = NodeId(nodes.len() as u32);
            old_to_new.insert(old_id, id);
            nodes.push(CompactNode {
                id,
                scope,
                qname,
                kind,
            });
        }
    }

    let mut edges = Vec::new();
    {
        let mut statement = store
            .conn()
            .prepare("SELECT source_id, target_id, kind FROM relations ORDER BY id")
            .context("preparing relation scan")?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .context("scanning relations")?;
        for row in rows {
            let (source, target, kind) = row.context("reading relation row")?;
            if let (Some(src), Some(dst)) = (old_to_new.get(&source), old_to_new.get(&target)) {
                edges.push(CompactEdge {
                    src: *src,
                    dst: *dst,
                    kind,
                });
            }
        }
    }

    let generation = nodes.len() as u64;
    Ok(GraphSnapshot {
        nodes,
        edges,
        generation,
    })
}

/// Encode a snapshot into the compact sidecar byte format.
///
/// Layout (all little-endian): magic[8], version u32, generation u64,
/// node_count u32, edge_count u32, then nodes (id u32, scope u16, kind, qname)
/// and edges (src u32, dst u32, kind). Strings are u16 length + UTF-8 bytes.
pub fn encode_snapshot(snapshot: &GraphSnapshot) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(FORMAT_MAGIC);
    push_u32(&mut out, FORMAT_VERSION);
    push_u64(&mut out, snapshot.generation);
    push_u32(&mut out, snapshot.nodes.len() as u32);
    push_u32(&mut out, snapshot.edges.len() as u32);
    for node in &snapshot.nodes {
        push_u32(&mut out, node.id.0);
        push_u16(&mut out, node.scope.0);
        push_str(&mut out, &node.kind);
        push_str(&mut out, &node.qname);
    }
    for edge in &snapshot.edges {
        push_u32(&mut out, edge.src.0);
        push_u32(&mut out, edge.dst.0);
        push_str(&mut out, &edge.kind);
    }
    out
}

/// Decode a snapshot from a compact sidecar mapping.
pub fn decode_snapshot(view: &MmapView) -> Result<GraphSnapshot> {
    let mut reader = Reader::new(view.as_slice());
    let magic = reader.take(8, "magic")?;
    if magic != FORMAT_MAGIC {
        bail!("not a memnoth compact graph (bad magic)");
    }
    let version = reader.u32()?;
    if version != FORMAT_VERSION {
        bail!("unsupported compact graph version {version}");
    }
    let generation = reader.u64()?;
    let node_count = reader.u32()? as usize;
    let edge_count = reader.u32()? as usize;

    let mut nodes = Vec::with_capacity(node_count);
    for _ in 0..node_count {
        let id = NodeId(reader.u32()?);
        let scope = ScopeId(reader.u16()?);
        let kind = reader.str()?;
        let qname = reader.str()?;
        nodes.push(CompactNode {
            id,
            scope,
            qname,
            kind,
        });
    }

    let mut edges = Vec::with_capacity(edge_count);
    for _ in 0..edge_count {
        let src = NodeId(reader.u32()?);
        let dst = NodeId(reader.u32()?);
        let kind = reader.str()?;
        edges.push(CompactEdge { src, dst, kind });
    }

    Ok(GraphSnapshot {
        nodes,
        edges,
        generation,
    })
}

/// Round-trip a snapshot through the compact codec (encode -> map -> decode).
/// This is the "B" side of the A/B check.
pub fn compact_round_trip(snapshot: &GraphSnapshot) -> Result<GraphSnapshot> {
    let view = MmapView::from_bytes(encode_snapshot(snapshot));
    decode_snapshot(&view)
}

fn scope_key(qname: &str) -> String {
    qname.split("::").next().unwrap_or(qname).trim().to_string()
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_str(out: &mut Vec<u8>, value: &str) {
    let bytes = value.as_bytes();
    push_u16(out, bytes.len() as u16);
    out.extend_from_slice(bytes);
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn take(&mut self, count: usize, what: &str) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(count)
            .ok_or_else(|| anyhow!("compact graph offset overflow reading {what}"))?;
        if end > self.bytes.len() {
            bail!(
                "compact graph truncated reading {what}: need {end} bytes, have {}",
                self.bytes.len()
            );
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u16(&mut self) -> Result<u16> {
        let bytes = self.take(2, "u16")?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Result<u32> {
        let bytes = self.take(4, "u32")?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Result<u64> {
        let bytes = self.take(8, "u64")?;
        Ok(u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn str(&mut self) -> Result<String> {
        let len = self.u16()? as usize;
        let bytes = self.take(len, "string")?;
        std::str::from_utf8(bytes)
            .map(String::from)
            .context("compact graph string is not UTF-8")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compression_summary_shrink_reports_savings() {
        let summary = compression_summary(200, 50);
        assert_eq!(summary.before, 200);
        assert_eq!(summary.after, 50);
        assert_eq!(summary.saved, 150);
        assert_eq!(summary.ratio_percent, 75);
    }

    #[test]
    fn compression_summary_grow_saturates_to_zero() {
        let summary = compression_summary(50, 200);
        assert_eq!(summary.before, 50);
        assert_eq!(summary.after, 200);
        assert_eq!(summary.saved, 0);
        assert_eq!(summary.ratio_percent, 0);
    }

    #[test]
    fn compression_summary_zero_before_is_zero() {
        let summary = compression_summary(0, 0);
        assert_eq!(summary.saved, 0);
        assert_eq!(summary.ratio_percent, 0);
    }

    #[test]
    fn total_saved_sums_all_cases() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);

        let empty: [CompressionSummary; 0] = [];
        let single = [saved_150];
        let mixed = [saved_150, grew, saved_80];
        let overflow = [saved_max, saved_150];

        let cases: [(&[CompressionSummary], u64); 4] = [
            (&empty, 0),
            (&single, 150),
            (&mixed, 230),
            (&overflow, u64::MAX),
        ];
        for (summaries, expected) in cases {
            assert_eq!(total_saved(summaries), expected);
        }
    }

    #[test]
    fn average_saved_averages_all_cases() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);

        let empty: [CompressionSummary; 0] = [];
        let single = [saved_150];
        let mixed = [saved_150, grew, saved_80];
        let overflow = [saved_max, saved_150];

        let cases: [(&[CompressionSummary], u64); 4] = [
            (&empty, 0),
            (&single, 150),
            (&mixed, 76),              // 230 / 3, truncated to a whole byte
            (&overflow, u64::MAX / 2), // saturating total, then halved
        ];
        for (summaries, expected) in cases {
            assert_eq!(average_saved(summaries), expected);
        }
    }

    #[test]
    fn max_saved_finds_largest_case() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);

        let empty: [CompressionSummary; 0] = [];
        let single = [saved_150];
        let mixed = [saved_150, grew, saved_80];
        let with_max = [saved_80, grew, saved_max];

        let cases: [(&[CompressionSummary], u64); 4] = [
            (&empty, 0),
            (&single, 150),
            (&mixed, 150),
            (&with_max, u64::MAX),
        ];
        for (summaries, expected) in cases {
            assert_eq!(max_saved(summaries), expected);
        }
    }

    #[test]
    fn min_saved_finds_smallest_case() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);

        let empty: [CompressionSummary; 0] = [];
        let single = [saved_150];
        let mixed = [saved_150, grew, saved_80];
        let positive_only = [saved_150, saved_80];
        let with_max = [saved_max, saved_150];

        let cases: [(&[CompressionSummary], u64); 5] = [
            (&empty, 0),
            (&single, 150),
            (&mixed, 0),          // the grown entry contributes saved = 0
            (&positive_only, 80), // smallest strictly positive saving
            (&with_max, 150),     // u64::MAX present, but not the minimum
        ];
        for (summaries, expected) in cases {
            assert_eq!(min_saved(summaries), expected);
        }
    }

    #[test]
    fn saved_range_returns_min_and_max_case() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);

        let empty: [CompressionSummary; 0] = [];
        let single = [saved_150];
        let mixed = [saved_150, grew, saved_80];
        let positive_only = [saved_150, saved_80];
        let with_max = [saved_80, grew, saved_max];

        let cases: [(&[CompressionSummary], (u64, u64)); 5] = [
            (&empty, (0, 0)),
            (&single, (150, 150)),
            (&mixed, (0, 150)),          // the grown entry contributes saved = 0
            (&positive_only, (80, 150)), // both strictly positive
            (&with_max, (0, u64::MAX)),  // u64::MAX present, grown entry is min
        ];
        for (summaries, expected) in cases {
            assert_eq!(saved_range(summaries), expected);
        }
    }

    #[test]
    fn saved_range_agrees_with_min_and_max_helpers() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);

        let empty: [CompressionSummary; 0] = [];
        let single = [saved_150];
        let mixed = [saved_150, grew, saved_80];
        let positive_only = [saved_150, saved_80];
        let with_max = [saved_max, saved_150];

        let cases: [&[CompressionSummary]; 5] =
            [&empty, &single, &mixed, &positive_only, &with_max];
        for summaries in cases {
            assert_eq!(
                saved_range(summaries),
                (min_saved(summaries), max_saved(summaries))
            );
        }
    }

    #[test]
    fn saved_spread_is_max_minus_min_case() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);

        let empty: [CompressionSummary; 0] = [];
        let single = [saved_150];
        let mixed = [saved_150, grew, saved_80];
        let with_max = [saved_80, grew, saved_max];

        let cases: [(&[CompressionSummary], u64); 4] = [
            (&empty, 0),
            (&single, 0),          // max == min for a single entry
            (&mixed, 150),         // max 150, min 0 (the grown entry)
            (&with_max, u64::MAX), // max u64::MAX, min 0
        ];
        for (summaries, expected) in cases {
            assert_eq!(saved_spread(summaries), expected);
        }
    }

    #[test]
    fn saved_spread_agrees_with_max_minus_min_composition() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);

        let empty: [CompressionSummary; 0] = [];
        let single = [saved_150];
        let mixed = [saved_150, grew, saved_80];
        let positive_only = [saved_150, saved_80];
        let with_max = [saved_max, saved_150];

        let cases: [&[CompressionSummary]; 5] =
            [&empty, &single, &mixed, &positive_only, &with_max];
        for summaries in cases {
            assert_eq!(
                saved_spread(summaries),
                max_saved(summaries).saturating_sub(min_saved(summaries))
            );
        }
    }

    #[test]
    fn median_saved_medians_all_cases() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);
        let saved_max_minus_1 = compression_summary(u64::MAX - 1, 0);

        let empty: [CompressionSummary; 0] = [];
        let single = [saved_150];
        let odd = [saved_150, grew, saved_80]; // sorted 0,80,150 -> 80
        let even = [saved_150, saved_80]; // sorted 80,150 -> 115
        let odd_with_max = [saved_max, grew, saved_150]; // sorted 0,150,MAX -> 150
        let even_near_max = [saved_max, saved_max_minus_1]; // floor((MAX-1+MAX)/2) = MAX-1

        let cases: [(&[CompressionSummary], u64); 6] = [
            (&empty, 0),
            (&single, 150),
            (&odd, 80),
            (&even, 115),
            (&odd_with_max, 150),
            (&even_near_max, u64::MAX - 1),
        ];
        for (summaries, expected) in cases {
            assert_eq!(median_saved(summaries), expected);
        }
    }

    #[test]
    fn compression_verdict_classifies_all_cases() {
        let cases: [(u64, u64, Verdict, &str); 7] = [
            (200, 50, Verdict::Shrunk, "shrunk"),
            (50, 200, Verdict::Grew, "grew"),
            (50, 50, Verdict::Unchanged, "unchanged"),
            (0, 0, Verdict::Unchanged, "unchanged"),
            (0, 50, Verdict::Grew, "grew"),
            (u64::MAX, 0, Verdict::Shrunk, "shrunk"),
            (u64::MAX, u64::MAX, Verdict::Unchanged, "unchanged"),
        ];
        for (before, after, expected, label) in cases {
            let summary = compression_summary(before, after);
            let verdict = compression_verdict(&summary);
            assert_eq!(verdict, expected);
            assert_eq!(verdict.as_str(), label);
        }
    }

    #[test]
    fn render_compression_summary_formats_all_cases() {
        let cases = [
            (
                200,
                50,
                "compression before=200 after=50 saved=150 ratio=75%",
            ),
            (50, 200, "compression before=50 after=200 saved=0 ratio=0%"),
            (0, 0, "compression before=0 after=0 saved=0 ratio=0%"),
            (
                u64::MAX,
                0,
                "compression before=18446744073709551615 after=0 \
                 saved=18446744073709551615 ratio=100%",
            ),
            (
                u64::MAX,
                u64::MAX,
                "compression before=18446744073709551615 \
                 after=18446744073709551615 saved=0 ratio=0%",
            ),
        ];
        for (before, after, expected) in cases {
            let summary = compression_summary(before, after);
            assert_eq!(render_compression_summary(&summary), expected);
        }
    }

    #[test]
    fn render_compression_verdict_formats_all_cases() {
        let cases = [
            (200, 50, "compression verdict=shrunk"),
            (50, 200, "compression verdict=grew"),
            (50, 50, "compression verdict=unchanged"),
            (0, 0, "compression verdict=unchanged"),
            (0, 50, "compression verdict=grew"),
            (u64::MAX, 0, "compression verdict=shrunk"),
            (u64::MAX, u64::MAX, "compression verdict=unchanged"),
        ];
        for (before, after, expected) in cases {
            let summary = compression_summary(before, after);
            assert_eq!(render_compression_verdict(&summary), expected);
        }
    }

    #[test]
    fn saved_total_range_composes_total_and_max_case() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);

        let empty: [CompressionSummary; 0] = [];
        let single = [saved_150];
        let mixed = [saved_150, grew, saved_80];
        let with_max = [saved_80, grew, saved_max];
        let overflow = [saved_max, saved_150];

        let cases: [(&[CompressionSummary], (u64, u64)); 5] = [
            (&empty, (0, 0)),
            (&single, (150, 150)),
            (&mixed, (230, 150)), // total 230, largest single saving 150
            (&with_max, (u64::MAX, u64::MAX)), // saturating total, max u64::MAX
            (&overflow, (u64::MAX, u64::MAX)), // saturating total, max u64::MAX
        ];
        for (summaries, expected) in cases {
            assert_eq!(saved_total_range(summaries), expected);
        }
    }

    #[test]
    fn saved_total_range_agrees_with_total_and_range_composition() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);

        let empty: [CompressionSummary; 0] = [];
        let single = [saved_150];
        let mixed = [saved_150, grew, saved_80];
        let positive_only = [saved_150, saved_80];
        let with_max = [saved_max, saved_150];

        let cases: [&[CompressionSummary]; 5] =
            [&empty, &single, &mixed, &positive_only, &with_max];
        for summaries in cases {
            assert_eq!(
                saved_total_range(summaries),
                (total_saved(summaries), saved_range(summaries).1)
            );
        }
    }

    #[test]
    fn summary_count_counts_all_cases() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let saved_80 = compression_summary(100, 20);

        let empty: [CompressionSummary; 0] = [];
        let single = [saved_150];
        let mixed = [saved_150, grew, saved_80];

        let cases: [(&[CompressionSummary], usize); 3] = [(&empty, 0), (&single, 1), (&mixed, 3)];
        for (summaries, expected) in cases {
            assert_eq!(summary_count(summaries), expected);
        }
    }

    #[test]
    fn nonempty_count_counts_positive_savings_case() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let unchanged = compression_summary(50, 50);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);

        let empty: [CompressionSummary; 0] = [];
        let all_zero = [grew, unchanged];
        let mixed = [saved_150, grew, saved_80];
        let all_positive = [saved_150, saved_80];
        let with_max = [saved_max, grew];

        let cases: [(&[CompressionSummary], usize); 5] = [
            (&empty, 0),
            (&all_zero, 0),
            (&mixed, 2),
            (&all_positive, 2),
            (&with_max, 1),
        ];
        for (summaries, expected) in cases {
            assert_eq!(nonempty_count(summaries), expected);
        }
    }

    #[test]
    fn zero_count_counts_zero_savings_case() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let unchanged = compression_summary(50, 50);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);
        let grew_from_max = compression_summary(0, u64::MAX);

        let empty: [CompressionSummary; 0] = [];
        let all_zero = [grew, unchanged, grew_from_max];
        let mixed = [saved_150, grew, saved_80];
        let all_positive = [saved_150, saved_80, saved_max];
        let with_max = [saved_max, grew_from_max];

        let cases: [(&[CompressionSummary], usize); 5] = [
            (&empty, 0),
            (&all_zero, 3),
            (&mixed, 1),
            (&all_positive, 0),
            (&with_max, 1), // u64::MAX saved is positive; growth from MAX saturates to zero
        ];
        for (summaries, expected) in cases {
            assert_eq!(zero_count(summaries), expected);
        }
    }

    #[test]
    fn zero_count_is_exact_complement_of_nonempty_count() {
        let saved_150 = compression_summary(200, 50);
        let grew = compression_summary(50, 200);
        let unchanged = compression_summary(50, 50);
        let saved_80 = compression_summary(100, 20);
        let saved_max = compression_summary(u64::MAX, 0);

        let empty: [CompressionSummary; 0] = [];
        let all_zero = [grew, unchanged];
        let mixed = [saved_150, grew, saved_80];
        let all_positive = [saved_150, saved_80];
        let with_max = [saved_max, grew];

        let cases: [&[CompressionSummary]; 5] =
            [&empty, &all_zero, &mixed, &all_positive, &with_max];
        for summaries in cases {
            assert_eq!(
                zero_count(summaries) + nonempty_count(summaries),
                summaries.len()
            );
            assert_eq!(
                zero_count(summaries),
                summary_count(summaries) - nonempty_count(summaries)
            );
        }
    }

    #[test]
    fn ratio_bucket_buckets_all_cases() {
        let cases: [(u64, &str); 6] = [
            (0, "none"),
            (1, "partial"),
            (50, "partial"),
            (99, "partial"),
            (100, "full"),
            (101, "full"), // >100 clamped to full
        ];
        for (ratio_percent, expected) in cases {
            let summary = CompressionSummary {
                before: 1_000,
                after: 0,
                saved: 1_000,
                ratio_percent,
            };
            assert_eq!(ratio_bucket(&summary), expected);
        }
    }

    #[test]
    fn bucket_counts_counts_all_cases() {
        let none = compression_summary(100, 100); // ratio 0 -> none
        let partial = compression_summary(200, 50); // ratio 75 -> partial
        let full = compression_summary(u64::MAX, 0); // ratio 100 -> full
        let max_grew = compression_summary(0, u64::MAX); // saved saturates to 0 -> none

        let empty: [CompressionSummary; 0] = [];
        let all_none = [none, none];
        let mixed = [none, partial, full];
        let all_full = [full, full, full];
        let with_max = [full, max_grew];

        let cases: [(&[CompressionSummary], BucketCounts); 5] = [
            (
                &empty,
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 0,
                },
            ),
            (
                &all_none,
                BucketCounts {
                    none: 2,
                    partial: 0,
                    full: 0,
                },
            ),
            (
                &mixed,
                BucketCounts {
                    none: 1,
                    partial: 1,
                    full: 1,
                },
            ),
            (
                &all_full,
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 3,
                },
            ),
            (
                &with_max,
                BucketCounts {
                    none: 1,
                    partial: 0,
                    full: 1,
                },
            ),
        ];
        for (summaries, expected) in cases {
            let counts = bucket_counts(summaries);
            assert_eq!(counts, expected);
            assert_eq!(counts.none + counts.partial + counts.full, summaries.len());
        }
    }

    #[test]
    fn bucket_total_sums_all_cases() {
        let cases: [(BucketCounts, usize); 4] = [
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 0,
                },
                0,
            ), // empty
            (
                BucketCounts {
                    none: 1,
                    partial: 2,
                    full: 3,
                },
                6,
            ), // mixed
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 3,
                },
                3,
            ), // all-full
            (
                BucketCounts {
                    none: usize::MAX,
                    partial: usize::MAX,
                    full: usize::MAX,
                },
                usize::MAX,
            ), // saturates at usize::MAX
        ];
        for (counts, expected) in cases {
            assert_eq!(bucket_total(&counts), expected);
        }
    }

    #[test]
    fn bucket_ratio_computes_full_percentage_case() {
        let cases: [(BucketCounts, u32); 7] = [
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 0,
                },
                0,
            ), // empty: zero total yields zero
            (
                BucketCounts {
                    none: 1,
                    partial: 2,
                    full: 3,
                },
                50,
            ), // mixed: 3 of 6
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 3,
                },
                100,
            ), // all-full
            (
                BucketCounts {
                    none: 3,
                    partial: 0,
                    full: 1,
                },
                25,
            ), // exact quarter
            (
                BucketCounts {
                    none: 2,
                    partial: 0,
                    full: 1,
                },
                33,
            ), // 100 / 3 truncates to a whole percent
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: usize::MAX,
                },
                100,
            ), // u128 intermediate: usize::MAX * 100 cannot overflow u128
            (
                BucketCounts {
                    none: usize::MAX,
                    partial: usize::MAX,
                    full: usize::MAX,
                },
                100,
            ), // saturating total stays >= full; ratio clamps to 100
        ];
        for (counts, expected) in cases {
            assert_eq!(bucket_ratio(&counts), expected);
        }
    }

    #[test]
    fn render_bucket_counts_formats_all_cases() {
        let cases: [(BucketCounts, &str); 4] = [
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 0,
                },
                "buckets none=0 partial=0 full=0",
            ),
            (
                BucketCounts {
                    none: 1,
                    partial: 2,
                    full: 3,
                },
                "buckets none=1 partial=2 full=3",
            ),
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 9,
                },
                "buckets none=0 partial=0 full=9",
            ),
            (
                BucketCounts {
                    none: u64::MAX as usize,
                    partial: 0,
                    full: 0,
                },
                "buckets none=18446744073709551615 partial=0 full=0",
            ),
        ];
        for (counts, expected) in cases {
            assert_eq!(render_bucket_counts(&counts), expected);
        }
    }

    #[test]
    fn render_bucket_ratio_formats_all_cases() {
        let cases: [(BucketCounts, &str); 4] = [
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 0,
                },
                "bucket-ratio=0%",
            ), // empty: zero total renders zero
            (
                BucketCounts {
                    none: 1,
                    partial: 2,
                    full: 3,
                },
                "bucket-ratio=50%",
            ), // mixed: 3 of 6
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 3,
                },
                "bucket-ratio=100%",
            ), // all-full
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: u64::MAX as usize,
                },
                "bucket-ratio=100%",
            ), // u128 intermediate: usize::MAX * 100 cannot overflow
        ];
        for (counts, expected) in cases {
            assert_eq!(render_bucket_ratio(&counts), expected);
        }
    }

    #[test]
    fn bucket_state_classifies_all_cases() {
        let cases: [(BucketCounts, &str); 7] = [
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 0,
                },
                "none",
            ), // empty: all zero
            (
                BucketCounts {
                    none: 3,
                    partial: 0,
                    full: 0,
                },
                "none",
            ), // none-only: `none` field is not consulted
            (
                BucketCounts {
                    none: 0,
                    partial: 5,
                    full: 0,
                },
                "partial",
            ), // partial-only
            (
                BucketCounts {
                    none: 2,
                    partial: 5,
                    full: 0,
                },
                "partial",
            ), // partial wins over none
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 7,
                },
                "full",
            ), // full-only
            (
                BucketCounts {
                    none: 1,
                    partial: 2,
                    full: 3,
                },
                "full",
            ), // mixed: full wins over partial and none
            (
                BucketCounts {
                    none: 9,
                    partial: 4,
                    full: 1,
                },
                "full",
            ), // mixed: full wins even when outnumbered
        ];
        for (counts, expected) in cases {
            assert_eq!(bucket_state(&counts), expected);
        }
    }

    #[test]
    fn bucket_label_text_formats_all_cases() {
        let cases: [(BucketCounts, &str); 7] = [
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 0,
                },
                "bucket: none",
            ), // empty: all zero
            (
                BucketCounts {
                    none: 3,
                    partial: 0,
                    full: 0,
                },
                "bucket: none",
            ), // none-only: `none` field is not consulted
            (
                BucketCounts {
                    none: 0,
                    partial: 5,
                    full: 0,
                },
                "bucket: partial",
            ), // partial-only
            (
                BucketCounts {
                    none: 2,
                    partial: 5,
                    full: 0,
                },
                "bucket: partial",
            ), // partial wins over none
            (
                BucketCounts {
                    none: 0,
                    partial: 0,
                    full: 7,
                },
                "bucket: full",
            ), // full-only
            (
                BucketCounts {
                    none: 1,
                    partial: 2,
                    full: 3,
                },
                "bucket: full",
            ), // mixed: full wins over partial and none
            (
                BucketCounts {
                    none: 9,
                    partial: 4,
                    full: 1,
                },
                "bucket: full",
            ), // mixed: full wins even when outnumbered
        ];
        for (counts, expected) in cases {
            assert_eq!(bucket_label_text(&counts), expected);
        }
    }

    #[test]
    fn bucket_label_text_composes_bucket_state() {
        let cases: [BucketCounts; 4] = [
            BucketCounts {
                none: 0,
                partial: 0,
                full: 0,
            },
            BucketCounts {
                none: 0,
                partial: 3,
                full: 0,
            },
            BucketCounts {
                none: 4,
                partial: 2,
                full: 0,
            },
            BucketCounts {
                none: 1,
                partial: 2,
                full: 3,
            },
        ];
        for counts in cases {
            assert_eq!(
                bucket_label_text(&counts),
                format!("bucket: {}", bucket_state(&counts))
            );
        }
    }
}
