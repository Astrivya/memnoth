//! Propose-only watchdog core: evidence packets awaiting a human decision.
//!
//! A [`WatchProposal`] is data, not an action. It records what was observed
//! (evidence references), how sure the observer is, and an optional preview
//! of a possible downstream step. Nothing in this module acts on a proposal:
//! there is no execution path here, and accepting a proposal changes only its
//! [`ProposalState`]. What an accepted proposal routes to is decided by the
//! human-facing gate that owns that step, outside this module.
//!
//! Three pure semantics live here:
//!
//! * **Identity / dedupe.** A proposal's dedupe key is computed from the
//!   watchdog id, the kind, the canonical subject references and the evidence
//!   hash. A repeat sighting is a duplicate only when the key matches *and*
//!   its evidence is fresher than the existing proposal's evidence; stale
//!   replays refresh nothing.
//! * **Lifecycle.** `Proposed -> Accepted | Dismissed`, one decision only,
//!   or `Proposed -> Expired` when the expiry sweep finds it stale.
//!   `Expired` is terminal, like a decided state, but records no human
//!   decision: it accrues no sightings and is excluded from the futility
//!   arithmetic below. A decided proposal likewise accrues no sightings.
//! * **Futility.** A run of consecutive dismissals, or a decided-precision
//!   below the policy floor once enough decisions exist, yields a
//!   *suggestion* to suspend. The suggestion is a value; suspending anything
//!   is a decision for the caller and the human who owns the contract.
//! * **Tick sweep.** [`tick`] folds one batch of [`Signal`] observations
//!   into the caller's proposal list: a fresher repeat sighting updates the
//!   open packet in place, a stale replay changes nothing, and a genuinely
//!   new signal appends one new proposed packet (confidence permitting).
//!   The sweep also snapshots the per-kind futility suggestion. It decides
//!   no proposal and suspends nothing; both outcomes stay with the caller
//!   and the human who owns the contract.
//! * **Expiry sweep.** [`expire_stale`] transitions open packets whose
//!   last sighting is older than a caller-supplied maximum age from
//!   `Proposed` to `Expired` and returns their ids, in input order.
//!   Decided and already-expired packets are never reported or touched.
//! * **Age bucket.** [`age_bucket`] classifies a proposal's
//!   `last_seen_at_ms` into [`AgeBucket::Fresh`], [`AgeBucket::Aging`] or
//!   [`AgeBucket::Stale`] against caller-supplied thresholds. It is a
//!   read-only classification of age: the proposal's state is irrelevant and
//!   nothing is changed.
//! * **Tick report text.** [`render_tick_report_text`] renders one
//!   [`TickReport`] as plain lines: the created and updated ids (or
//!   `none`), the counted outcomes, and one line per futility suggestion.
//!   It only describes the sweep; the suggestion lines remain values for
//!   the caller and the human who owns the contract.
//! * **Kind views.** [`proposals_by_kind`] selects the proposals of one
//!   kind in input order and [`count_by_kind`] counts proposals per kind in
//!   taxonomy order, omitting kinds with none. Both are read-only views
//!   over the caller's list: they change no proposal, and nothing here
//!   acts on a proposal on the caller's behalf.
//!
//! This module is `std`-only, so it can also be exercised standalone
//! (`rustc --test watchdog.rs`). The dedupe and evidence hashes are
//! deterministic content hashes for identity within this layer; they are
//! not audit seals.

use std::fmt;

/// The closed taxonomy of proposal kinds. A new kind is new code, not data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProposalKind {
    /// A decision or fact is stale: past its review point, contradicted, or
    /// superseded since it was cited.
    VaultRotate,
    /// The code graph no longer matches the shape it is governed by.
    GraphDrift,
    /// A graph hotspot worth proposing planned work for.
    GraphWork,
    /// A pinned tool or model is scheduled to stop working.
    ToolSunset,
    /// A tool is already failing in a cluster.
    ToolFailure,
    /// A session, lease or handoff is stuck.
    SessionStuck,
    /// Spend is drifting from its expected baseline.
    CostAnomaly,
}

impl ProposalKind {
    /// Every kind, in taxonomy order.
    pub const ALL: [ProposalKind; 7] = [
        ProposalKind::VaultRotate,
        ProposalKind::GraphDrift,
        ProposalKind::GraphWork,
        ProposalKind::ToolSunset,
        ProposalKind::ToolFailure,
        ProposalKind::SessionStuck,
        ProposalKind::CostAnomaly,
    ];

    /// The dotted wire name of this kind.
    pub fn as_str(self) -> &'static str {
        match self {
            ProposalKind::VaultRotate => "vault.rotate",
            ProposalKind::GraphDrift => "graph.drift",
            ProposalKind::GraphWork => "graph.work",
            ProposalKind::ToolSunset => "tool.sunset",
            ProposalKind::ToolFailure => "tool.failure",
            ProposalKind::SessionStuck => "session.stuck",
            ProposalKind::CostAnomaly => "cost.anomaly",
        }
    }

    /// The kind named by a dotted wire string, or `None` if there is none.
    pub fn from_spec_str(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }
}

impl fmt::Display for ProposalKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How strong the evidence behind a proposal is. Ordered, weakest first, so
/// a floor can be applied with `>=` (see [`ConfidenceRank::meets_floor`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConfidenceRank {
    Low,
    Medium,
    High,
}

impl ConfidenceRank {
    pub fn as_str(self) -> &'static str {
        match self {
            ConfidenceRank::Low => "low",
            ConfidenceRank::Medium => "medium",
            ConfidenceRank::High => "high",
        }
    }

    pub fn from_spec_str(value: &str) -> Option<Self> {
        match value {
            "low" => Some(ConfidenceRank::Low),
            "medium" => Some(ConfidenceRank::Medium),
            "high" => Some(ConfidenceRank::High),
            _ => None,
        }
    }

    /// Whether this rank reaches the required floor.
    pub fn meets_floor(self, floor: ConfidenceRank) -> bool {
        self >= floor
    }
}

impl fmt::Display for ConfidenceRank {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The lifecycle state of a proposal. `Dismissed` is a human declining the
/// packet (with whatever reason the caller's decision record holds); it is
/// the input the futility arithmetic counts. `Expired` is different in
/// kind: a system transition by [`expire_stale`] for a packet nobody
/// decided in time. It is terminal (not open, no sightings, no decision),
/// but it records no human decision, so the futility arithmetic excludes
/// it entirely rather than counting it as a dismissal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProposalState {
    Proposed,
    Accepted,
    Dismissed,
    Expired,
}

impl ProposalState {
    pub fn as_str(self) -> &'static str {
        match self {
            ProposalState::Proposed => "proposed",
            ProposalState::Accepted => "accepted",
            ProposalState::Dismissed => "dismissed",
            ProposalState::Expired => "expired",
        }
    }

    /// Whether a human decided this packet. `Expired` is terminal but is
    /// not a decision, so it returns `false` here.
    pub fn is_decided(self) -> bool {
        matches!(self, ProposalState::Accepted | ProposalState::Dismissed)
    }
}

impl fmt::Display for ProposalState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One cited observation behind a proposal: where it came from, which row or
/// file it names, that row's own hash, and when it was observed.
///
/// `observed_at_ms` is what makes evidence *fresh* or *stale*; it is not part
/// of the evidence hash, so a newer observation of the same rows keeps the
/// same identity while still counting as a fresh sighting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceRef {
    pub source: String,
    pub reference: String,
    pub hash: String,
    pub observed_at_ms: i64,
}

impl EvidenceRef {
    pub fn new(
        source: impl Into<String>,
        reference: impl Into<String>,
        hash: impl Into<String>,
        observed_at_ms: i64,
    ) -> Self {
        Self {
            source: source.into(),
            reference: reference.into(),
            hash: hash.into(),
            observed_at_ms,
        }
    }
}

/// Why a proposal could not be constructed. A packet without subjects or
/// without evidence is not a proposal; it is dropped here, never rendered
/// half-evidenced downstream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProposalError {
    EmptyId,
    EmptyWatchdogId,
    NoSubjects,
    NoEvidence,
}

impl fmt::Display for ProposalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ProposalError::EmptyId => "proposal id is empty",
            ProposalError::EmptyWatchdogId => "watchdog id is empty",
            ProposalError::NoSubjects => "proposal has no subject references",
            ProposalError::NoEvidence => "proposal has no evidence references",
        })
    }
}

impl std::error::Error for ProposalError {}

/// One evidence packet awaiting a named human decision.
///
/// `suggested_action` is preview text for a possible downstream,
/// human-gated step, stored as data only. This type holds no callable, no
/// command and no credentials, and nothing here acts on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchProposal {
    pub id: String,
    pub watchdog_id: String,
    pub kind: ProposalKind,
    /// Canonical subject references: sorted and deduplicated by [`WatchProposal::new`].
    pub subject_refs: Vec<String>,
    pub evidence: Vec<EvidenceRef>,
    pub confidence: ConfidenceRank,
    pub state: ProposalState,
    /// The persisted copy of `compute_dedupe_key(watchdog_id, kind,
    /// subject_refs, evidence_hash)`. Identity checks recompute it from the
    /// parts rather than trusting this field.
    pub dedupe_key: String,
    pub suggested_action: Option<String>,
    pub first_seen_at_ms: i64,
    pub last_seen_at_ms: i64,
    /// How many fresh sightings this packet has had, starting at 1.
    pub sightings: u64,
}

