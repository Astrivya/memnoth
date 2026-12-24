//! F46 — receipt tests for the wired glossary verb.
//!
//! Each test drives `glossary_verb::run_with` against a real in-memory vault
//! seeded with attributed observations. The document it returns is the receipt:
//! provenance is read from what the vault actually recorded, precision is counted
//! from the facts that were scanned, and a stale verdict is demoted in
//! presentation without mutating the term the core derived.
//!
//! No wall clock and no sleeps: every instant is injected, so queue age and
//! demotion are reproducible.

use std::collections::HashMap;

use memnoth::glossary_verb::{self, GlossaryAction, GlossaryArgs};
use memnoth_engine::{EntityKind, MemoryEngine};
use serde_json::{Value, json};

/// A realistic millisecond instant (2027-01-15). `normalize_instant` passes
/// millisecond-scale values through unchanged.
const T0_MS: i64 = 1_800_000_000_000;
const DAY_MS: i64 = 86_400_000;

fn vault() -> MemoryEngine {
    MemoryEngine::open_in_memory().expect("in-memory vault")
}

/// Seed one entity carrying one defining observation with recorded provenance.
fn seed_fact(
    engine: &MemoryEngine,
    name: &str,
    definition: &str,
    kind: &str,
    provenance: &str,
    recorded_at: Option<i64>,
) {
    let valid_from = T0_MS - 10 * DAY_MS;
    let entity = engine
        .add_entity(EntityKind::Concept, name, 1.0, valid_from)
        .expect("entity");
    engine
        .add_observation_full(
            entity,
            definition,
            kind,
            1.0,
            valid_from,
            None,
            recorded_at,
            provenance,
        )
        .expect("defining observation");
}

fn sync_at(at_ms: i64) -> GlossaryArgs {
    GlossaryArgs {
        at_ms: Some(at_ms),
        ..GlossaryArgs::default()
    }
}

fn terms(receipt: &Value) -> &Vec<Value> {
    receipt["terms"].as_array().expect("terms is an array")
}

#[test]
fn term_is_extracted_with_the_provenance_the_vault_recorded() {
    let engine = vault();
    let recorded_at = T0_MS - DAY_MS;
    seed_fact(
        &engine,
        "Atlas",
        "The settlement ledger.",
        "decision",
        r#"{"user":"asha","agent":"cli","file":"docs/atlas.md","line":"3"}"#,
        Some(recorded_at),
    );

    let receipt = glossary_verb::run_with(&engine, &sync_at(T0_MS)).expect("sync receipt");

    assert_eq!(receipt["schema"], json!(glossary_verb::SCHEMA));
    assert_eq!(receipt["action"], "sync");
    assert_eq!(receipt["facts_scanned"], 1);
    assert_eq!(terms(&receipt).len(), 1, "one definition, one term");
    let term = &terms(&receipt)[0];
    assert_eq!(term["term"], "Atlas");
    assert_eq!(term["definition"], "The settlement ledger.");
    assert_eq!(term["scope"], "org:internal");
    assert_eq!(term["tier"], "A", "a recorded decision is defining text");
    assert_eq!(term["precision"], "measured");
    assert_eq!(term["provenance"]["author"], "asha", "the recorder is kept");
    assert_eq!(term["provenance"]["agent"], "cli");
    assert_eq!(term["provenance"]["source"], "docs/atlas.md");
    assert_eq!(term["provenance"]["line"], 3);
    assert_eq!(term["provenance"]["evidence_ref"], "docs/atlas.md:3");
    assert_eq!(term["provenance"]["recorded_at_ms"], recorded_at);
    assert_eq!(
        term["queue_age_days"], 1,
        "age is measured from recorded_at"
    );
    assert_eq!(term["queued"], true, "a tier-A draft is queue eligible");
}

