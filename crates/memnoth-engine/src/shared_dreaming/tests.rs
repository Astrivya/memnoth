use super::*;

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn sealed_slice(slice_id: &str) -> DreamSlice {
    DreamSlice::new(
        slice_id,
        strings(&[&format!("session-{slice_id}")]),
        strings(&[&format!("hash-{slice_id}")]),
    )
}

fn approved(fact_id: &str) -> FactApproval {
    FactApproval::new(fact_id, FactApprovalState::Approved)
}

fn proposal(
    slices: Vec<DreamSlice>,
    diff_refs: &[&str],
    approvals: Vec<FactApproval>,
) -> FleetDreamProposal {
    FleetDreamProposal::new("proposal-1", slices, strings(diff_refs), approvals)
}

#[test]
fn sealed_slice_requires_refs_and_hashes() {
    assert!(sealed_slice("a").is_sealed());
    assert!(!DreamSlice::new("a", vec![], strings(&["h"])).is_sealed());
    assert!(!DreamSlice::new("a", strings(&["s"]), vec![]).is_sealed());
    assert!(!DreamSlice::new("a", strings(&[" "]), strings(&["h"])).is_sealed());
    assert!(!DreamSlice::new("a", strings(&["s"]), strings(&[""])).is_sealed());
}

#[test]
fn manifest_hash_ignores_input_order() {
    let left = DreamSlice::new("a", strings(&["s2", "s1"]), strings(&["h2", "h1"]));
    let right = DreamSlice::new("a", strings(&["s1", "s2"]), strings(&["h1", "h2"]));
    assert_eq!(
        left.evidence_manifest_hash(),
        right.evidence_manifest_hash()
    );
}

#[test]
fn gate_ready_when_slices_present_and_facts_approved() {
    let proposal = proposal(
        vec![sealed_slice("a"), sealed_slice("b")],
        &["f1", "f2"],
        vec![approved("f1"), approved("f2")],
    );
    let decision = evaluate_apply_gate(&proposal, &["a", "b"]);
    assert!(decision.is_apply_ready());
    assert_eq!(decision.approved_fact_ids, strings(&["f1", "f2"]));
    assert!(decision.withheld_fact_ids.is_empty());
    assert!(decision.missing_slice_ids.is_empty());
}

#[test]
fn gate_withholds_missing_pending_and_edited_approvals() {
    let proposal = proposal(
        vec![sealed_slice("a")],
        &["f1", "f2", "f3", "f4"],
        vec![
            approved("f1"),
            FactApproval::new("f2", FactApprovalState::Pending),
            FactApproval::new("f3", FactApprovalState::Edited),
        ],
    );
    let decision = evaluate_apply_gate(&proposal, &["a"]);
    assert!(!decision.is_apply_ready());
    assert_eq!(decision.withheld_fact_ids, strings(&["f2", "f3", "f4"]));
    assert_eq!(decision.approved_fact_ids, strings(&["f1"]));
}

#[test]
fn gate_blocks_on_missing_unsealed_and_unexpected_slices() {
    let unsealed = DreamSlice::new("b", strings(&["session-b"]), vec![]);
    let proposal = proposal(
        vec![sealed_slice("a"), unsealed, sealed_slice("extra")],
        &["f1"],
        vec![approved("f1")],
    );
    let decision = evaluate_apply_gate(&proposal, &["a", "b", "c"]);
    assert!(!decision.is_apply_ready());
    assert_eq!(decision.missing_slice_ids, strings(&["c"]));
    assert_eq!(decision.unsealed_slice_ids, strings(&["b"]));
    assert_eq!(decision.unexpected_slice_ids, strings(&["extra"]));
}

#[test]
fn gate_excludes_rejected_without_withholding() {
    let proposal = proposal(
        vec![sealed_slice("a")],
        &["f1", "f2"],
        vec![
            approved("f1"),
            FactApproval::new("f2", FactApprovalState::Rejected),
        ],
    );
    let decision = evaluate_apply_gate(&proposal, &["a"]);
    assert!(decision.is_apply_ready());
    assert_eq!(decision.approved_fact_ids, strings(&["f1"]));
    assert_eq!(decision.rejected_fact_ids, strings(&["f2"]));
    assert!(decision.withheld_fact_ids.is_empty());
}

