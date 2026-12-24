/// Gate name: the pinned verifier re-run passed on every required command.
pub const GATE_VERIFIER: &str = "verifier";
/// Gate name: the pinned repro command (when one was pinned) passed.
pub const GATE_REPRO: &str = "repro";
/// Gate name: the pinned benchmark command (when one was pinned) passed.
pub const GATE_BENCH: &str = "bench";
/// Gate name: the entrant diff applies cleanly to the integration base.
pub const GATE_DIFF_APPLIES: &str = "diff_applies";
/// Gate name: no verifier or test-harness file was touched. A verifier
/// hash pin mismatch is recorded under this gate.
pub const GATE_NO_TAMPER: &str = "no_tamper";
/// Gate name: the entrant stayed inside its token/wall budget.
pub const GATE_BUDGET: &str = "budget";
/// Gate name: the result envelope is present and carries run evidence
/// (for example a non-empty tests list when a verifier was configured).
pub const GATE_EVIDENCE: &str = "evidence";
/// Name of the advisory reviewer-spec criterion. Its weight is capped
/// separately (see [`ElectionPolicy::advisory_weight_fraction`]): advice
/// may break ties, never overcome measured evidence.
pub const ADVISORY_CRITERION: &str = "reviewer_spec";
/// Default cap on the advisory criterion, as a fraction of the total raw
/// criterion weight.
pub const DEFAULT_ADVISORY_WEIGHT_FRACTION: f64 = 0.10;
/// Default cap on any single criterion, as a fraction of the total raw
/// criterion weight.
pub const DEFAULT_MAX_CRITERION_WEIGHT_FRACTION: f64 = 0.50;
/// One hard-gate result. Gates are pass/fail only; there is no partial
/// credit at the gate layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GateResult {
    /// The gate passed.
    Pass,
    /// The gate failed; the entrant is knocked out before scoring.
    Fail,
}
impl GateResult {
    /// Whether this result is a pass.
    pub fn passed(self) -> bool {
        matches!(self, GateResult::Pass)
    }
}
/// One speculative branch competing for the same goal.
///
/// `branch` is the branch ref the entrant worked on; `verifier_hash` is
/// the hash of the verifier bundle pinned at seed time. The entrant
/// cannot widen either after entry.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Entrant {
    /// Branch ref for this entrant's worktree.
    pub branch: String,
    /// Verifier bundle hash pinned at seed time.
    pub verifier_hash: String,
}
impl Entrant {
    /// Whether this entrant's verifier pin equals `expected`.
    pub fn verifier_pin_matches(&self, expected: &str) -> bool {
        self.verifier_hash == expected
    }
}
/// One weighted quality criterion input for a survivor.
///
/// `value` is the measured criterion value in whatever units the caller
/// normalises to; `weight` is its relative weight before capping (see
/// [`total_score`]). Non-finite values and non-positive weights are
/// ignored by scoring.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QualityInput {
    /// Measured criterion value.
    pub value: f64,
    /// Relative criterion weight, before caps.
    pub weight: f64,
}
/// Per-entrant evidence: hard-gate results by gate name, plus the quality
/// criterion inputs used to score survivors.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scorecard {
    /// Pass/fail per gate name (see the `GATE_*` constants for the
    /// standard names; callers may add their own).
    pub gates: BTreeMap<String, GateResult>,
    /// Quality criterion inputs by criterion name.
    pub quality: BTreeMap<String, QualityInput>,
}
impl Scorecard {
    /// An empty scorecard: no gates recorded, no quality inputs. An
    /// entrant scored from an empty card is knocked out (fail-closed).
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a gate result. Returns `self` for chaining.
    pub fn with_gate(mut self, name: impl Into<String>, result: GateResult) -> Self {
        self.gates.insert(name.into(), result);
        self
    }

