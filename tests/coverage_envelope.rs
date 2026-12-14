//! Wave-6 F108 — three receipt tests for honest coverage envelopes.
//!
//! Pass: shard rows and per-language roll-ups reconcile with totals and
//! each ratio travels with its denominator. Named refusal: a shard
//! claiming more covered files than it has is refused by shard name.
//! Honest empty: no shards yields empty rows, zero totals, null coverage
//! and no coverage claim.
//!
//! Pure, in-process checks: no repository, index, network or filesystem.
//! The module is included by path so this test compiles with plain
//! `rustc --test`; the one-line `lib.rs` wiring is reported separately.

#[path = "../src/coverage_envelope.rs"]
mod coverage_envelope;

use coverage_envelope::{SCHEMA, run};
use serde_json::json;

#[test]
fn pass_reconciles_shard_language_and_total_envelopes() {
    let receipt = run(&json!({
        "shards": [
            { "name": "a-rust", "repo": "one", "language": "Rust", "files": 10, "covered_files": 8 },
            { "name": "b-rust", "repo": "two", "language": "rust", "files": 5, "covered_files": 5 },
            { "name": "a-py", "repo": "one", "language": "python", "files": 4, "covered_files": 1 },
        ],
    }))
    .expect("pass receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["shards"].as_array().map(Vec::len), Some(3));
    assert_eq!(receipt["shards"][0]["language"], json!("rust"));
    assert_eq!(receipt["shards"][0]["coverage"].as_f64(), Some(0.8));
    assert_eq!(receipt["languages"].as_array().map(Vec::len), Some(2));
    assert_eq!(receipt["languages"][0]["language"], json!("python"));
    assert_eq!(receipt["languages"][0]["coverage"].as_f64(), Some(0.25));
    assert_eq!(receipt["languages"][1]["language"], json!("rust"));
    assert_eq!(receipt["languages"][1]["files"], json!(15));
    assert_eq!(receipt["languages"][1]["covered_files"], json!(13));
    assert_eq!(receipt["repo_count"], json!(2));
    assert_eq!(receipt["total_files"], json!(19));
    assert_eq!(receipt["covered_files"], json!(14));
    assert_eq!(receipt["empty"], json!(false));
}

#[test]
fn named_refusal_rejects_covered_files_exceeding_files() {
    let refused = run(&json!({
        "shards": [
            { "name": "shard-x", "repo": "one", "language": "rust", "files": 4, "covered_files": 9 },
        ],
    }))
    .expect_err("an overstated coverage row must be refused");
    let message = refused.to_string();

    assert!(
        message.contains("shard-x"),
        "refusal names the shard: {message}"
    );
    assert!(
        message.contains("covered_files") && message.contains("files"),
        "refusal names the conflicting fields: {message}"
    );
}

#[test]
fn honest_empty_reports_no_shards_and_null_coverage() {
    let receipt = run(&json!({"shards": []})).expect("empty receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["shards"], json!([]));
    assert_eq!(receipt["languages"], json!([]));
    assert_eq!(receipt["repos"], json!([]));
    assert_eq!(receipt["repo_count"], json!(0));
    assert_eq!(receipt["total_files"], json!(0));
    assert_eq!(receipt["covered_files"], json!(0));
    assert!(receipt["coverage"].is_null());
    assert_eq!(receipt["empty"], json!(true));
}
