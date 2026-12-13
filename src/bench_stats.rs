//! Honest comparative statistics for a "#1" benchmark claim.
//!
//! A bare "our model scored higher" is not a claim worth publishing. This
//! module only produces a [`Verdict::Win`] when three conditions all hold:
//!
//! 1. **Paired.** Candidate and baseline were measured on the *same* tasks in
//!    the *same* runs. A mismatch in the task ids on the two sides is refused,
//!    never averaged away.
//! 2. **Held-out.** The verdict is computed on a task split reserved for the
//!    comparison, not on the tasks used to pick a configuration. The reported
//!    mean and interval are the paired per-task differences
//!    (`candidate - baseline`) on that held-out split.
//! 3. **Supported by the interval.** The 95% percentile-bootstrap confidence
//!    interval on the *held-out* mean difference has its lower bound strictly
//!    above zero. A point estimate alone is not enough.
//!
//! Missing values are refused, not zero-filled: an absent or non-finite score
//! would bias a difference downward and manufacture a win. A run that covers
//! fewer tasks than expected is not refused — it is *labelled* `incomplete-run`
//! and reported with its real denominator, but it can never yield a win.
//!
//! The module is pure (`std` plus `serde` for report serialization) so it can
//! be exercised through a path-included integration test before it is wired
//! into the CLI.

use std::collections::HashMap;

use serde::Serialize;

/// Default number of paired repetitions (N).
pub const DEFAULT_N_RUNS: usize = 3;
/// Default bootstrap resample count.
pub const DEFAULT_BOOTSTRAP: usize = 10_000;
/// Default confidence level.
pub const DEFAULT_CI_LEVEL: f64 = 0.95;

/// A percentile-bootstrap confidence interval on a mean.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ConfidenceInterval {
    pub level: f64,
    pub lower: f64,
    pub upper: f64,
}

/// The verdict of a matched, held-out comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Verdict {
    /// Candidate is significantly ahead on the held-out split.
    Win,
    /// The comparison ran, but the evidence does not support a win.
    NoWin,
}

impl Verdict {
    /// The canonical label for this verdict, drawn from the enum's own
    /// vocabulary so a label can never drift from the variant it names.
    pub fn as_str(&self) -> &'static str {
        match self {
            Verdict::Win => "win",
            Verdict::NoWin => "no-win",
        }
    }
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a comparison could not be computed honestly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Refusal {
    /// Candidate and baseline were not measured on the same task ids.
    Unpaired { detail: String },
    /// A required score was absent or non-finite; refusing to treat it as zero.
    MissingData { detail: String },
    /// The request itself was ill-formed (bad counts, unknown held-out id, ...).
    Invalid { detail: String },
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Unpaired { detail } => write!(f, "unpaired comparison: {detail}"),
            Refusal::MissingData { detail } => write!(f, "missing data: {detail}"),
            Refusal::Invalid { detail } => write!(f, "invalid comparison: {detail}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// One task's score on one side of one run. `None` is missing data, never zero.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TaskScore {
    pub task_id: String,
    pub score: Option<f64>,
}

/// One repetition's scores for a single configuration.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunScores {
    pub run: usize,
    pub scores: Vec<TaskScore>,
}

/// Input to a paired, held-out comparison.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PairedBench {
    pub candidate_name: String,
    pub baseline_name: String,
    /// Expected number of repetitions (N = 3 by default).
    pub n_runs: usize,
    /// The full task set: defines the pairing key and the per-run denominator.
    pub task_ids: Vec<String>,
    /// Candidate scores, one entry per run.
    pub candidate_runs: Vec<RunScores>,
    /// Baseline scores, one entry per run, on the same task ids.
    pub baseline_runs: Vec<RunScores>,
    /// Task ids reserved for the verdict (subset of `task_ids`).
    pub held_out: Vec<String>,
    /// Seed for the deterministic bootstrap resampler.
    pub seed: u64,
}

/// A computed, honest comparison report.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub candidate: String,
    pub baseline: String,
    /// States the design: "paired, held-out".
    pub method: String,
    pub n_runs: usize,
    /// False when at least one run covered fewer tasks than expected.
    pub runs_complete: bool,
    /// Human label, e.g. "paired, held-out, incomplete-run (2/3 tasks per run)".
    pub label: String,
    /// Held-out tasks actually paired across runs (the CI sample size).
    pub denominator: usize,
    /// Tasks present in the first run (actual count).
    pub tasks_per_run: usize,
    /// Tasks expected per run.
    pub expected_tasks_per_run: usize,
    /// Mean paired difference (candidate - baseline) on the held-out split.
    pub mean_difference: f64,
    pub ci: ConfidenceInterval,
    /// True only when the baseline matched on every task and every run.
    pub baseline_matched: bool,
    pub verdict: Verdict,
    /// One-line summary that names the comparison as paired and held-out.
    pub summary: String,
}

/// Percentile-bootstrap CI on the mean of `values`.
///
/// Deterministic for a given `seed`: resamples are drawn with a private
/// xorshift64 generator, so a published interval can be reproduced exactly.
/// Fewer than two values cannot support an interval and yields `NaN` bounds;
/// callers keep such cases out of a verdict (see [`compare`]).
pub fn bootstrap_ci(
    values: &[f64],
    level: f64,
    n_resamples: usize,
    seed: u64,
) -> ConfidenceInterval {
    let n = values.len();
    if n < 2 || n_resamples == 0 {
        return ConfidenceInterval {
            level,
            lower: f64::NAN,
            upper: f64::NAN,
        };
    }

    let mut rng = XorShift64::new(seed);
    let mut means = Vec::with_capacity(n_resamples);
    for _ in 0..n_resamples {
        let mut sum = 0.0;
        for _ in 0..n {
            sum += values[(rng.next() % n as u64) as usize];
        }
        means.push(sum / n as f64);
    }
    means.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

    let alpha = (1.0 - level) / 2.0;
    let lo = ((alpha * n_resamples as f64).floor() as usize).min(n_resamples - 1);
    let hi = (((1.0 - alpha) * n_resamples as f64).floor() as usize)
        .min(n_resamples - 1)
        .max(lo);
    ConfidenceInterval {
        level,
        lower: means[lo],
        upper: means[hi],
    }
}

