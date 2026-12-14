//! Focused receipt tests for protocol negotiation (MC-21).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Every test reads the receipt returned by `run`
//! or the value returned by `discover` / `negotiate`, because that is the
//! contract a caller actually sees.

#[path = "../src/protocol_negotiation.rs"]
mod protocol_negotiation;

use protocol_negotiation::{CACHE_SCOPE, SCHEMA, SUPPORTED, TTL_MS, discover, negotiate, run};
use serde_json::{Value, json};

/// The discover result is complete for a strict parser: both
/// version-list spellings carry the identical supported list, newest
/// first, and the required caching hints are present beside them.
#[test]
fn discover_shape_complete() {
    assert!(!SUPPORTED.is_empty(), "SUPPORTED must name a version");
    assert_eq!(
        SUPPORTED.first(),
        Some(&"2026-07-28"),
        "SUPPORTED is newest-first"
    );

    let result = discover();
    let expected: Vec<Value> = SUPPORTED.iter().map(|v| json!(v)).collect();
    assert_eq!(result["supportedVersions"], Value::Array(expected.clone()));
    assert_eq!(
        result["protocolVersions"],
        Value::Array(expected),
        "the protocolVersions alias must carry the identical list"
    );
    assert_eq!(result["ttlMs"], json!(TTL_MS));
    assert!(result["ttlMs"].is_u64(), "ttlMs must be an integer");
    assert_eq!(result["cacheScope"], json!(CACHE_SCOPE));
    assert_eq!(result["cacheScope"], json!("private"));

    // The run receipt carries the same discover fields, plus its schema.
    let receipt = run(&json!({})).expect("discover-only run must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["supportedVersions"], result["supportedVersions"]);
    assert_eq!(receipt["protocolVersions"], result["protocolVersions"]);
    assert_eq!(receipt["ttlMs"], result["ttlMs"]);
    assert_eq!(receipt["cacheScope"], result["cacheScope"]);
    assert_eq!(receipt["decision"], json!("discover"));
    assert_eq!(receipt["negotiated"], Value::Null);
}

/// A client offering both eras gets the newest mutual version, in
/// server-recency order rather than client order; a client offering
/// only the older era gets that era.
#[test]
fn mutual_version_picked_newest_first() {
    assert_eq!(
        negotiate(&["2025-11-25", "2026-07-28"]).as_deref(),
        Some("2026-07-28"),
        "newest mutual version wins regardless of client order"
    );
    assert_eq!(
        negotiate(&["2025-11-25"]).as_deref(),
        Some("2025-11-25"),
        "the older mutual version is picked when it is the only overlap"
    );

    let receipt = run(&json!({ "clientVersions": ["2025-11-25", "2026-07-28"] }))
        .expect("a mutual offer must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["decision"], json!("agree"));
    assert_eq!(receipt["negotiated"], json!("2026-07-28"));
    assert_eq!(
        receipt["clientVersions"],
        json!(["2025-11-25", "2026-07-28"])
    );
}

/// No exact mutual version is `None` — fail-closed, never a guess.
/// Near-miss and unknown strings are not coerced to a supported
/// version, and the receipt still names what was supported.
#[test]
fn no_mutual_version_returns_none() {
    assert_eq!(negotiate(&[]), None);
    assert_eq!(negotiate(&["1900-01-01", "2099-01-01"]), None);
    assert_eq!(
        negotiate(&["2026-7-28"]),
        None,
        "a malformed near-miss must not be coerced to a supported version"
    );

    let receipt = run(&json!({ "clientVersions": ["1900-01-01"] }))
        .expect("a refused offer must still produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["decision"], json!("no_mutual_version"));
    assert_eq!(receipt["negotiated"], Value::Null);
    let expected: Vec<Value> = SUPPORTED.iter().map(|v| json!(v)).collect();
    assert_eq!(
        receipt["supportedVersions"],
        Value::Array(expected),
        "a refused caller can read exactly what was supported"
    );
}
