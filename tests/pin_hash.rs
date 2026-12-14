//! Receipt tests for the sync-schema pin hash core (MC-53).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `pin_hash` is exported from the library, this file
//! can switch to `use memnoth::pin_hash::…` without changing a test body.
//! Every test reads the receipt returned by `run` or `check`, because the
//! receipt is the contract a publisher blocks on.

#[path = "../src/pin_hash.rs"]
mod pin_hash;

use pin_hash::{SCHEMA, check, pin_hash, run};
use serde_json::{Value, json};

const NAME: &str = "notes.append";
const SCHEMA_TEXT: &str = r#"{"type":"object","properties":{"text":{"type":"string"}}}"#;

fn annotations() -> Vec<(String, bool)> {
    vec![
        ("destructiveHint".to_string(), false),
        ("readOnlyHint".to_string(), true),
    ]
}

/// Annotation order is presentation, not definition: reordering the same
/// annotations pins identically and the gate receipt is `Ok`.
#[test]
fn stable_under_annotation_reorder() {
    let pinned = pin_hash(NAME, SCHEMA_TEXT, &annotations());
    let mut reordered = annotations();
    reordered.reverse();

    assert_eq!(pin_hash(NAME, SCHEMA_TEXT, &reordered), pinned);
    assert_eq!(check(&pinned, &pinned)["status"], json!("Ok"));

    let receipt = run(&json!({
        "name": NAME,
        "schema": SCHEMA_TEXT,
        "annotations": { "readOnlyHint": true, "destructiveHint": false },
        "pinned": pinned,
    }))
    .expect("reordered annotations must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("Ok"));
    assert_eq!(receipt["ok"], json!(true));
    assert_eq!(receipt["drift"], json!(false));
    assert_eq!(receipt["blocked"], json!(false));
    assert_eq!(receipt["pinned_hash"], json!(pinned));
    assert_eq!(receipt["current_hash"], json!(pinned));
    assert_eq!(receipt["pin_hash"], json!(pinned));
}

/// A flipped annotation is a different definition: the pin drifts and the
/// receipt names both hashes with the publish block raised.
#[test]
fn changed_annotation_drifts() {
    let pinned = pin_hash(NAME, SCHEMA_TEXT, &annotations());
    let changed: Vec<(String, bool)> = vec![
        ("destructiveHint".to_string(), true),
        ("readOnlyHint".to_string(), true),
    ];
    let current = pin_hash(NAME, SCHEMA_TEXT, &changed);
    assert_ne!(current, pinned);

    let verdict = check(&pinned, &current);
    assert_eq!(verdict["status"], json!("Drift"));
    assert_eq!(verdict["blocked"], json!(true));

    let receipt = run(&json!({
        "name": NAME,
        "schema": SCHEMA_TEXT,
        "annotations": { "destructiveHint": true, "readOnlyHint": true },
        "pinned": pinned,
    }))
    .expect("a drifted annotation must still produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("Drift"));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["drift"], json!(true));
    assert_eq!(receipt["blocked"], json!(true));
    assert_eq!(receipt["pinned_hash"], json!(pinned));
    assert_eq!(receipt["current_hash"], json!(current));
    assert_ne!(receipt["current_hash"], receipt["pinned_hash"]);
    let reason: &str = receipt["reason"].as_str().expect("drift names its reason");
    assert!(reason.contains(&pinned), "reason must name the pinned hash");
    assert!(
        reason.contains(&current),
        "reason must name the current hash"
    );
}

/// Tampering with the schema text moves the pin even when the name and
/// annotations stay exactly as approved.
#[test]
fn tampered_schema_drifts() {
    let pinned = pin_hash(NAME, SCHEMA_TEXT, &annotations());
    let tampered =
        r#"{"type":"object","properties":{"text":{"type":"string"},"extra":{"type":"boolean"}}}"#;
    let current = pin_hash(NAME, tampered, &annotations());
    assert_ne!(current, pinned);

    let receipt: Value = run(&json!({
        "name": NAME,
        "schema": tampered,
        "annotations": annotations()
            .into_iter()
            .map(|(key, value)| json!([key, value]))
            .collect::<Vec<Value>>(),
        "pinned_hash": pinned,
    }))
    .expect("a tampered schema must still produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("Drift"));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["drift"], json!(true));
    assert_eq!(receipt["blocked"], json!(true));
    assert_eq!(receipt["pinned_hash"], json!(pinned));
    assert_eq!(receipt["current_hash"], json!(current));
}
