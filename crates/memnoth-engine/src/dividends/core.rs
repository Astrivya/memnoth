/// Diminishing-returns factor for a reuse's 1-based rank among one
/// asset's reuses in a period: `1 / sqrt(rank)` (spec §5.2). The first
/// reuse counts in full, the fourth at half, the hundredth at a tenth —
/// volume alone cannot inflate one asset. Rank zero is not a reuse and
/// earns zero.
pub fn diminishing_factor(reuse_rank: u64) -> f64 {
    if reuse_rank == 0 {
        0.0
    } else {
        1.0 / (reuse_rank as f64).sqrt()
    }
}
/// [`diminishing_factor`] in thousandths, rounded: rank 1 → 1000,
/// rank 4 → 500, rank 100 → 100.
pub fn diminishing_milli(reuse_rank: u64) -> i64 {
    (diminishing_factor(reuse_rank) * 1_000.0).round() as i64
}
/// Verified Reuse Points for one eligible reuse, in micro-points
/// (spec §5.2):
/// `base × outcome_weight × freshness × diminishing(rank)`.
///
/// `base_micro` is the policy table value for the source kind;
/// `freshness_milli` is 1000 for a fresh source and 0 for one expired
/// or superseded at reuse time. Self-reuse by the author, a
/// not-recorded outcome, expired freshness, and rank zero all earn
/// zero. Pure integer arithmetic after the rounded diminishing factor,
/// so results are reproducible across runs.
pub fn verified_reuse_points_micro(
    base_micro: i64,
    outcome: OutcomeKind,
    freshness_milli: i64,
    reuse_rank: u64,
    self_reuse: bool,
) -> i64 {
    if self_reuse || base_micro <= 0 {
        return 0;
    }
    let weight = outcome.weight_milli();
    let freshness = freshness_milli.clamp(0, 1_000);
    let diminishing = diminishing_milli(reuse_rank);
    if weight == 0 || freshness == 0 || diminishing == 0 {
        return 0;
    }
    let numerator = base_micro as i128 * weight as i128 * freshness as i128 * diminishing as i128;
    let denominator: i128 = 1_000_000_000;
    ((numerator + denominator / 2) / denominator) as i64
}
/// Split `vrp_micro` into the four shares (spec §5.2 weights). The
/// project pool receives its nominal share plus any fallen share (a
/// self-verified asset's verifier share, a missing maintainer's share)
/// plus the sub-micro rounding remainder, so the parts always sum
/// exactly to the whole. Non-positive amounts split to all zeros.
pub fn split_vrp(
    vrp_micro: i64,
    verifier_eligible: bool,
    maintainer_present: bool,
) -> DividendSplit {
    if vrp_micro <= 0 {
        return DividendSplit {
            author_micro: 0,
            verifier_micro: 0,
            maintainer_micro: 0,
            project_pool_micro: 0,
        };
    }
    let share = |bps: i64| (vrp_micro as i128 * bps as i128 / BPS_TOTAL as i128) as i64;
    let author_micro = share(AUTHOR_SHARE_BPS);
    let verifier_micro = if verifier_eligible {
        share(VERIFIER_SHARE_BPS)
    } else {
        0
    };
    let maintainer_micro = if maintainer_present {
        share(MAINTAINER_SHARE_BPS)
    } else {
        0
    };
    DividendSplit {
        author_micro,
        verifier_micro,
        maintainer_micro,
        project_pool_micro: vrp_micro - author_micro - verifier_micro - maintainer_micro,
    }
}
/// The instant an entry issued at `issued_at_ms` vests: issue time plus
/// the 30-day window, saturating at the largest representable instant.
pub fn vesting_at_ms(issued_at_ms: i64) -> i64 {
    issued_at_ms.saturating_add(VESTING_MS)
}
/// Whether an entry issued at `issued_at_ms` has vested by `at_ms`.
/// Vesting is inclusive: at exactly the vesting instant it has vested.
pub fn is_vested_at(issued_at_ms: i64, at_ms: i64) -> bool {
    at_ms >= vesting_at_ms(issued_at_ms)
}
/// Apply a supersession to `entry` at `superseded_at_ms` (spec §5.2):
/// before vesting, the full amount claws back to the pool; after
/// vesting, a negative impairment applies, capped at
/// `lifetime_vested_micro` so no account goes below zero. A pending
/// entry superseded at or after its vesting instant counts as vested,
/// so the caller passes a lifetime total that includes this entry in
/// that case. Already-terminal entries pass through unchanged with
/// zero amounts. Pure: the handed entry is never mutated.
pub fn claw_back_on_supersede(
    entry: &DividendEntry,
    superseded_at_ms: i64,
    lifetime_vested_micro: i64,
) -> SupersedeOutcome {
    let mut next = entry.clone();
    if matches!(
        next.state,
        VestingState::ClawedBack | VestingState::Impaired
    ) {
        return SupersedeOutcome {
            entry: next,
            clawback_micro: 0,
            impairment_micro: 0,
        };
    }
    if next.state == VestingState::Pending && superseded_at_ms < next.vest_at_ms {
        next.state = VestingState::ClawedBack;
        return SupersedeOutcome {
            entry: next,
            clawback_micro: entry.vrp_micro.max(0),
            impairment_micro: 0,
        };
    }
    let impairment_micro = entry.vrp_micro.max(0).min(lifetime_vested_micro.max(0));
    next.state = VestingState::Impaired;
    next.impairment_micro = impairment_micro;
    SupersedeOutcome {
        entry: next,
        clawback_micro: 0,
        impairment_micro,
    }
}
