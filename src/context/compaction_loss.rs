//! Wave-6 F101 — Compaction loss accounting: one record per compaction event (F101 slice 1). | Wave-6 HA-16 — compaction loss receipts for the TUI path.
//!
//!
//! Compaction partitions a history into kept-verbatim / tail-kept /
//! summarised / dropped. Until now the in-turn selection path discarded its
//! `summarised` vec unrecorded and the manual path reported counts only, so a
//! dropped decision surfaced hours later with nothing to diff against. This
//! module is the record both paths emit: per-entry partition with reasons,
//! token estimates before/after, the method that ran, and the retention
//! verdict for the in-turn path.
//!
//! Persistence: records ride on the turn's [`crate::provider::Answer`] for
//! the in-turn path and in the manual `/compact` outcome for that path, and
//! the caller settling the turn (or the manual compaction) writes them into
//! the session file as `CompactionLossRow` rows (format v7) via
//! [`append_records_to_session`]. The shape here is the serialised one
//! (`mn-compaction-loss/1`); the session crate carries it verbatim and the
//! chain stamping stays here, because only this module can recompute a
//! record's id over its stamped sequence and previous-hash fields.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};
use memnoth_context::compact::{Fact, FactKind, Selection};
use memnoth_context::{StableHasher, estimate_tokens, hex};
use memnoth_engine::{EntityKind, MemoryEngine};
use memnoth_session::{Message, Role};
use serde::{Deserialize, Serialize};

use crate::teams::ratio_label;

/// Wire schema of every record in this module.
pub const SCHEMA: &str = "mn-compaction-loss/1";

/// Method label for the deterministic in-turn selection path.
pub const METHOD_SELECTION: &str = "selection";

/// Method label for the model-summary manual path.
pub const METHOD_MODEL_SUMMARY: &str = "model_summary";

/// Classification source recorded on slice-1 entries: the speaker-role map
/// (`System`→Decision, `User`→Task, `Assistant`→Narrative, `Tool`→Path).
/// Content-based extraction is a later slice; until then every entry says
/// `role_map` so the coarse classification is visible, not hidden.
pub const KIND_SOURCE_ROLE_MAP: &str = "role_map";

/// What triggered a compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionTrigger {
    /// Per-turn selection under the prompt budget.
    InTurn,
    /// User-invoked `/compact`.
    Manual,
    /// Reserved for a future threshold-triggered path.
    Auto,
}

impl CompactionTrigger {
    /// Stable snake-case name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InTurn => "in_turn",
            Self::Manual => "manual",
            Self::Auto => "auto",
        }
    }
}

/// What happened to one source message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LossAction {
    /// Survived byte-for-byte (exact or pinned fact, or fit the budget).
    KeptVerbatim,
    /// Manual-path verbatim tail after the summary.
    TailKept,
    /// Folded into the manual path's summary text.
    Summarised,
    /// Left the working history entirely (in-turn narrative over budget —
    /// the honest label for the pre-record behaviour, which dropped these).
    Dropped,
}

impl LossAction {
    /// Stable snake-case name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::KeptVerbatim => "kept_verbatim",
            Self::TailKept => "tail_kept",
            Self::Summarised => "summarised",
            Self::Dropped => "dropped",
        }
    }

    /// Whether the message left the working history.
    pub fn is_lost(self) -> bool {
        matches!(self, Self::Summarised | Self::Dropped)
    }
}

/// A person's later action on one entry. Append-only; actions never rewrite
/// the original partition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FollowUpKind {
    /// Mark the entry must-survive for future compactions.
    Pin,
    /// Remove an earlier pin so the entry may be summarised again.
    Unpin,
    /// Acknowledge the loss and let it stand.
    Accept,
}

/// One source message's fate in a compaction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LossEntry {
    /// Index of the message in the before-history.
    pub src_index: usize,
    /// Speaker role (`user` / `assistant` / `system` / `tool`).
    pub role: String,
    /// Fact-kind name (`decision`, `path`, …, `narrative`).
    pub kind: String,
    /// How `kind` was assigned (`role_map` in slice 1).
    pub kind_source: String,
    /// What happened to the message.
    pub action: LossAction,
    /// Why: `exact`, `within_budget`, `over_budget`, `tail_boundary`.
    pub reason: String,
    /// Estimated tokens the message carried (chars/4, labelled estimate).
    pub tokens_est: usize,
    /// FNV-1a hex of the message text. Bodies are never stored here.
    pub content_hash: String,
    /// Exact-fact ids this entry carried (empty for narrative).
    pub exact_ids: Vec<String>,
}

/// Partition totals for one record. Invariant:
/// `kept_verbatim + tail_kept + summarised + dropped == before_messages`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LossCounts {
    /// Messages kept verbatim.
    pub kept_verbatim: usize,
    /// Messages kept as the manual path's verbatim tail.
    pub tail_kept: usize,
    /// Messages folded into a summary.
    pub summarised: usize,
    /// Messages dropped from the working history.
    pub dropped: usize,
    /// Messages in the before-history.
    pub before_messages: usize,
}

impl LossCounts {
    fn from_entries(entries: &[LossEntry]) -> Self {
        let mut counts = Self {
            before_messages: entries.len(),
            ..Self::default()
        };
        for entry in entries {
            match entry.action {
                LossAction::KeptVerbatim => counts.kept_verbatim += 1,
                LossAction::TailKept => counts.tail_kept += 1,
                LossAction::Summarised => counts.summarised += 1,
                LossAction::Dropped => counts.dropped += 1,
            }
        }
        counts
    }

    /// Whether the partition accounts for every before-message exactly once
    /// (by count; per-index uniqueness is checked on the record).
    pub fn accounts_all(&self) -> bool {
        self.kept_verbatim + self.tail_kept + self.summarised + self.dropped == self.before_messages
    }

    /// Messages that left the working history (summarised + dropped).
    pub fn lost(&self) -> usize {
        self.summarised + self.dropped
    }
}

/// A person-action appended to a record after the fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LossFollowUp {
    /// Pin or accept.
    pub kind: FollowUpKind,
    /// The entry it applies to (`LossEntry::src_index`).
    pub src_index: usize,
    /// When the action was taken, milliseconds since the epoch.
    pub at_ms: u64,
}

/// One compaction event's loss record (`mn-compaction-loss/1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionLossRecord {
    /// Always [`SCHEMA`].
    pub schema: String,
    /// Content hash over the canonical record body (see `stamp_id`).
    pub record_id: String,
    /// Position within the session's log; `None` until a log stamps it.
    pub seq_in_session: Option<usize>,
    /// Previous record's id in the session chain; `None` for the first.
    pub prev_hash: Option<String>,
    /// Session the compaction ran against.
    pub session_id: String,
    /// What triggered the compaction.
    pub trigger: CompactionTrigger,
    /// Where it ran from (`harness`, `cli`, …).
    pub surface: String,
    /// Verbatim focus instruction when the user gave one.
    pub focus_instruction: Option<String>,
    /// How the compaction ran ([`METHOD_SELECTION`] / [`METHOD_MODEL_SUMMARY`]).
    pub method: String,
    /// When the compaction ran, milliseconds since the epoch.
    pub at_ms: u64,
    /// Budget the selection ran under, when the path has one.
    pub budget_tokens: Option<usize>,
    /// Messages in the before-history.
    pub before_messages: usize,
    /// Estimated tokens in the before-history.
    pub before_tokens_est: usize,
    /// Messages in the after-history (summary + tail on the manual path).
    pub after_messages: usize,
    /// Estimated tokens in the after-history.
    pub after_tokens_est: usize,
    /// Partition totals; see [`LossCounts`].
    pub counts: LossCounts,
    /// One entry per before-message, in order.
    pub entries: Vec<LossEntry>,
    /// Whether exact-fact retention was verified for this event.
    pub retention_checked: bool,
    /// Retention failure names (`"<id> (missing)"` / `"(text changed)"`).
    pub retention_failures: Vec<String>,
    /// Exact facts alone exceeded the budget and were kept anyway.
    pub accepted_over_budget: bool,
    /// Append-only pin/accept actions taken after the event.
    pub follow_ups: Vec<LossFollowUp>,
}

impl CompactionLossRecord {
    /// Entries whose messages left the working history.
    pub fn lost_entries(&self) -> impl Iterator<Item = &LossEntry> {
        self.entries.iter().filter(|entry| entry.action.is_lost())
    }

    /// Lost entries the role map classified as decisions — the entries a
    /// person would pin first.
    pub fn dropped_decisions(&self) -> Vec<&LossEntry> {
        self.lost_entries()
            .filter(|entry| entry.kind == "decision")
            .collect()
    }

    /// Whether the partition is honest: counts account for every
    /// before-message and every `src_index` appears exactly once.
    pub fn is_partitioned(&self) -> bool {
        if !self.counts.accounts_all() || self.entries.len() != self.before_messages {
            return false;
        }
        let indices: BTreeSet<usize> = self.entries.iter().map(|entry| entry.src_index).collect();
        indices.len() == self.before_messages && indices.iter().copied().eq(0..self.before_messages)
    }

