/// Evaluate the coordinator apply gate for one proposal against the
/// slice identifiers the coordinator leased for the campaign.
///
/// Apply-ready requires all of:
///
/// * every expected slice present exactly once and sealed;
/// * no unexpected slices;
/// * every consolidated diff entry approved — a missing, `Pending` or
///   `Edited` state withholds that fact and blocks the gate, while a
///   `Rejected` fact is excluded without blocking;
/// * no duplicate, blank or unknown fact bindings;
/// * a non-empty proposal with at least one approved fact.
///
/// The decision is pure: it reads the proposal and the expected slice
/// list and returns the full accounting, naming each withheld, missing
/// or invalid item.
pub fn evaluate_apply_gate<S: AsRef<str>>(
    proposal: &FleetDreamProposal,
    expected_slice_ids: &[S],
) -> ApplyGateDecision {
    let expected: Vec<String> =
        dedup_preserve_order(expected_slice_ids.iter().map(|id| id.as_ref().to_string()));
    let expected_set: BTreeSet<&str> = expected.iter().map(String::as_str).collect();

    let mut slice_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut sealed_unique: BTreeSet<&str> = BTreeSet::new();
    for slice in &proposal.slices {
        let count = slice_counts.entry(slice.slice_id.as_str()).or_insert(0);
        *count += 1;
    }
    for slice in &proposal.slices {
        if slice_counts[slice.slice_id.as_str()] == 1 && slice.is_sealed() {
            sealed_unique.insert(slice.slice_id.as_str());
        }
    }

    let mut missing_slice_ids = Vec::new();
    let mut unsealed_slice_ids = Vec::new();
    for expected_id in &expected {
        if !slice_counts.contains_key(expected_id.as_str()) {
            missing_slice_ids.push(expected_id.clone());
        } else if !sealed_unique.contains(expected_id.as_str()) {
            unsealed_slice_ids.push(expected_id.clone());
        }
    }
    let duplicate_slice_ids: Vec<String> = slice_counts
        .iter()
        .filter(|(_, count)| **count > 1)
        .map(|(id, _)| (*id).to_string())
        .collect();
    let unexpected_slice_ids: Vec<String> = dedup_preserve_order(
        proposal
            .slices
            .iter()
            .map(|slice| slice.slice_id.clone())
            .filter(|id| !expected_set.contains(id.as_str())),
    );

    let mut diff_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for diff_ref in &proposal.consolidated_diff_refs {
        *diff_counts.entry(diff_ref.as_str()).or_insert(0) += 1;
    }
    let mut approval_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut approval_by_fact: BTreeMap<&str, FactApprovalState> = BTreeMap::new();
    for approval in &proposal.fact_approvals {
        *approval_counts
            .entry(approval.fact_id.as_str())
            .or_insert(0) += 1;
        approval_by_fact
            .entry(approval.fact_id.as_str())
            .or_insert(approval.state);
    }
    let duplicate_fact_ids: Vec<String> = diff_counts
        .keys()
        .chain(approval_counts.keys())
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|fact_id| {
            diff_counts.get(fact_id).copied().unwrap_or(0) > 1
                || approval_counts.get(fact_id).copied().unwrap_or(0) > 1
        })
        .map(str::to_string)
        .collect();

    let diff_set: BTreeSet<&str> = diff_counts.keys().copied().collect();
    let unknown_approval_fact_ids: Vec<String> = dedup_preserve_order(
        proposal
            .fact_approvals
            .iter()
            .map(|approval| approval.fact_id.clone())
            .filter(|fact_id| !diff_set.contains(fact_id.as_str())),
    );

    let mut approved_fact_ids = Vec::new();
    let mut withheld_fact_ids = Vec::new();
    let mut rejected_fact_ids = Vec::new();
    for fact_id in dedup_preserve_order(proposal.consolidated_diff_refs.iter().cloned()) {
        if fact_id.trim().is_empty() {
            withheld_fact_ids.push(fact_id);
            continue;
        }
        match approval_by_fact.get(fact_id.as_str()) {
            Some(FactApprovalState::Approved) => approved_fact_ids.push(fact_id),
            Some(FactApprovalState::Rejected) => rejected_fact_ids.push(fact_id),
            Some(FactApprovalState::Pending | FactApprovalState::Edited) | None => {
                withheld_fact_ids.push(fact_id);
            }
        }
    }

    let apply_ready = missing_slice_ids.is_empty()
        && unsealed_slice_ids.is_empty()
        && unexpected_slice_ids.is_empty()
        && duplicate_slice_ids.is_empty()
        && duplicate_fact_ids.is_empty()
        && unknown_approval_fact_ids.is_empty()
        && withheld_fact_ids.is_empty()
        && !proposal.slices.is_empty()
        && !proposal.consolidated_diff_refs.is_empty()
        && !approved_fact_ids.is_empty();

    ApplyGateDecision {
        apply_ready,
        missing_slice_ids,
        unsealed_slice_ids,
        unexpected_slice_ids,
        duplicate_slice_ids,
        approved_fact_ids,
        withheld_fact_ids,
        rejected_fact_ids,
        unknown_approval_fact_ids,
        duplicate_fact_ids,
    }
}
/// Approved fact approvals from one proposal, in proposal order.
///
/// Only `Approved` entries are returned, in the order they appear in the
/// proposal's approval list; `Pending`, `Edited` and `Rejected` entries
/// are excluded. This is a pure extraction with no engine mutation: it
/// does not validate slices, bindings or duplicates, so
/// [`evaluate_apply_gate`] remains the authority on whether applying
/// these facts is permitted.
pub fn apply_ready_facts(proposal: &FleetDreamProposal) -> Vec<FactApproval> {
    proposal
        .fact_approvals
        .iter()
        .filter(|approval| approval.state.is_approved())
        .cloned()
        .collect()
}
/// Compound the approved facts of one fleet proposal into the proposal
/// queue — the coordinator-side bridge from review to shared truth.
///
/// The ordering is the safety story, and each step is fail-closed:
///
/// * a blank `entity_name` is refused before the gate or the guard are
///   touched;
/// * the gate runs first ([`evaluate_apply_gate`] against
///   `expected_slice_ids`). A blocked proposal writes nothing, is not
///   offered to `guard`, and returns with `applied: false` plus the
///   gate's withheld and rejected lists — so the same content hash may
///   still apply once the gate passes;
/// * a ready proposal is offered to [`CompoundingGuard::apply_once`]
///   before anything is written. A replay returns
///   `replay_skipped: true` and writes nothing, however it was labelled;
/// * each approved fact, in gate (diff) order, is enqueued through
///   [`MemoryEngine::propose_belief_with`] — the engine's one propose
///   path — with the fact's diff reference as its content, the
///   consolidation dream kind ([`DREAM_KIND`]), no owner and no
///   effective time. Landing there matters: an approved fact becomes a
///   queued proposal card, never a belief. No observation is written, so
///   recall and search cannot see it until a person accepts the card.
///
/// The proposal types carry no per-fact entity, kind or confidence, so
/// the caller names the entity these facts are about (`entity_name` /
/// `entity_kind`) and confidence is recorded at 1.0: the proposal records
/// a human approval per fact, and no finer number exists to record.
/// Provenance names the origin, the proposal id and hash, the fact, and
/// the slice ids the fact rests on.
///
/// Writes are per-fact, as in [`crate::workflow::commit_slice`]: if the
/// engine refuses a later fact, the error propagates, cards already
/// created stay queued, and the guard has already admitted the hash, so
/// a retry is a replay rather than a partial second apply. Later slices
/// that resolve a diff reference to richer fact payloads can extend the
/// per-fact mapping without changing this gate-then-guard ordering.
pub fn apply_ready<S: AsRef<str>>(
    engine: &MemoryEngine,
    proposal: &FleetDreamProposal,
    expected_slice_ids: &[S],
    entity_name: &str,
    entity_kind: EntityKind,
    guard: &mut CompoundingGuard,
    now: i64,
) -> anyhow::Result<ApplyOutcome> {
    let entity_name = entity_name.trim();
    if entity_name.is_empty() {
        anyhow::bail!("applying a fleet dream proposal needs the entity its facts are about");
    }

    let decision = evaluate_apply_gate(proposal, expected_slice_ids);
    let hash = proposal_hash(proposal);
    let mut outcome = ApplyOutcome {
        applied: false,
        replay_skipped: false,
        proposal_hash: hash.clone(),
        created_proposal_ids: Vec::new(),
        approved_fact_ids: decision.approved_fact_ids.clone(),
        withheld_fact_ids: decision.withheld_fact_ids.clone(),
        rejected_fact_ids: decision.rejected_fact_ids.clone(),
    };
    if !decision.is_apply_ready() {
        return Ok(outcome);
    }

    match guard.apply_once(proposal) {
        CompoundingOutcome::Apply(_) => {}
        CompoundingOutcome::ReplaySkipped(_) => {
            outcome.replay_skipped = true;
            return Ok(outcome);
        }
    }

    let slice_ids: Vec<&str> = proposal
        .slices
        .iter()
        .map(|slice| slice.slice_id.as_str())
        .collect();
    for fact_id in &decision.approved_fact_ids {
        let provenance = serde_json::json!({
            "origin_kind": "shared_dreaming",
            "extractor_id": "shared_dreaming",
            "extractor_version": env!("CARGO_PKG_VERSION"),
            "proposal_id": proposal.proposal_id,
            "proposal_hash": hash.as_str(),
            "fact_id": fact_id,
            "slice_ids": slice_ids,
        })
        .to_string();
        let (id, created) = engine.propose_belief_with(
            entity_name,
            entity_kind,
            fact_id,
            DREAM_KIND,
            1.0,
            &provenance,
            now,
            None,
            None,
        )?;
        if created {
            outcome.created_proposal_ids.push(id);
        }
    }
    outcome.applied = true;
    Ok(outcome)
}
fn push_field(out: &mut String, label: &str, value: &str) {
    out.push_str(label);
    out.push('=');
    out.push_str(&serde_json::to_string(value).unwrap_or_default());
    out.push('\n');
}
