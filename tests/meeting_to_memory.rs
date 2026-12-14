//! Wave-6 F47 — receipt checks for meeting-to-memory.
//!
//! Pure, in-process checks: no network, model or filesystem. The module is
//! included by path so this test needs no `lib.rs` wiring; the one-line
//! registration diff is reported separately. Every test reads the receipt
//! returned by `run`, because that receipt is what a caller actually sees.

#[path = "../src/meeting_to_memory.rs"]
mod meeting_to_memory;

use meeting_to_memory::{SCHEMA, run};
use serde_json::{Value, json};

fn ten_records(accepted: usize) -> Vec<Value> {
    (0..10)
        .map(|index| {
            json!({
                "attributed": "speaker-b",
                "actual": "speaker-b",
                "accepted": index < accepted,
            })
        })
        .collect()
}

/// Pass: a fixture with no misattributions and acceptance above the floor
/// meets both bounds, so `run` returns the named receipt.
#[test]
fn receipt_within_bounds_passes() {
    let receipt = run(&json!({ "records": ten_records(2) }))
        .expect("in-bounds fixture must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["empty"], json!(false));
    assert_eq!(receipt["record_count"], json!(10_u64));
    assert_eq!(receipt["misattribution_rate"], json!(0.0));
    assert_eq!(receipt["acceptance_rate"], json!(0.2));
    assert_eq!(receipt["verdict"], json!("gate-met"));
}

/// Named refusal: an acceptance rate below the floor or a misattribution above
/// the ceiling does not meet the gate, and malformed records are refused.
#[test]
fn receipt_out_of_bounds_is_reported() {
    let low = run(&json!({ "records": ten_records(0) })).expect("scored fixture");
    assert_eq!(low["acceptance_rate"], json!(0.0));
    assert_eq!(low["verdict"], json!("gate-not-met"));

    let mut misattributed = ten_records(5);
    misattributed[0]["attributed"] = json!("speaker-a");
    let receipt = run(&json!({ "records": misattributed })).expect("scored fixture");
    assert_eq!(receipt["misattribution_rate"], json!(0.1));
    assert_eq!(receipt["verdict"], json!("gate-not-met"));

    for bad in [
        json!({ "records": [{ "attributed": "a", "actual": "b" }] }),
        json!({ "records": [{ "attributed": "", "actual": "b", "accepted": true }] }),
        json!({ "records": [{ "attributed": "a", "actual": "b", "accepted": "yes" }] }),
    ] {
        let err = run(&bad).expect_err("malformed record must be refused");
        assert!(
            err.to_string().contains("records[0]"),
            "refusal must name the record: {err}"
        );
    }
}

/// Honest empty: no records means both rates are null and the verdict is
/// `no-data`; the bounds are not claimed to be met on an empty fixture.
#[test]
fn receipt_empty_fixture_is_honest() {
    let receipt = run(&json!({ "records": [] })).expect("empty fixture must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["empty"], json!(true));
    assert_eq!(receipt["record_count"], json!(0_u64));
    assert!(receipt["misattribution_rate"].is_null());
    assert!(receipt["acceptance_rate"].is_null());
    assert_eq!(receipt["verdict"], json!("no-data"));
}
