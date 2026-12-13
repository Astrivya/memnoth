//! Speculative branch tournament election: the pure scoring core.
//!
//! One goal is attempted on several branches. Each [`Entrant`] carries its
//! branch ref and the verifier hash pinned at seed time; a [`Scorecard`]
//! records, per entrant, pass/fail gate results and the quality inputs.
//! [`elect_winner`] is pure and deterministic: hard gates first (any
//! failure knocks the entrant out, unscored), then a weighted quality
//! total among survivors with capped criterion weights, then election
//! only when the leader beats the runner-up by more than the tie margin.
//! A tie is an explicit [`ElectionOutcome::NeedsRound2`], never a coin
//! flip; when nobody passes the gates the outcome is
//! [`ElectionOutcome::NoWinner`].
//!
//! Non-winners are retained as draft [`LoserLesson`] records built from
//! the recorded evidence. A draft is never injectable into a context
//! pack; only a promoted lesson is.
//!
//! This module depends only on `std` so the election rules can be
//! exercised standalone, before any store or wiring lands around them.
//!
//! [`run_tournament`] is the pure runner over already-collected
//! scorecards: it pairs entrants with scorecards by position (a missing
//! scorecard is an empty, fail-closed card; extra scorecards have no
//! entrant and are ignored), records a [`TamperRefusal`] per entrant
//! whose verifier pin mismatches the policy pin, elects via
//! [`elect_winner`], and retains drafted lessons for gated-out entrants
//! only. It runs no processes; collecting scorecards is the caller's job.
//!
//! [`render_tournament_text`] renders a [`TournamentOutcome`] as
//! deterministic plain text: election summary, then refusals, then
//! lessons. [`outcome_counts`] summarises an outcome as refusal,
//! lesson, and gated-out counts, and [`render_counts_text`] renders
//! those counts as a single line. [`render_full_text`] composes the
//! two, joining them with `\n`.

use std::collections::BTreeMap;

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

/// The gates that knock `entrant` out under `policy`: an empty vec means
/// the entrant survives to scoring. Fail-closed: no recorded gates at
/// all is a knockout, as is a missing required gate or a verifier pin
/// mismatch.
pub fn failed_gates(
    entrant: &Entrant,
    scorecard: &Scorecard,
    policy: &ElectionPolicy,
) -> Vec<String> {
    let mut failed: Vec<String> = Vec::new();
    if entrant.branch.trim().is_empty() {
        failed.push("invalid_branch".to_string());
    }
    if let Some(expected) = &policy.expected_verifier_hash
        && !entrant.verifier_pin_matches(expected)
    {
        failed.push(GATE_NO_TAMPER.to_string());
    }
    if scorecard.gates.is_empty() {
        failed.push(GATE_EVIDENCE.to_string());
    }
    for required in &policy.required_gates {
        match scorecard.gates.get(required) {
            Some(result) if result.passed() => {}
            _ => failed.push(required.clone()),
        }
    }
    for (name, result) in &scorecard.gates {
        if !result.passed() {
            failed.push(name.clone());
        }
    }
    failed.sort();
    failed.dedup();
    failed
}

fn clamp_fraction(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        fallback
    }
}

fn sanitized_tie_margin(policy: &ElectionPolicy) -> f64 {
    if policy.tie_margin.is_finite() && policy.tie_margin > 0.0 {
        policy.tie_margin
    } else {
        0.0
    }
}

/// The capped weighted quality total for a scorecard.
///
/// Each criterion's effective weight is its raw weight capped at
/// `max_criterion_weight_fraction` of the total raw weight; the advisory
/// criterion ([`ADVISORY_CRITERION`]) is additionally capped at
/// `advisory_weight_fraction` of the total raw weight. The total is the
/// effective-weighted mean of criterion values, or `0.0` when there are
/// no usable inputs (non-finite values and non-positive or non-finite
/// weights are ignored).
pub fn total_score(scorecard: &Scorecard, policy: &ElectionPolicy) -> f64 {
    let usable: Vec<(&String, QualityInput)> = scorecard
        .quality
        .iter()
        .filter_map(|(name, input)| {
            if input.value.is_finite() && input.weight.is_finite() && input.weight > 0.0 {
                Some((name, *input))
            } else {
                None
            }
        })
        .collect();
    let raw_total: f64 = usable.iter().map(|(_, input)| input.weight).sum();
    if raw_total <= 0.0 || !raw_total.is_finite() {
        return 0.0;
    }
    let max_cap = clamp_fraction(
        policy.max_criterion_weight_fraction,
        DEFAULT_MAX_CRITERION_WEIGHT_FRACTION,
    ) * raw_total;
    let advisory_cap = clamp_fraction(
        policy.advisory_weight_fraction,
        DEFAULT_ADVISORY_WEIGHT_FRACTION,
    ) * raw_total;
    let mut weighted_sum = 0.0;
    let mut effective_total = 0.0;
    for (name, input) in usable {
        let mut effective = input.weight.min(max_cap);
        if name.as_str() == ADVISORY_CRITERION {
            effective = effective.min(advisory_cap);
        }
        weighted_sum += input.value * effective;
        effective_total += effective;
    }
    if effective_total <= 0.0 || !effective_total.is_finite() {
        return 0.0;
    }
    let total = weighted_sum / effective_total;
    if total.is_finite() { total } else { 0.0 }
}

