//! Architecture drift alarms: the pure lifecycle core and detectors.
//!
//! Nothing here opens the graph, reads a steering file, watches
//! commits, or adds a CLI or MCP spelling. Detectors are pure
//! functions over in-memory snapshot rows a caller assembles; all
//! nine detectors are implemented here in that shape. What the
//! lifecycle fixes is the shape every surface will
//! share: one alarm per divergence, carrying the evidence that
//! raised it, moving through an explicit lifecycle that a caller can
//! advance but never forge around.
//!
//! The rules this core enforces, so later slices cannot quietly lose
//! them:
//!
//! * an alarm must name a subject and cite at least one evidence
//!   reference — a row with no evidence side is dropped at
//!   construction, never rendered half-evidenced;
//! * every lifecycle transition is sealed by its input: ack, suppress
//!   and resolve each require a non-empty actor and reason plus a
//!   caller-supplied timestamp, retained on the alarm, and suppression
//!   additionally requires an expiry strictly after its start;
//! * transitions are pure functions of the alarm and the input — the
//!   receiver is never mutated, and an invalid transition is an error
//!   naming the action and the state it was refused from;
//! * a suppression that has reached its expiry re-opens on
//!   [`Alarm::refresh`], with the suppression record retained so the
//!   suppressor and reason stay visible after the re-fire;
//! * re-detection of the same divergence is one alarm, not many:
//!   [`dedupe`] merges rows sharing a detector and subject, summing
//!   sightings and keeping the newest evidence packet.
//!
//! Hash-sealing of the transition history is a later slice. This core
//! retains actor, reason and timestamp on the alarm itself; it does not
//! claim tamper evidence it has not built.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

/// One place the observed side of a divergence was seen.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EvidenceRef {
    /// Workspace-relative path.
    pub path: String,
    /// 1-based line.
    pub line: usize,
}

impl EvidenceRef {
    /// A reference with a non-empty path and a 1-based line.
    pub fn new(path: impl Into<String>, line: usize) -> Result<Self, AlarmError> {
        let path = path.into();
        let path = path.trim();
        if path.is_empty() {
            return Err(AlarmError::EmptyEvidencePath);
        }
        if line == 0 {
            return Err(AlarmError::ZeroEvidenceLine);
        }
        Ok(Self {
            path: path.to_string(),
            line,
        })
    }
}

/// The detector that raised an alarm.
///
/// Nine kinds, named generically by what diverged. [`AlarmKind::ALL`]
/// lists them in detector order; the declaration order here is that
/// order, so sorting by kind is sorting by detector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AlarmKind {
    /// An observed edge that no declaration admits.
    UndeclaredEdge,
    /// A declared subject or edge that is gone from the observed graph.
    MissingDeclared,
    /// A cycle newly present in the observed graph.
    CycleIntroduced,
    /// A grouping whose membership changed enough to read as a split
    /// or a merge against the prior generation.
    SplitOrMerge,
    /// A governed subject that moved or disappeared.
    GovernedSubjectMoved,
    /// A governing decision superseded or contradicted since the
    /// generation the alarm was raised against.
    DecisionSupersededOrContradicted,
    /// A governing decision whose review date has passed.
    ReviewDuePassed,
    /// The index or map the alarm rests on is stale against HEAD.
    StaleIndex,
    /// An observed edge matching a declared forbidden-edge rule.
    ForbiddenEdge,
}

impl AlarmKind {
    /// Every detector, in order.
    pub const ALL: [Self; 9] = [
        Self::UndeclaredEdge,
        Self::MissingDeclared,
        Self::CycleIntroduced,
        Self::SplitOrMerge,
        Self::GovernedSubjectMoved,
        Self::DecisionSupersededOrContradicted,
        Self::ReviewDuePassed,
        Self::StaleIndex,
        Self::ForbiddenEdge,
    ];

    /// The stable snake_case label for display and serialisation.
    pub fn label(self) -> &'static str {
        match self {
            Self::UndeclaredEdge => "undeclared_edge",
            Self::MissingDeclared => "missing_declared",
            Self::CycleIntroduced => "cycle_introduced",
            Self::SplitOrMerge => "split_or_merge",
            Self::GovernedSubjectMoved => "governed_subject_moved",
            Self::DecisionSupersededOrContradicted => "decision_superseded_or_contradicted",
            Self::ReviewDuePassed => "review_due_passed",
            Self::StaleIndex => "stale_index",
            Self::ForbiddenEdge => "forbidden_edge",
        }
    }

    /// The short detector code (`D1`..`D9`).
    pub fn id(self) -> &'static str {
        match self {
            Self::UndeclaredEdge => "D1",
            Self::MissingDeclared => "D2",
            Self::CycleIntroduced => "D3",
            Self::SplitOrMerge => "D4",
            Self::GovernedSubjectMoved => "D5",
            Self::DecisionSupersededOrContradicted => "D6",
            Self::ReviewDuePassed => "D7",
            Self::StaleIndex => "D8",
            Self::ForbiddenEdge => "D9",
        }
    }

    /// Parse a label, a detector code, or either with `-` or space
    /// separators and any letter case. An unknown label is an error,
    /// never a silent default.
    pub fn parse(label: &str) -> Result<Self, AlarmError> {
        let normalized = label.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        if let Some(kind) = Self::ALL
            .iter()
            .find(|kind| kind.label() == normalized || kind.id().to_ascii_lowercase() == normalized)
        {
            return Ok(*kind);
        }
        Err(AlarmError::UnknownAlarmKind {
            label: label.trim().to_string(),
        })
    }
}

impl fmt::Display for AlarmKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Where an alarm stands in its lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlarmState {
    /// Raised and not yet answered.
    Open,
    /// Answered by a named actor with a reason; not yet resolved.
    Acked,
    /// Silenced by a named actor with a reason, until its expiry.
    Suppressed,
    /// Closed by a named actor with a reason.
    Resolved,
}

impl AlarmState {
    /// The stable snake_case label for display and serialisation.
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Acked => "acked",
            Self::Suppressed => "suppressed",
            Self::Resolved => "resolved",
        }
    }
}

/// Shared validation for transition inputs: actor and reason must both
/// survive trimming. Returns the trimmed pair the transition retains.
fn clean_actor_reason(actor: &str, reason: &str) -> Result<(String, String), AlarmError> {
    let actor = actor.trim();
    if actor.is_empty() {
        return Err(AlarmError::EmptyActor);
    }
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AlarmError::EmptyReason);
    }
    Ok((actor.to_string(), reason.to_string()))
}

/// The sealed input to an ack: who acknowledged, why, and when.
///
/// An ack without an actor or a reason cannot be constructed through
/// [`Ack::new`], and [`Alarm::ack`] re-validates its input, so no
/// construction path leaves an acknowledged alarm unattributed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ack {
    /// Who acknowledged the alarm.
    pub actor: String,
    /// Why it was acknowledged.
    pub reason: String,
    /// When it was acknowledged (ms since epoch, caller-supplied).
    pub at_ms: i64,
}

impl Ack {
    /// An ack with a non-empty actor and reason. Both are trimmed.
    pub fn new(
        actor: impl Into<String>,
        reason: impl Into<String>,
        at_ms: i64,
    ) -> Result<Self, AlarmError> {
        let (actor, reason) = clean_actor_reason(&actor.into(), &reason.into())?;
        Ok(Self {
            actor,
            reason,
            at_ms,
        })
    }

    fn validated(&self) -> Result<Self, AlarmError> {
        Self::new(self.actor.clone(), self.reason.clone(), self.at_ms)
    }
}

/// The sealed input to a suppression: who suppressed, why, when, and
/// the mandatory expiry after which the alarm re-fires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suppress {
    /// Who suppressed the alarm.
    pub actor: String,
    /// Why it was suppressed.
    pub reason: String,
    /// When it was suppressed (ms since epoch, caller-supplied).
    pub at_ms: i64,
    /// When the suppression lapses (ms since epoch). Must be strictly
    /// after `at_ms`: a suppression with no future is refused rather
    /// than stored as permanent silence.
    pub expires_at_ms: i64,
}

impl Suppress {
    /// A suppression with a non-empty actor and reason and an expiry
    /// strictly after its start. Actor and reason are trimmed.
    pub fn new(
        actor: impl Into<String>,
        reason: impl Into<String>,
        at_ms: i64,
        expires_at_ms: i64,
    ) -> Result<Self, AlarmError> {
        let (actor, reason) = clean_actor_reason(&actor.into(), &reason.into())?;
        if expires_at_ms <= at_ms {
            return Err(AlarmError::SuppressionExpiryNotAfterStart {
                at_ms,
                expires_at_ms,
            });
        }
        Ok(Self {
            actor,
            reason,
            at_ms,
            expires_at_ms,
        })
    }

    fn validated(&self) -> Result<Self, AlarmError> {
        Self::new(
            self.actor.clone(),
            self.reason.clone(),
            self.at_ms,
            self.expires_at_ms,
        )
    }
}

/// The sealed input to a resolution: who resolved it, why, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolve {
    /// Who resolved the alarm.
    pub actor: String,
    /// Why it was resolved.
    pub reason: String,
    /// When it was resolved (ms since epoch, caller-supplied).
    pub at_ms: i64,
}

impl Resolve {
    /// A resolution with a non-empty actor and reason. Both are trimmed.
    pub fn new(
        actor: impl Into<String>,
        reason: impl Into<String>,
        at_ms: i64,
    ) -> Result<Self, AlarmError> {
        let (actor, reason) = clean_actor_reason(&actor.into(), &reason.into())?;
        Ok(Self {
            actor,
            reason,
            at_ms,
        })
    }

    fn validated(&self) -> Result<Self, AlarmError> {
        Self::new(self.actor.clone(), self.reason.clone(), self.at_ms)
    }
}

/// One divergence between the observed graph and what was declared or
/// decided, with the evidence that raised it and its lifecycle state.
///
/// Constructed open via [`Alarm::new`]; every later state is reached
/// only through the transition methods, which return a new alarm and
/// leave the receiver unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alarm {
    kind: AlarmKind,
    /// Stable subject identity: the node, symbol or grouping the
    /// detector fired on. Detector plus subject is the dedupe key.
    subject: String,
    /// Evidence references, canonicalised (trimmed, sorted, deduped)
    /// at construction so equality is equality of evidence.
    evidence: Vec<EvidenceRef>,
    state: AlarmState,
    /// The ack that moved the alarm to `Acked`, retained after a
    /// later resolution as history.
    acknowledgement: Option<Ack>,
    /// The most recent suppression, retained after its expiry re-fires
    /// the alarm so the suppressor and reason stay visible.
    suppression: Option<Suppress>,
    /// The resolution that closed the alarm, when resolved.
    resolution: Option<Resolve>,
    /// Active suppression expiry; `Some` exactly while `Suppressed`.
    expires_at_ms: Option<i64>,
    /// How many detections this alarm folds in. Starts at one.
    sightings: u64,
    /// When the alarm was first raised (ms since epoch).
    opened_at_ms: i64,
    /// When it was last re-detected (ms since epoch).
    last_seen_at_ms: i64,
}

impl Alarm {
    /// A freshly raised, open alarm.
    ///
    /// The subject is trimmed and must be non-empty; the evidence must
    /// be non-empty and every reference valid. Evidence is
    /// canonicalised — paths trimmed, sorted by path then line, exact
    /// duplicates removed — so two detections citing the same places
    /// in any order carry equal evidence.
    pub fn new(
        kind: AlarmKind,
        subject: impl Into<String>,
        evidence: Vec<EvidenceRef>,
        opened_at_ms: i64,
    ) -> Result<Self, AlarmError> {
        let subject = subject.into();
        let subject = subject.trim();
        if subject.is_empty() {
            return Err(AlarmError::EmptySubject);
        }
        if evidence.is_empty() {
            return Err(AlarmError::EmptyEvidence);
        }
        let mut evidence = evidence
            .into_iter()
            .map(|reference| EvidenceRef::new(reference.path, reference.line))
            .collect::<Result<Vec<_>, _>>()?;
        evidence.sort();
        evidence.dedup();
        Ok(Self {
            kind,
            subject: subject.to_string(),
            evidence,
            state: AlarmState::Open,
            acknowledgement: None,
            suppression: None,
            resolution: None,
            expires_at_ms: None,
            sightings: 1,
            opened_at_ms,
            last_seen_at_ms: opened_at_ms,
        })
    }

    /// The detector that raised this alarm.
    pub fn kind(&self) -> AlarmKind {
        self.kind
    }

    /// The stable subject identity the detector fired on.
    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// The canonicalised evidence references.
    pub fn evidence(&self) -> &[EvidenceRef] {
        &self.evidence
    }

    /// The current lifecycle state.
    pub fn state(&self) -> AlarmState {
        self.state
    }

    /// The ack that acknowledged this alarm, when it was acknowledged.
    pub fn acknowledgement(&self) -> Option<&Ack> {
        self.acknowledgement.as_ref()
    }

