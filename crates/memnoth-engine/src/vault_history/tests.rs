use super::*;
use crate::model::EntityKind;
use crate::now_ms;

const T0: i64 = 1_700_000_000_000;
const DAY: i64 = 86_400_000;

#[test]
fn the_timeline_keeps_superseded_beliefs_with_the_reason_they_closed() {
    let eng = MemoryEngine::open_in_memory().unwrap();
    let old = eng
        .add_entity(EntityKind::Concept, "target-dir", 0.9, T0)
        .unwrap();
    let new = eng
        .supersede_entity(
            old,
            None,
            Some("target-dir-v2"),
            None,
            None,
            "moved out of tree",
            T0 + DAY,
        )
        .unwrap();

    let report = vault_timeline(&eng, 50).unwrap();
    assert_eq!(
        report["count"], 2,
        "both beliefs are still in the vault: {report}"
    );
    assert_eq!(report["active"], 1);
    assert_eq!(report["superseded"], 1);

    let facts = report["facts"].as_array().unwrap();
    let closed = facts
        .iter()
        .find(|fact| fact["id"] == serde_json::json!(old))
        .expect("the replaced belief is in the timeline");
    assert_eq!(closed["valid_to"], serde_json::json!(T0 + DAY));
    assert_eq!(closed["superseded_by"], serde_json::json!(new));
    assert_eq!(closed["reason"], serde_json::json!("moved out of tree"));

    let current = facts
        .iter()
        .find(|fact| fact["id"] == serde_json::json!(new))
        .expect("the successor is in the timeline");
    assert!(current["valid_to"].is_null());
    assert_eq!(current["supersedes"], serde_json::json!(old));
}

#[test]
fn an_empty_vault_has_an_empty_timeline() {
    let eng = MemoryEngine::open_in_memory().unwrap();
    let report = vault_timeline(&eng, 10).unwrap();
    assert_eq!(report["count"], 0);
    assert_eq!(report["active"], 0);
    assert!(report["facts"].as_array().unwrap().is_empty());
}

#[test]
fn history_returns_versions_in_order_with_reasons() {
    let eng = MemoryEngine::open_in_memory().unwrap();
    let e1 = eng
        .add_entity(EntityKind::Concept, "alice", 1.0, T0)
        .unwrap();
    let e2 = eng
        .supersede_entity(
            e1,
            None,
            Some("alice-smith"),
            None,
            None,
            "rename",
            T0 + DAY,
        )
        .unwrap();

    // pre-rename name: the whole lineage resolves — the closed generation
    // by name, the successor through the `superseded_by` link.
    let old = vault_history(&eng, "alice").unwrap();
    let old_rows = old["versions"].as_array().unwrap();
    let old_ids: Vec<i64> = old_rows
        .iter()
        .filter_map(|v| v["entity_id"].as_i64())
        .collect();
    assert!(
        old_ids.contains(&e1) && old_ids.contains(&e2),
        "lineage must be whole from the pre-rename name: {old_ids:?}"
    );
    assert!(
        old_rows
            .iter()
            .any(|v| v["entity_id"] == e2 && v["via"] == "lineage"),
        "successor must be tagged as lineage-reached: {old_rows:?}"
    );
    let reasons: Vec<&str> = old_rows
        .iter()
        .filter_map(|v| v["change_reason"].as_str())
        .collect();
    assert_eq!(reasons, vec!["rename"]);

    // new name: same lineage in the other direction.
    let new = vault_history(&eng, "alice-smith").unwrap();
    let new_rows = new["versions"].as_array().unwrap();
    assert!(
        new_rows
            .iter()
            .any(|v| v["entity_id"] == e1 && v["via"] == "lineage"),
        "predecessor must be reachable from the new name: {new_rows:?}"
    );
    assert!(
        new_rows
            .iter()
            .any(|v| v["entity_id"] == e2 && v["via"] == "name")
    );
}

