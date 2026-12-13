//! Per-repo world model, slice 1: the pure statistical core.
//!
//! A world model is a maintained, calibrated probabilistic view over stable
//! subsystems, derived from the repo's own outcome history and recomputable
//! from it. This module is only that core: an append-only outcome ledger, an
//! empirical-Bayes rate estimator, Wilson intervals, a prediction type, and
//! backtest scoring. It performs no IO, reads no clock, and has no
//! dependencies beyond `std`, so every function is deterministic in its
//! inputs. Mining history, persistence, and surfaces build on these types in
//! later slices.
//!
//! Timestamps are milliseconds since the epoch, matching the rest of the
//! engine.

/// Z-score for a two-sided 95% Wilson interval.
pub const DEFAULT_Z_95: f64 = 1.96;

/// What happened to a change after it landed.
///
/// `None` means the change was observed through its horizon with no adverse
/// outcome recorded; it still counts as a trial in rate estimates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutcomeKind {
    /// The change was reverted (or fix-forwarded) within the horizon.
    Revert,
    /// The change drew extra review rounds or equivalent review friction.
    ReviewFriction,
    /// Parallel work collided with this change (overlapping edits or claims).
    Collision,
    /// No adverse outcome was observed.
    None,
}

impl OutcomeKind {
    /// Stable lowercase name for receipts and storage.
    pub fn as_str(self) -> &'static str {
        match self {
            OutcomeKind::Revert => "revert",
            OutcomeKind::ReviewFriction => "review-friction",
            OutcomeKind::Collision => "collision",
            OutcomeKind::None => "none",
        }
    }

    /// Whether this outcome counts against a change.
    pub fn is_adverse(self) -> bool {
        !matches!(self, OutcomeKind::None)
    }

    /// All outcome kinds, in declaration order.
    pub fn all() -> [OutcomeKind; 4] {
        [
            OutcomeKind::Revert,
            OutcomeKind::ReviewFriction,
            OutcomeKind::Collision,
            OutcomeKind::None,
        ]
    }
}

/// One observed outcome for one change, against one subsystem.
///
/// `change_ref` is the caller's stable reference to the change (a commit,
/// a review, a session-local id). `observed_at` is when the outcome was
/// known, in milliseconds since the epoch; backtests must only train on
/// entries with `observed_at` at or before the prediction time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutcomeEntry {
    /// Reference to the change this outcome belongs to.
    pub change_ref: String,
    /// Stable subsystem the outcome was attributed to.
    pub subsystem_id: String,
    /// What happened.
    pub kind: OutcomeKind,
    /// When the outcome was observed, ms since the epoch.
    pub observed_at: i64,
}

impl OutcomeEntry {
    /// Build an entry from its parts.
    pub fn new(
        change_ref: impl Into<String>,
        subsystem_id: impl Into<String>,
        kind: OutcomeKind,
        observed_at: i64,
    ) -> Self {
        Self {
            change_ref: change_ref.into(),
            subsystem_id: subsystem_id.into(),
            kind,
            observed_at,
        }
    }
}

/// Append-only collection of [`OutcomeEntry`] rows: the training corpus.
///
/// Entries are never edited or removed here; corrections are new entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutcomeLedger {
    entries: Vec<OutcomeEntry>,
}

impl OutcomeLedger {
    /// An empty ledger.
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Append one entry.
    pub fn record(&mut self, entry: OutcomeEntry) {
        self.entries.push(entry);
    }

    /// All entries, in record order.
    pub fn entries(&self) -> &[OutcomeEntry] {
        &self.entries
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the ledger holds no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Entries observed at or before `through_ms`, in record order.
    ///
    /// This is the no-lookahead cut a backtest applies at each origin: a
    /// prediction made at `through_ms` may train only on these rows.
    pub fn observed_through(&self, through_ms: i64) -> impl Iterator<Item = &OutcomeEntry> {
        self.entries
            .iter()
            .filter(move |entry| entry.observed_at <= through_ms)
    }

    /// `(events, trials)` for one subsystem and outcome kind, considering
    /// only entries observed at or before `through_ms`.
    ///
    /// Trials are every entry for the subsystem (including `None` outcomes);
    /// events are those whose kind equals `kind`.
    pub fn counts_through(
        &self,
        subsystem_id: &str,
        kind: OutcomeKind,
        through_ms: i64,
    ) -> (u64, u64) {
        let mut events: u64 = 0;
        let mut trials: u64 = 0;
        for entry in self.observed_through(through_ms) {
            if entry.subsystem_id == subsystem_id {
                trials += 1;
                if entry.kind == kind {
                    events += 1;
                }
            }
        }
        (events, trials)
    }
}

/// Beta prior for an empirical-Bayes rate: `alpha` prior successes against
/// `beta` prior failures, typically centred on the repo-wide base rate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BetaPrior {
    /// Prior success weight.
    pub alpha: f64,
    /// Prior failure weight.
    pub beta: f64,
}

