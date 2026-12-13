//! Counterfactual branch core: hypothetical belief overlays on the trunk.
//!
//! A branch is a copy-on-write overlay forked from the trunk ledger at an
//! exact sequence ([`ForkPoint`]). Branch writes append only to the overlay
//! ([`BranchOverlayEntry`]) as hypothetical ops; the trunk is never mutated
//! by anything in this module. Promotion ([`plan_promotion`]) never copies
//! rows: each overlay entry becomes a replay op that a later, impure slice
//! appends to the trunk ledger with `derivation = CounterfactualPromoted`
//! and the fork assumptions carried verbatim.
//!
//! This slice is pure and in-memory only. It owns no ledger, performs no
//! I/O, and does not decide visibility against vault rows: [`diff_facts`]
//! compares two fact lists by id and content hash, deterministically, and
//! accounts for every input row as either offered or skipped with a reason.
//! [`replay_branch`] folds overlay ops in branch-seq order over trunk facts
//! into a [`BranchState`], accounting for every overlay entry as applied
//! or skipped with a reason; [`render_branch_state_text`] renders such a
//! state as deterministic plain text. [`detect_conflicts`] replays two branches over
//! the same trunk and reports per-id conflicts between their final states,
//! judged against the trunk so that one-sided edits are not conflicts.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

/// Errors raised by the pure counterfactual core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CounterfactualError {
    /// A branch id was empty or all whitespace.
    EmptyBranchId,
    /// A fact id was empty or all whitespace.
    EmptyFactId,
    /// An assumption text was empty or all whitespace.
    EmptyAssumption,
    /// An overlay entry carried no reason.
    EmptyReason,
    /// A hex string was not a 64-character SHA-256 digest.
    InvalidHash(String),
    /// Branch-local sequences must increase strictly.
    NonMonotonicBranchSeq { last: u64, got: u64 },
    /// The branch is no longer open for writes.
    BranchNotOpen(BranchStatus),
}

impl fmt::Display for CounterfactualError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyBranchId => write!(f, "branch id must not be empty"),
            Self::EmptyFactId => write!(f, "fact id must not be empty"),
            Self::EmptyAssumption => write!(f, "assumption must not be empty"),
            Self::EmptyReason => write!(f, "overlay entry reason must not be empty"),
            Self::InvalidHash(msg) => write!(f, "invalid content hash: {msg}"),
            Self::NonMonotonicBranchSeq { last, got } => {
                write!(f, "branch seq {got} does not follow {last}")
            }
            Self::BranchNotOpen(status) => write!(f, "branch is {status:?}, not open"),
        }
    }
}

impl std::error::Error for CounterfactualError {}

/// A SHA-256 content hash, serialised as lowercase hex.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    /// Hash raw bytes.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let digest = Sha256::digest(bytes);
        Self(digest.into())
    }

    /// Hash text content.
    pub fn from_text(text: &str) -> Self {
        Self::from_bytes(text.as_bytes())
    }

    /// Parse a 64-character hex digest (either case).
    pub fn from_hex(hex: &str) -> Result<Self, CounterfactualError> {
        let invalid = |msg: &str| CounterfactualError::InvalidHash(msg.to_string());
        let bytes = hex.as_bytes();
        if bytes.len() != 64 {
            return Err(invalid("expected 64 hex characters"));
        }
        let nibble = |b: u8| -> Result<u8, CounterfactualError> {
            match b {
                b'0'..=b'9' => Ok(b - b'0'),
                b'a'..=b'f' => Ok(b - b'a' + 10),
                b'A'..=b'F' => Ok(b - b'A' + 10),
                _ => Err(invalid("non-hex character")),
            }
        };
        let mut out = [0u8; 32];
        for (i, pair) in bytes.chunks(2).enumerate() {
            out[i] = (nibble(pair[0])? << 4) | nibble(pair[1])?;
        }
        Ok(Self(out))
    }

    /// The raw digest bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Lowercase hex encoding.
    pub fn to_hex(&self) -> String {
        let mut s = String::with_capacity(64);
        for b in self.0 {
            s.push_str(&format!("{b:02x}"));
        }
        s
    }
}

impl Serialize for ContentHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for ContentHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        ContentHash::from_hex(&text).map_err(serde::de::Error::custom)
    }
}

/// Stable identity of a branch overlay.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BranchId(String);

impl BranchId {
    /// Build from a name, rejecting blank ids and trimming the rest.
    pub fn new(name: impl Into<String>) -> Result<Self, CounterfactualError> {
        let name = name.into();
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(CounterfactualError::EmptyBranchId);
        }
        Ok(Self(trimmed.to_string()))
    }

    /// The branch id text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BranchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Where a version's claim came from. Trust never upgrades on promotion:
/// a replayed op keeps [`Derivation::CounterfactualPromoted`] forever.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Derivation {
    Asserted,
    Imported,
    Inferred,
    CounterfactualPromoted,
}

/// Lifecycle of a branch overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchStatus {
    Open,
    Promoted,
    Discarded,
}

/// The fork anchor: a trunk ledger sequence plus the assumption set as
/// written at fork time, stored as content hashes of the assumption texts.
///
/// Ledger seq, never a wall date, anchors the fork: wall clocks are a
/// display translation only. Callers validate that the seq exists against
/// the ledger head before forking; this pure core records the anchor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForkPoint {
    pub ledger_seq: u64,
    pub assumption_hashes: Vec<ContentHash>,
}

impl ForkPoint {
    /// Hash assumption texts in the order given. Blank texts are refused.
    pub fn new(ledger_seq: u64, assumptions: &[&str]) -> Result<Self, CounterfactualError> {
        let mut assumption_hashes = Vec::with_capacity(assumptions.len());
        for text in assumptions {
            if text.trim().is_empty() {
                return Err(CounterfactualError::EmptyAssumption);
            }
            assumption_hashes.push(ContentHash::from_text(text));
        }
        Ok(Self {
            ledger_seq,
            assumption_hashes,
        })
    }

    /// Build directly from precomputed assumption hashes.
    pub fn from_hashes(ledger_seq: u64, assumption_hashes: Vec<ContentHash>) -> Self {
        Self {
            ledger_seq,
            assumption_hashes,
        }
    }
}

/// A fact as the diff sees it: a stable id and its content hash.
/// The id is the caller-chosen identity key (a lineage id for versions
/// of one fact); the hash stands in for the version content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactRef {
    pub id: String,
    pub content_hash: ContentHash,
}

impl FactRef {
    /// Build from an id and hash, rejecting blank ids.
    pub fn new(
        id: impl Into<String>,
        content_hash: ContentHash,
    ) -> Result<Self, CounterfactualError> {
        let id = id.into();
        let trimmed = id.trim().to_string();
        if trimmed.is_empty() {
            return Err(CounterfactualError::EmptyFactId);
        }
        Ok(Self {
            id: trimmed,
            content_hash,
        })
    }

    /// Build from an id and raw content, hashing the content.
    pub fn from_content(
        id: impl Into<String>,
        content: &[u8],
    ) -> Result<Self, CounterfactualError> {
        Self::new(id, ContentHash::from_bytes(content))
    }
}

/// One hypothetical op inside a branch overlay. These mirror the trunk
/// write ops so promotion can replay them one-for-one; while unpromoted
/// they exist only in the overlay and cannot affect trunk answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayOp {
    /// Assert a new fact inside the branch.
    Assert { fact: FactRef },
    /// Retroactive correction: close `target_id` in-branch and assert
    /// `replacement`. `valid_from` is an opaque valid-time label carried
    /// verbatim; this core never parses it.
    Correct {
        target_id: String,
        replacement: FactRef,
        valid_from: Option<String>,
    },
    /// Close `target_id` in-branch from now on (world-side close).
    WorldClose { target_id: String },
    /// Mark `target_id` never-true inside the branch.
    Revoke { target_id: String },
}

impl OverlayOp {
    /// The fact this op is about: the asserted fact, or the target closed
    /// or corrected by the op.
    pub fn subject_id(&self) -> &str {
        match self {
            Self::Assert { fact } => &fact.id,
            Self::Correct { target_id, .. } => target_id,
            Self::WorldClose { target_id } => target_id,
            Self::Revoke { target_id } => target_id,
        }
    }

    /// The new fact this op asserts, if any.
    pub fn new_fact(&self) -> Option<&FactRef> {
        match self {
            Self::Assert { fact } => Some(fact),
            Self::Correct { replacement, .. } => Some(replacement),
            Self::WorldClose { .. } | Self::Revoke { .. } => None,
        }
    }
}

/// One overlay entry: a hypothetical op at a branch-local sequence.
///
/// `branch_seq` is a per-branch counter, not a trunk ledger sequence, so
/// branch ordering never re-sorts trunk history. Every entry carries a
/// reason: a hypothetical change with no stated reason is not recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchOverlayEntry {
    pub branch_seq: u64,
    pub op: OverlayOp,
    pub reason: String,
}

impl BranchOverlayEntry {
    /// Build an entry, rejecting a blank reason.
    pub fn new(
        branch_seq: u64,
        op: OverlayOp,
        reason: impl Into<String>,
    ) -> Result<Self, CounterfactualError> {
        let reason = reason.into();
        let trimmed = reason.trim().to_string();
        if trimmed.is_empty() {
            return Err(CounterfactualError::EmptyReason);
        }
        Ok(Self {
            branch_seq,
            op,
            reason: trimmed,
        })
    }
}

