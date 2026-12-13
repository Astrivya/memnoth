//! F76 — receipt tests for registry listing presence.
//!
//! The module is included by path so this test needs no `lib.rs` wiring; the
//! exact one-line wiring diff is reported separately for the parent session.
//! Each test inspects the receipt JSON returned by `verify`, never an internal
//! counter, so the receipt itself is what is under test.

#[path = "../src/registry_listings.rs"]
mod registry_listings;

use registry_listings as rl;
use serde_json::{Value, json};

fn listing(name: &str, version: &str, verified: bool) -> rl::Listing {
    rl::Listing::new(name, version, verified)
}

#[test]
fn verified_listing_is_counted() {
    let receipt = rl::verify(&[listing("skills/review", "1.0.0", true)]);

    assert_eq!(receipt["schema"], rl::SCHEMA);
    assert_eq!(receipt["listed"], 1);
    assert_eq!(receipt["verified"], 1);
    assert_eq!(receipt["shelves"]["skills"]["total"], 1);
    assert_eq!(receipt["shelves"]["skills"]["verified"], 1);
    assert_eq!(receipt["listings"][0]["counted"], true);
    assert_eq!(receipt["listings"][0]["shelf"], "skills");

    // The CLI-facing entry point returns the identical receipt.
    let from_run = rl::run(&json!({
        "listings": [{ "name": "skills/review", "version": "1.0.0", "verified": true }]
    }))
    .expect("a well-formed batch must be accepted");
    assert_eq!(from_run, receipt);
}

#[test]
fn unverified_listing_is_not_counted() {
    let receipt = rl::verify(&[listing("skills/review", "1.0.0", false)]);

    assert_eq!(receipt["listed"], 1);
    assert_eq!(receipt["verified"], 0);
    assert_eq!(receipt["shelves"]["skills"]["total"], 1);
    assert_eq!(receipt["shelves"]["skills"]["verified"], 0);
    assert_eq!(receipt["listings"][0]["verified"], false);
    assert_eq!(receipt["listings"][0]["counted"], false);
}

#[test]
fn per_shelf_counts_are_honest() {
    let receipt = rl::verify(&[
        listing("skills/a", "1", true),
        listing("skills/b", "1", false),
        listing("plugins/c", "2", true),
        listing("solo", "1", true),
    ]);

    assert_eq!(receipt["listed"], 4);
    assert_eq!(receipt["verified"], 3);
    assert_eq!(receipt["shelves"]["skills"]["total"], 2);
    assert_eq!(receipt["shelves"]["skills"]["verified"], 1);
    assert_eq!(receipt["shelves"]["plugins"]["total"], 1);
    assert_eq!(receipt["shelves"]["plugins"]["verified"], 1);
    assert_eq!(receipt["shelves"][rl::UNSHELVED]["total"], 1);
    assert_eq!(receipt["shelves"][rl::UNSHELVED]["verified"], 1);

    // No shelf may borrow another shelf's count, and the per-shelf sums must
    // equal the top-level totals exactly.
    let shelves = receipt["shelves"].as_object().expect("shelves object");
    let listed_sum: u64 = shelves
        .values()
        .map(|s| s["total"].as_u64().expect("total is a number"))
        .sum();
    let verified_sum: u64 = shelves
        .values()
        .map(|s| s["verified"].as_u64().expect("verified is a number"))
        .sum();
    assert_eq!(listed_sum, receipt["listed"].as_u64().expect("listed"));
    assert_eq!(
        verified_sum,
        receipt["verified"].as_u64().expect("verified")
    );

    // Every listing's `counted` flag must agree with its shelf contribution.
    for row in receipt["listings"].as_array().expect("listings array") {
        let counted = row["counted"].as_bool().expect("counted flag");
        let verified = row["verified"].as_bool().expect("verified flag");
        assert_eq!(counted, verified, "counted must mirror verified: {row}");
    }

    // The receipt is a plain JSON value, not a crate-internal type.
    let _: &Value = &receipt;
}
