//! Predictive context prefetch: the pure capsule and planning core
//! (F81 slices 1-2).
//!
//! A prefetch capsule is a derived, expiring, generation-stamped bundle of
//! *predicted* context pieces for the next prompt: pointers to symbols,
//! tests, decisions and facts, each with a predicted-use probability and a
//! support count behind it. Prediction proposes; the next prompt disposes.
//! Slice 1 defines the core types and the two gates every capsule must
//! pass. Slice 2 adds the pure planner ([`plan_prefetch`]): from observed
//! turn signals it computes per-kind use rates and selects the pieces a
//! capsule would carry. There is no store and no verb wired to either
//! slice yet.
//!
//! Three rules shape the core:
//!
//! * **Expired evidence is never served.** A piece whose verification state
//!   is [`VerificationState::ExpiredEvidence`] is dropped by the expiry gate
//!   ([`PrefetchCapsule::serveable_pieces`]) no matter how fresh the capsule
//!   itself is, and a capsule past its `expires_at` serves nothing at all.
//!   Pieces merely `stale-due` or `needs_review` pass through with that
//!   state still attached; the gate flags, it never upgrades.
//! * **Reconciliation is arithmetic, not narrative.** The counts a session
//!   closes with — predicted, used, wasted, missed — must describe one
//!   capsule before they may be reported ([`CapsuleReport::reconcile`]):
//!   `used + wasted` cannot exceed `predicted`, and rates with a zero
//!   denominator are `None`, never a fabricated zero.
//! * **Shadow plans are computed, never served.** In shadow mode the
//!   planner still selects pieces exactly as it would live, but the plan
//!   is not serveable, serves nothing, and cannot materialise into a
//!   capsule: observation without exposure.
//!
//! The core reads no clock and performs no I/O: callers pass `now` (seconds
//! since the Unix epoch) to the gate, so freshness is decided by the caller
//! and stays unit-testable.

use std::error::Error;
use std::fmt;

/// The generations a capsule was compiled against.
///
/// A capsule is a view of the graph and vault *as of* a moment; when any of
/// these moves, the capsule's predictions describe a state that no longer
/// exists and must be revalidated before use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationStamp {
    /// Graph generation at compile time.
    pub graph_generation: u64,
    /// Git HEAD at compile time.
    pub git_head: String,
    /// Vault as-of time (seconds since the Unix epoch) at compile time.
    pub vault_as_of: i64,
}

/// What kind of context a predicted piece points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PieceKind {
    /// A slice of a symbol's definition.
    SymbolSlice,
    /// One graph neighbour row (caller, callee, reference, import).
    BlastRow,
    /// A test that exercises the predicted area.
    TestRef,
    /// A recorded decision citing the predicted area.
    Decision,
    /// A vault fact.
    Fact,
    /// A documentation reference.
    DocRef,
    /// A rule block from the accepted static floor.
    RuleBlock,
}

/// How a piece's underlying evidence stands at compile time.
///
/// The gate treats these asymmetrically on purpose: `ExpiredEvidence` is
/// dropped outright, while `StaleDue` and `NeedsReview` may still be
/// served — flagged with their state, exactly as a reader would see them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationState {
    /// Evidence re-read and still supporting the piece.
    Verified,
    /// Verification is due soon; serve only flagged.
    StaleDue,
    /// A reviewer must still check the evidence; serve only flagged.
    NeedsReview,
    /// The evidence anchor no longer supports the piece. Never served.
    ExpiredEvidence,
}

/// Where a piece's predicted-use probability came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grade {
    /// Learned from this repository's own transition history.
    Learned,
    /// No usable history yet: the probability is a deterministic prior.
    PriorOnly,
    /// Borrowed from another repository's history.
    Borrowed,
}

/// Why a [`PredictedPiece`] could not be constructed.
#[derive(Debug, Clone, PartialEq)]
pub enum PieceError {
    /// The piece reference was empty.
    EmptyRef,
    /// The predicted-use probability was outside `0.0..=1.0` (or not finite-visible).
    ProbabilityOutOfRange(f64),
}

impl fmt::Display for PieceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PieceError::EmptyRef => write!(f, "piece reference is empty"),
            PieceError::ProbabilityOutOfRange(p) => {
                write!(f, "predicted-use probability {p} is outside 0.0..=1.0")
            }
        }
    }
}

impl Error for PieceError {}

