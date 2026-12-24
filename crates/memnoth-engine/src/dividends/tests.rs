use super::*;

const T0: i64 = 1_800_000_000_000;
const VRP: i64 = 5 * MICRO_PER_VRP;

fn issuance(vrp_micro: i64, issued_at_ms: i64) -> DividendIssuance {
    DividendIssuance {
        asset_id: "asset-1".to_string(),
        author: "author-a".to_string(),
        verifier: Some("verifier-b".to_string()),
        maintainer: Some("maintainer-c".to_string()),
        project_pool: "project-pool-1".to_string(),
        outcome: OutcomeKind::CitedInAnswer,
        vrp_micro,
        issued_at_ms,
    }
}

fn entry(vrp_micro: i64) -> DividendEntry {
    DividendEntry::issue(issuance(vrp_micro, T0))
}

#[test]
fn worked_example_matches_spec_arithmetic() {
    // Base 10 points, cited (1.0), fresh (1.0), fourth reuse this
    // period (1/sqrt(4) = 0.5) -> 5 points, split 2.5 / 1.0 / 0.75 / 0.75.
    let vrp = verified_reuse_points_micro(
        10 * MICRO_PER_VRP,
        OutcomeKind::CitedInAnswer,
        1_000,
        4,
        false,
    );
    assert_eq!(vrp, VRP);
    let split = split_vrp(vrp, true, true);
    assert_eq!(split.author_micro, 2_500_000);
    assert_eq!(split.verifier_micro, 1_000_000);
    assert_eq!(split.maintainer_micro, 750_000);
    assert_eq!(split.project_pool_micro, 750_000);
    assert!(split.balances(vrp));
}

#[test]
fn diminishing_and_outcome_weights() {
    assert!((diminishing_factor(1) - 1.0).abs() < 1e-12);
    assert!((diminishing_factor(4) - 0.5).abs() < 1e-12);
    assert!((diminishing_factor(100) - 0.1).abs() < 1e-12);
    assert_eq!(diminishing_factor(0), 0.0);
    assert_eq!(diminishing_milli(1), 1_000);
    assert_eq!(diminishing_milli(4), 500);
    assert_eq!(diminishing_milli(100), 100);
    assert_eq!(diminishing_milli(0), 0);

    for (outcome, expected_points) in [
        (OutcomeKind::CitedInAnswer, 10),
        (OutcomeKind::TouchedByEdit, 10),
        (OutcomeKind::HumanKept, 5),
        (OutcomeKind::AdmittedOnly, 1),
        (OutcomeKind::NotRecorded, 0),
    ] {
        assert_eq!(
            verified_reuse_points_micro(10 * MICRO_PER_VRP, outcome, 1_000, 1, false,),
            expected_points * MICRO_PER_VRP,
            "{}",
            outcome.as_str()
        );
    }
    // Rank zero, expired freshness, and a negative base earn nothing;
    // freshness above fresh clamps to full weight.
    assert_eq!(
        verified_reuse_points_micro(
            10 * MICRO_PER_VRP,
            OutcomeKind::CitedInAnswer,
            1_000,
            0,
            false
        ),
        0
    );
    assert_eq!(
        verified_reuse_points_micro(10 * MICRO_PER_VRP, OutcomeKind::CitedInAnswer, 0, 1, false),
        0
    );
    assert_eq!(
        verified_reuse_points_micro(-10, OutcomeKind::CitedInAnswer, 1_000, 1, false),
        0
    );
    assert_eq!(
        verified_reuse_points_micro(
            10 * MICRO_PER_VRP,
            OutcomeKind::CitedInAnswer,
            2_000,
            1,
            false
        ),
        10 * MICRO_PER_VRP
    );
}

#[test]
fn t2_self_reuse_vests_zero() {
    assert_eq!(
        verified_reuse_points_micro(
            10 * MICRO_PER_VRP,
            OutcomeKind::CitedInAnswer,
            1_000,
            1,
            true
        ),
        0
    );
    let earned = verified_reuse_points_micro(
        10 * MICRO_PER_VRP,
        OutcomeKind::CitedInAnswer,
        1_000,
        1,
        true,
    );
    let issued = DividendEntry::issue(issuance(earned, T0));
    assert_eq!(issued.vrp_micro, 0);
    assert_eq!(issued.split.total_micro(), 0);
    assert!(issued.split_balances());
}