    /// Recompute `record_id` from the canonical body. Sequence and chain
    /// fields participate once a log has stamped them, so a reordered or
    /// edited record hashes differently.
    fn stamp_id(&mut self) {
        let mut hasher = StableHasher::new();
        let write = |hasher: &mut StableHasher, part: &str| hasher.write(part);
        write(&mut hasher, &self.schema);
        write(&mut hasher, &self.session_id);
        write(&mut hasher, self.trigger.as_str());
        write(&mut hasher, &self.surface);
        write(&mut hasher, &self.method);
        write(&mut hasher, &self.at_ms.to_string());
        write(
            &mut hasher,
            &self
                .seq_in_session
                .map_or_else(String::new, |seq| seq.to_string()),
        );
        write(&mut hasher, self.prev_hash.as_deref().unwrap_or(""));
        write(
            &mut hasher,
            &self
                .budget_tokens
                .map_or_else(String::new, |budget| budget.to_string()),
        );
        write(&mut hasher, &self.before_tokens_est.to_string());
        write(&mut hasher, &self.after_tokens_est.to_string());
        write(&mut hasher, &self.retention_failures.join(","));
        for entry in &self.entries {
            write(&mut hasher, &entry.src_index.to_string());
            write(&mut hasher, &entry.content_hash);
            write(&mut hasher, entry.action.as_str());
            write(&mut hasher, &entry.reason);
        }
        self.record_id = hex(hasher.finish());
    }
}

/// Cross-record totals: how many loss records came from each compaction path.
///
/// Distinct from [`LossCounts`], which partitions the messages of one record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LossPathCounts {
    /// In-turn selection records ([`CompactionTrigger::InTurn`]).
    pub selection: usize,
    /// Manual `/compact` records ([`CompactionTrigger::Manual`]).
    pub manual: usize,
    /// Every record, including triggers outside the two paths above.
    pub total: usize,
}

/// Pure aggregate over loss records, classified by their recorded trigger.
///
/// A record has no free-form `kind` field: its trigger is the explicit state
/// and [`CompactionTrigger::as_str`] is the stable name used to classify it
/// here. A record outside the two paths still contributes to `total`.
pub fn loss_counts(records: &[CompactionLossRecord]) -> LossPathCounts {
    let mut counts = LossPathCounts {
        total: records.len(),
        ..LossPathCounts::default()
    };
    for record in records {
        match record.trigger.as_str() {
            "in_turn" => counts.selection += 1,
            "manual" => counts.manual += 1,
            _ => {}
        }
    }
    counts
}

/// Render cross-record counts as one stable status line.
///
/// Pure: formats only the [`LossPathCounts`] fields, with no I/O and no
/// clock access. Records outside the two paths contribute only to `total`,
/// so `selection + manual` may be less than the rendered `total`.
pub fn render_loss_counts(counts: &LossPathCounts) -> String {
    format!(
        "loss selection={} manual={} total={}",
        counts.selection, counts.manual, counts.total
    )
}

/// Saturating total of the two recorded compaction paths: selection + manual.
///
/// Pure: reads only the [`LossPathCounts`] fields, with no I/O and no clock
/// access. Deliberately does **not** use [`LossPathCounts::total`]: that field
/// counts every record, including triggers outside the two paths (e.g.
/// [`CompactionTrigger::Auto`]), so it can exceed the named-path sum. Adding
/// the two named fields with `saturating_add` keeps the result defined at
/// [`usize::MAX`] rather than overflowing in a debug build.
pub fn loss_total(counts: &LossPathCounts) -> usize {
    counts.selection.saturating_add(counts.manual)
}

/// Manual records as an integer percentage of the two named compaction paths.
///
/// Pure: reads only the [`LossPathCounts`] fields, composing the denominator
/// through [`loss_total`] — with no I/O and no clock access. Using
/// [`loss_total`] rather than [`LossPathCounts::total`] means a record outside
/// the two paths (e.g. [`CompactionTrigger::Auto`]) does not dilute the ratio.
/// The product is computed in `u128` so a `usize::MAX` count cannot overflow
/// before the division. The result is `0` when the denominator is `0`, and is
/// clamped to `100`.
pub fn manual_share(counts: &LossPathCounts) -> u32 {
    let total = loss_total(counts);
    if total == 0 {
        return 0;
    }
    let percent = (counts.manual as u128 * 100) / (total as u128);
    percent.min(100) as u32
}

/// Selection records as an integer percentage of the two named compaction paths.
///
/// Pure: reads only the [`LossPathCounts`] fields, composing the denominator
/// through [`loss_total`] — with no I/O and no clock access. Using
/// [`loss_total`] rather than [`LossPathCounts::total`] means a record outside
/// the two paths (e.g. [`CompactionTrigger::Auto`]) does not dilute the ratio.
/// The product is computed in `u128` so a `usize::MAX` count cannot overflow
/// before the division. The result is `0` when the denominator is `0`, and is
/// clamped to `100`.
pub fn selection_share(counts: &LossPathCounts) -> u32 {
    let total = loss_total(counts);
    if total == 0 {
        return 0;
    }
    let percent = (counts.selection as u128 * 100) / (total as u128);
    percent.min(100) as u32
}

/// Triggers outside the two named compaction paths as an integer percentage
/// of every trigger.
///
/// Pure: reads only the [`LossPathCounts`] fields, composing the numerator
/// through [`loss_total`] — with no I/O and no clock access. The numerator is
/// `counts.total - loss_total`: records whose trigger is neither selection
/// nor manual (e.g. [`CompactionTrigger::Auto`]). Unlike [`manual_share`] and
/// [`selection_share`], the denominator is [`LossPathCounts::total`] — the
/// whole set of triggers being divided. Both the subtraction and the product
/// are computed in `u128`, so a `usize::MAX` count cannot overflow, and the
/// subtraction saturates if the named paths ever exceed `total`. The result
/// is `0` when `total` is `0`, and is clamped to `100`.
pub fn other_share(counts: &LossPathCounts) -> u32 {
    if counts.total == 0 {
        return 0;
    }
    let named = loss_total(counts) as u128;
    let other = (counts.total as u128).saturating_sub(named);
    let percent = (other * 100) / (counts.total as u128);
    percent.min(100) as u32
}

/// Render the three loss shares as one stable status line.
///
/// Pure: composes [`selection_share`], [`manual_share`] and [`other_share`],
/// with no I/O, no clock access and no new arithmetic. Each percentage is
/// computed by its existing helper, so a record outside the two named paths
/// shows up only in `other`.
pub fn render_shares(counts: &LossPathCounts) -> String {
    format!(
        "selection={}% manual={}% other={}%",
        selection_share(counts),
        manual_share(counts),
        other_share(counts)
    )
}

/// Saturating total of the three loss shares.
///
/// Pure: composes [`selection_share`], [`manual_share`] and [`other_share`],
/// with no I/O and no clock access and no new arithmetic beyond the addition.
/// Each constituent percentage is produced by its own helper and clamped to
/// `100`, so the three shares are independent and this sum can reach `300`
/// rather than being constrained to `100`. `saturating_add` keeps the result
/// defined at [`u32::MAX`] instead of overflowing in a debug build.
pub fn share_total(counts: &LossPathCounts) -> u32 {
    selection_share(counts)
        .saturating_add(manual_share(counts))
        .saturating_add(other_share(counts))
}

/// Short labels for the three loss shares, in `selection`, `manual`, `other`
/// order.
///
/// Pure: composes [`selection_share`], [`manual_share`] and [`other_share`] —
/// the one source of truth for each percentage — with [`ratio_label`], which
/// yields `none` at 0, `partial` for 1–99 and `full` at 100. No arithmetic or
/// classification is re-derived here, and there is no I/O or clock access.
/// Safe for every [`LossPathCounts`], `usize::MAX` fields included, because
/// each share helper scales through `u128`, clamps to 100 and defines an empty
/// denominator as zero.
pub fn share_labels(counts: &LossPathCounts) -> [&'static str; 3] {
    [
        ratio_label(selection_share(counts)),
        ratio_label(manual_share(counts)),
        ratio_label(other_share(counts)),
    ]
}

/// The three loss-share labels as a sequence, in `selection`, `manual`,
/// `other` order.
///
/// Pure: a direct composition of [`share_labels`] — the one source of truth
/// for the labels — with no I/O, no clock access and no re-derived arithmetic
/// or classification. Every case [`share_labels`] handles, empty counts and
/// `usize::MAX` fields included, is returned identically here.
pub fn label_sequence(counts: &LossPathCounts) -> [&'static str; 3] {
    share_labels(counts)
}

/// Headcounts of the three labels in a [`label_sequence`].
///
/// Pure: counts the three sequence entries by value, independent of their
/// position. Invariant: `none + partial + full == 3`, the fixed length of the
/// sequence. No I/O, no clock access and no re-derived arithmetic or
/// classification.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LabelCounts {
    /// Entries labelled `none` (a zero share).
    pub none: usize,
    /// Entries labelled `partial` (a share other than zero or a hundred).
    pub partial: usize,
    /// Entries labelled `full` (a share of a hundred).
    pub full: usize,
}