/// One predicted context piece: a pointer, never a copy of the truth.
///
/// `piece_ref` identifies the target (for example a symbol qualified name,
/// a vault id, or a test path); the underlying content is read from its
/// source store when the piece is actually used.
#[derive(Debug, Clone, PartialEq)]
pub struct PredictedPiece {
    /// Pointer to the predicted piece in its source store.
    pub piece_ref: String,
    /// What kind of context the pointer names.
    pub kind: PieceKind,
    /// Predicted probability that the next prompt uses this piece.
    pub p_use: f64,
    /// How many observed transitions support `p_use`.
    pub support_n: u64,
    /// Whether `p_use` was learned, borrowed, or is only a prior.
    pub grade: Grade,
    /// Verification state of the underlying evidence at compile time.
    pub verification: VerificationState,
}

impl PredictedPiece {
    /// Build a piece, refusing an empty reference or a probability that is
    /// not a number in `0.0..=1.0` (NaN fails the range check).
    pub fn new(
        piece_ref: String,
        kind: PieceKind,
        p_use: f64,
        support_n: u64,
        grade: Grade,
        verification: VerificationState,
    ) -> Result<Self, PieceError> {
        if piece_ref.trim().is_empty() {
            return Err(PieceError::EmptyRef);
        }
        if !(0.0..=1.0).contains(&p_use) {
            return Err(PieceError::ProbabilityOutOfRange(p_use));
        }
        Ok(Self {
            piece_ref,
            kind,
            p_use,
            support_n,
            grade,
            verification,
        })
    }

    /// Whether this piece's evidence has expired. Such a piece must never
    /// be served, however fresh its capsule is.
    pub fn is_expired_evidence(&self) -> bool {
        self.verification == VerificationState::ExpiredEvidence
    }
}

/// Why a [`PrefetchCapsule`] could not be constructed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapsuleError {
    /// The capsule id was empty.
    EmptyId,
    /// `expires_at` was not after `created_at`: a capsule that is already
    /// expired at birth can never serve a piece.
    InvalidWindow { created_at: i64, expires_at: i64 },
    /// The plan was not serveable (shadow mode), so it must not materialise
    /// as a capsule that could be served.
    NotServeable,
}

impl fmt::Display for CapsuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CapsuleError::EmptyId => write!(f, "capsule id is empty"),
            CapsuleError::InvalidWindow {
                created_at,
                expires_at,
            } => write!(
                f,
                "capsule expiry {expires_at} is not after creation {created_at}"
            ),
            CapsuleError::NotServeable => write!(
                f,
                "plan is not serveable and cannot be materialised as a capsule"
            ),
        }
    }
}

impl Error for CapsuleError {}

/// A compiled set of predictions for the next prompt, held until
/// `expires_at` or until its generation stamp stops matching.
#[derive(Debug, Clone, PartialEq)]
pub struct PrefetchCapsule {
    /// Stable id naming this capsule in receipts.
    pub capsule_id: String,
    /// Compile time (seconds since the Unix epoch).
    pub created_at: i64,
    /// The capsule serves nothing at or after this time.
    pub expires_at: i64,
    /// The generations this capsule was compiled against.
    pub stamp: GenerationStamp,
    /// The predicted pieces, pointers only.
    pub pieces: Vec<PredictedPiece>,
}

impl PrefetchCapsule {
    /// Build a capsule, refusing an empty id or a non-positive lifetime.
    pub fn new(
        capsule_id: String,
        created_at: i64,
        expires_at: i64,
        stamp: GenerationStamp,
        pieces: Vec<PredictedPiece>,
    ) -> Result<Self, CapsuleError> {
        if capsule_id.trim().is_empty() {
            return Err(CapsuleError::EmptyId);
        }
        if expires_at <= created_at {
            return Err(CapsuleError::InvalidWindow {
                created_at,
                expires_at,
            });
        }
        Ok(Self {
            capsule_id,
            created_at,
            expires_at,
            stamp,
            pieces,
        })
    }

    /// How many pieces this capsule predicted (the `predicted` count a
    /// reconciliation must account for).
    pub fn predicted(&self) -> u64 {
        self.pieces.len() as u64
    }

    /// Whether the capsule has expired at `now`. The boundary is expired:
    /// at `now == expires_at` the capsule already serves nothing.
    pub fn is_expired(&self, now: i64) -> bool {
        now >= self.expires_at
    }

    /// Whether the current generations are the ones this capsule was
    /// compiled against. A mismatch means the pieces describe a state the
    /// graph or vault has moved past.
    pub fn stamp_matches(&self, current: &GenerationStamp) -> bool {
        &self.stamp == current
    }