#[test]
fn absent_roles_fall_to_project_pool_and_splits_always_balance() {
    // Self-verified: verifier is the author, so the verifier share
    // falls to the project pool instead of vanishing.
    let mut self_verified = issuance(VRP, T0);
    self_verified.verifier = Some("author-a".to_string());
    let issued = DividendEntry::issue(self_verified);
    assert_eq!(issued.split.verifier_micro, 0);
    assert_eq!(issued.split.author_micro, 2_500_000);
    assert_eq!(issued.split.maintainer_micro, 750_000);
    assert_eq!(issued.split.project_pool_micro, 1_750_000);
    assert!(issued.split_balances());

    // No maintainer of record: that share falls to the pool too.
    let no_maintainer = split_vrp(VRP, true, false);
    assert_eq!(no_maintainer.maintainer_micro, 0);
    assert_eq!(no_maintainer.project_pool_micro, 1_500_000);
    assert!(no_maintainer.balances(VRP));

    // Odd amounts still conserve exactly; the pool absorbs the rest.
    for amount in [1_i64, 7, 999_983, VRP] {
        assert!(split_vrp(amount, true, true).balances(amount), "{amount}");
        assert!(split_vrp(amount, false, false).balances(amount), "{amount}");
    }
    assert_eq!(split_vrp(1, true, true).project_pool_micro, 1);
    assert_eq!(split_vrp(-5, true, true).total_micro(), 0);
}

#[test]
fn vesting_boundary_is_thirty_days_inclusive() {
    let issued = entry(VRP);
    assert_eq!(VESTING_MS, 30 * DAY_MS);
    assert_eq!(issued.vest_at_ms, T0 + VESTING_MS);
    assert!(!issued.is_vested_at(issued.vest_at_ms - 1));
    assert!(issued.is_vested_at(issued.vest_at_ms));
    assert_eq!(
        issued.vest(issued.vest_at_ms - 1).state,
        VestingState::Pending
    );
    assert_eq!(issued.vest(issued.vest_at_ms).state, VestingState::Vested);
    // The handed entry is never mutated.
    assert_eq!(issued.state, VestingState::Pending);
}

#[test]
fn t4_supersede_before_vest_claws_back_in_full() {
    let issued = entry(VRP);
    let outcome = claw_back_on_supersede(&issued, T0 + 10 * DAY_MS, VRP);
    assert_eq!(outcome.entry.state, VestingState::ClawedBack);
    assert_eq!(outcome.clawback_micro, VRP);
    assert_eq!(outcome.impairment_micro, 0);
    assert_eq!(issued.state, VestingState::Pending);

    // Re-applying to the terminal entry moves nothing.
    let again = claw_back_on_supersede(&outcome.entry, T0 + 11 * DAY_MS, VRP);
    assert_eq!(again.entry.state, VestingState::ClawedBack);
    assert_eq!(again.clawback_micro, 0);
    assert_eq!(again.impairment_micro, 0);

    // At exactly the vesting instant the entry counts as vested:
    // impairment, not clawback.
    let at_vest = claw_back_on_supersede(&issued, issued.vest_at_ms, VRP);
    assert_eq!(at_vest.entry.state, VestingState::Impaired);
    assert_eq!(at_vest.clawback_micro, 0);
    assert_eq!(at_vest.impairment_micro, VRP);
}

#[test]
fn supersede_after_vest_impairs_capped_at_lifetime_vested() {
    let vested = entry(VRP).vest(T0 + VESTING_MS);
    assert_eq!(vested.state, VestingState::Vested);

    let outcome = claw_back_on_supersede(&vested, T0 + 40 * DAY_MS, 10 * MICRO_PER_VRP);
    assert_eq!(outcome.entry.state, VestingState::Impaired);
    assert_eq!(outcome.clawback_micro, 0);
    assert_eq!(outcome.impairment_micro, VRP);
    assert_eq!(outcome.entry.impairment_micro, VRP);
    assert!(outcome.entry.split_balances());

    // The cap binds: impairment never exceeds the lifetime vested
    // total, and a negative lifetime total impairs nothing.
    let capped = claw_back_on_supersede(&vested, T0 + 40 * DAY_MS, 2 * MICRO_PER_VRP);
    assert_eq!(capped.impairment_micro, 2 * MICRO_PER_VRP);
    let floored = claw_back_on_supersede(&vested, T0 + 40 * DAY_MS, -5);
    assert_eq!(floored.entry.state, VestingState::Impaired);
    assert_eq!(floored.impairment_micro, 0);

    // The handed vested entry is untouched.
    assert_eq!(vested.state, VestingState::Vested);
    assert_eq!(vested.impairment_micro, 0);
}