    /// The most recent suppression, including one whose expiry has
    /// already re-fired the alarm.
    pub fn suppression(&self) -> Option<&Suppress> {
        self.suppression.as_ref()
    }

    /// The resolution that closed this alarm, when resolved.
    pub fn resolution(&self) -> Option<&Resolve> {
        self.resolution.as_ref()
    }

    /// The active suppression expiry, `Some` exactly while suppressed.
    pub fn expires_at_ms(&self) -> Option<i64> {
        self.expires_at_ms
    }

    /// How many detections this alarm folds in.
    pub fn sightings(&self) -> u64 {
        self.sightings
    }

    /// When the alarm was first raised (ms since epoch).
    pub fn opened_at_ms(&self) -> i64 {
        self.opened_at_ms
    }

    /// When the alarm was last re-detected (ms since epoch).
    pub fn last_seen_at_ms(&self) -> i64 {
        self.last_seen_at_ms
    }

    /// Whether this alarm is an answer to the same divergence as
    /// `other`: same detector, same subject. Evidence may differ —
    /// that is a newer packet for the same alarm, not a new alarm.
    pub fn is_duplicate_of(&self, other: &Alarm) -> bool {
        self.kind == other.kind && self.subject == other.subject
    }

    /// Fold `other`'s sighting into this alarm. The caller guarantees
    /// the same detector and subject (see [`dedupe`]).
    ///
    /// Sightings are summed, the open time keeps the earliest and the
    /// seen time the latest, and the evidence packet is replaced by
    /// the newer sighting's. Lifecycle state and its records stay with
    /// the first occurrence: dedupe merges detections, it does not
    /// rewind or replay transitions.
    fn absorb(&mut self, other: Alarm) {
        if other.last_seen_at_ms >= self.last_seen_at_ms {
            self.evidence = other.evidence;
        }
        self.sightings = self.sightings.saturating_add(other.sightings);
        self.opened_at_ms = self.opened_at_ms.min(other.opened_at_ms);
        self.last_seen_at_ms = self.last_seen_at_ms.max(other.last_seen_at_ms);
    }

    /// The transition refused at the current state.
    fn refuse(&self, action: &'static str) -> AlarmError {
        AlarmError::InvalidTransition {
            action,
            from: self.state.label(),
        }
    }

    /// Acknowledge an open alarm. The ack input is re-validated, so an
    /// unattributed ack is refused however it was constructed.
    pub fn ack(&self, ack: Ack) -> Result<Self, AlarmError> {
        if self.state != AlarmState::Open {
            return Err(self.refuse("ack"));
        }
        let mut next = self.clone();
        next.acknowledgement = Some(ack.validated()?);
        next.state = AlarmState::Acked;
        next.expires_at_ms = None;
        Ok(next)
    }

    /// Suppress an open alarm until the input's mandatory expiry.
    pub fn suppress(&self, suppress: Suppress) -> Result<Self, AlarmError> {
        if self.state != AlarmState::Open {
            return Err(self.refuse("suppress"));
        }
        let suppress = suppress.validated()?;
        let mut next = self.clone();
        next.expires_at_ms = Some(suppress.expires_at_ms);
        next.suppression = Some(suppress);
        next.state = AlarmState::Suppressed;
        Ok(next)
    }

    /// Resolve an open, acked or suppressed alarm. Any active
    /// suppression expiry is cleared; the suppression and ack records
    /// are retained as history.
    pub fn resolve(&self, resolve: Resolve) -> Result<Self, AlarmError> {
        if self.state == AlarmState::Resolved {
            return Err(self.refuse("resolve"));
        }
        let mut next = self.clone();
        next.resolution = Some(resolve.validated()?);
        next.state = AlarmState::Resolved;
        next.expires_at_ms = None;
        Ok(next)
    }

    /// Whether an active suppression has reached its expiry at
    /// `now_ms`. The expiry instant itself counts as lapsed.
    pub fn suppression_expired(&self, now_ms: i64) -> bool {
        self.state == AlarmState::Suppressed
            && self.expires_at_ms.is_some_and(|expiry| now_ms >= expiry)
    }

    /// Re-fire an expired suppression: a suppressed alarm whose expiry
    /// has been reached at `now_ms` comes back open, its expiry
    /// cleared and its suppression record retained. Anything else is
    /// returned unchanged. Pure either way.
    pub fn refresh(&self, now_ms: i64) -> Self {
        if !self.suppression_expired(now_ms) {
            return self.clone();
        }
        let mut next = self.clone();
        next.state = AlarmState::Open;
        next.expires_at_ms = None;
        next
    }
}

/// Merge detections of the same divergence into one alarm each.
///
/// Rows sharing a detector and subject fold together in
/// first-occurrence order: sightings sum, open time keeps the
/// earliest, seen time the latest, and the newest sighting's evidence
/// packet wins. Lifecycle state stays with the first occurrence (see
/// [`Alarm::absorb`]); dedupe a batch of fresh detections before
/// applying transitions to the result. The input order is otherwise
/// preserved, so the output is a deterministic function of the input.
pub fn dedupe(alarms: Vec<Alarm>) -> Vec<Alarm> {
    let mut out: Vec<Alarm> = Vec::with_capacity(alarms.len());
    for incoming in alarms {
        if let Some(existing) = out
            .iter_mut()
            .find(|alarm| alarm.is_duplicate_of(&incoming))
        {
            existing.absorb(incoming);
        } else {
            out.push(incoming);
        }
    }
    out
}

/// Collapse alarms sharing a detector and subject into one alarm each.
///
/// The winner for a `(kind, subject)` key is the alarm with the
/// earliest `opened_at_ms`; on a tie the first such alarm in the
/// input wins. The winner is retained exactly as supplied — lifecycle
/// state and its ack, suppression and resolution records, sightings
/// and last-seen time included — with one exception: its evidence is
/// replaced by the deduped union of every duplicate's evidence,
/// sorted by path then line, the canonical order [`Alarm::new`]
/// produces. No other field is folded across duplicates.
///
/// Unlike [`dedupe`], which keeps the first occurrence in place with
/// the newest sighting's evidence packet, this selects by open time
/// and merges evidence, then sorts the output by `(kind, subject)` —
/// detector order first, then subject — so the result is a
/// deterministic function of the input.
pub fn dedupe_alarms(alarms: Vec<Alarm>) -> Vec<Alarm> {
    let mut by_key: BTreeMap<(AlarmKind, String), (Alarm, BTreeSet<EvidenceRef>)> = BTreeMap::new();
    for incoming in alarms {
        let key = (incoming.kind(), incoming.subject().to_string());
        match by_key.entry(key) {
            Entry::Vacant(slot) => {
                let merged: BTreeSet<EvidenceRef> = incoming.evidence().iter().cloned().collect();
                slot.insert((incoming, merged));
            }
            Entry::Occupied(mut slot) => {
                let (winner, merged) = slot.get_mut();
                merged.extend(incoming.evidence().iter().cloned());
                if incoming.opened_at_ms() < winner.opened_at_ms() {
                    *winner = incoming;
                }
            }
        }
    }
    by_key
        .into_values()
        .map(|(mut winner, merged)| {
            winner.evidence = merged.into_iter().collect();
            winner
        })
        .collect()
}

/// Counts-only view of a batch of alarms: how many there are in all,
/// how they break down by detector, and how many are still open.
///
/// `by_kind` carries an entry only for a detector at least one alarm
/// came from; query an absent detector through
/// [`AlarmSummary::count_for`], which reads as zero.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlarmSummary {
    /// Total alarms summarised.
    pub total: usize,
    /// Alarm count per detector, for detectors present in the batch.
    pub by_kind: BTreeMap<AlarmKind, usize>,
    /// Alarms in [`AlarmState::Open`]. Acked, suppressed and resolved
    /// alarms are not open.
    pub open_count: usize,
}

impl AlarmSummary {
    /// The count for one detector; zero when no alarm came from it.
    pub fn count_for(&self, kind: AlarmKind) -> usize {
        self.by_kind.get(&kind).copied().unwrap_or(0)
    }
}

/// Summarise a batch of alarms into total, per-detector and open
/// counts. Pure: the counts read only each alarm's detector
/// ([`Alarm::kind`]) and lifecycle state ([`Alarm::state`]).
pub fn summarize_alarms(alarms: &[Alarm]) -> AlarmSummary {
    let mut by_kind: BTreeMap<AlarmKind, usize> = BTreeMap::new();
    let mut open_count = 0;
    for alarm in alarms {
        *by_kind.entry(alarm.kind()).or_insert(0) += 1;
        if alarm.state() == AlarmState::Open {
            open_count += 1;
        }
    }
    AlarmSummary {
        total: alarms.len(),
        by_kind,
        open_count,
    }
}

/// Render a summary as deterministic text: a `total` line and an
/// `open` line first, then one `kind: count` line per detector
/// present, in detector declaration order ([`AlarmKind::ALL`]). Each
/// line is newline-terminated, and detectors with a zero count are
/// omitted, so an empty summary renders as its two header lines only.
pub fn render_summary_text(summary: &AlarmSummary) -> String {
    let mut out = format!("total: {}\nopen: {}\n", summary.total, summary.open_count);
    for kind in AlarmKind::ALL {
        let count = summary.count_for(kind);
        if count > 0 {
            out.push_str(&format!("{}: {}\n", kind.label(), count));
        }
    }
    out
}

/// Clones of the open alarms, oldest first.
///
/// Only alarms in [`AlarmState::Open`] are kept; acked, suppressed and
/// resolved alarms are filtered out. The clones are sorted by
/// `(opened_at_ms, kind label, subject)` — open time first, then the
/// detector's stable [`AlarmKind::label`], then subject — so alarms
/// opened at the same instant order deterministically by label and
/// subject rather than by input position. The sort is stable, so
/// alarms equal on all three keys keep their input order. The input
/// slice is never mutated.
pub fn open_alarms(alarms: &[Alarm]) -> Vec<Alarm> {
    let mut open: Vec<Alarm> = alarms
        .iter()
        .filter(|alarm| alarm.state() == AlarmState::Open)
        .cloned()
        .collect();
    open.sort_by(|a, b| {
        a.opened_at_ms()
            .cmp(&b.opened_at_ms())
            .then_with(|| a.kind().label().cmp(b.kind().label()))
            .then_with(|| a.subject().cmp(b.subject()))
    });
    open
}

/// Age in milliseconds of the oldest open alarm at `now_ms`: `now_ms`
/// minus the earliest `opened_at_ms` among open alarms.
///
/// Returns `None` when no alarm is open, including an empty batch;
/// acked, suppressed and resolved alarms never count, however early
/// they opened. The subtraction saturates at the `i64` extremes
/// instead of overflowing, and is returned as-is when `now_ms`
/// precedes the earliest open time (a negative age), so a
/// caller-supplied clock skew stays visible rather than being
/// clamped away.
pub fn oldest_open_age_ms(alarms: &[Alarm], now_ms: i64) -> Option<i64> {
    alarms
        .iter()
        .filter(|alarm| alarm.state() == AlarmState::Open)
        .map(Alarm::opened_at_ms)
        .min()
        .map(|opened_at_ms| now_ms.saturating_sub(opened_at_ms))
}

// ---------------------------------------------------------------------------
// Detectors: pure snapshot diffs returning open alarm drafts.
//
// Each detector takes caller-assembled snapshot rows and returns one
// freshly opened [`Alarm`] per divergence, sorted by subject so the
// output is a deterministic function of the inputs. Rows whose
// identity fields are empty after trimming, or that carry no valid
// evidence reference, are skipped: a divergence that cannot cite
// where it was seen is never rendered half-evidenced, matching the
// construction rule on [`Alarm::new`]. Evidence from several rows
// describing the same divergence is merged and canonicalised by
// [`Alarm::new`]. Slicing a snapshot to the delta a caller cares
// about (one generation, one commit range) is the caller's choice;
// the detectors only diff the two sides they are handed.
// ---------------------------------------------------------------------------

/// The identity of an edge: its endpoints and its kind. All three are
/// part of the identity, so the same endpoints joined by a different
/// kind are a different edge.
type EdgeKey = (String, String, String);

fn edge_key(from: &str, to: &str, kind: &str) -> Option<EdgeKey> {
    let from = from.trim();
    let to = to.trim();
    let kind = kind.trim();
    if from.is_empty() || to.is_empty() || kind.is_empty() {
        return None;
    }
    Some((from.to_string(), to.to_string(), kind.to_string()))
}

/// The alarm subject for an edge: `from->to:kind`.
fn edge_subject(key: &EdgeKey) -> String {
    format!("{}->{}:{}", key.0, key.1, key.2)
}

/// The references in `refs` that are valid evidence, canonicalised.
/// Invalid rows (empty path, zero line) are dropped here so a bad
/// reference cannot sink the valid ones beside it.
fn valid_evidence(refs: &[EvidenceRef]) -> Vec<EvidenceRef> {
    refs.iter()
        .filter_map(|reference| EvidenceRef::new(reference.path.clone(), reference.line).ok())
        .collect()
}

