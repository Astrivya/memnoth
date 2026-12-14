//! Focused receipt tests for the import round-trip checker (HA-45).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Every test reads the receipt returned by `run`,
//! because the receipt is the contract a caller actually sees: a round
//! trip is lossless only when the id multisets match, and any difference
//! names the lost and added ids while the counts still reconcile.

#[path = "../src/import_roundtrip.rs"]
mod import_roundtrip;

use import_roundtrip::{Rec, SCHEMA, roundtrip, run};
use serde_json::{Value, json};

fn recs(ids: &[&str]) -> Vec<Rec> {
    ids.iter().map(|id| Rec::new(*id)).collect()
}

fn args(kind: &str, before: &[&str], after: &[&str]) -> Value {
    let snapshot = |ids: &[&str]| -> Value {
        json!(ids.iter().map(|id| json!({ "id": id })).collect::<Vec<_>>())
    };
    json!({
        "kind": kind,
        "before": snapshot(before),
        "after": snapshot(after),
    })
}

/// The counts in a receipt reconcile: before equals retained plus lost,
/// and after equals retained plus added.
fn assert_counts_reconcile(receipt: &Value) {
    let before = receipt["before_count"].as_u64().expect("before_count");
    let after = receipt["after_count"].as_u64().expect("after_count");
    let retained = receipt["retained_count"].as_u64().expect("retained_count");
    let lost = receipt["lost_count"].as_u64().expect("lost_count");
    let added = receipt["added_count"].as_u64().expect("added_count");
    assert_eq!(receipt["counts_reconcile"], json!(true));
    assert_eq!(
        before,
        retained + lost,
        "before must split into retained + lost"
    );
    assert_eq!(
        after,
        retained + added,
        "after must split into retained + added"
    );
    assert_eq!(
        lost as usize,
        receipt["lost_ids"].as_array().expect("lost_ids").len()
    );
    assert_eq!(
        added as usize,
        receipt["added_ids"].as_array().expect("added_ids").len()
    );
}

/// Equal id multisets — same ids, same multiplicities, any order — are a
/// clean lossless round trip: nothing lost, nothing added.
#[test]
fn lossless_round_trip_is_clean() {
    let before = recs(&["rule-a", "rule-b", "rule-b"]);
    let after = recs(&["rule-b", "rule-a", "rule-b"]);
    let core = roundtrip(&before, &after);
    assert_eq!(core["lossless"], json!(true));

    let receipt = run(&args(
        "rules",
        &["rule-a", "rule-b", "rule-b"],
        &["rule-b", "rule-a", "rule-b"],
    ))
    .expect("equal multisets must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["kind"], json!("rules"));
    assert_eq!(receipt["lossless"], json!(true));
    assert_eq!(receipt["before_count"], json!(3));
    assert_eq!(receipt["after_count"], json!(3));
    assert_eq!(receipt["retained_count"], json!(3));
    assert_eq!(receipt["lost_ids"], json!([]));
    assert_eq!(receipt["added_ids"], json!([]));
    assert_counts_reconcile(&receipt);
}

/// An id short afterwards is not a clean round trip: the receipt names
/// the lost id once per missing occurrence and still reconciles.
#[test]
fn lost_id_is_named() {
    let receipt = run(&args(
        "memories",
        &["mem-1", "mem-2", "mem-2", "mem-3"],
        &["mem-1", "mem-3"],
    ))
    .expect("a lost id must produce a receipt, not an error");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["kind"], json!("memories"));
    assert_eq!(receipt["lossless"], json!(false));
    assert_eq!(receipt["before_count"], json!(4));
    assert_eq!(receipt["after_count"], json!(2));
    assert_eq!(receipt["retained_count"], json!(2));
    assert_eq!(receipt["lost_ids"], json!(["mem-2", "mem-2"]));
    assert_eq!(receipt["added_ids"], json!([]));
    assert_counts_reconcile(&receipt);
}

/// An id present afterwards but not before also makes the round trip
/// lossy in the other direction: the receipt names the added id.
#[test]
fn added_id_is_named() {
    let receipt = run(&args(
        "config",
        &["cfg-a", "cfg-b"],
        &["cfg-b", "cfg-a", "cfg-c"],
    ))
    .expect("an added id must produce a receipt, not an error");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["kind"], json!("config"));
    assert_eq!(receipt["lossless"], json!(false));
    assert_eq!(receipt["before_count"], json!(2));
    assert_eq!(receipt["after_count"], json!(3));
    assert_eq!(receipt["retained_count"], json!(2));
    assert_eq!(receipt["lost_ids"], json!([]));
    assert_eq!(receipt["added_ids"], json!(["cfg-c"]));
    assert_counts_reconcile(&receipt);
}