/// Run a paired, held-out comparison.
///
/// Returns [`Refusal`] instead of a report when the data cannot support an
/// honest comparison: unpaired task sets, missing scores, or an ill-formed
/// request. Incomplete runs are reported with a label and a real denominator,
/// but never produce a [`Verdict::Win`].
pub fn compare(bench: &PairedBench) -> Result<Report, Refusal> {
    if bench.n_runs == 0 {
        return Err(Refusal::Invalid {
            detail: "n_runs must be greater than zero".to_string(),
        });
    }
    if bench.task_ids.is_empty() {
        return Err(Refusal::Invalid {
            detail: "task_ids must not be empty".to_string(),
        });
    }
    if bench.held_out.is_empty() {
        return Err(Refusal::Invalid {
            detail: "held_out must name at least two tasks for a CI".to_string(),
        });
    }

    validate_unique(&bench.task_ids, "task_ids")?;

    let mut expected: HashMap<&str, ()> = HashMap::with_capacity(bench.task_ids.len());
    for id in &bench.task_ids {
        expected.insert(id.as_str(), ());
    }

    let mut held_out_seen: HashMap<&str, ()> = HashMap::new();
    let mut held_out_tasks: Vec<&str> = Vec::new();
    for id in &bench.held_out {
        if !expected.contains_key(id.as_str()) {
            return Err(Refusal::Invalid {
                detail: format!("held-out task '{id}' is not in task_ids"),
            });
        }
        if held_out_seen.insert(id.as_str(), ()).is_none() {
            held_out_tasks.push(id.as_str());
        }
    }

    if bench.candidate_runs.len() != bench.n_runs || bench.baseline_runs.len() != bench.n_runs {
        return Err(Refusal::Invalid {
            detail: format!(
                "expected {} runs per side, got candidate={} baseline={}",
                bench.n_runs,
                bench.candidate_runs.len(),
                bench.baseline_runs.len()
            ),
        });
    }

    // Build and validate each run's paired maps. Refusal happens here, before
    // any statistic is computed, so no missing value can reach a mean as zero.
    let mut run_maps: Vec<(HashMap<String, f64>, HashMap<String, f64>)> =
        Vec::with_capacity(bench.n_runs);
    let mut all_complete = true;
    let mut first_run_count = 0usize;

    for (index, (cand, base)) in bench
        .candidate_runs
        .iter()
        .zip(bench.baseline_runs.iter())
        .enumerate()
    {
        if cand.run != index || base.run != index {
            return Err(Refusal::Invalid {
                detail: format!("run indices must be 0..{} in order", bench.n_runs),
            });
        }
        let candidate_map = to_map(&cand.scores, "candidate", index)?;
        let baseline_map = to_map(&base.scores, "baseline", index)?;

        let candidate_keys: std::collections::HashSet<&str> =
            candidate_map.keys().map(String::as_str).collect();
        let baseline_keys: std::collections::HashSet<&str> =
            baseline_map.keys().map(String::as_str).collect();
        if candidate_keys != baseline_keys {
            return Err(Refusal::Unpaired {
                detail: format!(
                    "run {index}: candidate and baseline were measured on different task ids"
                ),
            });
        }
        if candidate_keys.iter().any(|id| !expected.contains_key(*id)) {
            return Err(Refusal::Invalid {
                detail: format!("run {index}: a measured task id is not in task_ids"),
            });
        }

        if index == 0 {
            first_run_count = candidate_map.len();
        }
        if candidate_map.len() != bench.task_ids.len() {
            all_complete = false;
        }
        run_maps.push((candidate_map, baseline_map));
    }

    // Per-task mean paired difference on the held-out split. A task absent in
    // every run is excluded from the denominator rather than counted as zero.
    let mut held_out_differences: Vec<f64> = Vec::new();
    for task in held_out_tasks {
        let mut diffs = Vec::with_capacity(bench.n_runs);
        for (candidate_map, baseline_map) in &run_maps {
            if let (Some(c), Some(b)) = (candidate_map.get(task), baseline_map.get(task)) {
                diffs.push(c - b);
            }
        }
        if diffs.is_empty() {
            continue;
        }
        held_out_differences.push(diffs.iter().sum::<f64>() / diffs.len() as f64);
    }
    if held_out_differences.len() < 2 {
        return Err(Refusal::Invalid {
            detail: "fewer than two held-out tasks have a paired score in every run".to_string(),
        });
    }

    let mean_difference =
        held_out_differences.iter().sum::<f64>() / held_out_differences.len() as f64;
    let ci = bootstrap_ci(
        &held_out_differences,
        DEFAULT_CI_LEVEL,
        DEFAULT_BOOTSTRAP,
        bench.seed,
    );

    // The baseline is "matched" only when it covered the full task set on
    // every run (pairing itself was already enforced above).
    let baseline_matched = all_complete;
    let verdict = if baseline_matched && ci.lower > 0.0 {
        Verdict::Win
    } else {
        Verdict::NoWin
    };

    let label = if all_complete {
        "paired, held-out, complete".to_string()
    } else {
        format!(
            "paired, held-out, incomplete-run ({}/{} tasks per run)",
            first_run_count,
            bench.task_ids.len()
        )
    };
    let summary = format!(
        "{} vs {}: paired, held-out over {} tasks, N={} runs; mean paired difference {:+.4}, \
         95% CI [{:.4}, {:.4}] ({}); baseline_matched={}; verdict={}",
        bench.candidate_name,
        bench.baseline_name,
        held_out_differences.len(),
        bench.n_runs,
        mean_difference,
        ci.lower,
        ci.upper,
        label,
        baseline_matched,
        verdict,
    );

    Ok(Report {
        candidate: bench.candidate_name.clone(),
        baseline: bench.baseline_name.clone(),
        method: "paired, held-out".to_string(),
        n_runs: bench.n_runs,
        runs_complete: all_complete,
        label,
        denominator: held_out_differences.len(),
        tasks_per_run: first_run_count,
        expected_tasks_per_run: bench.task_ids.len(),
        mean_difference,
        ci,
        baseline_matched,
        verdict,
        summary,
    })
}

/// Format one statistic with the module's fixed four-decimal style, or `n/a`
/// when the value is not finite. `signed` prefixes `+` to positive values,
/// matching the mean-difference formatting in [`compare`].
fn format_statistic(value: f64, signed: bool) -> String {
    if !value.is_finite() {
        return "n/a".to_string();
    }
    if signed {
        format!("{value:+.4}")
    } else {
        format!("{value:.4}")
    }
}

/// Render a compact, single-line summary of a [`Report`] for display.
///
/// Pure and deterministic: the text is derived only from the report's own
/// fields, with no clock, randomness or I/O. A non-finite mean or CI bound
/// renders as `n/a`, so `NaN` and infinity never leak into user-facing text.
/// Counts are plain base-10 integers and floats keep the fixed four-decimal
/// style used by [`compare`].
pub fn render_report_summary(report: &Report) -> String {
    format!(
        "{} vs {}: mean {}, CI [{}, {}], n={}, {}",
        report.candidate,
        report.baseline,
        format_statistic(report.mean_difference, true),
        format_statistic(report.ci.lower, false),
        format_statistic(report.ci.upper, false),
        report.denominator,
        report.verdict,
    )
}

/// Win/no-win tallies over a slice of comparison reports.
///
/// The two fields mirror the labels of [`Verdict`]: `win` for [`Verdict::Win`]
/// and `no_win` for [`Verdict::NoWin`]. Every increment saturates, so a tally
/// can never wrap even for an absurdly large input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VerdictCounts {
    pub win: usize,
    pub no_win: usize,
}

/// Count how many reports carry each [`Verdict`].
///
/// Pure and deterministic: the tallies are derived only from the reports'
/// `verdict` fields, with no clock, randomness or I/O. Counts use saturating
/// addition so they can never overflow.
pub fn verdict_counts(reports: &[&Report]) -> VerdictCounts {
    let mut counts = VerdictCounts { win: 0, no_win: 0 };
    for report in reports {
        match report.verdict {
            Verdict::Win => counts.win = counts.win.saturating_add(1),
            Verdict::NoWin => counts.no_win = counts.no_win.saturating_add(1),
        }
    }
    counts
}

/// Integer win percentage over a [`VerdictCounts`] tally.
///
/// Returns `win * 100 / (win + no_win)` as a whole percent, computed through a
/// `u128` intermediate so neither the sum nor the scaled numerator can overflow
/// even when both counts are [`usize::MAX`]. With no verdicts at all the rate is
/// defined as `0`; the result is clamped to `100`. Pure and deterministic: no
/// floats, clock, randomness or I/O.
pub fn win_rate(counts: &VerdictCounts) -> u32 {
    let win = counts.win as u128;
    let no_win = counts.no_win as u128;
    let total = win + no_win;
    if total == 0 {
        return 0;
    }
    let percent = win * 100 / total;
    percent.min(100) as u32
}

/// Integer no-win percentage over a [`VerdictCounts`] tally.
///
/// Defined purely by composition as `100 - win_rate(counts)`: the complement
/// of the win percentage. It inherits [`win_rate`]'s overflow-safe `u128`
/// arithmetic and clamped `0..=100` result, so the subtraction cannot
/// underflow — even for an empty tally, where the win rate is `0` and the
/// no-win rate is therefore `100`. Pure and deterministic: no floats, clock,
/// randomness or I/O.
pub fn no_win_rate(counts: &VerdictCounts) -> u32 {
    100 - win_rate(counts)
}

/// Win-count accessor over a [`VerdictCounts`] tally.
///
/// Defined purely by composition as `counts.win`: the exact number of
/// [`Verdict::Win`] reports in the tally, returned verbatim as a `usize`.
/// There is no arithmetic, saturation, floating point, clock, randomness or
/// I/O, so the result is exact even at [`usize::MAX`] — no overflow is possible
/// because the value is copied, never computed. Pure and deterministic.
pub fn win_count(counts: &VerdictCounts) -> usize {
    counts.win
}

/// No-win count accessor over a [`VerdictCounts`] tally.
///
/// Defined purely by composition as `counts.no_win`: the exact number of
/// [`Verdict::NoWin`] reports in the tally, returned verbatim as a `usize`.
/// There is no arithmetic, saturation, floating point, clock, randomness or
/// I/O, so the result is exact even at [`usize::MAX`] — no overflow is possible
/// because the value is copied, never computed. Pure and deterministic.
pub fn no_win_count(counts: &VerdictCounts) -> usize {
    counts.no_win
}