    /// How many pieces carry expired evidence. Counted so the drop is
    /// visible in a receipt, never silent.
    pub fn expired_evidence_count(&self) -> u64 {
        self.pieces
            .iter()
            .filter(|p| p.is_expired_evidence())
            .count() as u64
    }

    /// The expiry gate: the pieces that may be served at `now`.
    ///
    /// An expired capsule serves nothing. Within a fresh capsule, pieces
    /// with expired evidence are dropped; every other piece passes through
    /// with its verification state still attached (`StaleDue` and
    /// `NeedsReview` pieces stay flagged for the reader).
    pub fn serveable_pieces(&self, now: i64) -> Vec<&PredictedPiece> {
        if self.is_expired(now) {
            return Vec::new();
        }
        self.pieces
            .iter()
            .filter(|p| !p.is_expired_evidence())
            .collect()
    }

    /// Reconcile this capsule's predictions against what a session
    /// actually did. `predicted` is [`PrefetchCapsule::predicted`]; see
    /// [`CapsuleReport::reconcile`] for the accounting rules.
    pub fn reconcile(
        &self,
        used: u64,
        wasted: u64,
        missed: u64,
    ) -> Result<CapsuleReport, ReconcileError> {
        CapsuleReport::reconcile(self.predicted(), used, wasted, missed)
    }
}

/// Why a set of outcome counts cannot describe one capsule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconcileError {
    /// `used + wasted` exceeds `predicted`: more pieces were disposed of
    /// than the capsule ever offered.
    OverDisposed {
        predicted: u64,
        used: u64,
        wasted: u64,
    },
}

impl fmt::Display for ReconcileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReconcileError::OverDisposed {
                predicted,
                used,
                wasted,
            } => write!(
                f,
                "used ({used}) + wasted ({wasted}) exceeds predicted ({predicted})"
            ),
        }
    }
}

impl Error for ReconcileError {}

/// The settled account of one capsule: what was predicted, what the next
/// prompt used, what it wasted, and what it had to fetch reactively
/// instead (`missed` pieces were needed but never predicted).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CapsuleReport {
    /// Pieces the capsule offered.
    pub predicted: u64,
    /// Offered pieces the next prompt actually used.
    pub used: u64,
    /// Offered pieces that were served room but never used.
    pub wasted: u64,
    /// Needed pieces that were not in the capsule at all.
    pub missed: u64,
    /// Offered pieces neither used nor wasted (skipped or undecided).
    /// `predicted == used + wasted + unaccounted` always holds.
    pub unaccounted: u64,
    /// `used / predicted`; `None` when nothing was predicted.
    pub precision: Option<f64>,
    /// `wasted / predicted`; `None` when nothing was predicted.
    pub waste_rate: Option<f64>,
    /// `used / (used + missed)`; `None` when neither was used nor missed.
    pub coverage: Option<f64>,
}

impl CapsuleReport {
    /// Reconcile the four outcome counts into a report.
    ///
    /// `used` and `wasted` dispose of *predicted* pieces, so their sum may
    /// not exceed `predicted`; `missed` counts pieces outside the capsule
    /// and is unconstrained by it. Rates over a zero denominator are
    /// reported as `None` rather than as a plausible-looking zero.
    pub fn reconcile(
        predicted: u64,
        used: u64,
        wasted: u64,
        missed: u64,
    ) -> Result<Self, ReconcileError> {
        let disposed = used.saturating_add(wasted);
        if disposed > predicted {
            return Err(ReconcileError::OverDisposed {
                predicted,
                used,
                wasted,
            });
        }
        let rate = |num: u64, den: u64| -> Option<f64> {
            if den == 0 {
                None
            } else {
                Some(num as f64 / den as f64)
            }
        };
        Ok(Self {
            predicted,
            used,
            wasted,
            missed,
            unaccounted: predicted - disposed,
            precision: rate(used, predicted),
            waste_rate: rate(wasted, predicted),
            coverage: rate(used, used + missed),
        })
    }
}

/// One observed turn outcome fed to the planner.
///
/// A turn signal records that a piece of a given [`PieceKind`] was used (or
/// offered and not used) at `at_ms`. Signals mirror [`PredictedPiece`]
/// references: `piece_ref` and `kind` name the same target a predicted
/// piece would point at. The planner in this slice uses only the kind and
/// the `used` flag; `at_ms` is carried so a later slice can weight recent
/// turns without changing this input's shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnSignal {
    /// Pointer to the piece observed this turn, as in [`PredictedPiece`].
    pub piece_ref: String,
    /// What kind of context the pointer names.
    pub kind: PieceKind,
    /// Whether the piece was actually used this turn.
    pub used: bool,
    /// Turn time, milliseconds since the Unix epoch.
    pub at_ms: i64,
}