#[test]
fn t1_statement_reconciles_opening_to_closing() {
    let opening = 7 * MICRO_PER_VRP;
    let mut statement = DividendStatement::try_new("2026-12", "policy-hash-1", opening).unwrap();
    assert_eq!(statement.format, DIVIDEND_FORMAT);
    assert_eq!(statement.period, "2026-12");

    let vested = entry(VRP).vest(T0 + VESTING_MS);
    let pending = entry(3 * MICRO_PER_VRP);
    let clawed = claw_back_on_supersede(&entry(4 * MICRO_PER_VRP), T0 + DAY_MS, 0).entry;
    let impaired = claw_back_on_supersede(
        &entry(6 * MICRO_PER_VRP).vest(T0 + VESTING_MS),
        T0 + 40 * DAY_MS,
        6 * MICRO_PER_VRP,
    )
    .entry;
    statement.entries = vec![vested, pending, clawed, impaired];

    assert_eq!(statement.issued_micro(), 18 * MICRO_PER_VRP);
    assert_eq!(statement.vested_micro(), VRP);
    assert_eq!(statement.pending_micro(), 3 * MICRO_PER_VRP);
    assert_eq!(statement.clawbacks_micro(), 4 * MICRO_PER_VRP);
    assert_eq!(statement.impairments_micro(), 6 * MICRO_PER_VRP);
    assert_eq!(statement.closing_micro(), 15 * MICRO_PER_VRP);
    assert!(statement.splits_balance());
    assert!(statement.reconciles());

    // A tampered split breaks both conservation and reconciliation.
    statement.entries[0].split.author_micro += 1;
    assert!(!statement.splits_balance());
    assert!(!statement.reconciles());
}

#[test]
fn period_validation_and_empty_statement() {
    assert!(DividendStatement::is_valid_period("2026-12"));
    assert!(DividendStatement::is_valid_period("1999-01"));
    for bad in [
        "2026-13",
        "2026-00",
        "2026-1",
        "202612",
        "abcd-ef",
        "2026-12-01",
        "",
    ] {
        assert!(!DividendStatement::is_valid_period(bad), "{bad}");
        assert!(matches!(
            DividendStatement::try_new(bad, "policy-hash-1", 0),
            Err(DividendError::InvalidPeriod(_))
        ));
    }
    assert_eq!(
        DividendStatement::try_new("2026-12", "policy-hash-1", -1),
        Err(DividendError::NegativeOpening(-1))
    );

    let empty = DividendStatement::try_new("2026-12", "policy-hash-1", 42).unwrap();
    assert!(empty.entries.is_empty());
    assert_eq!(empty.closing_micro(), 42);
    assert!(empty.reconciles());
}

fn reuse_event(asset_id: &str, at_ms: i64) -> DividendReuseEvent {
    DividendReuseEvent {
        asset_id: asset_id.to_string(),
        author: "author-a".to_string(),
        verifier: Some("verifier-b".to_string()),
        maintainer: Some("maintainer-c".to_string()),
        project_pool: "project-pool-1".to_string(),
        reuser: "reuser-d".to_string(),
        outcome: OutcomeKind::CitedInAnswer,
        at_ms,
        base_micro: 10 * MICRO_PER_VRP,
        freshness_milli: 1_000,
        superseded: false,
    }
}