/// Total number of verdicts in a [`VerdictCounts`] tally.
///
/// Defined purely by composition as
/// `win_count(counts).saturating_add(no_win_count(counts))`: the exact sum of
/// the [`Verdict::Win`] and [`Verdict::NoWin`] tallies. Saturating addition is
/// used instead of `+` so an absurd tally cannot wrap — at [`usize::MAX`] on
/// both sides the total saturates to [`usize::MAX`] rather than overflowing.
/// Pure and deterministic: no clock, randomness, floating point or I/O.
pub fn verdict_total(counts: &VerdictCounts) -> usize {
    win_count(counts).saturating_add(no_win_count(counts))
}

/// The two verdict rates as one `[win, no_win]` pair of percentages.
///
/// Defined purely by composition as `[win_rate(counts), no_win_rate(counts)]`:
/// element 0 is [`win_rate`] and element 1 is [`no_win_rate`], in that order.
/// It inherits their overflow-safe `u128` arithmetic, clamped `0..=100` results
/// and complementary semantics, so the two elements always sum to exactly
/// `100` — including for an empty tally, which yields `[0, 100]`. Pure and
/// deterministic: no floats, clock, randomness or I/O.
pub fn verdict_share(counts: &VerdictCounts) -> [u32; 2] {
    [win_rate(counts), no_win_rate(counts)]
}

/// The real verdict labels, in [`Verdict`] declaration order.
///
/// Ordered as the enum is declared — [`Verdict::Win`] first, then
/// [`Verdict::NoWin`] — so the list mirrors the vocabulary rather than any
/// display or tally convention. Every element comes from [`Verdict::as_str`],
/// so a label cannot drift from the variant it names. A fresh `Vec` is
/// allocated on each call: the strings are `'static`, but the container is
/// owned by the caller and may be mutated freely without affecting any other
/// call. Pure and deterministic: no clock, randomness, floats or I/O.
pub fn verdict_labels() -> Vec<&'static str> {
    vec![Verdict::Win.as_str(), Verdict::NoWin.as_str()]
}

/// Exact position of a verdict label in [`verdict_labels`].
///
/// Returns `Some(0)` for `"win"` and `Some(1)` for `"no-win"` — the index each
/// label occupies in [`verdict_labels`] — and `None` for any other string.
/// Matching is exact and case-sensitive: a blank label, a case variant such as
/// `"WIN"` or `"No-Win"`, and unknown labels all return `None`. The position is
/// derived from [`verdict_labels`] itself, so this helper can never disagree
/// with that list, even if the verdict vocabulary changes later. Pure and
/// deterministic: no clock, randomness, floats or I/O.
pub fn verdict_index(label: &str) -> Option<usize> {
    verdict_labels()
        .iter()
        .position(|candidate| *candidate == label)
}

/// The verdict label at a position in [`verdict_labels`].
///
/// Defined purely by composition as `verdict_labels().get(index).copied()`:
/// element `0` is `"win"` and element `1` is `"no-win"`, matching the order in
/// [`verdict_labels`]. Any index past the end — including [`usize::MAX`] —
/// returns `None`. Because the label is drawn from [`verdict_labels`] itself,
/// it can never disagree with that list, even if the verdict vocabulary
/// changes later. Pure and deterministic: no clock, randomness, floats or I/O.
pub fn verdict_label_at(index: usize) -> Option<&'static str> {
    verdict_labels().get(index).copied()
}

/// Verdict labels for a sequence of positions in [`verdict_labels`].
///
/// Defined purely by composition over [`verdict_label_at`]: every position in
/// `indices` is translated through that helper and appended in order, so this
/// function can never disagree with the verdict vocabulary. A position past
/// the end of [`verdict_labels`] (including [`usize::MAX`]) is skipped — no
/// placeholder, error or zero-fill — rather than stopping the mapping. Input
/// order and duplicates are preserved verbatim: a later, smaller index never
/// reorders an earlier one, and repeating an index repeats its label. The
/// result is a fresh `Vec`: the strings are `'static`, but the container is
/// owned by the caller and may be mutated freely without affecting any other
/// call. Pure and deterministic: no clock, randomness, floats or I/O.
pub fn verdict_labels_slice(indices: &[usize]) -> Vec<&'static str> {
    indices
        .iter()
        .filter_map(|index| verdict_label_at(*index))
        .collect()
}

/// The set of verdict labels named by a sequence of positions.
///
/// Defined purely by composition over [`verdict_labels_slice`] and
/// [`verdict_labels`]: the labels of the in-range positions are collected,
/// deduplicated and emitted in enum declaration order — [`Verdict::Win`]
/// (`"win"`) first, then [`Verdict::NoWin`] (`"no-win"`). Input order and
/// duplicates therefore do not affect the result, and an index out of range
/// (including [`usize::MAX`]) contributes nothing. Because the output is a
/// subset of [`verdict_labels`] taken in that list's own order, it can never
/// disagree with the verdict vocabulary, even if that vocabulary changes
/// later. The result is a fresh `Vec`: the strings are `'static`, but the
/// container is owned by the caller and may be mutated freely without
/// affecting any other call. Pure and deterministic: no clock, randomness,
/// floats or I/O.
pub fn verdict_label_set(indices: &[usize]) -> Vec<&'static str> {
    let present = verdict_labels_slice(indices);
    verdict_labels()
        .into_iter()
        .filter(|label| present.contains(label))
        .collect()
}

/// The allowed subset of a verdict-label set.
///
/// Defined purely by composition over [`verdict_label_set`]: that helper first
/// yields the in-range positions' labels, deduplicated and in declaration order
/// ([`Verdict::Win`]'s `"win"` first, then [`Verdict::NoWin`]'s `"no-win"`), and
/// this helper keeps only those labels that also appear in `allowed`. Matching
/// is exact and case-sensitive, so a blank label, a case variant such as
/// `"WIN"`, or any unknown string in `allowed` simply never matches. Duplicate
/// entries in `allowed` have no extra effect, and an out-of-range index in
/// `indices` contributes nothing via [`verdict_label_set`]. Because the source
/// is already in declaration order and filtering is stable, the result stays
/// in declaration order regardless of the order of `indices` or `allowed`.
/// The result is a fresh `Vec`: the strings are `'static`, but the container is
/// owned by the caller and may be mutated freely without affecting any other
/// call. Pure and deterministic: no clock, randomness, floats or I/O.
pub fn verdict_subset(indices: &[usize], allowed: &[&str]) -> Vec<&'static str> {
    verdict_label_set(indices)
        .into_iter()
        .filter(|label| allowed.contains(label))
        .collect()
}

/// Verdict labels for an indices/allowed pair, returned as a fresh vector.
///
/// Defined purely by composition as `verdict_subset(indices, allowed)`: this
/// helper delegates every decision to [`verdict_subset`] and adds no logic of
/// its own, so it can never disagree with that helper or with the verdict
/// vocabulary. It inherits [`verdict_subset`]'s semantics in full — out-of-range
/// indices (including [`usize::MAX`]) and unknown or case-mismatched `allowed`
/// entries contribute nothing, duplicate indices and duplicate `allowed`
/// entries are collapsed by [`verdict_label_set`], and only labels present in
/// `allowed` are returned, in declaration order ([`Verdict::Win`]'s `"win"`
/// first, then [`Verdict::NoWin`]'s `"no-win"`). The result is a fresh `Vec`:
/// the strings are `'static`, but the container is owned by the caller and may
/// be mutated freely without affecting any other call. Pure and deterministic:
/// no clock, randomness, floats or I/O.
pub fn verdict_subset_labels(indices: &[usize], allowed: &[&str]) -> Vec<&'static str> {
    verdict_subset(indices, allowed)
}

/// Verdict labels for an indices/allowed pair, returned as a set-like vector.
///
/// Defined purely by composition as `verdict_subset_labels(indices, allowed)`:
/// this helper delegates every decision to [`verdict_subset_labels`] and adds
/// no logic of its own, so it can never disagree with that helper or with the
/// verdict vocabulary. It inherits [`verdict_subset_labels`]'s semantics in
/// full — out-of-range indices (including [`usize::MAX`]) and unknown or
/// case-mismatched `allowed` entries contribute nothing, duplicate indices and
/// duplicate `allowed` entries are collapsed by [`verdict_label_set`], and only
/// labels present in `allowed` are returned, deduplicated and in declaration
/// order ([`Verdict::Win`]'s `"win"` first, then [`Verdict::NoWin`]'s
/// `"no-win"`). The result is a fresh `Vec`: the strings are `'static`, but the
/// container is owned by the caller and may be mutated freely without
/// affecting any other call. Pure and deterministic: no clock, randomness,
/// floats or I/O.
pub fn verdict_subset_label_set(indices: &[usize], allowed: &[&str]) -> Vec<&'static str> {
    verdict_subset_labels(indices, allowed)
}