#[test]
fn precision_is_reported_from_recorded_provenance_not_guessed() {
    let engine = vault();
    seed_fact(
        &engine,
        "Atlas",
        "The settlement ledger.",
        "decision",
        r#"{"user":"asha","agent":"cli","file":"docs/atlas.md","line":"3"}"#,
        Some(T0_MS - DAY_MS),
    );
    seed_fact(
        &engine,
        "Harbor",
        "The log shipper.",
        "fact",
        r#"{"user":"m.rhea"}"#,
        Some(T0_MS - DAY_MS),
    );
    seed_fact(&engine, "Zebra", "The old reporting job.", "fact", "", None);

    let receipt = glossary_verb::run_with(&engine, &sync_at(T0_MS)).expect("sync receipt");

    assert_eq!(receipt["facts_scanned"], 3);
    let precision = &receipt["precision"];
    assert_eq!(precision["basis"], "recorded observation provenance");
    assert_eq!(
        precision["measured"], 1,
        "author and location were recorded"
    );
    assert_eq!(precision["lexical"], 1, "author only, no citable location");
    assert_eq!(precision["unmeasured"], 1, "no provenance was recorded");
    assert_eq!(
        precision["label"], "mixed",
        "a mixed board is not all measured"
    );

    let by_term: HashMap<&str, &Value> = terms(&receipt)
        .iter()
        .map(|row| (row["term"].as_str().expect("term text"), row))
        .collect();
    assert_eq!(by_term["Atlas"]["precision"], "measured");
    assert_eq!(by_term["Harbor"]["precision"], "lexical");
    assert_eq!(by_term["Zebra"]["precision"], "unmeasured");
    assert_eq!(
        by_term["Zebra"]["provenance"]["author"],
        Value::Null,
        "an unrecorded author stays null"
    );
    let unknown = by_term["Zebra"]["provenance"]["unknown"]
        .as_array()
        .expect("unknown is an array");
    assert!(unknown.contains(&json!("author")));
    assert!(unknown.contains(&json!("source")));
    assert!(unknown.contains(&json!("date")));
}

#[test]
fn stale_verdict_is_demoted_in_presentation_without_mutating_the_term() {
    let engine = vault();
    seed_fact(
        &engine,
        "Atlas",
        "The settlement ledger.",
        "decision",
        r#"{"user":"asha","agent":"cli","file":"docs/atlas.md","line":"3"}"#,
        Some(T0_MS - 10 * DAY_MS),
    );

    // The owner attests at t0. The author is read from the vault, so a
    // self-verification would be refused by the pure core rather than by a
    // second hand-written rule here.
    let accepted_at = T0_MS - 9 * DAY_MS;
    let accept = GlossaryArgs {
        at_ms: Some(accepted_at),
        action: GlossaryAction::Accept {
            term: "atlas".to_string(),
            scope: "org:internal".to_string(),
            verifier: "payments-core".to_string(),
        },
        ..GlossaryArgs::default()
    };
    let accepted = glossary_verb::run_with(&engine, &accept).expect("accept receipt");
    assert_eq!(accepted["decision"]["outcome"], "accepted");
    assert_eq!(accepted["decision"]["by"], "payments-core");
    assert_eq!(accepted["terms"][0]["state"], "verified");
    assert_eq!(accepted["terms"][0]["verdict_outcome"], "accepted");

    let fresh = glossary_verb::run_with(&engine, &sync_at(accepted_at)).expect("fresh sync");
    assert_eq!(terms(&fresh)[0]["state"], "verified");
    assert_eq!(terms(&fresh)[0]["presented_state"], "verified");
    assert_eq!(terms(&fresh)[0]["demoted"], false);

    // 120 days later with a 90-day review window: the verdict is past its
    // expiry. Presentation drops it to a draft; the stored state does not move.
    let stale =
        glossary_verb::run_with(&engine, &sync_at(accepted_at + 120 * DAY_MS)).expect("stale sync");
    let term = &terms(&stale)[0];
    assert_eq!(term["state"], "verified", "expiry never mutates the term");
    assert_eq!(term["presented_state"], "draft");
    assert_eq!(term["demoted"], true);
    assert_eq!(term["demoted_from"], "verified");
    assert_eq!(term["stale"], true);
    assert_eq!(term["queued"], false, "a demoted term is not on the board");
    assert!(
        term["queue_age_days"]
            .as_i64()
            .is_some_and(|age| age >= 120),
        "queue age must be reported, not hidden: {term}"
    );
    assert_eq!(stale["stale_demotions"], 1);
    assert_eq!(
        term["provenance"]["author"], "asha",
        "demotion does not rewrite who vouched for the definition"
    );
}
