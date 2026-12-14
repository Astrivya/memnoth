//! Focused receipt tests for reference architecture maintenance (F156).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `reference_architecture` is exported from the
//! library, this file can switch to
//! `use memnoth::reference_architecture::…` without changing a test body.
//! Every test reads the receipt returned by `run`, because the receipt is the
//! contract a caller actually sees.

#[path = "../src/reference_architecture.rs"]
mod reference_architecture;

use reference_architecture::{Lane, SCHEMA, check, run};
use serde_json::{Value, json};

fn drift_named<'a>(receipt: &'a Value, name: &str) -> &'a Value {
    receipt["drift"]
        .as_array()
        .expect("receipt drift must be an array")
        .iter()
        .find(|entry| entry["name"] == json!(name))
        .unwrap_or_else(|| panic!("drift must name '{name}': {receipt}"))
}

/// Claims that match the shipped lanes exactly leave no drift.
#[test]
fn matching_claims_are_clean() {
    let lanes = vec![
        Lane::new("vault", true),
        Lane::new("graph", true),
        Lane::new("sharing", false),
    ];
    let claims: Vec<(String, bool)> = vec![
        ("vault".to_string(), true),
        ("graph".to_string(), true),
        ("sharing".to_string(), false),
    ];
    let direct = check(&claims, &lanes);
    assert_eq!(direct["clean"], json!(true));

    let receipt = run(&json!({
        "claims": [
            { "name": "vault", "shipped": true },
            { "name": "graph", "shipped": true },
            { "name": "sharing", "shipped": false },
        ],
        "lanes": [
            { "name": "vault", "shipped": true },
            { "name": "graph", "shipped": true },
            { "name": "sharing", "shipped": false },
        ],
    }))
    .expect("matching claims must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["clean"], json!(true));
    assert_eq!(receipt["drift"], json!([]));
    assert_eq!(receipt["drift_count"], json!(0));
    assert_eq!(receipt["claim_count"], json!(3));
    assert_eq!(receipt["lane_count"], json!(3));
}

/// A claim that disagrees with its lane, in either direction, is drift and
/// the receipt names the lane.
#[test]
fn drifted_claim_is_named() {
    let receipt = run(&json!({
        "claims": [
            { "name": "vault", "shipped": true },
            { "name": "graph", "shipped": false },
            { "name": "sharing", "shipped": true },
        ],
        "lanes": [
            { "name": "vault", "shipped": false },
            { "name": "graph", "shipped": true },
            { "name": "sharing", "shipped": true },
        ],
    }))
    .expect("drifted claims must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["clean"], json!(false));
    assert_eq!(receipt["drift_count"], json!(2));

    let vault = drift_named(&receipt, "vault");
    assert_eq!(vault["kind"], json!("claimed_shipped_but_lane_not_shipped"));
    assert_eq!(vault["claimed"], json!(true));
    assert_eq!(vault["shipped"], json!(false));
    assert!(
        vault["reason"]
            .as_str()
            .is_some_and(|text| text.contains("vault")),
        "drift reason must name the lane: {vault}"
    );

    let graph = drift_named(&receipt, "graph");
    assert_eq!(graph["kind"], json!("claimed_not_shipped_but_lane_shipped"));
    assert_eq!(graph["claimed"], json!(false));
    assert_eq!(graph["shipped"], json!(true));
}

/// A claim naming a lane that is not in the shipped lane list is drift, even
/// when every known lane matches.
#[test]
fn unknown_lane_is_drift() {
    let receipt = run(&json!({
        "claims": [
            { "name": "vault", "shipped": true },
            { "name": "archive", "shipped": true },
        ],
        "lanes": [
            { "name": "vault", "shipped": true },
        ],
    }))
    .expect("an unknown lane must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["clean"], json!(false));
    assert_eq!(receipt["drift_count"], json!(1));

    let archive = drift_named(&receipt, "archive");
    assert_eq!(archive["kind"], json!("unknown_lane"));
    assert_eq!(archive["claimed"], json!(true));
    assert_eq!(archive["shipped"], json!(null));
    assert!(
        archive["reason"]
            .as_str()
            .is_some_and(|text| text.contains("archive")),
        "drift reason must name the lane: {archive}"
    );
}