impl BetaPrior {
    /// Prior centred on `mean` with total pseudo-count `strength`, so
    /// `alpha = mean * strength` and `beta = (1 - mean) * strength`.
    ///
    /// `mean` is clamped into `(0, 1)` and a non-positive or non-finite
    /// `strength` falls back to 1, so the result is always a usable prior.
    pub fn from_mean_strength(mean: f64, strength: f64) -> Self {
        let mean = sanitize_rate(mean).clamp(f64::MIN_POSITIVE, 1.0 - f64::EPSILON);
        let strength = if strength.is_finite() && strength > 0.0 {
            strength
        } else {
            1.0
        };
        Self {
            alpha: (mean * strength).max(f64::MIN_POSITIVE),
            beta: ((1.0 - mean) * strength).max(f64::MIN_POSITIVE),
        }
    }

    /// Total prior pseudo-count (`alpha + beta`).
    pub fn strength(&self) -> f64 {
        sanitize_weight(self.alpha) + sanitize_weight(self.beta)
    }

    /// Posterior mean after observing `successes` events in `trials` trials:
    /// `(alpha + k) / (alpha + beta + n)`, clamped to `[0, 1]`.
    pub fn posterior_mean(&self, successes: u64, trials: u64) -> f64 {
        empirical_bayes_rate(*self, successes, trials)
    }
}

/// Empirical-Bayes rate: the posterior mean of a Beta(`alpha`, `beta`)
/// prior after `successes` events in `trials` trials.
///
/// With no data the result is the prior mean; as trials grow it converges
/// to the observed rate. `successes` above `trials` is clamped to
/// `trials`, and the result is always finite and within `[0, 1]`.
pub fn empirical_bayes_rate(prior: BetaPrior, successes: u64, trials: u64) -> f64 {
    let alpha = sanitize_weight(prior.alpha);
    let beta = sanitize_weight(prior.beta);
    let k = successes.min(trials) as f64;
    let n = trials as f64;
    ((alpha + k) / (alpha + beta + n)).clamp(0.0, 1.0)
}

/// A probability interval `[low, high]`, always within `[0, 1]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Interval {
    /// Lower bound.
    pub low: f64,
    /// Upper bound.
    pub high: f64,
}

impl Interval {
    /// Width (`high - low`).
    pub fn width(&self) -> f64 {
        (self.high - self.low).clamp(0.0, 1.0)
    }

    /// Whether `value` lies inside the interval, bounds included.
    pub fn contains(&self, value: f64) -> bool {
        value >= self.low && value <= self.high
    }
}

/// Wilson score interval for `successes` events in `trials` trials at the
/// given `z` (use [`DEFAULT_Z_95`] for 95%).
///
/// With no trials the interval is the whole `[0, 1]`: nothing observed,
/// nothing ruled out. A non-finite or negative `z` falls back to
/// [`DEFAULT_Z_95`]; `successes` above `trials` is clamped to `trials`.
pub fn wilson_interval(successes: u64, trials: u64, z: f64) -> Interval {
    if trials == 0 {
        return Interval {
            low: 0.0,
            high: 1.0,
        };
    }
    let z = if z.is_finite() && z >= 0.0 {
        z
    } else {
        DEFAULT_Z_95
    };
    let n = trials as f64;
    let p = successes.min(trials) as f64 / n;
    let z2 = z * z;
    let denom = 1.0 + z2 / n;
    let centre = (p + z2 / (2.0 * n)) / denom;
    let half = z * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt() / denom;
    let low = (centre - half).clamp(0.0, 1.0);
    let high = (centre + half).clamp(0.0, 1.0);
    Interval {
        low,
        high: high.max(low),
    }
}

/// Wilson interval at the default 95% level ([`DEFAULT_Z_95`]).
pub fn wilson_interval_95(successes: u64, trials: u64) -> Interval {
    wilson_interval(successes, trials, DEFAULT_Z_95)
}

/// One probabilistic belief about one subsystem, with its support.
///
/// `probability` is the empirical-Bayes posterior mean from the
/// training counts at prediction time; `interval` is the Wilson interval
/// over those same raw counts, so a point estimate never travels without
/// the uncertainty its support (`n`) implies.
#[derive(Debug, Clone, PartialEq)]
pub struct Prediction {
    /// Stable subsystem the prediction is about.
    pub subsystem_id: String,
    /// Predicted probability, within `[0, 1]`.
    pub probability: f64,
    /// Wilson interval over the training counts.
    pub interval: Interval,
    /// Supporting trials behind the estimate.
    pub n: u64,
}

