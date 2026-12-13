//! Honest rendering of benchmark numbers.
//!
//! A figure is publishable only when the reader can see what it rests on: the
//! denominator, an interval with its method, the dataset (version, variant,
//! size), the scorer/judge version, the provenance (self-measured vs
//! independently reproduced, seed, date) and the metric definition. This
//! module is deliberately `std`-only and free of I/O: it turns an
//! [`Observation`] into a multi-line label or refuses to say anything at all.
//!
//! The rules enforced here, from `docs/research/cli-theme-and-design-2026-11-23.md`:
//!
//! * `n` is shown as `solved/total`, never as a bare percentage.
//! * A point estimate alone is not publishable — an interval and its method are
//!   required.
//! * Statistical ties are one tier; no `#1`/`#2` ordinal rank is ever emitted.
//! * A missing (or incomplete) baseline produces no comparison line at all,
//!   never a fabricated `Δ +0%`.
//! * Zero errors in `n` trials support at most `3/n` error rate at 95%
//!   confidence ([`reliability_ceiling`]); a clean run is not "100% reliable".

/// One benchmark figure together with everything needed to read it honestly.
///
/// `dataset`, `scorer` and `metric` are free-form because the exact version,
/// variant and cut are dataset-specific: put all of those parts in the string
/// (e.g. `LongMemEval-S v1.2 (500q)`). `provenance` must state whether the
/// figure was self-measured or independently reproduced; [`Observation::render`]
/// calls that out explicitly when it says "self-measured". `seed` is an
/// `Option` so a partially-built observation can exist, but rendering refuses
/// without it — a published seed is part of the provenance.
#[derive(Debug, Clone, PartialEq)]
pub struct Observation {
    /// Number of successfully solved trials.
    pub solved: usize,
    /// Number of trials attempted; must be greater than zero.
    pub total: usize,
    /// Interval (lower, upper) for the estimate; required to publish.
    pub ci: Option<(f64, f64)>,
    /// Named interval method, e.g. "bootstrap percentile, 95%".
    pub ci_method: &'static str,
    /// Dataset name, version, variant and size.
    pub dataset: String,
    /// Scorer or judge name and version.
    pub scorer: String,
    /// "self-measured ..." or "independently reproduced ...".
    pub provenance: String,
    /// Random seed used for the run; required to publish.
    pub seed: Option<u64>,
    /// ISO-8601 date the figure was observed.
    pub observed_at: String,
    /// Metric definition (P75 vs mean, window, strict vs lenient).
    pub metric: String,
}

impl Observation {
    /// Every field that must be present before a figure may be published.
    ///
    /// Returned as a list so a refusal can name what was missing instead of
    /// silently dropping the figure.
    fn validation_errors(&self) -> Vec<&'static str> {
        let mut errors = Vec::new();

        if self.total == 0 {
            errors.push("total (must be > 0)");
        }
        if self.solved > self.total {
            errors.push("solved (must not exceed total)");
        }
        match self.ci {
            Some((lo, hi)) if lo.is_finite() && hi.is_finite() && lo <= hi => {}
            Some(_) => errors.push("finite CI with lower bound <= upper bound"),
            None => errors.push("CI (a bare point estimate is never publishable)"),
        }
        if self.ci_method.trim().is_empty() {
            errors.push("CI method");
        }
        if self.dataset.trim().is_empty() {
            errors.push("dataset version/variant/size");
        }
        if self.scorer.trim().is_empty() {
            errors.push("scorer/judge version");
        }
        if self.provenance.trim().is_empty() {
            errors.push("provenance");
        }
        if self.seed.is_none() {
            errors.push("seed");
        }
        if self.observed_at.trim().is_empty() {
            errors.push("observed date");
        }
        if self.metric.trim().is_empty() {
            errors.push("metric definition");
        }

        errors
    }

    fn provenance_class(&self) -> &'static str {
        let text = self.provenance.to_ascii_lowercase();
        if text.contains("self-measured") || text.contains("self measured") {
            // Deliberately loud: a self-measured number must never be read as
            // an independent reproduction of it.
            "SELF-MEASURED (not independently reproduced)"
        } else if text.contains("independent") {
            "INDEPENDENTLY REPRODUCED"
        } else {
            "PROVENANCE UNCLASSIFIED — verify before publishing"
        }
    }

    /// Render the honest multi-line label, or a refusal naming the missing data.
    ///
    /// A refusal is returned as text (rather than panicking or emitting an
    /// empty label) so a caller can show it directly: no half-labelled figure
    /// ever reaches a reader.
    pub fn render(&self) -> String {
        let errors = self.validation_errors();
        if !errors.is_empty() {
            return format!(
                "REFUSED — benchmark figure withheld; missing or invalid: {}.",
                errors.join(", ")
            );
        }

        let (lo, hi) = self
            .ci
            .expect("validation_errors guarantees a valid interval");
        let seed = self.seed.expect("validation_errors guarantees a seed");
        let solved = self.solved;
        let total = self.total;
        let ceiling = reliability_ceiling(total);

        let mut lines = Vec::with_capacity(8);
        lines.push("mn benchmark observation".to_owned());
        lines.push(format!("result: {solved}/{total} solved"));
        lines.push(format!(
            "interval: [{}, {}] ({})",
            format_number(lo),
            format_number(hi),
            self.ci_method
        ));
        lines.push(format!(
            "dataset (version, variant, size): {}",
            self.dataset
        ));
        lines.push(format!("scorer/judge (version): {}", self.scorer));
        lines.push(format!("metric (definition): {}", self.metric));
        lines.push(format!(
            "provenance: {} | {} | seed {seed} | observed {}",
            self.provenance_class(),
            self.provenance,
            self.observed_at
        ));
        if solved == total {
            lines.push(format!(
                "caveat: 0 errors in {total} trials supports at most {} error rate \
                 (rule of three, 3/{total}, 95% confidence)",
                format_number(ceiling)
            ));
        }
        // No ordinal rank ("#1", "best-in-class") is emitted: only a paired
        // test with a named anchor can support one, and this module has neither.
        lines.join("\n")
    }

    /// Short `solved/total` token used by the comparison line.
    fn count_label(&self) -> String {
        let solved = self.solved;
        let total = self.total;
        format!("{solved}/{total}")
    }
}

/// Upper bound on the error rate supported by zero errors in `trials` trials.
///
/// The rule of three gives roughly `3/n` at 95% confidence: 10 clean trials
/// still permit a 0.30 (30%) error rate. The result is capped at 1.0 because a
/// rate cannot exceed certainty, and zero trials support no bound better than
/// that.
pub fn reliability_ceiling(trials: usize) -> f64 {
    if trials == 0 {
        return 1.0;
    }
    (3.0 / trials as f64).min(1.0)
}

/// Whether two observations' intervals overlap and therefore form one tier.
///
/// Touching endpoints count as overlap. An absent or malformed interval makes
/// the observations incomparable, which is reported as "not tiered" rather
/// than as a confident ranking.
pub fn is_tiered(a: &Observation, b: &Observation) -> bool {
    let (Some((a_lo, a_hi)), Some((b_lo, b_hi))) = (a.ci, b.ci) else {
        return false;
    };
    let valid = |lo: f64, hi: f64| lo.is_finite() && hi.is_finite() && lo <= hi;
    if !valid(a_lo, a_hi) || !valid(b_lo, b_hi) {
        return false;
    }
    a_lo <= b_hi && b_lo <= a_hi
}

/// An honest comparison line, or `None` when there is no usable baseline.
///
/// `None` covers both "no baseline supplied" and "baseline is incomplete": in
/// either case the line is omitted entirely rather than shown as a fabricated
/// `Δ +0%`. A statistical tie is reported as one tier with no ordinal rank.
pub fn comparison(a: Option<&Observation>, b: &Observation) -> Option<String> {
    let baseline = a?;
    if !baseline.validation_errors().is_empty() || !b.validation_errors().is_empty() {
        return None;
    }

    let tied = is_tiered(baseline, b);
    let candidate = b.count_label();
    let baseline = baseline.count_label();
    if tied {
        return Some(format!(
            "comparison: {candidate} vs baseline {baseline} — CIs overlap; one tier (no ordinal rank)"
        ));
    }

    Some(format!(
        "comparison: {candidate} vs baseline {baseline} — CIs do not overlap; not a statistical tie"
    ))
}

/// The real unsolved-trial count: `total - solved`, saturating at zero.
///
/// Pure and deterministic: no I/O, clock or global state is read, so the same
/// observation always yields the same count, and nothing is invented. This is
/// the single definition of "errors" in this module: [`summary_line`] prints it
/// as its `unsolved=` figure and [`is_clean`] tests it against zero, so the two
/// can never drift. Saturating subtraction keeps a malformed row with
/// `solved > total` at zero instead of wrapping into a fabricated positive
/// count.
pub fn unsolved_count(observation: &Observation) -> usize {
    observation.total.saturating_sub(observation.solved)
}

/// A compact one-line summary drawn entirely from an observation's own fields.
///
/// Pure and deterministic: no I/O, clock or global state is read, so the same
/// observation always renders the same single line, with no trailing newline.
/// Nothing is invented: an absent seed reads as `seed=?`, never `seed=0`.
/// The `unsolved=` figure comes from [`unsolved_count`], so a malformed row
/// with `solved > total` reads as `unsolved=0` instead of wrapping.
pub fn summary_line(obs: &Observation) -> String {
    let unsolved = unsolved_count(obs);
    let seed = match obs.seed {
        Some(seed) => seed.to_string(),
        None => "?".to_owned(),
    };
    format!(
        "mn benchmark {} {} solved unsolved={} seed={} ({})",
        obs.dataset,
        obs.count_label(),
        unsolved,
        seed,
        obs.ci_method
    )
}

/// The dataset label for an observation, echoed verbatim from the field.
///
/// Pure and deterministic: the dataset is read as-is, never invented,
/// normalised or trimmed. A missing (empty or whitespace-only) dataset reads
/// as `unknown` rather than an empty label or a guessed name — matching
/// [`Observation::validation_errors`], which treats a trimmed-empty dataset as
/// absent. `unknown` is a sentinel for missing data, never a dataset name.
pub fn dataset_label(observation: &Observation) -> String {
    if observation.dataset.trim().is_empty() {
        "unknown".to_owned()
    } else {
        observation.dataset.clone()
    }
}

/// The run's seed echoed as a base-10 (decimal) string, or `unknown` if absent.
///
/// Pure and deterministic: the seed is read as-is from the field; no I/O, clock
/// or global state is touched and nothing is invented. An absent seed reads as
/// the `unknown` sentinel, matching [`Observation::validation_errors`], which
/// treats `seed: None` as missing. Presence is decided by the `Option`, not the
/// value: `Some(0)` is a real seed and reads as `0`, never `unknown`, and no
/// zero is substituted for a missing seed. `unknown` is a sentinel for missing
/// data, never a seed value.
pub fn seed_label(observation: &Observation) -> String {
    match observation.seed {
        Some(seed) => seed.to_string(),
        None => "unknown".to_owned(),
    }
}

/// The named interval method for an observation, echoed verbatim from the field.
///
/// Pure and deterministic: the method is read as-is, never invented,
/// normalised or trimmed. A missing (empty or whitespace-only) method reads
/// as `unknown` rather than an empty label or a guessed method — matching
/// [`Observation::validation_errors`], which treats a trimmed-empty `ci_method`
/// as absent. `unknown` is a sentinel for missing data, never a method name.
pub fn ci_method_label(observation: &Observation) -> String {
    if observation.ci_method.trim().is_empty() {
        "unknown".to_owned()
    } else {
        observation.ci_method.to_owned()
    }
}

/// Whether the observation records zero errors: every attempted trial solved.
///
/// Pure and deterministic: no I/O, clock or global state is read, so the same
/// observation always yields the same answer. "Errors" means the real
/// unsolved-trial count from [`unsolved_count`] — the same figure
/// [`summary_line`] prints as `unsolved=`. A run is clean iff that count is
/// zero. Saturating subtraction keeps a malformed row with `solved > total` at
/// zero errors — matching the `unsolved=0` [`summary_line`] reports — instead
/// of wrapping into a fabricated positive error count.
pub fn is_clean(observation: &Observation) -> bool {
    unsolved_count(observation) == 0
}

