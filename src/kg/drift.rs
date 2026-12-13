//! Architecture drift alarms: the pure lifecycle core.
//!
//! This module is types and transitions only. Nothing here opens the
//! graph, reads a steering file, watches commits, or adds a CLI or MCP
//! spelling; detection and delivery are later slices. What this slice
//! fixes now is the shape every surface will share: one alarm per
//! divergence, carrying the evidence that raised it, moving through an
//! explicit lifecycle that a caller can advance but never forge around.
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
        let normalized = label
            .trim()
            .to_ascii_lowercase()
            .replace('-', "_")
            .replace(' ', "_");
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
    fn state_labels_are_stable() {
        assert_eq!(AlarmState::Open.label(), "open");
        assert_eq!(AlarmState::Acked.label(), "acked");
        assert_eq!(AlarmState::Suppressed.label(), "suppressed");
        assert_eq!(AlarmState::Resolved.label(), "resolved");
    }
}
