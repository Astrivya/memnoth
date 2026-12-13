//! Focused receipt tests for standalone parcel shipping (F19).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `parcel_shipping` is exported from the library, this
//! file can switch to `use memnoth::parcel_shipping::…` without changing a
//! test body. Every test reads the receipt returned by `run`, because the
//! receipt is the contract a caller actually sees.

#[path = "../src/parcel_shipping.rs"]
mod parcel_shipping;

use parcel_shipping::{Parcel, SCHEMA, build, run, verify};
use serde_json::json;

/// A built parcel carries a non-empty content hash, and the build receipt
/// names that same hash beside the shard it came from.
#[test]
fn parcel_built_with_hash() {
    let parcels = build(&[("shard-a".to_string(), "hello world".to_string())]);
    assert_eq!(parcels.len(), 1);
    assert_eq!(parcels[0].shard, "shard-a");
    assert!(
        parcels[0].hash.starts_with("fnv64:"),
        "a parcel must carry a content hash"
    );

    let receipt = run(&json!({ "paths": [["shard-a", "hello world"]] }))
        .expect("a build must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["event"], json!("parcels_built"));
    assert_eq!(receipt["parcel_count"], json!(1));
    assert_eq!(receipt["all_hashed"], json!(true));
    assert_eq!(receipt["parcels"][0]["shard"], json!("shard-a"));
    assert_eq!(receipt["parcels"][0]["hash"], json!(parcels[0].hash));
    assert_eq!(receipt["parcels"][0]["id"], json!(parcels[0].id));
}

/// The original bytes verify, both through the pure function and through the
/// verify receipt a CLI caller reads.
#[test]
fn verify_matches_original_content() {
    let content = "ship me intact";
    let parcel = build(&[("shard-b".to_string(), content.to_string())])
        .pop()
        .expect("one input yields one parcel");
    assert!(verify(&parcel, content));

    let receipt = run(&json!({
        "verify": {
            "id": parcel.id,
            "shard": parcel.shard,
            "hash": parcel.hash,
            "content": content,
        }
    }))
    .expect("a verify must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["event"], json!("parcel_verified"));
    assert_eq!(receipt["matches"], json!(true));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "a match must be stated, not left implicit"
    );
}

/// A tampered hash fails the check and the receipt says so explicitly.
#[test]
fn tampered_hash_fails() {
    let content = "ship me intact";
    let mut parcel: Parcel = build(&[("shard-b".to_string(), content.to_string())])
        .pop()
        .expect("one input yields one parcel");
    parcel.hash = "fnv64:deadbeefdeadbeef".to_string();
    assert!(!verify(&parcel, content), "a tampered hash must fail");

    let receipt = run(&json!({
        "verify": {
            "id": parcel.id,
            "shard": parcel.shard,
            "hash": parcel.hash,
            "content": content,
        }
    }))
    .expect("a verify of a tampered parcel must still produce a receipt");
    assert_eq!(receipt["matches"], json!(false));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "a failed check must say why it failed"
    );
}
