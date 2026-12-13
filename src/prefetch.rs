//! Predictive context prefetch: the pure capsule core (F81 slice 1).
//!
//! A prefetch capsule is a derived, expiring, generation-stamped bundle of
//! *predicted* context pieces for the next prompt: pointers to symbols,
//! tests, decisions and facts, each with a predicted-use probability and a
//! support count behind it. Prediction proposes; the next prompt disposes.
//! This module is only the core types and the two gates every capsule must
//! pass — there is no trajectory recording, no scoring, no store and no
//! verb wired to it yet.
//!
//! Two rules shape the core:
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
        let disposed = used.checked_add(wasted).unwrap_or(u64::MAX);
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
}