/// The total number of trials across every observation, summed with saturation.
///
/// Pure and deterministic: only each real `observation.total` is read — no I/O,
/// clock or global state is touched, and nothing is invented (a row contributes
/// its recorded `total` verbatim, even when other fields are malformed). Every
/// addition saturates at [`usize::MAX`] rather than wrapping, so an overflowing
/// sum reports the largest representable count instead of a fabricated small
/// one. An empty slice sums to zero.
pub fn total_cases(observations: &[Observation]) -> usize {
    observations.iter().fold(0usize, |sum, observation| {
        sum.saturating_add(observation.total)
    })
}

/// The total number of solved trials across every observation, summed with saturation.
///
/// Pure and deterministic: only each real `observation.solved` is read — no I/O,
/// clock or global state is touched, and nothing is invented (a row contributes
/// its recorded `solved` verbatim, even when other fields are malformed). Every
/// addition saturates at [`usize::MAX`] rather than wrapping, so an overflowing
/// sum reports the largest representable count instead of a fabricated small
/// one. An empty slice sums to zero.
pub fn total_solved(observations: &[Observation]) -> usize {
    observations.iter().fold(0usize, |sum, observation| {
        sum.saturating_add(observation.solved)
    })
}

/// The total number of attempted trials across every observation.
///
/// "Attempted" and "cases" name the same recorded `observation.total`, so this
/// is exactly [`total_cases`] — a pure composition of that helper, not a second
/// summation. No I/O, clock or global state is touched and nothing is invented:
/// every caller gets the very figure [`total_cases`] already reports, so the two
/// can never drift. The sum saturates at [`usize::MAX`] just as [`total_cases`]
/// does, and an empty slice yields zero.
pub fn total_attempted(observations: &[Observation]) -> usize {
    total_cases(observations)
}

/// The integer mean attempted-trial count across every observation.
///
/// Pure and deterministic: the numerator is exactly [`total_attempted`] — no
/// second summation, no I/O, clock, global state or floating-point arithmetic —
/// divided by the number of observations with integer (truncating) division. An
/// empty slice has no mean and yields zero instead of dividing by zero. Because
/// the numerator saturates at [`usize::MAX`] in [`total_attempted`], an
/// overflowing sum reports the mean of that saturated count rather than a
/// wrapped or invented one.
pub fn average_attempted(observations: &[Observation]) -> usize {
    if observations.is_empty() {
        return 0;
    }
    total_attempted(observations) / observations.len()
}

/// The integer mean solved-trial count across every observation.
///
/// Pure and deterministic: the numerator is exactly [`total_solved`] — no
/// second summation, no I/O, clock, global state or floating-point arithmetic —
/// divided by the number of observations with integer (truncating) division. An
/// empty slice has no mean and yields zero instead of dividing by zero. Because
/// the numerator saturates at [`usize::MAX`] in [`total_solved`], an overflowing
/// sum reports the mean of that saturated count rather than a wrapped or
/// invented one.
pub fn average_solved(observations: &[Observation]) -> usize {
    if observations.is_empty() {
        return 0;
    }
    total_solved(observations) / observations.len()
}

/// The inclusive `(minimum, maximum)` of the real `observation.total` values.
///
/// Pure and deterministic: only each real `observation.total` is read — no I/O,
/// clock, global state or floating-point arithmetic is touched, and nothing is
/// invented (a row contributes its recorded `total` verbatim, even when other
/// fields are malformed). No addition is performed, so saturating arithmetic is
/// unnecessary — both extremes are always real recorded values. An empty slice
/// has no extremes and yields `(0, 0)` rather than a sentinel from an invented
/// row.
pub fn attempted_range(observations: &[Observation]) -> (usize, usize) {
    let Some(first) = observations.first() else {
        return (0, 0);
    };
    let mut min_total = first.total;
    let mut max_total = first.total;
    for observation in &observations[1..] {
        min_total = min_total.min(observation.total);
        max_total = max_total.max(observation.total);
    }
    (min_total, max_total)
}

/// The solved-trial rate as an integer percentage across every observation.
///
/// Pure and deterministic: the numerator is exactly [`total_solved`] and the
/// denominator is exactly [`total_attempted`] — no second summation, no I/O,
/// clock, global state or floating-point arithmetic. Both counts are widened
/// to `u128` before multiplying by 100, so even a saturated [`usize::MAX`]
/// numerator cannot overflow; the truncating integer division then yields a
/// whole-number percent in `0..=100`. An empty slice (or any slice whose
/// attempted count is zero) yields zero instead of dividing by zero. A
/// malformed slice whose solved count exceeds its attempted count is clamped
/// to 100 rather than reporting an impossible rate.
pub fn solved_rate(observations: &[Observation]) -> u32 {
    let solved = total_solved(observations) as u128;
    let attempted = total_attempted(observations) as u128;
    if attempted == 0 {
        return 0;
    }
    (solved * 100 / attempted).min(100) as u32
}

/// The failure rate as an integer percentage: the complement of [`solved_rate`].
///
/// Pure and deterministic: this is exactly `100 - solved_rate(observations)` —
/// a composition of that helper, not a second rate recomputed from the raw
/// counts, so the two figures can never disagree. No I/O, clock, global state
/// or floating-point arithmetic is touched. [`solved_rate`] is clamped to
/// `0..=100`, so its complement is also in `0..=100` and cannot underflow; a
/// malformed slice whose solved count exceeds its attempted count is clamped
/// there to 100 and therefore reads as a 0% failure rate.
///
/// This is the complement of the *published* solved rate, not an independently
/// truncated failure count: where [`solved_rate`] truncates (`1/3` reads as 33),
/// this reads as 67 rather than 66. An empty slice has no denominator, so
/// [`solved_rate`] reports zero and this reads as 100 — the complement is
/// always taken of that reported figure, never of an invented denominator.
pub fn failure_rate(observations: &[Observation]) -> u32 {
    100 - solved_rate(observations)
}

/// The inclusive `(minimum, maximum)` of the real `observation.solved` values.
///
/// This is the solved-count counterpart of [`attempted_range`]: the same
/// extremes, but over each recorded `solved` rather than each recorded `total`.
/// Pure and deterministic: only each real `observation.solved` is read — no I/O,
/// clock, global state or floating-point arithmetic is touched, and nothing is
/// invented (a row contributes its recorded `solved` verbatim, even when other
/// fields are malformed, including a malformed `solved > total`). No addition is
/// performed, so saturating arithmetic is unnecessary — both extremes are
/// always real recorded values. An empty slice has no extremes and yields
/// `(0, 0)` rather than a sentinel from an invented row.
pub fn solved_spread(observations: &[Observation]) -> (usize, usize) {
    let Some(first) = observations.first() else {
        return (0, 0);
    };
    let mut min_solved = first.solved;
    let mut max_solved = first.solved;
    for observation in &observations[1..] {
        min_solved = min_solved.min(observation.solved);
        max_solved = max_solved.max(observation.solved);
    }
    (min_solved, max_solved)
}

/// The solved-count spread as an integer percentage of the largest attempted count.
///
/// Pure and deterministic: the numerator is exactly the difference between the
/// upper and lower extremes from [`solved_spread`], and the denominator is
/// exactly the upper extreme from [`attempted_range`] — no second scan, no I/O,
/// clock, global state or floating-point arithmetic. Both extremes are widened
/// to `u128` before multiplying by 100, so even a saturated [`usize::MAX`]
/// extreme cannot overflow; the truncating integer division then yields a
/// whole-number percent in `0..=100`. An empty slice (or any slice whose
/// largest attempted count is zero) yields zero instead of dividing by zero.
/// A malformed slice whose solved spread exceeds its largest attempted count
/// clamps to 100 rather than reporting an impossible rate.
pub fn solved_spread_rate(observations: &[Observation]) -> u32 {
    let (min_solved, max_solved) = solved_spread(observations);
    let (_, max_attempted) = attempted_range(observations);
    let spread = (max_solved as u128) - (min_solved as u128);
    let attempted = max_attempted as u128;
    if attempted == 0 {
        return 0;
    }
    (spread * 100 / attempted).min(100) as u32
}

/// The solved-count spread as an integer percentage of the total attempted count.
///
/// Pure and deterministic: the numerator is exactly the spread reported by
/// [`solved_spread`] (upper extreme minus lower extreme) and the denominator is
/// exactly [`total_attempted`] — no second scan, no I/O, clock, global state or
/// floating-point arithmetic. Both are widened to `u128` before multiplying by
/// 100, so even a saturated [`usize::MAX`] extreme cannot overflow; the
/// truncating integer division then yields a whole-number percent in `0..=100`.
/// An empty slice (or any slice whose attempted total is zero) yields zero
/// instead of dividing by zero. Unlike [`solved_spread_rate`], which divides by
/// the largest single attempted count, this divides by the summed attempted
/// total, so a spread can never read as a larger share than that total allows.
/// A malformed slice whose solved spread exceeds its attempted total clamps to
/// 100 rather than reporting an impossible rate.
pub fn spread_ratio(observations: &[Observation]) -> u32 {
    let (min_solved, max_solved) = solved_spread(observations);
    let spread = (max_solved as u128) - (min_solved as u128);
    let attempted = total_attempted(observations) as u128;
    if attempted == 0 {
        return 0;
    }
    (spread * 100 / attempted).min(100) as u32
}

/// The solved-count spread ratio as a three-way coverage label.
///
/// Pure and deterministic: this is exactly a classification of the percentage
/// [`spread_ratio`] reports — `none` at zero, `full` at 100 and `partial` for
/// every value in between — so the label can never disagree with that figure.
/// No I/O, clock, global state or new arithmetic is touched: the ratio is
/// widened to `u128`, truncated, zeroed on a zero denominator and clamped to
/// `0..=100` inside [`spread_ratio`]; this helper only maps that result to a
/// fixed token. The label is a `&'static str` with no newline or trailing
/// space: an empty slice reads as `none`, never an invented coverage class.
pub fn spread_label(observations: &[Observation]) -> &'static str {
    match spread_ratio(observations) {
        0 => "none",
        100 => "full",
        _ => "partial",
    }
}

/// The solved-count spread coverage mode, echoed from [`spread_label`].
///
/// Pure and deterministic: this is exactly `spread_label(observations)` — a
/// composition of that helper, not a second classification of the spread ratio.
/// No I/O, clock, global state or new arithmetic is touched and nothing is
/// invented: every caller gets the very three-way token [`spread_label`] already
/// reports, so the two can never drift. The mode is a `&'static str` with no
/// newline or trailing space: an empty slice reads as `none`, matching
/// [`spread_label`].
pub fn spread_mode(observations: &[Observation]) -> &'static str {
    spread_label(observations)
}

/// The solved-count spread coverage mode rendered as a single-line label.
///
/// Pure and deterministic: this is exactly
/// `format!("spread: {}", spread_mode(observations))` — a presentation of the
/// very three-way mode [`spread_mode`] reports, so the label can never disagree
/// with that token. No I/O, clock, global state or new arithmetic is touched:
/// the mode is the fixed `none`/`partial`/`full` token [`spread_mode`] derives
/// from [`spread_ratio`]; this helper only formats it. The label is a single
/// line with no trailing newline: an empty slice reads as `spread: none`,
/// never an invented coverage class.
pub fn render_spread_mode(observations: &[Observation]) -> String {
    format!("spread: {}", spread_mode(observations))
}