/// Open a draft alarm, or `None` when the packet is not constructible
/// (empty subject or no valid evidence) and must be skipped instead.
fn draft(
    kind: AlarmKind,
    subject: String,
    evidence: Vec<EvidenceRef>,
    at_ms: i64,
) -> Option<Alarm> {
    Alarm::new(kind, subject, evidence, at_ms).ok()
}

fn sort_by_subject(alarms: &mut [Alarm]) {
    alarms.sort_by(|a, b| a.subject().cmp(b.subject()));
}

/// One declared edge: the declared side a detector diffs against.
///
/// `evidence` is the declaration site. Detectors that cite the
/// declared side (forbidden-edge rules, missing-declared packets)
/// merge it into the alarm; undeclared-edge detection compares
/// triples only, because its declared side is an absence with no
/// site to cite.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeclaredEdge {
    /// Subsystem or node the edge leaves from.
    pub from: String,
    /// Subsystem or node the edge enters.
    pub to: String,
    /// Edge kind (`calls`, `mentions`, … or any caller label).
    pub kind: String,
    /// Where the declaration was seen.
    pub evidence: Vec<EvidenceRef>,
}

impl DeclaredEdge {
    fn key(&self) -> Option<EdgeKey> {
        edge_key(&self.from, &self.to, &self.kind)
    }
}

/// One observed edge: the observed side a detector diffs against.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObservedEdge {
    /// Subsystem or node the edge leaves from.
    pub from: String,
    /// Subsystem or node the edge enters.
    pub to: String,
    /// Edge kind (`calls`, `mentions`, … or any caller label).
    pub kind: String,
    /// Where the edge was observed. An observed edge citing no valid
    /// reference can raise no alarm.
    pub evidence: Vec<EvidenceRef>,
}

impl ObservedEdge {
    fn key(&self) -> Option<EdgeKey> {
        edge_key(&self.from, &self.to, &self.kind)
    }
}

/// Observed edges grouped by identity, evidence merged across rows
/// that describe the same edge.
fn observed_by_key(observed: &[ObservedEdge]) -> BTreeMap<EdgeKey, Vec<EvidenceRef>> {
    let mut grouped: BTreeMap<EdgeKey, Vec<EvidenceRef>> = BTreeMap::new();
    for edge in observed {
        if let Some(key) = edge.key() {
            grouped
                .entry(key)
                .or_default()
                .extend(edge.evidence.iter().cloned());
        }
    }
    grouped
}

/// D1: an observed edge that no declaration admits.
///
/// Fires once per observed `(from, to, kind)` triple that no declared
/// edge carries exactly. The evidence packet carries the observed
/// edge's references; the declared side of this divergence is the
/// absence itself, so there is no second site to cite. A declared
/// edge of a different kind between the same endpoints does not
/// admit the observed one.
pub fn detect_undeclared_edge(
    declared: &[DeclaredEdge],
    observed: &[ObservedEdge],
    at_ms: i64,
) -> Vec<Alarm> {
    let declared_keys: BTreeSet<EdgeKey> = declared.iter().filter_map(DeclaredEdge::key).collect();
    let mut alarms = Vec::new();
    for (key, refs) in observed_by_key(observed) {
        if declared_keys.contains(&key) {
            continue;
        }
        let evidence = valid_evidence(&refs);
        if evidence.is_empty() {
            continue;
        }
        if let Some(alarm) = draft(
            AlarmKind::UndeclaredEdge,
            edge_subject(&key),
            evidence,
            at_ms,
        ) {
            alarms.push(alarm);
        }
    }
    sort_by_subject(&mut alarms);
    alarms
}

/// One declared forbidden-edge rule: an edge that must not exist, by
/// endpoints and optionally by kind.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ForbiddenEdgeRule {
    /// Subsystem or node the forbidden edge leaves from.
    pub from: String,
    /// Subsystem or node the forbidden edge enters.
    pub to: String,
    /// The edge kind the rule forbids; `None` (or an empty label)
    /// forbids any kind between the endpoints.
    pub kind: Option<String>,
    /// Where the rule was declared. Merged into the alarm packet when
    /// present; the observed edge must still cite its own evidence.
    pub evidence: Vec<EvidenceRef>,
}

impl ForbiddenEdgeRule {
    fn matches(&self, key: &EdgeKey) -> bool {
        let from = self.from.trim();
        let to = self.to.trim();
        if from.is_empty() || to.is_empty() || from != key.0 || to != key.1 {
            return false;
        }
        match self.kind.as_deref().map(str::trim) {
            None | Some("") => true,
            Some(kind) => kind == key.2,
        }
    }
}

/// D9: an observed edge matching a declared forbidden-edge rule.
///
/// Fires once per observed edge matching at least one rule. The
/// packet cites both sides: the observed edge's references plus the
/// matching rules' declaration sites. An observed edge with no valid
/// evidence raises nothing, however clearly it matches.
pub fn detect_forbidden_edge(
    rules: &[ForbiddenEdgeRule],
    observed: &[ObservedEdge],
    at_ms: i64,
) -> Vec<Alarm> {
    let mut alarms = Vec::new();
    for (key, refs) in observed_by_key(observed) {
        let mut evidence = valid_evidence(&refs);
        if evidence.is_empty() {
            continue;
        }
        let mut matched = false;
        for rule in rules.iter().filter(|rule| rule.matches(&key)) {
            matched = true;
            evidence.extend(valid_evidence(&rule.evidence));
        }
        if !matched {
            continue;
        }
        if let Some(alarm) = draft(
            AlarmKind::ForbiddenEdge,
            edge_subject(&key),
            evidence,
            at_ms,
        ) {
            alarms.push(alarm);
        }
    }
    sort_by_subject(&mut alarms);
    alarms
}

/// One governed symbol: a subject a decision covers, at the path the
/// governing declaration expects it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GovernedSymbol {
    /// Qualified symbol name, matched exactly against observed rows.
    pub symbol: String,
    /// Workspace-relative path the governing declaration expects.
    pub expected_path: String,
    /// Where the governing link was seen (the declared side).
    pub evidence: Vec<EvidenceRef>,
}

/// One observed symbol declaration: where a symbol currently sits.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObservedSymbol {
    /// Qualified symbol name.
    pub symbol: String,
    /// Workspace-relative defining path.
    pub path: String,
    /// 1-based defining line. A line-only move within the expected
    /// file is editing, not a relocation, and raises nothing.
    pub line: usize,
}

/// D5: a governed symbol that moved or disappeared.
///
/// Identity is the exact qualified name, so a rename reads as a
/// disappearance rather than a guessed match. Fires when no observed
/// row for the symbol sits at an expected path: the packet then
/// cites the governing link plus, for a move, the new location, or
/// for a disappearance only the governing link that now has nowhere
/// to resolve. Any observed row at an expected path clears the
/// symbol, whatever its line.
pub fn detect_moved_governed_symbol(
    governed: &[GovernedSymbol],
    observed: &[ObservedSymbol],
    at_ms: i64,
) -> Vec<Alarm> {
    let mut paths_by_symbol: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut refs_by_symbol: BTreeMap<String, Vec<EvidenceRef>> = BTreeMap::new();
    for row in observed {
        let symbol = row.symbol.trim();
        let path = row.path.trim();
        if symbol.is_empty() || path.is_empty() {
            continue;
        }
        paths_by_symbol
            .entry(symbol.to_string())
            .or_default()
            .insert(path.to_string());
        refs_by_symbol
            .entry(symbol.to_string())
            .or_default()
            .push(EvidenceRef {
                path: path.to_string(),
                line: row.line,
            });
    }

    // Group governed rows by symbol so duplicate declarations of the
    // same subject fold into one packet before the diff.
    let mut expected_by_symbol: BTreeMap<String, (BTreeSet<String>, Vec<EvidenceRef>)> =
        BTreeMap::new();
    for row in governed {
        let symbol = row.symbol.trim();
        let expected = row.expected_path.trim();
        if symbol.is_empty() || expected.is_empty() {
            continue;
        }
        let entry = expected_by_symbol.entry(symbol.to_string()).or_default();
        entry.0.insert(expected.to_string());
        entry.1.extend(row.evidence.iter().cloned());
    }

    let mut alarms = Vec::new();
    for (symbol, (expected_paths, governed_refs)) in expected_by_symbol {
        if let Some(seen) = paths_by_symbol.get(&symbol) {
            if seen.intersection(&expected_paths).next().is_some() {
                continue;
            }
        }
        let mut evidence = valid_evidence(&governed_refs);
        if let Some(seen_refs) = refs_by_symbol.get(&symbol) {
            evidence.extend(valid_evidence(seen_refs));
        }
        if evidence.is_empty() {
            continue;
        }
        if let Some(alarm) = draft(AlarmKind::GovernedSubjectMoved, symbol, evidence, at_ms) {
            alarms.push(alarm);
        }
    }
    sort_by_subject(&mut alarms);
    alarms
}

/// One decision as it stood in a snapshot: its identity and whether
/// anything had superseded or contradicted it by then.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DecisionState {
    /// Stable decision identity (the alarm subject for D6).
    pub id: String,
    /// Identity of the superseding decision, when superseded at this
    /// snapshot. `None` or blank means not superseded.
    pub superseded_by: Option<String>,
    /// Identities of decisions contradicting this one at this
    /// snapshot; empty means no recorded contradiction.
    pub contradicted_by: Vec<String>,
    /// Where this state was seen.
    pub evidence: Vec<EvidenceRef>,
}

impl DecisionState {
    fn superseded_or_contradicted(&self) -> bool {
        let superseded = self
            .superseded_by
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty());
        superseded || self.contradicted_by.iter().any(|id| !id.trim().is_empty())
    }
}

/// Decisions folded by identity: whether any row for the id is
/// superseded or contradicted, with all rows' evidence merged.
fn decisions_by_id(rows: &[DecisionState]) -> BTreeMap<String, (bool, Vec<EvidenceRef>)> {
    let mut folded: BTreeMap<String, (bool, Vec<EvidenceRef>)> = BTreeMap::new();
    for row in rows {
        let id = row.id.trim();
        if id.is_empty() {
            continue;
        }
        let entry = folded.entry(id.to_string()).or_default();
        entry.0 = entry.0 || row.superseded_or_contradicted();
        entry.1.extend(row.evidence.iter().cloned());
    }
    folded
}

/// D6: a governing decision superseded or contradicted since the
/// generation an alarm rests on.
///
/// Fires for a decision that was clean (neither superseded nor
/// contradicted) in `at_generation` and is flagged in `current`.
/// A decision already flagged at generation time raises nothing —
/// that supersession is not new — and a decision with no
/// generation-time row raises nothing either, because there is no
/// baseline to claim a change from. The packet merges both
/// snapshots' evidence for the decision.
pub fn detect_superseded_decision(
    at_generation: &[DecisionState],
    current: &[DecisionState],
    at_ms: i64,
) -> Vec<Alarm> {
    let generation = decisions_by_id(at_generation);
    let now = decisions_by_id(current);
    let mut alarms = Vec::new();
    for (id, (flagged_now, current_refs)) in now {
        if !flagged_now {
            continue;
        }
        let Some((flagged_then, generation_refs)) = generation.get(&id) else {
            continue;
        };
        if *flagged_then {
            continue;
        }
        let mut evidence = valid_evidence(&current_refs);
        evidence.extend(valid_evidence(generation_refs));
        if evidence.is_empty() {
            continue;
        }
        if let Some(alarm) = draft(
            AlarmKind::DecisionSupersededOrContradicted,
            id,
            evidence,
            at_ms,
        ) {
            alarms.push(alarm);
        }
    }
    sort_by_subject(&mut alarms);
    alarms
}

/// D2: a declared edge gone from the observed graph.
///
/// Fires once per declared `(from, to, kind)` triple that no observed
/// edge carries exactly. The packet cites the declaration site; the
/// observed side of this divergence is the absence itself, so there
/// is no second site to cite — the mirror image of D1. A declared
/// edge with no valid evidence raises nothing: a disappearance that
/// cannot cite where the declaration stood is never rendered
/// half-evidenced. Scope is edges, mirroring D1 and D9: a declared
/// subsystem whose declared edges all remain raises nothing here,
/// even if the subsystem's own listing changed.
pub fn detect_missing_declared_edge(
    declared: &[DeclaredEdge],
    observed: &[ObservedEdge],
    at_ms: i64,
) -> Vec<Alarm> {
    let observed_keys: BTreeSet<EdgeKey> = observed.iter().filter_map(ObservedEdge::key).collect();
    let mut declared_by_key: BTreeMap<EdgeKey, Vec<EvidenceRef>> = BTreeMap::new();
    for edge in declared {
        if let Some(key) = edge.key() {
            declared_by_key
                .entry(key)
                .or_default()
                .extend(edge.evidence.iter().cloned());
        }
    }
    let mut alarms = Vec::new();
    for (key, refs) in declared_by_key {
        if observed_keys.contains(&key) {
            continue;
        }
        let evidence = valid_evidence(&refs);
        if evidence.is_empty() {
            continue;
        }
        if let Some(alarm) = draft(
            AlarmKind::MissingDeclared,
            edge_subject(&key),
            evidence,
            at_ms,
        ) {
            alarms.push(alarm);
        }
    }
    sort_by_subject(&mut alarms);
    alarms
}