impl Prediction {
    /// Predict from counts: `successes` events in `trials` trials, shrunk
    /// toward `prior` by empirical Bayes.
    pub fn from_counts(
        subsystem_id: impl Into<String>,
        prior: BetaPrior,
        successes: u64,
        trials: u64,
    ) -> Self {
        Self {
            subsystem_id: subsystem_id.into(),
            probability: empirical_bayes_rate(prior, successes, trials),
            interval: wilson_interval_95(successes, trials),
            n: trials,
        }
    }
}

/// Rolling-origin backtest outcome: mean Brier score and log loss of the
/// model against the same scores for a constant repo-base-rate baseline.
///
/// Lower is better for both scores. A result with `n == 0` scored nothing
/// and its score fields are `0.0` placeholders, not achievements.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacktestResult {
    /// Scored predictions.
    pub n: u64,
    /// Mean Brier score of the predictions.
    pub brier: f64,
    /// Mean log loss of the predictions.
    pub log_loss: f64,
    /// Mean Brier score of the constant baseline rate.
    pub baseline_brier: f64,
    /// Mean log loss of the constant baseline rate.
    pub baseline_log_loss: f64,
}

impl BacktestResult {
    /// Score `(predicted_probability, realised)` pairs against a constant
    /// baseline of `baseline_rate` for every pair.
    ///
    /// Probabilities are clamped to `[0, 1]`; log loss clamps them further
    /// away from 0 and 1 so a confident miss stays finite.
    pub fn from_scored(scored: &[(f64, bool)], baseline_rate: f64) -> Self {
        let baseline_rate = sanitize_rate(baseline_rate);
        if scored.is_empty() {
            return Self {
                n: 0,
                brier: 0.0,
                log_loss: 0.0,
                baseline_brier: 0.0,
                baseline_log_loss: 0.0,
            };
        }
        let n = scored.len() as f64;
        let mut brier = 0.0;
        let mut log_loss = 0.0;
        let mut baseline_brier = 0.0;
        let mut baseline_log_loss = 0.0;
        for &(probability, realised) in scored {
            let p = sanitize_rate(probability);
            let y = if realised { 1.0 } else { 0.0 };
            brier += (p - y) * (p - y);
            log_loss -= y * p.clamp(1e-15, 1.0).ln() + (1.0 - y) * (1.0 - p).clamp(1e-15, 1.0).ln();
            baseline_brier += (baseline_rate - y) * (baseline_rate - y);
            baseline_log_loss -= y * baseline_rate.clamp(1e-15, 1.0).ln()
                + (1.0 - y) * (1.0 - baseline_rate).clamp(1e-15, 1.0).ln();
        }
        Self {
            n: scored.len() as u64,
            brier: brier / n,
            log_loss: log_loss / n,
            baseline_brier: baseline_brier / n,
            baseline_log_loss: baseline_log_loss / n,
        }
    }

    /// Whether the model beats the baseline on Brier score.
    pub fn beats_baseline(&self) -> bool {
        self.n > 0 && self.brier < self.baseline_brier
    }
}

/// Render just a [`Prediction`]'s interval as `[<low>, <high>]`, with both
/// bounds rounded to four decimal places.
///
/// This is the interval fragment of [`render_prediction_text`], factored out
/// so callers that need only the bounds do not duplicate its formatting. It
/// is pure: the result depends only on the prediction's interval bounds.
pub fn render_interval_text(prediction: &Prediction) -> String {
    format!(
        "[{:.4}, {:.4}]",
        prediction.interval.low, prediction.interval.high
    )
}

/// Render a [`Prediction`] as one line:
/// `p=<probability> interval=[<low>, <high>] n=<trials>`, with the
/// probability and interval bounds rounded to four decimal places.
pub fn render_prediction_text(prediction: &Prediction) -> String {
    format!(
        "p={:.4} interval={} n={}",
        prediction.probability,
        render_interval_text(prediction),
        prediction.n
    )
}

/// Render a [`BacktestResult`] as one line:
/// `scored=<n> brier=<model> baseline=<baseline> beats=<true|false>`,
/// with both Brier scores rounded to four decimal places.
pub fn render_backtest_text(result: &BacktestResult) -> String {
    format!(
        "scored={} brier={:.4} baseline={:.4} beats={}",
        result.n,
        result.brier,
        result.baseline_brier,
        result.beats_baseline()
    )
}

/// Render one line per subsystem, in the order given, each of the form
/// `<id>: <render_prediction_text(predict_subsystem(...))>`.
///
/// Lines are joined by newlines. An empty `subsystem_ids` yields an empty
/// string. The prediction maths is not duplicated here: every line is
/// produced by the same [`predict_subsystem`] and [`render_prediction_text`]
/// a caller would use on its own.
pub fn render_subsystem_predictions(
    ledger: &OutcomeLedger,
    subsystem_ids: &[&str],
    prior: BetaPrior,
) -> String {
    let mut lines = Vec::new();
    for &subsystem_id in subsystem_ids {
        let prediction = predict_subsystem(ledger, subsystem_id, prior);
        lines.push(format!(
            "{subsystem_id}: {}",
            render_prediction_text(&prediction)
        ));
    }
    lines.join("\n")
}