/// The solved-count spread ratio rendered as a whole-number percentage label.
///
/// Pure and deterministic: this is exactly
/// `format!("spread-ratio={}%", spread_ratio(observations))` — a presentation
/// of the very percentage [`spread_ratio`] reports, so the label can never
/// disagree with that figure. No I/O, clock, global state or new arithmetic is
/// touched: the percent is widened to `u128`, truncated, zeroed on a zero
/// denominator and clamped to `0..=100` inside [`spread_ratio`]; this helper
/// only formats it. The label is a single line with no trailing newline: an
/// empty slice reads as `spread-ratio=0%`, never an invented figure.
pub fn render_spread_ratio(observations: &[Observation]) -> String {
    format!("spread-ratio={}%", spread_ratio(observations))
}

/// The solved-count spread rate rendered as a whole-number percentage label.
///
/// Pure and deterministic: this is exactly
/// `format!("solved-spread-rate={}%", solved_spread_rate(observations))` — a
/// presentation of the very percentage [`solved_spread_rate`] reports, so the
/// label can never disagree with that figure. No I/O, clock, global state or
/// new arithmetic is touched: the percent is widened to `u128`, truncated,
/// zeroed on a zero denominator and clamped to `0..=100` inside
/// [`solved_spread_rate`]; this helper only formats it. The label is a single
/// line with no trailing newline: an empty slice reads as
/// `solved-spread-rate=0%`, never an invented figure.
pub fn render_solved_spread_rate(observations: &[Observation]) -> String {
    format!("solved-spread-rate={}%", solved_spread_rate(observations))
}

/// The `(total solved, maximum solved count)` pair across every observation.
///
/// Pure and deterministic: this is exactly
/// `(total_solved(observations), solved_spread(observations).1)` — a composition
/// of those two helpers, not a second summation or a second extremes scan. No
/// I/O, clock, global state or floating-point arithmetic is touched and nothing
/// is invented: the first element is the very count [`total_solved`] reports and
/// the second is the very upper extreme [`solved_spread`] reports, so neither
/// can drift. The total saturates at [`usize::MAX`] exactly as in
/// [`total_solved`], and the upper bound is a real recorded `solved` value. An
/// empty slice has no counts and yields `(0, 0)`: [`total_solved`] sums to zero
/// and [`solved_spread`] reports `(0, 0)`, whose upper extreme is zero.
pub fn solved_total_range(observations: &[Observation]) -> (usize, usize) {
    (total_solved(observations), solved_spread(observations).1)
}

/// The total unsolved-trial count across every observation.
///
/// Pure and deterministic: this is exactly
/// `total_attempted(observations).saturating_sub(total_solved(observations))` —
/// a composition of those two helpers, not a second summation or a second scan.
/// No I/O, clock, global state or floating-point arithmetic is touched and
/// nothing is invented: the minuend is the very count [`total_attempted`]
/// reports and the subtrahend is the very count [`total_solved`] reports, so
/// this figure can never drift from either. Saturating subtraction keeps a
/// malformed slice whose summed solved count exceeds its summed attempted count
/// at zero instead of wrapping into a fabricated positive count. An empty slice
/// has no counts and yields zero: both helpers sum to zero and `0 - 0` is zero.
pub fn unsolved_total(observations: &[Observation]) -> usize {
    total_attempted(observations).saturating_sub(total_solved(observations))
}

/// The unsolved-trial rate as an integer percentage across every observation.
///
/// Pure and deterministic: the numerator is exactly [`unsolved_total`] and the
/// denominator is exactly [`total_attempted`] — no second summation, no I/O,
/// clock, global state or floating-point arithmetic. Both counts are widened to
/// `u128` before multiplying by 100, so even a saturated [`usize::MAX`] numerator
/// cannot overflow; the truncating integer division then yields a whole-number
/// percent in `0..=100`. An empty slice (or any slice whose attempted count is
/// zero) yields zero instead of dividing by zero. A malformed slice whose summed
/// solved count exceeds its summed attempted count has an [`unsolved_total`] of
/// zero and therefore reads as 0%, never a wrapped or impossible rate.
///
/// This is the rate computed directly from the real unsolved count, not the
/// complement of [`solved_rate`]: where [`solved_rate`] truncates (`1/3` reads as
/// 33), this reads as 66 from the 2 unsolved trials rather than 67. An empty
/// slice has no denominator, so it reads as 0 here, while [`failure_rate`] — the
/// complement of the *reported* solved rate — reads as 100.
pub fn unsolved_rate(observations: &[Observation]) -> u32 {
    let unsolved = unsolved_total(observations) as u128;
    let attempted = total_attempted(observations) as u128;
    if attempted == 0 {
        return 0;
    }
    (unsolved * 100 / attempted).min(100) as u32
}

/// The number of observation modes (rows) in the slice, echoed as its length.
///
/// Pure and deterministic: this is exactly `observations.len()` — a composition
/// of the slice's own length, not a second count, summation or scan. No I/O,
/// clock, global state or floating-point arithmetic is touched, and nothing is
/// invented: the figure is the number of rows supplied, verbatim. An empty
/// slice yields zero. This counts *rows*, not trials — it is independent of
/// every `Observation` field, so a row with malformed or missing counts still
/// counts as one mode, and it can never drift from the slice's real length.
pub fn mode_count(observations: &[Observation]) -> usize {
    observations.len()
}

/// One fixed coverage token per observation, in input order.
///
/// Pure and deterministic: each row is classified on its own by applying
/// [`spread_label`] to a single-element slice containing just that row, so a
/// token depends only on that row's own counts and never on any neighbouring
/// row. No I/O, clock, global state or new arithmetic is touched and nothing is
/// invented: every token is the very three-way `none`/`partial`/`full` token
/// [`spread_label`] reports for that row. A single row has zero solved-count
/// spread, so its own coverage is always `none` — unlike the whole-slice label
/// [`spread_label`] reports when several rows are passed together.
///
/// The input order is preserved and duplicates are kept: a row whose token is
/// `none` twice yields two `none` tokens, never one. The result has exactly
/// [`mode_count`] entries; an empty slice yields an empty vector, never a
/// sentinel row.
pub fn mode_labels(observations: &[Observation]) -> Vec<&'static str> {
    observations
        .iter()
        .map(|observation| spread_label(std::slice::from_ref(observation)))
        .collect()
}

/// The distinct per-row mode labels from [`mode_labels`], in first-occurrence order.
///
/// Pure and deterministic: this is exactly [`mode_labels`] with repeated tokens
/// removed — no I/O, clock, global state or new arithmetic is touched, and
/// nothing is invented. The first occurrence of each label keeps its position
/// and every later repeat is dropped, so the result is a set of the very tokens
/// [`mode_labels`] reports and can never contain a token it did not report. An
/// empty slice yields an empty vector, never a sentinel label.
pub fn mode_label_set(observations: &[Observation]) -> Vec<&'static str> {
    let mut labels: Vec<&'static str> = Vec::new();
    for label in mode_labels(observations) {
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    labels
}

/// Format a float without trailing zeroes so a CI reads like a measurement.
fn format_number(value: f64) -> String {
    let text = format!("{value:.4}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod summary_line_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_strings_for_zero_mixed_and_large_counts() {
        let cases = [
            (
                observation(0, 0),
                "mn benchmark suite v1 (100q) 0/0 solved unsolved=0 seed=7 \
                 (bootstrap percentile, 95%)"
                    .to_owned(),
            ),
            (
                observation(47, 500),
                "mn benchmark suite v1 (100q) 47/500 solved unsolved=453 seed=7 \
                 (bootstrap percentile, 95%)"
                    .to_owned(),
            ),
            (
                observation(usize::MAX, usize::MAX),
                format!(
                    "mn benchmark suite v1 (100q) {0}/{0} solved unsolved=0 seed=7 \
                     (bootstrap percentile, 95%)",
                    usize::MAX
                ),
            ),
        ];

        for (obs, expected) in cases {
            let line = summary_line(&obs);
            assert_eq!(line, expected);
            assert!(
                !line.contains('\n'),
                "summary must be a single line: {line}"
            );
        }
    }

    #[test]
    fn counts_saturate_instead_of_wrapping() {
        let inverted = observation(usize::MAX, 10);
        assert_eq!(
            summary_line(&inverted),
            format!(
                "mn benchmark suite v1 (100q) {}/10 solved unsolved=0 seed=7 \
                 (bootstrap percentile, 95%)",
                usize::MAX
            )
        );

        let wide = observation(5, usize::MAX);
        assert_eq!(
            summary_line(&wide),
            format!(
                "mn benchmark suite v1 (100q) 5/{} solved unsolved={} seed=7 \
                 (bootstrap percentile, 95%)",
                usize::MAX,
                usize::MAX - 5
            )
        );
    }

    #[test]
    fn absent_seed_is_unknown_not_zero() {
        let mut obs = observation(1, 2);
        obs.seed = None;
        assert_eq!(
            summary_line(&obs),
            "mn benchmark suite v1 (100q) 1/2 solved unsolved=1 seed=? \
             (bootstrap percentile, 95%)"
        );
    }
}

#[cfg(test)]
mod dataset_label_tests {
    use super::*;