/// Count the labels in [`label_sequence`] by value.
///
/// Pure: folds [`label_sequence`] — the one source of truth for the labels —
/// matching each entry against the three names [`ratio_label`] can return,
/// with no I/O, no clock access and no re-derived arithmetic or
/// classification. Every case [`label_sequence`] handles, empty counts and
/// `usize::MAX` fields included, is counted identically here; the counts
/// always sum to three, and an unrecognised label (should the label set grow)
/// is skipped rather than attributed to a bucket it does not belong to.
pub fn label_counts(counts: &LossPathCounts) -> LabelCounts {
    let mut result = LabelCounts::default();
    for label in label_sequence(counts) {
        match label {
            "none" => result.none += 1,
            "partial" => result.partial += 1,
            "full" => result.full += 1,
            _ => {}
        }
    }
    result
}

/// Render the three label headcounts as one stable status line.
///
/// Pure: formats only the [`LabelCounts`] fields produced by [`label_counts`],
/// with no I/O, no clock access and no re-derived arithmetic or
/// classification. Safe for every [`LabelCounts`], including `usize::MAX`
/// fields, because the counts are formatted verbatim.
pub fn render_label_counts(counts: &LabelCounts) -> String {
    format!(
        "labels none={} partial={} full={}",
        counts.none, counts.partial, counts.full
    )
}

/// Classify a [`LabelCounts`] by which non-empty buckets it contains.
///
/// Pure: it reads only the counts' `partial` and `full` fields, performs no
/// I/O and no clock read, and uses only comparisons — no arithmetic. `full`
/// wins when `full > 0`, even if `partial` is also positive; otherwise
/// `partial` when `partial > 0`; otherwise `none`. The `none` field is
/// deliberately not consulted, so an all-zero (including empty) result is
/// `none`. This mirrors `crate::graph_compression::bucket_state` so the two
/// label-count views classify identically.
pub fn label_state(counts: &LabelCounts) -> &'static str {
    if counts.full > 0 {
        "full"
    } else if counts.partial > 0 {
        "partial"
    } else {
        "none"
    }
}

/// The speaker-role → fact-kind map shared by both compaction paths.
/// Coarse by construction (classification by speaker, not content); entries
/// carry [`KIND_SOURCE_ROLE_MAP`] so that stays visible.
pub fn role_kind(role: Role) -> FactKind {
    match role {
        Role::System => FactKind::Decision,
        Role::User => FactKind::Task,
        Role::Assistant => FactKind::Narrative,
        Role::Tool => FactKind::Path,
    }
}

/// Lowercase stable name for a fact kind.
pub fn kind_name(kind: FactKind) -> &'static str {
    match kind {
        FactKind::Decision => "decision",
        FactKind::Path => "path",
        FactKind::Symbol => "symbol",
        FactKind::Version => "version",
        FactKind::Task => "task",
        FactKind::Correction => "correction",
        FactKind::Narrative => "narrative",
    }
}

/// Lowercase stable name for a speaker role.
pub fn role_name(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

/// FNV-1a hex of a fact's text. This is the key a vault pin is stored under,
/// so the same fact in a later session finds the same pin.
pub fn content_hash(text: &str) -> String {
    let mut hasher = StableHasher::new();
    hasher.write(text);
    hex(hasher.finish())
}

/// Entity-name prefix for a vault pin. The rest of the name is the fact's
/// [`content_hash`].
pub const PIN_ENTITY_PREFIX: &str = "compaction-pin:";

/// Observation kind and confidence used for the pin row itself.
const PIN_OBSERVATION_KIND: &str = "fact";
const PIN_CONFIDENCE: f64 = 1.0;

/// The vault entity name that stores the pin for a fact content hash.
pub fn pin_entity_name(content_hash: &str) -> String {
    format!("{PIN_ENTITY_PREFIX}{content_hash}")
}

fn pin_observation_content(content_hash: &str) -> String {
    format!("compaction pin for {content_hash}")
}

fn engine_ms(at_ms: u64) -> i64 {
    i64::try_from(at_ms).unwrap_or(i64::MAX)
}

fn open_pin_vault(path: &Path) -> Result<MemoryEngine> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    memnoth_engine::open_vault(path)
        .with_context(|| format!("cannot open the vault at {}", path.display()))
}

/// Write a pin for one fact content hash to the vault as an observation.
///
/// The pin is its own entity (`compaction-pin:<hash>`) carrying one `fact`
/// observation. Writing is idempotent: an existing live pin is reused. When
/// `expires_at` is given, the pin entity is expiry-staged at that instant so
/// selection stops honouring it then without deleting its history.
///
/// `at_ms` is the instant the pin becomes valid (milliseconds since epoch).
pub fn persist_vault_pin(
    engine: &MemoryEngine,
    content_hash: &str,
    expires_at: Option<u64>,
    at_ms: u64,
) -> Result<i64> {
    let now = engine_ms(at_ms);
    let expiry = match expires_at {
        Some(ms) => Some(
            i64::try_from(ms)
                .map_err(|_| anyhow!("compaction pin expiry {ms} does not fit in a timestamp"))?,
        ),
        None => None,
    };
    if expiry.is_some_and(|ms| ms <= now) {
        bail!("compaction pin expiry must be after the pin instant");
    }
    let name = pin_entity_name(content_hash);
    let entity_id = match engine.find_entities_by_name(&name, now)?.into_iter().next() {
        Some(entity) => entity.id,
        None => engine.add_entity(EntityKind::Other, &name, PIN_CONFIDENCE, now)?,
    };
    engine.ingest_observation_idempotent(
        entity_id,
        &pin_observation_content(content_hash),
        PIN_OBSERVATION_KIND,
        PIN_CONFIDENCE,
        now,
    )?;
    if let Some(expiry) = expiry {
        engine.stage_expiry_entity(entity_id, expiry, "compaction pin expired", now)?;
    }
    Ok(entity_id)
}

/// Unpin a fact content hash in the vault. Returns `false` when no live pin
/// exists. Revocation closes the pin entity so selection stops honouring it.
pub fn remove_vault_pin(engine: &MemoryEngine, content_hash: &str, at_ms: u64) -> Result<bool> {
    let now = engine_ms(at_ms);
    let name = pin_entity_name(content_hash);
    let Some(entity) = engine.find_entities_by_name(&name, now)?.into_iter().next() else {
        return Ok(false);
    };
    engine.revoke_entity(entity.id, "compaction pin removed", now)?;
    Ok(true)
}

/// Whether a live pin observation for `content_hash` exists at `at_ms`.
///
/// Both unpinning (revoked entity) and expiry (`invalid_at`) remove the pin
/// from `find_entities_by_name` at or after that instant, so this follows the
/// vault's normal as-of rules.
pub fn vault_pin_active(engine: &MemoryEngine, content_hash: &str, at_ms: u64) -> Result<bool> {
    let now = engine_ms(at_ms);
    let name = pin_entity_name(content_hash);
    let Some(entity) = engine.find_entities_by_name(&name, now)?.into_iter().next() else {
        return Ok(false);
    };
    let expected = pin_observation_content(content_hash);
    let observations = engine.observations_for(entity.id, now)?;
    Ok(observations.iter().any(|observation| {
        observation.kind == PIN_OBSERVATION_KIND && observation.content == expected
    }))
}

/// Honour persisted vault pins on `facts` at `at_ms`.
///
/// A fact is marked pinned when its content hash has a live pin observation
/// in the vault. Returns how many facts were newly marked pinned.
pub fn apply_vault_pins(engine: &MemoryEngine, facts: &mut [Fact], at_ms: u64) -> Result<usize> {
    let mut marked = 0;
    for fact in facts.iter_mut().filter(|fact| !fact.pinned) {
        let hash = content_hash(&fact.text);
        if vault_pin_active(engine, &hash, at_ms)? {
            fact.pinned = true;
            marked += 1;
        }
    }
    Ok(marked)
}

/// [`apply_vault_pins`] against a vault path. A missing vault has no pins.
pub fn apply_vault_pins_at_path(
    vault_path: &Path,
    facts: &mut [Fact],
    at_ms: u64,
) -> Result<usize> {
    if !vault_path.is_file() {
        return Ok(0);
    }
    let engine = open_pin_vault(vault_path)?;
    apply_vault_pins(&engine, facts, at_ms)
}

/// Assemble a record from already-partitioned entries and stamp its id.
#[allow(clippy::too_many_arguments)]
fn assemble(
    session_id: &str,
    trigger: CompactionTrigger,
    surface: &str,
    focus_instruction: Option<String>,
    method: &str,
    at_ms: u64,
    budget_tokens: Option<usize>,
    after_messages: usize,
    after_tokens_est: usize,
    retention_checked: bool,
    accepted_over_budget: bool,
    entries: Vec<LossEntry>,
) -> CompactionLossRecord {
    let counts = LossCounts::from_entries(&entries);
    let before_tokens_est = entries.iter().map(|entry| entry.tokens_est).sum();
    let mut record = CompactionLossRecord {
        schema: SCHEMA.to_string(),
        record_id: String::new(),
        seq_in_session: None,
        prev_hash: None,
        session_id: session_id.to_string(),
        trigger,
        surface: surface.to_string(),
        focus_instruction,
        method: method.to_string(),
        at_ms,
        budget_tokens,
        before_messages: entries.len(),
        before_tokens_est,
        after_messages,
        after_tokens_est,
        counts,
        entries,
        retention_checked,
        retention_failures: Vec::new(),
        accepted_over_budget,
        follow_ups: Vec::new(),
    };
    record.stamp_id();
    record
}