impl TurnSignal {
    /// Build a signal, refusing an empty piece reference.
    pub fn new(
        piece_ref: String,
        kind: PieceKind,
        used: bool,
        at_ms: i64,
    ) -> Result<Self, PieceError> {
        if piece_ref.trim().is_empty() {
            return Err(PieceError::EmptyRef);
        }
        Ok(Self {
            piece_ref,
            kind,
            used,
            at_ms,
        })
    }
}

/// Why a [`PrefetchPolicy`] could not be constructed.
#[derive(Debug, Clone, PartialEq)]
pub enum PolicyError {
    /// The selection threshold was outside `0.0..=1.0` (or not a number).
    ThresholdOutOfRange(f64),
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PolicyError::ThresholdOutOfRange(t) => {
                write!(f, "selection threshold {t} is outside 0.0..=1.0")
            }
        }
    }
}

impl Error for PolicyError {}

/// How the planner turns history into a plan.
#[derive(Debug, Clone, PartialEq)]
pub struct PrefetchPolicy {
    /// A kind's use rate must be strictly above this to select its pieces.
    /// A rate exactly equal to the threshold is not selected.
    pub threshold: f64,
    /// Shadow mode: compute the plan for observation only; the plan is
    /// never serveable while this is set.
    pub shadow: bool,
    /// Generation stamp passed through to the plan (and any capsule
    /// materialised from it) unchanged.
    pub stamp: GenerationStamp,
}

impl PrefetchPolicy {
    /// Build a policy, refusing a threshold outside `0.0..=1.0` (NaN fails
    /// the range check).
    pub fn new(threshold: f64, shadow: bool, stamp: GenerationStamp) -> Result<Self, PolicyError> {
        if !(0.0..=1.0).contains(&threshold) {
            return Err(PolicyError::ThresholdOutOfRange(threshold));
        }
        Ok(Self {
            threshold,
            shadow,
            stamp,
        })
    }
}

/// The observed use rate for one [`PieceKind`]: `used / support_n` over
/// the signals of that kind.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KindUseRate {
    /// The kind this rate describes.
    pub kind: PieceKind,
    /// Fraction of this kind's signals that were used, in `0.0..=1.0`.
    pub use_rate: f64,
    /// Signals of this kind behind the rate (used and unused).
    pub support_n: u64,
}

/// The planner's output for one planning pass: the selected capsule
/// pieces, the per-kind rates behind them, and the serving gate for this
/// pass.
#[derive(Debug, Clone, PartialEq)]
pub struct PrefetchPlan {
    /// Selected pieces, pointers only, in first-seen history order.
    pub pieces: Vec<PredictedPiece>,
    /// Per-kind use rates for every kind present in the history, in
    /// [`PieceKind`] declaration order — including kinds below the
    /// threshold, which contribute no pieces.
    pub kind_rates: Vec<KindUseRate>,
    /// The policy's generation stamp, passed through unchanged.
    pub stamp: GenerationStamp,
    /// The threshold the selection was made against, echoed for receipts.
    pub threshold: f64,
    /// Shadow mode this plan was computed under.
    pub shadow: bool,
    /// Whether this plan may be served at all: the negation of `shadow` at
    /// plan time. [`PrefetchPlan::serveable_pieces`] also rechecks
    /// `shadow`, so an inconsistently hand-built plan fails closed.
    pub serveable: bool,
}

impl PrefetchPlan {
    /// Whether this plan may be served. A shadow plan never may.
    pub fn is_serveable(&self) -> bool {
        self.serveable && !self.shadow
    }

    /// The pieces that may be served from this plan.
    ///
    /// Empty for a shadow (or otherwise not serveable) plan, however many
    /// pieces were computed. Within a serveable plan, pieces carrying
    /// expired evidence are dropped, as in
    /// [`PrefetchCapsule::serveable_pieces`]; time expiry is applied when
    /// the plan materialises into a capsule.
    pub fn serveable_pieces(&self) -> Vec<&PredictedPiece> {
        if !self.is_serveable() {
            return Vec::new();
        }
        self.pieces
            .iter()
            .filter(|p| !p.is_expired_evidence())
            .collect()
    }