#[test]
fn a_belief_journaled_once_is_one_version_not_two() {
    // The regression this guards: every snapshot written at creation is a
    // second copy of the version the live row already is. A single `correct`
    // therefore listed the old belief twice and the new one twice, and a
    // reader counting versions over-counted a two-step history as four.
    let eng = MemoryEngine::open_in_memory().unwrap();
    let e1 = eng
        .add_entity(EntityKind::Concept, "api-port", 0.9, T0)
        .unwrap();
    let e2 = eng
        .supersede_entity(
            e1,
            None,
            None,
            Some("the API listens on 9090"),
            Some(0.95),
            "confirmed in prod config",
            T0 + DAY,
        )
        .unwrap();

    let h = vault_history(&eng, "api-port").unwrap();
    let rows = h["versions"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "one correction is two versions: {rows:?}");
    assert_eq!(h["count"], 2);
    assert_eq!(rows[0]["entity_id"], serde_json::json!(e1));
    assert_eq!(rows[1]["entity_id"], serde_json::json!(e2));
    assert_eq!(
        rows[0]["change_reason"],
        serde_json::json!("confirmed in prod config")
    );
    // The folded version still carries the snapshot the journal kept — the
    // fold merges the copies, it does not throw one away.
    assert_eq!(rows[0]["snapshot"]["name"], serde_json::json!("api-port"));
    assert!(rows[1]["change_reason"].is_null());
}

#[test]
fn lineage_survives_chained_supersedes() {
    let eng = MemoryEngine::open_in_memory().unwrap();
    let e1 = eng.add_entity(EntityKind::Concept, "acq", 1.0, T0).unwrap();
    let e2 = eng
        .supersede_entity(
            e1,
            None,
            Some("acq-inc"),
            None,
            None,
            "incorporated",
            T0 + DAY,
        )
        .unwrap();
    let e3 = eng
        .supersede_entity(
            e2,
            None,
            Some("acq-global"),
            None,
            None,
            "rebrand",
            T0 + 2 * DAY,
        )
        .unwrap();

    // Original name sees all three generations, one version each: the live
    // row and the journal entry for a closed generation describe the same
    // belief, so they fold into one version (the journal contributes the
    // reason). Three generations must read as three versions, not six.
    let h = vault_history(&eng, "acq").unwrap();
    let rows = h["versions"].as_array().unwrap();
    let mut ids: Vec<i64> = rows
        .iter()
        .filter_map(|v| v["entity_id"].as_i64())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids, vec![e1, e2, e3], "lineage must be whole: {ids:?}");
    assert_eq!(rows.len(), 3, "one version per generation: {rows:?}");
    assert_eq!(h["count"], 3, "the reported count matches: {h}");

    // Oldest first, each closed generation carrying the reason it closed
    // and the open one carrying none.
    let order: Vec<i64> = rows
        .iter()
        .filter_map(|v| v["entity_id"].as_i64())
        .collect();
    assert_eq!(order, vec![e1, e2, e3], "ordered by valid_from: {rows:?}");
    let reasons: Vec<Option<&str>> = rows.iter().map(|v| v["change_reason"].as_str()).collect();
    assert_eq!(reasons, vec![Some("incorporated"), Some("rebrand"), None]);
    // Every version keeps the name it was believed under, whether that came
    // from the live row or the folded-in journal snapshot.
    let names: Vec<&str> = rows.iter().filter_map(|v| v["name"].as_str()).collect();
    assert_eq!(names, vec!["acq", "acq-inc", "acq-global"]);

    // Recall by the original name returns the CURRENT (third-generation)
    // belief — a pre-rename name must not strand the caller on a closed
    // generation or miss the belief entirely.
    let bundle = recall_with_contradictions(&eng, &["acq"], now_ms()).unwrap();
    let beliefs = bundle["beliefs"].as_array().unwrap();
    assert_eq!(beliefs.len(), 1);
    assert_eq!(beliefs[0]["entity_id"], e3);
    assert_eq!(beliefs[0]["name"], "acq-global");
}