/// Predict the adverse-outcome rate for one subsystem from a ledger's
/// full history.
///
/// The event is an adverse outcome ([`OutcomeKind::is_adverse`]): a
/// revert, review friction, or a collision. Trials are every entry
/// attributed to `subsystem_id`; entries for other subsystems do not
/// contribute. An empty ledger, or a subsystem with no entries, yields
/// the prior mean with `n == 0` and the whole `[0, 1]` interval.
pub fn predict_subsystem(
    ledger: &OutcomeLedger,
    subsystem_id: &str,
    prior: BetaPrior,
) -> Prediction {
    let (successes, trials) = adverse_counts_through(ledger, subsystem_id, i64::MAX);
    Prediction::from_counts(subsystem_id, prior, successes, trials)
}

/// Rolling-origin backtest over `entries`, scored with
/// [`BacktestResult::from_scored`] against the constant prior-mean
/// baseline.
///
/// Entries are considered in `observed_at` order (stable for equal
/// timestamps), regardless of slice order. Each entry is predicted from
/// the counts of same-subsystem entries observed strictly before it,
/// obtained via `counts_through` with a cutoff of `observed_at - 1`:
/// no entry trains on itself or on future outcomes, and entries that
/// share a timestamp do not train on each other. The prediction is the
/// empirical-Bayes posterior mean from those counts, and the realised
/// side is whether the entry's kind was adverse. An entry is scored
/// only when at least `min_history` same-subsystem trials precede it;
/// earlier entries still become training counts for later origins.
pub fn rolling_origin_backtest(
    entries: &[OutcomeEntry],
    prior: BetaPrior,
    min_history: u64,
) -> BacktestResult {
    let scored = scored_predictions(entries, prior, min_history);
    BacktestResult::from_scored(&scored, empirical_bayes_rate(prior, 0, 0))
}

/// `(adverse, trials)` for one subsystem considering only entries
/// observed at or before `through_ms`.
fn adverse_counts_through(
    ledger: &OutcomeLedger,
    subsystem_id: &str,
    through_ms: i64,
) -> (u64, u64) {
    let (none, trials) = ledger.counts_through(subsystem_id, OutcomeKind::None, through_ms);
    (trials.saturating_sub(none), trials)
}

/// `(adverse, trials)` from entries observed strictly before
/// `observed_at`: the training counts available at that origin.
fn adverse_counts_before(
    ledger: &OutcomeLedger,
    subsystem_id: &str,
    observed_at: i64,
) -> (u64, u64) {
    match observed_at.checked_sub(1) {
        Some(through_ms) => adverse_counts_through(ledger, subsystem_id, through_ms),
        // At the epoch floor nothing can have been observed earlier.
        None => (0, 0),
    }
}

/// The `(probability, realised)` pairs a rolling-origin backtest scores,
/// in `observed_at` order.
fn scored_predictions(
    entries: &[OutcomeEntry],
    prior: BetaPrior,
    min_history: u64,
) -> Vec<(f64, bool)> {
    let mut ledger = OutcomeLedger::new();
    for entry in entries {
        ledger.record(entry.clone());
    }
    let mut ordered: Vec<&OutcomeEntry> = entries.iter().collect();
    ordered.sort_by_key(|entry| entry.observed_at);
    let mut scored = Vec::new();
    for entry in ordered {
        let (successes, trials) =
            adverse_counts_before(&ledger, &entry.subsystem_id, entry.observed_at);
        if trials < min_history {
            continue;
        }
        scored.push((
            empirical_bayes_rate(prior, successes, trials),
            entry.kind.is_adverse(),
        ));
    }
    scored
}

/// Clamp to `[0, 1]`, mapping non-finite input to `0.5`.
fn sanitize_rate(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.5
    }
}

