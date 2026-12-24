//! Wave-6 F81 — Prefetch verb (slice 4): the one wired path for predictive context
//! prefetch.
//!
//! [`crate::prefetch`] is the pure core: it plans candidate pointers from
//! observed turn signals and settles outcome counts, but it reads no clock,
//! does no I/O and is wired to no command. This module is the real path that
//! turns that core into a receipt for `mn prefetch` (and for `/prefetch` once a
//! dispatcher declares the verb).
//!
//! Three invariants hold the path:
//!
//! * **Shadow only.** [`run`] builds its policy with `shadow = true` whatever
//!   the caller asks for. Candidates are computed in full for observation, but
//!   the plan is never serveable and is never materialised as a capsule.
//! * **Never auto-inject.** The receipt records `auto_inject: false`,
//!   `injectable: false` and an empty `served_pieces`. Nothing here reads a
//!   prompt, writes a session or mutates context; a caller may *display* a
//!   candidate, but no candidate is ever placed into a prompt automatically.
//! * **Counters reconcile.** `used + wasted` may not exceed the number of
//!   candidates the plan emitted. [`CapsuleReport::reconcile`] refuses an
//!   impossible account and [`run`] propagates that refusal rather than
//!   reporting a plausible-looking number.
//!
//! Pure over the core plus `serde_json` for the receipt: no store, no network,
//! no clock. Times in the stamp are supplied by the caller, as in the core.
//!
//! The module is deliberately dependency-light so it can be exercised
//! standalone (`rustc --test tests/prefetch_verb.rs`) with the pure core
//! path-included, before `lib.rs` declares it as a module.

use std::fmt;

use serde_json::{Value, json};

use crate::prefetch::{
    CapsuleReport, GenerationStamp, Grade, PieceKind, PrefetchPolicy, TurnSignal,
    VerificationState, audit_prefetch_plan, plan_prefetch_by_ref,
};

/// Schema tag on every receipt this verb returns.
pub const SCHEMA: &str = "mn-prefetch/1";

/// The only ways this verb can fail: malformed input or an impossible account.
/// An empty plan and a cold history are honest reports, not errors.
#[derive(Debug, Clone, PartialEq)]
pub enum PrefetchError {
    /// The policy refused the selection threshold.
    Policy(String),
    /// `used + wasted` exceeded the emitted candidate count.
    Counters(String),
}

impl fmt::Display for PrefetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PrefetchError::Policy(detail) => write!(f, "invalid prefetch policy: {detail}"),
            PrefetchError::Counters(detail) => {
                write!(f, "prefetch counters do not reconcile: {detail}")
            }
        }
    }
}

impl std::error::Error for PrefetchError {}

/// Result type used by this verb. A single-parameter alias so the public
/// signature reads `run(args: &PrefetchArgs) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, PrefetchError>;

/// Arguments to [`run`].
///
/// The core is clock-free, so the generation stamp fields are supplied by the
/// caller rather than read from the environment here. `used`, `wasted` and
/// `missed` describe the *next* prompt's disposition of the candidates this
/// pass emits; they are settled against the emitted count, not guessed.
#[derive(Debug, Clone, PartialEq)]
pub struct PrefetchArgs {
    /// Observed turn signals the planner learns from.
    pub history: Vec<TurnSignal>,
    /// Offered pieces the next prompt actually used.
    pub used: u64,
    /// Offered pieces that were given room but never used.
    pub wasted: u64,
    /// Needed pieces that were not predicted at all.
    pub missed: u64,
    /// A candidate needs a per-reference rate strictly above this.
    pub threshold: f64,
    /// Minimum per-reference support before a candidate is emitted.
    pub min_support: usize,
    /// Graph generation the candidates are compiled against.
    pub graph_generation: u64,
    /// Git HEAD the candidates are compiled against.
    pub git_head: String,
    /// Vault as-of time (Unix seconds) the candidates are compiled against.
    pub vault_as_of: i64,
}

impl Default for PrefetchArgs {
    fn default() -> Self {
        Self {
            history: Vec::new(),
            used: 0,
            wasted: 0,
            missed: 0,
            threshold: 0.5,
            min_support: 1,
            graph_generation: 0,
            git_head: String::new(),
            vault_as_of: 0,
        }
    }
}