#[test]
fn gate_blocks_on_unknown_and_duplicate_bindings() {
    let proposal = proposal(
        vec![sealed_slice("a")],
        &["f1", "f1"],
        vec![approved("f1"), approved("ghost")],
    );
    let decision = evaluate_apply_gate(&proposal, &["a"]);
    assert!(!decision.is_apply_ready());
    assert_eq!(decision.unknown_approval_fact_ids, strings(&["ghost"]));
    assert_eq!(decision.duplicate_fact_ids, strings(&["f1"]));
}

#[test]
fn gate_never_ready_on_empty_or_all_rejected() {
    let empty = proposal(vec![], &[], vec![]);
    assert!(!evaluate_apply_gate(&empty, &[] as &[&str]).is_apply_ready());

    let all_rejected = proposal(
        vec![sealed_slice("a")],
        &["f1"],
        vec![FactApproval::new("f1", FactApprovalState::Rejected)],
    );
    let decision = evaluate_apply_gate(&all_rejected, &["a"]);
    assert!(!decision.is_apply_ready());
    assert!(decision.withheld_fact_ids.is_empty());
    assert_eq!(decision.rejected_fact_ids, strings(&["f1"]));
}

#[test]
fn proposal_hash_ignores_label_and_input_order_but_not_content() {
    let base = proposal(
        vec![sealed_slice("a"), sealed_slice("b")],
        &["f1", "f2"],
        vec![approved("f1"), approved("f2")],
    );
    let mut relabelled = base.clone();
    relabelled.proposal_id = "proposal-2".to_string();
    relabelled.slices.reverse();
    relabelled.consolidated_diff_refs.reverse();
    relabelled.fact_approvals.reverse();
    assert_eq!(proposal_hash(&base), proposal_hash(&relabelled));
    assert_eq!(base.content_hash(), relabelled.content_hash());

    let mut changed = base.clone();
    changed.fact_approvals[0].state = FactApprovalState::Rejected;
    assert_ne!(proposal_hash(&base), proposal_hash(&changed));
}

#[test]
fn compounding_guard_admits_each_proposal_once() {
    let first = proposal(vec![sealed_slice("a")], &["f1"], vec![approved("f1")]);
    let replay = {
        let mut copy = first.clone();
        copy.proposal_id = "replay-label".to_string();
        copy
    };
    let different = proposal(
        vec![sealed_slice("a")],
        &["f1", "f2"],
        vec![approved("f1"), approved("f2")],
    );

    let mut guard = CompoundingGuard::new();
    assert!(guard.is_empty());
    let admitted = guard.apply_once(&first);
    assert!(admitted.is_apply());
    assert!(guard.has_applied(&first));

    let replayed = guard.apply_once(&replay);
    assert!(!replayed.is_apply());
    assert_eq!(replayed.hash(), admitted.hash());
    assert_eq!(guard.len(), 1);

    assert!(guard.apply_once(&different).is_apply());
    assert_eq!(guard.len(), 2);
}

#[test]
fn dedupe_collapses_replays_keeping_first() {
    let first = proposal(vec![sealed_slice("a")], &["f1"], vec![approved("f1")]);
    let other = proposal(vec![sealed_slice("b")], &["f2"], vec![approved("f2")]);
    let batch = vec![first.clone(), other.clone(), first.clone()];
    let deduped = dedupe_proposals_by_hash(&batch);
    assert_eq!(deduped, vec![first, other]);
}

#[test]
fn apply_ready_facts_returns_only_approved_in_proposal_order() {
    let proposal = proposal(
        vec![sealed_slice("a")],
        &["f1", "f2", "f3", "f4", "f5"],
        vec![
            FactApproval::new("f4", FactApprovalState::Rejected),
            approved("f3"),
            FactApproval::new("f2", FactApprovalState::Pending),
            approved("f1"),
            FactApproval::new("f5", FactApprovalState::Edited),
        ],
    );
    let ready = apply_ready_facts(&proposal);
    assert_eq!(ready, vec![approved("f3"), approved("f1")]);
    assert!(ready.iter().all(|approval| approval.state.is_approved()));
}

#[test]
fn apply_ready_facts_empty_when_nothing_approved() {
    let undecided = proposal(
        vec![sealed_slice("a")],
        &["f1", "f2"],
        vec![
            FactApproval::new("f1", FactApprovalState::Pending),
            FactApproval::new("f2", FactApprovalState::Rejected),
        ],
    );
    assert!(apply_ready_facts(&undecided).is_empty());

    let empty = proposal(vec![], &[], vec![]);
    assert!(apply_ready_facts(&empty).is_empty());
}