#[test]
fn built_statement_from_single_event() {
    let pool_micro = 10 * MICRO_PER_VRP;
    let statement = build_statement(
        "2026-12",
        "policy-hash-1",
        pool_micro,
        T0 + 10 * DAY_MS,
        &[reuse_event("asset-1", T0)],
        &[],
    )
    .unwrap();

    assert_eq!(statement.format, DIVIDEND_FORMAT);
    assert_eq!(statement.period, "2026-12");
    assert_eq!(statement.policy_hash, "policy-hash-1");
    assert_eq!(statement.opening_micro, pool_micro);
    assert_eq!(statement.entries.len(), 1);

    let entry = &statement.entries[0];
    assert_eq!(entry.asset_id, "asset-1");
    assert_eq!(entry.author, "author-a");
    assert_eq!(entry.verifier.as_deref(), Some("verifier-b"));
    assert_eq!(entry.maintainer.as_deref(), Some("maintainer-c"));
    assert_eq!(entry.project_pool, "project-pool-1");
    assert_eq!(entry.outcome, OutcomeKind::CitedInAnswer);
    assert_eq!(entry.issued_at_ms, T0);
    assert_eq!(entry.vest_at_ms, T0 + VESTING_MS);
    assert_eq!(entry.vrp_micro, pool_micro);
    assert_eq!(entry.split.author_micro, 5 * MICRO_PER_VRP);
    assert_eq!(entry.split.verifier_micro, 2 * MICRO_PER_VRP);
    assert_eq!(entry.split.maintainer_micro, 3 * MICRO_PER_VRP / 2);
    assert_eq!(entry.split.project_pool_micro, 3 * MICRO_PER_VRP / 2);
    assert_eq!(entry.split.total_micro(), pool_micro);

    // Inside the vesting window at period end, the entry is pending.
    assert_eq!(entry.state, VestingState::Pending);
    assert_eq!(statement.issued_micro(), pool_micro);
    assert_eq!(statement.pending_micro(), pool_micro);
    assert_eq!(statement.clawbacks_micro(), 0);
    assert_eq!(statement.closing_micro(), 2 * pool_micro);
    assert!(statement.splits_balance());
    assert!(statement.reconciles());
}

#[test]
fn built_statement_superseded_claws_back_to_pool() {
    let pool_micro = 10 * MICRO_PER_VRP;
    let mut event = reuse_event("asset-1", T0);
    event.superseded = true;
    let statement = build_statement(
        "2026-12",
        "policy-hash-1",
        pool_micro,
        T0 + 10 * DAY_MS,
        &[event],
        &[],
    )
    .unwrap();

    assert_eq!(statement.entries.len(), 1);
    assert_eq!(statement.entries[0].state, VestingState::ClawedBack);
    assert_eq!(statement.entries[0].vrp_micro, pool_micro);
    assert_eq!(statement.issued_micro(), pool_micro);
    assert_eq!(statement.clawbacks_micro(), pool_micro);
    assert_eq!(statement.pending_micro(), 0);
    assert_eq!(statement.vested_micro(), 0);
    assert_eq!(statement.impairments_micro(), 0);
    // Clawed to the pool: the closing balance is the opening pool
    // again, and nothing stays allocated to any recipient.
    assert_eq!(statement.closing_micro(), pool_micro);
    assert_eq!(
        statement.pending_micro() + statement.vested_micro() + statement.clawbacks_micro(),
        pool_micro
    );
    assert!(statement.splits_balance());
    assert!(statement.reconciles());
}

#[test]
fn built_statement_policy_superseded_ids_claw_back() {
    let pool_micro = 10 * MICRO_PER_VRP;
    let statement = build_statement(
        "2026-12",
        "policy-hash-1",
        pool_micro,
        T0 + 10 * DAY_MS,
        &[reuse_event("asset-1", T0)],
        &["asset-1"],
    )
    .unwrap();
    assert_eq!(statement.entries[0].state, VestingState::ClawedBack);
    assert_eq!(statement.clawbacks_micro(), pool_micro);
    assert_eq!(statement.closing_micro(), pool_micro);
    assert!(statement.reconciles());

    // An id that names a different asset supersedes nothing.
    let untouched = build_statement(
        "2026-12",
        "policy-hash-1",
        pool_micro,
        T0 + 10 * DAY_MS,
        &[reuse_event("asset-1", T0)],
        &["asset-9"],
    )
    .unwrap();
    assert_eq!(untouched.entries[0].state, VestingState::Pending);
    assert_eq!(untouched.clawbacks_micro(), 0);
    assert!(untouched.reconciles());
}