/// The inputs to [`WatchProposal::new`], bundled so adding a field does not
/// turn the constructor into an unwieldy positional argument list.
#[derive(Debug, Clone)]
pub struct ProposalSpec {
    pub id: String,
    pub watchdog_id: String,
    pub kind: ProposalKind,
    pub subject_refs: Vec<String>,
    pub evidence: Vec<EvidenceRef>,
    pub confidence: ConfidenceRank,
    pub suggested_action: Option<String>,
    pub seen_at_ms: i64,
}

impl WatchProposal {
    /// Build a proposed packet, computing its dedupe key. Subject references
    /// are canonicalised (sorted, deduplicated) so ordering cannot split
    /// identity.
    pub fn new(spec: ProposalSpec) -> Result<Self, ProposalError> {
        let ProposalSpec {
            id,
            watchdog_id,
            kind,
            subject_refs,
            evidence,
            confidence,
            suggested_action,
            seen_at_ms,
        } = spec;
        if id.trim().is_empty() {
            return Err(ProposalError::EmptyId);
        }
        if watchdog_id.trim().is_empty() {
            return Err(ProposalError::EmptyWatchdogId);
        }
        if subject_refs.is_empty() {
            return Err(ProposalError::NoSubjects);
        }
        if evidence.is_empty() {
            return Err(ProposalError::NoEvidence);
        }
        let subject_refs = canonical_subjects(&subject_refs);
        // Hash a provisional packet's evidence exactly as `evidence_hash`
        // will later recompute it.
        let mut proposal = Self {
            id,
            watchdog_id,
            kind,
            subject_refs,
            evidence,
            confidence,
            state: ProposalState::Proposed,
            dedupe_key: String::new(),
            suggested_action,
            first_seen_at_ms: seen_at_ms,
            last_seen_at_ms: seen_at_ms,
            sightings: 1,
        };
        proposal.dedupe_key = proposal.fingerprint();
        Ok(proposal)
    }

    /// Whether this packet is still awaiting a decision. Only `Proposed`
    /// is open; `Accepted`, `Dismissed` and `Expired` are all terminal.
    pub fn is_open(&self) -> bool {
        self.state == ProposalState::Proposed
    }

    /// Whether a human decided this packet. An expired packet is terminal
    /// but undecided, so it returns `false` here.
    pub fn is_decided(&self) -> bool {
        self.state.is_decided()
    }

    /// Accept the packet. Only a proposed packet can be decided; a second
    /// decision changes nothing and returns `false`.
    pub fn accept(&mut self) -> bool {
        self.decide(ProposalState::Accepted)
    }

    /// Dismiss the packet. Only a proposed packet can be decided; a second
    /// decision changes nothing and returns `false`.
    pub fn dismiss(&mut self) -> bool {
        self.decide(ProposalState::Dismissed)
    }

    fn decide(&mut self, next: ProposalState) -> bool {
        if !self.is_open() {
            return false;
        }
        self.state = next;
        true
    }

    /// The most recent evidence observation time, if there is evidence.
    pub fn latest_evidence_at_ms(&self) -> Option<i64> {
        self.evidence.iter().map(|item| item.observed_at_ms).max()
    }

    /// A deterministic hash of the evidence rows (`source`, `reference`,
    /// `hash`) in canonical order. Observation times are excluded on
    /// purpose: freshness is compared separately, identity is not.
    pub fn evidence_hash(&self) -> String {
        let mut parts: Vec<(&str, &str, &str)> = self
            .evidence
            .iter()
            .map(|item| {
                (
                    item.source.as_str(),
                    item.reference.as_str(),
                    item.hash.as_str(),
                )
            })
            .collect();
        parts.sort();
        let mut hasher = ContentHasher::new();
        for (source, reference, hash) in parts {
            hasher.feed_str(source);
            hasher.feed_str(reference);
            hasher.feed_str(hash);
        }
        hasher.finish()
    }

    fn fingerprint(&self) -> String {
        compute_dedupe_key(
            &self.watchdog_id,
            self.kind,
            &self.subject_refs,
            &self.evidence_hash(),
        )
    }

    /// Record a repeat sighting of this packet, if `candidate` is one.
    ///
    /// A sighting counts only when the candidate has the same dedupe key,
    /// carries fresher evidence, and this packet is still proposed. On a
    /// counted sighting the sighting count and `last_seen_at_ms` advance and
    /// the fresher evidence replaces the old; the packet's identity and
    /// state are unchanged. Anything else is ignored and returns `false`.
    pub fn record_sighting(&mut self, candidate: &WatchProposal) -> bool {
        if !self.is_open() || !is_duplicate_sighting(self, candidate) {
            return false;
        }
        if let Some(at) = candidate.latest_evidence_at_ms() {
            self.last_seen_at_ms = self.last_seen_at_ms.max(at);
        }
        self.evidence = candidate.evidence.clone();
        self.sightings = self.sightings.saturating_add(1);
        true
    }
}

/// The dedupe key for a packet-to-be: a deterministic hash of the watchdog
/// id, the kind, the canonical subject references and the evidence hash.
/// Any change to evidence content changes the key, so changed evidence
/// becomes a new packet rather than being swallowed as a duplicate.
pub fn compute_dedupe_key(
    watchdog_id: &str,
    kind: ProposalKind,
    subject_refs: &[String],
    evidence_hash: &str,
) -> String {
    let mut hasher = ContentHasher::new();
    hasher.feed_str(watchdog_id);
    hasher.feed_str(kind.as_str());
    for subject in canonical_subjects(subject_refs) {
        hasher.feed_str(&subject);
    }
    hasher.feed_str(evidence_hash);
    hasher.finish()
}

/// Whether `candidate` is a repeat sighting of `existing`.
///
/// True only when both packets fingerprint to the same dedupe key *and* the
/// candidate's evidence is fresher than the existing packet's latest
/// evidence. Same key with equal or older evidence (a replayed sweep, a
/// stale feed) is not a fresh sighting and must not refresh `last_seen_at_ms`.
pub fn is_duplicate_sighting(existing: &WatchProposal, candidate: &WatchProposal) -> bool {
    if existing.fingerprint() != candidate.fingerprint() {
        return false;
    }
    match (
        existing.latest_evidence_at_ms(),
        candidate.latest_evidence_at_ms(),
    ) {
        (Some(current), Some(incoming)) => incoming > current,
        _ => false,
    }
}

fn canonical_subjects(subject_refs: &[String]) -> Vec<String> {
    let mut subjects = subject_refs.to_vec();
    subjects.sort();
    subjects.dedup();
    subjects
}

/// Deterministic FNV-1a content hash over length-prefixed strings, so field
/// boundaries cannot be blurred by crafted values. Identity only; not a seal.
struct ContentHasher {
    state: u64,
}

impl ContentHasher {
    fn new() -> Self {
        Self {
            state: 0xcbf2_9ce4_8422_2325,
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.state ^= u64::from(*byte);
            self.state = self.state.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn feed_str(&mut self, value: &str) {
        self.feed(&(value.len() as u64).to_le_bytes());
        self.feed(value.as_bytes());
    }

    fn finish(&self) -> String {
        format!("{:016x}", self.state)
    }
}

/// Thresholds for the futility suggestion. Zero turns a leg off: a zero
/// `max_consecutive_dismissals` never suggests on the streak leg, and a zero
/// `min_decisions` never suggests on the precision leg.
///
/// The defaults are starting values to falsify in a pilot (a minimum of ten
/// decisions before precision is judged, a thirty percent acceptance floor,
/// three consecutive dismissals), not measured claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FutilityPolicy {
    /// Minimum decided count before the precision leg can fire.
    pub min_decisions: u32,
    /// Acceptance floor, as a percent of decided proposals.
    pub precision_floor_percent: u32,
    /// Trailing dismissal streak that suggests suspension on its own.
    pub max_consecutive_dismissals: u32,
}

impl Default for FutilityPolicy {
    fn default() -> Self {
        Self {
            min_decisions: 10,
            precision_floor_percent: 30,
            max_consecutive_dismissals: 3,
        }
    }
}

/// Why suspension is being suggested. A suggestion only: the caller decides
/// whether anything is suspended, and a human owns that call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FutilitySuggestion {
    /// The trailing streak of dismissals reached the policy threshold.
    ConsecutiveDismissals { count: u32, threshold: u32 },
    /// Enough decisions exist and the acceptance rate is below the floor.
    PrecisionBelowFloor {
        percent: u32,
        floor_percent: u32,
        decided: u32,
        min_decisions: u32,
    },
}

/// The trailing run of dismissals in a chronological decision history. The
/// run stops at the first non-dismissal from the end; undecided (`Proposed`)
/// entries belong in no decision history, and if present they stop the run.
/// `Expired` entries are the one exception: expiry records no human
/// decision, so expired entries are skipped entirely — they neither extend
/// the run (they are not dismissals) nor break it.
pub fn consecutive_dismissals(history: &[ProposalState]) -> u32 {
    history
        .iter()
        .rev()
        .filter(|state| **state != ProposalState::Expired)
        .take_while(|state| **state == ProposalState::Dismissed)
        .count() as u32
}