/// Verdict labels for an indices/allowed pair, returned as a set-like vector.
///
/// Defined purely by composition as `verdict_subset_label_set(indices, allowed)`:
/// this helper delegates every decision to [`verdict_subset_label_set`] and adds
/// no logic of its own, so it can never disagree with that helper or with the
/// verdict vocabulary. It inherits [`verdict_subset_label_set`]'s semantics in
/// full — out-of-range indices (including [`usize::MAX`]) and unknown or
/// case-mismatched `allowed` entries contribute nothing, duplicate indices and
/// duplicate `allowed` entries are collapsed, and only labels present in
/// `allowed` are returned, deduplicated and in declaration order
/// ([`Verdict::Win`]'s `"win"` first, then [`Verdict::NoWin`]'s `"no-win"`).
/// The result is a fresh `Vec`: the strings are `'static`, but the container is
/// owned by the caller and may be mutated freely without affecting any other
/// call. Pure and deterministic: no clock, randomness, floats or I/O.
pub fn verdict_subset_set(indices: &[usize], allowed: &[&str]) -> Vec<&'static str> {
    verdict_subset_label_set(indices, allowed)
}

/// Number of labels in the allowed subset of a verdict-label set.
///
/// Defined purely by composition as `verdict_subset(indices, allowed).len()`:
/// the exact length of the vector [`verdict_subset`] produces for the same
/// inputs, returned verbatim as a `usize`. It therefore inherits that helper's
/// semantics in full — out-of-range indices (including [`usize::MAX`]) and
/// unknown or case-mismatched `allowed` entries contribute nothing, duplicate
/// indices and duplicate `allowed` entries are collapsed by
/// [`verdict_label_set`], and only labels present in `allowed` are counted.
/// Because there are exactly two verdict labels, the result is always within
/// `0..=2`. There is no arithmetic beyond the length read, no saturation, no
/// floating point, clock, randomness or I/O, so the count is exact and can
/// never disagree with [`verdict_subset`]. Pure and deterministic.
pub fn verdict_subset_count(indices: &[usize], allowed: &[&str]) -> usize {
    verdict_subset(indices, allowed).len()
}

/// Convert one side's scores to a task-id -> score map, refusing missing data.
fn to_map(scores: &[TaskScore], side: &str, run: usize) -> Result<HashMap<String, f64>, Refusal> {
    let mut map = HashMap::with_capacity(scores.len());
    for entry in scores {
        if map.contains_key(&entry.task_id) {
            return Err(Refusal::Invalid {
                detail: format!("duplicate task '{}' in {side} run {run}", entry.task_id),
            });
        }
        let value = match entry.score {
            Some(v) if v.is_finite() => v,
            _ => {
                return Err(Refusal::MissingData {
                    detail: format!(
                        "{side} run {run} task '{}' has no finite score (refusing to treat it as zero)",
                        entry.task_id
                    ),
                });
            }
        };
        map.insert(entry.task_id.clone(), value);
    }
    Ok(map)
}

fn validate_unique(ids: &[String], what: &str) -> Result<(), Refusal> {
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for id in ids {
        if !seen.insert(id.as_str()) {
            return Err(Refusal::Invalid {
                detail: format!("duplicate id '{id}' in {what}"),
            });
        }
    }
    Ok(())
}

/// Tiny xorshift64 PRNG so results are reproducible without a new dependency.
struct XorShift64(u64);

