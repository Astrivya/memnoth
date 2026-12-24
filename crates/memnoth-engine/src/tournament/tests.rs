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
