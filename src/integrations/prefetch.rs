//! Wave-6 F81 — Predictive context prefetch: the pure capsule and planning core
//! (F81 slices 1-3).
//!
//! A prefetch capsule is a derived, expiring, generation-stamped bundle of
//! *predicted* context pieces for the next prompt: pointers to symbols,
//! tests, decisions and facts, each with a predicted-use probability and a
//! support count behind it. Prediction proposes; the next prompt disposes.
//! Slice 1 defines the core types and the two gates every capsule must
//! pass. Slice 2 adds the pure planner ([`plan_prefetch`]): from observed
//! turn signals it computes per-kind use rates and selects the pieces a
//! capsule would carry. Slice 3 adds [`plan_prefetch_by_ref`]: the same
//! per-kind rates for reporting, but selection per `(kind, piece_ref)` —
//! a reference is emitted only on its own rate and its own support. There
//! is no store and no verb wired to any slice yet.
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
/// piece would point at. The planners use the kind, the reference and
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
    /// The relevant use rate must be strictly above this to select a
    /// piece: the kind's rate for `plan_prefetch`, a reference's own rate
    /// for `plan_prefetch_by_ref`. A rate exactly equal to the threshold
    /// is not selected.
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

/// A compact, pure summary of a [`PrefetchPlan`] for receipts and inspection.
///
/// The audit reads only the plan's pieces and flags: no clock, no I/O, no
/// mutation. An empty plan yields zero counts and zero probabilities while
/// still reporting the plan's own shadow flag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrefetchAudit {
    /// How many pieces the plan selected.
    pub piece_count: u64,
    /// Smallest `p_use` among the selected pieces; zero when there are none.
    pub min_p_use: f64,
    /// Largest `p_use` among the selected pieces; zero when there are none.
    pub max_p_use: f64,
    /// Whether the plan was computed in shadow mode.
    pub shadow: bool,
}

/// Audit a [`PrefetchPlan`] into a compact, pure summary.
///
/// Derived entirely from `plan.pieces` and `plan.shadow`: `piece_count` is the
/// number of selected pieces, and `min_p_use` / `max_p_use` bound their
/// predicted-use probabilities. An empty plan has no probabilities to bound,
/// so both extremes are `0.0`; `shadow` is echoed from the plan unchanged.
pub fn audit_prefetch_plan(plan: &PrefetchPlan) -> PrefetchAudit {
    let mut min_p_use = 0.0f64;
    let mut max_p_use = 0.0f64;
    for (idx, piece) in plan.pieces.iter().enumerate() {
        if idx == 0 {
            min_p_use = piece.p_use;
            max_p_use = piece.p_use;
        } else {
            min_p_use = min_p_use.min(piece.p_use);
            max_p_use = max_p_use.max(piece.p_use);
        }
    }
    PrefetchAudit {
        piece_count: plan.pieces.len() as u64,
        min_p_use,
        max_p_use,
        shadow: plan.shadow,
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

/// Signal tally for one distinct `(piece_ref, kind)` pair.
#[derive(Debug, Clone, Copy)]
struct RefTally<'a> {
    piece_ref: &'a str,
    kind: PieceKind,
    support_n: u64,
    used_n: u64,
}

impl RefTally<'_> {
    fn use_rate(&self) -> f64 {
        // A tally exists only after a non-empty signal, so support_n > 0.
        self.used_n as f64 / self.support_n as f64
    }
}

/// Everything one pass over the history tallies: per-kind totals and
/// rates, and the per-reference tallies in first-seen order. Shared by
/// both planners so their kind rates can never drift apart.
struct HistoryTally<'a> {
    totals: [u64; 7],
    rates: [f64; 7],
    kind_rates: Vec<KindUseRate>,
    refs: Vec<RefTally<'a>>,
}

