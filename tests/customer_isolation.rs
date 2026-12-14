//! Wave-6 F48 — receipt checks for customer context bundles.
//!
//! Pure, in-process checks: no network, model or filesystem. The module is
//! included by path so this test needs no `lib.rs` wiring; the one-line
//! registration diff is reported separately. Every test reads the receipt
//! returned by `run`, because that receipt is what a caller actually sees.

#[path = "../src/customer_isolation.rs"]
mod customer_isolation;

use customer_isolation::{SCHEMA, run};
use serde_json::json;

fn clean_bundle() -> serde_json::Value {
    json!({
        "bundle": {
            "customer": "cust-a",
            "records": [
                { "owner": "cust-a", "content": "renewal signed" },
                { "owner": "cust-a", "content": "support notes" },
            ],
        },
        "roster": ["cust-a", "cust-b", "cust-c"],
    })
}

/// Pass: every record belongs to the customer and no other roster name
/// appears in the bundle, so `run` returns the clean isolation receipt.
#[test]
fn receipt_isolated_bundle_passes() {
    let receipt = run(&clean_bundle()).expect("isolated bundle must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["customer"], json!("cust-a"));
    assert_eq!(receipt["clean"], json!(true));
    assert_eq!(receipt["others_checked"], json!(2_u64));
    assert_eq!(receipt["record_count"], json!(2_u64));
    assert_eq!(receipt["empty"], json!(false));
}

/// Named refusal: a record owned by another customer, or another customer's
/// name copied into an owned record's content, is a cross-customer leak and is
/// refused by name rather than reported clean.
#[test]
fn receipt_cross_customer_leak_is_refused() {
    let mut foreign_owner = clean_bundle();
    foreign_owner["bundle"]["records"][1]["owner"] = json!("cust-b");
    let err = run(&foreign_owner).expect_err("foreign owner must be refused");
    assert!(
        err.to_string().contains("cross_customer_leak"),
        "refusal must be named: {err}"
    );

    let mut foreign_content = clean_bundle();
    foreign_content["bundle"]["records"][0]["content"] = json!("note forwarded to cust-c");
    let err = run(&foreign_content).expect_err("foreign name in content must be refused");
    assert!(err.to_string().contains("cross_customer_leak"), "{err}");

    assert!(run(&json!({ "roster": [] })).is_err());
    assert!(run(&json!({ "bundle": {}, "roster": [] })).is_err());
}

/// Honest empty: a bundle with no records and a roster naming only its own
/// customer is clean, but the receipt says no other customer was checked.
#[test]
fn receipt_empty_bundle_is_honest() {
    let receipt = run(&json!({
        "bundle": { "customer": "cust-a", "records": [] },
        "roster": ["cust-a"],
    }))
    .expect("empty bundle must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["clean"], json!(true));
    assert_eq!(receipt["others_checked"], json!(0_u64));
    assert_eq!(receipt["record_count"], json!(0_u64));
    assert_eq!(receipt["empty"], json!(true));
}