/// An in-memory branch: fork anchor, lifecycle status, and the ordered
/// hypothetical entries written against it. Holds no trunk state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchOverlay {
    pub branch_id: BranchId,
    pub fork: ForkPoint,
    pub status: BranchStatus,
    pub entries: Vec<BranchOverlayEntry>,
}

impl BranchOverlay {
    /// A fresh, open, empty branch at `fork`.
    pub fn new(branch_id: BranchId, fork: ForkPoint) -> Self {
        Self {
            branch_id,
            fork,
            status: BranchStatus::Open,
            entries: Vec::new(),
        }
    }

    /// Whether the overlay holds no hypothetical ops.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Number of overlay entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Append a hypothetical op. Sequences must increase strictly and the
    /// branch must still be open; nothing here touches trunk state.
    pub fn apply(&mut self, entry: BranchOverlayEntry) -> Result<(), CounterfactualError> {
        if self.status != BranchStatus::Open {
            return Err(CounterfactualError::BranchNotOpen(self.status));
        }
        if let Some(last) = self.entries.last()
            && entry.branch_seq <= last.branch_seq
        {
            return Err(CounterfactualError::NonMonotonicBranchSeq {
                last: last.branch_seq,
                got: entry.branch_seq,
            });
        }
        self.entries.push(entry);
        Ok(())
    }

    /// Mark the branch promoted. Only an open branch can transition.
    pub fn mark_promoted(&mut self) -> Result<(), CounterfactualError> {
        self.transition(BranchStatus::Promoted)
    }

    /// Mark the branch discarded. Entries stay as the audit record of
    /// what was hypothesised; the branch accepts no further writes.
    pub fn mark_discarded(&mut self) -> Result<(), CounterfactualError> {
        self.transition(BranchStatus::Discarded)
    }

    fn transition(&mut self, to: BranchStatus) -> Result<(), CounterfactualError> {
        if self.status != BranchStatus::Open {
            return Err(CounterfactualError::BranchNotOpen(self.status));
        }
        self.status = to;
        Ok(())
    }

    /// Plan how this overlay would replay onto trunk.
    pub fn plan_promotion(&self, trunk_closed: &BTreeSet<String>) -> PromotePlan {
        plan_promotion(&self.branch_id, &self.fork, &self.entries, trunk_closed)
    }
}

/// Which side of a diff a row came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactSide {
    Trunk,
    Branch,
}

/// Why a row was not offered to a diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// The same id already appeared on this side; the first row wins and
    /// later rows are accounted here instead of being silently dropped.
    DuplicateId,
}

/// A row skipped by [`diff_facts`], with its reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedFact {
    pub side: FactSide,
    pub id: String,
    pub reason: SkipReason,
}

/// The same fact id on both sides with different content hashes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactChange {
    pub id: String,
    pub trunk_hash: ContentHash,
    pub branch_hash: ContentHash,
}

/// Trunk-vs-branch fact diff over in-memory lists.
///
/// Categories are id-level and sorted by id for a deterministic receipt.
/// Accounting is row-level: `total` counts every input row on both sides,
/// `offered` counts the representative rows (first occurrence per id per
/// side) that entered the diff, and every remaining row appears in
/// `skipped` with a reason, so `offered + skipped == total` always.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactDiff {
    /// Ids present only in the branch list.
    pub added_in_branch: Vec<FactRef>,
    /// Ids present only in the trunk list.
    pub removed_in_branch: Vec<FactRef>,
    /// Ids on both sides whose content hash changed.
    pub changed: Vec<FactChange>,
    /// Ids on both sides with identical content hash.
    pub unchanged: Vec<FactRef>,
    /// Rows not offered to the diff, each with a reason.
    pub skipped: Vec<SkippedFact>,
    /// Total input rows: `trunk.len() + branch.len()`.
    pub total: usize,
    /// Rows offered: distinct ids per side, first occurrence only.
    pub offered: usize,
}

impl FactDiff {
    /// `(total, offered, skipped)` — offered + skipped == total.
    pub fn accounting(&self) -> (usize, usize, usize) {
        (self.total, self.offered, self.skipped.len())
    }

    /// True when no id was added, removed, or changed. Duplicate rows
    /// land in `skipped` and do not by themselves make a diff non-empty:
    /// an empty branch over identical trunk facts diffs clean.
    pub fn has_no_differences(&self) -> bool {
        self.added_in_branch.is_empty()
            && self.removed_in_branch.is_empty()
            && self.changed.is_empty()
    }
}

/// Index one side by id. First occurrence wins; later duplicates are
/// recorded as skipped so no input row vanishes unaccounted.
fn index_side(
    facts: &[FactRef],
    side: FactSide,
    skipped: &mut Vec<SkippedFact>,
) -> BTreeMap<String, FactRef> {
    let mut by_id: BTreeMap<String, FactRef> = BTreeMap::new();
    for fact in facts {
        if by_id.contains_key(&fact.id) {
            skipped.push(SkippedFact {
                side,
                id: fact.id.clone(),
                reason: SkipReason::DuplicateId,
            });
        } else {
            by_id.insert(fact.id.clone(), fact.clone());
        }
    }
    by_id
}

/// Pure trunk-vs-branch diff over in-memory fact lists. Inputs are borrowed
/// and never mutated; equal inputs always yield an equal diff.
pub fn diff_facts(trunk: &[FactRef], branch: &[FactRef]) -> FactDiff {
    let mut skipped: Vec<SkippedFact> = Vec::new();
    let trunk_by_id = index_side(trunk, FactSide::Trunk, &mut skipped);
    let branch_by_id = index_side(branch, FactSide::Branch, &mut skipped);
    let offered = trunk_by_id.len() + branch_by_id.len();

    let mut added_in_branch = Vec::new();
    let mut removed_in_branch = Vec::new();
    let mut changed = Vec::new();
    let mut unchanged = Vec::new();

    for (id, branch_fact) in &branch_by_id {
        match trunk_by_id.get(id) {
            None => added_in_branch.push(branch_fact.clone()),
            Some(trunk_fact) if trunk_fact.content_hash == branch_fact.content_hash => {
                unchanged.push(branch_fact.clone());
            }
            Some(trunk_fact) => changed.push(FactChange {
                id: id.clone(),
                trunk_hash: trunk_fact.content_hash,
                branch_hash: branch_fact.content_hash,
            }),
        }
    }
    for (id, trunk_fact) in &trunk_by_id {
        if !branch_by_id.contains_key(id) {
            removed_in_branch.push(trunk_fact.clone());
        }
    }

    FactDiff {
        added_in_branch,
        removed_in_branch,
        changed,
        unchanged,
        skipped,
        total: trunk.len() + branch.len(),
        offered,
    }
}

/// Why an overlay entry was not offered for promotion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromoteSkipReason {
    /// Trunk has since closed the op's target; promotion halts for this
    /// op instead of overwriting newer trunk state.
    TargetAlreadyClosedOnTrunk,
    /// An earlier entry already claimed this branch-local sequence.
    DuplicateBranchSeq,
}

/// An overlay entry held back from promotion, with its reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedPromote {
    pub branch_seq: u64,
    pub subject_id: String,
    pub reason: PromoteSkipReason,
}

/// One branch op as it would replay onto trunk: same op, fresh derivation,
/// fork assumptions carried verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromotedOp {
    pub branch_seq: u64,
    pub op: OverlayOp,
    pub derivation: Derivation,
    pub assumption_hashes: Vec<ContentHash>,
}

/// The exact op list a promotion would replay, previewed before any
/// trunk write. Accounting mirrors [`FactDiff`]:
/// `offered + skipped == total`, one count per overlay entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromotePlan {
    pub branch_id: BranchId,
    pub fork: ForkPoint,
    pub ops: Vec<PromotedOp>,
    pub skipped: Vec<SkippedPromote>,
    /// Total overlay entries considered.
    pub total: usize,
    /// Entries offered for replay (`ops.len()`).
    pub offered: usize,
}

impl PromotePlan {
    /// `(total, offered, skipped)` — offered + skipped == total.
    pub fn accounting(&self) -> (usize, usize, usize) {
        (self.total, self.offered, self.skipped.len())
    }

    /// True when every entry would replay with no conflicts.
    pub fn is_clean(&self) -> bool {
        self.skipped.is_empty()
    }
}

/// Build a promotion plan without writing anything. Entries replay in
/// branch-seq order. An op whose target trunk has already closed is held
/// back with [`PromoteSkipReason::TargetAlreadyClosedOnTrunk`] — the same
/// halt a real promotion must honour rather than overwrite. Pure asserts
/// of new facts never conflict with closed targets.
pub fn plan_promotion(
    branch_id: &BranchId,
    fork: &ForkPoint,
    entries: &[BranchOverlayEntry],
    trunk_closed: &BTreeSet<String>,
) -> PromotePlan {
    let mut ordered: Vec<&BranchOverlayEntry> = entries.iter().collect();
    ordered.sort_by_key(|entry| entry.branch_seq);

    let mut ops: Vec<PromotedOp> = Vec::new();
    let mut skipped: Vec<SkippedPromote> = Vec::new();
    let mut seen_seqs: BTreeSet<u64> = BTreeSet::new();

    for entry in ordered {
        if !seen_seqs.insert(entry.branch_seq) {
            skipped.push(SkippedPromote {
                branch_seq: entry.branch_seq,
                subject_id: entry.op.subject_id().to_string(),
                reason: PromoteSkipReason::DuplicateBranchSeq,
            });
            continue;
        }
        let conflicts = match &entry.op {
            OverlayOp::Assert { .. } => false,
            OverlayOp::Correct { target_id, .. } => trunk_closed.contains(target_id),
            OverlayOp::WorldClose { target_id } => trunk_closed.contains(target_id),
            OverlayOp::Revoke { target_id } => trunk_closed.contains(target_id),
        };
        if conflicts {
            skipped.push(SkippedPromote {
                branch_seq: entry.branch_seq,
                subject_id: entry.op.subject_id().to_string(),
                reason: PromoteSkipReason::TargetAlreadyClosedOnTrunk,
            });
            continue;
        }
        ops.push(PromotedOp {
            branch_seq: entry.branch_seq,
            op: entry.op.clone(),
            derivation: Derivation::CounterfactualPromoted,
            assumption_hashes: fork.assumption_hashes.clone(),
        });
    }

    let offered = ops.len();
    PromotePlan {
        branch_id: branch_id.clone(),
        fork: fork.clone(),
        ops,
        skipped,
        total: entries.len(),
        offered,
    }
}

