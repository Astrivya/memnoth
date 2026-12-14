//! MC-42 — receipt checks for the migration provenance core.
//!
//! The module is included by path so these tests grade the same pure core the
//! CLI will dispatch to once `src/migration_provenance.rs` is declared in
//! `lib.rs`. No I/O, no network — only values already in hand. Three
//! receipts: all preserved verbatim, a missing origin flagged and named, and
//! empty input claiming nothing.

#[path = "../src/migration_provenance.rs"]
mod migration_provenance;

use migration_provenance::{Rec, migrate, run};
use serde_json::{Value, json};

fn rec(id: &str, origin: &str, at_ms: u64) -> Rec {
    Rec {
        id: id.to_owned(),
        origin: origin.to_owned(),
        at_ms,
    }
}

fn args(records: Vec<Value>) -> Value {
    json!({ "records": records })
}

#[test]
fn all_preserved_keeps_every_id_origin_and_at_ms_verbatim() {
    let offered = [
        rec("rec-1", "source-a", 1_700_000_000_000),
        rec("rec-2", "source-b", 1_700_000_060_000),
    ];

    let receipt = migrate(&offered);
    assert_eq!(receipt["kind"], "migration_provenance");
    assert_eq!(receipt["record_count"], 2);
    assert_eq!(receipt["preserved_count"], 2);
    assert_eq!(receipt["dropped_count"], 0);
    assert_eq!(
        receipt["records"],
        json!([
            {"id": "rec-1", "origin": "source-a", "at_ms": 1_700_000_000_000u64},
            {"id": "rec-2", "origin": "source-b", "at_ms": 1_700_000_060_000u64},
        ]),
        "every id, origin and timestamp survives verbatim, in input order"
    );
    assert_eq!(receipt["dropped"], json!([]));
    assert_eq!(receipt["dropped_details"], json!([]));
    assert_eq!(receipt["reconciles"], true);
    assert_eq!(
        receipt["provenance_preserved"], true,
        "all offered records preserved, so preservation is claimed"
    );

    // The JSON entry point reaches the same receipt.
    let via_run = run(&args(vec![
        json!({"id": "rec-1", "origin": "source-a", "at_ms": 1_700_000_000_000u64}),
        json!({"id": "rec-2", "origin": "source-b", "at_ms": 1_700_000_060_000u64}),
    ]))
    .expect("complete records produce a receipt");
    assert_eq!(via_run, receipt);
}

#[test]
fn missing_origin_is_flagged_not_preserved_and_named() {
    let offered = [
        rec("rec-1", "source-a", 1_700_000_000_000),
        rec("rec-2", "", 1_700_000_060_000),
        rec("rec-3", "source-c", 1_700_000_120_000),
    ];

    let receipt = migrate(&offered);
    assert_eq!(receipt["record_count"], 3);
    assert_eq!(receipt["preserved_count"], 2);
    assert_eq!(receipt["dropped_count"], 1);
    assert_eq!(
        receipt["provenance_preserved"], false,
        "one record lacks provenance, so preservation is not claimed"
    );
    assert_eq!(
        receipt["dropped"],
        json!(["rec-2"]),
        "the record without an origin is named, not silently absorbed"
    );
    assert_eq!(receipt["dropped_details"][0]["id"], "rec-2");
    assert_eq!(receipt["dropped_details"][0]["origin"], "");
    assert_eq!(
        receipt["dropped_details"][0]["at_ms"],
        json!(1_700_000_060_000u64),
        "even a dropped record's fields stay visible verbatim"
    );
    assert_eq!(receipt["dropped_details"][0]["missing"], "origin");
    assert_eq!(
        receipt["records"],
        json!([
            {"id": "rec-1", "origin": "source-a", "at_ms": 1_700_000_000_000u64},
            {"id": "rec-3", "origin": "source-c", "at_ms": 1_700_000_120_000u64},
        ]),
        "only fully-provenanced records are carried forward"
    );
    assert_eq!(receipt["reconciles"], true);

    // The same loss arriving as JSON (origin field absent entirely) is
    // flagged in the receipt rather than refused or quietly dropped.
    let via_run = run(&args(vec![
        json!({"id": "rec-1", "origin": "source-a", "at_ms": 1_700_000_000_000u64}),
        json!({"id": "rec-2", "at_ms": 1_700_000_060_000u64}),
        json!({"id": "rec-3", "origin": "source-c", "at_ms": 1_700_000_120_000u64}),
    ]))
    .expect("a missing origin flags the receipt instead of refusing it");
    assert_eq!(via_run, receipt);
}

#[test]
fn empty_input_claims_no_preservation() {
    let receipt = migrate(&[]);
    assert_eq!(receipt["kind"], "migration_provenance");
    assert_eq!(receipt["record_count"], 0);
    assert_eq!(receipt["preserved_count"], 0);
    assert_eq!(receipt["dropped_count"], 0);
    assert_eq!(receipt["records"], json!([]));
    assert_eq!(receipt["dropped"], json!([]));
    assert_eq!(receipt["dropped_details"], json!([]));
    assert_eq!(
        receipt["provenance_preserved"], false,
        "an empty migration preserved nothing and must not claim otherwise"
    );
    assert_eq!(receipt["reconciles"], true);

    let via_run = run(&args(vec![])).expect("an empty records array still parses");
    assert_eq!(via_run, receipt);

    // Malformed args are refused rather than yielding a partial receipt.
    assert!(run(&json!({})).is_err(), "missing records array");
    assert!(
        run(&args(vec![json!({"id": "rec-1", "origin": "source-a"})])).is_err(),
        "a record without at_ms cannot be receipted"
    );
    assert!(
        run(&args(vec![
            json!({"id": "rec-1", "origin": "source-a", "at_ms": -1})
        ]))
        .is_err(),
        "a negative at_ms cannot be receipted"
    );
}