    /// Materialise this plan as a capsule carrying its stamp and pieces.
    ///
    /// A shadow plan refuses with [`CapsuleError::NotServeable`]: its
    /// pieces were computed for observation only and must not become a
    /// capsule that could be served.
    pub fn into_capsule(
        self,
        capsule_id: String,
        created_at: i64,
        expires_at: i64,
    ) -> Result<PrefetchCapsule, CapsuleError> {
        if !self.is_serveable() {
            return Err(CapsuleError::NotServeable);
        }
        PrefetchCapsule::new(capsule_id, created_at, expires_at, self.stamp, self.pieces)
    }
}

/// Every [`PieceKind`], in declaration order. Rate tallies and receipts
/// follow this order so output does not depend on history ordering.
const KIND_ORDER: [PieceKind; 7] = [
    PieceKind::SymbolSlice,
    PieceKind::BlastRow,
    PieceKind::TestRef,
    PieceKind::Decision,
    PieceKind::Fact,
    PieceKind::DocRef,
    PieceKind::RuleBlock,
];

fn kind_index(kind: PieceKind) -> usize {
    match kind {
        PieceKind::SymbolSlice => 0,
        PieceKind::BlastRow => 1,
        PieceKind::TestRef => 2,
        PieceKind::Decision => 3,
        PieceKind::Fact => 4,
        PieceKind::DocRef => 5,
        PieceKind::RuleBlock => 6,
    }
}