    fn observation(dataset: &str) -> Observation {
        Observation {
            solved: 47,
            total: 500,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: dataset.to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_labels_for_normal_blank_whitespace_and_unicode() {
        let cases = [
            ("suite v1 (100q)", "suite v1 (100q)"),
            ("", "unknown"),
            ("   \t  \n", "unknown"),
            ("日本語ベンチ v2 (500q)", "日本語ベンチ v2 (500q)"),
            ("\u{3000}", "unknown"),
        ];

        for (dataset, expected) in cases {
            let label = dataset_label(&observation(dataset));
            assert_eq!(label, expected);
            assert!(
                !label.contains('\n'),
                "no blank dataset may leak a newline: {label:?}"
            );
        }
    }
}

#[cfg(test)]
mod ci_method_label_tests {
    use super::*;

    fn observation(ci_method: &'static str) -> Observation {
        Observation {
            solved: 47,
            total: 500,
            ci: Some((0.0, 1.0)),
            ci_method,
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_labels_for_normal_blank_whitespace_and_unicode() {
        let cases = [
            ("bootstrap percentile, 95%", "bootstrap percentile, 95%"),
            ("", "unknown"),
            ("   \t  \n", "unknown"),
            // Non-empty padding must survive verbatim — nothing is trimmed.
            ("  Wilson 95%  ", "  Wilson 95%  "),
            ("ブートストラップ法 v2 (95%)", "ブートストラップ法 v2 (95%)"),
            ("\u{3000}", "unknown"),
        ];

        for (ci_method, expected) in cases {
            let label = ci_method_label(&observation(ci_method));
            assert_eq!(label, expected);
            assert!(
                !label.contains('\n'),
                "no blank method may leak a newline: {label:?}"
            );
        }
    }
}

#[cfg(test)]
mod seed_label_tests {
    use super::*;

    fn observation(seed: Option<u64>) -> Observation {
        Observation {
            solved: 47,
            total: 500,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed,
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_labels_for_present_absent_zero_and_large_seeds() {
        let cases = [
            (Some(7u64), "7".to_owned()),
            (None, "unknown".to_owned()),
            // Zero is a present seed, not an absent one: it must read as "0".
            (Some(0), "0".to_owned()),
            (Some(u64::MAX), u64::MAX.to_string()),
            (Some(4_294_967_296), "4294967296".to_owned()),
        ];

        for (seed, expected) in cases {
            let label = seed_label(&observation(seed));
            assert_eq!(label, expected);
            assert!(
                !label.contains('\n'),
                "seed label must be a single line: {label:?}"
            );
            assert!(
                label.is_ascii(),
                "a seed label is plain base-10 digits or `unknown`: {label:?}"
            );
        }
    }

    #[test]
    fn unicode_fields_do_not_change_the_seed_label() {
        let mut obs = observation(Some(123));
        obs.dataset = "日本語ベンチ v2 (500q)".to_owned();
        obs.provenance = "独立再現 — independently reproduced".to_owned();
        let label = seed_label(&obs);
        assert_eq!(label, "123");
        assert!(
            !label.contains('\n'),
            "seed label must be a single line: {label:?}"
        );
        assert!(label.is_ascii(), "seed label must stay ASCII: {label:?}");
    }
}

#[cfg(test)]
mod is_clean_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_clean_flags_for_zero_nonzero_and_large_error_counts() {
        // (solved, total, expected is_clean) — a run is clean iff the real
        // unsolved count (`total.saturating_sub(solved)`) is zero.
        let cases: [(usize, usize, bool); 10] = [
            (0, 0, true),                        // zero trials, zero errors
            (10, 10, true),                      // zero errors
            (500, 500, true),                    // zero errors
            (0, 500, false),                     // every trial errored
            (1, 500, false),                     // one error
            (499, 500, false),                   // one error, near the top
            (47, 500, false),                    // mixed
            (usize::MAX, usize::MAX, true),      // large, zero errors
            (usize::MAX - 1, usize::MAX, false), // large, one error
            (usize::MAX, 10, true),              // malformed row saturates to 0
        ];

        for (solved, total, expected) in cases {
            let obs = observation(solved, total);
            assert_eq!(is_clean(&obs), expected, "solved={solved}, total={total}");
            // Deterministic: the same observation gives the same answer.
            assert_eq!(is_clean(&obs), is_clean(&obs));
        }
    }

    #[test]
    fn agrees_with_the_unsolved_count_summary_line_reports() {
        // No new logic: clean must be exactly "summary_line prints unsolved=0".
        for (solved, total) in [
            (10usize, 10usize),
            (0, 500),
            (499, 500),
            (47, 500),
            (usize::MAX, usize::MAX),
            (usize::MAX - 1, usize::MAX),
            (usize::MAX, 10),
        ] {
            let obs = observation(solved, total);
            let reports_zero_errors = summary_line(&obs).contains("unsolved=0 ");
            assert_eq!(
                is_clean(&obs),
                reports_zero_errors,
                "solved={solved}, total={total}"
            );
        }
    }
}

#[cfg(test)]
mod unsolved_count_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_counts_for_zero_mixed_full_malformed_and_max() {
        // (solved, total, expected unsolved) — exact `total.saturating_sub(solved)`.
        let cases: [(usize, usize, usize); 11] = [
            (0, 0, 0),                       // zero trials, zero errors
            (0, 500, 500),                   // zero solved: every trial errored
            (10, 10, 0),                     // full solve
            (500, 500, 0),                   // full solve
            (47, 500, 453),                  // mixed
            (499, 500, 1),                   // one error, near the top
            (usize::MAX - 1, usize::MAX, 1), // large, one error
            (5, usize::MAX, usize::MAX - 5), // large total
            (usize::MAX, 10, 0),             // malformed solved > total saturates to 0
            (usize::MAX, usize::MAX, 0),     // usize::MAX full solve
            (usize::MAX, usize::MAX - 1, 0), // malformed solved > total saturates to 0
        ];

        for (solved, total, expected) in cases {
            let obs = observation(solved, total);
            assert_eq!(
                unsolved_count(&obs),
                expected,
                "solved={solved}, total={total}"
            );
            // Deterministic: the same observation gives the same count.
            assert_eq!(unsolved_count(&obs), unsolved_count(&obs));
        }
    }

    #[test]
    fn is_the_single_rule_behind_summary_line_and_is_clean() {
        // Composition: the helper is the one source of the `unsolved` figure.
        for (solved, total) in [
            (0usize, 0usize),
            (0, 500),
            (10, 10),
            (47, 500),
            (usize::MAX, usize::MAX),
            (usize::MAX - 1, usize::MAX),
            (usize::MAX, 10),
        ] {
            let obs = observation(solved, total);
            let count = unsolved_count(&obs);
            assert_eq!(is_clean(&obs), count == 0, "solved={solved}, total={total}");
            assert!(
                summary_line(&obs).contains(&format!("unsolved={count} ")),
                "solved={solved}, total={total}"
            );
        }
    }
}

#[cfg(test)]
mod total_cases_tests {
    use super::*;

    fn observation(total: usize) -> Observation {
        Observation {
            solved: 0,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_sums_for_empty_single_mixed_and_overflow() {
        // (totals, expected sum) — saturating addition of each real `total`.
        let cases: [(&[usize], usize); 6] = [
            (&[], 0),                                   // empty slice
            (&[500], 500),                              // single observation
            (&[47, 500, 1, 0], 548),                    // mixed totals
            (&[usize::MAX - 1, 1], usize::MAX),         // exactly max, no overflow
            (&[usize::MAX, 1], usize::MAX),             // overflow saturates
            (&[usize::MAX, usize::MAX, 1], usize::MAX), // repeated overflow
        ];

        for (totals, expected) in cases {
            let observations: Vec<Observation> = totals.iter().copied().map(observation).collect();
            assert_eq!(total_cases(&observations), expected, "totals={totals:?}");
            // Deterministic: the same slice gives the same sum.
            assert_eq!(total_cases(&observations), total_cases(&observations));
        }
    }

    #[test]
    fn uses_only_the_real_total_field_not_other_fields() {
        // A row contributes its recorded `total` verbatim; no other field,
        // including a malformed solved > total, changes the sum.
        let mut obs = observation(500);
        obs.solved = usize::MAX;
        obs.seed = None;
        obs.dataset.clear();
        assert_eq!(total_cases(&[obs]), 500);
    }
}

#[cfg(test)]
mod total_solved_tests {
    use super::*;

    fn observation(solved: usize) -> Observation {
        Observation {
            solved,
            total: 500,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_sums_for_empty_single_mixed_and_overflow() {
        // (solved counts, expected sum) — saturating addition of each real `solved`.
        let cases: [(&[usize], usize); 6] = [
            (&[], 0),                                   // empty slice
            (&[47], 47),                                // single observation
            (&[47, 500, 1, 0], 548),                    // mixed solved counts
            (&[usize::MAX - 1, 1], usize::MAX),         // exactly max, no overflow
            (&[usize::MAX, 1], usize::MAX),             // overflow saturates
            (&[usize::MAX, usize::MAX, 1], usize::MAX), // repeated overflow
        ];

        for (solveds, expected) in cases {
            let observations: Vec<Observation> = solveds.iter().copied().map(observation).collect();
            assert_eq!(total_solved(&observations), expected, "solveds={solveds:?}");
            // Deterministic: the same slice gives the same sum.
            assert_eq!(total_solved(&observations), total_solved(&observations));
        }
    }

    #[test]
    fn uses_only_the_real_solved_field_not_other_fields() {
        // A row contributes its recorded `solved` verbatim; no other field,
        // including a malformed total < solved, changes the sum.
        let mut obs = observation(47);
        obs.total = 0;
        obs.seed = None;
        obs.dataset.clear();
        assert_eq!(total_solved(&[obs]), 47);
    }
}

#[cfg(test)]
mod total_attempted_tests {
    use super::*;

    fn observation(total: usize) -> Observation {
        Observation {
            solved: 0,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_sums_for_empty_single_mixed_and_overflow() {
        // (totals, expected attempted count) — identical to `total_cases`.
        let cases: [(&[usize], usize); 6] = [
            (&[], 0),                                   // empty slice
            (&[500], 500),                              // single observation
            (&[47, 500, 1, 0], 548),                    // mixed totals
            (&[usize::MAX - 1, 1], usize::MAX),         // exactly max, no overflow
            (&[usize::MAX, 1], usize::MAX),             // overflow saturates
            (&[usize::MAX, usize::MAX, 1], usize::MAX), // repeated overflow
        ];

        for (totals, expected) in cases {
            let observations: Vec<Observation> = totals.iter().copied().map(observation).collect();
            assert_eq!(
                total_attempted(&observations),
                expected,
                "totals={totals:?}"
            );
            // Deterministic: the same slice gives the same count.
            assert_eq!(
                total_attempted(&observations),
                total_attempted(&observations)
            );
        }
    }

    #[test]
    fn equals_total_cases_for_every_table_row() {
        // Pure composition: attempted is the very count `total_cases` already
        // reports — never a second, independently-derived figure.
        let cases: [&[usize]; 6] = [
            &[],
            &[500],
            &[47, 500, 1, 0],
            &[usize::MAX - 1, 1],
            &[usize::MAX, 1],
            &[usize::MAX, usize::MAX, 1],
        ];

        for totals in cases {
            let observations: Vec<Observation> = totals.iter().copied().map(observation).collect();
            assert_eq!(
                total_attempted(&observations),
                total_cases(&observations),
                "totals={totals:?}"
            );
        }
    }
}

#[cfg(test)]
mod average_attempted_tests {
    use super::*;

    fn observation(total: usize) -> Observation {
        Observation {
            solved: 0,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_averages_for_empty_single_mixed_truncating_and_overflow() {
        // (totals, expected integer mean) — `total_attempted(...) / len`.
        let cases: [(&[usize], usize); 7] = [
            (&[], 0),                                       // empty slice: zero, never a divide-by-zero
            (&[500], 500),                                  // single observation
            (&[47, 500, 1, 0], 137),                        // mixed: 548 / 4 = 137
            (&[10, 11], 10), // integer division truncates: 21 / 2 = 10
            (&[usize::MAX - 1, 1], usize::MAX / 2), // exactly max, no saturation
            (&[u64::MAX as usize, 1], usize::MAX / 2), // u64/usize max saturates: MAX / 2
            (&[usize::MAX, usize::MAX, 1], usize::MAX / 3), // repeated overflow: MAX / 3
        ];

        for (totals, expected) in cases {
            let observations: Vec<Observation> = totals.iter().copied().map(observation).collect();
            assert_eq!(
                average_attempted(&observations),
                expected,
                "totals={totals:?}"
            );
            // Deterministic: the same slice gives the same mean.
            assert_eq!(
                average_attempted(&observations),
                average_attempted(&observations)
            );
        }
    }

    #[test]
    fn is_total_attempted_over_len_and_uses_only_the_total_field() {
        // Pure composition: the mean is exactly `total_attempted / len`, with no
        // other field (or a malformed row) contributing to the numerator.
        let cases: [&[usize]; 6] = [
            &[],
            &[500],
            &[47, 500, 1, 0],
            &[usize::MAX - 1, 1],
            &[u64::MAX as usize, 1],
            &[usize::MAX, usize::MAX, 1],
        ];

        for totals in cases {
            let observations: Vec<Observation> = totals.iter().copied().map(observation).collect();
            let expected = if observations.is_empty() {
                0
            } else {
                total_attempted(&observations) / observations.len()
            };
            assert_eq!(
                average_attempted(&observations),
                expected,
                "totals={totals:?}"
            );
        }

        let mut obs = observation(500);
        obs.solved = usize::MAX;
        obs.seed = Some(u64::MAX);
        obs.dataset.clear();
        obs.ci_method = "";
        assert_eq!(average_attempted(&[obs]), 500);
    }
}

#[cfg(test)]
mod average_solved_tests {
    use super::*;

    fn observation(solved: usize) -> Observation {
        Observation {
            solved,
            total: 500,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_averages_for_empty_single_mixed_truncating_and_overflow() {
        // (solved counts, expected integer mean) — `total_solved(...) / len`.
        let cases: [(&[usize], usize); 7] = [
            (&[], 0),                                       // empty slice: zero, never a divide-by-zero
            (&[47], 47),                                    // single observation
            (&[47, 500, 1, 0], 137),                        // mixed: 548 / 4 = 137
            (&[10, 11], 10), // integer division truncates: 21 / 2 = 10
            (&[usize::MAX - 1, 1], usize::MAX / 2), // exactly max, no saturation
            (&[u64::MAX as usize, 1], usize::MAX / 2), // u64/usize max saturates: MAX / 2
            (&[usize::MAX, usize::MAX, 1], usize::MAX / 3), // repeated overflow: MAX / 3
        ];

        for (solveds, expected) in cases {
            let observations: Vec<Observation> = solveds.iter().copied().map(observation).collect();
            assert_eq!(
                average_solved(&observations),
                expected,
                "solveds={solveds:?}"
            );
            // Deterministic: the same slice gives the same mean.
            assert_eq!(average_solved(&observations), average_solved(&observations));
        }
    }

    #[test]
    fn is_total_solved_over_len_and_uses_only_the_solved_field() {
        // Pure composition: the mean is exactly `total_solved / len`, with no
        // other field (or a malformed row) contributing to the numerator.
        let cases: [&[usize]; 6] = [
            &[],
            &[47],
            &[47, 500, 1, 0],
            &[usize::MAX - 1, 1],
            &[u64::MAX as usize, 1],
            &[usize::MAX, usize::MAX, 1],
        ];

        for solveds in cases {
            let observations: Vec<Observation> = solveds.iter().copied().map(observation).collect();
            let expected = if observations.is_empty() {
                0
            } else {
                total_solved(&observations) / observations.len()
            };
            assert_eq!(
                average_solved(&observations),
                expected,
                "solveds={solveds:?}"
            );
        }

        let mut obs = observation(500);
        obs.total = 0;
        obs.seed = None;
        obs.dataset.clear();
        obs.ci_method = "";
        assert_eq!(average_solved(&[obs]), 500);
    }
}

#[cfg(test)]
mod attempted_range_tests {
    use super::*;

    fn observation(total: usize) -> Observation {
        Observation {
            solved: 0,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_ranges_for_empty_single_mixed_and_max() {
        // (totals, expected (min, max)) — the real extremes of `total`.
        let cases: [(&[usize], (usize, usize)); 6] = [
            (&[], (0, 0)),                                         // empty slice
            (&[500], (500, 500)),                                  // single observation
            (&[47, 500, 1, 0], (0, 500)),                          // mixed totals
            (&[7, 7, 7], (7, 7)),                                  // repeated equal totals
            (&[usize::MAX, 0], (0, usize::MAX)),                   // full range including max
            (&[usize::MAX, usize::MAX], (usize::MAX, usize::MAX)), // repeated max
        ];

        for (totals, expected) in cases {
            let observations: Vec<Observation> = totals.iter().copied().map(observation).collect();
            assert_eq!(
                attempted_range(&observations),
                expected,
                "totals={totals:?}"
            );
            // Deterministic: the same slice gives the same extremes.
            assert_eq!(
                attempted_range(&observations),
                attempted_range(&observations)
            );
        }
    }

    #[test]
    fn uses_only_the_real_total_field_not_other_fields() {
        // A row contributes its recorded `total` verbatim; no other field,
        // including a malformed solved > total, changes the range.
        let mut obs = observation(500);
        obs.solved = usize::MAX;
        obs.seed = None;
        obs.dataset.clear();
        assert_eq!(attempted_range(&[obs]), (500, 500));
    }
}

#[cfg(test)]
mod solved_rate_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_rates_for_empty_all_solved_none_solved_mixed_and_overflow() {
        // (solved, total) rows -> exact integer percent, truncating and clamped.
        let cases: [(&[(usize, usize)], u32); 11] = [
            (&[], 0),                              // empty slice: no denominator -> 0
            (&[(10, 10)], 100),                    // all solved
            (&[(500, 500), (7, 7)], 100),          // all solved across rows
            (&[(0, 500)], 0),                      // none solved
            (&[(0, 500), (0, 10)], 0),             // none solved across rows
            (&[(47, 500)], 9),                     // mixed: 4700/500 = 9 (truncating)
            (&[(1, 3)], 33),                       // mixed: 100/3 = 33 (truncating)
            (&[(47, 500), (53, 500)], 10),         // mixed aggregate: 5000/1000 = 10
            (&[(usize::MAX, usize::MAX)], 100),    // overflow: MAX*100 needs u128, exact 100
            (&[(usize::MAX, 1)], 100),             // malformed solved > total clamps to 100
            (&[(usize::MAX - 1, usize::MAX)], 99), // one short of full truncates to 99
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            assert_eq!(solved_rate(&observations), expected, "rows={rows:?}");
            // Deterministic: the same slice gives the same rate.
            assert_eq!(solved_rate(&observations), solved_rate(&observations));
        }
    }

    #[test]
    fn is_composed_only_from_existing_totals() {
        // No new summation: the rate is exactly `total_solved * 100 /
        // total_attempted`, widened to u128, zero on a zero denominator and
        // clamped to 100 — never a second, independently-derived figure.
        let cases: [&[(usize, usize)]; 6] = [
            &[],
            &[(10, 10)],
            &[(0, 500)],
            &[(47, 500), (53, 500)],
            &[(usize::MAX, usize::MAX)],
            &[(usize::MAX, 1)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let solved = total_solved(&observations) as u128;
            let attempted = total_attempted(&observations) as u128;
            let expected = if attempted == 0 {
                0
            } else {
                (solved * 100 / attempted).min(100) as u32
            };
            assert_eq!(solved_rate(&observations), expected, "rows={rows:?}");
        }
    }
}

#[cfg(test)]
mod failure_rate_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_rates_complement_the_solved_rate_cases() {
        // (solved, total) rows -> exact integer percent, including the same
        // empty, all-solved, none-solved, mixed, overflow and clamp rows the
        // solved_rate table uses. Each expectation is `100 - solved_rate`:
        // the complement of the published rate, never a second computation.
        let cases: [(&[(usize, usize)], u32); 12] = [
            (&[], 100),                                                 // empty: solved_rate 0 -> 100
            (&[(10, 10)], 0),                                           // all solved: 100 -> 0
            (&[(500, 500), (7, 7)], 0), // all solved across rows: 100 -> 0
            (&[(0, 500)], 100),         // none solved: 0 -> 100
            (&[(0, 500), (0, 10)], 100), // none solved across rows: 0 -> 100
            (&[(47, 500)], 91),         // 9 truncating -> 91
            (&[(1, 3)], 67),            // 33 truncating -> 67, not a recomputed 66
            (&[(47, 500), (53, 500)], 90), // aggregate 10 -> 90
            (&[(usize::MAX, usize::MAX)], 0), // overflow: MAX*100 in u128, 100 -> 0
            (&[(usize::MAX, 1)], 0),    // malformed solved > total clamps to 100 -> 0
            (&[(usize::MAX - 1, usize::MAX)], 1), // one short of full: 99 -> 1
            (&[(usize::MAX, usize::MAX), (usize::MAX, usize::MAX)], 0), // repeated saturated sum -> 0
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            assert_eq!(failure_rate(&observations), expected, "rows={rows:?}");
            // Deterministic: the same slice gives the same rate.
            assert_eq!(failure_rate(&observations), failure_rate(&observations));
        }
    }

    #[test]
    fn is_composed_only_from_solved_rate_and_stays_in_range() {
        // No new summation and no raw recomputation: the complement is exactly
        // `100 - solved_rate`. Every result is a whole-number percent in 0..=100.
        let cases: [&[(usize, usize)]; 9] = [
            &[],
            &[(10, 10)],
            &[(0, 500)],
            &[(47, 500)],
            &[(1, 3)],
            &[(47, 500), (53, 500)],
            &[(usize::MAX, usize::MAX)],
            &[(usize::MAX, 1)],
            &[(usize::MAX - 1, usize::MAX)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let solved_rate = solved_rate(&observations);
            let expected = 100 - solved_rate;
            assert_eq!(failure_rate(&observations), expected, "rows={rows:?}");
            assert!(
                failure_rate(&observations) <= 100,
                "a percent cannot exceed 100: rows={rows:?}"
            );
            assert_eq!(
                failure_rate(&observations) + solved_rate,
                100,
                "the two rates must partition 100: rows={rows:?}"
            );
        }
    }

    #[test]
    fn ignores_every_field_except_those_solved_rate_reads() {
        // Malformed or missing metadata cannot change the complement: the rate
        // reads only the solved/attempted totals that solved_rate already uses.
        let mut obs = observation(47, 500);
        obs.seed = None;
        obs.dataset.clear();
        obs.ci_method = "";
        obs.ci = None;
        assert_eq!(failure_rate(&[obs]), 91);
    }
}

#[cfg(test)]
mod solved_spread_tests {
    use super::*;

    fn observation(solved: usize) -> Observation {
        Observation {
            solved,
            total: 500,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_ranges_for_empty_single_mixed_and_max() {
        // (solved counts, expected (min, max)) — the real extremes of `solved`.
        let cases: [(&[usize], (usize, usize)); 7] = [
            (&[], (0, 0)),                                         // empty slice
            (&[47], (47, 47)),                                     // single observation
            (&[47, 500, 1, 0], (0, 500)),                          // mixed solved counts
            (&[500, 7, 3], (3, 500)),                              // min last, max first
            (&[7, 7, 7], (7, 7)),                                  // repeated equal solved counts
            (&[usize::MAX, 0], (0, usize::MAX)),                   // full range including max
            (&[usize::MAX, usize::MAX], (usize::MAX, usize::MAX)), // repeated max
        ];

        for (solveds, expected) in cases {
            let observations: Vec<Observation> = solveds.iter().copied().map(observation).collect();
            assert_eq!(
                solved_spread(&observations),
                expected,
                "solveds={solveds:?}"
            );
            // Deterministic: the same slice gives the same extremes.
            assert_eq!(solved_spread(&observations), solved_spread(&observations));
        }
    }

    #[test]
    fn uses_only_the_real_solved_field_not_other_fields() {
        // A row contributes its recorded `solved` verbatim; no other field,
        // including a malformed solved > total, changes the range.
        let mut obs = observation(47);
        obs.total = 0;
        obs.seed = None;
        obs.dataset.clear();
        assert_eq!(solved_spread(&[obs]), (47, 47));

        let mut malformed = observation(usize::MAX);
        malformed.total = 10; // solved > total is malformed but still recorded
        assert_eq!(solved_spread(&[malformed]), (usize::MAX, usize::MAX));
    }
}

#[cfg(test)]
mod solved_spread_rate_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_rates_for_empty_single_mixed_zero_denominator_clamp_and_overflow() {
        // (rows of (solved, total), expected spread percent) — the solved-count
        // spread over the largest attempted count, widened to u128, truncating
        // and clamped. Zero attempted yields zero; an impossible spread clamps.
        let cases: [(&[(usize, usize)], u32); 12] = [
            (&[], 0),                                               // empty slice: no denominator -> 0
            (&[(10, 10)], 0),                                       // single: zero spread
            (&[(0, 10)], 0),                                        // single: zero spread
            (&[(0, 0)], 0),                                         // zero attempted -> 0
            (&[(0, 0), (0, 0)], 0),                                 // zero largest attempted -> 0
            (&[(47, 500), (3, 10)], 8),                             // spread 44 / 500 = 8
            (&[(7, 500), (3, 500)], 0),                             // spread 4 / 500 = 0
            (&[(1, 3), (0, 3)], 33),                                // spread 1 / 3 = 33
            (&[(0, 500), (500, 500)], 100),                         // spread 500 / 500 = 100
            (&[(usize::MAX, usize::MAX), (0, 1)], 100),             // MAX*100 in u128, exact 100
            (&[(usize::MAX, 10), (0, 10)], 100), // malformed spread > denom clamps to 100
            (&[(usize::MAX - 1, usize::MAX), (0, usize::MAX)], 99), // truncates to 99
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            assert_eq!(solved_spread_rate(&observations), expected, "rows={rows:?}");
            // Deterministic: the same slice gives the same rate.
            assert_eq!(
                solved_spread_rate(&observations),
                solved_spread_rate(&observations)
            );
        }
    }

    #[test]
    fn is_composed_only_from_solved_spread_and_attempted_range() {
        // No second scan: the rate is exactly the solved spread over the largest
        // attempted count, both read from the existing range helpers.
        let cases: [&[(usize, usize)]; 8] = [
            &[],
            &[(10, 10)],
            &[(0, 0)],
            &[(47, 500), (3, 10)],
            &[(0, 500), (500, 500)],
            &[(usize::MAX, usize::MAX), (0, 1)],
            &[(usize::MAX, 10), (0, 10)],
            &[(usize::MAX - 1, usize::MAX), (0, usize::MAX)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let (min_solved, max_solved) = solved_spread(&observations);
            let (_, max_attempted) = attempted_range(&observations);
            let spread = (max_solved as u128) - (min_solved as u128);
            let attempted = max_attempted as u128;
            let expected = if attempted == 0 {
                0
            } else {
                (spread * 100 / attempted).min(100) as u32
            };
            assert_eq!(solved_spread_rate(&observations), expected, "rows={rows:?}");
            assert!(
                solved_spread_rate(&observations) <= 100,
                "a percent cannot exceed 100: rows={rows:?}"
            );
        }
    }

    #[test]
    fn ignores_every_field_except_the_solved_and_total_extremes() {
        // Malformed or missing metadata cannot change the rate: only the solved
        // and total extremes that the two range helpers read are consulted.
        let mut obs = [observation(47, 500), observation(3, 500)];
        for row in &mut obs {
            row.seed = None;
            row.dataset.clear();
            row.ci_method = "";
            row.ci = None;
            row.scorer.clear();
            row.provenance.clear();
            row.metric.clear();
        }
        assert_eq!(solved_spread_rate(&obs), 8); // (47 - 3) / 500 = 8
    }
}

#[cfg(test)]
mod render_solved_spread_rate_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_labels_for_empty_single_mixed_clamp_and_overflow() {
        // (rows of (solved, total), expected label) — the exact rendering of
        // the percent `solved_spread_rate` reports for each slice.
        let cases: [(&[(usize, usize)], &str); 7] = [
            (&[], "solved-spread-rate=0%"), // empty slice: no denominator -> 0
            (&[(47, 500)], "solved-spread-rate=0%"), // single: zero spread
            (&[(0, 0)], "solved-spread-rate=0%"), // zero largest attempted -> 0
            (&[(47, 500), (3, 10)], "solved-spread-rate=8%"), // spread 44 / 500 = 8
            (&[(1, 3), (0, 3)], "solved-spread-rate=33%"), // spread 1 / 3 = 33
            (&[(usize::MAX, 10), (0, 10)], "solved-spread-rate=100%"), // impossible spread clamps
            (
                &[(usize::MAX, usize::MAX), (0, 1)],
                "solved-spread-rate=100%",
            ), // overflow: MAX*100 in u128, exact 100
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let label = render_solved_spread_rate(&observations);
            assert_eq!(label, expected, "rows={rows:?}");
            assert!(
                !label.contains('\n'),
                "label must be a single line: {label:?}"
            );
            // Deterministic: the same slice gives the same label.
            assert_eq!(
                render_solved_spread_rate(&observations),
                render_solved_spread_rate(&observations)
            );
        }
    }

    #[test]
    fn is_exactly_the_rendered_solved_spread_rate() {
        // No new math: the label is exactly the percent that
        // `solved_spread_rate` reports, so the two can never disagree.
        let cases: [&[(usize, usize)]; 8] = [
            &[],
            &[(47, 500)],
            &[(0, 0)],
            &[(47, 500), (3, 10)],
            &[(1, 3), (0, 3)],
            &[(0, 500), (500, 500)],
            &[(usize::MAX, 10), (0, 10)],
            &[(usize::MAX - 1, usize::MAX), (0, usize::MAX)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let expected = format!("solved-spread-rate={}%", solved_spread_rate(&observations));
            let label = render_solved_spread_rate(&observations);
            assert_eq!(label, expected, "rows={rows:?}");
            assert!(label.is_ascii(), "label must stay ASCII: {label:?}");
        }
    }
}

#[cfg(test)]
mod solved_total_range_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_ranges_for_empty_single_mixed_and_max() {
        // (rows of (solved, total), expected (total solved, max solved)) — the
        // first element is the saturating sum of `solved`, the second is the
        // upper extreme of those same recorded `solved` values.
        let cases: [(&[(usize, usize)], (usize, usize)); 6] = [
            (&[], (0, 0)),                                           // empty slice
            (&[(47, 500)], (47, 47)),                                // single observation
            (&[(47, 500), (3, 10), (500, 500), (0, 7)], (550, 500)), // mixed: sum 550, max 500
            (&[(7, 7), (7, 7)], (14, 7)),                            // repeated equal solved counts
            (
                &[(usize::MAX, usize::MAX), (0, 1)],
                (usize::MAX, usize::MAX),
            ), // max total and max upper extreme
            (
                &[(usize::MAX, 1), (usize::MAX, 1)],
                (usize::MAX, usize::MAX),
            ), // saturated sum and max
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            assert_eq!(solved_total_range(&observations), expected, "rows={rows:?}");
            // Deterministic: the same slice gives the same pair.
            assert_eq!(
                solved_total_range(&observations),
                solved_total_range(&observations)
            );
        }
    }

    #[test]
    fn is_exactly_the_composition_of_total_solved_and_solved_spread() {
        // No new logic: the pair is exactly `(total_solved, solved_spread.1)`,
        // never a second summation or a second extremes scan.
        let cases: [&[(usize, usize)]; 7] = [
            &[],
            &[(47, 500)],
            &[(47, 500), (3, 10), (500, 500), (0, 7)],
            &[(7, 7), (7, 7)],
            &[(usize::MAX, usize::MAX)],
            &[(usize::MAX, 1), (5, 5)],
            &[(usize::MAX, usize::MAX), (usize::MAX, usize::MAX)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let expected = (total_solved(&observations), solved_spread(&observations).1);
            assert_eq!(solved_total_range(&observations), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn uses_only_the_recorded_solved_field_not_other_fields() {
        // A row contributes its recorded `solved` verbatim to both elements;
        // no other field, including a malformed solved > total, changes them.
        let mut obs = observation(47, 500);
        obs.total = 0;
        obs.seed = None;
        obs.dataset.clear();
        obs.ci_method = "";
        assert_eq!(solved_total_range(&[obs]), (47, 47));

        let mut malformed = observation(usize::MAX, 10);
        malformed.seed = None;
        assert_eq!(solved_total_range(&[malformed]), (usize::MAX, usize::MAX));
    }
}

#[cfg(test)]
mod unsolved_total_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_totals_for_empty_solved_mixed_malformed_and_overflow() {
        // (rows of (solved, total), expected unsolved total) —
        // `total_attempted.saturating_sub(total_solved)` over the whole slice.
        let cases: [(&[(usize, usize)], usize); 12] = [
            (&[], 0),                                          // empty slice
            (&[(10, 10)], 0),                                  // all solved
            (&[(500, 500), (7, 7)], 0),                        // all solved across rows
            (&[(0, 500)], 500),                                // none solved
            (&[(47, 500)], 453),                               // mixed
            (&[(47, 500), (53, 500)], 900),                    // mixed aggregate: 1000 - 100
            (&[(499, 500)], 1),                                // one error, near the top
            (&[(usize::MAX, 10)], 0), // malformed solved > total saturates to 0
            (&[(usize::MAX, usize::MAX)], 0), // usize::MAX full solve
            (&[(usize::MAX - 1, usize::MAX)], 1), // large, one error
            (&[(5, usize::MAX)], usize::MAX - 5), // large total
            (&[(0, usize::MAX), (0, usize::MAX)], usize::MAX), // attempted sum saturates at MAX
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            assert_eq!(unsolved_total(&observations), expected, "rows={rows:?}");
            // Deterministic: the same slice gives the same total.
            assert_eq!(unsolved_total(&observations), unsolved_total(&observations));
        }
    }

    #[test]
    fn is_composed_only_from_total_attempted_and_total_solved() {
        // No new summation and no second scan: the total is exactly
        // `total_attempted.saturating_sub(total_solved)`, so it can never drift
        // from the two figures those helpers already report.
        let cases: [&[(usize, usize)]; 8] = [
            &[],
            &[(10, 10)],
            &[(0, 500)],
            &[(47, 500), (53, 500)],
            &[(usize::MAX, 10)],
            &[(usize::MAX, usize::MAX)],
            &[(usize::MAX - 1, usize::MAX)],
            &[(0, usize::MAX), (0, usize::MAX)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let expected =
                total_attempted(&observations).saturating_sub(total_solved(&observations));
            assert_eq!(unsolved_total(&observations), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn ignores_every_field_except_those_the_totals_read() {
        // Malformed or missing metadata cannot change the total: it reads only
        // the solved/total counts that total_solved and total_attempted use.
        let mut obs = observation(47, 500);
        obs.seed = None;
        obs.dataset.clear();
        obs.ci_method = "";
        obs.ci = None;
        obs.scorer.clear();
        obs.provenance.clear();
        obs.metric.clear();
        assert_eq!(unsolved_total(&[obs]), 453);
    }
}

#[cfg(test)]
mod unsolved_rate_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_rates_for_empty_all_solved_none_mixed_and_overflow() {
        // (solved, total) rows -> exact integer percent of unsolved, taken from
        // the real unsolved count and truncated, then clamped to 100.
        let cases: [(&[(usize, usize)], u32); 12] = [
            (&[], 0),                         // empty slice: no denominator -> 0
            (&[(10, 10)], 0),                 // all solved -> 0
            (&[(500, 500), (7, 7)], 0),       // all solved across rows -> 0
            (&[(0, 500)], 100),               // none solved -> 100
            (&[(0, 500), (0, 10)], 100),      // none solved across rows -> 100
            (&[(47, 500)], 90),               // 453/500 = 90.6 -> 90 (direct truncation)
            (&[(1, 3)], 66),                  // 2/3 = 66.6 -> 66, not the 67 complement
            (&[(47, 500), (53, 500)], 90),    // aggregate: 900/1000 = 90
            (&[(499, 500)], 0),               // 1/500 = 0.2 -> 0 (failure_rate reads 1)
            (&[(usize::MAX, usize::MAX)], 0), // overflow: MAX*100 needs u128, unsolved 0 -> 0
            (&[(0, usize::MAX)], 100),        // MAX/MAX = 100; u128 intermediate
            (&[(usize::MAX, 1)], 0),          // malformed solved > total -> unsolved_total 0
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            assert_eq!(unsolved_rate(&observations), expected, "rows={rows:?}");
            // Deterministic: the same slice gives the same rate.
            assert_eq!(unsolved_rate(&observations), unsolved_rate(&observations));
        }
    }

    #[test]
    fn is_composed_only_from_unsolved_total_and_total_attempted() {
        // No new summation: the rate is exactly `unsolved_total * 100 /
        // total_attempted`, widened to u128, zero on a zero denominator and
        // clamped to 100 — never a second, independently-derived figure.
        let cases: [&[(usize, usize)]; 7] = [
            &[],
            &[(10, 10)],
            &[(0, 500)],
            &[(47, 500)],
            &[(47, 500), (53, 500)],
            &[(0, usize::MAX)],
            &[(usize::MAX, 1)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let unsolved = unsolved_total(&observations) as u128;
            let attempted = total_attempted(&observations) as u128;
            let expected = if attempted == 0 {
                0
            } else {
                (unsolved * 100 / attempted).min(100) as u32
            };
            assert_eq!(unsolved_rate(&observations), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn is_the_direct_count_not_the_failure_rate_complement() {
        // unsolved_rate truncates the raw unsolved/attempted ratio; where that
        // differs from `100 - solved_rate`, the two must not be confused.
        for (solved, total, direct, complement) in [
            (47usize, 500usize, 90u32, 91u32),
            (1, 3, 66, 67),
            (499, 500, 0, 1),
        ] {
            let observations = [observation(solved, total)];
            assert_eq!(
                unsolved_rate(&observations),
                direct,
                "solved={solved}, total={total}"
            );
            assert_eq!(
                failure_rate(&observations),
                complement,
                "solved={solved}, total={total}"
            );
        }
    }

    #[test]
    fn ignores_every_field_except_the_solved_and_total_counts() {
        // Malformed or missing metadata cannot change the rate: it reads only
        // the solved/total counts that unsolved_total and total_attempted use.
        let mut obs = observation(47, 500);
        obs.seed = None;
        obs.dataset.clear();
        obs.ci_method = "";
        obs.ci = None;
        obs.scorer.clear();
        obs.provenance.clear();
        obs.metric.clear();
        assert_eq!(unsolved_rate(&[obs]), 90);
    }
}

#[cfg(test)]
mod spread_ratio_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_ratios_for_empty_single_mixed_zero_denominator_clamp_and_overflow() {
        // (rows of (solved, total), expected spread percent) — the solved-count
        // spread (solved_spread's upper minus lower extreme) over the summed
        // attempted total, widened to u128, truncating and clamped. A zero total
        // yields zero; an impossible spread clamps to 100.
        let cases: [(&[(usize, usize)], u32); 11] = [
            (&[], 0),                                               // empty slice: no denominator -> 0
            (&[(47, 500)], 0),                                      // single: zero spread
            (&[(0, 0)], 0),                                         // zero attempted total -> 0
            (&[(0, 0), (0, 0)], 0),                                 // zero summed total -> 0
            (&[(47, 500), (3, 10)], 8),                             // spread 44 / 510 = 8
            (&[(1, 3), (0, 3)], 16),                                // spread 1 / 6 = 16
            (&[(0, 500), (500, 500)], 50),                          // spread 500 / 1000 = 50
            (&[(7, 500), (7, 500)], 0), // equal solved counts: zero spread
            (&[(usize::MAX, usize::MAX), (0, 1)], 100), // MAX*100 in u128; saturated denom -> 100
            (&[(usize::MAX, 10), (0, 10)], 100), // malformed spread > total clamps to 100
            (&[(usize::MAX - 1, usize::MAX), (0, usize::MAX)], 99), // truncates to 99
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            assert_eq!(spread_ratio(&observations), expected, "rows={rows:?}");
            // Deterministic: the same slice gives the same ratio.
            assert_eq!(spread_ratio(&observations), spread_ratio(&observations));
        }
    }

    #[test]
    fn is_composed_only_from_solved_spread_and_total_attempted() {
        // No second scan: the ratio is exactly the solved spread over the summed
        // attempted total, both read from the existing helpers, widened to u128.
        let cases: [&[(usize, usize)]; 9] = [
            &[],
            &[(47, 500)],
            &[(0, 0)],
            &[(47, 500), (3, 10)],
            &[(1, 3), (0, 3)],
            &[(0, 500), (500, 500)],
            &[(usize::MAX, usize::MAX), (0, 1)],
            &[(usize::MAX, 10), (0, 10)],
            &[(usize::MAX - 1, usize::MAX), (0, usize::MAX)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let (min_solved, max_solved) = solved_spread(&observations);
            let spread = (max_solved as u128) - (min_solved as u128);
            let attempted = total_attempted(&observations) as u128;
            let expected = if attempted == 0 {
                0
            } else {
                (spread * 100 / attempted).min(100) as u32
            };
            assert_eq!(spread_ratio(&observations), expected, "rows={rows:?}");
            assert!(
                spread_ratio(&observations) <= 100,
                "a percent cannot exceed 100: rows={rows:?}"
            );
        }
    }

    #[test]
    fn ignores_every_field_except_the_solved_extremes_and_attempted_total() {
        // Malformed or missing metadata cannot change the ratio: only the solved
        // extremes and summed attempted total that the helpers read are consulted.
        let mut obs = [observation(47, 500), observation(3, 10)];
        for row in &mut obs {
            row.seed = None;
            row.dataset.clear();
            row.ci_method = "";
            row.ci = None;
            row.scorer.clear();
            row.provenance.clear();
            row.metric.clear();
        }
        assert_eq!(spread_ratio(&obs), 8); // (47 - 3) / (500 + 10) = 8
    }
}

#[cfg(test)]
mod render_spread_ratio_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_labels_for_empty_single_mixed_clamp_and_overflow() {
        // (rows of (solved, total), expected label) — the exact rendering of
        // the percent `spread_ratio` reports for each slice: the solved-count
        // spread over the summed attempted total, widened to u128, truncating
        // and clamped. Zero total yields zero; an impossible spread clamps.
        let cases: [(&[(usize, usize)], &str); 7] = [
            (&[], "spread-ratio=0%"),          // empty slice: no denominator -> 0
            (&[(47, 500)], "spread-ratio=0%"), // single: zero spread
            (&[(0, 0)], "spread-ratio=0%"),    // zero attempted total -> 0
            (&[(47, 500), (3, 10)], "spread-ratio=8%"), // spread 44 / 510 = 8
            (&[(1, 3), (0, 3)], "spread-ratio=16%"), // spread 1 / 6 = 16
            (&[(usize::MAX, 10), (0, 10)], "spread-ratio=100%"), // impossible spread clamps
            (&[(usize::MAX, usize::MAX), (0, 1)], "spread-ratio=100%"), // overflow: MAX*100 in u128; saturated denom -> 100
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let label = render_spread_ratio(&observations);
            assert_eq!(label, expected, "rows={rows:?}");
            assert!(
                !label.contains('\n'),
                "label must be a single line: {label:?}"
            );
            // Deterministic: the same slice gives the same label.
            assert_eq!(
                render_spread_ratio(&observations),
                render_spread_ratio(&observations)
            );
        }
    }

    #[test]
    fn is_exactly_the_rendered_spread_ratio() {
        // No new math: the label is exactly the percent that `spread_ratio`
        // reports, so the two can never disagree.
        let cases: [&[(usize, usize)]; 8] = [
            &[],
            &[(47, 500)],
            &[(0, 0)],
            &[(47, 500), (3, 10)],
            &[(1, 3), (0, 3)],
            &[(0, 500), (500, 500)],
            &[(usize::MAX, 10), (0, 10)],
            &[(usize::MAX - 1, usize::MAX), (0, usize::MAX)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let expected = format!("spread-ratio={}%", spread_ratio(&observations));
            let label = render_spread_ratio(&observations);
            assert_eq!(label, expected, "rows={rows:?}");
            assert!(label.is_ascii(), "label must stay ASCII: {label:?}");
        }
    }
}

#[cfg(test)]
mod spread_label_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_labels_for_empty_single_mixed_and_clamp() {
        // (rows of (solved, total), expected label) — the exact three-way
        // classification of the percent `spread_ratio` reports: `none` at 0,
        // `partial` for 1..=99 and `full` at 100 (including the clamp).
        let cases: [(&[(usize, usize)], &str); 9] = [
            (&[], "none"),                                                 // empty slice: ratio 0
            (&[(47, 500)], "none"),               // single: zero spread -> 0
            (&[(0, 0)], "none"),                  // zero attempted total -> 0
            (&[(7, 500), (7, 500)], "none"),      // equal solved counts -> 0
            (&[(47, 500), (3, 10)], "partial"),   // ratio 8
            (&[(1, 3), (0, 3)], "partial"),       // ratio 16
            (&[(0, 500), (500, 500)], "partial"), // ratio 50
            (&[(usize::MAX - 1, usize::MAX), (0, usize::MAX)], "partial"), // ratio 99
            (&[(usize::MAX, 10), (0, 10)], "full"), // impossible spread clamps to 100
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let label = spread_label(&observations);
            assert_eq!(label, expected, "rows={rows:?}");
            assert!(
                !label.contains('\n') && !label.contains(' '),
                "label must be a single fixed token: {label:?}"
            );
            // Deterministic: the same slice gives the same label.
            assert_eq!(spread_label(&observations), spread_label(&observations));
        }
    }

    #[test]
    fn is_exactly_the_three_way_classification_of_spread_ratio() {
        // No new math: the label is exactly `none` for 0, `full` for 100 and
        // `partial` otherwise, so it can never disagree with `spread_ratio`.
        let cases: [&[(usize, usize)]; 10] = [
            &[],
            &[(47, 500)],
            &[(0, 0)],
            &[(47, 500), (3, 10)],
            &[(1, 3), (0, 3)],
            &[(0, 500), (500, 500)],
            &[(usize::MAX - 1, usize::MAX), (0, usize::MAX)],
            &[(usize::MAX, 10), (0, 10)],
            &[(usize::MAX, usize::MAX), (0, 1)],
            &[(0, 0), (0, 0)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let expected = match spread_ratio(&observations) {
                0 => "none",
                100 => "full",
                _ => "partial",
            };
            assert_eq!(spread_label(&observations), expected, "rows={rows:?}");
            assert!(spread_label(&observations).is_ascii());
        }
    }

    #[test]
    fn ignores_every_field_except_the_solved_extremes_and_attempted_total() {
        // The label reads only the ratio the existing helper reads, so
        // malformed or missing metadata cannot change the coverage class.
        let mut obs = [observation(47, 500), observation(3, 10)];
        for row in &mut obs {
            row.seed = None;
            row.dataset.clear();
            row.ci_method = "";
            row.ci = None;
            row.scorer.clear();
            row.provenance.clear();
            row.metric.clear();
        }
        assert_eq!(spread_label(&obs), "partial"); // ratio 8
    }
}

#[cfg(test)]
mod spread_mode_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_modes_for_none_partial_full_and_max() {
        // (rows of (solved, total), expected mode) — the exact token
        // `spread_label` reports: `none` at ratio 0, `partial` for 1..=99 and
        // `full` at 100, including the clamp and the saturating usize::MAX rows.
        let cases: [(&[(usize, usize)], &str); 11] = [
            (&[], "none"),                                                 // empty slice: ratio 0
            (&[(47, 500)], "none"),                                        // single: zero spread
            (&[(0, 0)], "none"),                   // zero attempted total -> 0
            (&[(7, 500), (7, 500)], "none"),       // equal solved counts -> 0
            (&[(47, 500), (3, 10)], "partial"),    // ratio 8
            (&[(1, 3), (0, 3)], "partial"),        // ratio 16
            (&[(0, 500), (500, 500)], "partial"),  // ratio 50
            (&[(usize::MAX, usize::MAX)], "none"), // max full solve: zero spread
            (&[(usize::MAX - 1, usize::MAX), (0, usize::MAX)], "partial"), // ratio 99 with a saturating attempted total
            (&[(usize::MAX, 10), (0, 10)], "full"), // impossible spread clamps to 100
            (&[(usize::MAX, usize::MAX), (0, 1)], "full"), // MAX*100 in u128; denom saturates
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let mode = spread_mode(&observations);
            assert_eq!(mode, expected, "rows={rows:?}");
            assert!(
                !mode.contains('\n') && !mode.contains(' '),
                "mode must be a single fixed token: {mode:?}"
            );
            // Deterministic: the same slice gives the same mode.
            assert_eq!(spread_mode(&observations), spread_mode(&observations));
        }
    }

    #[test]
    fn is_exactly_spread_label() {
        // Pure composition: the mode is the very token `spread_label` reports —
        // never a second classification of the spread ratio.
        let cases: [&[(usize, usize)]; 10] = [
            &[],
            &[(47, 500)],
            &[(0, 0)],
            &[(7, 500), (7, 500)],
            &[(47, 500), (3, 10)],
            &[(1, 3), (0, 3)],
            &[(0, 500), (500, 500)],
            &[(usize::MAX, usize::MAX)],
            &[(usize::MAX - 1, usize::MAX), (0, usize::MAX)],
            &[(usize::MAX, usize::MAX), (0, 1)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            assert_eq!(
                spread_mode(&observations),
                spread_label(&observations),
                "rows={rows:?}"
            );
            assert!(spread_mode(&observations).is_ascii());
        }
    }
}

#[cfg(test)]
mod render_spread_mode_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_labels_for_none_partial_full_and_overflow() {
        // (rows of (solved, total), expected label) — the exact rendering of
        // the mode `spread_mode` reports: `none` at ratio 0, `partial` for
        // 1..=99 and `full` at 100, including the clamp and the saturating
        // usize::MAX rows.
        let cases: [(&[(usize, usize)], &str); 10] = [
            (&[], "spread: none"),                         // empty slice: ratio 0
            (&[(47, 500)], "spread: none"),                // single: zero spread
            (&[(0, 0)], "spread: none"),                   // zero attempted total -> 0
            (&[(7, 500), (7, 500)], "spread: none"),       // equal solved counts -> 0
            (&[(47, 500), (3, 10)], "spread: partial"),    // ratio 8
            (&[(1, 3), (0, 3)], "spread: partial"),        // ratio 16
            (&[(0, 500), (500, 500)], "spread: partial"),  // ratio 50
            (&[(usize::MAX, usize::MAX)], "spread: none"), // max full solve: zero spread
            (
                &[(usize::MAX - 1, usize::MAX), (0, usize::MAX)],
                "spread: partial",
            ), // ratio 99 with a saturating attempted total
            (&[(usize::MAX, 10), (0, 10)], "spread: full"), // impossible spread clamps to 100
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let label = render_spread_mode(&observations);
            assert_eq!(label, expected, "rows={rows:?}");
            assert!(
                !label.contains('\n') && !label.contains('\r'),
                "label must be a single line: {label:?}"
            );
            assert!(label.is_ascii(), "label must stay ASCII: {label:?}");
            // Deterministic: the same slice gives the same label.
            assert_eq!(
                render_spread_mode(&observations),
                render_spread_mode(&observations)
            );
        }
    }

    #[test]
    fn is_exactly_the_rendered_spread_mode() {
        // No new math: the label is exactly `spread: <mode>`, where the mode is
        // the very token `spread_mode` reports, so the two can never disagree.
        let cases: [&[(usize, usize)]; 11] = [
            &[],
            &[(47, 500)],
            &[(0, 0)],
            &[(7, 500), (7, 500)],
            &[(47, 500), (3, 10)],
            &[(1, 3), (0, 3)],
            &[(0, 500), (500, 500)],
            &[(usize::MAX, usize::MAX)],
            &[(usize::MAX - 1, usize::MAX), (0, usize::MAX)],
            &[(usize::MAX, 10), (0, 10)],
            &[(usize::MAX, usize::MAX), (0, 1)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let expected = format!("spread: {}", spread_mode(&observations));
            let label = render_spread_mode(&observations);
            assert_eq!(label, expected, "rows={rows:?}");
            assert!(label.is_ascii(), "label must stay ASCII: {label:?}");
        }
    }
}

#[cfg(test)]
mod mode_count_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_counts_for_empty_single_and_mixed() {
        // (rows of (solved, total), expected number of modes) — exactly the
        // slice length, regardless of the counts or metadata in any row.
        let cases: [(&[(usize, usize)], usize); 5] = [
            (&[], 0),                         // empty slice: zero modes
            (&[(47, 500)], 1),                // single observation
            (&[(47, 500), (3, 10)], 2),       // mixed: two rows
            (&[(0, 0), (10, 10), (7, 7)], 3), // mixed: three rows, incl. zero trials
            (&[(usize::MAX, 1), (0, 0)], 2),  // mixed: malformed rows still count
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            assert_eq!(mode_count(&observations), expected, "rows={rows:?}");
            // Deterministic: the same slice gives the same count.
            assert_eq!(mode_count(&observations), mode_count(&observations));
        }
    }

    #[test]
    fn is_exactly_the_slice_length_and_ignores_every_field() {
        // Pure composition: the count is the very `len()` of the slice, never a
        // second count derived from the rows' contents.
        let observations = vec![
            observation(47, 500),
            observation(0, 0),
            observation(usize::MAX, 1),
        ];
        assert_eq!(mode_count(&observations), observations.len());

        // Malformed or missing metadata cannot change how many modes there are:
        // a row counts as one mode whatever its fields say.
        let mut row = observation(47, 500);
        row.seed = None;
        row.dataset.clear();
        row.ci_method = "";
        row.ci = None;
        row.scorer.clear();
        row.provenance.clear();
        row.metric.clear();
        row.solved = usize::MAX;
        row.total = 0;
        assert_eq!(mode_count(&[row]), 1);
    }
}

#[cfg(test)]
mod mode_labels_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_labels_for_empty_single_mixed_clamp_and_overflow() {
        // (rows of (solved, total), expected per-row tokens) — each row is
        // classified on its own via `spread_label`, so every single-row label is
        // `none` (zero solved-count spread) regardless of what the other rows
        // say. Input order and duplicates are preserved verbatim.
        let cases: [(&[(usize, usize)], &[&str]); 7] = [
            (&[], &[]),                // empty slice: no labels at all
            (&[(47, 500)], &["none"]), // single observation
            (&[(47, 500), (3, 10), (0, 0)], &["none", "none", "none"]), // mixed rows: the whole slice would read `partial`
            (
                &[(47, 500), (47, 500), (47, 500)],
                &["none", "none", "none"],
            ), // duplicate rows keep duplicate tokens
            (&[(usize::MAX, 10), (0, 10)], &["none", "none"]), // clamp row: the whole slice would read `full`
            (&[(usize::MAX, usize::MAX), (0, 1)], &["none", "none"]), // overflow row: the whole slice would read `full`
            (
                &[(usize::MAX - 1, usize::MAX), (0, usize::MAX)],
                &["none", "none"],
            ), // large, near-full row: the whole slice would read `partial`
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let labels = mode_labels(&observations);
            assert_eq!(labels, expected.to_vec(), "rows={rows:?}");
            for label in &labels {
                assert!(
                    matches!(*label, "none" | "partial" | "full"),
                    "only the three-way spread tokens are valid: {label:?}"
                );
                assert!(
                    !label.contains('\n') && !label.contains(' '),
                    "token must be a single fixed word: {label:?}"
                );
            }
            // Deterministic: the same slice gives the same labels.
            assert_eq!(labels, mode_labels(&observations));
        }
    }

    #[test]
    fn is_one_spread_label_per_row_in_input_order() {
        // No new classification: each entry is exactly `spread_label` applied to
        // that row alone, so order and duplication come straight from the slice.
        let cases: [&[(usize, usize)]; 6] = [
            &[],
            &[(47, 500)],
            &[(47, 500), (3, 10), (0, 0)],
            &[(7, 7), (7, 7), (7, 7)],
            &[(usize::MAX, 10), (0, 10)],
            &[(usize::MAX, usize::MAX), (0, 1)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let expected: Vec<&str> = observations
                .iter()
                .map(|row| spread_label(std::slice::from_ref(row)))
                .collect();
            let labels = mode_labels(&observations);
            assert_eq!(labels, expected, "rows={rows:?}");
            assert_eq!(labels.len(), mode_count(&observations), "rows={rows:?}");
        }
    }

    #[test]
    fn does_not_use_the_whole_slice_label() {
        // The per-row labels are not the whole-slice coverage token repeated:
        // a multi-row slice can be `partial`/`full` as a whole while each of its
        // rows is `none` on its own.
        let cases: [&[(usize, usize)]; 5] = [
            &[(47, 500), (3, 10)],
            &[(1, 3), (0, 3)],
            &[(0, 500), (500, 500)],
            &[(usize::MAX, 10), (0, 10)],
            &[(usize::MAX, usize::MAX), (0, 1)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let whole = spread_label(&observations);
            assert_ne!(whole, "none", "rows must form a non-none whole: {rows:?}");
            let labels = mode_labels(&observations);
            assert_eq!(labels, vec!["none"; observations.len()], "rows={rows:?}");
            assert!(
                labels.iter().all(|label| *label != whole),
                "per-row labels must not borrow the whole-slice label: {rows:?}"
            );
        }
    }

    #[test]
    fn ignores_every_field_except_the_rows_own_counts() {
        // Malformed or missing metadata cannot change a row's token: only the
        // solved/total counts that `spread_label` reads are consulted.
        let mut rows = [observation(47, 500), observation(3, 10)];
        for row in &mut rows {
            row.seed = None;
            row.dataset.clear();
            row.ci_method = "";
            row.ci = None;
            row.scorer.clear();
            row.provenance.clear();
            row.metric.clear();
        }
        assert_eq!(mode_labels(&rows), vec!["none", "none"]);
    }
}

#[cfg(test)]
mod mode_label_set_tests {
    use super::*;

    fn observation(solved: usize, total: usize) -> Observation {
        Observation {
            solved,
            total,
            ci: Some((0.0, 1.0)),
            ci_method: "bootstrap percentile, 95%",
            dataset: "suite v1 (100q)".to_owned(),
            scorer: "judge-v3".to_owned(),
            provenance: "self-measured".to_owned(),
            seed: Some(7),
            observed_at: "2026-12-13".to_owned(),
            metric: "strict exact match".to_owned(),
        }
    }

    #[test]
    fn exact_sets_for_empty_single_mixed_duplicates_and_clamp() {
        // (rows of (solved, total), expected distinct tokens) — each row's token
        // comes from `mode_labels`, and repeats collapse to one. A single row
        // always reads `none` (zero solved-count spread), so every non-empty
        // slice collapses to that one token whatever its rows' counts say.
        let cases: [(&[(usize, usize)], &[&str]); 7] = [
            (&[], &[]),                                       // empty slice: no labels at all
            (&[(47, 500)], &["none"]),                        // single observation
            (&[(47, 500), (3, 10), (0, 0)], &["none"]),       // mixed rows collapse to one token
            (&[(47, 500), (47, 500), (47, 500)], &["none"]),  // duplicates collapse to one token
            (&[(usize::MAX, 10), (0, 10)], &["none"]),        // clamp row: solved > total saturates
            (&[(usize::MAX, usize::MAX), (0, 1)], &["none"]), // overflow row
            (&[(usize::MAX - 1, usize::MAX), (0, usize::MAX)], &["none"]), // near-full row
        ];

        for (rows, expected) in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            assert_eq!(
                mode_label_set(&observations),
                expected.to_vec(),
                "rows={rows:?}"
            );
            for label in mode_label_set(&observations) {
                assert!(
                    matches!(label, "none" | "partial" | "full"),
                    "only the three-way spread tokens are valid: {label:?}"
                );
                assert!(
                    !label.contains('\n') && !label.contains(' '),
                    "token must be a single fixed word: {label:?}"
                );
            }
            // Deterministic: the same slice gives the same set.
            assert_eq!(mode_label_set(&observations), mode_label_set(&observations));
        }
    }

    #[test]
    fn is_exactly_deduplicated_mode_labels_in_first_occurrence_order() {
        // No new classification: the set is the very tokens `mode_labels`
        // reports, with later repeats dropped and first occurrences kept in
        // place — so order and membership come straight from that helper.
        let cases: [&[(usize, usize)]; 6] = [
            &[],
            &[(47, 500)],
            &[(47, 500), (3, 10), (0, 0)],
            &[(7, 7), (7, 7), (7, 7)],
            &[(usize::MAX, 10), (0, 10)],
            &[(usize::MAX, usize::MAX), (0, 1)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let mut expected: Vec<&'static str> = Vec::new();
            for label in mode_labels(&observations) {
                if !expected.contains(&label) {
                    expected.push(label);
                }
            }
            assert_eq!(mode_label_set(&observations), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn never_invents_a_token_mode_labels_did_not_report() {
        // Composition guarantee: every token in the set is one that
        // `mode_labels` actually produced, and each appears at most once.
        let cases: [&[(usize, usize)]; 5] = [
            &[],
            &[(47, 500)],
            &[(47, 500), (3, 10), (0, 0)],
            &[(usize::MAX, 10), (0, 10)],
            &[(usize::MAX, usize::MAX), (0, 1)],
        ];

        for rows in cases {
            let observations: Vec<Observation> = rows
                .iter()
                .map(|&(solved, total)| observation(solved, total))
                .collect();
            let labels = mode_labels(&observations);
            let set = mode_label_set(&observations);
            for label in &set {
                assert!(labels.contains(label), "token not reported: {label:?}");
            }
            for label in &set {
                assert_eq!(
                    set.iter().filter(|candidate| *candidate == label).count(),
                    1,
                    "duplicate token in set: {label:?}"
                );
            }
            assert!(set.len() <= labels.len(), "rows={rows:?}");
        }
    }
}