/// Stable wire label for a piece kind.
fn kind_label(kind: PieceKind) -> &'static str {
    match kind {
        PieceKind::SymbolSlice => "symbol_slice",
        PieceKind::BlastRow => "blast_row",
        PieceKind::TestRef => "test_ref",
        PieceKind::Decision => "decision",
        PieceKind::Fact => "fact",
        PieceKind::DocRef => "doc_ref",
        PieceKind::RuleBlock => "rule_block",
    }
}

/// Stable wire label for how a candidate's probability was obtained.
fn grade_label(grade: Grade) -> &'static str {
    match grade {
        Grade::Learned => "learned",
        Grade::PriorOnly => "prior_only",
        Grade::Borrowed => "borrowed",
    }
}

/// Stable wire label for a candidate's verification state at plan time.
fn verification_label(state: VerificationState) -> &'static str {
    match state {
        VerificationState::Verified => "verified",
        VerificationState::StaleDue => "stale_due",
        VerificationState::NeedsReview => "needs_review",
        VerificationState::ExpiredEvidence => "expired_evidence",
    }
}

/// Compute the shadow-mode prefetch receipt for `args`.
///
/// The candidate set comes from [`plan_prefetch_by_ref`]: a reference is
/// emitted only on its own use rate and its own support, so a cold reference
/// inside a hot kind does not ride in on the kind's rate. The core emits
/// candidates in first-seen order; this path ranks them by predicted use with
/// deterministic tie-breaks for presentation, without changing the set.
///
/// The plan is always computed under `shadow = true`, so it is never
/// serveable, serves no pieces and cannot materialise as a capsule. The
/// receipt says so explicitly (`auto_inject: false`, `injectable: false`,
/// `served_pieces: []`) — observation without exposure.
///
/// # Errors
///
/// Returns [`PrefetchError::Policy`] when the threshold is outside
/// `0.0..=1.0`, and [`PrefetchError::Counters`] when `used + wasted` exceeds
/// the emitted candidate count.
pub fn run(args: &PrefetchArgs) -> Result<Value> {
    let stamp = GenerationStamp {
        graph_generation: args.graph_generation,
        git_head: args.git_head.clone(),
        vault_as_of: args.vault_as_of,
    };
    // Observation only: the one wired path forces shadow. No caller can ask
    // for a live/serveable plan through here.
    let policy = PrefetchPolicy::new(args.threshold, true, stamp)
        .map_err(|error| PrefetchError::Policy(error.to_string()))?;
    let plan = plan_prefetch_by_ref(&args.history, &policy, args.min_support);

    let mut ranked = plan.pieces.clone();
    ranked.sort_by(|a, b| {
        b.p_use
            .total_cmp(&a.p_use)
            .then_with(|| b.support_n.cmp(&a.support_n))
            .then_with(|| kind_label(a.kind).cmp(kind_label(b.kind)))
            .then_with(|| a.piece_ref.cmp(&b.piece_ref))
    });

    let predicted = plan.pieces.len() as u64;
    let report = CapsuleReport::reconcile(predicted, args.used, args.wasted, args.missed)
        .map_err(|error| PrefetchError::Counters(error.to_string()))?;
    let audit = audit_prefetch_plan(&plan);

    let candidates: Vec<Value> = ranked
        .iter()
        .enumerate()
        .map(|(index, piece)| {
            json!({
                "rank": index + 1,
                "piece_ref": piece.piece_ref.as_str(),
                "kind": kind_label(piece.kind),
                "p_use": piece.p_use,
                "support_n": piece.support_n,
                "grade": grade_label(piece.grade),
                "verification": verification_label(piece.verification),
            })
        })
        .collect();

    Ok(json!({
        "schema": SCHEMA,
        "mode": "shadow",
        "shadow": true,
        "serveable": plan.is_serveable(),
        "auto_inject": false,
        "injectable": false,
        "served_pieces": [],
        "candidates": candidates,
        "counters": {
            "predicted": report.predicted,
            "used": report.used,
            "wasted": report.wasted,
            "missed": report.missed,
            "unaccounted": report.unaccounted,
            "precision": report.precision,
            "waste_rate": report.waste_rate,
            "coverage": report.coverage,
        },
        "audit": {
            "piece_count": audit.piece_count,
            "min_p_use": audit.min_p_use,
            "max_p_use": audit.max_p_use,
            "shadow": audit.shadow,
        },
        "threshold": plan.threshold,
        "min_support": args.min_support,
        "stamp": {
            "graph_generation": args.graph_generation,
            "git_head": args.git_head.as_str(),
            "vault_as_of": args.vault_as_of,
        },
    }))
}