/// Acceptance precision as a whole percent: `accepted * 100 / decided`,
/// where decided counts accepted plus dismissed only. Expired packets are
/// neither accepted nor dismissed and never enter the denominator: expiry
/// is not a human decision. `None` when nothing has been decided, so a
/// denominator is never invented.
pub fn precision_percent(accepted: u32, dismissed: u32) -> Option<u32> {
    let decided = u64::from(accepted) + u64::from(dismissed);
    if decided == 0 {
        return None;
    }
    Some((u64::from(accepted) * 100 / decided) as u32)
}

/// Whether the history suggests suspending the source of these proposals.
///
/// Checks the consecutive-dismissal streak first, then precision. Precision
/// uses decided proposals only. `Expired` entries record no human decision
/// and are excluded from both legs: they do not count as dismissals, do
/// not enter the decided denominator, and do not break a dismissal streak.
/// Returns `None` while the evidence cannot support a suggestion under
/// `policy`.
pub fn futility_suggestion(
    history: &[ProposalState],
    policy: &FutilityPolicy,
) -> Option<FutilitySuggestion> {
    let streak = consecutive_dismissals(history);
    if policy.max_consecutive_dismissals > 0 && streak >= policy.max_consecutive_dismissals {
        return Some(FutilitySuggestion::ConsecutiveDismissals {
            count: streak,
            threshold: policy.max_consecutive_dismissals,
        });
    }
    if policy.min_decisions == 0 {
        return None;
    }
    let accepted = history
        .iter()
        .filter(|state| **state == ProposalState::Accepted)
        .count() as u32;
    let dismissed = history
        .iter()
        .filter(|state| **state == ProposalState::Dismissed)
        .count() as u32;
    let decided = accepted + dismissed;
    if decided < policy.min_decisions {
        return None;
    }
    let percent = precision_percent(accepted, dismissed)?;
    if percent < policy.precision_floor_percent {
        return Some(FutilitySuggestion::PrecisionBelowFloor {
            percent,
            floor_percent: policy.precision_floor_percent,
            decided,
            min_decisions: policy.min_decisions,
        });
    }
    None
}

/// One typed observation presented to a [`tick`] sweep: a proposal-to-be,
/// minus identity, confidence and any decision. Those are derived by the
/// sweep from the signal and the [`TickPolicy`], never carried by the
/// signal itself.
///
/// `observed_at_ms` is the sweep time of this observation and is
/// authoritative for freshness: the sweep stamps it onto the candidate
/// packet's evidence copies (evidence identity excludes observation time,
/// per [`WatchProposal::evidence_hash`], so identity is unaffected).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signal {
    pub kind: ProposalKind,
    pub subject: String,
    pub evidence_refs: Vec<EvidenceRef>,
    pub observed_at_ms: i64,
}

impl Signal {
    pub fn new(
        kind: ProposalKind,
        subject: impl Into<String>,
        evidence_refs: Vec<EvidenceRef>,
        observed_at_ms: i64,
    ) -> Self {
        Self {
            kind,
            subject: subject.into(),
            evidence_refs,
            observed_at_ms,
        }
    }
}

/// Thresholds a [`tick`] sweep applies when folding signals into proposals.
///
/// The defaults are starting values to falsify in a pilot (a `Medium`
/// confidence floor for admitting a *new* packet, two distinct evidence
/// rows for `Medium` and three for `High`, and the slice-1 futility
/// defaults), not measured claims. A zero evidence threshold turns that
/// confidence leg off, matching the zero-leg rule in [`FutilityPolicy`].
/// [`TickPolicy::default`] leaves `watchdog_id` empty, so a sweep under it
/// can mint nothing until the caller names its watchdog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TickPolicy {
    /// Watchdog identity stamped on proposals this sweep creates; it is
    /// part of the dedupe key, so it must match the identity already
    /// carried by the packets in the sweep's list.
    pub watchdog_id: String,
    /// Minimum derived confidence for admitting a *new* proposal. The
    /// floor gates creation only: a fresher repeat sighting of an
    /// already-admitted packet still refreshes it.
    pub confidence_floor: ConfidenceRank,
    /// Distinct evidence rows at or above which confidence is `Medium`.
    pub medium_min_evidence_refs: usize,
    /// Distinct evidence rows at or above which confidence is `High`.
    pub high_min_evidence_refs: usize,
    /// Futility thresholds, applied per kind to decided history.
    pub futility: FutilityPolicy,
}

impl TickPolicy {
    pub fn new(watchdog_id: impl Into<String>) -> Self {
        Self {
            watchdog_id: watchdog_id.into(),
            confidence_floor: ConfidenceRank::Medium,
            medium_min_evidence_refs: 2,
            high_min_evidence_refs: 3,
            futility: FutilityPolicy::default(),
        }
    }

    /// The confidence derived for a signal from its evidence alone:
    /// distinct evidence rows (same source, reference and hash count
    /// once) are weighed against the policy thresholds.
    pub fn confidence_for(&self, evidence_refs: &[EvidenceRef]) -> ConfidenceRank {
        let distinct = distinct_evidence_count(evidence_refs);
        if self.high_min_evidence_refs > 0 && distinct >= self.high_min_evidence_refs {
            ConfidenceRank::High
        } else if self.medium_min_evidence_refs > 0 && distinct >= self.medium_min_evidence_refs {
            ConfidenceRank::Medium
        } else {
            ConfidenceRank::Low
        }
    }
}

impl Default for TickPolicy {
    fn default() -> Self {
        Self::new(String::new())
    }
}

fn distinct_evidence_count(evidence_refs: &[EvidenceRef]) -> usize {
    let mut parts: Vec<(&str, &str, &str)> = evidence_refs
        .iter()
        .map(|item| {
            (
                item.source.as_str(),
                item.reference.as_str(),
                item.hash.as_str(),
            )
        })
        .collect();
    parts.sort();
    parts.dedup();
    parts.len()
}

/// A per-kind futility suggestion carried in a [`TickReport`]. A value for
/// the caller only: returning it changes no proposal and suspends nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KindFutilitySuggestion {
    pub kind: ProposalKind,
    pub suggestion: FutilitySuggestion,
}

/// What one [`tick`] sweep did with its signals.
///
/// Every signal lands in exactly one bucket, so `created.len() +
/// updated.len() + stale_ignored + below_confidence_floor +
/// invalid_signals + decided_ignored` equals the number of signals fed
/// in. `created` and `updated` carry proposal ids in processing order
/// (an id repeats in `updated` if the same packet was refreshed twice).
/// Counted outcomes are frozen at sweep time from the same identity
/// rules the packets themselves use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickReport {
    /// Ids of new proposed packets appended by this sweep.
    pub created: Vec<String>,
    /// Ids of existing open packets refreshed by a fresher sighting.
    pub updated: Vec<String>,
    /// Signals whose dedupe key matched an open packet but whose
    /// evidence was not fresher (an equal-time replay counts here too):
    /// nothing was refreshed.
    pub stale_ignored: usize,
    /// New signals whose derived confidence fell below the policy floor.
    pub below_confidence_floor: usize,
    /// Signals dropped before identity was considered: blank subject, no
    /// evidence refs, or a packet that could not be built under the
    /// policy's watchdog identity.
    pub invalid_signals: usize,
    /// Signals whose dedupe key matched an already-decided packet. A
    /// decided packet accrues no sightings, so the signal is dropped.
    pub decided_ignored: usize,
    /// Per-kind futility suggestions, in taxonomy order, snapshotted
    /// from decided history before the sweep mutated anything.
    pub futility_suggestions: Vec<KindFutilitySuggestion>,
}

