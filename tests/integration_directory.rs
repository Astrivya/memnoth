//! F78 — receipt tests for integration directory presence.
//!
//! The module is included by path so this test needs no `lib.rs` wiring; the
//! exact one-line wiring diff is reported separately for the parent session.
//! Each test inspects the receipt JSON returned by `report`, never an
//! internal counter, so the receipt itself is what is under test.

#[path = "../src/integration_directory.rs"]
mod integration_directory;

use integration_directory as dir;
use serde_json::{Value, json};

fn listing(name: &str, origin: &str, activations: u64) -> dir::Listing {
    dir::Listing::new(name, origin, activations)
}

#[test]
fn tagged_activations_are_counted_with_denominator() {
    let receipt = dir::report(&[
        listing("alpha", "docs", 10),
        listing("beta", "docs", 5),
        listing("gamma", "runtime", 3),
    ]);

    assert_eq!(receipt["schema"], dir::SCHEMA);
    assert_eq!(receipt["listed"], 3);
    assert_eq!(receipt["tagged"], 3);
    assert_eq!(receipt["untagged"], 0);
    // Denominator is every activation seen; tagged is the whole of it here.
    assert_eq!(receipt["total_activations"], 18);
    assert_eq!(receipt["tagged_activations"], 18);
    assert_eq!(receipt["untagged_activations"], 0);
    assert_eq!(receipt["origins"]["docs"]["listings"], 2);
    assert_eq!(receipt["origins"]["docs"]["activations"], 15);
    assert_eq!(receipt["origins"]["runtime"]["listings"], 1);
    assert_eq!(receipt["origins"]["runtime"]["activations"], 3);
    assert_eq!(receipt["untagged_listings"], json!([]));

    for row in receipt["listings"].as_array().expect("listings array") {
        assert_eq!(row["tagged"], true, "tagged row: {row}");
        assert_eq!(row["counted"], true, "counted row: {row}");
    }
    // Per-origin activation sums must equal the tagged total exactly.
    let origin_activations: u64 = receipt["origins"]
        .as_object()
        .expect("origins object")
        .values()
        .map(|o| o["activations"].as_u64().expect("activations is a number"))
        .sum();
    assert_eq!(
        origin_activations,
        receipt["tagged_activations"]
            .as_u64()
            .expect("tagged total")
    );

    // The CLI-facing entry point returns the identical receipt.
    let from_run = dir::run(&json!({
        "listings": [
            { "name": "alpha", "origin": "docs", "activations": 10 },
            { "name": "beta", "origin": "docs", "activations": 5 },
            { "name": "gamma", "origin": "runtime", "activations": 3 }
        ]
    }))
    .expect("a well-formed batch must be accepted");
    assert_eq!(from_run, receipt);
}

#[test]
fn untagged_listings_are_flagged_not_counted() {
    let receipt = dir::report(&[
        listing("alpha", "docs", 10),
        listing("beta", "", 7),
        listing("gamma", "   ", 4),
    ]);

    assert_eq!(receipt["listed"], 3);
    assert_eq!(receipt["tagged"], 1);
    assert_eq!(receipt["untagged"], 2);
    // Untagged activations stay in the denominator and out of the tagged total.
    assert_eq!(receipt["total_activations"], 21);
    assert_eq!(receipt["tagged_activations"], 10);
    assert_eq!(receipt["untagged_activations"], 11);
    assert_eq!(
        receipt["tagged"].as_u64().expect("tagged")
            + receipt["untagged"].as_u64().expect("untagged"),
        receipt["listed"].as_u64().expect("listed")
    );
    assert_eq!(
        receipt["tagged_activations"]
            .as_u64()
            .expect("tagged activations")
            + receipt["untagged_activations"]
                .as_u64()
                .expect("untagged activations"),
        receipt["total_activations"]
            .as_u64()
            .expect("total activations")
    );

    // Only the real origin appears; nothing is filed under an empty origin.
    let origins = receipt["origins"].as_object().expect("origins object");
    assert_eq!(origins.len(), 1);
    assert_eq!(origins["docs"]["listings"], 1);
    assert_eq!(origins["docs"]["activations"], 10);
    assert!(
        !origins.contains_key(""),
        "untagged rows get no origin entry"
    );

    // Both untagged rows are flagged by name, and their rows say not counted.
    assert_eq!(receipt["untagged_listings"], json!(["beta", "gamma"]));
    let rows = receipt["listings"].as_array().expect("listings array");
    assert_eq!(rows[0]["tagged"], true);
    assert_eq!(rows[0]["counted"], true);
    for row in &rows[1..] {
        assert_eq!(row["tagged"], false, "untagged row: {row}");
        assert_eq!(row["counted"], false, "untagged row: {row}");
        assert_eq!(row["origin"], "", "whitespace origin trims to empty: {row}");
    }
}

#[test]
fn empty_directory_is_honest() {
    let receipt = dir::report(&[]);

    assert_eq!(receipt["schema"], dir::SCHEMA);
    assert_eq!(receipt["listed"], 0);
    assert_eq!(receipt["tagged"], 0);
    assert_eq!(receipt["untagged"], 0);
    assert_eq!(receipt["total_activations"], 0);
    assert_eq!(receipt["tagged_activations"], 0);
    assert_eq!(receipt["untagged_activations"], 0);
    assert_eq!(receipt["origins"], json!({}));
    assert_eq!(receipt["untagged_listings"], json!([]));
    assert_eq!(receipt["listings"], json!([]));

    // Missing `listings` and an empty array both decode to the same receipt.
    let from_missing = dir::run(&json!({})).expect("missing listings is an empty batch");
    let from_empty = dir::run(&json!({ "listings": [] })).expect("an empty batch must be accepted");
    assert_eq!(from_missing, receipt);
    assert_eq!(from_empty, receipt);

    // The receipt is a plain JSON value, not a crate-internal type.
    let _: &Value = &receipt;
}