/// Record for one in-turn selection. `roles` runs parallel to `facts`
/// (facts carry no speaker). Returns `None` when nothing was lost — a
/// no-op selection is not a compaction event — and always `None` on a
/// dry run: a dry run computes the partition but records nothing.
#[allow(clippy::too_many_arguments)]
pub fn record_from_selection(
    session_id: &str,
    trigger: CompactionTrigger,
    surface: &str,
    roles: &[Role],
    facts: &[Fact],
    selection: &Selection,
    budget_tokens: usize,
    after_messages: usize,
    after_tokens_est: usize,
    at_ms: u64,
    dry_run: bool,
) -> Option<CompactionLossRecord> {
    if dry_run || selection.summarised.is_empty() {
        return None;
    }
    let kept_ids: BTreeSet<&str> = selection.kept.iter().map(|fact| fact.id.as_str()).collect();
    let entries: Vec<LossEntry> = facts
        .iter()
        .enumerate()
        .map(|(index, fact)| {
            // Internal callers pass parallel slices; the fallback only
            // guards a programming error, never real histories.
            let role = roles.get(index).copied().unwrap_or(Role::Assistant);
            let exact = fact.kind.is_exact() || fact.pinned;
            let (action, reason) = if kept_ids.contains(fact.id.as_str()) {
                let reason = if exact { "exact" } else { "within_budget" };
                (LossAction::KeptVerbatim, reason)
            } else {
                (LossAction::Dropped, "over_budget")
            };
            LossEntry {
                src_index: index,
                role: role_name(role).to_string(),
                kind: kind_name(fact.kind).to_string(),
                kind_source: KIND_SOURCE_ROLE_MAP.to_string(),
                action,
                reason: reason.to_string(),
                tokens_est: estimate_tokens(&fact.text),
                content_hash: content_hash(&fact.text),
                exact_ids: exact.then(|| fact.id.clone()).into_iter().collect(),
            }
        })
        .collect();
    Some(assemble(
        session_id,
        trigger,
        surface,
        None,
        METHOD_SELECTION,
        at_ms,
        Some(budget_tokens),
        after_messages,
        after_tokens_est,
        true,
        selection.exact_over_budget(budget_tokens),
        entries,
    ))
}

/// Record for one manual summary compaction: every pre-tail message was
/// folded into the summary, the last `keep_tail` stayed verbatim.
/// Retention is not checked on this path yet (the gate is a later slice),
/// so the record says `retention_checked: false` rather than implying a
/// verdict. Returns `None` for an empty history and always `None` on a
/// dry run.
#[allow(clippy::too_many_arguments)]
pub fn record_from_manual(
    session_id: &str,
    surface: &str,
    messages: &[Message],
    summary: &str,
    keep_tail: usize,
    focus: Option<&str>,
    at_ms: u64,
    dry_run: bool,
) -> Option<CompactionLossRecord> {
    if dry_run || messages.is_empty() {
        return None;
    }
    let boundary = messages.len().saturating_sub(keep_tail);
    let mut after_tokens_est = estimate_tokens(summary);
    let entries: Vec<LossEntry> = messages
        .iter()
        .enumerate()
        .map(|(index, message)| {
            let kind = role_kind(message.role);
            let in_tail = index >= boundary;
            if in_tail {
                after_tokens_est += estimate_tokens(&message.content);
            }
            LossEntry {
                src_index: index,
                role: role_name(message.role).to_string(),
                kind: kind_name(kind).to_string(),
                kind_source: KIND_SOURCE_ROLE_MAP.to_string(),
                action: if in_tail {
                    LossAction::TailKept
                } else {
                    LossAction::Summarised
                },
                reason: "tail_boundary".to_string(),
                tokens_est: estimate_tokens(&message.content),
                content_hash: content_hash(&message.content),
                // Same synthetic id scheme the in-turn path assigns
                // (`h-<index>`), so exact entries line up across paths.
                exact_ids: kind
                    .is_exact()
                    .then(|| format!("h-{index}"))
                    .into_iter()
                    .collect(),
            }
        })
        .collect();
    let focus_instruction = focus
        .map(str::trim)
        .filter(|focus| !focus.is_empty())
        .map(str::to_string);
    Some(assemble(
        session_id,
        CompactionTrigger::Manual,
        surface,
        focus_instruction,
        METHOD_MODEL_SUMMARY,
        at_ms,
        None,
        1 + (messages.len() - boundary),
        after_tokens_est,
        false,
        false,
        entries,
    ))
}

/// In-memory, session-scoped log of loss records. Stamps each record with
/// its sequence position and the previous record's id, forming the hash
/// chain; [`append_records_to_session`] applies the same stamping against a
/// session file's existing rows, so the chain continues across saves and
/// reloads instead of restarting in each process.
#[derive(Clone, Debug, Default)]
pub struct CompactionLossLog {
    session_id: String,
    records: Vec<CompactionLossRecord>,
    vault_path: Option<PathBuf>,
}

impl CompactionLossLog {
    /// An empty log for one session, without a vault for pin persistence.
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            records: Vec::new(),
            vault_path: None,
        }
    }

    /// An empty log whose pins are persisted in the vault at `vault_path`.
    pub fn new_in_vault(session_id: impl Into<String>, vault_path: impl Into<PathBuf>) -> Self {
        Self {
            session_id: session_id.into(),
            records: Vec::new(),
            vault_path: Some(vault_path.into()),
        }
    }

    /// Attach the vault that pins are persisted in.
    pub fn with_vault(mut self, vault_path: impl Into<PathBuf>) -> Self {
        self.vault_path = Some(vault_path.into());
        self
    }

    /// The session this log belongs to.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Stamp and append one record, returning the stored copy.
    pub fn record(&mut self, mut record: CompactionLossRecord) -> &CompactionLossRecord {
        record.seq_in_session = Some(self.records.len());
        record.prev_hash = self.records.last().map(|last| last.record_id.clone());
        record.stamp_id();
        self.records.push(record);
        self.records.last().expect("just pushed")
    }

    /// Every record captured so far, in order.
    pub fn compaction_losses(&self) -> &[CompactionLossRecord] {
        &self.records
    }

    /// Pin one entry: write it to the vault as an observation and mark it
    /// must-survive for future compactions, in this session and later ones.
    ///
    /// The entry's content hash keys the pin, so a reopened session finds it
    /// again. The log must carry a vault (see [`Self::new_in_vault`]).
    ///
    /// Returns `false` when the record or entry does not exist.
    pub fn pin(&mut self, record_id: &str, src_index: usize) -> Result<bool> {
        self.pin_until(record_id, src_index, None)
    }

    /// Pin one entry until `expires_at` (milliseconds since epoch). When
    /// `expires_at` is `None`, the pin stays until [`Self::unpin`].
    ///
    /// Returns `false` when the record or entry does not exist.
    pub fn pin_until(
        &mut self,
        record_id: &str,
        src_index: usize,
        expires_at: Option<u64>,
    ) -> Result<bool> {
        let Some(content_hash) = self.entry_content_hash(record_id, src_index) else {
            return Ok(false);
        };
        let vault_path = self.pin_vault_path()?;
        let now = u64::try_from(memnoth_session::now_ms()).unwrap_or(0);
        let engine = open_pin_vault(vault_path)?;
        persist_vault_pin(&engine, &content_hash, expires_at, now)?;
        self.follow_up(FollowUpKind::Pin, record_id, src_index);
        Ok(true)
    }

    /// Remove a pin written for one entry so later selection no longer keeps
    /// it verbatim. Returns `false` when the record, entry, or live pin does
    /// not exist.
    pub fn unpin(&mut self, record_id: &str, src_index: usize) -> Result<bool> {
        let Some(content_hash) = self.entry_content_hash(record_id, src_index) else {
            return Ok(false);
        };
        let vault_path = self.pin_vault_path()?;
        if !vault_path.is_file() {
            return Ok(false);
        }
        let now = u64::try_from(memnoth_session::now_ms()).unwrap_or(0);
        let engine = open_pin_vault(vault_path)?;
        if !remove_vault_pin(&engine, &content_hash, now)? {
            return Ok(false);
        }
        self.follow_up(FollowUpKind::Unpin, record_id, src_index);
        Ok(true)
    }

    /// Accept one entry's loss: record that a person saw it and let it
    /// stand. Appended in memory only.
    ///
    /// Returns `false` when the record or entry does not exist.
    pub fn accept(&mut self, record_id: &str, src_index: usize) -> bool {
        self.follow_up(FollowUpKind::Accept, record_id, src_index)
    }

    fn pin_vault_path(&self) -> Result<&Path> {
        self.vault_path.as_deref().ok_or_else(|| {
            anyhow!(
                "compaction pin needs a vault; construct the log with CompactionLossLog::new_in_vault"
            )
        })
    }

    fn entry_content_hash(&self, record_id: &str, src_index: usize) -> Option<String> {
        self.records
            .iter()
            .find(|record| record.record_id == record_id)
            .and_then(|record| {
                record
                    .entries
                    .iter()
                    .find(|entry| entry.src_index == src_index)
            })
            .map(|entry| entry.content_hash.clone())
    }

    fn follow_up(&mut self, kind: FollowUpKind, record_id: &str, src_index: usize) -> bool {
        let Some(record) = self
            .records
            .iter_mut()
            .find(|record| record.record_id == record_id)
        else {
            return false;
        };
        if !record
            .entries
            .iter()
            .any(|entry| entry.src_index == src_index)
        {
            return false;
        }
        record.follow_ups.push(LossFollowUp {
            kind,
            src_index,
            at_ms: u64::try_from(memnoth_session::now_ms()).unwrap_or(0),
        });
        true
    }
}

