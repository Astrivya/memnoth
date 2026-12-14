//! Focused receipt tests for the offboarding time capsule (F45).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `offboarding_capsule` is exported from the library,
//! this file can switch to `use memnoth::offboarding_capsule::…` without
//! changing a test body. Every test reads the receipt returned by `run`,
//! because the receipt is the contract a caller actually sees.

#[path = "../src/offboarding_capsule.rs"]
mod offboarding_capsule;

use offboarding_capsule::{SCHEMA, revive, run, seal};
use serde_json::json;

/// The sealed count, the counts object and the revived items all reconcile.
#[test]
fn sealed_counts_reconcile() {
    let items = vec![
        "note-alpha".to_string(),
        "note-beta".to_string(),
        "note-gamma".to_string(),
    ];
    let capsule = seal("alice", &items);
    assert_eq!(capsule["schema"], json!(SCHEMA));
    assert_eq!(capsule["op"], json!("seal"));
    assert_eq!(capsule["sealed"], json!(true));
    assert_eq!(capsule["count"], json!(3));
    assert_eq!(capsule["counts"]["items"], json!(3));
    assert_eq!(capsule["counts"]["sealed"], json!(3));
    assert_eq!(capsule["reviver"], json!("alice"));

    let receipt = run(&json!({ "op": "seal", "owner": "alice", "items": items.clone() }))
        .expect("sealing must produce a receipt");
    assert_eq!(receipt, capsule, "run(seal) must match seal() exactly");

    let revived = revive(&capsule, "alice");
    assert_eq!(revived["revived"], json!(true));
    assert_eq!(revived["count"], json!(3));
    assert_eq!(revived["recovered_count"], json!(3));
    assert_eq!(revived["counts"]["sealed"], json!(3));
    assert_eq!(revived["counts"]["recovered"], json!(3));
    assert_eq!(revived["items"], json!(items));
}

/// A canary item string appears nowhere in the sealed capsule, text included.
#[test]
fn canary_item_is_not_leaked_in_text() {
    let canary = "CANARY_SECRET_ITEM_9z";
    let capsule = seal("alice", &["ordinary-note".to_string(), canary.to_string()]);
    let serialized = capsule.to_string();
    assert!(
        !serialized.contains(canary),
        "canary item leaked into sealed capsule: {serialized}"
    );
    let text = capsule["text"].as_str().expect("sealed text is a string");
    assert!(
        !text.contains(canary),
        "canary item leaked into text: {text}"
    );
    assert!(
        !text.contains("ordinary-note"),
        "no item contents belong in text: {text}"
    );
    assert!(text.contains("2 item(s)"), "text states the count: {text}");
}

/// Only the named reviver recovers the items; anyone else is refused.
#[test]
fn revive_requires_the_named_reviver() {
    let items = vec![
        "note-alpha".to_string(),
        "CANARY_SECRET_ITEM_9z".to_string(),
    ];
    let capsule = seal("alice", &items);

    let refused = revive(&capsule, "bob");
    assert_eq!(refused["schema"], json!(SCHEMA));
    assert_eq!(refused["op"], json!("revive"));
    assert_eq!(refused["named_reviver"], json!("alice"));
    assert_eq!(refused["revived"], json!(false));
    assert_eq!(refused["recovered_count"], json!(0));
    assert_eq!(refused["items"], json!([]));
    assert!(
        refused["reason"]
            .as_str()
            .is_some_and(|text| text.contains("only the named reviver")),
        "refusal must name the gate: {refused}"
    );
    assert!(
        !refused.to_string().contains("CANARY_SECRET_ITEM_9z"),
        "a refused revival must not leak items: {refused}"
    );

    let receipt = run(&json!({ "op": "revive", "capsule": capsule, "reviver": "bob" }))
        .expect("a refused revival still produces a receipt");
    assert_eq!(receipt["revived"], json!(false));
    assert_eq!(receipt["items"], json!([]));

    let named = run(&json!({ "op": "revive", "capsule": capsule, "reviver": "alice" }))
        .expect("the named reviver must produce a receipt");
    assert_eq!(named["revived"], json!(true));
    assert_eq!(named["items"], json!(items));
}