#[test]
fn withheld_summary_mirrors_gate_lists() {
    let proposal = proposal(
        vec![sealed_slice("a")],
        &["f1", "f2", "f3", "f4", "f5", "f2", " "],
        vec![
            approved("f1"),
            FactApproval::new("f2", FactApprovalState::Pending),
            FactApproval::new("f3", FactApprovalState::Edited),
            FactApproval::new("f5", FactApprovalState::Rejected),
        ],
    );
    let decision = evaluate_apply_gate(&proposal, &["a"]);
    let (blocking, rejected) = withheld_summary(&proposal);
    assert_eq!(blocking, decision.withheld_fact_ids);
    assert_eq!(rejected, decision.rejected_fact_ids);
    assert_eq!(blocking, strings(&["f2", "f3", "f4", " "]));
    assert_eq!(rejected, strings(&["f5"]));
}

#[test]
fn withheld_summary_empty_blocking_when_all_decided() {
    let proposal = proposal(
        vec![sealed_slice("a")],
        &["f1", "f2"],
        vec![
            approved("f1"),
            FactApproval::new("f2", FactApprovalState::Rejected),
        ],
    );
    let (blocking, rejected) = withheld_summary(&proposal);
    assert!(blocking.is_empty());
    assert_eq!(rejected, strings(&["f2"]));
}

const T0: i64 = 1_760_000_000_000;

fn observation_count(engine: &MemoryEngine) -> i64 {
    engine
        .connection()
        .query_row("SELECT COUNT(*) FROM observations", [], |row| row.get(0))
        .unwrap()
}

fn ready_proposal() -> FleetDreamProposal {
    proposal(
        vec![sealed_slice("a")],
        &["the deploy runs on fridays", "the queue is redis"],
        vec![
            approved("the deploy runs on fridays"),
            approved("the queue is redis"),
        ],
    )
}

#[test]
fn apply_ready_enqueues_approved_facts_as_proposals_not_beliefs() {
    let engine = MemoryEngine::open_in_memory().unwrap();
    let ready = ready_proposal();
    let mut guard = CompoundingGuard::new();

    let outcome = apply_ready(
        &engine,
        &ready,
        &["a"],
        "acme",
        EntityKind::Concept,
        &mut guard,
        T0,
    )
    .unwrap();

    assert!(outcome.applied);
    assert!(!outcome.replay_skipped);
    assert_eq!(outcome.proposal_hash, proposal_hash(&ready));
    assert_eq!(
        outcome.approved_fact_ids,
        strings(&["the deploy runs on fridays", "the queue is redis"])
    );
    assert!(outcome.withheld_fact_ids.is_empty());
    assert!(outcome.rejected_fact_ids.is_empty());
    assert_eq!(outcome.created_proposal_ids.len(), 2);
    assert!(guard.has_applied(&ready));

    // Proposals, not beliefs: queued cards exist, no observation does,
    // so search cannot see the facts yet.
    assert_eq!(observation_count(&engine), 0);
    assert!(
        engine
            .search_observations("fridays", 10, T0)
            .unwrap()
            .is_empty()
    );
    let queued = engine.list_proposals(Some("proposed"), T0).unwrap();
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0].id, outcome.created_proposal_ids[0]);
    assert_eq!(queued[1].id, outcome.created_proposal_ids[1]);
    assert_eq!(queued[0].content, "the deploy runs on fridays");
    assert_eq!(queued[1].content, "the queue is redis");
    assert_eq!(queued[0].entity_name, "acme");
    assert_eq!(queued[0].entity_kind, EntityKind::Concept.as_str());
    assert_eq!(queued[0].kind, DREAM_KIND);
    assert!(
        queued[0]
            .provenance
            .contains("\"origin_kind\":\"shared_dreaming\"")
    );
    assert!(
        queued[0]
            .provenance
            .contains(&format!("\"proposal_hash\":\"{}\"", outcome.proposal_hash))
    );
    assert_eq!(queued[0].owner, None);
    assert_eq!(queued[0].effective_at, None);
}