/// Why an overlay entry was not applied by [`replay_branch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplaySkipReason {
    /// An earlier entry already claimed this branch-local sequence; the
    /// first entry in slice order with that sequence wins.
    DuplicateBranchSeq,
    /// The op's fact or target id was blank.
    EmptyFactId,
    /// The target was world-closed earlier in the branch. A world-close is
    /// terminal for its id in-branch: later asserts and corrections on the
    /// same id do not resurrect it.
    TargetClosedInBranch,
    /// The target was revoked earlier in the branch. Revocation is likewise
    /// terminal for its id in-branch in this model.
    TargetRevokedInBranch,
    /// The target is not a live fact once earlier ops have replayed
    /// (never asserted, already corrected away, or already removed).
    UnknownTarget,
}

/// An overlay entry not applied by [`replay_branch`], with its reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedReplay {
    pub branch_seq: u64,
    pub subject_id: String,
    pub reason: ReplaySkipReason,
}

/// The result of folding an overlay over trunk facts.
///
/// `facts` are the live branch facts after replay, sorted by id.
/// `closed` holds ids world-closed in-branch and `revoked` holds ids
/// revoked in-branch; both are terminal for their id within this replay
/// (a later assert or correction on such an id is skipped, never a
/// resurrection). Accounting mirrors [`FactDiff`]: every overlay entry
/// offered to the replay is either applied or skipped, so
/// `offered == applied + skipped.len()` always.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchState {
    /// Live facts after replay, sorted by id.
    pub facts: Vec<FactRef>,
    /// Ids world-closed in-branch, in id order.
    pub closed: BTreeSet<String>,
    /// Ids revoked in-branch, in id order.
    pub revoked: BTreeSet<String>,
    /// Entries not applied, each with a reason.
    pub skipped: Vec<SkippedReplay>,
    /// Total overlay entries considered.
    pub total: usize,
    /// Entries offered to the replay (equals `total`).
    pub offered: usize,
    /// Entries applied (`offered - skipped.len()`).
    pub applied: usize,
}

impl BranchState {
    /// `(total, applied, skipped)` — offered == applied + skipped.
    pub fn accounting(&self) -> (usize, usize, usize) {
        (self.total, self.applied, self.skipped.len())
    }

    /// True when every offered entry applied with no skips.
    pub fn is_clean(&self) -> bool {
        self.skipped.is_empty()
    }
}

/// Replay an overlay onto trunk facts, purely in memory.
///
/// Entries apply in branch-seq order, not slice order (stable sort, so
/// the first entry in slice order wins a duplicated sequence, exactly as
/// in [`plan_promotion`]); a duplicated sequence is skipped with
/// [`ReplaySkipReason::DuplicateBranchSeq`]. Seqs need only increase:
/// [`BranchOverlay::apply`] permits jumps, so a jump between successive
/// seqs is not itself a gap to skip over.
///
/// Trunk facts seed the live set by id, first occurrence winning (as in
/// [`diff_facts`]). Per op, in seq order:
///
/// - `Assert` inserts the fact, replacing any live fact with the same id
///   (an assert is a new version of that lineage, so the latest wins).
/// - `Correct` removes the target and inserts the replacement under the
///   replacement's id — for the usual same-id correction this simply
///   replaces the content hash.
/// - `WorldClose` removes the target and records its id in `closed`;
///   `Revoke` removes it and records it in `revoked`.
/// - Terminal ids (in `closed` or `revoked`, including a correction's
///   replacement id) block later asserts and corrections on that id;
///   ops on a target that is not live are skipped as unknown.
///
/// Inputs are borrowed and never mutated; every overlay entry is
/// accounted as applied or skipped, so `offered == applied + skipped`.
pub fn replay_branch(trunk: &[FactRef], overlay: &[BranchOverlayEntry]) -> BranchState {
    let mut facts: BTreeMap<String, FactRef> = BTreeMap::new();
    for fact in trunk {
        facts.entry(fact.id.clone()).or_insert_with(|| fact.clone());
    }
    let mut closed: BTreeSet<String> = BTreeSet::new();
    let mut revoked: BTreeSet<String> = BTreeSet::new();

    let mut ordered: Vec<&BranchOverlayEntry> = overlay.iter().collect();
    ordered.sort_by_key(|entry| entry.branch_seq);

    let mut seen_seqs: BTreeSet<u64> = BTreeSet::new();
    let mut skipped: Vec<SkippedReplay> = Vec::new();
    let mut applied: usize = 0;

    for entry in ordered {
        if !seen_seqs.insert(entry.branch_seq) {
            skipped.push(SkippedReplay {
                branch_seq: entry.branch_seq,
                subject_id: entry.op.subject_id().to_string(),
                reason: ReplaySkipReason::DuplicateBranchSeq,
            });
            continue;
        }
        let terminal = |id: &str| -> Option<ReplaySkipReason> {
            if closed.contains(id) {
                Some(ReplaySkipReason::TargetClosedInBranch)
            } else if revoked.contains(id) {
                Some(ReplaySkipReason::TargetRevokedInBranch)
            } else {
                None
            }
        };
        let blank = |id: &str| id.trim().is_empty();
        let skip_reason = match &entry.op {
            OverlayOp::Assert { fact } => {
                if blank(&fact.id) {
                    Some(ReplaySkipReason::EmptyFactId)
                } else if let Some(reason) = terminal(&fact.id) {
                    Some(reason)
                } else {
                    facts.insert(fact.id.clone(), fact.clone());
                    None
                }
            }
            OverlayOp::Correct {
                target_id,
                replacement,
                ..
            } => {
                if blank(target_id) || blank(&replacement.id) {
                    Some(ReplaySkipReason::EmptyFactId)
                } else if let Some(reason) = terminal(target_id) {
                    Some(reason)
                } else if let Some(reason) = terminal(&replacement.id) {
                    Some(reason)
                } else if !facts.contains_key(target_id) {
                    Some(ReplaySkipReason::UnknownTarget)
                } else {
                    facts.remove(target_id);
                    facts.insert(replacement.id.clone(), replacement.clone());
                    None
                }
            }
            OverlayOp::WorldClose { target_id } => {
                if blank(target_id) {
                    Some(ReplaySkipReason::EmptyFactId)
                } else if closed.contains(target_id) {
                    Some(ReplaySkipReason::TargetClosedInBranch)
                } else if revoked.contains(target_id) {
                    Some(ReplaySkipReason::TargetRevokedInBranch)
                } else if !facts.contains_key(target_id) {
                    Some(ReplaySkipReason::UnknownTarget)
                } else {
                    facts.remove(target_id);
                    closed.insert(target_id.clone());
                    None
                }
            }
            OverlayOp::Revoke { target_id } => {
                if blank(target_id) {
                    Some(ReplaySkipReason::EmptyFactId)
                } else if revoked.contains(target_id) {
                    Some(ReplaySkipReason::TargetRevokedInBranch)
                } else if closed.contains(target_id) {
                    Some(ReplaySkipReason::TargetClosedInBranch)
                } else if !facts.contains_key(target_id) {
                    Some(ReplaySkipReason::UnknownTarget)
                } else {
                    facts.remove(target_id);
                    revoked.insert(target_id.clone());
                    None
                }
            }
        };
        match skip_reason {
            Some(reason) => skipped.push(SkippedReplay {
                branch_seq: entry.branch_seq,
                subject_id: entry.op.subject_id().to_string(),
                reason,
            }),
            None => applied += 1,
        }
    }

    BranchState {
        facts: facts.into_values().collect(),
        closed,
        revoked,
        skipped,
        total: overlay.len(),
        offered: overlay.len(),
        applied,
    }
}