#[test]
fn contradictions_report_reasoned_changes_and_revoked_edges() {
    let eng = MemoryEngine::open_in_memory().unwrap();
    let a = eng
        .add_entity(EntityKind::Concept, "acme", 1.0, T0)
        .unwrap();
    let b = eng
        .add_entity(EntityKind::Concept, "beta", 1.0, T0)
        .unwrap();
    let r = eng.add_relation(a, b, "partners-with", 1.0, T0).unwrap();
    eng.revoke_relation(r, "deal fell through", T0 + DAY)
        .unwrap();
    eng.supersede_entity(a, None, Some("acme-corp"), None, None, "rebrand", T0 + DAY)
        .unwrap();

    // queried by the name the journaled generation carried, which is
    // where its change reasons live (see the module-level note).
    let c = vault_contradictions(&eng, "acme").unwrap();
    assert_eq!(c["count"], 2);
    let reasons: Vec<&str> = c["contradictions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x["reason"].as_str())
        .collect();
    assert!(reasons.contains(&"rebrand"));
    let kinds: Vec<&str> = c["contradictions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"partners-with"));
    // The open side of the disagreement is returned too: the reason alone
    // cannot tell a reviewer what replaced the closed belief.
    assert_eq!(c["current_belief"]["name"], "acme-corp");
}

#[test]
fn a_current_belief_names_the_person_who_recorded_it() {
    let eng = MemoryEngine::open_in_memory().unwrap();
    let a = eng
        .add_entity(EntityKind::Concept, "acme", 1.0, T0)
        .unwrap();
    let b = eng
        .add_entity(EntityKind::Concept, "beta", 1.0, T0)
        .unwrap();
    let r = eng.add_relation(a, b, "partners-with", 1.0, T0).unwrap();
    eng.revoke_relation(r, "deal fell through", T0 + DAY)
        .unwrap();
    eng.ingest_observation_attributed(
        a,
        "deploys on fridays",
        "gotcha",
        0.9,
        T0,
        r#"{"user":"asha","agent":"cli"}"#,
        Some(T0),
    )
    .unwrap();

    let c = vault_contradictions(&eng, "acme").unwrap();
    assert_eq!(c["current_belief"]["name"], "acme");
    assert_eq!(
        c["current_belief"]["facts"][0]["content"],
        "deploys on fridays"
    );
    assert_eq!(
        c["current_belief"]["facts"][0]["provenance"]["user"], "asha",
        "a shared vault must say who learned the fact: {c}"
    );
}

#[test]
fn recall_surfaces_the_reason_a_belief_changed() {
    let eng = MemoryEngine::open_in_memory().unwrap();
    let a = eng
        .add_entity(EntityKind::Concept, "acme", 1.0, T0)
        .unwrap();
    let b = eng
        .add_entity(EntityKind::Concept, "beta", 1.0, T0)
        .unwrap();
    let r = eng.add_relation(a, b, "partners-with", 1.0, T0).unwrap();
    eng.revoke_relation(r, "deal fell through", T0 + DAY)
        .unwrap();
    eng.supersede_entity(a, None, Some("acme-corp"), None, None, "rebrand", T0 + DAY)
        .unwrap();

    let bundle = recall_with_contradictions(&eng, &["acme-corp", "acme"], now_ms()).unwrap();
    let warnings: Vec<&str> = bundle["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|w| w.as_str())
        .collect();
    // The correction travels with the belief, in the same response.
    assert!(
        warnings.iter().any(|w| w.contains("rebrand")),
        "the rename reason must reach the caller: {warnings:?}"
    );
    assert!(
        warnings.iter().any(|w| w.contains("partners-with")),
        "the revoked relation must reach the caller: {warnings:?}"
    );
    assert!(
        bundle["count"].as_u64().unwrap() >= 1,
        "a current belief was found"
    );
}

#[test]
fn recall_of_a_clean_entity_raises_no_warnings() {
    let eng = MemoryEngine::open_in_memory().unwrap();
    eng.add_entity(EntityKind::Concept, "calm", 1.0, T0)
        .unwrap();
    let bundle = recall_with_contradictions(&eng, &["calm"], now_ms()).unwrap();
    assert_eq!(bundle["count"], 1);
    assert_eq!(bundle["warnings"].as_array().unwrap().len(), 0);
}

#[test]
fn a_fact_without_provenance_names_what_is_unknown() {
    let anonymous = provenance_of(Some("{}"), Some(T0));
    assert_eq!(anonymous["author"], serde_json::Value::Null);
    assert_eq!(anonymous["source"], serde_json::Value::Null);
    assert_eq!(anonymous["date"], serde_json::json!(T0));
    assert_eq!(anonymous["recorded"], serde_json::json!(true));
    assert_eq!(
        anonymous["unknown"],
        serde_json::json!(["author", "source"]),
        "a field nobody recorded is named, not filled in: {anonymous}"
    );

    let absent = provenance_of(None, None);
    assert_eq!(absent["recorded"], serde_json::json!(false));
    assert_eq!(
        absent["unknown"],
        serde_json::json!(["author", "source", "date"])
    );
    assert!(
        absent["note"]
            .as_str()
            .is_some_and(|note| note.contains("without provenance")),
        "a row with no provenance at all says why the fields are empty: {absent}"
    );
}

#[test]
fn a_placeholder_is_absence_not_a_name() {
    // A stored "unknown" (or an empty string) is not somebody's name. It is
    // what a writer puts down when it has nothing, so reading it back as an
    // author would invent an attribution.
    let p = provenance_of(
        Some(r#"{"user":"unknown","agent":" mcp ","source":""}"#),
        None,
    );
    assert_eq!(p["author"], serde_json::Value::Null);
    assert_eq!(p["source"], serde_json::Value::Null);
    assert_eq!(p["agent"], serde_json::json!("mcp"));
    assert_eq!(
        p["unknown"],
        serde_json::json!(["author", "source", "date"])
    );
}

#[test]
fn history_chain_carries_the_source_date_and_author_of_each_fact() {
    let eng = MemoryEngine::open_in_memory().unwrap();
    let a = eng.add_entity(EntityKind::Concept, "svc", 0.9, T0).unwrap();
    eng.ingest_observation_attributed(
        a,
        "listens on 8080",
        "fact",
        0.9,
        T0,
        r#"{"user":"asha","agent":"cli"}"#,
        Some(T0),
    )
    .unwrap();
    eng.ingest_observation_attributed(a, "restarts nightly", "gotcha", 0.8, T0, "{}", None)
        .unwrap();

    let h = vault_history(&eng, "svc").unwrap();
    let versions = h["versions"].as_array().unwrap();
    let chain = versions.last().unwrap()["chain"].as_array().unwrap();
    assert_eq!(chain.len(), 2, "both facts belong to the open version");

    let attributed = chain
        .iter()
        .find(|fact| fact["fact"] == "listens on 8080")
        .expect("the attributed fact is in the chain");
    assert_eq!(attributed["author"], "asha");
    assert_eq!(attributed["agent"], "cli");
    assert_eq!(attributed["date"], serde_json::json!(T0));
    assert_eq!(
        attributed["unknown"],
        serde_json::json!(["source"]),
        "the content is what the fact says, not where it came from: {attributed}"
    );

    let anonymous = chain
        .iter()
        .find(|fact| fact["fact"] == "restarts nightly")
        .expect("the unattributed fact is in the chain");
    assert_eq!(anonymous["author"], serde_json::Value::Null);
    assert_eq!(anonymous["date"], serde_json::Value::Null);
    assert_eq!(
        anonymous["unknown"],
        serde_json::json!(["author", "source", "date"])
    );

    // The count says how much of the history cannot be attributed, which is
    // the number a reviewer has to know before trusting the rest.
    assert_eq!(h["unattributed_facts"], serde_json::json!(1));
}

#[test]
fn a_closed_version_keeps_the_facts_it_believed() {
    let eng = MemoryEngine::open_in_memory().unwrap();
    let a = eng
        .add_entity(EntityKind::Concept, "api-port", 0.9, T0)
        .unwrap();
    eng.ingest_observation_attributed(
        a,
        "the API listens on 8080",
        "fact",
        0.9,
        T0,
        r#"{"user":"asha","agent":"cli"}"#,
        Some(T0),
    )
    .unwrap();
    let b = eng
        .supersede_entity(
            a,
            None,
            Some("api-port-v2"),
            Some("the API listens on 9090"),
            Some(0.95),
            "moved",
            T0 + DAY,
        )
        .unwrap();
    eng.ingest_observation_attributed(
        b,
        "the API listens on 9090",
        "fact",
        0.95,
        T0 + DAY,
        r#"{"user":"ravi","agent":"cli"}"#,
        Some(T0 + DAY),
    )
    .unwrap();

    let h = vault_history(&eng, "api-port").unwrap();
    let versions = h["versions"].as_array().unwrap();
    let closed = versions
        .iter()
        .find(|version| version["entity_id"] == serde_json::json!(a))
        .expect("the closed generation is in the history");
    let chain = closed["chain"].as_array().unwrap();
    assert_eq!(chain.len(), 1);
    assert_eq!(chain[0]["fact"], "the API listens on 8080");
    assert_eq!(chain[0]["author"], "asha");
    assert!(
        closed["valid_to"].as_i64().is_some(),
        "the version the chain belongs to is closed: {closed}"
    );
}

#[test]
fn unknown_name_yields_empty_results() {
    let eng = MemoryEngine::open_in_memory().unwrap();
    let h = vault_history(&eng, "nobody").unwrap();
    assert_eq!(h["count"], 0);
    let c = vault_contradictions(&eng, "nobody").unwrap();
    assert_eq!(c["count"], 0);
}

#[test]
fn vault_wide_audit_finds_revocations_across_entities_with_reasons() {
    let eng = MemoryEngine::open_in_memory().unwrap();
    let a = eng
        .add_entity(EntityKind::Concept, "acme-corp", 1.0, T0)
        .unwrap();
    let b = eng
        .add_entity(EntityKind::Concept, "globex", 1.0, T0)
        .unwrap();
    let c = eng
        .add_entity(EntityKind::Concept, "initech", 1.0, T0)
        .unwrap();
    let r1 = eng.add_relation(a, b, "partners-with", 1.0, T0).unwrap();
    let r2 = eng.add_relation(b, c, "supplies-to", 1.0, T0).unwrap();
    eng.revoke_relation(r1, "deal fell through", T0 + DAY)
        .unwrap();
    eng.revoke_relation(r2, "contract not renewed", T0 + 2 * DAY)
        .unwrap();

    let audit = vault_contradictions_all(&eng).unwrap();
    let rows = audit["contradictions"].as_array().unwrap();
    assert_eq!(
        rows.len(),
        2,
        "both revoked relations must appear: {rows:?}"
    );
    assert_eq!(audit["count"], 2);
    // newest revocation first
    assert_eq!(
        rows[0]["reason"].as_str().unwrap(),
        "revoked: contract not renewed"
    );
    assert_eq!(
        rows[1]["reason"].as_str().unwrap(),
        "revoked: deal fell through"
    );
    // names resolved through the join, not raw ids
    assert_eq!(rows[1]["source"].as_str().unwrap(), "acme-corp");
    assert_eq!(rows[1]["target"].as_str().unwrap(), "globex");
    assert_eq!(rows[1]["valid_from"].as_i64().unwrap(), T0);
    assert_eq!(rows[1]["valid_to"], serde_json::Value::Null);
}

#[test]
fn recall_expiry_uses_the_callers_clock_not_the_sqlite_clock() {
    let eng = MemoryEngine::open_in_memory().unwrap();
    eng.add_entity(EntityKind::Concept, "staged", 0.9, T0)
        .unwrap();
    let expires = T0 + 10 * DAY;
    eng.connection()
        .execute(
            "UPDATE entities SET invalid_at = ?1 WHERE name = 'staged'",
            params![expires],
        )
        .unwrap();

    let before = recall_with_contradictions(&eng, &["staged"], expires - 1).unwrap();
    assert_eq!(
        before["beliefs"].as_array().unwrap().len(),
        1,
        "a staged expiry is still current before its instant: {before}"
    );

    let after = recall_with_contradictions(&eng, &["staged"], expires).unwrap();
    assert_eq!(
        after["beliefs"].as_array().unwrap().len(),
        0,
        "the half-open boundary excludes an expired belief: {after}"
    );
}

#[test]
fn render_vault_history_matches_mixed_fixture_exactly() {
    let events = vec!["42".to_string(), "alpha".to_string(), "b-7".to_string()];
    assert_eq!(
        render_vault_history(&events),
        "event 42\nevent alpha\nevent b-7"
    );
}

#[test]
fn render_vault_history_matches_empty_fixture_exactly() {
    let events: &[String] = &[];
    assert_eq!(render_vault_history(events), "no history");
}
