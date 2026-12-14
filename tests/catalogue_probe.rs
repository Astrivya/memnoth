//! Receipt tests for the signed catalogue feed probe core (HA-47).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `catalogue_probe` is exported from the
//! library, this file can switch to `use memnoth::catalogue_probe::…`
//! without changing a test body. Every test reads the receipt returned by
//! `probe` and by `run`, because the receipt is the contract a caller
//! actually sees.

#[path = "../src/catalogue_probe.rs"]
mod catalogue_probe;

use catalogue_probe::{Feed, KILL_UNSIGNED_FEED, SCHEMA, probe, run};
use serde_json::json;

fn feed(signed: bool, reachable: bool, entries: usize) -> Feed {
    Feed {
        signed,
        reachable,
        entries,
    }
}

/// A signed, reachable feed carrying entries is live, through both
/// `probe` and the JSON-shaped `run`.
#[test]
fn signed_reachable_feed_is_live() {
    let receipt = probe(&feed(true, true, 3));
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("live"));
    assert_eq!(receipt["verdict"], json!("live"));
    assert_eq!(receipt["ok"], json!(true));
    assert_eq!(receipt["live"], json!(true));
    assert_eq!(receipt["refused"], json!(false));
    assert_eq!(receipt["signed"], json!(true));
    assert_eq!(receipt["reachable"], json!(true));
    assert_eq!(receipt["entries"], json!(3));
    assert_eq!(receipt["kill_criterion"], json!(null));
    assert_eq!(receipt["kill_criteria"], json!([]));

    let receipt = run(&json!({"signed": true, "reachable": true, "entries": 3}))
        .expect("a signed reachable feed must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("live"));
    assert_eq!(receipt["live"], json!(true));
    assert_eq!(receipt["refused"], json!(false));
    assert_eq!(receipt["entries"], json!(3));
}

/// An unsigned feed is refused as `unsigned-feed` even when it is
/// reachable and carries entries: provenance is decided first.
#[test]
fn unsigned_feed_refused() {
    let receipt = probe(&feed(false, true, 3));
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["live"], json!(false));
    assert_eq!(receipt["refused"], json!(true));
    assert_eq!(receipt["signed"], json!(false));
    assert_eq!(receipt["kill_criterion"], json!(KILL_UNSIGNED_FEED));
    assert_eq!(receipt["kill_criteria"], json!([KILL_UNSIGNED_FEED]));
    let reason = receipt["reason"]
        .as_str()
        .expect("a refusal names its reason");
    assert!(
        reason.contains("unsigned-feed"),
        "the refusal must name 'unsigned-feed': {reason}"
    );

    let receipt = run(&json!({"signed": false, "reachable": true, "entries": 3}))
        .expect("an unsigned feed must still produce a receipt");
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["refused"], json!(true));
    assert_eq!(receipt["kill_criterion"], json!(KILL_UNSIGNED_FEED));
    let reason = receipt["reason"]
        .as_str()
        .expect("a refusal names its reason");
    assert!(
        reason.contains("unsigned-feed"),
        "the refusal must name 'unsigned-feed': {reason}"
    );
}

/// A signed feed that cannot be reached is refused, and the receipt
/// names the unreachable kill criterion.
#[test]
fn unreachable_feed_named() {
    let receipt = probe(&feed(true, false, 3));
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["live"], json!(false));
    assert_eq!(receipt["refused"], json!(true));
    assert_eq!(receipt["signed"], json!(true));
    assert_eq!(receipt["reachable"], json!(false));
    assert_eq!(receipt["kill_criterion"], json!("unreachable-feed"));
    assert_eq!(receipt["kill_criteria"], json!(["unreachable-feed"]));
    let reason = receipt["reason"]
        .as_str()
        .expect("a refusal names its reason");
    assert!(
        reason.contains("unreachable"),
        "the refusal must name the unreachable feed: {reason}"
    );
    assert!(
        reason.contains("unreachable-feed"),
        "the refusal must name 'unreachable-feed': {reason}"
    );

    let receipt = run(&json!({"signed": true, "reachable": false, "entries": 3}))
        .expect("an unreachable feed must still produce a receipt");
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["refused"], json!(true));
    assert_eq!(receipt["kill_criterion"], json!("unreachable-feed"));
    let reason = receipt["reason"]
        .as_str()
        .expect("a refusal names its reason");
    assert!(
        reason.contains("unreachable-feed"),
        "the refusal must name 'unreachable-feed': {reason}"
    );
}