    /// Record a quality criterion input. Returns `self` for chaining.
    pub fn with_quality(mut self, name: impl Into<String>, value: f64, weight: f64) -> Self {
        self.quality
            .insert(name.into(), QualityInput { value, weight });
        self
    }
}
/// Election tunables. `Default` requires the `verifier` gate, caps the
/// advisory criterion at 10% of total raw weight, caps any single
/// criterion at 50%, and uses a tie margin of zero (any strict lead
/// elects; an exact equality ties).
#[derive(Debug, Clone, PartialEq)]
pub struct ElectionPolicy {
    /// Expected verifier hash pin. When set, an entrant whose pin does
    /// not match is knocked out under [`GATE_NO_TAMPER`] regardless of
    /// its recorded gate results.
    pub expected_verifier_hash: Option<String>,
    /// Gates that must be present and passing for an entrant to survive.
    /// A required gate that is missing or failing knocks the entrant out.
    /// Any other recorded failing gate also knocks it out.
    pub required_gates: Vec<String>,
    /// Minimum lead over the runner-up needed to elect a winner. The
    /// leader must beat the runner-up by *more than* this margin;
    /// exactly this margin is a tie. Negative or non-finite values are
    /// treated as zero.
    pub tie_margin: f64,
    /// Cap on [`ADVISORY_CRITERION`]'s effective weight, as a fraction
    /// of total raw criterion weight. Clamped to `0.0..=1.0`.
    pub advisory_weight_fraction: f64,
    /// Cap on any single criterion's effective weight, as a fraction of
    /// total raw criterion weight. Clamped to `0.0..=1.0`.
    pub max_criterion_weight_fraction: f64,
}
impl Default for ElectionPolicy {
    fn default() -> Self {
        Self {
            expected_verifier_hash: None,
            required_gates: vec![GATE_VERIFIER.to_string()],
            tie_margin: 0.0,
            advisory_weight_fraction: DEFAULT_ADVISORY_WEIGHT_FRACTION,
            max_criterion_weight_fraction: DEFAULT_MAX_CRITERION_WEIGHT_FRACTION,
        }
    }
}
/// An entrant together with its scorecard: one election input row.
#[derive(Debug, Clone, PartialEq)]
pub struct ScoredEntrant {
    /// The competing branch and its verifier pin.
    pub entrant: Entrant,
    /// Gate results and quality inputs recorded for the branch.
    pub scorecard: Scorecard,
}
/// Why an entrant did not survive the hard gates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Knockout {
    /// Branch ref of the knocked-out entrant.
    pub branch: String,
    /// Names of the gates that failed (sorted, deduplicated). Includes
    /// required gates that were missing and [`GATE_NO_TAMPER`] on a
    /// verifier pin mismatch.
    pub failed_gates: Vec<String>,
}
/// An elected winner.
#[derive(Debug, Clone, PartialEq)]
pub struct Winner {
    /// Branch ref of the winner.
    pub branch: String,
    /// Winner's capped weighted total.
    pub total: f64,
    /// Lead over the runner-up; `None` when the winner was the sole
    /// survivor.
    pub margin: Option<f64>,
}
/// A tie at the top: no winner is elected; a further round is needed.
#[derive(Debug, Clone, PartialEq)]
pub struct Tie {
    /// Branch refs tied at the top, in rank order (total descending,
    /// then branch ascending).
    pub branches: Vec<String>,
    /// `(branch, total)` for every tied entrant, in rank order.
    pub totals: Vec<(String, f64)>,
    /// The tie margin that was applied.
    pub tie_margin: f64,
}
/// The result of [`elect_winner`].
#[derive(Debug, Clone, PartialEq)]
pub enum ElectionOutcome {
    /// Exactly one winner cleared every gate and the tie margin.
    Winner(Winner),
    /// The top two (or more) survivors are within the tie margin.
    /// Nothing is integrated; run another round or decide by hand.
    NeedsRound2(Tie),
    /// No entrant survived the hard gates. Nothing is integrated.
    NoWinner {
        /// Per-entrant knockout reasons, in input order.
        knockouts: Vec<Knockout>,
    },
}
/// Kind of a retained lesson record, matching the vault observation
/// kinds a promoted lesson becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LessonKind {
    /// A plain failure record: this approach did not work here.
    Lesson,
    /// A reusable trap: the failure mode is likely to recur.
    Gotcha,
    /// A recorded decision (used for the winner's strategy or a human
    /// override, not for ordinary losers).
    Decision,
}
/// Lifecycle state of a [`LoserLesson`]. Only `Promoted` lessons may be
/// injected into a context pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LessonState {
    /// Drafted from evidence, awaiting a human decision. Never injected.
    Draft,
    /// Promoted by a human; eligible for injection.
    Promoted,
    /// Rejected by a human; never injected.
    Rejected,
}
/// Evidence record for one non-winning entrant, drafted from its
/// scorecard. The text is rendered from the recorded facts only — no
/// free-form summary — so the failure cannot be laundered in retelling.
#[derive(Debug, Clone, PartialEq)]
pub struct LoserLesson {
    /// Lesson, gotcha, or decision.
    pub kind: LessonKind,
    /// Draft until a human promotes or rejects it.
    pub state: LessonState,
    /// Branch ref of the losing entrant.
    pub branch: String,
    /// The entrant's pinned verifier hash.
    pub verifier_hash: String,
    /// Deterministic text rendered from the recorded evidence.
    pub text: String,
    /// Machine-readable evidence ref: branch, verifier pin, gate summary.
    pub evidence_ref: String,
    /// Gates that knocked the entrant out; empty for a survivor that
    /// merely lost on score.
    pub failed_gates: Vec<String>,
    /// Capped weighted total; `None` for a knocked-out entrant, which
    /// was never scored.
    pub total: Option<f64>,
}
impl LoserLesson {
    /// Whether this lesson may be injected into a context pack. Only a
    /// promoted lesson may; drafts and rejected lessons never inject.
    pub fn is_injectable(&self) -> bool {
        matches!(self.state, LessonState::Promoted)
    }