/// Directed adjacency over trimmed node identities. Both directions
/// are kept so the two passes of strongly connected component
/// detection share one build.
struct DirectedGraph {
    nodes: BTreeSet<String>,
    forward: BTreeMap<String, BTreeSet<String>>,
    reverse: BTreeMap<String, BTreeSet<String>>,
}

fn directed_graph(edges: &[ObservedEdge]) -> DirectedGraph {
    let mut graph = DirectedGraph {
        nodes: BTreeSet::new(),
        forward: BTreeMap::new(),
        reverse: BTreeMap::new(),
    };
    for edge in edges {
        let Some((from, to, _kind)) = edge.key() else {
            continue;
        };
        graph.nodes.insert(from.clone());
        graph.nodes.insert(to.clone());
        graph
            .forward
            .entry(from.clone())
            .or_default()
            .insert(to.clone());
        graph.reverse.entry(to).or_default().insert(from);
    }
    graph
}

/// Nodes in DFS finish order over the forward graph, visited in
/// sorted order so the result is a deterministic function of the
/// node and edge sets alone.
fn finish_order(graph: &DirectedGraph) -> Vec<String> {
    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut order: Vec<String> = Vec::new();
    for start in &graph.nodes {
        if visited.contains(start) {
            continue;
        }
        let mut stack: Vec<(String, bool)> = vec![(start.clone(), false)];
        while let Some((node, exiting)) = stack.pop() {
            if exiting {
                order.push(node);
                continue;
            }
            if !visited.insert(node.clone()) {
                continue;
            }
            stack.push((node.clone(), true));
            if let Some(neighbours) = graph.forward.get(&node) {
                for neighbour in neighbours.iter().rev() {
                    if !visited.contains(neighbour) {
                        stack.push((neighbour.clone(), false));
                    }
                }
            }
        }
    }
    order
}

/// Strongly connected components by Kosaraju's algorithm: finish
/// order on the forward graph, then flood the reverse graph in
/// reverse finish order.
fn strongly_connected_components(graph: &DirectedGraph) -> Vec<BTreeSet<String>> {
    let mut assigned: BTreeSet<String> = BTreeSet::new();
    let mut components = Vec::new();
    for start in finish_order(graph).iter().rev() {
        if assigned.contains(start) {
            continue;
        }
        let mut component: BTreeSet<String> = BTreeSet::new();
        let mut stack = vec![start.clone()];
        assigned.insert(start.clone());
        while let Some(node) = stack.pop() {
            component.insert(node.clone());
            if let Some(neighbours) = graph.reverse.get(&node) {
                for neighbour in neighbours {
                    if assigned.insert(neighbour.clone()) {
                        stack.push(neighbour.clone());
                    }
                }
            }
        }
        components.push(component);
    }
    components
}

/// The components that are cycles: more than one node, or a single
/// node with an edge to itself.
fn nontrivial_components(graph: &DirectedGraph) -> Vec<BTreeSet<String>> {
    strongly_connected_components(graph)
        .into_iter()
        .filter(|component| {
            component.len() > 1
                || component.iter().any(|node| {
                    graph
                        .forward
                        .get(node)
                        .is_some_and(|neighbours| neighbours.contains(node))
                })
        })
        .collect()
}

/// D3: a cycle newly present in the observed graph.
///
/// Identity is the cycle's node set: a strongly connected component
/// (over all edge kinds, direction taken from the endpoints) that
/// was not a component in `prior`. A merge-growth of an existing
/// cycle is a new node set and fires; the same node set in both
/// snapshots is silent however its internal edges changed. The
/// subject is the sorted node set joined by commas, and the packet
/// cites every current edge internal to the component. A cycle
/// whose internal edges cite no valid evidence raises nothing.
pub fn detect_introduced_cycle(
    prior: &[ObservedEdge],
    current: &[ObservedEdge],
    at_ms: i64,
) -> Vec<Alarm> {
    let prior_cycles: BTreeSet<BTreeSet<String>> = nontrivial_components(&directed_graph(prior))
        .into_iter()
        .collect();
    let current_graph = directed_graph(current);
    let mut alarms = Vec::new();
    for component in nontrivial_components(&current_graph) {
        if prior_cycles.contains(&component) {
            continue;
        }
        let mut refs = Vec::new();
        for edge in current {
            if let Some((from, to, _kind)) = edge.key() {
                if component.contains(&from) && component.contains(&to) {
                    refs.extend(edge.evidence.iter().cloned());
                }
            }
        }
        let evidence = valid_evidence(&refs);
        if evidence.is_empty() {
            continue;
        }
        let subject = component
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(",");
        if let Some(alarm) = draft(AlarmKind::CycleIntroduced, subject, evidence, at_ms) {
            alarms.push(alarm);
        }
    }
    sort_by_subject(&mut alarms);
    alarms
}

/// One grouping of members in a snapshot: a community with the
/// stable identity one generation assigned it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CommunityGroup {
    /// Stable identity of the grouping within its generation.
    pub id: String,
    /// Member identities (nodes or paths, as the caller encodes
    /// them). Whitespace is trimmed and duplicates fold away.
    pub members: Vec<String>,
    /// Where this grouping was seen.
    pub evidence: Vec<EvidenceRef>,
}

/// Groupings folded by identity: unioned members and merged
/// evidence across rows that name the same id. Rows with an empty
/// id or no non-empty member are skipped.
fn communities_by_id(
    rows: &[CommunityGroup],
) -> BTreeMap<String, (BTreeSet<String>, Vec<EvidenceRef>)> {
    let mut folded: BTreeMap<String, (BTreeSet<String>, Vec<EvidenceRef>)> = BTreeMap::new();
    for row in rows {
        let id = row.id.trim();
        if id.is_empty() {
            continue;
        }
        let mut members: BTreeSet<String> = row
            .members
            .iter()
            .map(|member| member.trim().to_string())
            .filter(|member| !member.is_empty())
            .collect();
        if members.is_empty() {
            continue;
        }
        let entry = folded.entry(id.to_string()).or_default();
        entry.0.append(&mut members);
        entry.1.extend(row.evidence.iter().cloned());
    }
    folded
}

/// Jaccard similarity of two member sets: shared members over all
/// distinct members, `0.0` when both sets are empty.
fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let shared = a.intersection(b).count();
    let total = a.len() + b.len() - shared;
    if total == 0 {
        return 0.0;
    }
    shared as f64 / total as f64
}

/// Ids in `candidates` whose member set matches `members` at or
/// above `threshold`. A disjoint candidate never matches, even at
/// a threshold of zero or below, and a NaN threshold matches
/// nothing, so both configurations stay silent rather than
/// pairing unrelated groupings.
fn matching_ids(
    members: &BTreeSet<String>,
    candidates: &BTreeMap<String, (BTreeSet<String>, Vec<EvidenceRef>)>,
    threshold: f64,
) -> Vec<String> {
    candidates
        .iter()
        .filter(|(_, (other, _))| {
            members.intersection(other).next().is_some() && jaccard(members, other) >= threshold
        })
        .map(|(id, _)| id.clone())
        .collect()
}

/// D4: a grouping split apart or merged together since the prior
/// generation.
///
/// Matching is by Jaccard similarity of member sets at or above
/// the caller-supplied `jaccard_threshold`. Fires on the prior
/// side when one prior grouping matches at least two current
/// groupings (a split), and on the current side when one current
/// grouping matches at least two prior groupings (a merge). Each
/// packet merges the evidence of the grouping it names with its
/// counterparts. A 1-to-1 continuation is silent, as is a grouping
/// with no above-threshold counterpart at all: a birth or a death
/// is not a split or a merge, and settles no identity claim here.
pub fn detect_split_or_merge(
    prior: &[CommunityGroup],
    current: &[CommunityGroup],
    jaccard_threshold: f64,
    at_ms: i64,
) -> Vec<Alarm> {
    let prior_by_id = communities_by_id(prior);
    let current_by_id = communities_by_id(current);
    let mut alarms = Vec::new();
    for (prior_id, (prior_members, prior_refs)) in &prior_by_id {
        let matched = matching_ids(prior_members, &current_by_id, jaccard_threshold);
        if matched.len() < 2 {
            continue;
        }
        let mut evidence = valid_evidence(prior_refs);
        for id in &matched {
            if let Some((_, refs)) = current_by_id.get(id) {
                evidence.extend(valid_evidence(refs));
            }
        }
        if evidence.is_empty() {
            continue;
        }
        if let Some(alarm) = draft(AlarmKind::SplitOrMerge, prior_id.clone(), evidence, at_ms) {
            alarms.push(alarm);
        }
    }
    for (current_id, (current_members, current_refs)) in &current_by_id {
        let matched = matching_ids(current_members, &prior_by_id, jaccard_threshold);
        if matched.len() < 2 {
            continue;
        }
        let mut evidence = valid_evidence(current_refs);
        for id in &matched {
            if let Some((_, refs)) = prior_by_id.get(id) {
                evidence.extend(valid_evidence(refs));
            }
        }
        if evidence.is_empty() {
            continue;
        }
        if let Some(alarm) = draft(AlarmKind::SplitOrMerge, current_id.clone(), evidence, at_ms) {
            alarms.push(alarm);
        }
    }
    sort_by_subject(&mut alarms);
    alarms
}

/// One decision and the date its review falls due, as the caller
/// evaluated them.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DecisionReview {
    /// Stable decision identity (the alarm subject for D7).
    pub id: String,
    /// When the decision is next due for review (ms since epoch).
    /// `None` means no review was scheduled, which is not the same
    /// as a review already passed.
    pub review_due_at_ms: Option<i64>,
    /// Where this review state was seen.
    pub evidence: Vec<EvidenceRef>,
}

/// D7: a governing decision whose review date has passed.
///
/// Fires for a decision whose `review_due_at_ms` is strictly
/// before the evaluation instant `at_ms` — the instant itself is
/// due, not passed. Duplicate rows for one decision fold to the
/// earliest due date with evidence merged, so the most pressing
/// date governs. A decision with no scheduled date, a date in the
/// future, or a packet with no valid evidence raises nothing. The
/// clock is caller-supplied, as on every detector here; a skewed
/// caller clock skews this verdict, and stays the caller's
/// measured caveat to record beside the alarm.
pub fn detect_review_due_passed(decisions: &[DecisionReview], at_ms: i64) -> Vec<Alarm> {
    let mut by_id: BTreeMap<String, (Option<i64>, Vec<EvidenceRef>)> = BTreeMap::new();
    for row in decisions {
        let id = row.id.trim();
        if id.is_empty() {
            continue;
        }
        let entry = by_id.entry(id.to_string()).or_default();
        entry.0 = match (entry.0, row.review_due_at_ms) {
            (Some(existing), Some(incoming)) => Some(existing.min(incoming)),
            (existing, incoming) => existing.or(incoming),
        };
        entry.1.extend(row.evidence.iter().cloned());
    }
    let mut alarms = Vec::new();
    for (id, (due, refs)) in by_id {
        if !due.is_some_and(|due| due < at_ms) {
            continue;
        }
        let evidence = valid_evidence(&refs);
        if evidence.is_empty() {
            continue;
        }
        if let Some(alarm) = draft(AlarmKind::ReviewDuePassed, id, evidence, at_ms) {
            alarms.push(alarm);
        }
    }
    sort_by_subject(&mut alarms);
    alarms
}

/// One index or map staleness reading: the counts a status surface
/// carries against the generation the index was built from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IndexSnapshot {
    /// Stable identity of the index or map (the alarm subject
    /// for D8).
    pub id: String,
    /// Files changed since the generation was built.
    pub stale_files: usize,
    /// Files present now that the generation never indexed.
    pub added_files: usize,
    /// Where this reading was seen.
    pub evidence: Vec<EvidenceRef>,
}

