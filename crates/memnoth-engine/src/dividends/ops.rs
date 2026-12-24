/// Build one period's statement from `reuse_events`.
///
/// Each event becomes exactly one entry, in slice order, including
/// zero-point reuses (self-reuse, a not-recorded outcome, expired
/// freshness). Points come from [`verified_reuse_points_micro`] with
/// the event's base, outcome, and freshness; the reuse rank is the
/// event's 1-based ordinal among events for the same `asset_id` in
/// `reuse_events`, and self-reuse is `reuser == author`. The split is
/// the one [`DividendEntry::issue`] computes, so fallen shares land
/// in the project pool and every entry's split balances.
///
/// Vesting is evaluated at `period_end_ms`: an entry still pending
/// then stays pending, one whose window has elapsed is vested.
/// `opening_micro` is the policy pool balance carried into the
/// period; per-event points are priced from policy base values, never
/// rescaled to fit that pool.
///
/// An event is superseded when its own `superseded` flag is set or its
/// `asset_id` appears in `policy_superseded_ids`. Supersession is
/// evaluated as of `period_end_ms`, the only instant the flag and the
/// policy list supply: a superseded entry still pending then claws
/// back in full to the pool, and one already vested then is impaired,
/// capped at the vested total for its asset within this statement
/// (including itself). Clawed amounts return to the pool through the
/// closing identity, `opening + issued - clawbacks - impairments`.
pub fn build_statement(
    period: &str,
    policy_hash: &str,
    opening_micro: i64,
    period_end_ms: i64,
    reuse_events: &[DividendReuseEvent],
    policy_superseded_ids: &[&str],
) -> Result<DividendStatement, DividendError> {
    let mut statement = DividendStatement::try_new(period, policy_hash, opening_micro)?;
    let mut reuse_rank_by_asset: HashMap<&str, u64> = HashMap::new();
    let mut superseded = Vec::with_capacity(reuse_events.len());
    for event in reuse_events {
        let rank_count = reuse_rank_by_asset
            .entry(event.asset_id.as_str())
            .or_insert(0);
        *rank_count += 1;
        let reuse_rank = *rank_count;
        let vrp_micro = verified_reuse_points_micro(
            event.base_micro,
            event.outcome,
            event.freshness_milli,
            reuse_rank,
            event.reuser == event.author,
        );
        let entry = DividendEntry::issue(DividendIssuance {
            asset_id: event.asset_id.clone(),
            author: event.author.clone(),
            verifier: event.verifier.clone(),
            maintainer: event.maintainer.clone(),
            project_pool: event.project_pool.clone(),
            outcome: event.outcome,
            vrp_micro,
            issued_at_ms: event.at_ms,
        })
        .vest(period_end_ms);
        superseded
            .push(event.superseded || policy_superseded_ids.contains(&event.asset_id.as_str()));
        statement.entries.push(entry);
    }

    let mut lifetime_vested_by_asset: HashMap<String, i64> = HashMap::new();
    for entry in &statement.entries {
        if entry.state == VestingState::Vested {
            let lifetime = lifetime_vested_by_asset
                .entry(entry.asset_id.clone())
                .or_insert(0);
            *lifetime = lifetime.saturating_add(entry.vrp_micro);
        }
    }
    for (entry, is_superseded) in statement.entries.iter_mut().zip(superseded.iter()) {
        if !*is_superseded {
            continue;
        }
        let lifetime_vested_micro = lifetime_vested_by_asset
            .get(entry.asset_id.as_str())
            .copied()
            .unwrap_or(0);
        let outcome = claw_back_on_supersede(entry, period_end_ms, lifetime_vested_micro);
        *entry = outcome.entry;
    }
    Ok(statement)
}