/// Render a [`BranchState`] as deterministic plain text.
///
/// One newline-terminated line per row, in this order:
///
/// ```text
/// facts: <n>
/// <id> <content_hash_hex>
/// ...
/// closed: <id>, <id>|none
/// revoked: <id>, <id>|none
/// offered=<o> applied=<a> skipped=<s>
/// ```
///
/// Facts render in stored order — [`replay_branch`] stores them sorted
/// by id — and this function never re-sorts. `closed` and `revoked` ids
/// render in set (id) order, comma-separated, or `none` when empty. The
/// accounting line takes applied and skipped from
/// [`BranchState::accounting`] and offered from the state's `offered`
/// field, which replay sets equal to total. Pure: no I/O, no clock.
pub fn render_branch_state_text(state: &BranchState) -> String {
    let join_ids = |ids: &BTreeSet<String>| -> String {
        if ids.is_empty() {
            "none".to_string()
        } else {
            ids.iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    let (_total, applied, skipped) = state.accounting();

    let mut out = format!("facts: {}\n", state.facts.len());
    for fact in &state.facts {
        out.push_str(&format!("{} {}\n", fact.id, fact.content_hash.to_hex()));
    }
    out.push_str(&format!("closed: {}\n", join_ids(&state.closed)));
    out.push_str(&format!("revoked: {}\n", join_ids(&state.revoked)));
    out.push_str(&format!(
        "offered={} applied={} skipped={}\n",
        state.offered, applied, skipped
    ));
    out
}

/// Why the two branch final states conflict on one id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchConflictKind {
    /// Both branches end live on the id with different content hashes, and
    /// both changed the id relative to trunk (each edited the trunk fact,
    /// or both created the same new id). Identical edits do not conflict,
    /// and neither does a one-sided edit the other branch left at the
    /// trunk content.
    SameIdDifferentContent,
    /// One branch ends with the id world-closed or revoked, while the
    /// other ends live on the id with an edited fact (changed relative to
    /// trunk, or newly created). The blocked side's hash is `None`; a
    /// close or revoke of an id the other branch left untouched is not a
    /// conflict.
    BlockedVsEdited,
}

/// One id on which two branches forked from the same trunk disagree.
///
/// `a_hash` and `b_hash` are the final live content hashes in branch A
/// and branch B respectively. A side that ends blocked (world-closed or
/// revoked) on the id has no live fact, so its hash is `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchConflict {
    pub id: String,
    pub kind: BranchConflictKind,
    pub a_hash: Option<ContentHash>,
    pub b_hash: Option<ContentHash>,
}

/// Whether a final live hash counts as an edit of the trunk fact: a new
/// id created in-branch, or a trunk id whose hash changed. Retaining the
/// trunk content — including re-asserting it — is not an edit, and an
/// absent fact is judged by the blocked/live rules, not here.
fn edited_live(trunk_hash: Option<ContentHash>, branch_hash: Option<ContentHash>) -> bool {
    match (trunk_hash, branch_hash) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(trunk), Some(hash)) => hash != trunk,
    }
}

/// Detect conflicts between two branches forked from the same trunk.
///
/// Pure: both branches replay over `trunk` via [`replay_branch`], inputs
/// are borrowed and never mutated, and equal inputs always yield an equal
/// result. Trunk facts seed each replay by id, first occurrence winning,
/// exactly as in [`replay_branch`].
///
/// A conflict is reported per id, at most one per id, sorted by id:
///
/// - [`BranchConflictKind::SameIdDifferentContent`]: both final states
///   hold a live fact for the id, the hashes differ, and both sides
///   edited the id relative to trunk. A one-sided edit (the other side
///   still at trunk content) merges cleanly, so disjoint edits to
///   different ids — and identical edits to the same id — are clean.
/// - [`BranchConflictKind::BlockedVsEdited`]: one final state holds the
///   id in its closed or revoked set while the other ends live with an
///   edited fact for the id (an assert of new content, a same-id
///   correction, or a new id the blocked side created and then closed).
///   The blocked side reports `None` for its hash.
///
/// Judgement is per id over final live/blocked outcomes: a correction
/// that moves a fact to a different replacement id is judged under that
/// replacement id, not under the corrected-away target.
pub fn detect_conflicts(
    trunk: &[FactRef],
    branch_a: &[BranchOverlayEntry],
    branch_b: &[BranchOverlayEntry],
) -> Vec<BranchConflict> {
    let state_a = replay_branch(trunk, branch_a);
    let state_b = replay_branch(trunk, branch_b);

    let mut trunk_by_id: BTreeMap<String, ContentHash> = BTreeMap::new();
    for fact in trunk {
        trunk_by_id
            .entry(fact.id.clone())
            .or_insert(fact.content_hash);
    }
    let a_by_id: BTreeMap<String, ContentHash> = state_a
        .facts
        .iter()
        .map(|fact| (fact.id.clone(), fact.content_hash))
        .collect();
    let b_by_id: BTreeMap<String, ContentHash> = state_b
        .facts
        .iter()
        .map(|fact| (fact.id.clone(), fact.content_hash))
        .collect();
    let a_blocked: BTreeSet<String> = state_a.closed.union(&state_a.revoked).cloned().collect();
    let b_blocked: BTreeSet<String> = state_b.closed.union(&state_b.revoked).cloned().collect();

    let mut ids: BTreeSet<String> = BTreeSet::new();
    ids.extend(trunk_by_id.keys().cloned());
    ids.extend(a_by_id.keys().cloned());
    ids.extend(b_by_id.keys().cloned());
    ids.extend(a_blocked.iter().cloned());
    ids.extend(b_blocked.iter().cloned());

    let mut conflicts = Vec::new();
    for id in ids {
        let trunk_hash = trunk_by_id.get(&id).copied();
        let a_hash = a_by_id.get(&id).copied();
        let b_hash = b_by_id.get(&id).copied();
        let kind = match (a_hash, b_hash) {
            (Some(a), Some(b))
                if a != b && edited_live(trunk_hash, a_hash) && edited_live(trunk_hash, b_hash) =>
            {
                Some(BranchConflictKind::SameIdDifferentContent)
            }
            (None, Some(_)) if a_blocked.contains(&id) && edited_live(trunk_hash, b_hash) => {
                Some(BranchConflictKind::BlockedVsEdited)
            }
            (Some(_), None) if b_blocked.contains(&id) && edited_live(trunk_hash, a_hash) => {
                Some(BranchConflictKind::BlockedVsEdited)
            }
            _ => None,
        };
        if let Some(kind) = kind {
            conflicts.push(BranchConflict {
                id,
                kind,
                a_hash,
                b_hash,
            });
        }
    }
    conflicts
}

