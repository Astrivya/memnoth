use super::*;
use crate::model::EntityKind;
use crate::scheduler::{ConsolidationAutonomy, ConsolidationCadence, ConsolidationScope};
use std::cell::Cell;

const T0: i64 = 1_700_000_000_000;

fn engine() -> MemoryEngine {
    MemoryEngine::open_in_memory().unwrap()
}

fn test_policy(
    scope: ConsolidationScope,
    autonomy: ConsolidationAutonomy,
    kinds: Vec<ConsolidationKind>,
) -> ConsolidationPolicy {
    ConsolidationPolicy::new(
        scope,
        ConsolidationCadence::Manual,
        T0 + 10_000,
        kinds,
        autonomy,
    )
    .unwrap()
}

fn consolidated_at(e: &MemoryEngine, id: i64) -> Option<i64> {
    e.connection()
        .query_row(
            "SELECT consolidated_at FROM entities WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .unwrap()
}

fn scalar_count(e: &MemoryEngine, sql: &str) -> i64 {
    e.connection().query_row(sql, [], |r| r.get(0)).unwrap()
}

/// A duplicate pair (`a`, `b`: same comparison form) plus a lone entity.
fn seed_dup_and_lone(e: &MemoryEngine) -> (i64, i64, i64) {
    let a = e
        .add_entity(EntityKind::Concept, "Postgres", 0.9, T0)
        .unwrap();
    let b = e
        .add_entity(EntityKind::Concept, "postgres", 0.9, T0)
        .unwrap();
    let c = e
        .add_entity(EntityKind::Concept, "Unique Ledger", 0.9, T0)
        .unwrap();
    (a, b, c)
}

fn seed_pair(e: &MemoryEngine) -> (i64, i64) {
    let a = e
        .add_entity(EntityKind::Concept, "Postgres", 0.9, T0)
        .unwrap();
    let b = e
        .add_entity(EntityKind::Concept, "postgres", 0.9, T0)
        .unwrap();
    (a, b)
}

#[test]
fn policy_kind_filter_excludes_other_candidates() {
    let e = engine();
    let (a, b, c) = seed_dup_and_lone(&e);
    // The pair plans as DedupeMerge; the lone entity as
    // ContradictionScan. Allowing only the latter selects it alone.
    let policy = test_policy(
        ConsolidationScope::Personal,
        ConsolidationAutonomy::AutoApplyDeterministic,
        vec![ConsolidationKind::ContradictionScan],
    );
    let calls = Cell::new(0_usize);
    let neither = |_req: &TriageRequest| -> Result<TriageResponse> {
        calls.set(calls.get() + 1);
        Ok(TriageResponse {
            dup_idx: vec![],
            contradicted_idx: vec![],
        })
    };
    let out = run_consolidation_batch_with_policy(
        &e,
        neither,
        50,
        8,
        T0 + 100_000,
        "policy-test",
        Some(&policy),
    )
    .unwrap();
    assert_eq!(out.scanned, 1, "{out:?}");
    assert_eq!(out.refined, 1, "{out:?}");
    assert_eq!(out.merged, 0, "{out:?}");
    assert_eq!(out.proposed, 0, "{out:?}");
    assert!(out.deferred_ids.is_empty(), "{out:?}");
    assert_eq!(calls.get(), 1, "only the selected candidate is triaged");
    assert_eq!(consolidated_at(&e, a), None, "kind-excluded pair unmarked");
    assert_eq!(consolidated_at(&e, b), None, "kind-excluded pair unmarked");
    assert!(
        consolidated_at(&e, c).is_some(),
        "selected candidate marked"
    );
}

#[test]
fn policy_caps_defer_overflow_and_report_ids() {
    let e = engine();
    let ids: Vec<i64> = (0..35)
        .map(|i| {
            e.add_entity(EntityKind::Concept, &format!("lone-{i:02}"), 0.5, T0)
                .unwrap()
        })
        .collect();
    // One endpoint (concept) caps a run at the plan's per-endpoint
    // bound; the overflow is deferred, never silently dropped.
    let policy = test_policy(
        ConsolidationScope::Personal,
        ConsolidationAutonomy::AutoApplyDeterministic,
        ConsolidationKind::ALL.to_vec(),
    );
    let neither = |_req: &TriageRequest| -> Result<TriageResponse> {
        Ok(TriageResponse {
            dup_idx: vec![],
            contradicted_idx: vec![],
        })
    };
    let out = run_consolidation_batch_with_policy(
        &e,
        neither,
        50,
        8,
        T0 + 100_000,
        "policy-test",
        Some(&policy),
    )
    .unwrap();
    assert_eq!(out.scanned, 30, "{out:?}");
    assert_eq!(out.deferred_ids, ids[30..].to_vec(), "{out:?}");
    assert_eq!(consolidated_at(&e, ids[34]), None, "deferred unmarked");
    assert!(consolidated_at(&e, ids[29]).is_some(), "selected marked");
}

#[test]
fn team_scope_auto_request_resolves_propose_only_and_never_applies() {
    let e = engine();
    let (a, b) = seed_pair(&e);
    let policy = test_policy(
        ConsolidationScope::Team,
        ConsolidationAutonomy::AutoApplyDeterministic,
        ConsolidationKind::ALL.to_vec(),
    );
    assert_eq!(
        policy.resolved_autonomy(),
        ConsolidationAutonomy::ProposeOnly
    );
    let calls = Cell::new(0_usize);
    let dup_all = |req: &TriageRequest| -> Result<TriageResponse> {
        calls.set(calls.get() + 1);
        Ok(TriageResponse {
            dup_idx: (0..req.candidates.len()).collect(),
            contradicted_idx: vec![],
        })
    };
    let out = run_consolidation_batch_with_policy(
        &e,
        dup_all,
        50,
        8,
        T0 + 100_000,
        "policy-test",
        Some(&policy),
    )
    .unwrap();
    assert_eq!(calls.get(), 2, "both candidates triaged: {out:?}");
    assert_eq!(out.merged, 0, "{out:?}");
    assert_eq!(out.contradicted, 0, "{out:?}");
    assert_eq!(out.refined, 0, "{out:?}");
    assert_eq!(out.proposed, 2, "one proposal per candidate: {out:?}");
    let proposals = scalar_count(
        &e,
        "SELECT COUNT(*) FROM consolidation_actions WHERE action_type = 'propose_merge'",
    );
    assert_eq!(proposals, 2);
    let live = scalar_count(&e, "SELECT COUNT(*) FROM entities WHERE valid_to IS NULL");
    assert_eq!(live, 2, "nothing merged or closed");
    assert_eq!(scalar_count(&e, "SELECT COUNT(*) FROM episodes"), 0);
    assert_eq!(scalar_count(&e, "SELECT COUNT(*) FROM memory_links"), 0);
    assert_eq!(consolidated_at(&e, a), None, "proposal pending, unmarked");
    assert_eq!(consolidated_at(&e, b), None, "proposal pending, unmarked");
}

#[test]
fn personal_scope_auto_policy_applies_the_merge() {
    let e = engine();
    let (a, b) = seed_pair(&e);
    let policy = test_policy(
        ConsolidationScope::Personal,
        ConsolidationAutonomy::AutoApplyDeterministic,
        ConsolidationKind::ALL.to_vec(),
    );
    let dup_all = |req: &TriageRequest| -> Result<TriageResponse> {
        Ok(TriageResponse {
            dup_idx: (0..req.candidates.len()).collect(),
            contradicted_idx: vec![],
        })
    };
    // Limit 1: the first candidate merges the pair in one pass.
    let out = run_consolidation_batch_with_policy(
        &e,
        dup_all,
        1,
        8,
        T0 + 100_000,
        "policy-test",
        Some(&policy),
    )
    .unwrap();
    assert_eq!(out.scanned, 1, "{out:?}");
    assert_eq!(out.merged, 1, "{out:?}");
    assert_eq!(out.proposed, 0, "{out:?}");
    let b_closed: i64 = e
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM entities WHERE id = ?1 AND valid_to IS NOT NULL",
            params![b],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(b_closed, 1, "loser closed by the applied merge");
    assert!(consolidated_at(&e, a).is_some(), "survivor marked");
}

#[test]
fn absent_policy_is_unchanged_from_the_original_entry() {
    fn seed(e: &MemoryEngine) {
        for name in ["Alpha", "Beta", "Gamma"] {
            e.add_entity(EntityKind::Concept, name, 0.5, T0).unwrap();
        }
    }
    let noop = |_req: &TriageRequest| -> Result<TriageResponse> {
        Ok(TriageResponse {
            dup_idx: vec![],
            contradicted_idx: vec![],
        })
    };
    let e1 = engine();
    seed(&e1);
    let original = run_consolidation_batch(&e1, noop, 50, 8, T0 + 100_000, "absent-test").unwrap();
    let e2 = engine();
    seed(&e2);
    let with_none =
        run_consolidation_batch_with_policy(&e2, noop, 50, 8, T0 + 100_000, "absent-test", None)
            .unwrap();
    assert_eq!(original, with_none);
    assert_eq!(original.refined, 3, "{original:?}");
    assert_eq!(original.merged, 0, "{original:?}");
    assert_eq!(original.created, 0, "{original:?}");
    assert!(original.deferred_ids.is_empty(), "{original:?}");
    assert_eq!(original.proposed, 0, "{original:?}");
    assert_eq!(
        e1.consolidation_watermark().unwrap(),
        T0 + 100_000,
        "watermark advances as before"
    );
    let second = run_consolidation_batch(&e1, noop, 50, 8, T0 + 200_000, "absent-test").unwrap();
    assert_eq!(
        second.refined + second.created,
        0,
        "second run still a no-op: {second:?}"
    );
}

fn outcome(
    scanned: usize,
    merged: usize,
    proposed: usize,
    deferred_ids: Vec<i64>,
) -> ConsolidationOutcome {
    ConsolidationOutcome {
        scanned,
        refined: 0,
        created: 0,
        merged,
        contradicted: 0,
        skipped_stale: 0,
        deferred_ids,
        proposed,
    }
}

#[test]
fn render_outcome_text_omits_zero_proposed_and_empty_deferred() {
    let out = outcome(12, 0, 0, vec![]);
    assert_eq!(render_outcome_text(&out), "scanned: 12\nmerged: 0");
}

#[test]
fn render_outcome_text_includes_populated_proposed_and_deferred_count() {
    let out = outcome(30, 2, 4, vec![31, 32, 33]);
    assert_eq!(
        render_outcome_text(&out),
        "scanned: 30\nmerged: 2\nproposed: 4\ndeferred: 3"
    );
}