    /// Mark the lesson promoted by a human.
    pub fn promote(&mut self) {
        self.state = LessonState::Promoted;
    }

    /// Mark the lesson rejected by a human.
    pub fn reject(&mut self) {
        self.state = LessonState::Rejected;
    }
}
/// One entrant refused over its verifier hash pin: the pin it carries
/// does not match the pin the policy expected. The entrant is knocked
/// out under [`GATE_NO_TAMPER`] and can never win this round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TamperRefusal {
    /// Branch ref of the refused entrant.
    pub branch: String,
    /// Verifier hash the policy expected.
    pub expected_verifier_hash: String,
    /// Verifier hash the entrant actually carried.
    pub actual_verifier_hash: String,
}
/// The result of [`run_tournament`]: the election outcome plus the
/// accounting around it — retained loser lessons and tamper refusals.
#[derive(Debug, Clone, PartialEq)]
pub struct TournamentOutcome {
    /// Election result, passed through from [`elect_winner`]: a winner,
    /// a tie needing round 2, or no winner with per-entrant knockouts.
    pub election: ElectionOutcome,
    /// Draft lessons for gated-out entrants only (those with non-empty
    /// `failed_gates`), in input order. The winner gets none, and neither
    /// does a survivor that merely lost on score or tied — callers that
    /// need a draft for every non-winner use [`draft_loser_lessons`]
    /// directly. A tamper-refused entrant is gated out, so it gets one.
    pub lessons: Vec<LoserLesson>,
    /// One entry per entrant whose verifier pin mismatched the policy
    /// pin, in input order. Empty when the policy pins no expected hash.
    pub refusals: Vec<TamperRefusal>,
}
/// Counts summarising a [`TournamentOutcome`]: how many entrants were
/// refused over their verifier pin, how many draft lessons were
/// retained, and how many entrants were gated out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct TournamentCounts {
    /// Number of tamper refusals recorded for the round.
    pub refusals: usize,
    /// Number of retained draft lessons.
    pub lessons: usize,
    /// Number of gated-out entrants. Populated only from a
    /// [`ElectionOutcome::NoWinner`] knockout list; `0` for a winner or
    /// a tie, whose outcomes carry no knockout list.
    pub gated_out: usize,
}
impl TournamentCounts {
    /// Whether the round recorded no tamper refusals. Gated-out
    /// entrants and retained lessons do not affect this; only a
    /// verifier pin mismatch does.
    pub fn is_clean(&self) -> bool {
        self.refusals == 0
    }
}
/// Which entrants were gated out and which, if any, won.
///
/// Derived only from the recorded outcome: the winner comes from
/// [`ElectionOutcome::Winner`], and a gated-out branch is one whose
/// recorded `failed_gates` are non-empty (a [`Knockout`] in
/// [`ElectionOutcome::NoWinner`] or a retained [`LoserLesson`]). The
/// outcome types carry no notion of an abstaining entrant, so there is
/// no abstained field here; survivors that merely lost on score or tied
/// are simply neither gated out nor winners.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntrantBreakdown {
    /// Branch refs that failed at least one hard gate, in `entrants`
    /// input order.
    pub gated_out: Vec<String>,
    /// Branch ref of the elected winner, if the election produced one.
    pub winner: Option<String>,
}