/// Render branch conflicts as deterministic plain text.
///
/// One line per conflict, in slice order (this function never re-sorts):
///
/// ```text
/// <id> <kind label> a=<content_hash_hex|none> b=<content_hash_hex|none>
/// ```
///
/// Kind labels are the stable snake-case names of
/// [`BranchConflictKind`] (`same_id_different_content` and
/// `blocked_vs_edited`). Each side renders its live content hash as
/// lowercase hex via [`ContentHash::to_hex`], or `none` when that side
/// has no live hash. Lines are joined by `\n` with no trailing newline;
/// an empty slice renders exactly `no conflicts`. Pure: no I/O, no clock.
pub fn render_conflicts_text(conflicts: &[BranchConflict]) -> String {
    if conflicts.is_empty() {
        return "no conflicts".to_string();
    }
    conflicts
        .iter()
        .map(|conflict| {
            let label = match conflict.kind {
                BranchConflictKind::SameIdDifferentContent => "same_id_different_content",
                BranchConflictKind::BlockedVsEdited => "blocked_vs_edited",
            };
            let a = conflict
                .a_hash
                .map_or_else(|| "none".to_string(), |hash| hash.to_hex());
            let b = conflict
                .b_hash
                .map_or_else(|| "none".to_string(), |hash| hash.to_hex());
            format!("{} {} a={} b={}", conflict.id, label, a, b)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Per-kind counts over a conflict slice.
///
/// `total` counts every conflict, so always
/// `total == same_id_different_content + blocked_vs_edited`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictSummary {
    /// Total conflicts considered.
    pub total: usize,
    /// Conflicts of kind [`BranchConflictKind::SameIdDifferentContent`].
    pub same_id_different_content: usize,
    /// Conflicts of kind [`BranchConflictKind::BlockedVsEdited`].
    pub blocked_vs_edited: usize,
}

impl ConflictSummary {
    /// True when there are no conflicts.
    pub fn is_clean(&self) -> bool {
        self.total == 0
    }
}

/// Count conflicts by kind. Pure: inputs are borrowed and never mutated,
/// and equal inputs always yield an equal summary.
pub fn summarize_conflicts(conflicts: &[BranchConflict]) -> ConflictSummary {
    let mut summary = ConflictSummary {
        total: conflicts.len(),
        same_id_different_content: 0,
        blocked_vs_edited: 0,
    };
    for conflict in conflicts {
        match conflict.kind {
            BranchConflictKind::SameIdDifferentContent => {
                summary.same_id_different_content += 1;
            }
            BranchConflictKind::BlockedVsEdited => {
                summary.blocked_vs_edited += 1;
            }
        }
    }
    summary
}

/// Render a [`ConflictSummary`] as a single line:
///
/// ```text
/// conflicts=<t> same_id=<a> blocked_vs_edited=<b>
/// ```
///
/// Pure: no I/O, no clock, and no trailing newline.
pub fn render_conflict_summary(summary: &ConflictSummary) -> String {
    format!(
        "conflicts={} same_id={} blocked_vs_edited={}",
        summary.total, summary.same_id_different_content, summary.blocked_vs_edited
    )
}

/// Coarse severity bucket for a [`ConflictSummary`].
///
/// Ordered low to high so a caller can rank branches by severity; a test
/// pins that `Low` sorts before `High`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Low,
    High,
}

/// Derive a [`Severity`] from a [`ConflictSummary`] using only its existing
/// counts. Pure: no I/O, no clock, and the summary is borrowed, never mutated.
///
/// A summary is [`Severity::High`] when it reports any conflict (`total > 0`)
/// or any blocked-vs-edited conflict (`blocked_vs_edited > 0`); otherwise it
/// is [`Severity::Low`]. The second clause is kept explicit so a summary that
/// carries blocked conflicts without a matching total still reads high.
pub fn conflict_severity(summary: &ConflictSummary) -> Severity {
    if summary.total > 0 || summary.blocked_vs_edited > 0 {
        Severity::High
    } else {
        Severity::Low
    }
}

/// Render a [`Severity`] as its stable lowercase label: `low` or `high`.
pub fn render_severity_text(sev: Severity) -> &'static str {
    match sev {
        Severity::Low => "low",
        Severity::High => "high",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(id: &str, content: &str) -> FactRef {
        FactRef::from_content(id, content.as_bytes()).expect("non-empty id")
    }

    fn entry(seq: u64, op: OverlayOp) -> BranchOverlayEntry {
        BranchOverlayEntry::new(seq, op, "hypothesis").expect("non-empty reason")
    }

    #[test]
    fn branch_id_rejects_blank_and_trims() {
        assert_eq!(
            BranchId::new("   "),
            Err(CounterfactualError::EmptyBranchId)
        );
        let id = BranchId::new(" port-fixed ").expect("trimmed id");
        assert_eq!(id.as_str(), "port-fixed");
        assert_eq!(id.to_string(), "port-fixed");
    }

    #[test]
    fn content_hash_matches_known_vector_and_roundtrips_hex() {
        // SHA-256("abc") is a fixed public test vector.
        let hash = ContentHash::from_text("abc");
        assert_eq!(
            hash.to_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(ContentHash::from_hex(&hash.to_hex()), Ok(hash));
        assert_eq!(
            ContentHash::from_hex(&hash.to_hex().to_uppercase()),
            Ok(hash)
        );
        assert!(matches!(
            ContentHash::from_hex("abc"),
            Err(CounterfactualError::InvalidHash(_))
        ));
        assert!(matches!(
            ContentHash::from_hex(&"zz".repeat(32)),
            Err(CounterfactualError::InvalidHash(_))
        ));
    }

    #[test]
    fn fork_point_hashes_assumptions_in_given_order() {
        let fork =
            ForkPoint::new(88, &["correction known at deploy time", "second"]).expect("fork");
        assert_eq!(fork.ledger_seq, 88);
        assert_eq!(
            fork.assumption_hashes,
            vec![
                ContentHash::from_text("correction known at deploy time"),
                ContentHash::from_text("second"),
            ]
        );
        let reversed =
            ForkPoint::new(88, &["second", "correction known at deploy time"]).expect("fork");
        assert_ne!(fork.assumption_hashes, reversed.assumption_hashes);
        assert_eq!(
            ForkPoint::new(88, &["ok", "  "]),
            Err(CounterfactualError::EmptyAssumption)
        );
    }

    #[test]
    fn fact_ref_rejects_blank_id_and_hashes_content() {
        assert_eq!(
            FactRef::new(" ", ContentHash::from_text("x")),
            Err(CounterfactualError::EmptyFactId)
        );
        let f = fact("svc.port", "9090");
        assert_eq!(f.content_hash, ContentHash::from_text("9090"));
    }

    #[test]
    fn empty_branch_over_identical_facts_diffs_clean() {
        let trunk = vec![fact("a", "1"), fact("b", "2")];
        let branch = trunk.clone();
        let diff = diff_facts(&trunk, &branch);
        assert!(diff.has_no_differences());
        assert_eq!(diff.unchanged.len(), 2);
        assert_eq!(diff.accounting(), (4, 4, 0));
        let (total, offered, skipped) = diff.accounting();
        assert_eq!(offered + skipped, total);
    }

    #[test]
    fn diff_classifies_added_removed_changed_unchanged_sorted_by_id() {
        let trunk = vec![
            fact("svc.port", "8080"),
            fact("gone", "x"),
            fact("same", "keep"),
        ];
        let branch = vec![
            fact("svc.port", "9090"),
            fact("new", "y"),
            fact("same", "keep"),
        ];
        let diff = diff_facts(&trunk, &branch);

        assert_eq!(diff.added_in_branch, vec![fact("new", "y")]);
        assert_eq!(diff.removed_in_branch, vec![fact("gone", "x")]);
        assert_eq!(
            diff.changed,
            vec![FactChange {
                id: "svc.port".to_string(),
                trunk_hash: ContentHash::from_text("8080"),
                branch_hash: ContentHash::from_text("9090"),
            }]
        );
        assert_eq!(diff.unchanged, vec![fact("same", "keep")]);
        assert!(!diff.has_no_differences());
        assert_eq!(diff.accounting(), (6, 6, 0));
    }

    #[test]
    fn diff_skips_duplicate_ids_first_wins_and_accounts_every_row() {
        let trunk = vec![fact("a", "1"), fact("a", "2"), fact("b", "3")];
        let branch = vec![fact("a", "1"), fact("b", "3"), fact("b", "9")];
        let diff = diff_facts(&trunk, &branch);

        // First occurrence per side wins, so both ids are unchanged even
        // though later duplicate rows disagree.
        assert!(diff.has_no_differences());
        assert_eq!(diff.unchanged.len(), 2);
        assert_eq!(
            diff.skipped,
            vec![
                SkippedFact {
                    side: FactSide::Trunk,
                    id: "a".to_string(),
                    reason: SkipReason::DuplicateId,
                },
                SkippedFact {
                    side: FactSide::Branch,
                    id: "b".to_string(),
                    reason: SkipReason::DuplicateId,
                },
            ]
        );
        let (total, offered, skipped) = diff.accounting();
        assert_eq!((total, offered, skipped), (6, 4, 2));
        assert_eq!(offered + skipped, total, "every row offered or explained");
    }

    #[test]
    fn diff_does_not_mutate_inputs_and_is_deterministic() {
        let trunk = vec![fact("b", "2"), fact("a", "1")];
        let branch = vec![fact("a", "9"), fact("b", "2")];
        let trunk_before = trunk.clone();
        let branch_before = branch.clone();
        let first = diff_facts(&trunk, &branch);
        let second = diff_facts(&trunk, &branch);
        assert_eq!(first, second);
        assert_eq!(trunk, trunk_before);
        assert_eq!(branch, branch_before);
        // Output order follows id, not input order.
        assert_eq!(first.changed[0].id, "a");
        assert_eq!(first.unchanged[0].id, "b");
    }

    #[test]
    fn overlay_entry_rejects_blank_reason() {
        let op = OverlayOp::Revoke {
            target_id: "svc.port".to_string(),
        };
        assert_eq!(
            BranchOverlayEntry::new(1, op, "  "),
            Err(CounterfactualError::EmptyReason)
        );
    }

    #[test]
    fn overlay_apply_requires_increasing_branch_seq_and_open_status() {
        let fork = ForkPoint::new(88, &["correction known"]).expect("fork");
        let mut overlay = BranchOverlay::new(BranchId::new("port-fixed").expect("branch id"), fork);
        assert!(overlay.is_empty());

        overlay
            .apply(entry(
                7,
                OverlayOp::Correct {
                    target_id: "svc.port".to_string(),
                    replacement: fact("svc.port", "9090"),
                    valid_from: Some("2026-09-10".to_string()),
                },
            ))
            .expect("first entry applies");
        assert_eq!(overlay.len(), 1);

        let replayed = entry(
            7,
            OverlayOp::Revoke {
                target_id: "svc.port".to_string(),
            },
        );
        assert_eq!(
            overlay.apply(replayed),
            Err(CounterfactualError::NonMonotonicBranchSeq { last: 7, got: 7 })
        );

        overlay.mark_discarded().expect("discard open branch");
        let late = entry(
            8,
            OverlayOp::Assert {
                fact: fact("late", "x"),
            },
        );
        assert_eq!(
            overlay.apply(late),
            Err(CounterfactualError::BranchNotOpen(BranchStatus::Discarded))
        );
        assert_eq!(overlay.len(), 1, "rejected writes were not appended");
    }

    #[test]
    fn promote_plan_replays_in_branch_seq_order_with_derivation_and_assumptions() {
        let fork = ForkPoint::new(88, &["correction known at deploy time"]).expect("fork");
        let mut overlay = BranchOverlay::new(
            BranchId::new("port-fixed").expect("branch id"),
            fork.clone(),
        );
        overlay
            .apply(entry(
                1,
                OverlayOp::Assert {
                    fact: fact("svc.region", "eu"),
                },
            ))
            .expect("apply");
        overlay
            .apply(entry(
                2,
                OverlayOp::Correct {
                    target_id: "svc.port".to_string(),
                    replacement: fact("svc.port", "9090"),
                    valid_from: Some("2026-09-10".to_string()),
                },
            ))
            .expect("apply");

        // Feed the plan a shuffled slice: replay must follow branch_seq,
        // not slice order.
        let mut shuffled = overlay.entries.clone();
        shuffled.reverse();
        let plan = plan_promotion(
            &overlay.branch_id,
            &overlay.fork,
            &shuffled,
            &BTreeSet::new(),
        );
        assert!(plan.is_clean());
        assert_eq!(plan.accounting(), (2, 2, 0));
        assert_eq!(plan.ops[0].branch_seq, 1);
        assert_eq!(plan.ops[1].branch_seq, 2);
        for op in &plan.ops {
            assert_eq!(op.derivation, Derivation::CounterfactualPromoted);
            assert_eq!(op.assumption_hashes, fork.assumption_hashes);
        }
        assert_eq!(plan.ops[1].op.subject_id(), "svc.port");
        assert_eq!(plan.ops[1].op.new_fact(), Some(&fact("svc.port", "9090")));
        assert_eq!(plan.fork, fork);
    }

    #[test]
    fn promote_plan_skips_closed_targets_and_duplicate_seqs() {
        let fork = ForkPoint::from_hashes(88, vec![ContentHash::from_text("a")]);
        let branch_id = BranchId::new("port-fixed").expect("branch id");
        let entries = vec![
            entry(
                1,
                OverlayOp::Correct {
                    target_id: "svc.port".to_string(),
                    replacement: fact("svc.port", "9090"),
                    valid_from: None,
                },
            ),
            entry(
                2,
                OverlayOp::Assert {
                    fact: fact("svc.region", "eu"),
                },
            ),
            entry(
                2,
                OverlayOp::Revoke {
                    target_id: "svc.region".to_string(),
                },
            ),
            entry(
                3,
                OverlayOp::WorldClose {
                    target_id: "svc.host".to_string(),
                },
            ),
        ];
        let mut closed = BTreeSet::new();
        closed.insert("svc.port".to_string());

        let plan = plan_promotion(&branch_id, &fork, &entries, &closed);
        // The correction halts (target closed on trunk since the fork),
        // the duplicate seq is held back, the rest replay.
        assert!(!plan.is_clean());
        assert_eq!(plan.accounting(), (4, 2, 2));
        let (total, offered, skipped) = plan.accounting();
        assert_eq!(offered + skipped, total, "every entry offered or explained");
        assert_eq!(plan.ops.len(), 2);
        assert_eq!(
            plan.skipped[0].reason,
            PromoteSkipReason::TargetAlreadyClosedOnTrunk
        );
        assert_eq!(plan.skipped[0].subject_id, "svc.port");
        assert_eq!(
            plan.skipped[1].reason,
            PromoteSkipReason::DuplicateBranchSeq
        );
        assert_eq!(plan.skipped[1].branch_seq, 2);
    }

    #[test]
    fn promote_plan_of_empty_overlay_is_clean_and_empty() {
        let fork = ForkPoint::from_hashes(1, Vec::new());
        let overlay = BranchOverlay::new(BranchId::new("empty").expect("branch id"), fork);
        let plan = overlay.plan_promotion(&BTreeSet::new());
        assert!(plan.is_clean(), "empty branch promotes to nothing");
        assert_eq!(plan.accounting(), (0, 0, 0));
    }

    #[test]
    fn replay_empty_overlay_returns_trunk_sorted_first_occurrence_wins() {
        let trunk = vec![fact("b", "2"), fact("a", "1"), fact("a", "9")];
        let state = replay_branch(&trunk, &[]);
        assert!(state.is_clean());
        assert_eq!(state.facts, vec![fact("a", "1"), fact("b", "2")]);
        assert!(state.closed.is_empty() && state.revoked.is_empty());
        assert_eq!(state.accounting(), (0, 0, 0));
        assert_eq!(state.offered, state.applied + state.skipped.len());
    }

    #[test]
    fn replay_applies_in_branch_seq_order_not_slice_order() {
        let trunk = vec![fact("svc.port", "8080")];
        // Slice order is reversed: in seq order the assert lands first and
        // the correction then overwrites it, so the result is "2".
        let overlay = vec![
            entry(
                2,
                OverlayOp::Correct {
                    target_id: "svc.new".to_string(),
                    replacement: fact("svc.new", "2"),
                    valid_from: None,
                },
            ),
            entry(
                1,
                OverlayOp::Assert {
                    fact: fact("svc.new", "1"),
                },
            ),
        ];
        let state = replay_branch(&trunk, &overlay);
        assert!(state.is_clean());
        assert_eq!(
            state.facts,
            vec![fact("svc.new", "2"), fact("svc.port", "8080")]
        );
        assert_eq!(state.accounting(), (2, 2, 0));
    }

    #[test]
    fn replay_duplicate_branch_seq_skipped_first_entry_wins() {
        let trunk = vec![fact("base", "0")];
        let overlay = vec![
            entry(
                1,
                OverlayOp::Assert {
                    fact: fact("a", "1"),
                },
            ),
            entry(
                1,
                OverlayOp::Revoke {
                    target_id: "a".to_string(),
                },
            ),
            entry(
                4,
                OverlayOp::Assert {
                    fact: fact("b", "2"),
                },
            ),
        ];
        let state = replay_branch(&trunk, &overlay);
        // The jump from seq 1 to seq 4 is not a skip: seqs only increase.
        assert_eq!(
            state.facts,
            vec![fact("a", "1"), fact("b", "2"), fact("base", "0")]
        );
        assert_eq!(state.skipped.len(), 1);
        assert_eq!(state.skipped[0].branch_seq, 1);
        assert_eq!(state.skipped[0].subject_id, "a");
        assert_eq!(
            state.skipped[0].reason,
            ReplaySkipReason::DuplicateBranchSeq
        );
        assert_eq!(state.offered, 3);
        assert_eq!(state.offered, state.applied + state.skipped.len());
        assert_eq!(state.accounting(), (3, 2, 1));
    }

    #[test]
    fn replay_correct_overwrites_hash_and_inserts_under_replacement_id() {
        let trunk = vec![fact("svc.host", "x"), fact("svc.port", "8080")];
        let overlay = vec![
            entry(
                1,
                OverlayOp::Correct {
                    target_id: "svc.port".to_string(),
                    replacement: fact("svc.port", "9090"),
                    valid_from: Some("2026-09-10".to_string()),
                },
            ),
            entry(
                2,
                OverlayOp::Correct {
                    target_id: "svc.host".to_string(),
                    replacement: fact("svc.host.new", "y"),
                    valid_from: None,
                },
            ),
        ];
        let state = replay_branch(&trunk, &overlay);
        assert!(state.is_clean());
        assert_eq!(
            state.facts,
            vec![fact("svc.host.new", "y"), fact("svc.port", "9090")]
        );
        assert_eq!(state.accounting(), (2, 2, 0));
    }

    #[test]
    fn replay_assert_of_live_id_replaces_it_as_new_version() {
        let trunk = vec![fact("svc.port", "8080")];
        let overlay = vec![entry(
            1,
            OverlayOp::Assert {
                fact: fact("svc.port", "9090"),
            },
        )];
        let state = replay_branch(&trunk, &overlay);
        assert!(state.is_clean());
        assert_eq!(state.facts, vec![fact("svc.port", "9090")]);
    }

    #[test]
    fn replay_revoke_removes_and_blocks_later_reassert() {
        let trunk = vec![fact("a", "1"), fact("b", "2")];
        let overlay = vec![
            entry(
                1,
                OverlayOp::Revoke {
                    target_id: "a".to_string(),
                },
            ),
            entry(
                2,
                OverlayOp::Assert {
                    fact: fact("a", "9"),
                },
            ),
        ];
        let state = replay_branch(&trunk, &overlay);
        assert_eq!(state.facts, vec![fact("b", "2")]);
        assert_eq!(state.revoked, BTreeSet::from(["a".to_string()]));
        assert!(state.closed.is_empty());
        assert_eq!(state.skipped.len(), 1);
        assert_eq!(
            state.skipped[0].reason,
            ReplaySkipReason::TargetRevokedInBranch
        );
        assert_eq!(state.offered, state.applied + state.skipped.len());
    }

    #[test]
    fn replay_worldclose_marks_closed_and_blocks_later_ops_on_that_id() {
        let trunk = vec![fact("a", "1"), fact("b", "2")];
        let overlay = vec![
            entry(
                1,
                OverlayOp::WorldClose {
                    target_id: "a".to_string(),
                },
            ),
            entry(
                2,
                OverlayOp::Assert {
                    fact: fact("a", "9"),
                },
            ),
            entry(
                3,
                OverlayOp::Correct {
                    target_id: "a".to_string(),
                    replacement: fact("a", "9"),
                    valid_from: None,
                },
            ),
            entry(
                4,
                OverlayOp::Correct {
                    target_id: "b".to_string(),
                    replacement: fact("a", "9"),
                    valid_from: None,
                },
            ),
            entry(
                5,
                OverlayOp::Assert {
                    fact: fact("c", "3"),
                },
            ),
        ];
        let state = replay_branch(&trunk, &overlay);
        // The world-closed fact leaves the live set but is recorded in
        // `closed`, distinct from revoked; neither a re-assert nor a
        // correction onto that id resurrects it, but other ids proceed.
        assert_eq!(state.facts, vec![fact("b", "2"), fact("c", "3")]);
        assert_eq!(state.closed, BTreeSet::from(["a".to_string()]));
        assert!(state.revoked.is_empty());
        assert_eq!(state.skipped.len(), 3);
        for skipped in &state.skipped {
            assert_eq!(skipped.reason, ReplaySkipReason::TargetClosedInBranch);
        }
        assert_eq!(state.skipped[0].subject_id, "a");
        assert_eq!(state.skipped[2].subject_id, "b");
        assert_eq!(state.offered, 5);
        assert_eq!(state.offered, state.applied + state.skipped.len());
        assert_eq!(state.accounting(), (5, 2, 3));
    }

    #[test]
    fn replay_unknown_and_blank_targets_skipped_without_marking_terminal() {
        let trunk = vec![fact("a", "1")];
        let blank = FactRef {
            id: "  ".to_string(),
            content_hash: ContentHash::from_text("x"),
        };
        let overlay = vec![
            entry(
                1,
                OverlayOp::Correct {
                    target_id: "missing".to_string(),
                    replacement: fact("missing", "9"),
                    valid_from: None,
                },
            ),
            entry(
                2,
                OverlayOp::Revoke {
                    target_id: "missing".to_string(),
                },
            ),
            entry(
                3,
                OverlayOp::WorldClose {
                    target_id: "missing".to_string(),
                },
            ),
            entry(4, OverlayOp::Assert { fact: blank }),
            entry(
                5,
                OverlayOp::Assert {
                    fact: fact("missing", "now"),
                },
            ),
        ];
        let state = replay_branch(&trunk, &overlay);
        // Skipped close/revoke ops mark nothing terminal, so the later
        // assert of the same id still applies.
        assert_eq!(state.facts, vec![fact("a", "1"), fact("missing", "now")]);
        assert!(state.closed.is_empty() && state.revoked.is_empty());
        let reasons: Vec<ReplaySkipReason> = state.skipped.iter().map(|s| s.reason).collect();
        assert_eq!(
            reasons,
            vec![
                ReplaySkipReason::UnknownTarget,
                ReplaySkipReason::UnknownTarget,
                ReplaySkipReason::UnknownTarget,
                ReplaySkipReason::EmptyFactId,
            ]
        );
        assert_eq!(state.offered, state.applied + state.skipped.len());
        assert_eq!(state.accounting(), (5, 1, 4));
    }

    #[test]
    fn replay_does_not_mutate_inputs_and_is_deterministic() {
        let trunk = vec![fact("b", "2"), fact("a", "1")];
        let overlay = vec![
            entry(
                1,
                OverlayOp::WorldClose {
                    target_id: "a".to_string(),
                },
            ),
            entry(
                2,
                OverlayOp::Correct {
                    target_id: "b".to_string(),
                    replacement: fact("b", "9"),
                    valid_from: None,
                },
            ),
        ];
        let trunk_before = trunk.clone();
        let overlay_before = overlay.clone();
        let first = replay_branch(&trunk, &overlay);
        let second = replay_branch(&trunk, &overlay);
        assert_eq!(first, second);
        assert_eq!(trunk, trunk_before);
        assert_eq!(overlay, overlay_before);
        assert_eq!(first.facts, vec![fact("b", "9")]);
    }

    #[test]
    fn detect_conflicts_identical_edits_do_not_conflict() {
        let trunk = vec![fact("svc.port", "8080"), fact("svc.host", "x")];
        let branch_a = vec![entry(
            1,
            OverlayOp::Correct {
                target_id: "svc.port".to_string(),
                replacement: fact("svc.port", "9090"),
                valid_from: Some("2026-09-10".to_string()),
            },
        )];
        // Branch B reaches the same final content by an assert instead of
        // a correction; the conflict judgement is over final states.
        let branch_b = vec![entry(
            1,
            OverlayOp::Assert {
                fact: fact("svc.port", "9090"),
            },
        )];
        assert_eq!(detect_conflicts(&trunk, &branch_a, &branch_b), vec![]);
        // Both branches creating the same new id identically is also clean.
        let new_a = vec![entry(
            1,
            OverlayOp::Assert {
                fact: fact("svc.region", "eu"),
            },
        )];
        let new_b = new_a.clone();
        assert_eq!(detect_conflicts(&trunk, &new_a, &new_b), vec![]);
    }

    #[test]
    fn detect_conflicts_divergent_content_on_same_id() {
        let trunk = vec![fact("svc.port", "8080")];
        let branch_a = vec![entry(
            1,
            OverlayOp::Correct {
                target_id: "svc.port".to_string(),
                replacement: fact("svc.port", "9090"),
                valid_from: None,
            },
        )];
        let branch_b = vec![entry(
            1,
            OverlayOp::Correct {
                target_id: "svc.port".to_string(),
                replacement: fact("svc.port", "7070"),
                valid_from: None,
            },
        )];
        assert_eq!(
            detect_conflicts(&trunk, &branch_a, &branch_b),
            vec![BranchConflict {
                id: "svc.port".to_string(),
                kind: BranchConflictKind::SameIdDifferentContent,
                a_hash: Some(ContentHash::from_text("9090")),
                b_hash: Some(ContentHash::from_text("7070")),
            }]
        );
        // Swapping the branches swaps the reported hashes.
        assert_eq!(
            detect_conflicts(&trunk, &branch_b, &branch_a),
            vec![BranchConflict {
                id: "svc.port".to_string(),
                kind: BranchConflictKind::SameIdDifferentContent,
                a_hash: Some(ContentHash::from_text("7070")),
                b_hash: Some(ContentHash::from_text("9090")),
            }]
        );
        // Both branches creating the same new id with different content
        // conflicts the same way.
        let created_a = vec![entry(
            1,
            OverlayOp::Assert {
                fact: fact("svc.region", "eu"),
            },
        )];
        let created_b = vec![entry(
            1,
            OverlayOp::Assert {
                fact: fact("svc.region", "us"),
            },
        )];
        assert_eq!(
            detect_conflicts(&trunk, &created_a, &created_b),
            vec![BranchConflict {
                id: "svc.region".to_string(),
                kind: BranchConflictKind::SameIdDifferentContent,
                a_hash: Some(ContentHash::from_text("eu")),
                b_hash: Some(ContentHash::from_text("us")),
            }]
        );
    }

    #[test]
    fn detect_conflicts_close_vs_edit_is_blocked_vs_edited() {
        let trunk = vec![fact("a", "1"), fact("b", "2")];
        let closer = vec![entry(
            1,
            OverlayOp::WorldClose {
                target_id: "a".to_string(),
            },
        )];
        let corrector = vec![entry(
            1,
            OverlayOp::Correct {
                target_id: "a".to_string(),
                replacement: fact("a", "9"),
                valid_from: None,
            },
        )];
        assert_eq!(
            detect_conflicts(&trunk, &closer, &corrector),
            vec![BranchConflict {
                id: "a".to_string(),
                kind: BranchConflictKind::BlockedVsEdited,
                a_hash: None,
                b_hash: Some(ContentHash::from_text("9")),
            }]
        );
        // Revocation blocks the same way, and an assert of new content on
        // the blocked side's target is the edited side.
        let revoker = vec![entry(
            1,
            OverlayOp::Revoke {
                target_id: "a".to_string(),
            },
        )];
        let asserter = vec![entry(
            1,
            OverlayOp::Assert {
                fact: fact("a", "7"),
            },
        )];
        assert_eq!(
            detect_conflicts(&trunk, &asserter, &revoker),
            vec![BranchConflict {
                id: "a".to_string(),
                kind: BranchConflictKind::BlockedVsEdited,
                a_hash: Some(ContentHash::from_text("7")),
                b_hash: None,
            }]
        );
    }

    #[test]
    fn detect_conflicts_disjoint_edits_are_clean() {
        let trunk = vec![fact("x", "1"), fact("y", "2")];
        let branch_a = vec![entry(
            1,
            OverlayOp::Correct {
                target_id: "x".to_string(),
                replacement: fact("x", "9"),
                valid_from: None,
            },
        )];
        let branch_b = vec![entry(
            1,
            OverlayOp::Correct {
                target_id: "y".to_string(),
                replacement: fact("y", "9"),
                valid_from: None,
            },
        )];
        assert_eq!(detect_conflicts(&trunk, &branch_a, &branch_b), vec![]);
    }

    #[test]
    fn detect_conflicts_one_sided_edit_and_untouched_close_are_clean() {
        let trunk = vec![fact("a", "1"), fact("b", "2")];
        let editor = vec![entry(
            1,
            OverlayOp::Correct {
                target_id: "a".to_string(),
                replacement: fact("a", "9"),
                valid_from: None,
            },
        )];
        // Only one side changed the id; the other still holds trunk content.
        assert_eq!(detect_conflicts(&trunk, &editor, &[]), vec![]);
        assert_eq!(detect_conflicts(&trunk, &[], &editor), vec![]);
        // Closing an id the other branch left untouched stands alone.
        let closer = vec![entry(
            1,
            OverlayOp::WorldClose {
                target_id: "a".to_string(),
            },
        )];
        assert_eq!(detect_conflicts(&trunk, &closer, &[]), vec![]);
        // Both branches closing the same id agree on the outcome.
        assert_eq!(detect_conflicts(&trunk, &closer, &closer.clone()), vec![]);
        // One branch creating a new id the other never mentions is clean.
        let creator = vec![entry(
            1,
            OverlayOp::Assert {
                fact: fact("c", "3"),
            },
        )];
        assert_eq!(detect_conflicts(&trunk, &creator, &[]), vec![]);
    }

    #[test]
    fn detect_conflicts_sorted_by_id_at_most_one_per_id() {
        let trunk = vec![fact("b", "1"), fact("a", "1")];
        let branch_a = vec![
            entry(
                1,
                OverlayOp::Correct {
                    target_id: "b".to_string(),
                    replacement: fact("b", "2"),
                    valid_from: None,
                },
            ),
            entry(
                2,
                OverlayOp::Correct {
                    target_id: "a".to_string(),
                    replacement: fact("a", "2"),
                    valid_from: None,
                },
            ),
        ];
        let branch_b = vec![
            entry(
                1,
                OverlayOp::WorldClose {
                    target_id: "a".to_string(),
                },
            ),
            entry(
                2,
                OverlayOp::Correct {
                    target_id: "b".to_string(),
                    replacement: fact("b", "3"),
                    valid_from: None,
                },
            ),
        ];
        let conflicts = detect_conflicts(&trunk, &branch_a, &branch_b);
        assert_eq!(
            conflicts,
            vec![
                BranchConflict {
                    id: "a".to_string(),
                    kind: BranchConflictKind::BlockedVsEdited,
                    a_hash: Some(ContentHash::from_text("2")),
                    b_hash: None,
                },
                BranchConflict {
                    id: "b".to_string(),
                    kind: BranchConflictKind::SameIdDifferentContent,
                    a_hash: Some(ContentHash::from_text("2")),
                    b_hash: Some(ContentHash::from_text("3")),
                },
            ]
        );
    }

    #[test]
    fn detect_conflicts_does_not_mutate_inputs_and_is_deterministic() {
        let trunk = vec![fact("a", "1")];
        let branch_a = vec![entry(
            1,
            OverlayOp::WorldClose {
                target_id: "a".to_string(),
            },
        )];
        let branch_b = vec![entry(
            1,
            OverlayOp::Assert {
                fact: fact("a", "9"),
            },
        )];
        let trunk_before = trunk.clone();
        let a_before = branch_a.clone();
        let b_before = branch_b.clone();
        let first = detect_conflicts(&trunk, &branch_a, &branch_b);
        let second = detect_conflicts(&trunk, &branch_a, &branch_b);
        assert_eq!(first, second);
        assert_eq!(trunk, trunk_before);
        assert_eq!(branch_a, a_before);
        assert_eq!(branch_b, b_before);
    }

    #[test]
    fn status_transitions_require_open_branch() {
        let fork = ForkPoint::from_hashes(1, Vec::new());
        let mut overlay = BranchOverlay::new(BranchId::new("b").expect("branch id"), fork);
        overlay.mark_promoted().expect("first transition");
        assert_eq!(
            overlay.mark_discarded(),
            Err(CounterfactualError::BranchNotOpen(BranchStatus::Promoted))
        );
    }

    #[test]
    fn render_branch_state_text_empty_state_is_exact() {
        let state = replay_branch(&[], &[]);
        assert_eq!(
            render_branch_state_text(&state),
            "facts: 0\nclosed: none\nrevoked: none\noffered=0 applied=0 skipped=0\n"
        );
    }

    #[test]
    fn render_branch_state_text_populated_state_is_exact() {
        // Trunk order is shuffled; replay stores facts sorted by id, and
        // the renderer emits them in that stored order.
        let trunk = vec![
            fact("e", "5"),
            fact("d", "4"),
            fact("a", "1"),
            fact("c", "3"),
            fact("b", "2"),
        ];
        let overlay = vec![
            entry(
                1,
                OverlayOp::WorldClose {
                    target_id: "a".to_string(),
                },
            ),
            entry(
                2,
                OverlayOp::Revoke {
                    target_id: "b".to_string(),
                },
            ),
            entry(
                3,
                OverlayOp::WorldClose {
                    target_id: "e".to_string(),
                },
            ),
            entry(
                4,
                OverlayOp::Correct {
                    target_id: "c".to_string(),
                    replacement: fact("c", "9"),
                    valid_from: None,
                },
            ),
        ];
        let state = replay_branch(&trunk, &overlay);
        assert!(state.is_clean());
        let expected = format!(
            "facts: 2\nc {}\nd {}\nclosed: a, e\nrevoked: b\noffered=4 applied=4 skipped=0\n",
            ContentHash::from_text("9").to_hex(),
            ContentHash::from_text("4").to_hex(),
        );
        assert_eq!(render_branch_state_text(&state), expected);
    }

    #[test]
    fn render_branch_state_text_skipped_accounting_line() {
        let trunk = vec![fact("a", "1"), fact("b", "2")];
        let overlay = vec![
            entry(
                1,
                OverlayOp::Revoke {
                    target_id: "a".to_string(),
                },
            ),
            entry(
                2,
                OverlayOp::Assert {
                    fact: fact("a", "9"),
                },
            ),
            entry(
                3,
                OverlayOp::Assert {
                    fact: fact("c", "3"),
                },
            ),
        ];
        let state = replay_branch(&trunk, &overlay);
        assert_eq!(state.accounting(), (3, 2, 1));
        let text = render_branch_state_text(&state);
        assert_eq!(text.lines().last(), Some("offered=3 applied=2 skipped=1"));
        assert!(text.ends_with("offered=3 applied=2 skipped=1\n"));
    }

    #[test]
    fn render_conflicts_text_empty_is_exact_no_conflicts() {
        assert_eq!(render_conflicts_text(&[]), "no conflicts");
    }

    #[test]
    fn render_conflicts_text_mixed_kinds_is_exact_in_slice_order() {
        // Slice order is deliberately not id order: the renderer emits
        // conflicts in the order given, never re-sorting.
        let conflicts = vec![
            BranchConflict {
                id: "svc.port".to_string(),
                kind: BranchConflictKind::SameIdDifferentContent,
                a_hash: Some(ContentHash::from_text("9090")),
                b_hash: Some(ContentHash::from_text("7070")),
            },
            BranchConflict {
                id: "a".to_string(),
                kind: BranchConflictKind::BlockedVsEdited,
                a_hash: None,
                b_hash: Some(ContentHash::from_text("9")),
            },
            BranchConflict {
                id: "svc.host".to_string(),
                kind: BranchConflictKind::BlockedVsEdited,
                a_hash: Some(ContentHash::from_text("2")),
                b_hash: None,
            },
        ];
        let expected = format!(
            "svc.port same_id_different_content a={} b={}\na blocked_vs_edited a=none b={}\nsvc.host blocked_vs_edited a={} b=none",
            ContentHash::from_text("9090").to_hex(),
            ContentHash::from_text("7070").to_hex(),
            ContentHash::from_text("9").to_hex(),
            ContentHash::from_text("2").to_hex(),
        );
        assert_eq!(render_conflicts_text(&conflicts), expected);
    }

    #[test]
    fn summarize_conflicts_mixed_counts_are_exact() {
        let conflicts = vec![
            BranchConflict {
                id: "svc.port".to_string(),
                kind: BranchConflictKind::SameIdDifferentContent,
                a_hash: Some(ContentHash::from_text("9090")),
                b_hash: Some(ContentHash::from_text("7070")),
            },
            BranchConflict {
                id: "svc.host".to_string(),
                kind: BranchConflictKind::SameIdDifferentContent,
                a_hash: Some(ContentHash::from_text("2")),
                b_hash: Some(ContentHash::from_text("3")),
            },
            BranchConflict {
                id: "a".to_string(),
                kind: BranchConflictKind::BlockedVsEdited,
                a_hash: None,
                b_hash: Some(ContentHash::from_text("9")),
            },
        ];
        let summary = summarize_conflicts(&conflicts);
        assert_eq!(
            summary,
            ConflictSummary {
                total: 3,
                same_id_different_content: 2,
                blocked_vs_edited: 1,
            }
        );
        assert_eq!(
            summary.total,
            summary.same_id_different_content + summary.blocked_vs_edited
        );
        assert!(!summary.is_clean());
    }

    #[test]
    fn summarize_conflicts_empty_is_clean() {
        let summary = summarize_conflicts(&[]);
        assert_eq!(
            summary,
            ConflictSummary {
                total: 0,
                same_id_different_content: 0,
                blocked_vs_edited: 0,
            }
        );
        assert!(summary.is_clean());
    }

    #[test]
    fn render_conflict_summary_is_exact_single_line() {
        let summary = ConflictSummary {
            total: 3,
            same_id_different_content: 2,
            blocked_vs_edited: 1,
        };
        assert_eq!(
            render_conflict_summary(&summary),
            "conflicts=3 same_id=2 blocked_vs_edited=1"
        );
        let empty = summarize_conflicts(&[]);
        assert_eq!(
            render_conflict_summary(&empty),
            "conflicts=0 same_id=0 blocked_vs_edited=0"
        );
    }

    #[test]
    fn conflict_severity_mixed_summary_is_high() {
        let conflicts = vec![
            BranchConflict {
                id: "svc.port".to_string(),
                kind: BranchConflictKind::SameIdDifferentContent,
                a_hash: Some(ContentHash::from_text("9090")),
                b_hash: Some(ContentHash::from_text("7070")),
            },
            BranchConflict {
                id: "svc.host".to_string(),
                kind: BranchConflictKind::SameIdDifferentContent,
                a_hash: Some(ContentHash::from_text("2")),
                b_hash: Some(ContentHash::from_text("3")),
            },
            BranchConflict {
                id: "a".to_string(),
                kind: BranchConflictKind::BlockedVsEdited,
                a_hash: None,
                b_hash: Some(ContentHash::from_text("9")),
            },
        ];
        let summary = summarize_conflicts(&conflicts);
        assert_eq!(conflict_severity(&summary), Severity::High);
        assert_eq!(render_severity_text(conflict_severity(&summary)), "high");
    }

    #[test]
    fn conflict_severity_empty_summary_is_low() {
        let summary = summarize_conflicts(&[]);
        assert_eq!(conflict_severity(&summary), Severity::Low);
        assert_eq!(render_severity_text(conflict_severity(&summary)), "low");
    }

    #[test]
    fn conflict_severity_high_when_only_blocked_vs_edited_is_positive() {
        // The predicate is the OR of both counts: even a summary whose
        // total is zero but which carries a blocked conflict reads high.
        let summary = ConflictSummary {
            total: 0,
            same_id_different_content: 0,
            blocked_vs_edited: 1,
        };
        assert_eq!(conflict_severity(&summary), Severity::High);
    }

    #[test]
    fn severity_variant_order_is_pinned_low_before_high() {
        assert!(Severity::Low < Severity::High);
        assert_eq!(render_severity_text(Severity::Low), "low");
        assert_eq!(render_severity_text(Severity::High), "high");
    }
}