/// Fold one batch of signals into the caller's proposal list, in order.
///
/// The list is the caller's pool for this watchdog. It may hold decided
/// packets alongside open ones: decided entries are read only for the
/// per-kind futility snapshot (taken before the sweep, in list order,
/// which the caller keeps chronological) and are never modified. Open
/// entries are the only ones a sighting can refresh.
///
/// Per signal, exactly one outcome is recorded in the [`TickReport`]:
///
/// * blank subject or no evidence: dropped as invalid;
/// * dedupe key (see [`compute_dedupe_key`]) matches an open packet: the
///   packet is refreshed in place when the sighting is fresher (see
///   [`WatchProposal::record_sighting`]), otherwise the replay is stale;
/// * dedupe key matches a decided packet: dropped, since a decided
///   packet accrues no sightings;
/// * no match and derived confidence ([`TickPolicy::confidence_for`])
///   below the floor: dropped;
/// * no match and confidence at or above the floor: one new proposed
///   packet is appended, stamped with the signal's observation time and
///   a deterministic id derived from its dedupe key. It carries no
///   suggested action: drafting preview text stays with the caller.
///
/// The sweep decides no proposal and suspends nothing. Futility
/// suggestions come back as data in the report; acting on one is a
/// decision for the caller and the human who owns the contract.
pub fn tick(signals: &[Signal], open: &mut Vec<WatchProposal>, policy: &TickPolicy) -> TickReport {
    let mut report = TickReport {
        futility_suggestions: futility_snapshot(open, &policy.futility),
        ..TickReport::default()
    };
    for signal in signals {
        if signal.subject.trim().is_empty() || signal.evidence_refs.is_empty() {
            report.invalid_signals += 1;
            continue;
        }
        let evidence: Vec<EvidenceRef> = signal
            .evidence_refs
            .iter()
            .cloned()
            .map(|mut item| {
                item.observed_at_ms = signal.observed_at_ms;
                item
            })
            .collect();
        let confidence = policy.confidence_for(&evidence);
        let mut candidate = match WatchProposal::new(ProposalSpec {
            id: "tick:candidate".to_string(),
            watchdog_id: policy.watchdog_id.clone(),
            kind: signal.kind,
            subject_refs: vec![signal.subject.clone()],
            evidence,
            confidence,
            suggested_action: None,
            seen_at_ms: signal.observed_at_ms,
        }) {
            Ok(packet) => packet,
            Err(_) => {
                report.invalid_signals += 1;
                continue;
            }
        };
        let matched = open.iter().position(|existing| {
            compute_dedupe_key(
                &existing.watchdog_id,
                existing.kind,
                &existing.subject_refs,
                &existing.evidence_hash(),
            ) == candidate.dedupe_key
        });
        if let Some(index) = matched {
            if !open[index].is_open() {
                report.decided_ignored += 1;
                continue;
            }
            if open[index].record_sighting(&candidate) {
                let id = open[index].id.clone();
                report.updated.push(id);
            } else {
                report.stale_ignored += 1;
            }
            continue;
        }
        if !candidate.confidence.meets_floor(policy.confidence_floor) {
            report.below_confidence_floor += 1;
            continue;
        }
        let base_id = format!("{}:{}", policy.watchdog_id, candidate.dedupe_key);
        candidate.id = unique_proposal_id(open, &base_id);
        report.created.push(candidate.id.clone());
        open.push(candidate);
    }
    report
}

/// Render one [`TickReport`] as plain text lines, joined by `\n` with no
/// trailing newline.
///
/// The first six lines, in order, are `created` and `updated` (ids joined
/// by a comma, or `none` when a list is empty), then the counts
/// `stale_ignored`, `below_floor` (the report's
/// `below_confidence_floor` field), `invalid` (its `invalid_signals`
/// field) and `decided_ignored`. One further line per futility suggestion
/// follows, in report order: `futility <kind>: <suggestion>`, using the
/// kind's dotted wire name. An empty report renders exactly the six
/// count/id lines and no futility lines.
///
/// This is a pure rendering of the report value: it changes nothing, and
/// a futility line only restates a suggestion the sweep snapshotted.
pub fn render_tick_report_text(report: &TickReport) -> String {
    fn ids_or_none(ids: &[String]) -> String {
        if ids.is_empty() {
            "none".to_string()
        } else {
            ids.join(",")
        }
    }
    fn suggestion_label(suggestion: &FutilitySuggestion) -> String {
        match suggestion {
            FutilitySuggestion::ConsecutiveDismissals { count, threshold } => {
                format!("consecutive-dismissals count={count} threshold={threshold}")
            }
            FutilitySuggestion::PrecisionBelowFloor {
                percent,
                floor_percent,
                decided,
                min_decisions,
            } => format!(
                "precision-below-floor percent={percent} floor_percent={floor_percent} \
                 decided={decided} min_decisions={min_decisions}"
            ),
        }
    }

    let mut lines = vec![
        format!("created: {}", ids_or_none(&report.created)),
        format!("updated: {}", ids_or_none(&report.updated)),
        format!("stale_ignored: {}", report.stale_ignored),
        format!("below_floor: {}", report.below_confidence_floor),
        format!("invalid: {}", report.invalid_signals),
        format!("decided_ignored: {}", report.decided_ignored),
    ];
    for entry in &report.futility_suggestions {
        lines.push(format!(
            "futility {}: {}",
            entry.kind.as_str(),
            suggestion_label(&entry.suggestion)
        ));
    }
    lines.join("\n")
}

/// Expire the open proposals whose last sighting is older than
/// `max_age_ms` relative to `now_ms`, returning their ids in input order.
///
/// Staleness is judged on `last_seen_at_ms` alone, strictly: a packet is
/// stale only when `last_seen_at_ms < now_ms - max_age_ms`, so a packet
/// exactly `max_age_ms` old is kept. Each reported packet transitions
/// `Proposed -> Expired` in place. `Expired` is terminal, like a decided
/// state for sighting and tick purposes, but it is not a human decision:
/// the futility arithmetic excludes it rather than counting it as a
/// dismissal. Decided packets (`Accepted` or `Dismissed`) and packets
/// already `Expired` are never reported and never touched, however old,
/// so a repeat sweep reports nothing new.
pub fn expire_stale(proposals: &mut [WatchProposal], now_ms: i64, max_age_ms: i64) -> Vec<String> {
    let cutoff_ms = now_ms.saturating_sub(max_age_ms);
    let mut stale = Vec::new();
    for proposal in proposals.iter_mut() {
        if proposal.is_open() && proposal.last_seen_at_ms < cutoff_ms {
            proposal.state = ProposalState::Expired;
            stale.push(proposal.id.clone());
        }
    }
    stale
}

/// How old a proposal's last sighting is, bucketed against two caller-supplied
/// thresholds. A classification only: it changes nothing, and a proposal's
/// [`ProposalState`] is irrelevant, so open, decided and expired packets all
/// bucket the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgeBucket {
    /// Recent: `age <= fresh_ms`.
    Fresh,
    /// Between the thresholds: `fresh_ms < age < stale_ms`.
    Aging,
    /// Old: `age >= stale_ms`.
    Stale,
}

impl AgeBucket {
    pub fn as_str(self) -> &'static str {
        match self {
            AgeBucket::Fresh => "fresh",
            AgeBucket::Aging => "aging",
            AgeBucket::Stale => "stale",
        }
    }
}

impl fmt::Display for AgeBucket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Classify a proposal's `last_seen_at_ms` into an [`AgeBucket`] relative to
/// `now_ms`, using two caller-supplied thresholds in milliseconds.
///
/// Age is `now_ms - last_seen_at_ms`, computed with saturating subtraction:
/// a last sighting in the future yields age 0, and a subtraction that would
/// overflow yields the saturated bound, never a wrapped negative value. A
/// proposal is [`AgeBucket::Fresh`] when `age <= fresh_ms`,
/// [`AgeBucket::Stale`] when `age >= stale_ms`, and [`AgeBucket::Aging`] in
/// between. Both boundaries are inclusive, so `age == fresh_ms` is Fresh and
/// `age == stale_ms` is Stale.
///
/// This is a pure read of `last_seen_at_ms`: the proposal's state is
/// irrelevant, and nothing here is changed or decided.
pub fn age_bucket(
    proposal: &WatchProposal,
    now_ms: i64,
    fresh_ms: i64,
    stale_ms: i64,
) -> AgeBucket {
    let age_ms = now_ms.saturating_sub(proposal.last_seen_at_ms);
    if age_ms <= fresh_ms {
        AgeBucket::Fresh
    } else if age_ms >= stale_ms {
        AgeBucket::Stale
    } else {
        AgeBucket::Aging
    }
}

/// The proposals of one kind, borrowed from the caller's list in input
/// order. No proposal is changed, decided or executed: this is a read-only
/// view, and repeated ids keep their relative positions. An empty vector
/// is returned when no packet carries `kind`.
pub fn proposals_by_kind(proposals: &[WatchProposal], kind: ProposalKind) -> Vec<&WatchProposal> {
    proposals
        .iter()
        .filter(|packet| packet.kind == kind)
        .collect()
}

/// A per-kind count of the caller's proposals, in [`ProposalKind::ALL`]
/// taxonomy order, omitting kinds with none.
///
/// Like [`proposals_by_kind`], this is a read-only view: it counts packets,
/// changes no proposal, and acts on none. An empty list yields an empty
/// vector.
pub fn count_by_kind(proposals: &[WatchProposal]) -> Vec<(ProposalKind, usize)> {
    ProposalKind::ALL
        .into_iter()
        .filter_map(|kind| {
            let count = proposals
                .iter()
                .filter(|packet| packet.kind == kind)
                .count();
            (count > 0).then_some((kind, count))
        })
        .collect()
}

/// The per-kind futility suggestion for each kind whose decided history
/// supports one, in taxonomy order. Only decided entries enter a kind's
/// history, in list order; open entries neither count nor break a run,
/// and neither do expired entries — expiry is not a human decision, so
/// an expired packet must not count as a dismissal or mask one. (This is
/// deliberately `is_decided`, not merely `!is_open`: the latter would
/// admit `Expired` into the history.)
fn futility_snapshot(
    open: &[WatchProposal],
    policy: &FutilityPolicy,
) -> Vec<KindFutilitySuggestion> {
    let mut suggestions = Vec::new();
    for kind in ProposalKind::ALL {
        let history: Vec<ProposalState> = open
            .iter()
            .filter(|packet| packet.kind == kind && packet.is_decided())
            .map(|packet| packet.state)
            .collect();
        if let Some(suggestion) = futility_suggestion(&history, policy) {
            suggestions.push(KindFutilitySuggestion { kind, suggestion });
        }
    }
    suggestions
}

