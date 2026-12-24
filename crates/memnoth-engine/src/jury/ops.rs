/// Run one sealed panel of ballots to a gate-facing decision.
///
/// Pure: the ballots are inputs, there are no model calls and no
/// clock reads. The given `policy` is applied directly — its path
/// globs are ignored, because selecting the policy for a path is the
/// caller's job ([`policy_for_path`] does that selection) — and the
/// weighted plurality, threshold, admitted-juror minimum, and dissent
/// floor are decided by [`compute_quorum`]. An investigate plurality
/// collapses to [`JuryOutcomeKind::NoQuorum`].
///
/// The ballots must form a single cluster's panel. A panel spanning
/// more than one `cluster_id` is not one decision, so it fails closed:
/// `NoQuorum`, nothing admitted, every ballot withheld verbatim in
/// deterministic order, and no dissent (dissent records are assembled
/// only from admitted losing votes). An empty panel is likewise
/// `NoQuorum` with zero counts. Dissent records produced here carry
/// `valid_from = 0`; use [`compute_quorum`] directly when a real
/// timestamp is needed.
pub fn run_jury(ballots: &[JurorVote], policy: &QuorumPolicy) -> JuryOutcome {
    let mut sorted: Vec<JurorVote> = ballots.to_vec();
    sorted.sort_by(compare_ballots);

    let mixed_clusters = sorted
        .windows(2)
        .any(|pair| pair[0].cluster_id != pair[1].cluster_id);
    if mixed_clusters {
        return JuryOutcome {
            outcome: JuryOutcomeKind::NoQuorum,
            cluster_id: String::new(),
            policy_id: policy.id.clone(),
            threshold: if policy.threshold.is_finite() && policy.threshold >= 0.0 {
                policy.threshold
            } else {
                0.0
            },
            weighted_merge: 0.0,
            weighted_block: 0.0,
            weighted_investigate: 0.0,
            offered: sorted.len(),
            admitted: Vec::new(),
            withheld: sorted,
            dissent: Vec::new(),
        };
    }

    let cluster_id = sorted.first().map_or("", |v| v.cluster_id.as_str());
    let mut applied = policy.clone();
    applied.path_globs.clear();
    let quorum = compute_quorum(&sorted, cluster_id, "", &[applied], 0);
    let QuorumResult {
        cluster_id,
        outcome,
        policy_id,
        threshold,
        weighted_merge,
        weighted_block,
        weighted_investigate,
        admitted,
        withheld,
        dissent,
        ..
    } = quorum;

    JuryOutcome {
        outcome: JuryOutcomeKind::from(outcome),
        cluster_id,
        // The applied policy always matches (its globs were cleared
        // above), so `None` is unreachable; fall back to empty rather
        // than panic if that ever changes.
        policy_id: policy_id.unwrap_or_default(),
        threshold,
        weighted_merge,
        weighted_block,
        weighted_investigate,
        offered: ballots.len(),
        admitted,
        withheld,
        dissent,
    }
}
