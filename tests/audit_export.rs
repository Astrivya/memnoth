//! Receipts for the local-first audit export surface. A receipt here is the
//! envelope itself: it must bind every event, its own honest count and its
//! anchor, or `verify` must refuse it.

use memnoth::audit_export::{EXPORT_SCHEMA, build, chain_hash, verify};
use serde_json::{Value, json};

fn sample_events() -> Vec<Value> {
    vec![
        json!({"seq": 1, "action": "vault.supersede", "target": "api-key", "ok": true}),
        json!({"seq": 2, "action": "vault.revoke", "target": "buried-lore", "ok": true}),
        json!({"seq": 3, "action": "vault.merge", "target": "notes", "ok": false}),
    ]
}

#[test]
fn export_chains_events_correctly() {
    let events = sample_events();
    let export = build(&events);

    assert_eq!(export["schema"].as_str(), Some(EXPORT_SCHEMA));
    assert_eq!(export["events"], Value::Array(events.clone()));
    let expected = chain_hash(&events);
    assert_eq!(export["chain_hash"].as_str(), Some(expected.as_str()));
    assert!(verify(&export), "a fresh export verifies");

    // The chain covers order as well as content: swapping two unchanged
    // events still produces a different anchor.
    let mut reordered = events.clone();
    reordered.swap(0, 1);
    let other = build(&reordered);
    assert_ne!(other["chain_hash"], export["chain_hash"]);
    assert!(verify(&other));

    // An empty trail is deterministic, not a random or unanchored value.
    assert_eq!(chain_hash(&[]), chain_hash(&[]));
    assert!(verify(&build(&[])));
}

#[test]
fn tampered_event_is_detected() {
    let events = sample_events();
    let export = build(&events);
    assert!(verify(&export));

    let mut tampered = export.clone();
    tampered["events"][1]["target"] = json!("someone-else");
    assert!(
        !verify(&tampered),
        "an edited event breaks the chain anchor"
    );

    // Recomputing the chain over the edited events makes the chain check pass,
    // but cannot forge the signature that anchors the whole body.
    let mut rechained = tampered.clone();
    let edited: Vec<Value> = rechained["events"]
        .as_array()
        .expect("events is an array")
        .clone();
    rechained["chain_hash"] = json!(chain_hash(&edited));
    assert_eq!(
        rechained["chain_hash"].as_str(),
        Some(chain_hash(&edited).as_str())
    );
    assert!(
        !verify(&rechained),
        "re-chaining cannot forge the body anchor"
    );
}

#[test]
fn counts_reconcile() {
    for n in 0..=4 {
        let events: Vec<Value> = (0..n)
            .map(|seq| json!({"seq": seq, "action": "audit.check"}))
            .collect();
        let export = build(&events);
        assert_eq!(export["event_count"].as_u64(), Some(n as u64));
        assert_eq!(
            export["event_count"].as_u64().unwrap() as usize,
            export["events"]
                .as_array()
                .expect("events is an array")
                .len(),
            "declared count must equal the events actually present"
        );
        assert!(verify(&export), "count {n} reconciles");
    }

    let events = sample_events();
    let export = build(&events);
    let mut inflated = export.clone();
    inflated["event_count"] = json!(events.len() + 1);
    assert!(!verify(&inflated), "an inflated count is refused");

    let mut deflated = export.clone();
    deflated["event_count"] = json!(events.len().saturating_sub(1));
    assert!(!verify(&deflated), "a deflated count is refused");
}
