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
//! * **Lifecycle.** `Proposed -> Accepted | Dismissed`, one decision only.
//!   A decided proposal accrues no further sightings.
//! * **Futility.** A run of consecutive dismissals, or a decided-precision
//!   below the policy floor once enough decisions exist, yields a
//!   *suggestion* to suspend. The suggestion is a value; suspending anything
//!   is a decision for the caller and the human who owns the contract.
//!
//! This slice is `std`-only and is not wired into the crate yet, so it can be
//! exercised standalone (`rustc --test watchdog.rs`). The dedupe and evidence
//! hashes are deterministic content hashes for identity within this layer;
//! they are not audit seals.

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
/// the input the futility arithmetic counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProposalState {
    Proposed,
    Accepted,
    Dismissed,
}

impl ProposalState {
    pub fn as_str(self) -> &'static str {
        match self {
            ProposalState::Proposed => "proposed",
            ProposalState::Accepted => "accepted",
            ProposalState::Dismissed => "dismissed",
        }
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

impl WatchProposal {
    /// Build a proposed packet, computing its dedupe key. Subject references
    /// are canonicalised (sorted, deduplicated) so ordering cannot split
    /// identity.
    pub fn new(
        id: impl Into<String>,
        watchdog_id: impl Into<String>,
        kind: ProposalKind,
        subject_refs: Vec<String>,
        evidence: Vec<EvidenceRef>,
        confidence: ConfidenceRank,
        suggested_action: Option<String>,
        seen_at_ms: i64,
    ) -> Result<Self, ProposalError> {
        let id = id.into();
        let watchdog_id = watchdog_id.into();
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

    /// Whether this packet is still awaiting a decision.
    pub fn is_open(&self) -> bool {
        self.state == ProposalState::Proposed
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
pub fn consecutive_dismissals(history: &[ProposalState]) -> u32 {
    history
        .iter()
        .rev()
        .take_while(|state| **state == ProposalState::Dismissed)
        .count() as u32
}

/// Acceptance precision as a whole percent: `accepted * 100 / decided`,
/// where decided counts accepted plus dismissed. `None` when nothing has
/// been decided, so a denominator is never invented.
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
/// uses decided proposals only. Returns `None` while the evidence cannot
/// support a suggestion under `policy`.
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
        WatchProposal::new(
            id,
            "wd-test",
            kind,
            subjects.iter().map(|s| s.to_string()).collect(),
            vec![EvidenceRef::new(
                "vault",
                "decision:412",
                evidence_hash,
                observed_at_ms,
            )],
            ConfidenceRank::High,
            None,
            observed_at_ms,
        )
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
        let no_subjects = WatchProposal::new(
            "p1",
            "wd",
            ProposalKind::GraphDrift,
            vec![],
            vec![EvidenceRef::new("graph", "n:1", "h", 1)],
            ConfidenceRank::Low,
            None,
            1,
        );
        assert_eq!(no_subjects, Err(ProposalError::NoSubjects));

        let no_evidence = WatchProposal::new(
            "p1",
            "wd",
            ProposalKind::GraphDrift,
            vec!["n:1".to_string()],
            vec![],
            ConfidenceRank::Low,
            None,
            1,
        );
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
}
