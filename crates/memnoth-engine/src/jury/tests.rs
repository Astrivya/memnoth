use super::*;

/// A weight-1.0 admitted vote on `cluster-1`: test-receipt
/// evidence (strength 1.0) at calibration and independence 1.0.
fn vote(juror: &str, verdict: VoteVerdict, severity: Severity) -> JurorVote {
    JurorVote::new(
        juror,
        "cluster-1",
        verdict,
        severity,
        vec![EvidenceRef {
            kind: EvidenceKind::TestReceipt,
            pointer: format!("tests/{juror}.rs:1"),
        }],
        1.0,
        1.0,
    )
}

/// A ballot with no evidence refs: inadmissible, weighs zero.
fn unevidenced(juror: &str, verdict: VoteVerdict) -> JurorVote {
    JurorVote::new(
        juror,
        "cluster-1",
        verdict,
        Severity::P2,
        Vec::new(),
        1.0,
        1.0,
    )
}

fn assert_receipt(outcome: &JuryOutcome, offered: usize) {
    assert_eq!(outcome.offered, offered);
    assert_eq!(
        outcome.offered,
        outcome.admitted.len() + outcome.withheld.len()
    );
    assert!(outcome.receipt_reconciles());
}

#[test]
fn unanimous_merge() {
    let ballots = vec![
        vote("ana", VoteVerdict::Merge, Severity::P2),
        vote("ben", VoteVerdict::Merge, Severity::P2),
        vote("cy", VoteVerdict::Merge, Severity::P2),
    ];
    let outcome = run_jury(&ballots, &QuorumPolicy::auto());

    assert_eq!(outcome.outcome, JuryOutcomeKind::Merge);
    assert_eq!(outcome.outcome.as_str(), "merge");
    assert_eq!(outcome.gate_exit_code(), 0);
    assert_eq!(outcome.cluster_id, "cluster-1");
    assert_eq!(outcome.policy_id, "auto");
    assert_eq!(outcome.weighted_merge, 3.0);
    assert_eq!(outcome.admitted_count(), 3);
    assert_eq!(outcome.withheld_count(), 0);
    assert!(outcome.dissent.is_empty());
    assert_receipt(&outcome, 3);
}

#[test]
fn split_block() {
    let ballots = vec![
        vote("ana", VoteVerdict::Block, Severity::P1),
        vote("ben", VoteVerdict::Block, Severity::P1),
        vote("cy", VoteVerdict::Block, Severity::P1),
        vote("dee", VoteVerdict::Merge, Severity::P2),
    ];
    let outcome = run_jury(&ballots, &QuorumPolicy::auto());

    assert_eq!(outcome.outcome, JuryOutcomeKind::Block);
    assert_eq!(outcome.gate_exit_code(), 2);
    assert_eq!(outcome.weighted_block, 3.0);
    assert_eq!(outcome.weighted_merge, 1.0);
    assert_eq!(outcome.dissent.len(), 1);
    assert_eq!(outcome.dissent[0].juror, "dee");
    assert_eq!(outcome.dissent[0].severity, Severity::P2);
    assert!(outcome.dissent[0].is_open());
    assert_receipt(&outcome, 4);
}

#[test]
fn tie_no_quorum() {
    let ballots = vec![
        vote("ana", VoteVerdict::Merge, Severity::P2),
        vote("ben", VoteVerdict::Merge, Severity::P2),
        vote("cy", VoteVerdict::Block, Severity::P2),
        vote("dee", VoteVerdict::Block, Severity::P2),
    ];
    let outcome = run_jury(&ballots, &QuorumPolicy::auto());

    assert_eq!(outcome.outcome, JuryOutcomeKind::NoQuorum);
    assert_eq!(outcome.gate_exit_code(), 1);
    assert_eq!(outcome.weighted_merge, outcome.weighted_block);
    // No plurality: every admitted vote is preserved as dissent.
    assert_eq!(outcome.dissent.len(), 4);
    assert_receipt(&outcome, 4);
}

#[test]
fn dissent_preserved_on_merge() {
    // The block vote sits below the auto preset's P1 dissent
    // floor, so the merge stands — but the dissent is kept.
    let ballots = vec![
        vote("ana", VoteVerdict::Merge, Severity::P2),
        vote("ben", VoteVerdict::Merge, Severity::P2),
        vote("cy", VoteVerdict::Merge, Severity::P2),
        vote("dee", VoteVerdict::Block, Severity::P2),
    ];
    let outcome = run_jury(&ballots, &QuorumPolicy::auto());

    assert_eq!(outcome.outcome, JuryOutcomeKind::Merge);
    assert_eq!(outcome.dissent.len(), 1);
    let dissent = &outcome.dissent[0];
    assert_eq!(dissent.juror, "dee");
    assert_eq!(dissent.cluster_id, "cluster-1");
    assert_eq!(dissent.severity, Severity::P2);
    assert!(dissent.is_open());
    // The pure runner reads no clock and stamps valid_from 0.
    assert_eq!(dissent.valid_from, 0);
    assert_receipt(&outcome, 4);
}