/// Stamp each record onto `session`'s loss chain and append it as a session
/// row, returning the stamped copies in order.
///
/// The sequence position and previous-hash link are taken from the rows the
/// session already carries — including rows a reload brought back — so the
/// chain continues across saves rather than restarting at zero in a new
/// process. Each record's id is recomputed after stamping, counts included.
pub fn append_records_to_session(
    session: &mut memnoth_session::Session,
    records: &[CompactionLossRecord],
) -> anyhow::Result<Vec<CompactionLossRecord>> {
    let mut stamped = Vec::with_capacity(records.len());
    for record in records {
        let mut record = record.clone();
        record.seq_in_session = Some(session.compaction_losses().len());
        record.prev_hash = session
            .compaction_losses()
            .last()
            .and_then(memnoth_session::CompactionLossRow::record_id)
            .map(str::to_string);
        record.stamp_id();
        let loss = serde_json::to_value(&record)
            .map_err(anyhow::Error::from)
            .context("serialising a compaction loss record for the session file")?;
        session.append_loss_record(memnoth_session::CompactionLossRow::new(loss));
        stamped.push(record);
    }
    Ok(stamped)
}

/// The loss records a loaded session carries, in chain order.
///
/// The inverse of [`append_records_to_session`]: each row's payload is read
/// back as a [`CompactionLossRecord`]. A payload that no longer parses is an
/// error naming the row, never a silently shortened chain.
pub fn records_from_session(
    session: &memnoth_session::Session,
) -> anyhow::Result<Vec<CompactionLossRecord>> {
    session
        .compaction_losses()
        .iter()
        .enumerate()
        .map(|(index, row)| {
            serde_json::from_value(row.loss.clone())
                .map_err(anyhow::Error::from)
                .with_context(|| {
                    format!("compaction loss record {index} in session {}", session.id)
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use memnoth_context::compact::select;

    fn fabricated_facts() -> Vec<Fact> {
        vec![
            Fact::new("h-0", FactKind::Decision, "ship behind the flag"),
            Fact::new("h-1", FactKind::Path, "src/login.rs"),
            Fact::narrative("h-2", "tried the long way around the redirect"),
            Fact::narrative("h-3", "then a shorter path through the handler"),
        ]
    }

    fn fabricated_roles() -> Vec<Role> {
        vec![Role::System, Role::Tool, Role::Assistant, Role::Assistant]
    }

    #[test]
    fn compact_selection_records_partition_counts() {
        let facts = fabricated_facts();
        // Budget fits the exact facts only; both narratives are summarised
        // by the selection (and dropped by today's caller — recorded now).
        let selection = select(&facts, 10);
        assert_eq!(selection.summarised.len(), 2);

        let record = record_from_selection(
            "sess-1",
            CompactionTrigger::InTurn,
            "harness",
            &fabricated_roles(),
            &facts,
            &selection,
            10,
            selection.kept.len(),
            selection.tokens,
            1_700_000_000_000,
            false,
        )
        .expect("a lossy selection must yield a record");

        assert_eq!(record.schema, SCHEMA);
        assert_eq!(record.method, METHOD_SELECTION);
        assert_eq!(record.trigger, CompactionTrigger::InTurn);
        assert_eq!(record.before_messages, 4);
        assert_eq!(record.counts.kept_verbatim, 2);
        assert_eq!(record.counts.dropped, 2);
        assert_eq!(record.counts.summarised, 0);
        assert_eq!(record.counts.tail_kept, 0);
        assert!(record.counts.accounts_all());
        assert!(record.is_partitioned());
        assert!(record.before_tokens_est > record.after_tokens_est);
        assert!(record.retention_checked);
        assert_eq!(record.lost_entries().count(), 2);
        assert!(
            record
                .lost_entries()
                .all(|entry| entry.kind == "narrative" && entry.reason == "over_budget")
        );
        assert_eq!(record.entries[0].kind, "decision");
        assert_eq!(record.entries[0].exact_ids, vec!["h-0".to_string()]);
        assert!(record.entries[2].exact_ids.is_empty());
        assert!(!record.record_id.is_empty());
        assert_eq!(record.seq_in_session, None);
    }

    #[test]
    fn compact_selection_without_loss_records_nothing() {
        let facts = fabricated_facts();
        let selection = select(&facts, 10_000);
        assert!(selection.summarised.is_empty());
        let record = record_from_selection(
            "sess-1",
            CompactionTrigger::InTurn,
            "harness",
            &fabricated_roles(),
            &facts,
            &selection,
            10_000,
            selection.kept.len(),
            selection.tokens,
            1_700_000_000_000,
            false,
        );
        assert!(record.is_none(), "a no-op selection is not an event");
    }

    #[test]
    fn compact_dry_run_records_nothing() {
        let facts = fabricated_facts();
        let selection = select(&facts, 10);
        let mut log = CompactionLossLog::new("sess-1");

        let selection_record = record_from_selection(
            "sess-1",
            CompactionTrigger::InTurn,
            "harness",
            &fabricated_roles(),
            &facts,
            &selection,
            10,
            selection.kept.len(),
            selection.tokens,
            1_700_000_000_000,
            true,
        );
        assert!(selection_record.is_none());
        if let Some(record) = selection_record {
            log.record(record);
        }

        let messages = fabricated_messages();
        let manual_record = record_from_manual(
            "sess-1",
            "cli",
            &messages,
            "summary",
            2,
            None,
            1_700_000_000_000,
            true,
        );
        assert!(manual_record.is_none());
        if let Some(record) = manual_record {
            log.record(record);
        }

        assert!(log.compaction_losses().is_empty());
    }

    fn fabricated_messages() -> Vec<Message> {
        vec![
            Message::new(
                Role::User,
                "fix the redirect on the login page when the session token expires",
            ),
            Message::new(
                Role::Assistant,
                "edited src/login.rs and taught the session handler to refresh tokens",
            ),
            Message::new(Role::User, "now add a test"),
            Message::new(Role::Assistant, "added tests/login.rs"),
        ]
    }

    #[test]
    fn manual_compact_records_summary_and_tail() {
        let messages = fabricated_messages();
        let record = record_from_manual(
            "payments",
            "cli",
            &messages,
            "the redirect was fixed in src/login.rs",
            2,
            Some("keep the auth decisions"),
            1_700_000_000_000,
            false,
        )
        .expect("a manual compaction must yield a record");

        assert_eq!(record.trigger, CompactionTrigger::Manual);
        assert_eq!(record.method, METHOD_MODEL_SUMMARY);
        assert_eq!(
            record.focus_instruction.as_deref(),
            Some("keep the auth decisions")
        );
        assert_eq!(record.before_messages, 4);
        assert_eq!(record.after_messages, 3, "summary + two tail messages");
        assert_eq!(record.counts.summarised, 2);
        assert_eq!(record.counts.tail_kept, 2);
        assert_eq!(record.counts.dropped, 0);
        assert_eq!(record.counts.kept_verbatim, 0);
        assert!(record.is_partitioned());
        assert!(
            !record.retention_checked,
            "the manual gate is a later slice; the record must not imply it"
        );
        assert_eq!(record.entries[0].action, LossAction::Summarised);
        assert_eq!(record.entries[0].reason, "tail_boundary");
        assert_eq!(record.entries[3].action, LossAction::TailKept);
        assert_eq!(record.entries[1].kind, "narrative");
        assert_eq!(record.entries[1].exact_ids.len(), 0);
        assert_eq!(record.entries[2].exact_ids, vec!["h-2".to_string()]);
        assert!(record.before_tokens_est > record.after_tokens_est);
    }

    #[test]
    fn loss_log_accessor_stamps_chain_and_follow_ups() {
        let facts = fabricated_facts();
        let selection = select(&facts, 10);
        let first = record_from_selection(
            "sess-1",
            CompactionTrigger::InTurn,
            "harness",
            &fabricated_roles(),
            &facts,
            &selection,
            10,
            selection.kept.len(),
            selection.tokens,
            1_700_000_000_000,
            false,
        )
        .unwrap();
        let messages = fabricated_messages();
        let second = record_from_manual(
            "sess-1",
            "cli",
            &messages,
            "summary",
            1,
            None,
            1_700_000_100_000,
            false,
        )
        .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let vault_path = dir.path().join("vault.db");
        let mut log = CompactionLossLog::new_in_vault("sess-1", vault_path);
        log.record(first);
        let second_id = log.record(second).record_id.clone();

        let losses = log.compaction_losses();
        assert_eq!(losses.len(), 2);
        assert_eq!(losses[0].seq_in_session, Some(0));
        assert_eq!(losses[0].prev_hash, None);
        assert_eq!(losses[1].seq_in_session, Some(1));
        assert_eq!(
            losses[1].prev_hash.as_deref(),
            Some(losses[0].record_id.as_str())
        );
        assert_ne!(losses[0].record_id, second_id);

        let first_id = losses[0].record_id.clone();
        assert!(
            log.pin(&first_id, 2).unwrap(),
            "pinning a lost entry appends and persists"
        );
        assert!(log.accept(&second_id, 0), "accepting an entry appends");
        assert!(!log.pin(&first_id, 99).unwrap(), "unknown entry is refused");
        assert!(
            !log.accept("no-such-record", 0),
            "unknown record is refused"
        );

        let losses = log.compaction_losses();
        assert_eq!(losses[0].follow_ups.len(), 1);
        assert_eq!(losses[0].follow_ups[0].kind, FollowUpKind::Pin);
        assert_eq!(losses[0].follow_ups[0].src_index, 2);
        assert_eq!(losses[1].follow_ups.len(), 1);
        assert_eq!(losses[1].follow_ups[0].kind, FollowUpKind::Accept);
    }

    fn selection_record(session_id: &str, at_ms: u64) -> CompactionLossRecord {
        let facts = fabricated_facts();
        let selection = select(&facts, 10);
        record_from_selection(
            session_id,
            CompactionTrigger::InTurn,
            "harness",
            &fabricated_roles(),
            &facts,
            &selection,
            10,
            selection.kept.len(),
            selection.tokens,
            at_ms,
            false,
        )
        .expect("a lossy selection must yield a record")
    }

    #[test]
    fn compact_records_persist_to_a_session_and_reload_with_the_chain_intact() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = memnoth_session::Session::new("m");
        session.id = "sess-1".to_string();
        session.user("fix the redirect on the login page");
        session.assistant("edited src/login.rs");

        let first = selection_record("sess-1", 1_700_000_000_000);
        let second = record_from_manual(
            "sess-1",
            "cli",
            &fabricated_messages(),
            "summary",
            1,
            None,
            1_700_000_100_000,
            false,
        )
        .expect("a manual compaction must yield a record");
        let stamped =
            append_records_to_session(&mut session, &[first, second]).expect("appending records");
        assert_eq!(stamped.len(), 2);
        assert_eq!(stamped[0].seq_in_session, Some(0));
        assert_eq!(stamped[0].prev_hash, None);
        assert_eq!(stamped[1].seq_in_session, Some(1));
        assert_eq!(
            stamped[1].prev_hash.as_deref(),
            Some(stamped[0].record_id.as_str())
        );
        assert_eq!(session.compaction_losses().len(), 2);

        let path = session.save(dir.path()).unwrap();
        assert_eq!(memnoth_session::load_loss_records(&path).unwrap().len(), 2);

        let back = memnoth_session::Session::load(&path).unwrap();
        assert_eq!(
            records_from_session(&back).expect("reading records back"),
            stamped,
            "every field, chain links included, survives save and reload"
        );
        assert_eq!(back.messages.len(), 2, "loss rows are not messages");

        // The chain continues after a reload instead of restarting: a third
        // record appended to the reloaded session links to the second.
        let mut back = back;
        let third = selection_record("sess-1", 1_700_000_200_000);
        let mut expected = stamped.clone();
        expected.extend(
            append_records_to_session(&mut back, &[third]).expect("appending after reload"),
        );
        assert_eq!(expected[2].seq_in_session, Some(2));
        assert_eq!(
            expected[2].prev_hash.as_deref(),
            Some(expected[1].record_id.as_str())
        );

        let path = back.save(dir.path()).unwrap();
        let again = memnoth_session::Session::load(&path).unwrap();
        assert_eq!(
            records_from_session(&again).expect("reading the extended chain back"),
            expected
        );
    }

    #[test]
    fn compact_records_from_a_session_without_loss_rows_are_empty() {
        let mut session = memnoth_session::Session::new("m");
        assert!(session.compaction_losses().is_empty());
        assert!(
            records_from_session(&session)
                .expect("no rows, no error")
                .is_empty()
        );
        let stamped = append_records_to_session(&mut session, &[]).expect("appending nothing");
        assert!(stamped.is_empty());
        assert!(session.compaction_losses().is_empty());
    }

    #[test]
    fn loss_counts_separates_selection_and_manual_records() {
        let records = vec![
            selection_record("sess-1", 1_700_000_000_000),
            selection_record("sess-1", 1_700_000_100_000),
            record_from_manual(
                "sess-1",
                "cli",
                &fabricated_messages(),
                "summary",
                2,
                None,
                1_700_000_200_000,
                false,
            )
            .expect("a manual compaction must yield a record"),
        ];

        let counts = loss_counts(&records);
        assert_eq!(counts.selection, 2);
        assert_eq!(counts.manual, 1);
        assert_eq!(counts.total, 3);
    }

    #[test]
    fn loss_counts_of_no_records_is_zero() {
        let counts = loss_counts(&[]);
        assert_eq!(counts, LossPathCounts::default());
        assert_eq!(counts.selection, 0);
        assert_eq!(counts.manual, 0);
        assert_eq!(counts.total, 0);
    }

    #[test]
    fn loss_counts_keeps_other_triggers_in_the_total_only() {
        let mut auto = selection_record("sess-1", 1_700_000_000_000);
        auto.trigger = CompactionTrigger::Auto;

        let counts = loss_counts(&[auto]);
        assert_eq!(counts.selection, 0);
        assert_eq!(counts.manual, 0);
        assert_eq!(counts.total, 1);
    }

    #[test]
    fn render_loss_counts_formats_counts_exactly() {
        let cases: &[(&str, LossPathCounts, &str)] = &[
            (
                "empty",
                LossPathCounts::default(),
                "loss selection=0 manual=0 total=0",
            ),
            (
                "selection-only",
                LossPathCounts {
                    selection: 3,
                    manual: 0,
                    total: 3,
                },
                "loss selection=3 manual=0 total=3",
            ),
            (
                "manual-only",
                LossPathCounts {
                    selection: 0,
                    manual: 2,
                    total: 2,
                },
                "loss selection=0 manual=2 total=2",
            ),
            (
                "mixed",
                LossPathCounts {
                    selection: 4,
                    manual: 1,
                    total: 5,
                },
                "loss selection=4 manual=1 total=5",
            ),
            (
                "total-includes-other-triggers",
                LossPathCounts {
                    selection: 2,
                    manual: 1,
                    total: 4,
                },
                "loss selection=2 manual=1 total=4",
            ),
        ];
        for (name, counts, expected) in cases {
            assert_eq!(render_loss_counts(counts), *expected, "case: {name}");
        }
    }

    #[test]
    fn loss_total_sums_selection_and_manual_with_saturating_add() {
        let cases: &[(&str, LossPathCounts, usize)] = &[
            ("empty", LossPathCounts::default(), 0),
            (
                "selection-only",
                LossPathCounts {
                    selection: 3,
                    manual: 0,
                    total: 3,
                },
                3,
            ),
            (
                "manual-only",
                LossPathCounts {
                    selection: 0,
                    manual: 2,
                    total: 2,
                },
                2,
            ),
            (
                "mixed",
                LossPathCounts {
                    selection: 4,
                    manual: 1,
                    total: 5,
                },
                5,
            ),
            (
                "total-includes-other-triggers",
                LossPathCounts {
                    selection: 2,
                    manual: 1,
                    total: 4,
                },
                3,
            ),
            (
                "overflow-saturates",
                LossPathCounts {
                    selection: usize::MAX,
                    manual: 1,
                    total: usize::MAX,
                },
                usize::MAX,
            ),
        ];
        for (name, counts, expected) in cases {
            assert_eq!(loss_total(counts), *expected, "case: {name}");
        }
    }

    #[test]
    fn manual_share_is_integer_percent_of_loss_total() {
        let large = usize::MAX / 100 + 1;
        let cases: &[(&str, LossPathCounts, u32)] = &[
            ("empty", LossPathCounts::default(), 0),
            (
                "selection-only",
                LossPathCounts {
                    selection: 3,
                    manual: 0,
                    total: 3,
                },
                0,
            ),
            (
                "manual-only",
                LossPathCounts {
                    selection: 0,
                    manual: 2,
                    total: 2,
                },
                100,
            ),
            (
                "mixed",
                LossPathCounts {
                    selection: 4,
                    manual: 1,
                    total: 5,
                },
                20,
            ),
            (
                "truncates-to-integer",
                LossPathCounts {
                    selection: 2,
                    manual: 1,
                    total: 3,
                },
                33,
            ),
            (
                "total-includes-other-triggers",
                LossPathCounts {
                    selection: 2,
                    manual: 1,
                    total: 4,
                },
                33,
            ),
            (
                "u128-overflow",
                LossPathCounts {
                    selection: usize::MAX,
                    manual: usize::MAX,
                    total: usize::MAX,
                },
                100,
            ),
            (
                "large-values-half",
                LossPathCounts {
                    selection: large,
                    manual: large,
                    total: large.saturating_mul(2),
                },
                50,
            ),
        ];
        for (name, counts, expected) in cases {
            assert_eq!(manual_share(counts), *expected, "case: {name}");
        }
    }

    #[test]
    fn selection_share_is_integer_percent_of_loss_total() {
        let large = usize::MAX / 100 + 1;
        let cases: &[(&str, LossPathCounts, u32)] = &[
            ("empty", LossPathCounts::default(), 0),
            (
                "selection-only",
                LossPathCounts {
                    selection: 3,
                    manual: 0,
                    total: 3,
                },
                100,
            ),
            (
                "manual-only",
                LossPathCounts {
                    selection: 0,
                    manual: 2,
                    total: 2,
                },
                0,
            ),
            (
                "mixed",
                LossPathCounts {
                    selection: 4,
                    manual: 1,
                    total: 5,
                },
                80,
            ),
            (
                "truncates-to-integer",
                LossPathCounts {
                    selection: 2,
                    manual: 1,
                    total: 3,
                },
                66,
            ),
            (
                "total-includes-other-triggers",
                LossPathCounts {
                    selection: 2,
                    manual: 1,
                    total: 4,
                },
                66,
            ),
            (
                "u128-overflow",
                LossPathCounts {
                    selection: usize::MAX,
                    manual: usize::MAX,
                    total: usize::MAX,
                },
                100,
            ),
            (
                "large-values-half",
                LossPathCounts {
                    selection: large,
                    manual: large,
                    total: large.saturating_mul(2),
                },
                50,
            ),
        ];
        for (name, counts, expected) in cases {
            assert_eq!(selection_share(counts), *expected, "case: {name}");
        }
    }

    #[test]
    fn other_share_is_integer_percent_of_triggers_outside_the_named_paths() {
        let large = usize::MAX / 100 + 1;
        let cases: &[(&str, LossPathCounts, u32)] = &[
            ("empty", LossPathCounts::default(), 0),
            (
                "selection-only",
                LossPathCounts {
                    selection: 3,
                    manual: 0,
                    total: 3,
                },
                0,
            ),
            (
                "manual-only",
                LossPathCounts {
                    selection: 0,
                    manual: 2,
                    total: 2,
                },
                0,
            ),
            (
                "mixed-without-other",
                LossPathCounts {
                    selection: 4,
                    manual: 1,
                    total: 5,
                },
                0,
            ),
            (
                "mixed-with-other",
                LossPathCounts {
                    selection: 2,
                    manual: 1,
                    total: 4,
                },
                25,
            ),
            (
                "all-other",
                LossPathCounts {
                    selection: 0,
                    manual: 0,
                    total: 3,
                },
                100,
            ),
            (
                "truncates-to-integer",
                LossPathCounts {
                    selection: 1,
                    manual: 1,
                    total: 3,
                },
                33,
            ),
            (
                "large-values-half",
                LossPathCounts {
                    selection: large,
                    manual: 0,
                    total: large.saturating_mul(2),
                },
                50,
            ),
            (
                "u128-overflow",
                LossPathCounts {
                    selection: usize::MAX,
                    manual: usize::MAX,
                    total: usize::MAX,
                },
                0,
            ),
            (
                "named-exceeds-total-saturates",
                LossPathCounts {
                    selection: 3,
                    manual: 1,
                    total: 2,
                },
                0,
            ),
        ];
        for (name, counts, expected) in cases {
            assert_eq!(other_share(counts), *expected, "case: {name}");
        }
    }

    #[test]
    fn render_shares_formats_the_three_shares_exactly() {
        let large = usize::MAX / 100 + 1;
        let cases: &[(&str, LossPathCounts, &str)] = &[
            (
                "empty",
                LossPathCounts::default(),
                "selection=0% manual=0% other=0%",
            ),
            (
                "selection-only",
                LossPathCounts {
                    selection: 3,
                    manual: 0,
                    total: 3,
                },
                "selection=100% manual=0% other=0%",
            ),
            (
                "manual-only",
                LossPathCounts {
                    selection: 0,
                    manual: 2,
                    total: 2,
                },
                "selection=0% manual=100% other=0%",
            ),
            (
                "mixed",
                LossPathCounts {
                    selection: 4,
                    manual: 1,
                    total: 5,
                },
                "selection=80% manual=20% other=0%",
            ),
            (
                "mixed-with-other",
                LossPathCounts {
                    selection: 2,
                    manual: 1,
                    total: 4,
                },
                "selection=66% manual=33% other=25%",
            ),
            (
                "all-other",
                LossPathCounts {
                    selection: 0,
                    manual: 0,
                    total: 3,
                },
                "selection=0% manual=0% other=100%",
            ),
            (
                "u128-overflow",
                LossPathCounts {
                    selection: usize::MAX,
                    manual: usize::MAX,
                    total: usize::MAX,
                },
                "selection=100% manual=100% other=0%",
            ),
            (
                "large-values-half",
                LossPathCounts {
                    selection: large,
                    manual: large,
                    total: large.saturating_mul(2),
                },
                "selection=50% manual=50% other=0%",
            ),
        ];
        for (name, counts, expected) in cases {
            assert_eq!(render_shares(counts), *expected, "case: {name}");
        }
    }

    #[test]
    fn share_total_is_saturating_sum_of_the_three_shares() {
        let large = usize::MAX / 100 + 1;
        let cases: &[(&str, LossPathCounts, u32)] = &[
            ("empty", LossPathCounts::default(), 0),
            (
                "selection-only",
                LossPathCounts {
                    selection: 3,
                    manual: 0,
                    total: 3,
                },
                100,
            ),
            (
                "manual-only",
                LossPathCounts {
                    selection: 0,
                    manual: 2,
                    total: 2,
                },
                100,
            ),
            (
                "all-other",
                LossPathCounts {
                    selection: 0,
                    manual: 0,
                    total: 3,
                },
                100,
            ),
            (
                "mixed",
                LossPathCounts {
                    selection: 4,
                    manual: 1,
                    total: 5,
                },
                100,
            ),
            (
                "mixed-with-other",
                LossPathCounts {
                    selection: 2,
                    manual: 1,
                    total: 4,
                },
                124,
            ),
            (
                "large-values-half",
                LossPathCounts {
                    selection: large,
                    manual: large,
                    total: large.saturating_mul(2),
                },
                100,
            ),
            (
                "u128-overflow",
                LossPathCounts {
                    selection: usize::MAX,
                    manual: usize::MAX,
                    total: usize::MAX,
                },
                200,
            ),
        ];
        for (name, counts, expected) in cases {
            assert_eq!(share_total(counts), *expected, "case: {name}");
        }
    }

    #[test]
    fn share_labels_maps_each_share_through_ratio_label() {
        let cases: &[(&str, LossPathCounts, [&str; 3])] = &[
            ("empty", LossPathCounts::default(), ["none", "none", "none"]),
            (
                "all-selection",
                LossPathCounts {
                    selection: 3,
                    manual: 0,
                    total: 3,
                },
                ["full", "none", "none"],
            ),
            (
                "all-manual",
                LossPathCounts {
                    selection: 0,
                    manual: 2,
                    total: 2,
                },
                ["none", "full", "none"],
            ),
            (
                "all-other",
                LossPathCounts {
                    selection: 0,
                    manual: 0,
                    total: 3,
                },
                ["none", "none", "full"],
            ),
            (
                "mixed",
                LossPathCounts {
                    selection: 4,
                    manual: 1,
                    total: 5,
                },
                ["partial", "partial", "none"],
            ),
            (
                "mixed-with-other",
                LossPathCounts {
                    selection: 2,
                    manual: 1,
                    total: 4,
                },
                ["partial", "partial", "partial"],
            ),
        ];
        for (name, counts, expected) in cases {
            assert_eq!(share_labels(counts), *expected, "case: {name}");
        }
    }

    #[test]
    fn label_sequence_is_share_labels_composition() {
        let cases: &[(&str, LossPathCounts, [&str; 3])] = &[
            ("empty", LossPathCounts::default(), ["none", "none", "none"]),
            (
                "all-selection",
                LossPathCounts {
                    selection: 3,
                    manual: 0,
                    total: 3,
                },
                ["full", "none", "none"],
            ),
            (
                "all-manual",
                LossPathCounts {
                    selection: 0,
                    manual: 2,
                    total: 2,
                },
                ["none", "full", "none"],
            ),
            (
                "all-other",
                LossPathCounts {
                    selection: 0,
                    manual: 0,
                    total: 3,
                },
                ["none", "none", "full"],
            ),
            (
                "mixed",
                LossPathCounts {
                    selection: 4,
                    manual: 1,
                    total: 5,
                },
                ["partial", "partial", "none"],
            ),
            (
                "mixed-with-other",
                LossPathCounts {
                    selection: 2,
                    manual: 1,
                    total: 4,
                },
                ["partial", "partial", "partial"],
            ),
        ];
        for (name, counts, expected) in cases {
            assert_eq!(label_sequence(counts), *expected, "case: {name}");
            assert_eq!(label_sequence(counts), share_labels(counts), "case: {name}");
        }
    }

    #[test]
    fn label_counts_tallies_label_sequence_by_value() {
        let cases: &[(&str, LossPathCounts, LabelCounts)] = &[
            (
                "empty",
                LossPathCounts::default(),
                LabelCounts {
                    none: 3,
                    partial: 0,
                    full: 0,
                },
            ),
            (
                "mixed",
                LossPathCounts {
                    selection: 4,
                    manual: 1,
                    total: 5,
                },
                LabelCounts {
                    none: 1,
                    partial: 2,
                    full: 0,
                },
            ),
            (
                "all-one-label-partial",
                LossPathCounts {
                    selection: 2,
                    manual: 1,
                    total: 4,
                },
                LabelCounts {
                    none: 0,
                    partial: 3,
                    full: 0,
                },
            ),
            (
                "one-full",
                LossPathCounts {
                    selection: 3,
                    manual: 0,
                    total: 3,
                },
                LabelCounts {
                    none: 2,
                    partial: 0,
                    full: 1,
                },
            ),
        ];
        for (name, counts, expected) in cases {
            let actual = label_counts(counts);
            assert_eq!(actual, *expected, "case: {name}");
            assert_eq!(
                actual.none + actual.partial + actual.full,
                3,
                "case: {name}"
            );
            // Each bucket is cross-checked against the source sequence.
            let labels = label_sequence(counts);
            assert_eq!(
                actual.none,
                labels.iter().filter(|label| **label == "none").count(),
                "case: {name}"
            );
            assert_eq!(
                actual.partial,
                labels.iter().filter(|label| **label == "partial").count(),
                "case: {name}"
            );
            assert_eq!(
                actual.full,
                labels.iter().filter(|label| **label == "full").count(),
                "case: {name}"
            );
        }
    }

    #[test]
    fn render_label_counts_formats_counts_exactly() {
        let max = usize::MAX.to_string();
        let cases: &[(&str, LabelCounts, String)] = &[
            (
                "empty",
                LabelCounts::default(),
                "labels none=0 partial=0 full=0".to_string(),
            ),
            (
                "mixed",
                LabelCounts {
                    none: 1,
                    partial: 2,
                    full: 0,
                },
                "labels none=1 partial=2 full=0".to_string(),
            ),
            (
                "all-partial",
                LabelCounts {
                    none: 0,
                    partial: 3,
                    full: 0,
                },
                "labels none=0 partial=3 full=0".to_string(),
            ),
            (
                "u64-max",
                LabelCounts {
                    none: usize::MAX,
                    partial: usize::MAX,
                    full: usize::MAX,
                },
                format!("labels none={max} partial={max} full={max}"),
            ),
        ];
        for (name, counts, expected) in cases {
            assert_eq!(render_label_counts(counts), *expected, "case: {name}");
        }
    }

    #[test]
    fn label_state_classifies_all_cases() {
        let cases: &[(&str, LabelCounts, &str)] = &[
            ("empty", LabelCounts::default(), "none"),
            (
                "none-only",
                LabelCounts {
                    none: 3,
                    partial: 0,
                    full: 0,
                },
                "none",
            ),
            (
                "partial-only",
                LabelCounts {
                    none: 0,
                    partial: 5,
                    full: 0,
                },
                "partial",
            ),
            (
                "all-one-label-partial",
                LabelCounts {
                    none: 0,
                    partial: 3,
                    full: 0,
                },
                "partial",
            ),
            (
                "full-only",
                LabelCounts {
                    none: 0,
                    partial: 0,
                    full: 7,
                },
                "full",
            ),
            (
                "all-one-label-full",
                LabelCounts {
                    none: 0,
                    partial: 0,
                    full: 3,
                },
                "full",
            ),
            (
                "mixed-none-and-partial",
                LabelCounts {
                    none: 2,
                    partial: 5,
                    full: 0,
                },
                "partial",
            ),
            (
                "mixed-full-wins",
                LabelCounts {
                    none: 1,
                    partial: 2,
                    full: 3,
                },
                "full",
            ),
            (
                "mixed-full-wins-even-when-outnumbered",
                LabelCounts {
                    none: 9,
                    partial: 4,
                    full: 1,
                },
                "full",
            ),
            (
                "max-values-full-wins",
                LabelCounts {
                    none: usize::MAX,
                    partial: usize::MAX,
                    full: usize::MAX,
                },
                "full",
            ),
        ];
        for (name, counts, expected) in cases {
            assert_eq!(label_state(counts), *expected, "case: {name}");
        }
    }

    #[test]
    fn a_pin_persists_to_the_vault_and_a_reopened_session_still_prefers_it() {
        let dir = tempfile::tempdir().unwrap();
        let vault_path = dir.path().join("vault.db");
        let facts = fabricated_facts();
        let hash = content_hash(&facts[2].text);
        let mut log = CompactionLossLog::new_in_vault("sess-1", vault_path.clone());
        let record = selection_record("sess-1", 1_700_000_000_000);
        let record_id = log.record(record).record_id.clone();

        assert!(log.pin(&record_id, 2).unwrap());

        // The pin is a vault observation under its content-hash entity.
        let engine = memnoth_engine::open_vault(&vault_path).unwrap();
        let at = memnoth_engine::now_ms();
        let pins = engine
            .find_entities_by_name(&pin_entity_name(&hash), at)
            .unwrap();
        assert_eq!(pins.len(), 1, "the pin entity is live in the vault");
        let observations = engine.observations_for(pins[0].id, at).unwrap();
        assert!(
            observations.iter().any(|observation| {
                observation.kind == "fact" && observation.content == pin_observation_content(&hash)
            }),
            "the pin is stored as a fact observation"
        );

        // Save and reopen the session: the follow-up is part of the record.
        let mut session = memnoth_session::Session::new("m");
        session.id = "sess-1".to_string();
        let stored = log.compaction_losses().to_vec();
        append_records_to_session(&mut session, &stored).unwrap();
        let path = session.save(dir.path()).unwrap();
        let reopened = memnoth_session::Session::load(&path).unwrap();
        let replayed = records_from_session(&reopened).unwrap();
        assert_eq!(replayed[0].follow_ups[0].kind, FollowUpKind::Pin);

        // Fresh facts from the reopened session honour the same vault pin.
        let mut fresh = fabricated_facts();
        let now = u64::try_from(memnoth_session::now_ms()).unwrap_or(0);
        assert_eq!(apply_vault_pins(&engine, &mut fresh, now).unwrap(), 1);
        assert!(
            fresh[2].pinned,
            "the pinned narrative is marked must-survive"
        );
        let selection = select(&fresh, 10);
        let kept: Vec<&str> = selection.kept.iter().map(|fact| fact.id.as_str()).collect();
        assert!(kept.contains(&"h-2"), "the pinned narrative survives");
        assert!(selection.summarised.iter().any(|fact| fact.id == "h-3"));
    }

    #[test]
    fn unpinning_and_expiry_stop_a_pin_from_holding_a_fact() {
        let dir = tempfile::tempdir().unwrap();
        let vault_path = dir.path().join("vault.db");
        let facts = fabricated_facts();
        let mut log = CompactionLossLog::new_in_vault("sess-1", vault_path.clone());
        let record = selection_record("sess-1", 1_700_000_000_000);
        let record_id = log.record(record).record_id.clone();

        assert!(log.pin(&record_id, 2).unwrap());
        let engine = memnoth_engine::open_vault(&vault_path).unwrap();
        let pinned_at = u64::try_from(memnoth_session::now_ms()).unwrap_or(0) + 1_000;
        let mut during_pin = facts.clone();
        assert_eq!(
            apply_vault_pins(&engine, &mut during_pin, pinned_at).unwrap(),
            1
        );
        assert!(during_pin[2].pinned);

        assert!(log.unpin(&record_id, 2).unwrap());
        assert!(!log.unpin(&record_id, 2).unwrap(), "nothing left to unpin");
        let after_unpin = u64::try_from(memnoth_session::now_ms()).unwrap_or(0) + 1_000;
        let mut unpinned = facts.clone();
        assert_eq!(
            apply_vault_pins(&engine, &mut unpinned, after_unpin).unwrap(),
            0
        );
        assert!(!unpinned[2].pinned);
        assert!(
            !select(&unpinned, 10)
                .kept
                .iter()
                .any(|fact| fact.id == "h-2")
        );

        let expires_at = u64::try_from(memnoth_session::now_ms()).unwrap_or(0) + 60_000;
        assert!(log.pin_until(&record_id, 2, Some(expires_at)).unwrap());
        let mut before_expiry = facts.clone();
        assert_eq!(
            apply_vault_pins(&engine, &mut before_expiry, expires_at - 1_000).unwrap(),
            1
        );
        assert!(before_expiry[2].pinned);
        let mut after_expiry = facts.clone();
        assert_eq!(
            apply_vault_pins(&engine, &mut after_expiry, expires_at + 1).unwrap(),
            0
        );
        assert!(!after_expiry[2].pinned);
        assert!(
            !select(&after_expiry, 10)
                .kept
                .iter()
                .any(|fact| fact.id == "h-2")
        );
        assert!(
            log.pin_until(&record_id, 2, Some(0)).is_err(),
            "an expiry in the past is refused"
        );
    }
}