/// D8: the index or map the alarm rests on is stale against HEAD.
///
/// Fires for a snapshot whose `stale_files` or `added_files` count
/// is above zero at read time. Duplicate rows for one identity
/// fold together — any stale row makes the identity stale — with
/// evidence merged. Zero counts raise nothing however well cited,
/// and a stale reading citing no valid evidence raises nothing
/// either: a staleness claim that cannot cite where it was read
/// stays a status number, not an alarm.
pub fn detect_stale_index(snapshots: &[IndexSnapshot], at_ms: i64) -> Vec<Alarm> {
    let mut by_id: BTreeMap<String, (bool, Vec<EvidenceRef>)> = BTreeMap::new();
    for row in snapshots {
        let id = row.id.trim();
        if id.is_empty() {
            continue;
        }
        let entry = by_id.entry(id.to_string()).or_default();
        entry.0 = entry.0 || row.stale_files > 0 || row.added_files > 0;
        entry.1.extend(row.evidence.iter().cloned());
    }
    let mut alarms = Vec::new();
    for (id, (stale, refs)) in by_id {
        if !stale {
            continue;
        }
        let evidence = valid_evidence(&refs);
        if evidence.is_empty() {
            continue;
        }
        if let Some(alarm) = draft(AlarmKind::StaleIndex, id, evidence, at_ms) {
            alarms.push(alarm);
        }
    }
    sort_by_subject(&mut alarms);
    alarms
}

/// Why an alarm could not be built or transitioned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlarmError {
    /// The subject identity was empty or all whitespace.
    EmptySubject,
    /// No evidence reference was supplied.
    EmptyEvidence,
    /// An evidence path was empty or all whitespace.
    EmptyEvidencePath,
    /// An evidence line was zero; lines are 1-based.
    ZeroEvidenceLine,
    /// A transition actor was empty or all whitespace.
    EmptyActor,
    /// A transition reason was empty or all whitespace.
    EmptyReason,
    /// A suppression expiry was not strictly after its start.
    SuppressionExpiryNotAfterStart {
        /// Suppression start (ms since epoch).
        at_ms: i64,
        /// Suppression expiry (ms since epoch).
        expires_at_ms: i64,
    },
    /// A detector label or code that names no detector.
    UnknownAlarmKind {
        /// The label that was tried, trimmed.
        label: String,
    },
    /// A transition the current state does not allow.
    InvalidTransition {
        /// The refused action (`ack`, `suppress` or `resolve`).
        action: &'static str,
        /// The state the alarm was in (`open`, `acked`, ...).
        from: &'static str,
    },
}

impl fmt::Display for AlarmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySubject => write!(f, "the alarm subject is empty"),
            Self::EmptyEvidence => write!(f, "the alarm cites no evidence"),
            Self::EmptyEvidencePath => write!(f, "an evidence path is empty"),
            Self::ZeroEvidenceLine => write!(f, "an evidence line is zero; lines are 1-based"),
            Self::EmptyActor => write!(f, "a lifecycle transition needs an actor"),
            Self::EmptyReason => write!(f, "a lifecycle transition needs a reason"),
            Self::SuppressionExpiryNotAfterStart {
                at_ms,
                expires_at_ms,
            } => write!(
                f,
                "suppression expiry {expires_at_ms} is not after its start {at_ms}"
            ),
            Self::UnknownAlarmKind { label } => write!(f, "unknown alarm kind: {label}"),
            Self::InvalidTransition { action, from } => {
                write!(f, "cannot {action} an alarm in state {from}")
            }
        }
    }
}

