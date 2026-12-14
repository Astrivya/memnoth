//! Focused receipt tests for the release-update policy core (HA-60).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `update_policy` is exported from the library, this
//! file can switch to `use memnoth::update_policy::…` without changing a
//! test body. Every test reads the receipt returned by `run`, because the
//! receipt is the contract a caller actually sees.

#[path = "../src/update_policy.rs"]
mod update_policy;

use serde_json::{Value, json};
use update_policy::{Policy, SCHEMA, decide, run};

/// A pinned version that is available installs, and only that version —
/// it wins over the latest version and over the auto-apply gate.
#[test]
fn pinned_wins_over_latest() {
    let policy = Policy {
        auto_apply: false,
        pinned: Some("0.2.0".to_string()),
        channel: "stable".to_string(),
    };
    let available = ["0.2.0".to_string(), "0.3.0".to_string()];
    assert_eq!(decide(&policy, &available)["target"], json!("0.2.0"));

    let receipt = run(&json!({
        "auto_apply": false,
        "pinned": "0.2.0",
        "channel": "stable",
        "available": ["0.2.0", "0.3.0"],
    }))
    .expect("a pinned policy must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("install"));
    assert_eq!(receipt["target"], json!("0.2.0"));
    assert_eq!(receipt["pinned"], json!("0.2.0"));
    assert_eq!(receipt["available"], json!(["0.2.0", "0.3.0"]));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("pinned version 0.2.0")),
        "the receipt must say the pin decided it: {receipt}"
    );
}

/// Auto-apply off, unpinned, is report-only: nothing installs, and every
/// available version is listed by name.
#[test]
fn report_only_lists_available() {
    let receipt = run(&json!({
        "auto_apply": false,
        "channel": "stable",
        "available": ["0.2.0", "0.3.0"],
    }))
    .expect("a report-only policy must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("report"));
    assert_eq!(receipt["target"], Value::Null);
    assert_eq!(receipt["pinned"], Value::Null);
    assert_eq!(receipt["available"], json!(["0.2.0", "0.3.0"]));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("report-only")),
        "the receipt must say nothing will be installed: {receipt}"
    );
}

/// Auto-apply on, unpinned, installs the latest available version — the
/// numerically greatest (`0.10.0`), not the last entry or the greatest
/// string (`0.9.0`).
#[test]
fn auto_apply_picks_latest() {
    let receipt = run(&json!({
        "auto_apply": true,
        "channel": "stable",
        "available": ["0.9.0", "0.10.0", "0.2.0"],
    }))
    .expect("an auto-apply policy must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("install"));
    assert_eq!(receipt["target"], json!("0.10.0"));
    assert_eq!(receipt["pinned"], Value::Null);
    assert_eq!(receipt["available"], json!(["0.9.0", "0.10.0", "0.2.0"]));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("latest")),
        "the receipt must say the latest version was picked: {receipt}"
    );
}
