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