/// Elect a winner among `scored` under `policy`. Pure: same inputs, same
/// outcome, no clock, no I/O.
///
/// Hard gates run first — a knocked-out entrant is never scored, however
/// good its quality inputs look. Among survivors the capped weighted
/// total decides: the leader wins only by leading the runner-up by more
/// than the tie margin. A sole survivor always wins.
pub fn elect_winner(scored: &[ScoredEntrant], policy: &ElectionPolicy) -> ElectionOutcome {
    let mut knockouts: Vec<Knockout> = Vec::new();
    let mut survivors: Vec<(String, f64)> = Vec::new();
    for row in scored {
        let failed = failed_gates(&row.entrant, &row.scorecard, policy);
        if failed.is_empty() {
            let total = total_score(&row.scorecard, policy);
            survivors.push((row.entrant.branch.clone(), total));
        } else {
            knockouts.push(Knockout {
                branch: row.entrant.branch.clone(),
                failed_gates: failed,
            });
        }
    }
    if survivors.is_empty() {
        return ElectionOutcome::NoWinner { knockouts };
    }
    survivors.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    let (top_branch, top_total) = survivors[0].clone();
    if survivors.len() == 1 {
        return ElectionOutcome::Winner(Winner {
            branch: top_branch,
            total: top_total,
            margin: None,
        });
    }
    let margin = top_total - survivors[1].1;
    let tie_margin = sanitized_tie_margin(policy);
    if margin > tie_margin {
        ElectionOutcome::Winner(Winner {
            branch: top_branch,
            total: top_total,
            margin: Some(margin),
        })
    } else {
        let tied: Vec<(String, f64)> = survivors
            .iter()
            .filter(|(_, total)| top_total - *total <= tie_margin)
            .cloned()
            .collect();
        ElectionOutcome::NeedsRound2(Tie {
            branches: tied.iter().map(|(branch, _)| branch.clone()).collect(),
            totals: tied,
            tie_margin,
        })
    }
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

/// Draft one [`LoserLesson`] per non-winning entrant in `scored`, in
/// input order. Every draft cites the entrant's branch and verifier pin
/// plus its knockout gates or score. The winner (if any) gets no lesson.
pub fn draft_loser_lessons(
    scored: &[ScoredEntrant],
    policy: &ElectionPolicy,
    outcome: &ElectionOutcome,
) -> Vec<LoserLesson> {
    let winner_branch = match outcome {
        ElectionOutcome::Winner(winner) => Some(winner.branch.as_str()),
        _ => None,
    };
    let mut lessons = Vec::new();
    for row in scored {
        let branch = row.entrant.branch.as_str();
        if winner_branch == Some(branch) {
            continue;
        }
        let failed = failed_gates(&row.entrant, &row.scorecard, policy);
        let (kind, total, detail) = if failed.is_empty() {
            let total = total_score(&row.scorecard, policy);
            (
                LessonKind::Lesson,
                Some(total),
                format!("branch {branch} passed hard gates (total {total:.6}) but was not elected"),
            )
        } else {
            let kind = if failed
                .iter()
                .any(|gate| gate == GATE_NO_TAMPER || gate == GATE_VERIFIER)
            {
                LessonKind::Gotcha
            } else {
                LessonKind::Lesson
            };
            (
                kind,
                None,
                format!("branch {branch} fails {} before scoring", failed.join(", ")),
            )
        };
        let gate_summary = if failed.is_empty() {
            "none".to_string()
        } else {
            failed.join(",")
        };
        lessons.push(LoserLesson {
            kind,
            state: LessonState::Draft,
            branch: branch.to_string(),
            verifier_hash: row.entrant.verifier_hash.clone(),
            evidence_ref: format!(
                "branch={branch};verifier={};gates={gate_summary}",
                row.entrant.verifier_hash
            ),
            text: format!("{detail} (verifier pin {})", row.entrant.verifier_hash),
            failed_gates: failed,
            total,
        });
    }
    lessons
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

/// Run one tournament round over already-collected scorecards. Pure: no
/// processes are executed and no clock is read; the caller collects a
/// [`Scorecard`] per entrant (for example by re-running pinned verifier
/// commands) and this function only judges them.
///
/// Entrants and scorecards are paired by position: an entrant with no
/// scorecard is scored from an empty card and knocked out fail-closed,
/// and scorecards past the last entrant have no branch to attach to and
/// are ignored. When the policy pins an expected verifier hash, every
/// entrant whose pin mismatches is recorded in
/// [`TournamentOutcome::refusals`] (and knocked out by the election
/// under [`GATE_NO_TAMPER`]); with no expected pin there is nothing to
/// compare against and no refusals are recorded.
pub fn run_tournament(
    entrants: &[Entrant],
    scorecards: &[Scorecard],
    policy: &ElectionPolicy,
) -> TournamentOutcome {
    let scored: Vec<ScoredEntrant> = entrants
        .iter()
        .enumerate()
        .map(|(index, entrant)| ScoredEntrant {
            entrant: entrant.clone(),
            scorecard: scorecards.get(index).cloned().unwrap_or_default(),
        })
        .collect();
    let refusals: Vec<TamperRefusal> = match &policy.expected_verifier_hash {
        Some(expected) => entrants
            .iter()
            .filter(|entrant| !entrant.verifier_pin_matches(expected))
            .map(|entrant| TamperRefusal {
                branch: entrant.branch.clone(),
                expected_verifier_hash: expected.clone(),
                actual_verifier_hash: entrant.verifier_hash.clone(),
            })
            .collect(),
        None => Vec::new(),
    };
    let election = elect_winner(&scored, policy);
    let lessons: Vec<LoserLesson> = draft_loser_lessons(&scored, policy, &election)
        .into_iter()
        .filter(|lesson| !lesson.failed_gates.is_empty())
        .collect();
    TournamentOutcome {
        election,
        lessons,
        refusals,
    }
}

/// Render a [`TournamentOutcome`] as deterministic plain text: the
/// election summary first, then one refusal line per tamper refusal,
/// then one lesson line per retained lesson, each in stored order.
///
/// Lines are joined with `\n` and there is no trailing newline:
///
/// ```text
/// winner: clean
/// refusal sneaky expected=pin-1 actual=pin-other
/// lesson sneaky no_tamper
/// ```
///
/// The election line is `winner: <branch>`, `needs round 2: <branches>`
/// (branches joined with `, `), or `no winner (<n> gated out)` with the
/// knockout count. A refusal line is
/// `refusal <branch> expected=<hash> actual=<hash>`. A lesson line is
/// `lesson <branch> <gates>` with its failed gates joined with `, `, or
/// `none` when the lesson carries no failed gate. Pure: identical
/// outcomes render identically.
pub fn render_tournament_text(outcome: &TournamentOutcome) -> String {
    let mut out = match &outcome.election {
        ElectionOutcome::Winner(winner) => format!("winner: {}", winner.branch),
        ElectionOutcome::NeedsRound2(tie) => {
            format!("needs round 2: {}", tie.branches.join(", "))
        }
        ElectionOutcome::NoWinner { knockouts } => {
            format!("no winner ({} gated out)", knockouts.len())
        }
    };
    for refusal in &outcome.refusals {
        out.push_str(&format!(
            "\nrefusal {} expected={} actual={}",
            refusal.branch, refusal.expected_verifier_hash, refusal.actual_verifier_hash
        ));
    }
    for lesson in &outcome.lessons {
        let gates = if lesson.failed_gates.is_empty() {
            "none".to_string()
        } else {
            lesson.failed_gates.join(", ")
        };
        out.push_str(&format!("\nlesson {} {}", lesson.branch, gates));
    }
    out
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

/// Summarise `outcome` as refusal, lesson, and gated-out counts.
///
/// `refusals` and `lessons` are the lengths of the outcome's refusal
/// and lesson lists. `gated_out` is the knockout count of a
/// [`ElectionOutcome::NoWinner`], and `0` for
/// [`ElectionOutcome::Winner`] and [`ElectionOutcome::NeedsRound2`],
/// which carry no knockout list.
pub fn outcome_counts(outcome: &TournamentOutcome) -> TournamentCounts {
    let gated_out = match &outcome.election {
        ElectionOutcome::NoWinner { knockouts } => knockouts.len(),
        ElectionOutcome::Winner(_) | ElectionOutcome::NeedsRound2(_) => 0,
    };
    TournamentCounts {
        refusals: outcome.refusals.len(),
        lessons: outcome.lessons.len(),
        gated_out,
    }
}

/// Render `counts` as a single deterministic line:
/// `refusals=<n> lessons=<n> gated_out=<n> clean=<true|false>`, where
/// `clean` is [`TournamentCounts::is_clean`]. There is no trailing
/// newline. Pure: identical counts render identically.
pub fn render_counts_text(counts: &TournamentCounts) -> String {
    format!(
        "refusals={} lessons={} gated_out={} clean={}",
        counts.refusals,
        counts.lessons,
        counts.gated_out,
        counts.is_clean()
    )
}

/// Render `outcome` as the full deterministic text: the tournament text
/// ([`render_tournament_text`]) followed by a single `\n` and the counts
/// line ([`render_counts_text`] applied to [`outcome_counts`]).
///
/// This is pure composition: no formatting is duplicated. There is one
/// separator newline between the two parts and no trailing newline.
/// Pure: identical outcomes render identically.
pub fn render_full_text(outcome: &TournamentOutcome) -> String {
    format!(
        "{}\n{}",
        render_tournament_text(outcome),
        render_counts_text(&outcome_counts(outcome))
    )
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

/// Break `entrants` down into gated-out branches and the elected winner
/// using only [`TournamentOutcome`]'s recorded [`Knockout`]/
/// [`LoserLesson`] `failed_gates` and [`ElectionOutcome`] fields. Pure:
/// no I/O, no clock, identical inputs give identical output.
///
/// A branch is gated out when the outcome records non-empty
/// `failed_gates` for it. The winner is `Some` only for
/// [`ElectionOutcome::Winner`]; a tie or a no-winner round yields `None`.
/// Branches are emitted in `entrants` input order and deduplicated.
pub fn entrant_breakdown(entrants: &[Entrant], outcome: &TournamentOutcome) -> EntrantBreakdown {
    let winner = match &outcome.election {
        ElectionOutcome::Winner(winner) => Some(winner.branch.clone()),
        ElectionOutcome::NeedsRound2(_) | ElectionOutcome::NoWinner { .. } => None,
    };

    let mut gated_branches: Vec<&str> = Vec::new();
    if let ElectionOutcome::NoWinner { knockouts } = &outcome.election {
        for knockout in knockouts {
            if !knockout.failed_gates.is_empty() {
                gated_branches.push(knockout.branch.as_str());
            }
        }
    }
    for lesson in &outcome.lessons {
        if !lesson.failed_gates.is_empty() {
            gated_branches.push(lesson.branch.as_str());
        }
    }
    gated_branches.sort_unstable();
    gated_branches.dedup();

    let mut gated_out: Vec<String> = entrants
        .iter()
        .filter(|entrant| {
            gated_branches
                .binary_search(&entrant.branch.as_str())
                .is_ok()
        })
        .map(|entrant| entrant.branch.clone())
        .collect();
    gated_out.dedup();

    EntrantBreakdown { gated_out, winner }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entrant(branch: &str) -> Entrant {
        Entrant {
            branch: branch.to_string(),
            verifier_hash: "pin-1".to_string(),
        }
    }

    fn passing(quality: &[(&str, f64, f64)]) -> Scorecard {
        let mut card = Scorecard::new().with_gate(GATE_VERIFIER, GateResult::Pass);
        for &(name, value, weight) in quality {
            card = card.with_quality(name, value, weight);
        }
        card
    }

    fn row(branch: &str, scorecard: Scorecard) -> ScoredEntrant {
        ScoredEntrant {
            entrant: entrant(branch),
            scorecard,
        }
    }

    #[test]
    fn hard_gate_knocks_out_high_scorer_before_scoring() {
        let policy = ElectionPolicy::default();
        let scored = vec![
            row(
                "flashy",
                Scorecard::new()
                    .with_gate(GATE_VERIFIER, GateResult::Fail)
                    .with_quality("bench", 1.0, 1.0),
            ),
            row("steady", passing(&[("bench", 0.2, 1.0)])),
        ];
        assert_eq!(
            elect_winner(&scored, &policy),
            ElectionOutcome::Winner(Winner {
                branch: "steady".to_string(),
                total: 0.2,
                margin: None,
            })
        );
    }

    #[test]
    fn verifier_pin_mismatch_knocks_out_as_tamper() {
        let policy = ElectionPolicy {
            expected_verifier_hash: Some("pin-1".to_string()),
            ..ElectionPolicy::default()
        };
        let mut mismatched = entrant("sneaky");
        mismatched.verifier_hash = "pin-other".to_string();
        let scored = vec![ScoredEntrant {
            entrant: mismatched,
            scorecard: passing(&[("bench", 1.0, 1.0)]),
        }];
        assert_eq!(
            elect_winner(&scored, &policy),
            ElectionOutcome::NoWinner {
                knockouts: vec![Knockout {
                    branch: "sneaky".to_string(),
                    failed_gates: vec![GATE_NO_TAMPER.to_string()],
                }],
            }
        );
    }

    #[test]
    fn missing_required_gate_and_empty_card_knock_out() {
        let policy = ElectionPolicy {
            required_gates: vec![GATE_VERIFIER.to_string(), GATE_BUDGET.to_string()],
            ..ElectionPolicy::default()
        };
        let scored = vec![
            row("no-budget-gate", passing(&[("bench", 1.0, 1.0)])),
            row("empty", Scorecard::new()),
        ];
        match elect_winner(&scored, &policy) {
            ElectionOutcome::NoWinner { knockouts } => {
                assert_eq!(knockouts.len(), 2);
                assert_eq!(knockouts[0].failed_gates, vec![GATE_BUDGET.to_string()]);
                assert!(
                    knockouts[1]
                        .failed_gates
                        .contains(&GATE_EVIDENCE.to_string())
                );
                assert!(
                    knockouts[1]
                        .failed_gates
                        .contains(&GATE_VERIFIER.to_string())
                );
            }
            other => panic!("expected NoWinner, got {other:?}"),
        }
    }

    #[test]
    fn advisory_weight_is_capped() {
        let policy = ElectionPolicy::default();
        // Raw total weight 101. Advisory raw weight 100 caps to 10% of
        // 101 = 10.1; the bench weight 1 is under the 50% cap. Expected
        // total: (1.0 * 10.1 + 0.0 * 1.0) / 11.1.
        let card = passing(&[(ADVISORY_CRITERION, 1.0, 100.0), ("bench", 0.0, 1.0)]);
        let total = total_score(&card, &policy);
        assert!((total - 10.1 / 11.1).abs() < 1e-12, "total = {total}");
    }

    #[test]
    fn single_criterion_cap_still_yields_its_value() {
        let policy = ElectionPolicy::default();
        let card = passing(&[("bench", 0.8, 10.0)]);
        assert!((total_score(&card, &policy) - 0.8).abs() < 1e-12);
    }

    #[test]
    fn unusable_quality_inputs_are_ignored() {
        let policy = ElectionPolicy::default();
        let mut card = passing(&[("bench", 0.5, 1.0)]);
        card = card.with_quality("noise", f64::NAN, 1.0);
        card = card.with_quality("free", 1.0, 0.0);
        assert!((total_score(&card, &policy) - 0.5).abs() < 1e-12);
        assert_eq!(total_score(&Scorecard::new(), &policy), 0.0);
    }

    #[test]
    fn tie_needs_round_2() {
        let policy = ElectionPolicy {
            tie_margin: 0.05,
            ..ElectionPolicy::default()
        };
        let scored = vec![
            row("w1", passing(&[("bench", 0.5, 1.0)])),
            row("w2", passing(&[("bench", 0.5, 1.0)])),
        ];
        match elect_winner(&scored, &policy) {
            ElectionOutcome::NeedsRound2(tie) => {
                assert_eq!(tie.branches, vec!["w1".to_string(), "w2".to_string()]);
                assert_eq!(tie.totals.len(), 2);
                assert_eq!(tie.tie_margin, 0.05);
            }
            other => panic!("expected NeedsRound2, got {other:?}"),
        }
    }

    #[test]
    fn margin_must_exceed_tie_margin_strictly() {
        let scored = vec![
            row("lead", passing(&[("bench", 0.75, 1.0)])),
            row("chase", passing(&[("bench", 0.5, 1.0)])),
        ];
        let exact = ElectionPolicy {
            tie_margin: 0.25,
            ..ElectionPolicy::default()
        };
        assert!(matches!(
            elect_winner(&scored, &exact),
            ElectionOutcome::NeedsRound2(_)
        ));
        let under = ElectionPolicy {
            tie_margin: 0.24,
            ..ElectionPolicy::default()
        };
        assert_eq!(
            elect_winner(&scored, &under),
            ElectionOutcome::Winner(Winner {
                branch: "lead".to_string(),
                total: 0.75,
                margin: Some(0.25),
            })
        );
    }

    #[test]
    fn loser_lessons_stay_drafts_until_promoted() {
        let policy = ElectionPolicy::default();
        let scored = vec![
            row("winner", passing(&[("bench", 0.9, 1.0)])),
            row(
                "tampered",
                Scorecard::new().with_gate(GATE_VERIFIER, GateResult::Fail),
            ),
            row("eligible-loser", passing(&[("bench", 0.1, 1.0)])),
        ];
        let outcome = elect_winner(&scored, &policy);
        let mut lessons = draft_loser_lessons(&scored, &policy, &outcome);
        assert_eq!(lessons.len(), 2);
        assert_eq!(lessons[0].branch, "tampered");
        assert_eq!(lessons[0].kind, LessonKind::Gotcha);
        assert_eq!(lessons[0].total, None);
        assert_eq!(lessons[1].branch, "eligible-loser");
        assert_eq!(lessons[1].kind, LessonKind::Lesson);
        assert_eq!(lessons[1].total, Some(0.1));
        for lesson in &lessons {
            assert_eq!(lesson.state, LessonState::Draft);
            assert!(!lesson.is_injectable());
            assert!(lesson.evidence_ref.contains("verifier=pin-1"));
        }
        lessons[0].promote();
        assert!(lessons[0].is_injectable());
        lessons[1].reject();
        assert_eq!(lessons[1].state, LessonState::Rejected);
        assert!(!lessons[1].is_injectable());
    }

    fn entrant_with_pin(branch: &str, pin: &str) -> Entrant {
        Entrant {
            branch: branch.to_string(),
            verifier_hash: pin.to_string(),
        }
    }

    #[test]
    fn tamper_entrant_is_refused_and_excluded_from_election() {
        let policy = ElectionPolicy {
            expected_verifier_hash: Some("pin-1".to_string()),
            ..ElectionPolicy::default()
        };
        let entrants = vec![
            entrant_with_pin("clean", "pin-1"),
            entrant_with_pin("sneaky", "pin-other"),
        ];
        let scorecards = vec![
            passing(&[("bench", 0.2, 1.0)]),
            passing(&[("bench", 1.0, 1.0)]),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        // The tamper entrant outscores the clean one but is knocked out,
        // leaving the clean entrant as sole survivor.
        assert_eq!(
            outcome.election,
            ElectionOutcome::Winner(Winner {
                branch: "clean".to_string(),
                total: 0.2,
                margin: None,
            })
        );
        assert_eq!(
            outcome.refusals,
            vec![TamperRefusal {
                branch: "sneaky".to_string(),
                expected_verifier_hash: "pin-1".to_string(),
                actual_verifier_hash: "pin-other".to_string(),
            }]
        );
        // Refused is gated out, so exactly one draft lesson: a gotcha.
        assert_eq!(outcome.lessons.len(), 1);
        assert_eq!(outcome.lessons[0].branch, "sneaky");
        assert_eq!(outcome.lessons[0].kind, LessonKind::Gotcha);
        assert_eq!(outcome.lessons[0].state, LessonState::Draft);
        assert_eq!(
            outcome.lessons[0].failed_gates,
            vec![GATE_NO_TAMPER.to_string()]
        );
    }

    #[test]
    fn tie_outcome_passes_through_from_election() {
        let policy = ElectionPolicy {
            expected_verifier_hash: Some("pin-1".to_string()),
            tie_margin: 0.05,
            ..ElectionPolicy::default()
        };
        let entrants = vec![entrant("w1"), entrant("w2")];
        let scorecards = vec![
            passing(&[("bench", 0.5, 1.0)]),
            passing(&[("bench", 0.5, 1.0)]),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        let expected_rows: Vec<ScoredEntrant> = entrants
            .iter()
            .cloned()
            .zip(scorecards.iter().cloned())
            .map(|(entrant, scorecard)| ScoredEntrant { entrant, scorecard })
            .collect();
        assert_eq!(outcome.election, elect_winner(&expected_rows, &policy));
        match &outcome.election {
            ElectionOutcome::NeedsRound2(tie) => {
                assert_eq!(tie.branches, vec!["w1".to_string(), "w2".to_string()]);
            }
            other => panic!("expected NeedsRound2, got {other:?}"),
        }
        assert!(outcome.refusals.is_empty());
        // Tied survivors are not gated out, so no lessons are retained.
        assert!(outcome.lessons.is_empty());
    }

    #[test]
    fn lessons_are_drafted_only_for_gated_out_entrants() {
        let policy = ElectionPolicy {
            expected_verifier_hash: Some("pin-1".to_string()),
            ..ElectionPolicy::default()
        };
        let entrants = vec![
            entrant("winner"),
            entrant("eligible-loser"),
            entrant("broken"),
        ];
        let scorecards = vec![
            passing(&[("bench", 0.9, 1.0)]),
            passing(&[("bench", 0.1, 1.0)]),
            Scorecard::new().with_gate(GATE_VERIFIER, GateResult::Fail),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        assert_eq!(
            outcome.election,
            ElectionOutcome::Winner(Winner {
                branch: "winner".to_string(),
                total: 0.9,
                margin: Some(0.8),
            })
        );
        assert!(outcome.refusals.is_empty());
        assert_eq!(outcome.lessons.len(), 1);
        let lesson = &outcome.lessons[0];
        assert_eq!(lesson.branch, "broken");
        assert_eq!(lesson.kind, LessonKind::Gotcha);
        assert_eq!(lesson.state, LessonState::Draft);
        assert_eq!(lesson.total, None);
        assert_eq!(lesson.failed_gates, vec![GATE_VERIFIER.to_string()]);
    }

    #[test]
    fn missing_scorecard_is_fail_closed_and_unpinned_records_no_refusal() {
        let policy = ElectionPolicy::default();
        let entrants = vec![entrant("unscored")];
        let outcome = run_tournament(&entrants, &[], &policy);
        match &outcome.election {
            ElectionOutcome::NoWinner { knockouts } => {
                assert_eq!(knockouts.len(), 1);
                assert_eq!(knockouts[0].branch, "unscored");
                assert!(
                    knockouts[0]
                        .failed_gates
                        .contains(&GATE_EVIDENCE.to_string())
                );
            }
            other => panic!("expected NoWinner, got {other:?}"),
        }
        assert!(outcome.refusals.is_empty());
        assert_eq!(outcome.lessons.len(), 1);
        assert_eq!(outcome.lessons[0].branch, "unscored");
    }

    #[test]
    fn render_tournament_text_matches_winner_refusal_fixture_exactly() {
        let policy = ElectionPolicy {
            expected_verifier_hash: Some("pin-1".to_string()),
            ..ElectionPolicy::default()
        };
        let entrants = vec![
            entrant_with_pin("clean", "pin-1"),
            entrant_with_pin("sneaky", "pin-other"),
        ];
        let scorecards = vec![
            passing(&[("bench", 0.2, 1.0)]),
            passing(&[("bench", 1.0, 1.0)]),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        assert_eq!(
            render_tournament_text(&outcome),
            "winner: clean\nrefusal sneaky expected=pin-1 actual=pin-other\nlesson sneaky no_tamper"
        );
    }

    #[test]
    fn render_tournament_text_matches_tie_fixture_exactly() {
        let policy = ElectionPolicy {
            expected_verifier_hash: Some("pin-1".to_string()),
            tie_margin: 0.05,
            ..ElectionPolicy::default()
        };
        let entrants = vec![entrant("w1"), entrant("w2")];
        let scorecards = vec![
            passing(&[("bench", 0.5, 1.0)]),
            passing(&[("bench", 0.5, 1.0)]),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        assert_eq!(render_tournament_text(&outcome), "needs round 2: w1, w2");
    }

    #[test]
    fn render_tournament_text_matches_no_winner_fixture_exactly() {
        let policy = ElectionPolicy::default();
        let entrants = vec![entrant("broken-a"), entrant("broken-b")];
        let scorecards = vec![
            Scorecard::new().with_gate(GATE_VERIFIER, GateResult::Fail),
            Scorecard::new().with_gate(GATE_VERIFIER, GateResult::Fail),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        assert_eq!(
            render_tournament_text(&outcome),
            "no winner (2 gated out)\nlesson broken-a verifier\nlesson broken-b verifier"
        );
    }

    #[test]
    fn outcome_counts_for_winner_report_no_gated_out() {
        let policy = ElectionPolicy::default();
        let entrants = vec![entrant("winner"), entrant("broken")];
        let scorecards = vec![
            passing(&[("bench", 0.9, 1.0)]),
            Scorecard::new().with_gate(GATE_VERIFIER, GateResult::Fail),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        assert!(matches!(outcome.election, ElectionOutcome::Winner(_)));
        // The gated-out loser retains a lesson, but a Winner carries no
        // knockout list, so gated_out stays 0.
        assert_eq!(
            outcome_counts(&outcome),
            TournamentCounts {
                refusals: 0,
                lessons: 1,
                gated_out: 0,
            }
        );
        assert!(outcome_counts(&outcome).is_clean());
    }

    #[test]
    fn outcome_counts_for_no_winner_report_gated_out() {
        let policy = ElectionPolicy::default();
        let entrants = vec![entrant("broken-a"), entrant("broken-b")];
        let scorecards = vec![
            Scorecard::new().with_gate(GATE_VERIFIER, GateResult::Fail),
            Scorecard::new().with_gate(GATE_VERIFIER, GateResult::Fail),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        assert!(matches!(outcome.election, ElectionOutcome::NoWinner { .. }));
        assert_eq!(
            outcome_counts(&outcome),
            TournamentCounts {
                refusals: 0,
                lessons: 2,
                gated_out: 2,
            }
        );
        // No refusals were recorded, so the round is clean even though
        // nobody won.
        assert!(outcome_counts(&outcome).is_clean());
    }

    #[test]
    fn outcome_counts_count_refusals() {
        let policy = ElectionPolicy {
            expected_verifier_hash: Some("pin-1".to_string()),
            ..ElectionPolicy::default()
        };
        let entrants = vec![
            entrant_with_pin("clean", "pin-1"),
            entrant_with_pin("sneaky", "pin-other"),
        ];
        let scorecards = vec![
            passing(&[("bench", 0.2, 1.0)]),
            passing(&[("bench", 1.0, 1.0)]),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        let counts = outcome_counts(&outcome);
        assert_eq!(
            counts,
            TournamentCounts {
                refusals: 1,
                lessons: 1,
                gated_out: 0,
            }
        );
        assert!(!counts.is_clean());
    }

    #[test]
    fn outcome_counts_for_round_two_report_no_gated_out() {
        let policy = ElectionPolicy {
            tie_margin: 0.05,
            ..ElectionPolicy::default()
        };
        let entrants = vec![entrant("w1"), entrant("w2")];
        let scorecards = vec![
            passing(&[("bench", 0.5, 1.0)]),
            passing(&[("bench", 0.5, 1.0)]),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        assert!(matches!(outcome.election, ElectionOutcome::NeedsRound2(_)));
        assert_eq!(
            outcome_counts(&outcome),
            TournamentCounts {
                refusals: 0,
                lessons: 0,
                gated_out: 0,
            }
        );
    }

    #[test]
    fn tournament_counts_is_clean_iff_no_refusals() {
        assert!(
            TournamentCounts {
                refusals: 0,
                lessons: 3,
                gated_out: 2,
            }
            .is_clean()
        );
        assert!(
            !TournamentCounts {
                refusals: 1,
                lessons: 0,
                gated_out: 0,
            }
            .is_clean()
        );
        assert!(TournamentCounts::default().is_clean());
    }

    #[test]
    fn render_counts_text_clean_exact() {
        let counts = TournamentCounts {
            refusals: 0,
            lessons: 2,
            gated_out: 1,
        };
        assert_eq!(
            render_counts_text(&counts),
            "refusals=0 lessons=2 gated_out=1 clean=true"
        );
    }

    #[test]
    fn render_counts_text_dirty_exact() {
        let counts = TournamentCounts {
            refusals: 1,
            lessons: 1,
            gated_out: 0,
        };
        assert_eq!(
            render_counts_text(&counts),
            "refusals=1 lessons=1 gated_out=0 clean=false"
        );
    }

    #[test]
    fn render_counts_text_zero_exact() {
        assert_eq!(
            render_counts_text(&TournamentCounts::default()),
            "refusals=0 lessons=0 gated_out=0 clean=true"
        );
    }

    #[test]
    fn render_full_text_matches_winner_fixture_exactly() {
        let policy = ElectionPolicy {
            expected_verifier_hash: Some("pin-1".to_string()),
            ..ElectionPolicy::default()
        };
        let entrants = vec![
            entrant_with_pin("clean", "pin-1"),
            entrant_with_pin("sneaky", "pin-other"),
        ];
        let scorecards = vec![
            passing(&[("bench", 0.2, 1.0)]),
            passing(&[("bench", 1.0, 1.0)]),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        assert_eq!(
            render_full_text(&outcome),
            "winner: clean\nrefusal sneaky expected=pin-1 actual=pin-other\nlesson sneaky no_tamper\nrefusals=1 lessons=1 gated_out=0 clean=false"
        );
    }

    #[test]
    fn render_full_text_matches_tie_fixture_exactly() {
        let policy = ElectionPolicy {
            expected_verifier_hash: Some("pin-1".to_string()),
            tie_margin: 0.05,
            ..ElectionPolicy::default()
        };
        let entrants = vec![entrant("w1"), entrant("w2")];
        let scorecards = vec![
            passing(&[("bench", 0.5, 1.0)]),
            passing(&[("bench", 0.5, 1.0)]),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        assert_eq!(
            render_full_text(&outcome),
            "needs round 2: w1, w2\nrefusals=0 lessons=0 gated_out=0 clean=true"
        );
    }

    #[test]
    fn entrant_breakdown_reports_winner_and_gated_out() {
        let policy = ElectionPolicy::default();
        let entrants = vec![entrant("winner"), entrant("broken")];
        let scorecards = vec![
            passing(&[("bench", 0.9, 1.0)]),
            Scorecard::new().with_gate(GATE_VERIFIER, GateResult::Fail),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        assert_eq!(
            entrant_breakdown(&entrants, &outcome),
            EntrantBreakdown {
                gated_out: vec!["broken".to_string()],
                winner: Some("winner".to_string()),
            }
        );
    }

    #[test]
    fn entrant_breakdown_tie_has_no_winner_and_no_gated_out() {
        let policy = ElectionPolicy {
            tie_margin: 0.05,
            ..ElectionPolicy::default()
        };
        let entrants = vec![entrant("w1"), entrant("w2")];
        let scorecards = vec![
            passing(&[("bench", 0.5, 1.0)]),
            passing(&[("bench", 0.5, 1.0)]),
        ];
        let outcome = run_tournament(&entrants, &scorecards, &policy);
        assert_eq!(
            entrant_breakdown(&entrants, &outcome),
            EntrantBreakdown {
                gated_out: Vec::new(),
                winner: None,
            }
        );
    }

    #[test]
    fn entrant_breakdown_empty_is_default() {
        let outcome = run_tournament(&[], &[], &ElectionPolicy::default());
        assert_eq!(
            entrant_breakdown(&[], &outcome),
            EntrantBreakdown::default()
        );
    }
}