impl XorShift64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type VerdictCase = (
        &'static str,
        &'static [usize],
        &'static [&'static str],
        Vec<&'static str>,
    );

    fn sample_report() -> Report {
        Report {
            candidate: "candidate".to_string(),
            baseline: "baseline".to_string(),
            method: "paired, held-out".to_string(),
            n_runs: 3,
            runs_complete: true,
            label: "paired, held-out, complete".to_string(),
            denominator: 5,
            tasks_per_run: 3,
            expected_tasks_per_run: 3,
            mean_difference: 1.0,
            ci: ConfidenceInterval {
                level: DEFAULT_CI_LEVEL,
                lower: 0.8,
                upper: 3.2,
            },
            baseline_matched: true,
            verdict: Verdict::Win,
            summary: String::new(),
        }
    }

    #[test]
    fn render_report_summary_exact_strings() {
        let base = sample_report();
        let zero_samples = Report {
            denominator: 0,
            ..base.clone()
        };
        let large_samples = Report {
            denominator: 12_345_678,
            ..base.clone()
        };
        let nan_mean = Report {
            mean_difference: f64::NAN,
            ..base.clone()
        };
        let inf_mean = Report {
            mean_difference: f64::INFINITY,
            ..base.clone()
        };
        let inf_bounds = Report {
            ci: ConfidenceInterval {
                lower: f64::INFINITY,
                upper: f64::NEG_INFINITY,
                ..base.ci
            },
            ..base.clone()
        };
        let negative_mean = Report {
            mean_difference: -0.5,
            verdict: Verdict::NoWin,
            ..base.clone()
        };

        let cases: &[(&str, &Report, &str)] = &[
            (
                "finite values",
                &base,
                "candidate vs baseline: mean +1.0000, CI [0.8000, 3.2000], n=5, win",
            ),
            (
                "zero samples",
                &zero_samples,
                "candidate vs baseline: mean +1.0000, CI [0.8000, 3.2000], n=0, win",
            ),
            (
                "large sample count is a plain integer",
                &large_samples,
                "candidate vs baseline: mean +1.0000, CI [0.8000, 3.2000], n=12345678, win",
            ),
            (
                "NaN mean renders n/a",
                &nan_mean,
                "candidate vs baseline: mean n/a, CI [0.8000, 3.2000], n=5, win",
            ),
            (
                "infinite mean renders n/a",
                &inf_mean,
                "candidate vs baseline: mean n/a, CI [0.8000, 3.2000], n=5, win",
            ),
            (
                "infinite CI bounds render n/a",
                &inf_bounds,
                "candidate vs baseline: mean +1.0000, CI [n/a, n/a], n=5, win",
            ),
            (
                "negative mean keeps its sign",
                &negative_mean,
                "candidate vs baseline: mean -0.5000, CI [0.8000, 3.2000], n=5, no-win",
            ),
        ];

        for (name, report, expected) in cases {
            assert_eq!(
                render_report_summary(report),
                *expected,
                "case '{name}' rendered differently"
            );
        }
    }

    #[test]
    fn render_report_summary_never_leaks_nan_or_inf() {
        let mut report = sample_report();
        report.mean_difference = f64::NAN;
        report.ci.lower = f64::INFINITY;
        report.ci.upper = f64::NEG_INFINITY;
        let out = render_report_summary(&report);
        assert!(!out.contains("NaN"), "{out}");
        assert!(!out.contains("inf"), "{out}");
        assert!(out.contains("n/a"), "{out}");
    }

    #[test]
    fn verdict_counts_table_driven() {
        let make = |verdict: Verdict| Report {
            verdict,
            ..sample_report()
        };

        let empty: Vec<&Report> = Vec::new();
        let all_win_reports: Vec<Report> = (0..3).map(|_| make(Verdict::Win)).collect();
        let all_no_win_reports: Vec<Report> = (0..4).map(|_| make(Verdict::NoWin)).collect();
        let mixed_reports: Vec<Report> = (0..5)
            .map(|i| {
                make(if i % 2 == 0 {
                    Verdict::Win
                } else {
                    Verdict::NoWin
                })
            })
            .collect();
        let all_win: Vec<&Report> = all_win_reports.iter().collect();
        let all_no_win: Vec<&Report> = all_no_win_reports.iter().collect();
        let mixed: Vec<&Report> = mixed_reports.iter().collect();

        // Large counts: reuse two owned reports so the input is cheap to build,
        // yet the tallies must stay exact at 50_000 per side.
        let one_win = make(Verdict::Win);
        let one_no_win = make(Verdict::NoWin);
        let large: Vec<&Report> = (0..100_000)
            .map(|i| if i % 2 == 0 { &one_win } else { &one_no_win })
            .collect();

        let cases: &[(&str, &[&Report], VerdictCounts)] = &[
            ("empty", &empty, VerdictCounts { win: 0, no_win: 0 }),
            ("all win", &all_win, VerdictCounts { win: 3, no_win: 0 }),
            (
                "all no-win",
                &all_no_win,
                VerdictCounts { win: 0, no_win: 4 },
            ),
            ("mixed", &mixed, VerdictCounts { win: 3, no_win: 2 }),
            (
                "large counts",
                &large,
                VerdictCounts {
                    win: 50_000,
                    no_win: 50_000,
                },
            ),
        ];

        for (name, reports, expected) in cases {
            assert_eq!(
                verdict_counts(reports),
                *expected,
                "case '{name}' counted differently"
            );
        }
    }

    #[test]
    fn win_rate_table_driven() {
        let cases: &[(&str, VerdictCounts, u32)] = &[
            ("zero verdicts", VerdictCounts { win: 0, no_win: 0 }, 0),
            ("all win", VerdictCounts { win: 3, no_win: 0 }, 100),
            ("all no-win", VerdictCounts { win: 0, no_win: 4 }, 0),
            ("mixed", VerdictCounts { win: 3, no_win: 2 }, 60),
            (
                "usize::MAX on both sides cannot overflow",
                VerdictCounts {
                    win: usize::MAX,
                    no_win: usize::MAX,
                },
                50,
            ),
        ];

        for (name, counts, expected) in cases {
            assert_eq!(
                win_rate(counts),
                *expected,
                "case '{name}' produced a different rate"
            );
        }
    }

    #[test]
    fn no_win_rate_table_driven() {
        let cases: &[(&str, VerdictCounts, u32)] = &[
            ("zero verdicts", VerdictCounts { win: 0, no_win: 0 }, 100),
            ("all win", VerdictCounts { win: 3, no_win: 0 }, 0),
            ("all no-win", VerdictCounts { win: 0, no_win: 4 }, 100),
            ("mixed", VerdictCounts { win: 3, no_win: 2 }, 40),
            (
                "integer truncation, one win in three",
                VerdictCounts { win: 1, no_win: 2 },
                67,
            ),
            (
                "usize::MAX on both sides cannot overflow",
                VerdictCounts {
                    win: usize::MAX,
                    no_win: usize::MAX,
                },
                50,
            ),
        ];

        for (name, counts, expected) in cases {
            assert_eq!(
                no_win_rate(counts),
                *expected,
                "case '{name}' produced a different no-win rate"
            );
            // Composition: the two rates are exact complements for every input.
            assert_eq!(
                no_win_rate(counts) + win_rate(counts),
                100,
                "case '{name}' rates are not complementary"
            );
        }
    }

    #[test]
    fn win_count_table_driven() {
        let cases: &[(&str, VerdictCounts, usize)] = &[
            ("empty / zero", VerdictCounts { win: 0, no_win: 0 }, 0),
            ("all win", VerdictCounts { win: 3, no_win: 0 }, 3),
            ("all no-win", VerdictCounts { win: 0, no_win: 4 }, 0),
            ("mixed", VerdictCounts { win: 3, no_win: 2 }, 3),
            (
                "win at usize::MAX cannot overflow",
                VerdictCounts {
                    win: usize::MAX,
                    no_win: 0,
                },
                usize::MAX,
            ),
            (
                "both at usize::MAX cannot overflow",
                VerdictCounts {
                    win: usize::MAX,
                    no_win: usize::MAX,
                },
                usize::MAX,
            ),
        ];

        for (name, counts, expected) in cases {
            assert_eq!(
                win_count(counts),
                *expected,
                "case '{name}' returned a different win count"
            );
            // Composition: the accessor must return the tally's `win` field
            // verbatim, with no arithmetic or clamping.
            assert_eq!(
                win_count(counts),
                counts.win,
                "case '{name}' did not just return counts.win"
            );
        }
    }

    #[test]
    fn no_win_count_table_driven() {
        let cases: &[(&str, VerdictCounts, usize)] = &[
            ("empty / zero", VerdictCounts { win: 0, no_win: 0 }, 0),
            ("all win", VerdictCounts { win: 3, no_win: 0 }, 0),
            ("all no-win", VerdictCounts { win: 0, no_win: 4 }, 4),
            ("mixed", VerdictCounts { win: 3, no_win: 2 }, 2),
            (
                "no-win at usize::MAX cannot overflow",
                VerdictCounts {
                    win: 0,
                    no_win: usize::MAX,
                },
                usize::MAX,
            ),
            (
                "both at usize::MAX cannot overflow",
                VerdictCounts {
                    win: usize::MAX,
                    no_win: usize::MAX,
                },
                usize::MAX,
            ),
        ];

        for (name, counts, expected) in cases {
            assert_eq!(
                no_win_count(counts),
                *expected,
                "case '{name}' returned a different no-win count"
            );
            // Composition: the accessor must return the tally's `no_win` field
            // verbatim, with no arithmetic or clamping.
            assert_eq!(
                no_win_count(counts),
                counts.no_win,
                "case '{name}' did not just return counts.no_win"
            );
        }
    }

    #[test]
    fn verdict_total_table_driven() {
        let cases: &[(&str, VerdictCounts, usize)] = &[
            ("empty / zero", VerdictCounts { win: 0, no_win: 0 }, 0),
            ("all win", VerdictCounts { win: 3, no_win: 0 }, 3),
            ("all no-win", VerdictCounts { win: 0, no_win: 4 }, 4),
            ("mixed", VerdictCounts { win: 3, no_win: 2 }, 5),
            (
                "win at usize::MAX saturates",
                VerdictCounts {
                    win: usize::MAX,
                    no_win: 1,
                },
                usize::MAX,
            ),
            (
                "both at usize::MAX saturate instead of overflowing",
                VerdictCounts {
                    win: usize::MAX,
                    no_win: usize::MAX,
                },
                usize::MAX,
            ),
        ];

        for (name, counts, expected) in cases {
            assert_eq!(
                verdict_total(counts),
                *expected,
                "case '{name}' returned a different total"
            );
            // Composition: the total is exactly win_count + no_win_count,
            // combined with saturating addition so no case can wrap.
            assert_eq!(
                verdict_total(counts),
                win_count(counts).saturating_add(no_win_count(counts)),
                "case '{name}' was not the saturating composition of the counts"
            );
        }
    }

    #[test]
    fn verdict_share_table_driven() {
        let cases: &[(&str, VerdictCounts, [u32; 2])] = &[
            ("empty", VerdictCounts { win: 0, no_win: 0 }, [0, 100]),
            ("all win", VerdictCounts { win: 3, no_win: 0 }, [100, 0]),
            ("all no-win", VerdictCounts { win: 0, no_win: 4 }, [0, 100]),
            ("mixed", VerdictCounts { win: 3, no_win: 2 }, [60, 40]),
            (
                "integer truncation, one win in three",
                VerdictCounts { win: 1, no_win: 2 },
                [33, 67],
            ),
            (
                "usize::MAX on both sides cannot overflow",
                VerdictCounts {
                    win: usize::MAX,
                    no_win: usize::MAX,
                },
                [50, 50],
            ),
        ];

        for (name, counts, expected) in cases {
            let share = verdict_share(counts);
            assert_eq!(share, *expected, "case '{name}' produced a different share");
            // Composition: the pair is exactly the two rates, in order.
            assert_eq!(
                share,
                [win_rate(counts), no_win_rate(counts)],
                "case '{name}' was not the composition of the two rates"
            );
            assert_eq!(
                share[0] + share[1],
                100,
                "case '{name}' rates are not complementary"
            );
        }
    }

    #[test]
    fn verdict_as_str_matches_display_label() {
        let cases: &[(Verdict, &str)] = &[(Verdict::Win, "win"), (Verdict::NoWin, "no-win")];
        for (verdict, expected) in cases {
            assert_eq!(
                verdict.as_str(),
                *expected,
                "as_str differed for {verdict:?}"
            );
            // Display must still delegate to the same label (behaviour preserved).
            assert_eq!(
                verdict.to_string(),
                *expected,
                "Display differed for {verdict:?}"
            );
        }
    }

    #[test]
    fn verdict_labels_table_driven() {
        let labels = verdict_labels();
        let cases: &[(&str, &str)] = &[
            ("win is the first verdict label", "win"),
            ("no-win is the second verdict label", "no-win"),
        ];
        assert_eq!(
            labels.len(),
            cases.len(),
            "unexpected number of labels: {labels:?}"
        );
        for (index, (name, expected)) in cases.iter().enumerate() {
            assert_eq!(
                labels[index], *expected,
                "case '{name}' at index {index} differed"
            );
        }
        // Whole-list pin: an extra, missing or reordered label fails here too.
        assert_eq!(labels, vec!["win", "no-win"]);
    }

    #[test]
    fn verdict_labels_returns_a_fresh_vector_each_call() {
        // Several live calls must have equal contents but distinct storage.
        let calls: Vec<Vec<&'static str>> = (0..4).map(|_| verdict_labels()).collect();
        for (index, call) in calls.iter().enumerate() {
            assert_eq!(*call, vec!["win", "no-win"], "call {index} differed");
            for (other, peer) in calls.iter().enumerate() {
                if index != other {
                    assert_ne!(
                        call.as_ptr(),
                        peer.as_ptr(),
                        "calls {index} and {other} share backing storage"
                    );
                }
            }
        }
        // A mutation is confined to the vector it is applied to.
        let mut mutated = calls[0].clone();
        mutated[0] = "changed";
        mutated.push("extra");
        assert_eq!(
            calls[1],
            vec!["win", "no-win"],
            "mutation leaked into an earlier result"
        );
        assert_eq!(
            verdict_labels(),
            vec!["win", "no-win"],
            "mutation leaked into a later call"
        );
    }

    #[test]
    fn verdict_index_table_driven() {
        let cases: &[(&str, &str, Option<usize>)] = &[
            ("win is at index zero", "win", Some(0)),
            ("no-win is at index one", "no-win", Some(1)),
            ("unknown label", "draw", None),
            ("blank label", "", None),
            ("uppercase win", "WIN", None),
            ("titlecase win", "Win", None),
            ("uppercase no-win", "NO-WIN", None),
            ("titlecase no-win", "No-Win", None),
            ("leading whitespace", " win", None),
            ("trailing whitespace", "no-win ", None),
        ];
        for (name, label, expected) in cases {
            assert_eq!(
                verdict_index(label),
                *expected,
                "case '{name}' ({label:?}) returned a different index"
            );
        }
    }

    #[test]
    fn verdict_index_agrees_with_verdict_labels() {
        let labels = verdict_labels();
        for (index, label) in labels.iter().enumerate() {
            assert_eq!(
                verdict_index(label),
                Some(index),
                "label {label:?} at index {index} disagreed with verdict_labels()"
            );
        }
        // A label absent from the list must have no index.
        assert_eq!(verdict_index("not-a-verdict"), None);
        assert_eq!(verdict_index("no_win"), None);
    }

    #[test]
    fn verdict_label_at_table_driven() {
        let cases: &[(&str, usize, Option<&'static str>)] = &[
            ("win is the first verdict label", 0, Some("win")),
            ("no-win is the second verdict label", 1, Some("no-win")),
            ("one past the last label", 2, None),
            ("far out of range", 99, None),
            ("usize::MAX is out of range", usize::MAX, None),
        ];
        for (name, index, expected) in cases {
            assert_eq!(
                verdict_label_at(*index),
                *expected,
                "case '{name}' (index {index}) returned a different label"
            );
        }
    }

    #[test]
    fn verdict_label_at_agrees_with_verdict_labels() {
        let labels = verdict_labels();
        for (index, label) in labels.iter().enumerate() {
            assert_eq!(
                verdict_label_at(index),
                Some(*label),
                "index {index} disagreed with verdict_labels()"
            );
        }
        // Positions outside the list have no label, including the extreme.
        assert_eq!(verdict_label_at(labels.len()), None);
        assert_eq!(verdict_label_at(usize::MAX), None);
    }

    #[test]
    fn verdict_labels_slice_table_driven() {
        let cases: &[(&str, &[usize], Vec<&'static str>)] = &[
            ("empty input", &[], vec![]),
            ("single valid first index", &[0], vec!["win"]),
            ("single valid second index", &[1], vec!["no-win"]),
            (
                "all valid in declaration order",
                &[0, 1],
                vec!["win", "no-win"],
            ),
            (
                "valid indices reversed keep input order",
                &[1, 0],
                vec!["no-win", "win"],
            ),
            (
                "mixed: out-of-range skipped in place",
                &[0, 2, 1],
                vec!["win", "no-win"],
            ),
            (
                "all-invalid input yields nothing",
                &[2, 99, usize::MAX],
                vec![],
            ),
            (
                "duplicates are preserved verbatim",
                &[0, 0, 1, 1, 0],
                vec!["win", "win", "no-win", "no-win", "win"],
            ),
        ];

        for (name, indices, expected) in cases {
            assert_eq!(
                verdict_labels_slice(indices),
                *expected,
                "case '{name}' (indices {indices:?}) produced a different slice"
            );
        }
    }

    #[test]
    fn verdict_labels_slice_agrees_with_verdict_label_at() {
        // Composition: the slice is exactly the in-range labels of the inputs,
        // in the same order, so it can never drift from the single-index helper.
        let indices = [0, 1, 2, 0, usize::MAX, 1, 7, 0];
        let expected: Vec<&'static str> = indices
            .iter()
            .filter_map(|index| verdict_label_at(*index))
            .collect();
        assert_eq!(verdict_labels_slice(&indices), expected);
    }

    #[test]
    fn verdict_label_set_table_driven() {
        let cases: &[(&str, &[usize], Vec<&'static str>)] = &[
            ("empty input", &[], vec![]),
            ("single win", &[0], vec!["win"]),
            ("single no-win", &[1], vec!["no-win"]),
            ("both in declaration order", &[0, 1], vec!["win", "no-win"]),
            (
                "both reversed are sorted into declaration order",
                &[1, 0],
                vec!["win", "no-win"],
            ),
            (
                "duplicates collapse to unique labels",
                &[0, 0, 1, 1, 0],
                vec!["win", "no-win"],
            ),
            (
                "mixed invalid indices are skipped, then deduplicated and sorted",
                &[1, 2, 0, 99, 1, usize::MAX, 0],
                vec!["win", "no-win"],
            ),
            (
                "all-invalid input yields nothing",
                &[2, 99, usize::MAX],
                vec![],
            ),
            (
                "repeated valid amid invalid keeps declaration order",
                &[1, 7, 1, 0],
                vec!["win", "no-win"],
            ),
        ];

        for (name, indices, expected) in cases {
            assert_eq!(
                verdict_label_set(indices),
                *expected,
                "case '{name}' (indices {indices:?}) produced a different set"
            );
        }
    }

    #[test]
    fn verdict_label_set_agrees_with_verdict_labels_slice() {
        // Composition: the set is the deduplicated, declaration-ordered subset
        // of the labels the slice helper produces, so it can never drift.
        let indices = [1, 0, 2, 0, usize::MAX, 1, 7, 0];
        let present = verdict_labels_slice(&indices);
        let expected: Vec<&'static str> = verdict_labels()
            .into_iter()
            .filter(|label| present.contains(label))
            .collect();
        assert_eq!(verdict_label_set(&indices), expected);
    }

    #[test]
    fn verdict_label_set_is_sorted_unique_subset_of_labels() {
        let indices = [1, 0, 1, 0, 2, usize::MAX];
        let set = verdict_label_set(&indices);
        // Unique: no element repeats.
        let mut seen: Vec<&'static str> = Vec::new();
        for label in &set {
            assert!(!seen.contains(label), "label {label:?} appeared twice");
            seen.push(*label);
        }
        // Sorted by declaration order and a subset of the vocabulary.
        let labels = verdict_labels();
        let positions: Vec<usize> = set
            .iter()
            .map(|label| {
                labels
                    .iter()
                    .position(|candidate| candidate == label)
                    .unwrap()
            })
            .collect();
        assert!(
            positions.windows(2).all(|pair| pair[0] < pair[1]),
            "labels are not in declaration order: {set:?}"
        );
    }

    #[test]
    fn verdict_subset_table_driven() {
        let cases: &[VerdictCase] = &[
            ("empty indices", &[], &["win", "no-win"], vec![]),
            ("empty allowed keeps nothing", &[0, 1], &[], vec![]),
            ("both empty", &[], &[], vec![]),
            ("single win", &[0], &["win"], vec!["win"]),
            ("single no-win", &[1], &["no-win"], vec!["no-win"]),
            (
                "both allowed are in declaration order",
                &[1, 0],
                &["win", "no-win"],
                vec!["win", "no-win"],
            ),
            (
                "allowed order does not change declaration order",
                &[0, 1],
                &["no-win", "win"],
                vec!["win", "no-win"],
            ),
            (
                "mixed: invalid indices skipped and unknown allowed ignored",
                &[1, 2, 0, 99, 1, usize::MAX, 0],
                &["win", "no-win", "draw"],
                vec!["win", "no-win"],
            ),
            (
                "duplicate indices collapse and duplicate allowed has no effect",
                &[0, 0, 1, 1, 0],
                &["win", "win", "no-win"],
                vec!["win", "no-win"],
            ),
            (
                "unknown allowed labels yield nothing",
                &[0, 1],
                &["draw", "loss", "WIN"],
                vec![],
            ),
            (
                "case-sensitive: WIN does not match win",
                &[0],
                &["WIN"],
                vec![],
            ),
            (
                "case-sensitive: No-Win does not match no-win",
                &[1],
                &["No-Win"],
                vec![],
            ),
            (
                "only one of two present labels passes the filter",
                &[0, 1],
                &["no-win"],
                vec!["no-win"],
            ),
        ];

        for (name, indices, allowed, expected) in cases {
            assert_eq!(
                verdict_subset(indices, allowed),
                *expected,
                "case '{name}' (indices {indices:?}, allowed {allowed:?}) produced a different subset"
            );
        }
    }

    #[test]
    fn verdict_subset_agrees_with_verdict_label_set() {
        // Composition: the subset is exactly the allowed labels drawn from the
        // set helper, in that helper's declaration order, so it cannot drift.
        let cases: &[(&[usize], &[&str])] = &[
            (&[], &["win", "no-win"]),
            (&[0, 1], &["win"]),
            (&[1, 0], &["no-win"]),
            (&[0, 1, 2, usize::MAX], &["win", "no-win", "draw"]),
            (&[0, 0, 1, 1], &["win", "win"]),
        ];
        for (indices, allowed) in cases {
            let expected: Vec<&'static str> = verdict_label_set(indices)
                .into_iter()
                .filter(|label| allowed.contains(label))
                .collect();
            assert_eq!(
                verdict_subset(indices, allowed),
                expected,
                "indices {indices:?} with allowed {allowed:?} disagreed with verdict_label_set"
            );
        }
    }

    #[test]
    fn verdict_subset_returns_a_fresh_vector_each_call() {
        let indices = [0, 1];
        let allowed = ["win", "no-win"];
        let calls: Vec<Vec<&'static str>> =
            (0..4).map(|_| verdict_subset(&indices, &allowed)).collect();
        for (index, call) in calls.iter().enumerate() {
            assert_eq!(*call, vec!["win", "no-win"], "call {index} differed");
            for (other, peer) in calls.iter().enumerate() {
                if index != other {
                    assert_ne!(
                        call.as_ptr(),
                        peer.as_ptr(),
                        "calls {index} and {other} share backing storage"
                    );
                }
            }
        }
        // A mutation is confined to the vector it is applied to.
        let mut mutated = calls[0].clone();
        mutated[0] = "changed";
        mutated.push("extra");
        assert_eq!(
            verdict_subset(&indices, &allowed),
            vec!["win", "no-win"],
            "mutation leaked into a later call"
        );
    }

    #[test]
    fn verdict_subset_labels_table_driven() {
        let cases: &[VerdictCase] = &[
            ("empty indices", &[], &["win", "no-win"], vec![]),
            ("empty allowed keeps nothing", &[0, 1], &[], vec![]),
            ("both empty", &[], &[], vec![]),
            ("single win", &[0], &["win"], vec!["win"]),
            ("single no-win", &[1], &["no-win"], vec!["no-win"]),
            (
                "both allowed in declaration order",
                &[1, 0],
                &["win", "no-win"],
                vec!["win", "no-win"],
            ),
            (
                "allowed order does not change declaration order",
                &[0, 1],
                &["no-win", "win"],
                vec!["win", "no-win"],
            ),
            (
                "mixed: invalid indices skipped and unknown allowed ignored",
                &[1, 2, 0, 99, 1, usize::MAX, 0],
                &["win", "no-win", "draw"],
                vec!["win", "no-win"],
            ),
            (
                "duplicate indices collapse and duplicate allowed has no effect",
                &[0, 0, 1, 1, 0],
                &["win", "win", "no-win"],
                vec!["win", "no-win"],
            ),
            (
                "unknown allowed labels yield nothing",
                &[0, 1],
                &["draw", "loss", "WIN"],
                vec![],
            ),
            (
                "case-sensitive: WIN does not match win",
                &[0],
                &["WIN"],
                vec![],
            ),
            (
                "case-sensitive: No-Win does not match no-win",
                &[1],
                &["No-Win"],
                vec![],
            ),
            (
                "only one of two present labels passes the filter",
                &[0, 1],
                &["no-win"],
                vec!["no-win"],
            ),
            (
                "all-invalid indices yield nothing",
                &[2, 99, usize::MAX],
                &["win", "no-win"],
                vec![],
            ),
        ];

        for (name, indices, allowed, expected) in cases {
            assert_eq!(
                verdict_subset_labels(indices, allowed),
                *expected,
                "case '{name}' (indices {indices:?}, allowed {allowed:?}) produced a different subset"
            );
        }
    }

    #[test]
    fn verdict_subset_labels_agrees_with_verdict_subset() {
        // Composition: this helper is exactly verdict_subset's result, so it
        // can never drift from the helper it delegates to.
        let cases: &[(&[usize], &[&str])] = &[
            (&[], &["win", "no-win"]),
            (&[0, 1], &["win"]),
            (&[1, 0], &["no-win"]),
            (&[0, 1, 2, usize::MAX], &["win", "no-win", "draw"]),
            (&[0, 0, 1, 1], &["win", "win"]),
            (&[1, 2, 0, 99, 1, usize::MAX, 0], &["win", "no-win", "draw"]),
        ];
        for (indices, allowed) in cases {
            assert_eq!(
                verdict_subset_labels(indices, allowed),
                verdict_subset(indices, allowed),
                "indices {indices:?} with allowed {allowed:?} disagreed with verdict_subset"
            );
        }
    }

    #[test]
    fn verdict_subset_labels_returns_a_fresh_vector_each_call() {
        let indices = [0, 1];
        let allowed = ["win", "no-win"];
        let calls: Vec<Vec<&'static str>> = (0..4)
            .map(|_| verdict_subset_labels(&indices, &allowed))
            .collect();
        for (index, call) in calls.iter().enumerate() {
            assert_eq!(*call, vec!["win", "no-win"], "call {index} differed");
            for (other, peer) in calls.iter().enumerate() {
                if index != other {
                    assert_ne!(
                        call.as_ptr(),
                        peer.as_ptr(),
                        "calls {index} and {other} share backing storage"
                    );
                }
            }
        }
        // A mutation is confined to the vector it is applied to.
        let mut mutated = calls[0].clone();
        mutated[0] = "changed";
        mutated.push("extra");
        assert_eq!(
            verdict_subset_labels(&indices, &allowed),
            vec!["win", "no-win"],
            "mutation leaked into a later call"
        );
    }

    #[test]
    fn verdict_subset_label_set_table_driven() {
        let cases: &[VerdictCase] = &[
            ("empty indices", &[], &["win", "no-win"], vec![]),
            ("empty allowed keeps nothing", &[0, 1], &[], vec![]),
            ("both empty", &[], &[], vec![]),
            ("single win", &[0], &["win"], vec!["win"]),
            ("single no-win", &[1], &["no-win"], vec!["no-win"]),
            (
                "both allowed are deduplicated in declaration order",
                &[1, 0],
                &["win", "no-win"],
                vec!["win", "no-win"],
            ),
            (
                "mixed: invalid indices skipped and unknown allowed ignored",
                &[1, 2, 0, 99, 1, usize::MAX, 0],
                &["win", "no-win", "draw"],
                vec!["win", "no-win"],
            ),
            (
                "duplicates collapse: repeated indices and allowed have no effect",
                &[0, 0, 1, 1, 0],
                &["win", "win", "no-win"],
                vec!["win", "no-win"],
            ),
            (
                "unknown allowed labels yield nothing",
                &[0, 1],
                &["draw", "loss", "WIN"],
                vec![],
            ),
            (
                "case-sensitive: WIN does not match win",
                &[0],
                &["WIN"],
                vec![],
            ),
            (
                "only one of two present labels passes the filter",
                &[0, 1],
                &["no-win"],
                vec!["no-win"],
            ),
            (
                "all-invalid indices yield nothing",
                &[2, 99, usize::MAX],
                &["win", "no-win"],
                vec![],
            ),
        ];

        for (name, indices, allowed, expected) in cases {
            assert_eq!(
                verdict_subset_label_set(indices, allowed),
                *expected,
                "case '{name}' (indices {indices:?}, allowed {allowed:?}) produced a different result"
            );
        }
    }

    #[test]
    fn verdict_subset_label_set_agrees_with_verdict_subset_labels() {
        // Composition: this helper is exactly verdict_subset_labels' result, so
        // it can never drift from the helper it delegates to.
        let cases: &[(&[usize], &[&str])] = &[
            (&[], &["win", "no-win"]),
            (&[0, 1], &["win"]),
            (&[1, 0], &["no-win"]),
            (&[0, 1, 2, usize::MAX], &["win", "no-win", "draw"]),
            (&[0, 0, 1, 1], &["win", "win"]),
            (&[1, 2, 0, 99, 1, usize::MAX, 0], &["win", "no-win", "draw"]),
        ];
        for (indices, allowed) in cases {
            assert_eq!(
                verdict_subset_label_set(indices, allowed),
                verdict_subset_labels(indices, allowed),
                "indices {indices:?} with allowed {allowed:?} disagreed with verdict_subset_labels"
            );
        }
    }

    #[test]
    fn verdict_subset_label_set_returns_a_fresh_vector_each_call() {
        let indices = [0, 1];
        let allowed = ["win", "no-win"];
        let calls: Vec<Vec<&'static str>> = (0..4)
            .map(|_| verdict_subset_label_set(&indices, &allowed))
            .collect();
        for (index, call) in calls.iter().enumerate() {
            assert_eq!(*call, vec!["win", "no-win"], "call {index} differed");
            for (other, peer) in calls.iter().enumerate() {
                if index != other {
                    assert_ne!(
                        call.as_ptr(),
                        peer.as_ptr(),
                        "calls {index} and {other} share backing storage"
                    );
                }
            }
        }
        // A mutation is confined to the vector it is applied to.
        let mut mutated = calls[0].clone();
        mutated[0] = "changed";
        mutated.push("extra");
        assert_eq!(
            verdict_subset_label_set(&indices, &allowed),
            vec!["win", "no-win"],
            "mutation leaked into a later call"
        );
    }

    #[test]
    fn verdict_subset_set_table_driven() {
        let cases: &[VerdictCase] = &[
            ("empty indices", &[], &["win", "no-win"], vec![]),
            ("empty allowed keeps nothing", &[0, 1], &[], vec![]),
            ("both empty", &[], &[], vec![]),
            ("single win", &[0], &["win"], vec!["win"]),
            ("single no-win", &[1], &["no-win"], vec!["no-win"]),
            (
                "both allowed are deduplicated in declaration order",
                &[1, 0],
                &["win", "no-win"],
                vec!["win", "no-win"],
            ),
            (
                "mixed: invalid indices skipped and unknown allowed ignored",
                &[1, 2, 0, 99, 1, usize::MAX, 0],
                &["win", "no-win", "draw"],
                vec!["win", "no-win"],
            ),
            (
                "duplicates collapse: repeated indices and allowed have no effect",
                &[0, 0, 1, 1, 0],
                &["win", "win", "no-win"],
                vec!["win", "no-win"],
            ),
            (
                "unknown allowed labels yield nothing",
                &[0, 1],
                &["draw", "loss", "WIN"],
                vec![],
            ),
            (
                "case-sensitive: WIN does not match win",
                &[0],
                &["WIN"],
                vec![],
            ),
            (
                "only one of two present labels passes the filter",
                &[0, 1],
                &["no-win"],
                vec!["no-win"],
            ),
            (
                "all-invalid indices yield nothing",
                &[2, 99, usize::MAX],
                &["win", "no-win"],
                vec![],
            ),
        ];

        for (name, indices, allowed, expected) in cases {
            assert_eq!(
                verdict_subset_set(indices, allowed),
                *expected,
                "case '{name}' (indices {indices:?}, allowed {allowed:?}) produced a different result"
            );
        }
    }

    #[test]
    fn verdict_subset_set_agrees_with_verdict_subset_label_set() {
        // Composition: this helper is exactly verdict_subset_label_set's result,
        // so it can never drift from the helper it delegates to.
        let cases: &[(&[usize], &[&str])] = &[
            (&[], &["win", "no-win"]),
            (&[0, 1], &["win"]),
            (&[1, 0], &["no-win"]),
            (&[0, 1, 2, usize::MAX], &["win", "no-win", "draw"]),
            (&[0, 0, 1, 1], &["win", "win"]),
            (&[1, 2, 0, 99, 1, usize::MAX, 0], &["win", "no-win", "draw"]),
        ];
        for (indices, allowed) in cases {
            assert_eq!(
                verdict_subset_set(indices, allowed),
                verdict_subset_label_set(indices, allowed),
                "indices {indices:?} with allowed {allowed:?} disagreed with verdict_subset_label_set"
            );
        }
    }

    #[test]
    fn verdict_subset_set_returns_a_fresh_vector_each_call() {
        let indices = [0, 1];
        let allowed = ["win", "no-win"];
        let calls: Vec<Vec<&'static str>> = (0..4)
            .map(|_| verdict_subset_set(&indices, &allowed))
            .collect();
        for (index, call) in calls.iter().enumerate() {
            assert_eq!(*call, vec!["win", "no-win"], "call {index} differed");
            for (other, peer) in calls.iter().enumerate() {
                if index != other {
                    assert_ne!(
                        call.as_ptr(),
                        peer.as_ptr(),
                        "calls {index} and {other} share backing storage"
                    );
                }
            }
        }
        // A mutation is confined to the vector it is applied to.
        let mut mutated = calls[0].clone();
        mutated[0] = "changed";
        mutated.push("extra");
        assert_eq!(
            verdict_subset_set(&indices, &allowed),
            vec!["win", "no-win"],
            "mutation leaked into a later call"
        );
    }

    #[test]
    fn verdict_subset_count_table_driven() {
        let cases: &[(&str, &[usize], &[&str], usize)] = &[
            ("empty indices", &[], &["win", "no-win"], 0),
            ("empty allowed keeps nothing", &[0, 1], &[], 0),
            ("both empty", &[], &[], 0),
            ("single win", &[0], &["win"], 1),
            ("single no-win", &[1], &["no-win"], 1),
            ("both allowed", &[1, 0], &["win", "no-win"], 2),
            (
                "allowed order does not change the count",
                &[0, 1],
                &["no-win", "win"],
                2,
            ),
            (
                "mixed: invalid indices skipped and unknown allowed ignored",
                &[1, 2, 0, 99, 1, usize::MAX, 0],
                &["win", "no-win", "draw"],
                2,
            ),
            (
                "duplicates collapse to a count of two",
                &[0, 0, 1, 1, 0],
                &["win", "win", "no-win"],
                2,
            ),
            (
                "duplicate allowed has no effect",
                &[0, 0, 0],
                &["win", "win"],
                1,
            ),
            (
                "unknown allowed labels yield a count of zero",
                &[0, 1],
                &["draw", "loss", "WIN"],
                0,
            ),
            ("case-sensitive: WIN does not match win", &[0], &["WIN"], 0),
            (
                "case-sensitive: No-Win does not match no-win",
                &[1],
                &["No-Win"],
                0,
            ),
            (
                "only one of two present labels passes the filter",
                &[0, 1],
                &["no-win"],
                1,
            ),
            (
                "all-invalid indices yield a count of zero",
                &[2, 99, usize::MAX],
                &["win", "no-win"],
                0,
            ),
        ];

        for (name, indices, allowed, expected) in cases {
            let count = verdict_subset_count(indices, allowed);
            assert_eq!(
                count, *expected,
                "case '{name}' (indices {indices:?}, allowed {allowed:?}) produced a different count"
            );
            // Exact composition: the count is the length of verdict_subset's
            // result, so it can never drift from that helper.
            assert_eq!(
                count,
                verdict_subset(indices, allowed).len(),
                "case '{name}' was not the length of verdict_subset"
            );
            // There are exactly two verdict labels, so a count above two is
            // impossible for any input.
            assert!(count <= 2, "case '{name}' counted more than two labels");
        }
    }
}