impl Error for AlarmError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(path: &str, line: usize) -> EvidenceRef {
        EvidenceRef::new(path, line).expect("valid fixture reference")
    }

    fn alarm(kind: AlarmKind, subject: &str, at_ms: i64) -> Alarm {
        Alarm::new(kind, subject, vec![reference("src/lib.rs", 10)], at_ms)
            .expect("valid fixture alarm")
    }

    fn declared_edge(from: &str, to: &str, kind: &str) -> DeclaredEdge {
        DeclaredEdge {
            from: from.to_string(),
            to: to.to_string(),
            kind: kind.to_string(),
            evidence: vec![reference("steering.json", 3)],
        }
    }

    fn observed_edge(from: &str, to: &str, kind: &str, path: &str, line: usize) -> ObservedEdge {
        ObservedEdge {
            from: from.to_string(),
            to: to.to_string(),
            kind: kind.to_string(),
            evidence: vec![reference(path, line)],
        }
    }

    fn community(id: &str, members: &[&str], path: &str, line: usize) -> CommunityGroup {
        CommunityGroup {
            id: id.to_string(),
            members: members.iter().map(|member| member.to_string()).collect(),
            evidence: vec![reference(path, line)],
        }
    }

    fn review_decision(id: &str, due: Option<i64>, path: &str, line: usize) -> DecisionReview {
        DecisionReview {
            id: id.to_string(),
            review_due_at_ms: due,
            evidence: vec![reference(path, line)],
        }
    }

    fn index_snapshot(
        id: &str,
        stale: usize,
        added: usize,
        path: &str,
        line: usize,
    ) -> IndexSnapshot {
        IndexSnapshot {
            id: id.to_string(),
            stale_files: stale,
            added_files: added,
            evidence: vec![reference(path, line)],
        }
    }

    #[test]
    fn nine_kinds_round_trip_by_label_and_code() {
        assert_eq!(AlarmKind::ALL.len(), 9);
        let mut labels = Vec::new();
        for kind in AlarmKind::ALL {
            assert_eq!(AlarmKind::parse(kind.label()), Ok(kind));
            assert_eq!(AlarmKind::parse(kind.id()), Ok(kind));
            assert_eq!(AlarmKind::parse(&kind.id().to_ascii_lowercase()), Ok(kind));
            labels.push(kind.label());
        }
        labels.sort();
        labels.dedup();
        assert_eq!(labels.len(), 9, "labels are distinct");
        assert_eq!(
            AlarmKind::parse("Undeclared Edge"),
            Ok(AlarmKind::UndeclaredEdge)
        );
        assert_eq!(
            AlarmKind::parse("  forbidden-edge "),
            Ok(AlarmKind::ForbiddenEdge)
        );
        assert_eq!(
            AlarmKind::parse("nope"),
            Err(AlarmError::UnknownAlarmKind {
                label: "nope".to_string()
            })
        );
    }

    #[test]
    fn construction_rejects_empty_subject_and_evidence() {
        let evidence = vec![reference("src/lib.rs", 1)];
        assert_eq!(
            Alarm::new(AlarmKind::CycleIntroduced, "  ", evidence.clone(), 0),
            Err(AlarmError::EmptySubject)
        );
        assert_eq!(
            Alarm::new(AlarmKind::CycleIntroduced, "a", Vec::new(), 0),
            Err(AlarmError::EmptyEvidence)
        );
        assert_eq!(
            EvidenceRef::new("  ", 1),
            Err(AlarmError::EmptyEvidencePath)
        );
        assert_eq!(
            EvidenceRef::new("src/lib.rs", 0),
            Err(AlarmError::ZeroEvidenceLine)
        );
        // A struct literal cannot smuggle an invalid row past Alarm::new.
        let bad = EvidenceRef {
            path: "src/lib.rs".to_string(),
            line: 0,
        };
        assert_eq!(
            Alarm::new(AlarmKind::CycleIntroduced, "a", vec![bad], 0),
            Err(AlarmError::ZeroEvidenceLine)
        );
    }

    #[test]
    fn construction_canonicalises_evidence() {
        let alarm = Alarm::new(
            AlarmKind::UndeclaredEdge,
            " auth ",
            vec![
                reference("src/b.rs", 2),
                reference(" src/a.rs ", 9),
                reference("src/b.rs", 2),
                reference("src/a.rs", 1),
            ],
            100,
        )
        .expect("valid alarm");
        assert_eq!(alarm.subject(), "auth");
        assert_eq!(alarm.state(), AlarmState::Open);
        assert_eq!(alarm.sightings(), 1);
        assert_eq!(alarm.opened_at_ms(), 100);
        assert_eq!(alarm.last_seen_at_ms(), 100);
        assert_eq!(alarm.expires_at_ms(), None);
        assert_eq!(
            alarm.evidence(),
            [
                reference("src/a.rs", 1),
                reference("src/a.rs", 9),
                reference("src/b.rs", 2),
            ]
            .as_slice()
        );
    }

    #[test]
    fn ack_requires_actor_and_reason_and_keeps_receiver() {
        let alarm = alarm(AlarmKind::ForbiddenEdge, "auth", 1_000);
        assert_eq!(Ack::new(" ", "seen", 0), Err(AlarmError::EmptyActor));
        assert_eq!(Ack::new("kim", "\t", 0), Err(AlarmError::EmptyReason));
        // A literal bypassing Ack::new is re-validated by the transition.
        let forged = Ack {
            actor: String::new(),
            reason: "seen".to_string(),
            at_ms: 0,
        };
        assert_eq!(alarm.ack(forged), Err(AlarmError::EmptyActor));

        let acked = alarm
            .ack(Ack::new(" kim ", " reviewed ", 2_000).expect("valid ack"))
            .expect("open alarm acks");
        assert_eq!(alarm.state(), AlarmState::Open, "receiver unchanged");
        assert_eq!(acked.state(), AlarmState::Acked);
        let record = acked.acknowledgement().expect("ack retained");
        assert_eq!(record.actor, "kim");
        assert_eq!(record.reason, "reviewed");
        assert_eq!(record.at_ms, 2_000);

        let again = Ack::new("kim", "again", 3_000).expect("valid ack");
        assert_eq!(
            acked.ack(again),
            Err(AlarmError::InvalidTransition {
                action: "ack",
                from: "acked"
            })
        );
    }

    #[test]
    fn suppress_requires_expiry_after_start_and_sets_it() {
        let alarm = alarm(AlarmKind::ReviewDuePassed, "billing", 1_000);
        assert_eq!(
            Suppress::new("kim", "wait", 2_000, 2_000),
            Err(AlarmError::SuppressionExpiryNotAfterStart {
                at_ms: 2_000,
                expires_at_ms: 2_000
            })
        );
        assert_eq!(
            Suppress::new("kim", "wait", 2_000, 1_999),
            Err(AlarmError::SuppressionExpiryNotAfterStart {
                at_ms: 2_000,
                expires_at_ms: 1_999
            })
        );

        let suppressed = alarm
            .suppress(Suppress::new("kim", "tracked elsewhere", 2_000, 5_000).expect("valid"))
            .expect("open alarm suppresses");
        assert_eq!(alarm.state(), AlarmState::Open, "receiver unchanged");
        assert_eq!(suppressed.state(), AlarmState::Suppressed);
        assert_eq!(suppressed.expires_at_ms(), Some(5_000));
        assert_eq!(
            suppressed
                .suppression()
                .expect("suppression retained")
                .expires_at_ms,
            5_000
        );

        let acked = alarm
            .ack(Ack::new("kim", "seen", 2_000).expect("valid ack"))
            .expect("acks");
        let suppress = Suppress::new("kim", "wait", 3_000, 9_000).expect("valid");
        assert_eq!(
            acked.suppress(suppress),
            Err(AlarmError::InvalidTransition {
                action: "suppress",
                from: "acked"
            })
        );
        // A suppressed alarm cannot be acked or re-suppressed either.
        let suppress = Suppress::new("kim", "wait", 3_000, 9_000).expect("valid");
        assert_eq!(
            suppressed.suppress(suppress),
            Err(AlarmError::InvalidTransition {
                action: "suppress",
                from: "suppressed"
            })
        );
        let ack = Ack::new("kim", "seen", 3_000).expect("valid ack");
        assert_eq!(
            suppressed.ack(ack),
            Err(AlarmError::InvalidTransition {
                action: "ack",
                from: "suppressed"
            })
        );
    }

    #[test]
    fn expired_suppression_refires_with_record_retained() {
        let suppressed = alarm(AlarmKind::StaleIndex, "core", 0)
            .suppress(Suppress::new("kim", "regenerating", 100, 500).expect("valid"))
            .expect("suppresses");
        assert!(!suppressed.suppression_expired(499));
        assert_eq!(suppressed.refresh(499), suppressed, "not yet lapsed");

        assert!(suppressed.suppression_expired(500), "expiry instant lapses");
        let refired = suppressed.refresh(500);
        assert_eq!(refired.state(), AlarmState::Open);
        assert_eq!(refired.expires_at_ms(), None);
        let record = refired.suppression().expect("suppressor stays visible");
        assert_eq!(record.actor, "kim");
        assert_eq!(record.reason, "regenerating");

        // Refresh is a no-op for non-suppressed alarms.
        let open = alarm(AlarmKind::StaleIndex, "core", 0);
        assert_eq!(open.refresh(9_999), open);
    }

    #[test]
    fn resolve_closes_from_open_acked_and_suppressed_only_once() {
        let open = alarm(AlarmKind::MissingDeclared, "core", 0);
        let resolve = || Resolve::new("kim", "fixed", 10).expect("valid resolve");

        let from_open = open.resolve(resolve()).expect("resolves");
        assert_eq!(from_open.state(), AlarmState::Resolved);
        assert_eq!(from_open.resolution().expect("retained").reason, "fixed");
        assert_eq!(
            from_open.resolve(resolve()),
            Err(AlarmError::InvalidTransition {
                action: "resolve",
                from: "resolved"
            })
        );

        let acked = open
            .ack(Ack::new("kim", "seen", 1).expect("valid ack"))
            .expect("acks");
        assert_eq!(
            acked.resolve(resolve()).expect("resolves").state(),
            AlarmState::Resolved
        );

        let suppressed = open
            .suppress(Suppress::new("kim", "wait", 1, 100).expect("valid"))
            .expect("suppresses");
        let resolved = suppressed.resolve(resolve()).expect("resolves");
        assert_eq!(resolved.state(), AlarmState::Resolved);
        assert_eq!(resolved.expires_at_ms(), None);
        assert!(
            resolved.suppression().is_some(),
            "suppression record retained as history"
        );
    }

    #[test]
    fn duplicate_identity_is_detector_plus_subject() {
        let base = alarm(AlarmKind::UndeclaredEdge, "auth", 0);
        let same = Alarm::new(
            AlarmKind::UndeclaredEdge,
            "auth",
            vec![reference("src/other.rs", 3)],
            9,
        )
        .expect("valid alarm");
        assert!(base.is_duplicate_of(&same), "evidence may differ");
        assert!(!base.is_duplicate_of(&alarm(AlarmKind::ForbiddenEdge, "auth", 0)));
        assert!(!base.is_duplicate_of(&alarm(AlarmKind::UndeclaredEdge, "billing", 0)));
    }

    #[test]
    fn dedupe_folds_sightings_and_keeps_newest_packet_in_order() {
        let first = Alarm::new(
            AlarmKind::UndeclaredEdge,
            "auth",
            vec![reference("src/a.rs", 1)],
            100,
        )
        .expect("valid");
        let other_subject = alarm(AlarmKind::UndeclaredEdge, "billing", 100);
        let newer = Alarm::new(
            AlarmKind::UndeclaredEdge,
            "auth",
            vec![reference("src/a.rs", 2)],
            300,
        )
        .expect("valid");
        let older = Alarm::new(
            AlarmKind::UndeclaredEdge,
            "auth",
            vec![reference("src/a.rs", 9)],
            50,
        )
        .expect("valid");

        let merged = dedupe(vec![first, other_subject, newer, older]);
        assert_eq!(merged.len(), 2);
        assert_eq!(
            merged[0].subject(),
            "auth",
            "first occurrence keeps its place"
        );
        assert_eq!(merged[0].sightings(), 3);
        assert_eq!(merged[0].opened_at_ms(), 50);
        assert_eq!(merged[0].last_seen_at_ms(), 300);
        assert_eq!(
            merged[0].evidence(),
            [reference("src/a.rs", 2)].as_slice(),
            "newest sighting's packet wins"
        );
        assert_eq!(merged[1].subject(), "billing");
        assert_eq!(merged[1].sightings(), 1);

        assert!(dedupe(Vec::new()).is_empty());
    }

    #[test]
    fn dedupe_alarms_collapses_duplicates_and_merges_evidence() {
        let first_input = Alarm::new(
            AlarmKind::UndeclaredEdge,
            "auth",
            vec![reference("src/b.rs", 2), reference("src/a.rs", 1)],
            200,
        )
        .expect("valid")
        .ack(Ack::new("kim", "seen", 250).expect("valid ack"))
        .expect("acks");
        let earliest = Alarm::new(
            AlarmKind::UndeclaredEdge,
            "auth",
            vec![reference("src/a.rs", 9), reference("src/b.rs", 2)],
            100,
        )
        .expect("valid")
        .suppress(Suppress::new("lee", "tracked", 150, 5_000).expect("valid suppression"))
        .expect("suppresses");
        let later = Alarm::new(
            AlarmKind::UndeclaredEdge,
            "auth",
            vec![reference("src/c.rs", 3)],
            300,
        )
        .expect("valid");

        let merged = dedupe_alarms(vec![first_input, earliest, later]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].kind(), AlarmKind::UndeclaredEdge);
        assert_eq!(merged[0].subject(), "auth");
        assert_eq!(merged[0].opened_at_ms(), 100, "earliest open wins");
        // The winner's lifecycle is preserved as-is: suppressed, not
        // the first input's ack or the later duplicate's open state.
        assert_eq!(merged[0].state(), AlarmState::Suppressed);
        assert_eq!(merged[0].expires_at_ms(), Some(5_000));
        assert_eq!(
            merged[0].suppression().expect("suppression retained").actor,
            "lee"
        );
        assert!(merged[0].acknowledgement().is_none());
        assert_eq!(merged[0].sightings(), 1, "winner retained as-is");
        assert_eq!(merged[0].last_seen_at_ms(), 100, "winner retained as-is");
        // Evidence is the deduped union in canonical (path, line) order.
        assert_eq!(
            merged[0].evidence(),
            [
                reference("src/a.rs", 1),
                reference("src/a.rs", 9),
                reference("src/b.rs", 2),
                reference("src/c.rs", 3),
            ]
            .as_slice()
        );
    }

    #[test]
    fn dedupe_alarms_keeps_first_input_on_opened_tie() {
        let first = Alarm::new(
            AlarmKind::ForbiddenEdge,
            "auth",
            vec![reference("src/first.rs", 1)],
            100,
        )
        .expect("valid")
        .ack(Ack::new("kim", "seen", 110).expect("valid ack"))
        .expect("acks");
        let second = Alarm::new(
            AlarmKind::ForbiddenEdge,
            "auth",
            vec![reference("src/second.rs", 2)],
            100,
        )
        .expect("valid");

        let merged = dedupe_alarms(vec![first, second]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].opened_at_ms(), 100);
        assert_eq!(
            merged[0].state(),
            AlarmState::Acked,
            "tie keeps first input"
        );
        assert_eq!(
            merged[0].acknowledgement().expect("ack retained").actor,
            "kim"
        );
        assert_eq!(
            merged[0].evidence(),
            [reference("src/first.rs", 1), reference("src/second.rs", 2),].as_slice(),
            "evidence still merges on a tie"
        );
    }

    #[test]
    fn dedupe_alarms_keeps_distinct_kinds_on_the_same_subject() {
        let merged = dedupe_alarms(vec![
            alarm(AlarmKind::ForbiddenEdge, "auth", 50),
            alarm(AlarmKind::UndeclaredEdge, "auth", 100),
            alarm(AlarmKind::MissingDeclared, "auth", 200),
        ]);
        assert_eq!(merged.len(), 3, "kind is part of the dedupe key");
        assert!(
            merged.iter().all(|alarm| alarm.subject() == "auth"),
            "same subject throughout"
        );
        assert_eq!(
            merged.iter().map(Alarm::kind).collect::<Vec<_>>(),
            [
                AlarmKind::UndeclaredEdge,
                AlarmKind::MissingDeclared,
                AlarmKind::ForbiddenEdge,
            ]
            .as_slice(),
            "sorted by kind, not by open time"
        );
    }

    #[test]
    fn dedupe_alarms_output_is_sorted_deterministically() {
        let fresh = || {
            vec![
                Alarm::new(
                    AlarmKind::StaleIndex,
                    "core",
                    vec![reference("status/core.md", 1)],
                    300,
                )
                .expect("valid"),
                alarm(AlarmKind::UndeclaredEdge, "billing", 100),
                Alarm::new(
                    AlarmKind::UndeclaredEdge,
                    "auth",
                    vec![reference("src/auth.rs", 20)],
                    200,
                )
                .expect("valid"),
                alarm(AlarmKind::ForbiddenEdge, "auth", 100),
                Alarm::new(
                    AlarmKind::UndeclaredEdge,
                    "auth",
                    vec![reference("src/auth.rs", 10)],
                    100,
                )
                .expect("valid"),
                alarm(AlarmKind::MissingDeclared, "auth", 100),
            ]
        };

        let forward = dedupe_alarms(fresh());
        let expected_keys: Vec<(AlarmKind, String)> = [
            (AlarmKind::UndeclaredEdge, "auth"),
            (AlarmKind::UndeclaredEdge, "billing"),
            (AlarmKind::MissingDeclared, "auth"),
            (AlarmKind::StaleIndex, "core"),
            (AlarmKind::ForbiddenEdge, "auth"),
        ]
        .iter()
        .map(|(kind, subject)| (*kind, subject.to_string()))
        .collect();
        assert_eq!(
            forward
                .iter()
                .map(|alarm| (alarm.kind(), alarm.subject().to_string()))
                .collect::<Vec<_>>(),
            expected_keys,
            "sorted by (kind, subject)"
        );
        assert_eq!(forward[0].opened_at_ms(), 100, "earliest duplicate wins");
        assert_eq!(
            forward[0].evidence(),
            [reference("src/auth.rs", 10), reference("src/auth.rs", 20),].as_slice()
        );

        // No open-time ties among duplicates, so reversing the input
        // selects the same winners and yields identical output.
        let mut reversed = fresh();
        reversed.reverse();
        assert_eq!(dedupe_alarms(reversed), forward);
        assert!(dedupe_alarms(Vec::new()).is_empty());
    }

    #[test]
    fn summarize_alarms_counts_empty_batch_as_zero() {
        let summary = summarize_alarms(&[]);
        assert_eq!(summary.total, 0);
        assert_eq!(summary.open_count, 0);
        assert!(summary.by_kind.is_empty());
        for kind in AlarmKind::ALL {
            assert_eq!(summary.count_for(kind), 0, "{}", kind.label());
        }
        assert_eq!(render_summary_text(&summary), "total: 0\nopen: 0\n");
    }

    #[test]
    fn summarize_alarms_counts_mixed_kinds_and_open_state_only() {
        let acked = alarm(AlarmKind::UndeclaredEdge, "auth", 100)
            .ack(Ack::new("kim", "seen", 110).expect("valid ack"))
            .expect("acks");
        let resolved = alarm(AlarmKind::StaleIndex, "core", 100)
            .resolve(Resolve::new("kim", "fixed", 110).expect("valid resolve"))
            .expect("resolves");
        // Input order is the reverse of detector order on purpose:
        // counting must not depend on it.
        let alarms = vec![
            alarm(AlarmKind::ForbiddenEdge, "auth->billing:calls", 100),
            resolved,
            acked,
            alarm(AlarmKind::UndeclaredEdge, "billing", 100),
        ];

        let summary = summarize_alarms(&alarms);
        assert_eq!(summary.total, 4);
        assert_eq!(
            summary.open_count, 2,
            "only the two still-open alarms count; acked and resolved do not"
        );
        assert_eq!(summary.count_for(AlarmKind::UndeclaredEdge), 2);
        assert_eq!(summary.count_for(AlarmKind::StaleIndex), 1);
        assert_eq!(summary.count_for(AlarmKind::ForbiddenEdge), 1);
        assert_eq!(summary.count_for(AlarmKind::MissingDeclared), 0);
        assert_eq!(
            summary.by_kind.len(),
            3,
            "only present detectors are carried"
        );
        assert_eq!(summary.by_kind.get(&AlarmKind::UndeclaredEdge), Some(&2));
    }

    #[test]
    fn render_summary_text_lists_present_kinds_in_detector_order_and_omits_zeroes() {
        let alarms = vec![
            alarm(AlarmKind::ForbiddenEdge, "auth->billing:calls", 100),
            alarm(AlarmKind::StaleIndex, "core", 100),
            alarm(AlarmKind::UndeclaredEdge, "auth", 100),
            alarm(AlarmKind::UndeclaredEdge, "billing", 100),
        ];
        let text = render_summary_text(&summarize_alarms(&alarms));

        assert_eq!(
            text,
            concat!(
                "total: 4\n",
                "open: 4\n",
                "undeclared_edge: 2\n",
                "stale_index: 1\n",
                "forbidden_edge: 1\n",
            ),
            "total line first, then present kinds in detector declaration order"
        );
        assert!(text.contains("undeclared_edge: 2"));
        assert!(text.contains("forbidden_edge: 1"));
        for kind in AlarmKind::ALL {
            if ![
                AlarmKind::UndeclaredEdge,
                AlarmKind::StaleIndex,
                AlarmKind::ForbiddenEdge,
            ]
            .contains(&kind)
            {
                assert!(
                    !text.contains(kind.label()),
                    "zero kind {} omitted",
                    kind.label()
                );
            }
        }
    }

    #[test]
    fn open_alarms_filters_to_open_state_only() {
        let open_early = alarm(AlarmKind::UndeclaredEdge, "auth", 100);
        let open_late = alarm(AlarmKind::CycleIntroduced, "billing", 300);
        let acked = alarm(AlarmKind::ForbiddenEdge, "auth", 50)
            .ack(Ack::new("kim", "seen", 60).expect("valid ack"))
            .expect("acks");
        let suppressed = alarm(AlarmKind::StaleIndex, "core", 10)
            .suppress(Suppress::new("kim", "wait", 20, 500).expect("valid suppression"))
            .expect("suppresses");
        let resolved = alarm(AlarmKind::MissingDeclared, "core", 5)
            .resolve(Resolve::new("kim", "fixed", 15).expect("valid resolve"))
            .expect("resolves");
        // Shuffled input: only the two open alarms survive, cloned
        // exactly as supplied and ordered by open time.
        let alarms = vec![
            open_late.clone(),
            acked,
            open_early.clone(),
            suppressed,
            resolved,
        ];

        let open = open_alarms(&alarms);
        assert_eq!(open, vec![open_early, open_late]);
        assert!(
            open.iter().all(|alarm| alarm.state() == AlarmState::Open),
            "no acked, suppressed or resolved alarm passes the filter"
        );
        assert_eq!(alarms.len(), 5, "input slice is untouched");
        assert!(open_alarms(&[]).is_empty());
    }

    #[test]
    fn open_alarms_sorts_by_opened_then_kind_label_then_subject() {
        let alarms = vec![
            // Latest open time sorts last, whatever its label or subject.
            alarm(AlarmKind::CycleIntroduced, "aaa", 200),
            alarm(AlarmKind::UndeclaredEdge, "alpha", 100),
            alarm(AlarmKind::ForbiddenEdge, "beta", 100),
            alarm(AlarmKind::CycleIntroduced, "zeta", 100),
            alarm(AlarmKind::ForbiddenEdge, "alpha", 100),
        ];

        let open = open_alarms(&alarms);
        let keys: Vec<(i64, &str, &str)> = open
            .iter()
            .map(|alarm| (alarm.opened_at_ms(), alarm.kind().label(), alarm.subject()))
            .collect();
        assert_eq!(
            keys,
            [
                (100, "cycle_introduced", "zeta"),
                (100, "forbidden_edge", "alpha"),
                (100, "forbidden_edge", "beta"),
                // `undeclared_edge` is first in declaration order but
                // last by label, so this tie proves the sort key is
                // the label, not the variant.
                (100, "undeclared_edge", "alpha"),
                (200, "cycle_introduced", "aaa"),
            ]
            .as_slice(),
            "sorted by (opened_at_ms, kind label, subject)"
        );

        // Every sort key is distinct here, so reversing the input
        // yields identical output: order comes from the keys, not
        // from input position.
        let mut reversed = alarms.clone();
        reversed.reverse();
        assert_eq!(open_alarms(&reversed), open);
    }

    #[test]
    fn oldest_open_age_ms_uses_earliest_open_and_ignores_other_states() {
        let acked = alarm(AlarmKind::UndeclaredEdge, "auth", 0)
            .ack(Ack::new("kim", "seen", 10).expect("valid ack"))
            .expect("acks");
        let suppressed = alarm(AlarmKind::StaleIndex, "core", 10)
            .suppress(Suppress::new("kim", "wait", 20, 5_000).expect("valid suppression"))
            .expect("suppresses");
        let resolved = alarm(AlarmKind::MissingDeclared, "core", 20)
            .resolve(Resolve::new("kim", "fixed", 30).expect("valid resolve"))
            .expect("resolves");
        let alarms = vec![
            acked,
            alarm(AlarmKind::UndeclaredEdge, "billing", 3_000),
            resolved,
            alarm(AlarmKind::ForbiddenEdge, "auth", 1_000),
            suppressed,
        ];

        // The earlier acked, suppressed and resolved alarms do not
        // count; the earliest open alarm opened at 1_000.
        assert_eq!(oldest_open_age_ms(&alarms, 5_000), Some(4_000));
        assert_eq!(oldest_open_age_ms(&alarms, 1_000), Some(0));
        assert_eq!(
            oldest_open_age_ms(&alarms, 400),
            Some(-600),
            "now before the earliest open time reads negative, unclamped"
        );

        // The subtraction saturates instead of overflowing.
        let extreme = vec![alarm(AlarmKind::UndeclaredEdge, "auth", i64::MIN)];
        assert_eq!(oldest_open_age_ms(&extreme, i64::MAX), Some(i64::MAX));
    }

    #[test]
    fn oldest_open_age_ms_is_none_when_nothing_is_open() {
        assert_eq!(oldest_open_age_ms(&[], 5_000), None);

        let acked = alarm(AlarmKind::UndeclaredEdge, "auth", 0)
            .ack(Ack::new("kim", "seen", 10).expect("valid ack"))
            .expect("acks");
        let suppressed = alarm(AlarmKind::StaleIndex, "core", 0)
            .suppress(Suppress::new("kim", "wait", 10, 5_000).expect("valid suppression"))
            .expect("suppresses");
        let resolved = alarm(AlarmKind::MissingDeclared, "core", 0)
            .resolve(Resolve::new("kim", "fixed", 10).expect("valid resolve"))
            .expect("resolves");
        let closed = vec![acked, suppressed, resolved];

        assert_eq!(oldest_open_age_ms(&closed, 5_000), None);
        assert!(open_alarms(&closed).is_empty());
    }

    #[test]
    fn state_labels_are_stable() {
        assert_eq!(AlarmState::Open.label(), "open");
        assert_eq!(AlarmState::Acked.label(), "acked");
        assert_eq!(AlarmState::Suppressed.label(), "suppressed");
        assert_eq!(AlarmState::Resolved.label(), "resolved");
    }

    #[test]
    fn undeclared_edge_fires_only_for_triples_no_declaration_admits() {
        let declared = vec![declared_edge("auth", "billing", "calls")];
        let observed = vec![
            observed_edge("auth", "billing", "calls", "src/auth/session.rs", 10),
            observed_edge("auth", "payments", "calls", "src/auth/session.rs", 88),
            // A second sighting of the same undeclared edge merges in.
            observed_edge("auth", "payments", "calls", "src/auth/session.rs", 91),
            // Same endpoints, different kind: a different edge.
            observed_edge("auth", "billing", "mentions", "src/auth/session.rs", 12),
            // No evidence: skipped, never rendered half-evidenced.
            ObservedEdge {
                from: "billing".to_string(),
                to: "audit".to_string(),
                kind: "calls".to_string(),
                evidence: Vec::new(),
            },
        ];

        let alarms = detect_undeclared_edge(&declared, &observed, 5_000);
        assert_eq!(alarms.len(), 2);
        assert_eq!(alarms[0].kind(), AlarmKind::UndeclaredEdge);
        assert_eq!(alarms[0].subject(), "auth->billing:mentions");
        assert_eq!(alarms[0].state(), AlarmState::Open);
        assert_eq!(alarms[0].opened_at_ms(), 5_000);
        assert_eq!(
            alarms[0].evidence(),
            [reference("src/auth/session.rs", 12)].as_slice()
        );
        assert_eq!(alarms[1].subject(), "auth->payments:calls");
        assert_eq!(
            alarms[1].evidence(),
            [
                reference("src/auth/session.rs", 88),
                reference("src/auth/session.rs", 91),
            ]
            .as_slice()
        );

        // Every observed triple declared: no alarms.
        let admitted = vec![
            declared_edge("auth", "billing", "calls"),
            declared_edge("auth", "payments", "calls"),
            declared_edge("auth", "billing", "mentions"),
        ];
        assert!(detect_undeclared_edge(&admitted, &observed[..4], 5_000).is_empty());
        assert!(detect_undeclared_edge(&[], &[], 5_000).is_empty());
    }

    #[test]
    fn forbidden_edge_fires_on_rule_match_and_ignores_other_edges() {
        let rules = vec![
            ForbiddenEdgeRule {
                from: "auth".to_string(),
                to: "billing".to_string(),
                kind: Some("calls".to_string()),
                evidence: vec![reference("steering.json", 7)],
            },
            // No kind on the rule: any kind between the endpoints.
            ForbiddenEdgeRule {
                from: "auth".to_string(),
                to: "audit".to_string(),
                kind: None,
                evidence: vec![reference("steering.json", 9)],
            },
        ];
        let observed = vec![
            observed_edge("auth", "billing", "calls", "src/auth/session.rs", 88),
            observed_edge("auth", "audit", "mentions", "src/auth/other.rs", 5),
            observed_edge("auth", "payments", "calls", "src/auth/session.rs", 20),
        ];

        let alarms = detect_forbidden_edge(&rules, &observed, 6_000);
        assert_eq!(alarms.len(), 2);
        assert_eq!(alarms[0].kind(), AlarmKind::ForbiddenEdge);
        assert_eq!(alarms[0].subject(), "auth->audit:mentions");
        assert_eq!(alarms[0].state(), AlarmState::Open);
        // Both sides cited: the observed site and the rule site.
        assert_eq!(
            alarms[0].evidence(),
            [
                reference("src/auth/other.rs", 5),
                reference("steering.json", 9),
            ]
            .as_slice()
        );
        assert_eq!(alarms[1].subject(), "auth->billing:calls");
        assert_eq!(
            alarms[1].evidence(),
            [
                reference("src/auth/session.rs", 88),
                reference("steering.json", 7),
            ]
            .as_slice()
        );

        // Kind mismatch against the only matching rule: no alarm.
        let mentions_only = vec![observed_edge(
            "auth",
            "billing",
            "mentions",
            "src/auth/session.rs",
            88,
        )];
        assert!(detect_forbidden_edge(&rules, &mentions_only, 6_000).is_empty());
        assert!(detect_forbidden_edge(&[], &observed, 6_000).is_empty());
    }

    #[test]
    fn governed_symbol_fires_when_moved_or_gone_not_on_line_drift() {
        let governed = vec![GovernedSymbol {
            symbol: "widget::run".to_string(),
            expected_path: "src/widget.rs".to_string(),
            evidence: vec![reference("docs/decisions/412.md", 4)],
        }];

        // Same file, different line: editing, not a move.
        let still_home = vec![ObservedSymbol {
            symbol: "widget::run".to_string(),
            path: "src/widget.rs".to_string(),
            line: 99,
        }];
        assert!(detect_moved_governed_symbol(&governed, &still_home, 7_000).is_empty());

        // Moved: the packet cites the governing link and the new home.
        let moved = vec![ObservedSymbol {
            symbol: "widget::run".to_string(),
            path: "src/widget/run.rs".to_string(),
            line: 99,
        }];
        let alarms = detect_moved_governed_symbol(&governed, &moved, 7_000);
        assert_eq!(alarms.len(), 1);
        assert_eq!(alarms[0].kind(), AlarmKind::GovernedSubjectMoved);
        assert_eq!(alarms[0].subject(), "widget::run");
        assert_eq!(alarms[0].state(), AlarmState::Open);
        assert_eq!(alarms[0].opened_at_ms(), 7_000);
        assert_eq!(
            alarms[0].evidence(),
            [
                reference("docs/decisions/412.md", 4),
                reference("src/widget/run.rs", 99),
            ]
            .as_slice()
        );

        // Gone (a rename reads the same way): only the governing
        // link remains to cite.
        let alarms = detect_moved_governed_symbol(&governed, &[], 7_000);
        assert_eq!(alarms.len(), 1);
        assert_eq!(alarms[0].subject(), "widget::run");
        assert_eq!(
            alarms[0].evidence(),
            [reference("docs/decisions/412.md", 4)].as_slice()
        );
    }

    #[test]
    fn superseded_decision_fires_only_when_the_change_is_new() {
        let clean = |id: &str, line: usize| DecisionState {
            id: id.to_string(),
            superseded_by: None,
            contradicted_by: Vec::new(),
            evidence: vec![reference("docs/decisions/record.md", line)],
        };
        let at_generation = vec![
            clean("412", 1),
            DecisionState {
                id: "388".to_string(),
                superseded_by: Some("412".to_string()),
                contradicted_by: Vec::new(),
                evidence: vec![reference("docs/decisions/record.md", 2)],
            },
        ];
        let current = vec![
            DecisionState {
                id: "412".to_string(),
                superseded_by: Some("420".to_string()),
                contradicted_by: Vec::new(),
                evidence: vec![reference("docs/decisions/record.md", 3)],
            },
            // Already superseded at generation time: not new.
            DecisionState {
                id: "388".to_string(),
                superseded_by: Some("412".to_string()),
                contradicted_by: Vec::new(),
                evidence: vec![reference("docs/decisions/record.md", 4)],
            },
            // No generation-time row: no baseline, no alarm.
            DecisionState {
                id: "500".to_string(),
                superseded_by: Some("501".to_string()),
                contradicted_by: Vec::new(),
                evidence: vec![reference("docs/decisions/record.md", 5)],
            },
        ];

        let alarms = detect_superseded_decision(&at_generation, &current, 8_000);
        assert_eq!(alarms.len(), 1);
        assert_eq!(
            alarms[0].kind(),
            AlarmKind::DecisionSupersededOrContradicted
        );
        assert_eq!(alarms[0].subject(), "412");
        assert_eq!(alarms[0].state(), AlarmState::Open);
        assert_eq!(alarms[0].opened_at_ms(), 8_000);
        // Both snapshots contribute their evidence for the decision.
        assert_eq!(
            alarms[0].evidence(),
            [
                reference("docs/decisions/record.md", 1),
                reference("docs/decisions/record.md", 3),
            ]
            .as_slice()
        );

        // A contradiction newly recorded fires the same way.
        let contradicted = vec![DecisionState {
            id: "412".to_string(),
            superseded_by: None,
            contradicted_by: vec!["499".to_string()],
            evidence: vec![reference("docs/decisions/record.md", 6)],
        }];
        let alarms = detect_superseded_decision(&at_generation, &contradicted, 8_000);
        assert_eq!(alarms.len(), 1);
        assert_eq!(alarms[0].subject(), "412");

        // Nothing changed since generation: no alarms.
        assert!(detect_superseded_decision(&at_generation, &at_generation, 8_000).is_empty());
    }

    #[test]
    fn missing_declared_edge_fires_for_the_edge_that_is_gone() {
        let declared = vec![
            declared_edge("auth", "billing", "calls"),
            DeclaredEdge {
                from: "auth".to_string(),
                to: "payments".to_string(),
                kind: "calls".to_string(),
                // A second declaration site for the same edge merges in.
                evidence: vec![reference("steering.json", 4)],
            },
            // Gone, but citing no declaration site: skipped.
            DeclaredEdge {
                from: "billing".to_string(),
                to: "audit".to_string(),
                kind: "calls".to_string(),
                evidence: Vec::new(),
            },
        ];
        let observed = vec![observed_edge(
            "auth",
            "billing",
            "calls",
            "src/auth/session.rs",
            10,
        )];

        let alarms = detect_missing_declared_edge(&declared, &observed, 5_500);
        assert_eq!(alarms.len(), 1);
        assert_eq!(alarms[0].kind(), AlarmKind::MissingDeclared);
        assert_eq!(alarms[0].subject(), "auth->payments:calls");
        assert_eq!(alarms[0].state(), AlarmState::Open);
        assert_eq!(alarms[0].opened_at_ms(), 5_500);
        // The observed side is an absence; the declaration site cites.
        assert_eq!(
            alarms[0].evidence(),
            [reference("steering.json", 4)].as_slice()
        );

        // Every declared edge still observed, at its exact kind: silent.
        let all_seen = vec![
            observed_edge("auth", "billing", "calls", "src/auth/session.rs", 10),
            observed_edge("auth", "payments", "calls", "src/auth/session.rs", 11),
            observed_edge("billing", "audit", "calls", "src/billing/mod.rs", 12),
        ];
        assert!(detect_missing_declared_edge(&declared, &all_seen, 5_500).is_empty());
        // Same endpoints under a different kind do not cover the
        // declaration, so a kind-only sighting still fires.
        let wrong_kind = vec![
            observed_edge("auth", "billing", "calls", "src/auth/session.rs", 10),
            observed_edge("auth", "payments", "mentions", "src/auth/session.rs", 11),
        ];
        let alarms = detect_missing_declared_edge(&declared, &wrong_kind, 5_500);
        assert_eq!(alarms.len(), 1);
        assert_eq!(alarms[0].subject(), "auth->payments:calls");
        assert!(detect_missing_declared_edge(&[], &[], 5_500).is_empty());
    }

    #[test]
    fn introduced_cycle_fires_for_new_components_not_existing_ones() {
        let prior = vec![
            observed_edge("a", "b", "calls", "src/a.rs", 1),
            observed_edge("b", "a", "calls", "src/b.rs", 2),
        ];
        let current = vec![
            observed_edge("a", "b", "calls", "src/a.rs", 1),
            observed_edge("b", "a", "calls", "src/b.rs", 2),
            observed_edge("b", "c", "mentions", "src/b.rs", 3),
            observed_edge("c", "b", "calls", "src/c.rs", 4),
            observed_edge("d", "d", "calls", "src/d.rs", 5),
        ];

        let alarms = detect_introduced_cycle(&prior, &current, 6_500);
        assert_eq!(alarms.len(), 2);
        assert_eq!(alarms[0].kind(), AlarmKind::CycleIntroduced);
        // {a,b} grew to {a,b,c}: a new node set, so a new cycle.
        assert_eq!(alarms[0].subject(), "a,b,c");
        assert_eq!(alarms[0].state(), AlarmState::Open);
        assert_eq!(alarms[0].opened_at_ms(), 6_500);
        // Every current edge internal to the component cites.
        assert_eq!(
            alarms[0].evidence(),
            [
                reference("src/a.rs", 1),
                reference("src/b.rs", 2),
                reference("src/b.rs", 3),
                reference("src/c.rs", 4),
            ]
            .as_slice()
        );
        // A self-loop is a one-node cycle.
        assert_eq!(alarms[1].subject(), "d");
        assert_eq!(alarms[1].evidence(), [reference("src/d.rs", 5)].as_slice());

        // The prior cycle, unchanged: no alarm.
        assert!(detect_introduced_cycle(&prior, &prior, 6_500).is_empty());
        // Acyclic now: no alarm.
        let acyclic = vec![
            observed_edge("a", "b", "calls", "src/a.rs", 1),
            observed_edge("b", "c", "calls", "src/b.rs", 2),
        ];
        assert!(detect_introduced_cycle(&[], &acyclic, 6_500).is_empty());
        // A new cycle citing no evidence raises nothing.
        let uncited = vec![
            ObservedEdge {
                from: "a".to_string(),
                to: "b".to_string(),
                kind: "calls".to_string(),
                evidence: Vec::new(),
            },
            ObservedEdge {
                from: "b".to_string(),
                to: "a".to_string(),
                kind: "calls".to_string(),
                evidence: Vec::new(),
            },
        ];
        assert!(detect_introduced_cycle(&[], &uncited, 6_500).is_empty());
        assert!(detect_introduced_cycle(&[], &[], 6_500).is_empty());
    }

    #[test]
    fn split_or_merge_fires_on_many_to_one_and_one_to_many_matches() {
        let prior = vec![
            community("core", &["a", "b", "c", "d"], "map/prior.json", 1),
            community("search", &["x", "y"], "map/prior.json", 2),
            community("payments", &["m", "n"], "map/prior.json", 3),
        ];
        let current = vec![
            community("core-a", &["a", "b"], "map/current.json", 1),
            community("core-b", &["c", "d"], "map/current.json", 2),
            community("combined", &["x", "y", "m", "n"], "map/current.json", 3),
        ];

        // Each half shares 2 of 4 members with `core` (Jaccard 1/2);
        // `combined` shares 2 of 4 with each single-purpose prior.
        let alarms = detect_split_or_merge(&prior, &current, 0.5, 7_500);
        assert_eq!(alarms.len(), 2);
        assert_eq!(alarms[0].kind(), AlarmKind::SplitOrMerge);
        assert_eq!(alarms[0].subject(), "combined");
        assert_eq!(alarms[0].state(), AlarmState::Open);
        assert_eq!(alarms[0].opened_at_ms(), 7_500);
        // Both sides cited: the merged group and each prior it absorbed.
        assert_eq!(
            alarms[0].evidence(),
            [
                reference("map/current.json", 3),
                reference("map/prior.json", 2),
                reference("map/prior.json", 3),
            ]
            .as_slice()
        );
        assert_eq!(alarms[1].subject(), "core");
        assert_eq!(
            alarms[1].evidence(),
            [
                reference("map/current.json", 1),
                reference("map/current.json", 2),
                reference("map/prior.json", 1),
            ]
            .as_slice()
        );

        // Identical generations match 1-to-1: silent.
        assert!(detect_split_or_merge(&prior, &prior, 0.5, 7_500).is_empty());
        // A threshold above the halves' Jaccard matches nothing, and
        // a birth with no counterpart is not a split or a merge.
        assert!(detect_split_or_merge(&prior, &current, 0.6, 7_500).is_empty());
        let born = vec![community("new", &["a", "b"], "map/current.json", 9)];
        assert!(detect_split_or_merge(&[], &born, 0.5, 7_500).is_empty());
        // Disjoint halves never match, even at a zero threshold; and
        // a split whose counterparts cite no evidence raises nothing.
        let disjoint = vec![
            community("left", &["a"], "map/current.json", 1),
            community("right", &["b"], "map/current.json", 2),
        ];
        let whole = vec![community("whole", &["c", "d"], "map/prior.json", 1)];
        assert!(detect_split_or_merge(&whole, &disjoint, 0.0, 7_500).is_empty());
        let uncited_prior = vec![CommunityGroup {
            id: "core".to_string(),
            members: vec![
                "a".to_string(),
                "b".to_string(),
                "c".to_string(),
                "d".to_string(),
            ],
            evidence: Vec::new(),
        }];
        let uncited_current = vec![
            CommunityGroup {
                id: "core-a".to_string(),
                members: vec!["a".to_string(), "b".to_string()],
                evidence: Vec::new(),
            },
            CommunityGroup {
                id: "core-b".to_string(),
                members: vec!["c".to_string(), "d".to_string()],
                evidence: Vec::new(),
            },
        ];
        assert!(detect_split_or_merge(&uncited_prior, &uncited_current, 0.5, 7_500).is_empty());
    }

    #[test]
    fn review_due_passed_fires_only_strictly_after_the_due_date() {
        let decisions = vec![
            review_decision("412", Some(1_000), "docs/decisions/record.md", 1),
            review_decision("388", Some(9_000), "docs/decisions/record.md", 2),
            review_decision("500", None, "docs/decisions/record.md", 3),
            // Due exactly at the evaluation instant: due, not passed.
            review_decision("501", Some(2_000), "docs/decisions/record.md", 4),
        ];

        let alarms = detect_review_due_passed(&decisions, 2_000);
        assert_eq!(alarms.len(), 1);
        assert_eq!(alarms[0].kind(), AlarmKind::ReviewDuePassed);
        assert_eq!(alarms[0].subject(), "412");
        assert_eq!(alarms[0].state(), AlarmState::Open);
        assert_eq!(alarms[0].opened_at_ms(), 2_000);
        assert_eq!(
            alarms[0].evidence(),
            [reference("docs/decisions/record.md", 1)].as_slice()
        );

        // Evaluated exactly at the earliest due date: nothing passed.
        assert!(detect_review_due_passed(&decisions, 1_000).is_empty());
        // Duplicate rows fold to the earliest date, evidence merged.
        let duplicated = vec![
            review_decision("412", Some(9_000), "docs/decisions/record.md", 5),
            review_decision("412", Some(1_000), "docs/decisions/record.md", 6),
        ];
        let alarms = detect_review_due_passed(&duplicated, 2_000);
        assert_eq!(alarms.len(), 1);
        assert_eq!(
            alarms[0].evidence(),
            [
                reference("docs/decisions/record.md", 5),
                reference("docs/decisions/record.md", 6),
            ]
            .as_slice()
        );
        // Past due but citing no evidence: skipped.
        let uncited = vec![DecisionReview {
            id: "412".to_string(),
            review_due_at_ms: Some(1_000),
            evidence: Vec::new(),
        }];
        assert!(detect_review_due_passed(&uncited, 2_000).is_empty());
        assert!(detect_review_due_passed(&[], 2_000).is_empty());
    }

    #[test]
    fn stale_index_fires_on_either_count_being_above_zero() {
        let snapshots = vec![
            index_snapshot("core", 2, 0, "status/core.md", 1),
            index_snapshot("search", 0, 0, "status/search.md", 2),
            index_snapshot("billing", 0, 3, "status/billing.md", 3),
            // Stale, but citing no reading site: skipped.
            IndexSnapshot {
                id: "audit".to_string(),
                stale_files: 1,
                added_files: 0,
                evidence: Vec::new(),
            },
        ];

        let alarms = detect_stale_index(&snapshots, 9_000);
        assert_eq!(alarms.len(), 2);
        assert_eq!(alarms[0].kind(), AlarmKind::StaleIndex);
        assert_eq!(alarms[0].subject(), "billing");
        assert_eq!(alarms[0].state(), AlarmState::Open);
        assert_eq!(alarms[0].opened_at_ms(), 9_000);
        assert_eq!(
            alarms[0].evidence(),
            [reference("status/billing.md", 3)].as_slice()
        );
        assert_eq!(alarms[1].subject(), "core");
        assert_eq!(
            alarms[1].evidence(),
            [reference("status/core.md", 1)].as_slice()
        );

        // Duplicate rows fold: one stale row makes the identity
        // stale, with both readings cited.
        let duplicated = vec![
            index_snapshot("core", 0, 0, "status/core.md", 7),
            index_snapshot("core", 1, 0, "status/core.md", 8),
        ];
        let alarms = detect_stale_index(&duplicated, 9_000);
        assert_eq!(alarms.len(), 1);
        assert_eq!(
            alarms[0].evidence(),
            [
                reference("status/core.md", 7),
                reference("status/core.md", 8),
            ]
            .as_slice()
        );

        // Zero counts everywhere: silent, however well cited.
        let fresh = vec![
            index_snapshot("core", 0, 0, "status/core.md", 1),
            index_snapshot("billing", 0, 0, "status/billing.md", 2),
        ];
        assert!(detect_stale_index(&fresh, 9_000).is_empty());
        assert!(detect_stale_index(&[], 9_000).is_empty());
    }
}