#[test]
fn withheld_ballots_still_receipt() {
    let ballots = vec![
        vote("ana", VoteVerdict::Merge, Severity::P2),
        vote("ben", VoteVerdict::Merge, Severity::P2),
        vote("cy", VoteVerdict::Merge, Severity::P2),
        unevidenced("dee", VoteVerdict::Merge),
    ];
    let outcome = run_jury(&ballots, &QuorumPolicy::auto());

    assert_eq!(outcome.outcome, JuryOutcomeKind::Merge);
    assert_eq!(outcome.admitted_count(), 3);
    assert_eq!(outcome.withheld_count(), 1);
    assert_eq!(outcome.withheld[0].juror, "dee");
    assert_receipt(&outcome, 4);
}

#[test]
fn input_order_does_not_change_outcome() {
    let ballots = vec![
        vote("dee", VoteVerdict::Block, Severity::P2),
        unevidenced("eli", VoteVerdict::Merge),
        vote("cy", VoteVerdict::Merge, Severity::P2),
        vote("ana", VoteVerdict::Merge, Severity::P2),
        vote("ben", VoteVerdict::Merge, Severity::P2),
    ];
    let mut reversed = ballots.clone();
    reversed.reverse();

    let forward = run_jury(&ballots, &QuorumPolicy::auto());
    let backward = run_jury(&reversed, &QuorumPolicy::auto());

    assert_eq!(forward, backward);
    assert_eq!(forward.outcome, JuryOutcomeKind::Merge);
    assert_receipt(&forward, 5);
}

#[test]
fn empty_panel_no_quorum() {
    let outcome = run_jury(&[], &QuorumPolicy::auto());

    assert_eq!(outcome.outcome, JuryOutcomeKind::NoQuorum);
    assert_eq!(outcome.gate_exit_code(), 1);
    assert!(outcome.admitted.is_empty());
    assert!(outcome.withheld.is_empty());
    assert!(outcome.dissent.is_empty());
    assert_receipt(&outcome, 0);
}

#[test]
fn mixed_clusters_fail_closed() {
    let mut stray = vote("cy", VoteVerdict::Merge, Severity::P2);
    stray.cluster_id = "cluster-2".to_string();
    let ballots = vec![
        vote("ana", VoteVerdict::Merge, Severity::P2),
        vote("ben", VoteVerdict::Merge, Severity::P2),
        stray,
    ];
    let outcome = run_jury(&ballots, &QuorumPolicy::auto());

    assert_eq!(outcome.outcome, JuryOutcomeKind::NoQuorum);
    assert_eq!(outcome.cluster_id, "");
    assert!(outcome.admitted.is_empty());
    assert_eq!(outcome.withheld.len(), 3);
    assert!(outcome.dissent.is_empty());
    assert_receipt(&outcome, 3);
}

#[test]
fn render_jury_text_unanimous() {
    // Same ballots as `unanimous_merge`: no dissent, so a single
    // header line with the exact counts.
    let ballots = vec![
        vote("ana", VoteVerdict::Merge, Severity::P2),
        vote("ben", VoteVerdict::Merge, Severity::P2),
        vote("cy", VoteVerdict::Merge, Severity::P2),
    ];
    let outcome = run_jury(&ballots, &QuorumPolicy::auto());

    assert_eq!(render_jury_text(&outcome), "merge admitted=3 withheld=0");
}

#[test]
fn render_jury_text_split() {
    // A 3-2 merge split: the two block votes sit below the auto
    // preset's P1 dissent floor, so the merge stands and both are
    // preserved as dissent. This checks the per-dissent lines and
    // that they follow the stored (juror-sorted) order.
    let ballots = vec![
        vote("ana", VoteVerdict::Merge, Severity::P2),
        vote("ben", VoteVerdict::Merge, Severity::P2),
        vote("cy", VoteVerdict::Merge, Severity::P2),
        vote("dee", VoteVerdict::Block, Severity::P2),
        vote("eli", VoteVerdict::Block, Severity::P2),
    ];
    let outcome = run_jury(&ballots, &QuorumPolicy::auto());

    assert_eq!(
        render_jury_text(&outcome),
        "merge admitted=5 withheld=0\n\
             dee block vote at severity P2 preserved as dissent\n\
             eli block vote at severity P2 preserved as dissent"
    );
}

#[test]
fn render_jury_text_empty() {
    let outcome = run_jury(&[], &QuorumPolicy::auto());

    assert_eq!(
        render_jury_text(&outcome),
        "no-quorum admitted=0 withheld=0"
    );
}