#[test]
fn built_statement_conservation_against_policy_pool() {
    // Four reuses of one asset rank 1..=4, so diminishing returns
    // price a 10-point base at 10, 7.07, 5.77 and 5 points. The
    // policy pool funds exactly that total.
    let expected_vrp_micro = [10_000_000_i64, 7_070_000, 5_770_000, 5_000_000];
    let pool_micro: i64 = expected_vrp_micro.iter().sum();
    let events = [
        reuse_event("asset-1", T0),
        reuse_event("asset-1", T0),
        reuse_event("asset-1", T0),
        reuse_event("asset-1", T0),
    ];
    let statement = build_statement(
        "2026-12",
        "policy-hash-1",
        pool_micro,
        T0 + VESTING_MS,
        &events,
        &[],
    )
    .unwrap();

    assert_eq!(statement.entries.len(), expected_vrp_micro.len());
    let issued_vrp_micro: Vec<i64> = statement
        .entries
        .iter()
        .map(|entry| entry.vrp_micro)
        .collect();
    assert_eq!(issued_vrp_micro, expected_vrp_micro);
    assert!(
        statement
            .entries
            .iter()
            .all(|entry| entry.state == VestingState::Vested)
    );

    // Conservation: every micro of the policy pool is allocated
    // exactly once across the entries' splits, and thus issued.
    let allocated_micro: i128 = statement
        .entries
        .iter()
        .map(|entry| {
            entry.split.author_micro as i128
                + entry.split.verifier_micro as i128
                + entry.split.maintainer_micro as i128
                + entry.split.project_pool_micro as i128
        })
        .sum();
    assert_eq!(allocated_micro, pool_micro as i128);
    assert_eq!(statement.issued_micro(), pool_micro);
    assert_eq!(statement.vested_micro(), pool_micro);
    assert_eq!(statement.clawbacks_micro(), 0);
    assert_eq!(statement.impairments_micro(), 0);
    assert_eq!(statement.closing_micro(), 2 * pool_micro);
    assert!(statement.splits_balance());
    assert!(statement.reconciles());
}

#[test]
fn build_statement_rejects_invalid_period_and_negative_pool() {
    assert!(matches!(
        build_statement("2026-13", "policy-hash-1", 0, T0, &[], &[]),
        Err(DividendError::InvalidPeriod(_))
    ));
    assert_eq!(
        build_statement("2026-12", "policy-hash-1", -1, T0, &[], &[]),
        Err(DividendError::NegativeOpening(-1))
    );
}

#[test]
fn render_statement_header_entry_and_footer() {
    let statement = build_statement(
        "2026-12",
        "policy-hash-1",
        10 * MICRO_PER_VRP,
        T0 + 10 * DAY_MS,
        &[reuse_event("asset-1", T0)],
        &[],
    )
    .unwrap();
    assert_eq!(statement.entries[0].state, VestingState::Pending);

    assert_eq!(
        render_dividend_statement(&statement),
        concat!(
            "dividend period=2026-12 allocated=10000000\n",
            "asset-1 points=10000000 vested=false\n",
            "superseded=0"
        )
    );
}

#[test]
fn render_statement_marks_vested_and_pending_entries() {
    // Distinct assets, each a rank-one reuse of a fresh 10-point
    // base; one issued at T0 vests by period end, the other does not.
    let events = [
        reuse_event("asset-1", T0),
        reuse_event("asset-2", T0 + 10 * DAY_MS),
    ];
    let statement = build_statement(
        "2026-12",
        "policy-hash-1",
        20 * MICRO_PER_VRP,
        T0 + VESTING_MS,
        &events,
        &[],
    )
    .unwrap();
    assert_eq!(statement.entries[0].state, VestingState::Vested);
    assert_eq!(statement.entries[1].state, VestingState::Pending);

    assert_eq!(
        render_dividend_statement(&statement),
        concat!(
            "dividend period=2026-12 allocated=20000000\n",
            "asset-1 points=10000000 vested=true\n",
            "asset-2 points=10000000 vested=false\n",
            "superseded=0"
        )
    );
}

#[test]
fn render_statement_counts_clawed_and_impaired_entries() {
    // One superseded while still pending (clawed), one superseded
    // after vesting (impaired); both read vested=false.
    let mut clawed_event = reuse_event("asset-1", T0 + 35 * DAY_MS);
    clawed_event.superseded = true;
    let mut impaired_event = reuse_event("asset-2", T0);
    impaired_event.superseded = true;
    let statement = build_statement(
        "2026-12",
        "policy-hash-1",
        20 * MICRO_PER_VRP,
        T0 + 40 * DAY_MS,
        &[clawed_event, impaired_event],
        &[],
    )
    .unwrap();
    assert_eq!(statement.entries[0].state, VestingState::ClawedBack);
    assert_eq!(statement.entries[1].state, VestingState::Impaired);

    assert_eq!(
        render_dividend_statement(&statement),
        concat!(
            "dividend period=2026-12 allocated=20000000\n",
            "asset-1 points=10000000 vested=false\n",
            "asset-2 points=10000000 vested=false\n",
            "superseded=2"
        )
    );
}

#[test]
fn render_statement_of_empty_build() {
    let statement = build_statement("2026-12", "policy-hash-1", 42, T0, &[], &[]).unwrap();
    assert_eq!(
        render_dividend_statement(&statement),
        "dividend period=2026-12 allocated=0\nsuperseded=0"
    );
}
