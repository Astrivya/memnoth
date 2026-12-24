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
