//! Wiring-free harness for `store/belief_events.rs`.
//!
//! The engine module is intentionally not declared in `store.rs` yet: the
//! parent task owns that pending edit. Rust does not compile a stray `.rs`
//! file, so this test includes the source with `#[path]` and supplies the one
//! crate-internal name it uses (`audit::seal_hash` / `redact` / `redact_value`)
//! as a shim that re-exports the real `memnoth-engine` functions. That makes the
//! module's own `#[cfg(test)]` tests run, and adds one check that its seal is
//! byte-for-byte the engine's seal rather than a look-alike.
//!
//! Once `mod belief_events;` is added to `store.rs`, this file can be deleted;
//! the same tests will run inside `memnoth-engine`.

mod audit {
    pub use memnoth_engine::audit::{redact, redact_value, seal_hash};
}

#[path = "../../crates/memnoth-engine/src/store/belief_events.rs"]
mod belief_events;

#[test]
fn the_ledger_seals_with_the_engine_hash_and_verifies() {
    use belief_events::{
        BeliefEventColumn, BeliefEventInput, append_belief_event, belief_events_where, chain_head,
        verify_belief_chain,
    };
    use serde_json::json;

    let conn = rusqlite::Connection::open_in_memory().expect("in-memory connection");
    conn.execute_batch(belief_events::BELIEF_EVENTS_SCHEMA_SQL)
        .expect("ledger schema");

    let tx = conn.unchecked_transaction().expect("transaction");
    let event = append_belief_event(
        &tx,
        &BeliefEventInput::new(
            "belief.approved",
            "agent-1",
            "acme",
            "applied",
            1_760_000_000_000,
            json!({"observation_created": 11}),
        )
        .entity_id(7)
        .observation_id(11)
        .proposal_id(3)
        .approved_by("priya")
        .approved_at(1_760_000_000_000)
        .reason("teammate report"),
    )
    .expect("append");
    // The event must not be visible before the caller commits: that is the
    // whole point of taking a `&Transaction`.
    assert_eq!(chain_head(&tx).unwrap().seq, 1);
    tx.commit().expect("commit");

    assert_eq!(
        event.hash,
        memnoth_engine::audit::seal_hash(
            event.seq,
            event.at,
            &event.action,
            &event.target,
            &event.outcome,
            &event.detail_json,
            &event.prev,
        )
    );
    assert!(event.hash_matches());
    assert!(event.fields_agree());

    let verdict = verify_belief_chain(&conn).expect("verify");
    assert!(verdict.ok, "{verdict:?}");
    assert_eq!(verdict.events, 1);

    let rows = belief_events_where(&conn, BeliefEventColumn::Observation, 11, 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].hash, event.hash);

    // Every indexed filter variant must be reachable through the public API.
    for column in [
        BeliefEventColumn::Entity,
        BeliefEventColumn::Observation,
        BeliefEventColumn::Proposal,
    ] {
        let _ = belief_events_where(&conn, column, 1, 10).unwrap();
    }
}

/// The ledger is only worth having if real vault writes append to it. Witness
/// the whole chain from `MemoryEngine`, not from hand-built events: supersede →
/// revoke → approve must advance one hash chain, keep every binding intact, and
/// verify end to end.
#[test]
fn real_supersede_revoke_and_approve_advance_one_verifiable_chain() {
    use memnoth_engine::{EntityKind, MemoryEngine, all_belief_events, verify_belief_chain};

    const T0: i64 = 1_760_000_000_000;
    const DAY: i64 = 86_400_000;
    let eng = MemoryEngine::open_in_memory().expect("engine");

    let old = eng
        .add_entity(EntityKind::Concept, "acme", 0.9, T0)
        .expect("add");
    let new = eng
        .supersede_entity(old, None, Some("acme-corp"), None, None, "rename", T0 + DAY)
        .expect("supersede");
    eng.revoke_entity(new, "wrong name", T0 + 2 * DAY)
        .expect("revoke");
    let (proposal, _) = eng
        .propose_belief(
            "beta",
            EntityKind::Concept,
            "bites",
            "fact",
            0.8,
            r#"{"user":"dev"}"#,
            T0,
        )
        .expect("propose");
    eng.accept_proposal(proposal, "priya", T0 + 3 * DAY)
        .expect("approve");

    let events = all_belief_events(eng.connection(), 0).expect("read events");
    assert_eq!(events.len(), 3, "one event per decision: {events:?}");
    // `all_belief_events` is newest-first; the chain itself is 1,2,3.
    assert_eq!(
        events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![3, 2, 1]
    );
    for event in &events {
        assert!(event.hash_matches(), "hash of {event:?}");
        assert!(event.fields_agree(), "sealed bindings of {event:?}");
    }

    let supersede = events
        .iter()
        .find(|e| e.action == "belief.superseded")
        .expect("supersede event");
    assert_eq!(supersede.supersedes_id, Some(old));
    assert_eq!(supersede.successor_id, Some(new));
    assert_eq!(supersede.reason.as_deref(), Some("rename"));

    let revoke = events
        .iter()
        .find(|e| e.action == "belief.revoked")
        .expect("revoke event");
    assert_eq!(revoke.entity_id, Some(new));
    assert_eq!(revoke.reason.as_deref(), Some("wrong name"));

    let approved = events
        .iter()
        .find(|e| e.action == "belief.approved")
        .expect("approve event");
    assert_eq!(approved.proposal_id, Some(proposal));
    assert_eq!(approved.approved_by.as_deref(), Some("priya"));
    assert!(approved.fields_agree());

    let verdict = verify_belief_chain(eng.connection()).expect("verify");
    assert!(verdict.ok, "{verdict:?}");
    assert_eq!(verdict.events, 3);
    assert_eq!(verdict.first_bad_seq, None);
}