/// Clamp a prior weight to a finite positive value, defaulting to 1.
fn sanitize_weight(value: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prior() -> BetaPrior {
        BetaPrior::from_mean_strength(0.2, 10.0)
    }

    #[test]
    fn outcome_kind_names_are_stable_and_adversity_is_explicit() {
        assert_eq!(OutcomeKind::Revert.as_str(), "revert");
        assert_eq!(OutcomeKind::ReviewFriction.as_str(), "review-friction");
        assert_eq!(OutcomeKind::Collision.as_str(), "collision");
        assert_eq!(OutcomeKind::None.as_str(), "none");
        assert!(OutcomeKind::Revert.is_adverse());
        assert!(OutcomeKind::ReviewFriction.is_adverse());
        assert!(OutcomeKind::Collision.is_adverse());
        assert!(!OutcomeKind::None.is_adverse());
        assert_eq!(OutcomeKind::all().len(), 4);
    }

    #[test]
    fn ledger_counts_events_over_all_trials_and_respects_the_cutoff() {
        let mut ledger = OutcomeLedger::new();
        assert!(ledger.is_empty());
        ledger.record(OutcomeEntry::new("c1", "auth", OutcomeKind::Revert, 100));
        ledger.record(OutcomeEntry::new("c2", "auth", OutcomeKind::None, 200));
        ledger.record(OutcomeEntry::new("c3", "auth", OutcomeKind::Collision, 300));
        ledger.record(OutcomeEntry::new("c4", "billing", OutcomeKind::Revert, 200));
        assert_eq!(ledger.len(), 4);

        // At t=250 the collision at t=300 is in the future and must not count.
        assert_eq!(
            ledger.counts_through("auth", OutcomeKind::Revert, 250),
            (1, 2)
        );
        assert_eq!(
            ledger.counts_through("auth", OutcomeKind::Collision, 250),
            (0, 2)
        );
        assert_eq!(
            ledger.counts_through("auth", OutcomeKind::Revert, 300),
            (1, 3)
        );
        assert_eq!(
            ledger.counts_through("billing", OutcomeKind::Revert, 300),
            (1, 1)
        );
        assert_eq!(ledger.observed_through(200).count(), 3);
    }

    #[test]
    fn empirical_bayes_returns_prior_mean_without_data_and_shrinks_small_samples() {
        let p = prior();
        assert_eq!(p.alpha, 2.0);
        assert_eq!(p.beta, 8.0);
        assert_eq!(p.strength(), 10.0);
        // No trials: exactly the prior mean.
        assert!((empirical_bayes_rate(p, 0, 0) - 0.2).abs() < 1e-12);
        // One trial in one: pulled from 1.0 toward the prior.
        let one = empirical_bayes_rate(p, 1, 1);
        assert!((one - 3.0 / 11.0).abs() < 1e-12, "one={one}");
        // Large sample: essentially the observed rate.
        let large = empirical_bayes_rate(p, 90, 100);
        assert!(large > 0.8 && large < 0.85, "large={large}");
        // Monotonic in successes, bounded, and over-counted successes clamp.
        assert!(empirical_bayes_rate(p, 2, 10) < empirical_bayes_rate(p, 8, 10));
        assert!((empirical_bayes_rate(p, 50, 10) - empirical_bayes_rate(p, 10, 10)).abs() < 1e-12);
        for (k, n) in [(0u64, 0u64), (0, 5), (5, 5), (3, 7)] {
            let r = empirical_bayes_rate(p, k, n);
            assert!((0.0..=1.0).contains(&r) && r.is_finite());
        }
        assert!((p.posterior_mean(1, 1) - one).abs() < 1e-12);
    }

    #[test]
    fn prior_construction_sanitizes_degenerate_inputs() {
        let p = BetaPrior::from_mean_strength(2.0, 0.0);
        assert!(p.alpha > 0.0 && p.beta > 0.0 && p.strength().is_finite());
        let rate = empirical_bayes_rate(p, 0, 0);
        assert!((0.0..=1.0).contains(&rate) && rate.is_finite());
        let bad = BetaPrior {
            alpha: f64::NAN,
            beta: -3.0,
        };
        let rate = empirical_bayes_rate(bad, 1, 2);
        assert!((0.0..=1.0).contains(&rate) && rate.is_finite());
    }

    #[test]
    fn wilson_interval_matches_known_values_and_edge_cases() {
        // 5 of 10 at 95%: the textbook Wilson interval is about [0.237, 0.763].
        let iv = wilson_interval_95(5, 10);
        assert!((iv.low - 0.2366).abs() < 1e-3, "low={}", iv.low);
        assert!((iv.high - 0.7634).abs() < 1e-3, "high={}", iv.high);
        assert!(iv.contains(0.5));
        assert!((iv.width() - (iv.high - iv.low)).abs() < 1e-12);

        // No data: everything is possible.
        assert_eq!(
            wilson_interval_95(0, 0),
            Interval {
                low: 0.0,
                high: 1.0
            }
        );
        // Boundary counts still touch their boundary.
        assert_eq!(wilson_interval_95(0, 10).low, 0.0);
        assert_eq!(wilson_interval_95(10, 10).high, 1.0);
        // More data at the same rate narrows the interval.
        assert!(wilson_interval_95(50, 100).width() < wilson_interval_95(5, 10).width());
        // Over-counted successes clamp rather than escaping [0, 1].
        let clamped = wilson_interval_95(99, 10);
        assert!(clamped.low >= 0.0 && clamped.high <= 1.0 && clamped.low <= clamped.high);
        // Degenerate z falls back instead of producing NaN.
        let fallback = wilson_interval(5, 10, f64::NAN);
        assert!(fallback.low.is_finite() && fallback.high.is_finite());
    }

    #[test]
    fn prediction_carries_probability_interval_and_support() {
        let pred = Prediction::from_counts("auth", prior(), 1, 10);
        assert_eq!(pred.subsystem_id, "auth");
        assert_eq!(pred.n, 10);
        // (2 + 1) / (10 + 10) with the prior above.
        assert!((pred.probability - 0.15).abs() < 1e-12);
        assert_eq!(pred.interval, wilson_interval_95(1, 10));
        assert!(pred.interval.low <= pred.interval.high);

        // No support: prior mean, widest interval, n = 0 said out loud.
        let cold = Prediction::from_counts("new-area", prior(), 0, 0);
        assert_eq!(cold.n, 0);
        assert!((cold.probability - 0.2).abs() < 1e-12);
        assert_eq!(cold.interval.width(), 1.0);
    }

    #[test]
    fn backtest_scores_perfect_and_baseline_predictions() {
        let perfect: Vec<(f64, bool)> = (0..10).map(|i| (f64::from(i % 2), i % 2 == 1)).collect();
        let result = BacktestResult::from_scored(&perfect, 0.5);
        assert_eq!(result.n, 10);
        assert!(result.brier.abs() < 1e-12, "brier={}", result.brier);
        assert!(result.log_loss.abs() < 1e-9, "log_loss={}", result.log_loss);
        assert!((result.baseline_brier - 0.25).abs() < 1e-12);
        assert!(result.beats_baseline());

        // A confident wrong prediction keeps log loss finite.
        let wrong = BacktestResult::from_scored(&[(1.0, false), (0.0, true)], 0.5);
        assert!(wrong.log_loss.is_finite() && wrong.log_loss > 1.0);
        assert!(wrong.brier > wrong.baseline_brier);
        assert!(!wrong.beats_baseline());

        // Nothing scored is reported as nothing scored.
        let empty = BacktestResult::from_scored(&[], 0.5);
        assert_eq!(empty.n, 0);
        assert!(!empty.beats_baseline());
    }

    #[test]
    fn ledger_counts_feed_prediction_end_to_end() {
        let mut ledger = OutcomeLedger::new();
        for i in 0..10 {
            let kind = if i < 2 {
                OutcomeKind::Revert
            } else {
                OutcomeKind::None
            };
            ledger.record(OutcomeEntry::new(format!("c{i}"), "auth", kind, 100 + i));
        }
        let (events, trials) = ledger.counts_through("auth", OutcomeKind::Revert, 1_000);
        let pred = Prediction::from_counts("auth", prior(), events, trials);
        assert_eq!(pred.n, 10);
        assert!((pred.probability - 0.2).abs() < 1e-12);
    }

    #[test]
    fn predict_subsystem_counts_any_adverse_kind_as_event() {
        let mut ledger = OutcomeLedger::new();
        ledger.record(OutcomeEntry::new("c1", "auth", OutcomeKind::Revert, 100));
        ledger.record(OutcomeEntry::new("c2", "auth", OutcomeKind::Collision, 200));
        ledger.record(OutcomeEntry::new(
            "c3",
            "auth",
            OutcomeKind::ReviewFriction,
            300,
        ));
        ledger.record(OutcomeEntry::new("c4", "auth", OutcomeKind::None, 400));
        ledger.record(OutcomeEntry::new("c5", "auth", OutcomeKind::None, 500));
        ledger.record(OutcomeEntry::new("c6", "billing", OutcomeKind::Revert, 600));

        // Three adverse kinds in five auth trials; billing does not leak in.
        let pred = predict_subsystem(&ledger, "auth", prior());
        assert_eq!(pred.subsystem_id, "auth");
        assert_eq!(pred.n, 5);
        // (2 + 3) / (10 + 5) with the prior above.
        assert!((pred.probability - 5.0 / 15.0).abs() < 1e-12);
        assert_eq!(pred.interval, wilson_interval_95(3, 5));

        // An unknown subsystem is cold, not an error.
        let cold = predict_subsystem(&ledger, "unknown", prior());
        assert_eq!(cold.n, 0);
        assert!((cold.probability - 0.2).abs() < 1e-12);
        assert_eq!(cold.interval.width(), 1.0);
    }

    #[test]
    fn predict_subsystem_on_empty_history_reports_whole_interval() {
        let pred = predict_subsystem(&OutcomeLedger::new(), "auth", prior());
        assert_eq!(pred.subsystem_id, "auth");
        assert_eq!(pred.n, 0);
        assert!((pred.probability - 0.2).abs() < 1e-12);
        assert_eq!(
            pred.interval,
            Interval {
                low: 0.0,
                high: 1.0
            }
        );

        // Nothing to score: reported as nothing scored, not a win.
        let empty = rolling_origin_backtest(&[], prior(), 0);
        assert_eq!(empty.n, 0);
        assert!(!empty.beats_baseline());

        // A `min_history` above the available history also scores nothing.
        let entries = vec![OutcomeEntry::new("c1", "auth", OutcomeKind::Revert, 100)];
        let gated = rolling_origin_backtest(&entries, prior(), 5);
        assert_eq!(gated.n, 0);
        assert!(!gated.beats_baseline());
    }

    #[test]
    fn rolling_origin_first_prediction_ignores_future_entries() {
        let early = vec![
            OutcomeEntry::new("c1", "auth", OutcomeKind::None, 100),
            OutcomeEntry::new("c2", "auth", OutcomeKind::None, 200),
            OutcomeEntry::new("c3", "auth", OutcomeKind::Revert, 300),
        ];
        let mut full = early.clone();
        full.push(OutcomeEntry::new("c4", "auth", OutcomeKind::Revert, 400));
        full.push(OutcomeEntry::new("c5", "auth", OutcomeKind::Collision, 500));
        full.push(OutcomeEntry::new(
            "future",
            "auth",
            OutcomeKind::Revert,
            10_000,
        ));

        // With `min_history` 2 the first scored entry is c3, predicted
        // from c1 and c2 only.
        let truncated_scored = scored_predictions(&early, prior(), 2);
        let full_scored = scored_predictions(&full, prior(), 2);
        assert_eq!(truncated_scored.len(), 1);
        assert!(full_scored.len() > truncated_scored.len());
        // The future entries are scored later, but the first prediction
        // is bit-identical to the truncated run's.
        assert_eq!(full_scored[0], truncated_scored[0]);
        // No adverse outcomes in the two training entries: (2 + 0) / (10 + 2).
        assert!((truncated_scored[0].0 - 2.0 / 12.0).abs() < 1e-12);
        assert!(truncated_scored[0].1);

        // A ledger truncated to before the first scored entry predicts
        // the same probability through the convenience function.
        let mut ledger_before = OutcomeLedger::new();
        for entry in &early[..2] {
            ledger_before.record(entry.clone());
        }
        let pred = predict_subsystem(&ledger_before, "auth", prior());
        assert_eq!(pred.n, 2);
        assert_eq!(pred.probability, truncated_scored[0].0);

        // Origins follow `observed_at`, not slice order.
        let mut shuffled = full.clone();
        shuffled.reverse();
        assert_eq!(scored_predictions(&shuffled, prior(), 2), full_scored);
    }

    #[test]
    fn rolling_origin_beats_prior_baseline_on_skewed_subsystems() {
        // Flat prior centred on 0.5, so the constant baseline always
        // predicts 0.5 for both subsystems.
        let skewed_prior = BetaPrior::from_mean_strength(0.5, 2.0);
        let mut entries = Vec::new();
        let mut observed_at = 1_000;
        for i in 0..20 {
            // "bad" is adverse 18 times in 20; "good" only twice.
            let bad_kind = if i == 9 || i == 19 {
                OutcomeKind::None
            } else {
                OutcomeKind::Revert
            };
            entries.push(OutcomeEntry::new(
                format!("bad-{i}"),
                "bad",
                bad_kind,
                observed_at,
            ));
            observed_at += 1;
            let good_kind = if i == 0 || i == 10 {
                OutcomeKind::ReviewFriction
            } else {
                OutcomeKind::None
            };
            entries.push(OutcomeEntry::new(
                format!("good-{i}"),
                "good",
                good_kind,
                observed_at,
            ));
            observed_at += 1;
        }

        let result = rolling_origin_backtest(&entries, skewed_prior, 5);
        // Five warm-up trials per subsystem are not scored: 40 - 2 * 5.
        assert_eq!(result.n, 30);
        assert!(
            result.brier < result.baseline_brier,
            "brier={} baseline_brier={}",
            result.brier,
            result.baseline_brier
        );
        assert!(result.beats_baseline());
    }

    #[test]
    fn render_interval_text_formats_exact_bounds() {
        let pred = Prediction {
            subsystem_id: "auth".to_string(),
            probability: 0.25,
            interval: Interval {
                low: 0.1,
                high: 0.5,
            },
            n: 42,
        };
        assert_eq!(render_interval_text(&pred), "[0.1000, 0.5000]");

        // The fragment is exactly the interval slice of the full line, so
        // extracting it left `render_prediction_text` unchanged.
        assert_eq!(
            render_prediction_text(&pred),
            format!("p=0.2500 interval={} n=42", render_interval_text(&pred))
        );

        // Boundary bounds and a tight interval round exactly.
        let boundary = Prediction {
            subsystem_id: "auth".to_string(),
            probability: 1.0,
            interval: Interval {
                low: 0.0,
                high: 1.0,
            },
            n: 10,
        };
        assert_eq!(render_interval_text(&boundary), "[0.0000, 1.0000]");

        let tight = Prediction {
            subsystem_id: "auth".to_string(),
            probability: 0.25,
            interval: Interval {
                low: 0.125,
                high: 0.375,
            },
            n: 7,
        };
        assert_eq!(render_interval_text(&tight), "[0.1250, 0.3750]");
    }

    #[test]
    fn render_prediction_text_formats_fixture_prediction_exactly() {
        let pred = Prediction {
            subsystem_id: "auth".to_string(),
            probability: 0.25,
            interval: Interval {
                low: 0.1,
                high: 0.5,
            },
            n: 42,
        };
        assert_eq!(
            render_prediction_text(&pred),
            "p=0.2500 interval=[0.1000, 0.5000] n=42"
        );
    }

    #[test]
    fn render_prediction_text_formats_zero_and_one_bounds() {
        let zero = Prediction {
            subsystem_id: "auth".to_string(),
            probability: 0.0,
            interval: Interval {
                low: 0.0,
                high: 1.0,
            },
            n: 0,
        };
        assert_eq!(
            render_prediction_text(&zero),
            "p=0.0000 interval=[0.0000, 1.0000] n=0"
        );

        let one = Prediction {
            subsystem_id: "auth".to_string(),
            probability: 1.0,
            interval: Interval {
                low: 0.0,
                high: 1.0,
            },
            n: 10,
        };
        assert_eq!(
            render_prediction_text(&one),
            "p=1.0000 interval=[0.0000, 1.0000] n=10"
        );
    }

    #[test]
    fn render_backtest_text_formats_fixture_result_exactly() {
        let winning = BacktestResult {
            n: 30,
            brier: 0.12346,
            log_loss: 0.0,
            baseline_brier: 0.25,
            baseline_log_loss: 0.0,
        };
        assert_eq!(
            render_backtest_text(&winning),
            "scored=30 brier=0.1235 baseline=0.2500 beats=true"
        );

        let losing = BacktestResult {
            n: 2,
            brier: 0.5,
            log_loss: 0.0,
            baseline_brier: 0.25,
            baseline_log_loss: 0.0,
        };
        assert_eq!(
            render_backtest_text(&losing),
            "scored=2 brier=0.5000 baseline=0.2500 beats=false"
        );

        let empty = BacktestResult::from_scored(&[], 0.5);
        assert_eq!(
            render_backtest_text(&empty),
            "scored=0 brier=0.0000 baseline=0.0000 beats=false"
        );
    }

    #[test]
    fn render_subsystem_predictions_matches_manual_composition_in_input_order() {
        let mut ledger = OutcomeLedger::new();
        ledger.record(OutcomeEntry::new("c1", "auth", OutcomeKind::Revert, 100));
        ledger.record(OutcomeEntry::new("c2", "auth", OutcomeKind::None, 200));
        ledger.record(OutcomeEntry::new(
            "c3",
            "billing",
            OutcomeKind::Collision,
            300,
        ));
        ledger.record(OutcomeEntry::new("c4", "billing", OutcomeKind::None, 400));
        ledger.record(OutcomeEntry::new(
            "c5",
            "billing",
            OutcomeKind::ReviewFriction,
            500,
        ));

        let p = prior();
        // Deliberately not the ledger's record order: the output must follow
        // the order of `subsystem_ids`, not the order entries were added.
        let ids = ["billing", "auth"];
        let manual = format!(
            "billing: {}\nauth: {}",
            render_prediction_text(&predict_subsystem(&ledger, "billing", p)),
            render_prediction_text(&predict_subsystem(&ledger, "auth", p)),
        );
        assert_eq!(render_subsystem_predictions(&ledger, &ids, p), manual);

        // The composed fixture is exactly this (adverse 2/3 for billing,
        // 1/2 for auth, with the prior centred on 0.2 of strength 10).
        assert_eq!(
            manual,
            "billing: p=0.3077 interval=[0.2077, 0.9385] n=3\n\
             auth: p=0.2500 interval=[0.0945, 0.9055] n=2"
        );
    }

    #[test]
    fn render_subsystem_predictions_with_no_ids_is_empty_string() {
        let mut ledger = OutcomeLedger::new();
        ledger.record(OutcomeEntry::new("c1", "auth", OutcomeKind::Revert, 100));
        assert_eq!(render_subsystem_predictions(&ledger, &[], prior()), "");
        // A ledger with no entries and no ids is still empty.
        assert_eq!(
            render_subsystem_predictions(&OutcomeLedger::new(), &[], prior()),
            ""
        );
    }
}
