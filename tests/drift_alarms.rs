//! F14 — receipt checks for architecture drift alarms.
//!
//! The module is included by path so these tests grade the same pure core the
//! CLI will dispatch to once `src/drift_alarms.rs` is declared in `lib.rs`. No
//! I/O, no network — only values and state transitions. Every test reads the
//! receipt returned by `run`, because the receipt is the contract a caller sees.

#[path = "../src/drift_alarms.rs"]
mod drift_alarms;

use drift_alarms::{SCHEMA, run};
use serde_json::json;

/// A reported drift rule raises one live alarm, recorded in the receipt.
#[test]
fn a_drift_rule_raises_an_alarm() {
    let receipt = run(&json!({ "rules": ["schema-split"] }))
        .expect("raising a drift rule must produce a receipt");

    assert_eq!(receipt["kind"], "drift_alarms");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["raised"], 1);
    assert_eq!(receipt["active"], 1);
    assert_eq!(receipt["acknowledged"], 0);
    assert_eq!(receipt["suppressed"], 0);

    let alarm = &receipt["alarms"][0];
    assert_eq!(alarm["rule"], "schema-split");
    assert!(
        alarm["id"].as_str().is_some_and(|id| !id.is_empty()),
        "an alarm must carry a stable, non-empty id"
    );
    assert_eq!(alarm["acknowledged"], false);
    assert_eq!(alarm["suppressed"], false);
    assert_eq!(alarm["active"], true);

    // Raising the same rule again does not pile up a duplicate.
    let repeated = run(&json!({ "rules": ["schema-split", "schema-split"] }))
        .expect("a repeated rule must still produce a receipt");
    assert_eq!(repeated["raised"], 1);
}

/// Acknowledging an alarm is an idempotent lifecycle step that takes it out of
/// the active set without sealing it.
#[test]
fn acknowledgement_is_a_recorded_lifecycle_step() {
    let receipt = run(&json!({
        "rules": ["cache-drift"],
        "actions": [
            { "op": "ack", "rule": "cache-drift" },
            { "op": "ack", "rule": "cache-drift" }
        ]
    }))
    .expect("acking an alarm must produce a receipt");

    assert_eq!(receipt["raised"], 1);
    assert_eq!(receipt["acknowledged"], 1);
    assert_eq!(receipt["suppressed"], 0);
    assert_eq!(receipt["active"], 0);

    let alarm = &receipt["alarms"][0];
    assert_eq!(alarm["acknowledged"], true);
    assert_eq!(alarm["suppressed"], false);
    assert_eq!(alarm["active"], false);
}

/// Suppression seals an alarm: it is terminal, clears any acknowledgement, and
/// a later ack can never re-open it.
#[test]
fn suppression_seals_an_alarm() {
    let receipt = run(&json!({
        "rules": ["api-drift"],
        "actions": [
            { "op": "ack", "rule": "api-drift" },
            { "op": "suppress", "rule": "api-drift" },
            { "op": "ack", "rule": "api-drift" },
            { "op": "suppress", "rule": "api-drift" }
        ]
    }))
    .expect("suppressing an alarm must produce a receipt");

    assert_eq!(receipt["raised"], 1);
    assert_eq!(receipt["suppressed"], 1);
    assert_eq!(receipt["acknowledged"], 0);
    assert_eq!(receipt["active"], 0);

    let alarm = &receipt["alarms"][0];
    assert_eq!(alarm["suppressed"], true);
    assert_eq!(
        alarm["acknowledged"], false,
        "a sealed alarm cannot be acknowledged"
    );
    assert_eq!(alarm["active"], false);
}