/// Plan the next prefetch from observed turn history. Pure: no clock, no
/// I/O, no mutation of the inputs.
///
/// Rates are per kind, not per piece (the slice 2 baseline): for each
/// [`PieceKind`], `use_rate` is `used / support_n` over the signals of
/// that kind. Every distinct `(piece_ref, kind)` seen for a kind whose
/// rate is strictly above `policy.threshold` is emitted once, in
/// first-seen order, with `p_use` set to that kind's rate and `support_n`
/// set to the kind's signal count — the evidence behind the rate.
/// Emitted pieces are [`Grade::Learned`] and
/// [`VerificationState::NeedsReview`]: the planner has observed use, but
/// has not rechecked the pieces' evidence, so it claims no verification.
///
/// Signals with an empty `piece_ref` are skipped entirely: they cannot
/// name a piece, so they feed neither the rates nor the output. `at_ms`
/// does not weight the rates in this slice. The policy's generation stamp
/// passes through to the plan unchanged.
///
/// In shadow mode the selection is still computed in full (for observation
/// and receipts) but the plan is never serveable.
pub fn plan_prefetch(history: &[TurnSignal], policy: &PrefetchPolicy) -> PrefetchPlan {
    let mut totals = [0u64; 7];
    let mut used_counts = [0u64; 7];
    let mut distinct: Vec<(&str, PieceKind)> = Vec::new();
    for signal in history {
        if signal.piece_ref.trim().is_empty() {
            continue;
        }
        let idx = kind_index(signal.kind);
        totals[idx] += 1;
        if signal.used {
            used_counts[idx] += 1;
        }
        let key = (signal.piece_ref.as_str(), signal.kind);
        if !distinct.contains(&key) {
            distinct.push(key);
        }
    }

    let mut rates = [0.0f64; 7];
    let mut kind_rates = Vec::new();
    for (idx, kind) in KIND_ORDER.iter().enumerate() {
        if totals[idx] > 0 {
            let use_rate = used_counts[idx] as f64 / totals[idx] as f64;
            rates[idx] = use_rate;
            kind_rates.push(KindUseRate {
                kind: *kind,
                use_rate,
                support_n: totals[idx],
            });
        }
    }

    let mut pieces = Vec::new();
    for (piece_ref, kind) in distinct {
        let idx = kind_index(kind);
        if rates[idx] > policy.threshold {
            // The rate is a ratio of counts and the reference was checked
            // above, so construction cannot fail here; skip defensively
            // rather than panic if that ever stops holding.
            if let Ok(piece) = PredictedPiece::new(
                piece_ref.to_string(),
                kind,
                rates[idx],
                totals[idx],
                Grade::Learned,
                VerificationState::NeedsReview,
            ) {
                pieces.push(piece);
            }
        }
    }

    PrefetchPlan {
        pieces,
        kind_rates,
        stamp: policy.stamp.clone(),
        threshold: policy.threshold,
        shadow: policy.shadow,
        serveable: !policy.shadow,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp() -> GenerationStamp {
        GenerationStamp {
            graph_generation: 812,
            git_head: "a1b2c3d".to_string(),
            vault_as_of: 1_700_000_000,
        }
    }

    fn piece(piece_ref: &str, verification: VerificationState) -> PredictedPiece {
        PredictedPiece::new(
            piece_ref.to_string(),
            PieceKind::SymbolSlice,
            0.7,
            12,
            Grade::Learned,
            verification,
        )
        .expect("test piece is valid")
    }

    fn capsule(pieces: Vec<PredictedPiece>) -> PrefetchCapsule {
        PrefetchCapsule::new(
            "c-test".to_string(),
            1_700_000_000,
            1_700_000_600,
            stamp(),
            pieces,
        )
        .expect("test capsule is valid")
    }

    fn signal(piece_ref: &str, kind: PieceKind, used: bool, at_ms: i64) -> TurnSignal {
        TurnSignal::new(piece_ref.to_string(), kind, used, at_ms).expect("test signal is valid")
    }

    fn plan_policy(threshold: f64, shadow: bool) -> PrefetchPolicy {
        PrefetchPolicy::new(threshold, shadow, stamp()).expect("test policy is valid")
    }

    /// SymbolSlice: 3 used of 4 (0.75). TestRef: 1 of 2 (0.5).
    /// Fact: 1 of 4 (0.25). Against a 0.5 threshold only symbols select.
    fn planning_history() -> Vec<TurnSignal> {
        vec![
            signal("sym-a", PieceKind::SymbolSlice, true, 30),
            signal("fact-1", PieceKind::Fact, true, 10),
            signal("sym-a", PieceKind::SymbolSlice, true, 20),
            signal("test-1", PieceKind::TestRef, true, 40),
            signal("sym-b", PieceKind::SymbolSlice, false, 50),
            signal("fact-2", PieceKind::Fact, false, 60),
            signal("fact-3", PieceKind::Fact, false, 70),
            signal("fact-4", PieceKind::Fact, false, 80),
            signal("test-2", PieceKind::TestRef, false, 90),
            signal("sym-a", PieceKind::SymbolSlice, true, 15),
        ]
    }

    #[test]
    fn fresh_capsule_serves_its_pieces_until_expiry() {
        let c = capsule(vec![piece("a", VerificationState::Verified)]);
        assert_eq!(c.serveable_pieces(1_700_000_000).len(), 1);
        assert_eq!(c.serveable_pieces(1_700_000_599).len(), 1);
        assert!(!c.is_expired(1_700_000_599));
    }

    #[test]
    fn expired_capsule_serves_nothing_at_or_after_its_boundary() {
        let c = capsule(vec![piece("a", VerificationState::Verified)]);
        assert!(c.is_expired(1_700_000_600));
        assert!(c.serveable_pieces(1_700_000_600).is_empty());
        assert!(c.serveable_pieces(1_700_000_601).is_empty());
    }

    #[test]
    fn expired_evidence_is_never_served_even_in_a_fresh_capsule() {
        let c = capsule(vec![
            piece("good", VerificationState::Verified),
            piece("dead", VerificationState::ExpiredEvidence),
        ]);
        let served = c.serveable_pieces(1_700_000_100);
        assert_eq!(served.len(), 1);
        assert_eq!(served[0].piece_ref, "good");
        assert_eq!(c.expired_evidence_count(), 1);
    }

    #[test]
    fn stale_due_and_needs_review_pass_the_gate_still_flagged() {
        let c = capsule(vec![
            piece("due", VerificationState::StaleDue),
            piece("check", VerificationState::NeedsReview),
        ]);
        let served = c.serveable_pieces(1_700_000_100);
        assert_eq!(served.len(), 2);
        assert_eq!(served[0].verification, VerificationState::StaleDue);
        assert_eq!(served[1].verification, VerificationState::NeedsReview);
        assert_eq!(c.expired_evidence_count(), 0);
    }

    #[test]
    fn piece_rejects_empty_ref_and_out_of_range_probability() {
        assert_eq!(
            PredictedPiece::new(
                "  ".to_string(),
                PieceKind::Fact,
                0.5,
                0,
                Grade::PriorOnly,
                VerificationState::Verified,
            ),
            Err(PieceError::EmptyRef)
        );
        for p_use in [-0.1, 1.1, f64::NAN] {
            let err = PredictedPiece::new(
                "x".to_string(),
                PieceKind::Fact,
                p_use,
                0,
                Grade::PriorOnly,
                VerificationState::Verified,
            )
            .expect_err("out-of-range probability must be refused");
            assert!(
                matches!(err, PieceError::ProbabilityOutOfRange(_)),
                "{p_use}: {err:?}"
            );
        }
        for p_use in [0.0, 1.0] {
            assert!(
                PredictedPiece::new(
                    "x".to_string(),
                    PieceKind::Fact,
                    p_use,
                    0,
                    Grade::PriorOnly,
                    VerificationState::Verified,
                )
                .is_ok()
            );
        }
    }

    #[test]
    fn capsule_rejects_empty_id_and_non_positive_lifetime() {
        assert_eq!(
            PrefetchCapsule::new(" ".to_string(), 10, 20, stamp(), vec![]),
            Err(CapsuleError::EmptyId)
        );
        assert_eq!(
            PrefetchCapsule::new("c".to_string(), 20, 20, stamp(), vec![]),
            Err(CapsuleError::InvalidWindow {
                created_at: 20,
                expires_at: 20
            })
        );
        assert!(PrefetchCapsule::new("c".to_string(), 20, 19, stamp(), vec![]).is_err());
    }

    #[test]
    fn stamp_matches_only_the_generation_it_was_compiled_against() {
        let c = capsule(vec![]);
        assert!(c.stamp_matches(&stamp()));
        let moved = GenerationStamp {
            graph_generation: 813,
            ..stamp()
        };
        assert!(!c.stamp_matches(&moved));
    }

    #[test]
    fn reconcile_accounts_for_every_predicted_piece() {
        let report = CapsuleReport::reconcile(14, 11, 3, 2).expect("counts describe one capsule");
        assert_eq!(report.predicted, 14);
        assert_eq!(report.unaccounted, 0);
        let precision = report.precision.expect("denominator is non-zero");
        assert!((precision - 11.0 / 14.0).abs() < f64::EPSILON);
        let waste = report.waste_rate.expect("denominator is non-zero");
        assert!((waste - 3.0 / 14.0).abs() < f64::EPSILON);
        let coverage = report.coverage.expect("denominator is non-zero");
        assert!((coverage - 11.0 / 13.0).abs() < f64::EPSILON);
    }

    #[test]
    fn reconcile_leaves_skipped_pieces_visible_as_unaccounted() {
        let report = CapsuleReport::reconcile(10, 4, 1, 0).expect("counts fit");
        assert_eq!(report.unaccounted, 5);
        assert_eq!(report.coverage, Some(1.0));
    }

    #[test]
    fn reconcile_refuses_disposing_of_more_than_was_predicted() {
        assert_eq!(
            CapsuleReport::reconcile(5, 4, 2, 0),
            Err(ReconcileError::OverDisposed {
                predicted: 5,
                used: 4,
                wasted: 2
            })
        );
        assert!(CapsuleReport::reconcile(5, 6, 0, 0).is_err());
    }

    #[test]
    fn zero_denominators_report_none_not_fabricated_zeroes() {
        let empty = CapsuleReport::reconcile(0, 0, 0, 0).expect("empty capsule fits");
        assert_eq!(empty.precision, None);
        assert_eq!(empty.waste_rate, None);
        assert_eq!(empty.coverage, None);
        assert_eq!(empty.unaccounted, 0);

        let unused = CapsuleReport::reconcile(5, 0, 5, 0).expect("counts fit");
        assert_eq!(unused.precision, Some(0.0));
        assert_eq!(unused.coverage, None);
    }

    #[test]
    fn capsule_reconcile_uses_its_own_piece_count_as_predicted() {
        let c = capsule(vec![
            piece("a", VerificationState::Verified),
            piece("b", VerificationState::Verified),
            piece("c", VerificationState::ExpiredEvidence),
        ]);
        let report = c.reconcile(2, 1, 1).expect("counts fit the capsule");
        assert_eq!(report.predicted, 3);
        assert_eq!(report.unaccounted, 0);
    }

    #[test]
    fn planner_selects_kinds_strictly_above_threshold() {
        let plan = plan_prefetch(&planning_history(), &plan_policy(0.5, false));
        // Rates are reported for every kind present, in declaration order,
        // including kinds that contribute no pieces.
        assert_eq!(
            plan.kind_rates,
            vec![
                KindUseRate {
                    kind: PieceKind::SymbolSlice,
                    use_rate: 0.75,
                    support_n: 4,
                },
                KindUseRate {
                    kind: PieceKind::TestRef,
                    use_rate: 0.5,
                    support_n: 2,
                },
                KindUseRate {
                    kind: PieceKind::Fact,
                    use_rate: 0.25,
                    support_n: 4,
                },
            ]
        );
        // Only SymbolSlice is strictly above 0.5: TestRef sits exactly on
        // the threshold and Fact below it, so neither selects. Every
        // distinct symbol reference is emitted once (sym-a has three
        // signals), in first-seen order, carrying the kind rate.
        let refs: Vec<&str> = plan
            .pieces
            .iter()
            .map(|piece| piece.piece_ref.as_str())
            .collect();
        assert_eq!(refs, vec!["sym-a", "sym-b"]);
        for piece in &plan.pieces {
            assert_eq!(piece.kind, PieceKind::SymbolSlice);
            assert_eq!(piece.p_use, 0.75);
            assert_eq!(piece.support_n, 4);
            assert_eq!(piece.grade, Grade::Learned);
            assert_eq!(piece.verification, VerificationState::NeedsReview);
        }
        assert_eq!(plan.stamp, stamp());
        assert_eq!(plan.threshold, 0.5);
        assert!(!plan.shadow);
        assert!(plan.serveable);
        assert!(plan.is_serveable());
        assert_eq!(plan.serveable_pieces().len(), 2);
    }

    #[test]
    fn shadow_plan_computes_pieces_but_is_never_serveable() {
        let plan = plan_prefetch(&planning_history(), &plan_policy(0.5, true));
        // The selection is computed in full for observation...
        assert_eq!(plan.pieces.len(), 2);
        assert_eq!(plan.kind_rates.len(), 3);
        // ...but nothing about it may be served, now or as a capsule.
        assert!(plan.shadow);
        assert!(!plan.serveable);
        assert!(!plan.is_serveable());
        assert!(plan.serveable_pieces().is_empty());
        assert_eq!(
            plan.into_capsule("c-shadow".to_string(), 1_700_000_000, 1_700_000_600),
            Err(CapsuleError::NotServeable)
        );
    }

    #[test]
    fn empty_history_yields_an_empty_plan() {
        let plan = plan_prefetch(&[], &plan_policy(0.5, false));
        assert!(plan.pieces.is_empty());
        assert!(plan.kind_rates.is_empty());
        assert!(plan.serveable_pieces().is_empty());
        assert_eq!(plan.stamp, stamp());
        assert_eq!(plan.threshold, 0.5);
    }

    #[test]
    fn plan_materialises_into_a_capsule_carrying_its_stamp() {
        let plan = plan_prefetch(&planning_history(), &plan_policy(0.5, false));
        let capsule = plan
            .into_capsule("c-planned".to_string(), 1_700_000_000, 1_700_000_600)
            .expect("a non-shadow plan materialises");
        assert_eq!(capsule.stamp, stamp());
        assert_eq!(capsule.pieces.len(), 2);
        // NeedsReview pieces pass the capsule gate flagged, as in slice 1.
        assert_eq!(capsule.serveable_pieces(1_700_000_100).len(), 2);
    }

    #[test]
    fn planner_skips_empty_ref_signals_and_inputs_validate() {
        let history = vec![
            TurnSignal {
                piece_ref: "  ".to_string(),
                kind: PieceKind::Fact,
                used: true,
                at_ms: 1,
            },
            signal("fact-9", PieceKind::Fact, false, 2),
        ];
        let plan = plan_prefetch(&history, &plan_policy(0.0, false));
        // The empty reference feeds nothing, so the Fact rate rests on the
        // one real signal; a zero rate is not strictly above a zero
        // threshold, so nothing selects.
        assert_eq!(
            plan.kind_rates,
            vec![KindUseRate {
                kind: PieceKind::Fact,
                use_rate: 0.0,
                support_n: 1,
            }]
        );
        assert!(plan.pieces.is_empty());

        assert_eq!(
            TurnSignal::new(" ".to_string(), PieceKind::Fact, true, 1),
            Err(PieceError::EmptyRef)
        );
        for bad in [-0.1, 1.1, f64::NAN] {
            assert!(matches!(
                PrefetchPolicy::new(bad, false, stamp()),
                Err(PolicyError::ThresholdOutOfRange(_))
            ));
        }
        assert!(PrefetchPolicy::new(0.0, false, stamp()).is_ok());
        assert!(PrefetchPolicy::new(1.0, false, stamp()).is_ok());
    }
}