fn tally_history(history: &[TurnSignal]) -> HistoryTally<'_> {
    let mut totals = [0u64; 7];
    let mut used_counts = [0u64; 7];
    let mut refs: Vec<RefTally<'_>> = Vec::new();
    for signal in history {
        if signal.piece_ref.trim().is_empty() {
            continue;
        }
        let idx = kind_index(signal.kind);
        totals[idx] += 1;
        if signal.used {
            used_counts[idx] += 1;
        }
        if let Some(tally) = refs
            .iter_mut()
            .find(|tally| tally.piece_ref == signal.piece_ref.as_str() && tally.kind == signal.kind)
        {
            tally.support_n += 1;
            if signal.used {
                tally.used_n += 1;
            }
        } else {
            refs.push(RefTally {
                piece_ref: signal.piece_ref.as_str(),
                kind: signal.kind,
                support_n: 1,
                used_n: u64::from(signal.used),
            });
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

    HistoryTally {
        totals,
        rates,
        kind_rates,
        refs,
    }
}

/// Assemble a plan from selected pieces. The shadow rule lives here so
/// both planners inherit exactly the same serving semantics.
fn plan_from_pieces(
    pieces: Vec<PredictedPiece>,
    kind_rates: Vec<KindUseRate>,
    policy: &PrefetchPolicy,
) -> PrefetchPlan {
    PrefetchPlan {
        pieces,
        kind_rates,
        stamp: policy.stamp.clone(),
        threshold: policy.threshold,
        shadow: policy.shadow,
        serveable: !policy.shadow,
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
/// does not weight the rates. The policy's generation stamp passes
/// through to the plan unchanged.
///
/// In shadow mode the selection is still computed in full (for observation
/// and receipts) but the plan is never serveable.
pub fn plan_prefetch(history: &[TurnSignal], policy: &PrefetchPolicy) -> PrefetchPlan {
    let tally = tally_history(history);

    let mut pieces = Vec::new();
    for reference in &tally.refs {
        let idx = kind_index(reference.kind);
        if tally.rates[idx] > policy.threshold {
            // The rate is a ratio of counts and the reference was checked
            // above, so construction cannot fail here; skip defensively
            // rather than panic if that ever stops holding.
            if let Ok(piece) = PredictedPiece::new(
                reference.piece_ref.to_string(),
                reference.kind,
                tally.rates[idx],
                tally.totals[idx],
                Grade::Learned,
                VerificationState::NeedsReview,
            ) {
                pieces.push(piece);
            }
        }
    }

    plan_from_pieces(pieces, tally.kind_rates, policy)
}

/// Plan the next prefetch, selecting per reference instead of per kind.
///
/// The plan's `kind_rates` are computed exactly as in [`plan_prefetch`]:
/// per [`PieceKind`], `used / support_n` over that kind's signals,
/// reported for every kind present whether or not it selects anything.
/// Selection differs. A distinct `(piece_ref, kind)` is emitted only
/// when its *own* use rate — `used / support_n` over the signals for
/// that exact pair — is strictly above `policy.threshold` **and** its
/// own `support_n` is at least `min_support`. A cold reference inside a
/// hot kind therefore does not ride the kind's rate in, and a hot but
/// rarely seen reference does not pass on a thin history.
///
/// An emitted piece carries its per-reference rate as `p_use` and its
/// per-reference `support_n` — the evidence behind that rate — and is
/// [`Grade::Learned`] / [`VerificationState::NeedsReview`] as in
/// [`plan_prefetch`]. Pieces are emitted once per `(piece_ref, kind)`,
/// in first-seen history order. Signals with an empty `piece_ref` are
/// skipped entirely, feeding neither the kind rates nor the
/// per-reference tallies; `at_ms` does not weight the rates. The
/// policy's generation stamp passes through unchanged.
///
/// Shadow semantics are inherited from the shared plan construction:
/// in shadow mode the selection is still computed in full, but the
/// plan is never serveable.
pub fn plan_prefetch_by_ref(
    history: &[TurnSignal],
    policy: &PrefetchPolicy,
    min_support: usize,
) -> PrefetchPlan {
    let tally = tally_history(history);
    let min_support = min_support as u64;

    let mut pieces = Vec::new();
    for reference in &tally.refs {
        let use_rate = reference.use_rate();
        if use_rate > policy.threshold && reference.support_n >= min_support {
            // As in `plan_prefetch`, construction cannot fail here; skip
            // defensively rather than panic if that ever stops holding.
            if let Ok(piece) = PredictedPiece::new(
                reference.piece_ref.to_string(),
                reference.kind,
                use_rate,
                reference.support_n,
                Grade::Learned,
                VerificationState::NeedsReview,
            ) {
                pieces.push(piece);
            }
        }
    }

    plan_from_pieces(pieces, tally.kind_rates, policy)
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

    #[test]
    fn by_ref_excludes_cold_ref_of_a_hot_kind_unlike_per_kind_plan() {
        // sym-hot is used 4 of 4; sym-cold 1 of 4. The SymbolSlice kind
        // rate is therefore 5/8 = 0.625, strictly above a 0.5 threshold.
        let history = vec![
            signal("sym-hot", PieceKind::SymbolSlice, true, 1),
            signal("sym-cold", PieceKind::SymbolSlice, true, 2),
            signal("sym-hot", PieceKind::SymbolSlice, true, 3),
            signal("sym-cold", PieceKind::SymbolSlice, false, 4),
            signal("sym-hot", PieceKind::SymbolSlice, true, 5),
            signal("sym-cold", PieceKind::SymbolSlice, false, 6),
            signal("sym-hot", PieceKind::SymbolSlice, true, 7),
            signal("sym-cold", PieceKind::SymbolSlice, false, 8),
        ];
        let policy = plan_policy(0.5, false);

        // Slice 2 contrast: the hot kind rate carries *every* distinct
        // symbol reference in, cold one included, at the kind rate.
        let per_kind = plan_prefetch(&history, &policy);
        let per_kind_refs: Vec<&str> = per_kind
            .pieces
            .iter()
            .map(|piece| piece.piece_ref.as_str())
            .collect();
        assert_eq!(per_kind_refs, vec!["sym-hot", "sym-cold"]);
        assert!(per_kind.pieces.iter().all(|piece| piece.p_use == 0.625));

        // Per-ref selection: sym-cold's own rate (0.25) is not above the
        // threshold, so it is excluded despite its support being enough.
        // Only sym-hot is emitted, carrying its own rate and support.
        let by_ref = plan_prefetch_by_ref(&history, &policy, 2);
        assert_eq!(
            by_ref.kind_rates,
            vec![KindUseRate {
                kind: PieceKind::SymbolSlice,
                use_rate: 0.625,
                support_n: 8,
            }]
        );
        assert_eq!(by_ref.kind_rates, per_kind.kind_rates);
        assert_eq!(by_ref.pieces.len(), 1);
        let piece = &by_ref.pieces[0];
        assert_eq!(piece.piece_ref, "sym-hot");
        assert_eq!(piece.kind, PieceKind::SymbolSlice);
        assert_eq!(piece.p_use, 1.0);
        assert_eq!(piece.support_n, 4);
        assert_eq!(piece.grade, Grade::Learned);
        assert_eq!(piece.verification, VerificationState::NeedsReview);
        assert_eq!(by_ref.stamp, stamp());
        assert_eq!(by_ref.threshold, 0.5);
        assert!(by_ref.is_serveable());
        assert_eq!(by_ref.serveable_pieces().len(), 1);
    }

    #[test]
    fn by_ref_min_support_gates_a_rare_ref() {
        // rare-hot: 2 of 2 used (rate 1.0, support 2).
        // common: 3 of 4 used (rate 0.75, support 4).
        let history = vec![
            signal("rare-hot", PieceKind::Fact, true, 1),
            signal("common", PieceKind::Fact, true, 2),
            signal("rare-hot", PieceKind::Fact, true, 3),
            signal("common", PieceKind::Fact, true, 4),
            signal("common", PieceKind::Fact, false, 5),
            signal("common", PieceKind::Fact, true, 6),
        ];
        let policy = plan_policy(0.5, false);

        // At min_support 4 the rare ref's perfect rate does not pass on
        // thin evidence; common passes at exactly the minimum.
        let gated = plan_prefetch_by_ref(&history, &policy, 4);
        assert_eq!(
            gated.kind_rates,
            vec![KindUseRate {
                kind: PieceKind::Fact,
                use_rate: 5.0 / 6.0,
                support_n: 6,
            }]
        );
        let gated_refs: Vec<&str> = gated
            .pieces
            .iter()
            .map(|piece| piece.piece_ref.as_str())
            .collect();
        assert_eq!(gated_refs, vec!["common"]);
        assert_eq!(gated.pieces[0].p_use, 0.75);
        assert_eq!(gated.pieces[0].support_n, 4);

        // The same history at min_support 2 (rare-hot's exact support)
        // admits both, in first-seen order, at their own rates.
        let admitted = plan_prefetch_by_ref(&history, &policy, 2);
        let admitted_refs: Vec<&str> = admitted
            .pieces
            .iter()
            .map(|piece| piece.piece_ref.as_str())
            .collect();
        assert_eq!(admitted_refs, vec!["rare-hot", "common"]);
        assert_eq!(admitted.pieces[0].p_use, 1.0);
        assert_eq!(admitted.pieces[0].support_n, 2);
        assert_eq!(admitted.pieces[1].p_use, 0.75);
        assert_eq!(admitted.pieces[1].support_n, 4);
    }

    #[test]
    fn by_ref_excludes_rate_exactly_at_threshold() {
        // exact: 1 of 2 used (0.5, on the threshold). above: 2 of 2 (1.0).
        let history = vec![
            signal("exact", PieceKind::Fact, true, 1),
            signal("above", PieceKind::Fact, true, 2),
            signal("exact", PieceKind::Fact, false, 3),
            signal("above", PieceKind::Fact, true, 4),
        ];
        let plan = plan_prefetch_by_ref(&history, &plan_policy(0.5, false), 1);
        assert_eq!(
            plan.kind_rates,
            vec![KindUseRate {
                kind: PieceKind::Fact,
                use_rate: 0.75,
                support_n: 4,
            }]
        );
        let refs: Vec<&str> = plan
            .pieces
            .iter()
            .map(|piece| piece.piece_ref.as_str())
            .collect();
        assert_eq!(refs, vec!["above"]);
        assert_eq!(plan.pieces[0].p_use, 1.0);
        assert_eq!(plan.pieces[0].support_n, 2);
    }

    #[test]
    fn by_ref_shadow_plan_is_never_serveable() {
        // hot: 2 of 2 used. cold: 0 of 1.
        let history = vec![
            signal("hot", PieceKind::SymbolSlice, true, 1),
            signal("cold", PieceKind::SymbolSlice, false, 2),
            signal("hot", PieceKind::SymbolSlice, true, 3),
        ];
        let plan = plan_prefetch_by_ref(&history, &plan_policy(0.5, true), 1);
        // The per-ref selection is computed in full for observation...
        assert_eq!(plan.pieces.len(), 1);
        assert_eq!(plan.pieces[0].piece_ref, "hot");
        assert_eq!(plan.pieces[0].p_use, 1.0);
        // ...but nothing about it may be served, now or as a capsule.
        assert!(plan.shadow);
        assert!(!plan.serveable);
        assert!(!plan.is_serveable());
        assert!(plan.serveable_pieces().is_empty());
        assert_eq!(
            plan.into_capsule("c-by-ref-shadow".to_string(), 1_700_000_000, 1_700_000_600),
            Err(CapsuleError::NotServeable)
        );
    }

    #[test]
    fn by_ref_preserves_first_seen_order_deterministically() {
        // First appearances are z-first, a-second, m-third; later repeats
        // are interleaved so grouping or sorting would reorder them.
        // z-first: 3 of 3. a-second: 2 of 3. m-third: 3 of 4.
        let history = vec![
            signal("z-first", PieceKind::SymbolSlice, true, 1),
            signal("a-second", PieceKind::Fact, true, 2),
            signal("m-third", PieceKind::SymbolSlice, true, 3),
            signal("m-third", PieceKind::SymbolSlice, true, 4),
            signal("z-first", PieceKind::SymbolSlice, true, 5),
            signal("a-second", PieceKind::Fact, true, 6),
            signal("a-second", PieceKind::Fact, false, 7),
            signal("m-third", PieceKind::SymbolSlice, false, 8),
            signal("z-first", PieceKind::SymbolSlice, true, 9),
            signal("m-third", PieceKind::SymbolSlice, true, 10),
        ];
        let policy = plan_policy(0.5, false);
        let plan = plan_prefetch_by_ref(&history, &policy, 3);

        let refs: Vec<&str> = plan
            .pieces
            .iter()
            .map(|piece| piece.piece_ref.as_str())
            .collect();
        assert_eq!(refs, vec!["z-first", "a-second", "m-third"]);
        let p_uses: Vec<f64> = plan.pieces.iter().map(|piece| piece.p_use).collect();
        assert_eq!(p_uses, vec![1.0, 2.0 / 3.0, 0.75]);
        let supports: Vec<u64> = plan.pieces.iter().map(|piece| piece.support_n).collect();
        assert_eq!(supports, vec![3, 3, 4]);

        // Pure and deterministic: the same inputs reproduce the plan.
        assert_eq!(plan, plan_prefetch_by_ref(&history, &policy, 3));
    }

    fn weighted_piece(piece_ref: &str, p_use: f64) -> PredictedPiece {
        PredictedPiece::new(
            piece_ref.to_string(),
            PieceKind::SymbolSlice,
            p_use,
            1,
            Grade::Learned,
            VerificationState::NeedsReview,
        )
        .expect("test piece is valid")
    }

    fn hand_plan(pieces: Vec<PredictedPiece>, shadow: bool) -> PrefetchPlan {
        PrefetchPlan {
            pieces,
            kind_rates: vec![],
            stamp: stamp(),
            threshold: 0.5,
            shadow,
            serveable: !shadow,
        }
    }

    #[test]
    fn audit_populated_plan_reports_exact_count_and_probability_bounds() {
        let plan = hand_plan(
            vec![
                weighted_piece("mid", 0.5),
                weighted_piece("low", 0.2),
                weighted_piece("high", 0.9),
            ],
            false,
        );
        let audit = audit_prefetch_plan(&plan);
        assert_eq!(audit.piece_count, 3);
        assert_eq!(audit.min_p_use, 0.2);
        assert_eq!(audit.max_p_use, 0.9);
        assert!(!audit.shadow);

        // The shadow flag is echoed from the plan, not inferred from pieces.
        let shadow_audit = audit_prefetch_plan(&hand_plan(vec![weighted_piece("only", 0.7)], true));
        assert_eq!(shadow_audit.piece_count, 1);
        assert_eq!(shadow_audit.min_p_use, 0.7);
        assert_eq!(shadow_audit.max_p_use, 0.7);
        assert!(shadow_audit.shadow);
    }

    #[test]
    fn audit_empty_plan_is_zeroed_and_not_shadow() {
        let plan = plan_prefetch(&[], &plan_policy(0.5, false));
        let audit = audit_prefetch_plan(&plan);
        assert_eq!(audit.piece_count, 0);
        assert_eq!(audit.min_p_use, 0.0);
        assert_eq!(audit.max_p_use, 0.0);
        assert!(!audit.shadow);
    }
}