fn unique_proposal_id(open: &[WatchProposal], base_id: &str) -> String {
    let mut id = base_id.to_string();
    let mut suffix = 2_u64;
    while open.iter().any(|packet| packet.id == id) {
        id = format!("{base_id}:{suffix}");
        suffix = suffix.saturating_add(1);
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proposal(
        id: &str,
        kind: ProposalKind,
        subjects: &[&str],
        evidence_hash: &str,
        observed_at_ms: i64,
    ) -> WatchProposal {
        WatchProposal::new(ProposalSpec {
            id: id.to_string(),
            watchdog_id: "wd-test".to_string(),
            kind,
            subject_refs: subjects.iter().map(|s| s.to_string()).collect(),
            evidence: vec![EvidenceRef::new(
                "vault",
                "decision:412",
                evidence_hash,
                observed_at_ms,
            )],
            confidence: ConfidenceRank::High,
            suggested_action: None,
            seen_at_ms: observed_at_ms,
        })
        .expect("fixture proposal builds")
    }

    #[test]
    fn kind_wire_names_are_closed_and_round_trip() {
        assert_eq!(ProposalKind::ALL.len(), 7);
        let mut names: Vec<&str> = ProposalKind::ALL.iter().map(|k| k.as_str()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 7, "wire names must be unique");
        for kind in ProposalKind::ALL {
            assert_eq!(ProposalKind::from_spec_str(kind.as_str()), Some(kind));
        }
        assert_eq!(ProposalKind::from_spec_str("vault.stale"), None);
        assert_eq!(ProposalKind::GraphDrift.to_string(), "graph.drift");
        assert_eq!(ProposalKind::ToolSunset.to_string(), "tool.sunset");
    }

    #[test]
    fn confidence_rank_is_ordered_and_floored() {
        assert!(ConfidenceRank::Low < ConfidenceRank::Medium);
        assert!(ConfidenceRank::Medium < ConfidenceRank::High);
        assert!(ConfidenceRank::High.meets_floor(ConfidenceRank::Medium));
        assert!(!ConfidenceRank::Low.meets_floor(ConfidenceRank::Medium));
        assert_eq!(
            ConfidenceRank::from_spec_str("high"),
            Some(ConfidenceRank::High)
        );
        assert_eq!(ConfidenceRank::from_spec_str("certain"), None);
    }

    #[test]
    fn constructor_rejects_half_evidence_packets() {
        let no_subjects = WatchProposal::new(ProposalSpec {
            id: "p1".to_string(),
            watchdog_id: "wd".to_string(),
            kind: ProposalKind::GraphDrift,
            subject_refs: vec![],
            evidence: vec![EvidenceRef::new("graph", "n:1", "h", 1)],
            confidence: ConfidenceRank::Low,
            suggested_action: None,
            seen_at_ms: 1,
        });
        assert_eq!(no_subjects, Err(ProposalError::NoSubjects));

        let no_evidence = WatchProposal::new(ProposalSpec {
            id: "p1".to_string(),
            watchdog_id: "wd".to_string(),
            kind: ProposalKind::GraphDrift,
            subject_refs: vec!["n:1".to_string()],
            evidence: vec![],
            confidence: ConfidenceRank::Low,
            suggested_action: None,
            seen_at_ms: 1,
        });
        assert_eq!(no_evidence, Err(ProposalError::NoEvidence));
    }

    #[test]
    fn dedupe_key_ignores_subject_order_but_not_evidence_content() {
        let first = proposal(
            "p1",
            ProposalKind::VaultRotate,
            &["decision:412", "decision:388"],
            "aaa",
            100,
        );
        let reordered = proposal(
            "p2",
            ProposalKind::VaultRotate,
            &["decision:388", "decision:412", "decision:412"],
            "aaa",
            100,
        );
        assert_eq!(first.dedupe_key, reordered.dedupe_key);

        let changed_evidence = proposal(
            "p3",
            ProposalKind::VaultRotate,
            &["decision:412", "decision:388"],
            "bbb",
            100,
        );
        assert_ne!(first.dedupe_key, changed_evidence.dedupe_key);
    }

    #[test]
    fn evidence_hash_ignores_observation_time() {
        let older = proposal("p1", ProposalKind::GraphDrift, &["n:1"], "aaa", 100);
        let fresher = proposal("p2", ProposalKind::GraphDrift, &["n:1"], "aaa", 200);
        assert_eq!(older.evidence_hash(), fresher.evidence_hash());
        assert_eq!(older.dedupe_key, fresher.dedupe_key);
    }

    #[test]
    fn fresh_same_key_sighting_updates_in_place() {
        let mut existing = proposal("p1", ProposalKind::SessionStuck, &["lease:9"], "aaa", 100);
        let candidate = proposal("p2", ProposalKind::SessionStuck, &["lease:9"], "aaa", 200);
        assert!(is_duplicate_sighting(&existing, &candidate));
        assert!(existing.record_sighting(&candidate));
        assert_eq!(existing.id, "p1");
        assert_eq!(existing.sightings, 2);
        assert_eq!(existing.last_seen_at_ms, 200);
        assert_eq!(existing.latest_evidence_at_ms(), Some(200));
        // The replaced evidence is now the baseline: replaying 200 is stale.
        assert!(!existing.record_sighting(&candidate));
        assert_eq!(existing.sightings, 2);
    }

    #[test]
    fn stale_replay_is_not_a_fresh_sighting() {
        let mut existing = proposal("p1", ProposalKind::ToolFailure, &["tool:x"], "aaa", 200);
        let replay = proposal("p2", ProposalKind::ToolFailure, &["tool:x"], "aaa", 100);
        assert!(!is_duplicate_sighting(&existing, &replay));
        assert!(!existing.record_sighting(&replay));
        assert_eq!(existing.sightings, 1);
        assert_eq!(existing.last_seen_at_ms, 200);
    }

    #[test]
    fn different_subject_is_not_a_duplicate() {
        let existing = proposal("p1", ProposalKind::CostAnomaly, &["acct:a"], "aaa", 100);
        let other = proposal("p2", ProposalKind::CostAnomaly, &["acct:b"], "aaa", 200);
        assert!(!is_duplicate_sighting(&existing, &other));
    }

    #[test]
    fn decided_packet_accrues_no_sightings_and_takes_no_second_decision() {
        let mut packet = proposal("p1", ProposalKind::VaultRotate, &["decision:1"], "aaa", 100);
        let candidate = proposal("p2", ProposalKind::VaultRotate, &["decision:1"], "aaa", 200);
        assert!(packet.dismiss());
        assert_eq!(packet.state, ProposalState::Dismissed);
        assert!(!packet.is_open());
        assert!(!packet.accept());
        assert!(!packet.record_sighting(&candidate));
        assert_eq!(packet.sightings, 1);
    }

    #[test]
    fn precision_percent_never_invents_a_denominator() {
        assert_eq!(precision_percent(0, 0), None);
        assert_eq!(precision_percent(1, 3), Some(25));
        assert_eq!(precision_percent(3, 0), Some(100));
    }

    #[test]
    fn futility_suggests_on_consecutive_dismissals() {
        use ProposalState::{Accepted, Dismissed};
        let history = [Accepted, Dismissed, Dismissed, Dismissed];
        assert_eq!(consecutive_dismissals(&history), 3);
        assert_eq!(
            futility_suggestion(&history, &FutilityPolicy::default()),
            Some(FutilitySuggestion::ConsecutiveDismissals {
                count: 3,
                threshold: 3,
            })
        );
    }

    #[test]
    fn futility_suggests_on_precision_below_floor_after_enough_decisions() {
        use ProposalState::{Accepted, Dismissed};
        // 8 dismissals then 2 accepts: no trailing streak, precision 20%.
        let mut history = vec![Dismissed; 8];
        history.extend([Accepted, Accepted]);
        assert_eq!(consecutive_dismissals(&history), 0);
        assert_eq!(
            futility_suggestion(&history, &FutilityPolicy::default()),
            Some(FutilitySuggestion::PrecisionBelowFloor {
                percent: 20,
                floor_percent: 30,
                decided: 10,
                min_decisions: 10,
            })
        );
    }

    #[test]
    fn futility_stays_silent_on_healthy_or_thin_history() {
        use ProposalState::{Accepted, Dismissed};
        assert_eq!(futility_suggestion(&[], &FutilityPolicy::default()), None);
        // Thin history: streak of 2 dismissal under both legs.
        let thin = [Dismissed, Dismissed];
        assert_eq!(futility_suggestion(&thin, &FutilityPolicy::default()), None);
        // Healthy: precision 50%, trailing streak 2.
        let healthy = [
            Accepted, Accepted, Accepted, Dismissed, Dismissed, Accepted, Accepted, Accepted,
            Dismissed, Dismissed,
        ];
        assert_eq!(
            futility_suggestion(&healthy, &FutilityPolicy::default()),
            None
        );
    }

    #[test]
    fn zero_policy_legs_never_suggest() {
        use ProposalState::Dismissed;
        let policy = FutilityPolicy {
            min_decisions: 0,
            precision_floor_percent: 30,
            max_consecutive_dismissals: 0,
        };
        let history = [Dismissed; 12];
        assert_eq!(futility_suggestion(&history, &policy), None);
    }

    fn signal(
        kind: ProposalKind,
        subject: &str,
        evidence_hashes: &[&str],
        observed_at_ms: i64,
    ) -> Signal {
        Signal::new(
            kind,
            subject,
            evidence_hashes
                .iter()
                .map(|hash| EvidenceRef::new("vault", "decision:412", *hash, observed_at_ms))
                .collect(),
            observed_at_ms,
        )
    }

    fn tick_outcomes(report: &TickReport) -> usize {
        report.created.len()
            + report.updated.len()
            + report.stale_ignored
            + report.below_confidence_floor
            + report.invalid_signals
            + report.decided_ignored
    }

    #[test]
    fn tick_creates_proposal_for_new_signal() {
        let policy = TickPolicy::new("wd-test");
        let mut open: Vec<WatchProposal> = Vec::new();
        // Two distinct evidence rows derive Medium, meeting the floor.
        let incoming = signal(ProposalKind::GraphDrift, "n:1", &["aaa", "bbb"], 100);
        let report = tick(&[incoming], &mut open, &policy);
        assert_eq!(tick_outcomes(&report), 1);
        assert_eq!(report.updated.len(), 0);
        assert_eq!(report.created.len(), 1);
        assert_eq!(open.len(), 1);
        let created = &open[0];
        assert_eq!(created.id, report.created[0]);
        assert_eq!(created.watchdog_id, "wd-test");
        assert_eq!(created.kind, ProposalKind::GraphDrift);
        assert_eq!(created.subject_refs, vec!["n:1".to_string()]);
        assert_eq!(created.confidence, ConfidenceRank::Medium);
        assert_eq!(created.state, ProposalState::Proposed);
        assert!(created.is_open());
        assert_eq!(created.suggested_action, None);
        assert_eq!(created.first_seen_at_ms, 100);
        assert_eq!(created.last_seen_at_ms, 100);
        assert_eq!(created.latest_evidence_at_ms(), Some(100));
        assert_eq!(created.sightings, 1);
        assert!(report.futility_suggestions.is_empty());
    }

    #[test]
    fn tick_duplicate_fresh_sighting_updates_in_place() {
        let policy = TickPolicy::new("wd-test");
        // Existing packet from the shared fixture: one evidence row at 100.
        let mut open = vec![proposal(
            "p1",
            ProposalKind::SessionStuck,
            &["lease:9"],
            "aaa",
            100,
        )];
        let incoming = signal(ProposalKind::SessionStuck, "lease:9", &["aaa"], 200);
        let report = tick(&[incoming], &mut open, &policy);
        assert_eq!(tick_outcomes(&report), 1);
        assert_eq!(report.created.len(), 0);
        assert_eq!(report.updated, vec!["p1".to_string()]);
        assert_eq!(open.len(), 1, "a fresh sighting mints no duplicate");
        assert_eq!(open[0].id, "p1");
        assert_eq!(open[0].sightings, 2);
        assert_eq!(open[0].first_seen_at_ms, 100);
        assert_eq!(open[0].last_seen_at_ms, 200);
        assert_eq!(open[0].latest_evidence_at_ms(), Some(200));
        assert_eq!(open[0].state, ProposalState::Proposed);
    }

    #[test]
    fn tick_stale_replay_is_ignored() {
        let policy = TickPolicy::new("wd-test");
        let mut open = vec![proposal(
            "p1",
            ProposalKind::SessionStuck,
            &["lease:9"],
            "aaa",
            200,
        )];
        let older = signal(ProposalKind::SessionStuck, "lease:9", &["aaa"], 100);
        let equal = signal(ProposalKind::SessionStuck, "lease:9", &["aaa"], 200);
        let report = tick(&[older, equal], &mut open, &policy);
        assert_eq!(tick_outcomes(&report), 2);
        assert_eq!(report.stale_ignored, 2);
        assert_eq!(report.created.len(), 0);
        assert_eq!(report.updated.len(), 0);
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].sightings, 1);
        assert_eq!(open[0].last_seen_at_ms, 200);
        assert_eq!(open[0].latest_evidence_at_ms(), Some(200));
    }

    #[test]
    fn tick_reports_futility_suggestion_per_kind_without_suspending() {
        let policy = TickPolicy::new("wd-test");
        let mut open = vec![
            proposal("c1", ProposalKind::CostAnomaly, &["acct:a"], "aaa", 100),
            proposal("c2", ProposalKind::CostAnomaly, &["acct:b"], "aaa", 200),
            proposal("c3", ProposalKind::CostAnomaly, &["acct:c"], "aaa", 300),
            proposal("g1", ProposalKind::GraphDrift, &["n:1"], "aaa", 400),
        ];
        for packet in open.iter_mut().take(3) {
            assert!(packet.dismiss());
        }
        assert!(open[3].accept());
        let report = tick(&[], &mut open, &policy);
        assert_eq!(
            report.futility_suggestions,
            vec![KindFutilitySuggestion {
                kind: ProposalKind::CostAnomaly,
                suggestion: FutilitySuggestion::ConsecutiveDismissals {
                    count: 3,
                    threshold: 3,
                },
            }]
        );
        // The suggestion is data only: every packet keeps its state.
        assert_eq!(open.len(), 4);
        assert!(
            open.iter()
                .take(3)
                .all(|p| p.state == ProposalState::Dismissed)
        );
        assert_eq!(open[3].state, ProposalState::Accepted);
    }

    #[test]
    fn tick_skips_new_signal_below_the_confidence_floor() {
        let policy = TickPolicy::new("wd-test");
        assert_eq!(policy.futility, FutilityPolicy::default());
        // One distinct evidence row derives Low, under the Medium floor.
        let thin = signal(ProposalKind::ToolFailure, "tool:x", &["aaa"], 100);
        assert_eq!(
            policy.confidence_for(&thin.evidence_refs),
            ConfidenceRank::Low
        );
        let mut open: Vec<WatchProposal> = Vec::new();
        let report = tick(&[thin], &mut open, &policy);
        assert_eq!(tick_outcomes(&report), 1);
        assert_eq!(report.below_confidence_floor, 1);
        assert_eq!(report.created.len(), 0);
        assert!(open.is_empty());
    }

    #[test]
    fn tick_drops_invalid_signals_without_creating() {
        let policy = TickPolicy::new("wd-test");
        let blank_subject = signal(ProposalKind::GraphDrift, "  ", &["aaa", "bbb"], 100);
        let no_evidence = Signal::new(ProposalKind::GraphDrift, "n:1", vec![], 100);
        let mut open: Vec<WatchProposal> = Vec::new();
        let report = tick(&[blank_subject, no_evidence], &mut open, &policy);
        assert_eq!(tick_outcomes(&report), 2);
        assert_eq!(report.invalid_signals, 2);
        assert_eq!(report.created.len(), 0);
        assert!(open.is_empty());
    }

    #[test]
    fn tick_second_new_signal_in_same_sweep_is_a_sighting() {
        let policy = TickPolicy::new("wd-test");
        let mut open: Vec<WatchProposal> = Vec::new();
        let first = signal(ProposalKind::GraphDrift, "n:1", &["aaa", "bbb"], 100);
        let second = signal(ProposalKind::GraphDrift, "n:1", &["aaa", "bbb"], 200);
        let report = tick(&[first, second], &mut open, &policy);
        assert_eq!(tick_outcomes(&report), 2);
        assert_eq!(report.created.len(), 1);
        assert_eq!(report.updated, vec![report.created[0].clone()]);
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].sightings, 2);
        assert_eq!(open[0].last_seen_at_ms, 200);
    }

    #[test]
    fn expire_stale_reports_stale_proposed_only() {
        // Cutoff is 10_000 - 1_000 = 9_000; a last sighting at 8_000 is older.
        let mut proposals = vec![
            proposal("p-stale", ProposalKind::GraphDrift, &["n:1"], "aaa", 8_000),
            proposal("p-fresh", ProposalKind::GraphDrift, &["n:2"], "aaa", 9_500),
        ];
        let ids = expire_stale(&mut proposals, 10_000, 1_000);
        assert_eq!(ids, vec!["p-stale".to_string()]);
        // The stale packet transitions Proposed -> Expired; the fresh one
        // stays proposed.
        assert_eq!(proposals[0].state, ProposalState::Expired);
        assert!(!proposals[0].is_open());
        assert!(!proposals[0].is_decided());
        assert_eq!(proposals[1].state, ProposalState::Proposed);
        assert!(proposals[1].is_open());
    }

    #[test]
    fn expire_stale_keeps_fresh_proposed() {
        // Judged on last_seen_at_ms, not first_seen_at_ms: an old first
        // sighting refreshed recently is fresh.
        let mut refreshed = proposal("p1", ProposalKind::SessionStuck, &["lease:1"], "aaa", 100);
        refreshed.last_seen_at_ms = 9_500;
        let mut proposals = vec![refreshed];
        let ids = expire_stale(&mut proposals, 10_000, 1_000);
        assert!(ids.is_empty());
        assert_eq!(proposals[0].state, ProposalState::Proposed);
        assert!(proposals[0].is_open());
    }

    #[test]
    fn expire_stale_leaves_decided_untouched() {
        let mut accepted = proposal("p-acc", ProposalKind::CostAnomaly, &["acct:a"], "aaa", 100);
        assert!(accepted.accept());
        let mut dismissed = proposal("p-dis", ProposalKind::CostAnomaly, &["acct:b"], "aaa", 100);
        assert!(dismissed.dismiss());
        let stale = proposal("p-open", ProposalKind::CostAnomaly, &["acct:c"], "aaa", 100);
        let mut proposals = vec![accepted, dismissed, stale];
        let ids = expire_stale(&mut proposals, 10_000, 1_000);
        assert_eq!(ids, vec!["p-open".to_string()]);
        // Decided packets are untouched; the stale open packet expires.
        assert_eq!(proposals[0].state, ProposalState::Accepted);
        assert_eq!(proposals[1].state, ProposalState::Dismissed);
        assert_eq!(proposals[2].state, ProposalState::Expired);
        assert!(!proposals[2].is_open());
    }

    #[test]
    fn expire_stale_keeps_boundary_exactly_max_age() {
        // Exactly max_age old: last_seen == now - max_age, not older, so kept.
        let mut proposals = vec![proposal(
            "p-edge",
            ProposalKind::ToolSunset,
            &["tool:x"],
            "aaa",
            9_000,
        )];
        let ids = expire_stale(&mut proposals, 10_000, 1_000);
        assert!(ids.is_empty());
        assert_eq!(proposals[0].state, ProposalState::Proposed);
        assert!(proposals[0].is_open());
    }

    #[test]
    fn expire_stale_returns_ids_in_input_order() {
        let mut decided = proposal("p-dec", ProposalKind::GraphWork, &["n:3"], "aaa", 100);
        assert!(decided.dismiss());
        let mut proposals = vec![
            proposal("p-fresh", ProposalKind::GraphWork, &["n:1"], "aaa", 9_500),
            proposal("p-stale-b", ProposalKind::GraphWork, &["n:2"], "aaa", 7_000),
            decided,
            proposal("p-edge", ProposalKind::GraphWork, &["n:4"], "aaa", 9_000),
            proposal("p-stale-a", ProposalKind::GraphWork, &["n:5"], "aaa", 8_000),
        ];
        let ids = expire_stale(&mut proposals, 10_000, 1_000);
        // Input order, not age or alphabetical order.
        assert_eq!(ids, vec!["p-stale-b".to_string(), "p-stale-a".to_string()]);
        // Only the reported packets transitioned; fresh, boundary and
        // decided packets keep their states.
        assert_eq!(proposals[0].state, ProposalState::Proposed);
        assert_eq!(proposals[1].state, ProposalState::Expired);
        assert_eq!(proposals[2].state, ProposalState::Dismissed);
        assert_eq!(proposals[3].state, ProposalState::Proposed);
        assert_eq!(proposals[4].state, ProposalState::Expired);
    }

    #[test]
    fn expired_packet_is_terminal_and_takes_no_decision() {
        let mut proposals = vec![proposal(
            "p1",
            ProposalKind::VaultRotate,
            &["decision:1"],
            "aaa",
            100,
        )];
        let ids = expire_stale(&mut proposals, 10_000, 1_000);
        assert_eq!(ids, vec!["p1".to_string()]);
        let packet = &mut proposals[0];
        assert_eq!(packet.state, ProposalState::Expired);
        assert_eq!(packet.state.as_str(), "expired");
        assert!(!packet.is_open());
        // Terminal like a decided packet, but no human decided it.
        assert!(!packet.is_decided());
        assert!(!ProposalState::Expired.is_decided());
        assert!(ProposalState::Accepted.is_decided());
        assert!(ProposalState::Dismissed.is_decided());
        assert!(!ProposalState::Proposed.is_decided());
        // No second decision, no sightings: expiry cannot be undone here.
        assert!(!packet.accept());
        assert!(!packet.dismiss());
        let candidate = proposal("p2", ProposalKind::VaultRotate, &["decision:1"], "aaa", 200);
        assert!(!packet.record_sighting(&candidate));
        assert_eq!(packet.state, ProposalState::Expired);
        assert_eq!(packet.sightings, 1);
    }

    #[test]
    fn expire_stale_leaves_decided_and_already_expired_untouched() {
        let mut accepted = proposal("p-acc", ProposalKind::CostAnomaly, &["acct:a"], "aaa", 100);
        assert!(accepted.accept());
        let mut dismissed = proposal("p-dis", ProposalKind::CostAnomaly, &["acct:b"], "aaa", 100);
        assert!(dismissed.dismiss());
        let mut already_expired =
            proposal("p-exp", ProposalKind::CostAnomaly, &["acct:c"], "aaa", 100);
        already_expired.state = ProposalState::Expired;
        let stale = proposal("p-open", ProposalKind::CostAnomaly, &["acct:d"], "aaa", 100);
        let mut proposals = vec![accepted, dismissed, already_expired, stale];
        let ids = expire_stale(&mut proposals, 10_000, 1_000);
        // Only the still-open stale packet is reported and transitioned.
        assert_eq!(ids, vec!["p-open".to_string()]);
        assert_eq!(proposals[0].state, ProposalState::Accepted);
        assert_eq!(proposals[1].state, ProposalState::Dismissed);
        assert_eq!(proposals[2].state, ProposalState::Expired);
        assert_eq!(proposals[3].state, ProposalState::Expired);
        // A repeat sweep re-reports nothing: expired is terminal.
        assert!(expire_stale(&mut proposals, 10_000, 1_000).is_empty());
    }

    #[test]
    fn tick_ignores_matching_expired_packet() {
        let policy = TickPolicy::new("wd-test");
        let mut open = vec![proposal(
            "p1",
            ProposalKind::SessionStuck,
            &["lease:9"],
            "aaa",
            100,
        )];
        assert_eq!(
            expire_stale(&mut open, 10_000, 1_000),
            vec!["p1".to_string()]
        );
        assert_eq!(open[0].state, ProposalState::Expired);
        // A fresher repeat sighting of the expired packet's identity.
        let incoming = signal(ProposalKind::SessionStuck, "lease:9", &["aaa"], 200);
        let report = tick(&[incoming], &mut open, &policy);
        assert_eq!(tick_outcomes(&report), 1);
        // Expired is terminal, so the match lands in decided_ignored:
        // no refresh, no new packet, no revival.
        assert_eq!(report.decided_ignored, 1);
        assert_eq!(report.created.len(), 0);
        assert_eq!(report.updated.len(), 0);
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].state, ProposalState::Expired);
        assert_eq!(open[0].sightings, 1);
        assert_eq!(open[0].last_seen_at_ms, 100);
    }

    #[test]
    fn futility_counts_are_unaffected_by_expired() {
        use ProposalState::{Accepted, Dismissed, Expired};
        // Streak leg: expired entries neither count as dismissals nor
        // break the trailing run, wherever they sit in the history.
        let base = [Accepted, Dismissed, Dismissed, Dismissed];
        let with_expired = [
            Expired, Accepted, Dismissed, Expired, Dismissed, Dismissed, Expired,
        ];
        assert_eq!(consecutive_dismissals(&base), 3);
        assert_eq!(consecutive_dismissals(&with_expired), 3);
        assert_eq!(
            futility_suggestion(&with_expired, &FutilityPolicy::default()),
            futility_suggestion(&base, &FutilityPolicy::default())
        );
        assert_eq!(
            futility_suggestion(&with_expired, &FutilityPolicy::default()),
            Some(FutilitySuggestion::ConsecutiveDismissals {
                count: 3,
                threshold: 3,
            })
        );
        // Precision leg: 8 dismissals + 2 accepts is 20% of 10 decided.
        // Expired entries must not enter the denominator (counting them
        // as decided would change both the percent and the decided count).
        let mut precision_with_expired = vec![Expired];
        precision_with_expired.extend([Dismissed; 8]);
        precision_with_expired.extend([Expired, Accepted, Expired, Accepted, Expired]);
        assert_eq!(consecutive_dismissals(&precision_with_expired), 0);
        assert_eq!(
            futility_suggestion(&precision_with_expired, &FutilityPolicy::default()),
            Some(FutilitySuggestion::PrecisionBelowFloor {
                percent: 20,
                floor_percent: 30,
                decided: 10,
                min_decisions: 10,
            })
        );
        // Expired-only history has no decided denominator at all.
        assert_eq!(
            futility_suggestion(&[Expired, Expired, Expired], &FutilityPolicy::default()),
            None
        );
    }

    #[test]
    fn tick_futility_snapshot_ignores_expired_packets() {
        let policy = TickPolicy::new("wd-test");
        let mut open = vec![
            proposal("c1", ProposalKind::CostAnomaly, &["acct:a"], "aaa", 100),
            proposal("c2", ProposalKind::CostAnomaly, &["acct:b"], "aaa", 200),
            proposal("c3", ProposalKind::CostAnomaly, &["acct:c"], "aaa", 300),
            proposal("c4", ProposalKind::CostAnomaly, &["acct:d"], "aaa", 400),
        ];
        for packet in open.iter_mut().take(3) {
            assert!(packet.dismiss());
        }
        // The trailing packet expires instead of being decided: it must
        // not enter the snapshot history or mask the dismissal streak.
        open[3].state = ProposalState::Expired;
        let report = tick(&[], &mut open, &policy);
        assert_eq!(
            report.futility_suggestions,
            vec![KindFutilitySuggestion {
                kind: ProposalKind::CostAnomaly,
                suggestion: FutilitySuggestion::ConsecutiveDismissals {
                    count: 3,
                    threshold: 3,
                },
            }]
        );
        assert_eq!(open[3].state, ProposalState::Expired);
    }

    #[test]
    fn render_tick_report_text_empty_report_exact() {
        let report = TickReport::default();
        assert_eq!(
            render_tick_report_text(&report),
            "created: none\n\
             updated: none\n\
             stale_ignored: 0\n\
             below_floor: 0\n\
             invalid: 0\n\
             decided_ignored: 0"
        );
    }

    #[test]
    fn render_tick_report_text_populated_exact_with_suggestions() {
        let report = TickReport {
            created: vec!["p1".to_string(), "p2".to_string()],
            updated: vec!["p1".to_string()],
            stale_ignored: 2,
            below_confidence_floor: 1,
            invalid_signals: 3,
            decided_ignored: 4,
            futility_suggestions: vec![
                KindFutilitySuggestion {
                    kind: ProposalKind::CostAnomaly,
                    suggestion: FutilitySuggestion::ConsecutiveDismissals {
                        count: 3,
                        threshold: 3,
                    },
                },
                KindFutilitySuggestion {
                    kind: ProposalKind::GraphDrift,
                    suggestion: FutilitySuggestion::PrecisionBelowFloor {
                        percent: 20,
                        floor_percent: 30,
                        decided: 10,
                        min_decisions: 10,
                    },
                },
            ],
        };
        assert_eq!(
            render_tick_report_text(&report),
            "created: p1,p2\n\
             updated: p1\n\
             stale_ignored: 2\n\
             below_floor: 1\n\
             invalid: 3\n\
             decided_ignored: 4\n\
             futility cost.anomaly: consecutive-dismissals count=3 threshold=3\n\
             futility graph.drift: precision-below-floor percent=20 \
             floor_percent=30 decided=10 min_decisions=10"
        );
    }

    #[test]
    fn proposals_by_kind_filters_each_kind_in_input_order() {
        let proposals = vec![
            proposal("p1", ProposalKind::GraphDrift, &["n:1"], "aaa", 100),
            proposal("p2", ProposalKind::VaultRotate, &["decision:1"], "aaa", 100),
            proposal("p3", ProposalKind::GraphDrift, &["n:2"], "bbb", 100),
            proposal("p4", ProposalKind::CostAnomaly, &["acct:1"], "aaa", 100),
            proposal("p5", ProposalKind::GraphDrift, &["n:3"], "ccc", 100),
        ];
        let ids = |kind| {
            proposals_by_kind(&proposals, kind)
                .into_iter()
                .map(|packet| packet.id.as_str())
                .collect::<Vec<_>>()
        };
        // Repeated kinds keep their relative input positions.
        assert_eq!(ids(ProposalKind::GraphDrift), vec!["p1", "p3", "p5"]);
        assert_eq!(ids(ProposalKind::VaultRotate), vec!["p2"]);
        assert_eq!(ids(ProposalKind::CostAnomaly), vec!["p4"]);
        // Kinds with no packet yield an empty view.
        assert!(ids(ProposalKind::GraphWork).is_empty());
        assert!(ids(ProposalKind::ToolSunset).is_empty());
        assert!(ids(ProposalKind::ToolFailure).is_empty());
        assert!(ids(ProposalKind::SessionStuck).is_empty());
        // The view borrows: the caller's list is unchanged.
        assert_eq!(proposals.len(), 5);
    }

    #[test]
    fn count_by_kind_uses_taxonomy_order_and_omits_zeros() {
        let proposals = vec![
            proposal("p1", ProposalKind::CostAnomaly, &["acct:1"], "aaa", 100),
            proposal("p2", ProposalKind::GraphDrift, &["n:1"], "aaa", 100),
            proposal("p3", ProposalKind::CostAnomaly, &["acct:2"], "bbb", 100),
            proposal("p4", ProposalKind::VaultRotate, &["decision:1"], "aaa", 100),
            proposal("p5", ProposalKind::GraphDrift, &["n:2"], "bbb", 100),
            proposal("p6", ProposalKind::GraphDrift, &["n:3"], "ccc", 100),
        ];
        // Order follows ProposalKind::ALL (VaultRotate, GraphDrift,
        // GraphWork, ToolSunset, ToolFailure, SessionStuck, CostAnomaly),
        // not input order; zero-count kinds are omitted entirely.
        assert_eq!(
            count_by_kind(&proposals),
            vec![
                (ProposalKind::VaultRotate, 1),
                (ProposalKind::GraphDrift, 3),
                (ProposalKind::CostAnomaly, 2),
            ]
        );
    }

    #[test]
    fn kind_views_on_empty_list_are_empty() {
        let proposals: Vec<WatchProposal> = Vec::new();
        for kind in ProposalKind::ALL {
            assert!(proposals_by_kind(&proposals, kind).is_empty());
        }
        assert!(count_by_kind(&proposals).is_empty());
    }

    #[test]
    fn age_bucket_boundaries_are_inclusive() {
        let now_ms = 10_000;
        let fresh_ms = 1_000;
        let stale_ms = 5_000;
        // age == fresh_ms is Fresh; one ms older is Aging.
        let at_fresh = proposal("p-fresh", ProposalKind::GraphDrift, &["n:1"], "aaa", 9_000);
        assert_eq!(
            age_bucket(&at_fresh, now_ms, fresh_ms, stale_ms),
            AgeBucket::Fresh
        );
        let past_fresh = proposal(
            "p-past-fresh",
            ProposalKind::GraphDrift,
            &["n:2"],
            "aaa",
            8_999,
        );
        assert_eq!(
            age_bucket(&past_fresh, now_ms, fresh_ms, stale_ms),
            AgeBucket::Aging
        );
        // age == stale_ms - 1 is Aging; age == stale_ms is Stale.
        let before_stale = proposal(
            "p-before-stale",
            ProposalKind::GraphDrift,
            &["n:3"],
            "aaa",
            5_001,
        );
        assert_eq!(
            age_bucket(&before_stale, now_ms, fresh_ms, stale_ms),
            AgeBucket::Aging
        );
        let at_stale = proposal("p-stale", ProposalKind::GraphDrift, &["n:4"], "aaa", 5_000);
        assert_eq!(
            age_bucket(&at_stale, now_ms, fresh_ms, stale_ms),
            AgeBucket::Stale
        );
    }

    #[test]
    fn age_bucket_saturates_subtraction() {
        // A last sighting in the future saturates age to 0, never negative.
        let future = proposal(
            "p-future",
            ProposalKind::ToolFailure,
            &["tool:x"],
            "aaa",
            10_500,
        );
        assert_eq!(age_bucket(&future, 10_000, 0, 1_000), AgeBucket::Fresh);
        // A subtraction that would underflow saturates to the bound, so an
        // effectively ancient packet is Stale rather than wrapping to Fresh.
        let mut extreme = proposal(
            "p-extreme",
            ProposalKind::ToolFailure,
            &["tool:y"],
            "aaa",
            0,
        );
        extreme.last_seen_at_ms = i64::MIN;
        assert_eq!(age_bucket(&extreme, i64::MAX, 0, 1_000), AgeBucket::Stale);
    }

    #[test]
    fn age_bucket_ignores_proposal_state() {
        let now_ms = 10_000;
        let fresh_ms = 1_000;
        let stale_ms = 5_000;
        let mut open = proposal(
            "p-open",
            ProposalKind::CostAnomaly,
            &["acct:1"],
            "aaa",
            5_000,
        );
        let mut accepted = proposal(
            "p-acc",
            ProposalKind::CostAnomaly,
            &["acct:2"],
            "aaa",
            5_000,
        );
        let mut dismissed = proposal(
            "p-dis",
            ProposalKind::CostAnomaly,
            &["acct:3"],
            "aaa",
            5_000,
        );
        let mut expired = proposal(
            "p-exp",
            ProposalKind::CostAnomaly,
            &["acct:4"],
            "aaa",
            5_000,
        );
        assert!(accepted.accept());
        assert!(dismissed.dismiss());
        expired.state = ProposalState::Expired;
        // Every state buckets identically on last_seen_at_ms alone.
        for packet in [&open, &accepted, &dismissed, &expired] {
            assert_eq!(
                age_bucket(packet, now_ms, fresh_ms, stale_ms),
                AgeBucket::Stale
            );
        }
        // Advancing the sighting moves every state to Fresh alike.
        for packet in [&mut open, &mut accepted, &mut dismissed, &mut expired] {
            packet.last_seen_at_ms = 9_500;
        }
        for packet in [&open, &accepted, &dismissed, &expired] {
            assert_eq!(
                age_bucket(packet, now_ms, fresh_ms, stale_ms),
                AgeBucket::Fresh
            );
        }
    }
}