#[test]
fn apply_ready_replay_is_skipped_by_the_guard_and_writes_nothing() {
    let engine = MemoryEngine::open_in_memory().unwrap();
    let ready = ready_proposal();
    let mut guard = CompoundingGuard::new();

    let first = apply_ready(
        &engine,
        &ready,
        &["a"],
        "acme",
        EntityKind::Concept,
        &mut guard,
        T0,
    )
    .unwrap();
    assert!(first.applied);
    assert_eq!(first.created_proposal_ids.len(), 2);

    // The same sealed content under a fresh label is the same
    // proposal: the guard admits it exactly once.
    let mut replay = ready.clone();
    replay.proposal_id = "re-delivered".to_string();
    let outcome = apply_ready(
        &engine,
        &replay,
        &["a"],
        "acme",
        EntityKind::Concept,
        &mut guard,
        T0 + 1000,
    )
    .unwrap();

    assert!(!outcome.applied);
    assert!(outcome.replay_skipped);
    assert_eq!(outcome.proposal_hash, first.proposal_hash);
    assert!(outcome.created_proposal_ids.is_empty());
    assert_eq!(outcome.approved_fact_ids, first.approved_fact_ids);
    assert_eq!(guard.len(), 1);
    assert_eq!(
        engine.list_proposals(None, T0 + 1000).unwrap().len(),
        2,
        "a replay compounds nothing a second time"
    );
    assert_eq!(observation_count(&engine), 0);
}

#[test]
fn apply_ready_gate_blocked_writes_nothing_and_leaves_guard_untouched() {
    let engine = MemoryEngine::open_in_memory().unwrap();
    let blocked = proposal(
        vec![sealed_slice("a")],
        &["f1", "f2", "f3"],
        vec![
            approved("f1"),
            FactApproval::new("f2", FactApprovalState::Pending),
            FactApproval::new("f3", FactApprovalState::Rejected),
        ],
    );
    let mut guard = CompoundingGuard::new();

    let outcome = apply_ready(
        &engine,
        &blocked,
        &["a"],
        "acme",
        EntityKind::Concept,
        &mut guard,
        T0,
    )
    .unwrap();

    assert!(!outcome.applied);
    assert!(!outcome.replay_skipped);
    assert!(outcome.created_proposal_ids.is_empty());
    assert_eq!(outcome.approved_fact_ids, strings(&["f1"]));
    assert_eq!(outcome.withheld_fact_ids, strings(&["f2"]));
    assert_eq!(outcome.rejected_fact_ids, strings(&["f3"]));
    assert!(guard.is_empty(), "a blocked proposal is never offered");
    assert!(engine.list_proposals(None, T0).unwrap().is_empty());
    assert_eq!(observation_count(&engine), 0);
}

#[test]
fn apply_ready_excludes_rejected_facts_but_still_applies_the_rest() {
    let engine = MemoryEngine::open_in_memory().unwrap();
    let ready = proposal(
        vec![sealed_slice("a")],
        &["keep this fact", "drop this fact"],
        vec![
            approved("keep this fact"),
            FactApproval::new("drop this fact", FactApprovalState::Rejected),
        ],
    );
    let mut guard = CompoundingGuard::new();

    let outcome = apply_ready(
        &engine,
        &ready,
        &["a"],
        "acme",
        EntityKind::Concept,
        &mut guard,
        T0,
    )
    .unwrap();

    assert!(outcome.applied);
    assert_eq!(outcome.approved_fact_ids, strings(&["keep this fact"]));
    assert_eq!(outcome.rejected_fact_ids, strings(&["drop this fact"]));
    assert!(outcome.withheld_fact_ids.is_empty());
    assert_eq!(outcome.created_proposal_ids.len(), 1);
    let queued = engine.list_proposals(Some("proposed"), T0).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].content, "keep this fact");
    assert_eq!(observation_count(&engine), 0);
}

#[test]
fn apply_ready_refuses_a_blank_entity_before_gate_or_guard() {
    let engine = MemoryEngine::open_in_memory().unwrap();
    let ready = ready_proposal();
    let mut guard = CompoundingGuard::new();

    let refused = apply_ready(
        &engine,
        &ready,
        &["a"],
        "  ",
        EntityKind::Concept,
        &mut guard,
        T0,
    );
    assert!(refused.is_err());
    assert!(guard.is_empty());
    assert!(engine.list_proposals(None, T0).unwrap().is_empty());
    assert_eq!(observation_count(&engine), 0);
}
