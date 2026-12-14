//! P0-13 — receipt checks for the shelf-vs-wire diff.
//!
//! The module is included by path so these tests grade the same pure
//! core the CLI will dispatch to once `src/shelf_diff.rs` is declared
//! in `lib.rs`. No I/O, no network — only caller-supplied (key, value)
//! pairs. Every test reads the receipt returned by `diff` (and its
//! `run` twin), because the receipt is the contract a gate sees.

#[path = "../src/shelf_diff.rs"]
mod shelf_diff;

use serde_json::json;
use shelf_diff::{diff, run};

fn pairs(entries: &[(&str, &str)]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

/// Identical sets are clean — order does not matter, only the pairs.
#[test]
fn identical_sets_are_clean() {
    let shelf = pairs(&[("beta", "b-1"), ("alpha", "a-1"), ("gamma", "g-1")]);
    let wire = pairs(&[("gamma", "g-1"), ("alpha", "a-1"), ("beta", "b-1")]);

    let receipt = diff(&shelf, &wire);
    assert_eq!(receipt["kind"], "shelf_diff");
    assert_eq!(receipt["schema"], json!(shelf_diff::SCHEMA));
    assert_eq!(receipt["clean"], true);
    assert_eq!(receipt["checked"], 3);
    assert_eq!(receipt["shelf_count"], 3);
    assert_eq!(receipt["wire_count"], 3);
    assert_eq!(receipt["diff_count"], 0);
    assert_eq!(receipt["missing_in_wire"], json!([]));
    assert_eq!(receipt["missing_in_shelf"], json!([]));
    assert_eq!(receipt["value_mismatch"], json!([]));

    let via_run = run(&json!({
        "shelf": [["beta", "b-1"], ["alpha", "a-1"], ["gamma", "g-1"]],
        "wire": { "gamma": "g-1", "alpha": "a-1", "beta": "b-1" }
    }))
    .expect("identical sets must produce a clean receipt");
    assert_eq!(via_run, receipt);
}

/// A key whose value differs is named under `value_mismatch` with both
/// values; matching keys are not named, and the receipt is not clean.
#[test]
fn mismatched_values_are_named() {
    let shelf = pairs(&[("delta", "d-shelf"), ("alpha", "a-1"), ("beta", "b-shelf")]);
    let wire = pairs(&[("beta", "b-wire"), ("alpha", "a-1"), ("delta", "d-wire")]);

    let receipt = diff(&shelf, &wire);
    assert_eq!(receipt["clean"], false);
    assert_eq!(receipt["checked"], 3);
    assert_eq!(receipt["diff_count"], 2);
    assert_eq!(receipt["missing_in_wire"], json!([]));
    assert_eq!(receipt["missing_in_shelf"], json!([]));
    assert_eq!(
        receipt["value_mismatch"],
        json!([
            { "key": "beta", "shelf": "b-shelf", "wire": "b-wire" },
            { "key": "delta", "shelf": "d-shelf", "wire": "d-wire" }
        ]),
        "mismatched keys are named sorted by key, with both values"
    );

    let via_run = run(&json!({
        "shelf": [
            { "key": "delta", "value": "d-shelf" },
            { "key": "alpha", "value": "a-1" },
            { "key": "beta", "value": "b-shelf" }
        ],
        "wire": [["beta", "b-wire"], ["alpha", "a-1"], ["delta", "d-wire"]]
    }))
    .expect("a mismatch must still produce a receipt");
    assert_eq!(via_run, receipt);
}

/// Keys present on only one side are named in both directions: a
/// shelf-only key is `missing_in_wire`, a wire-only key is
/// `missing_in_shelf`, and neither reads as clean.
#[test]
fn one_sided_keys_are_named_both_ways() {
    let shelf = pairs(&[("shelf_only", "s-1"), ("shared", "k-1")]);
    let wire = pairs(&[("shared", "k-1"), ("wire_only", "w-1")]);

    let receipt = diff(&shelf, &wire);
    assert_eq!(receipt["clean"], false);
    assert_eq!(receipt["checked"], 3);
    assert_eq!(receipt["shelf_count"], 2);
    assert_eq!(receipt["wire_count"], 2);
    assert_eq!(receipt["diff_count"], 2);
    assert_eq!(receipt["missing_in_wire"], json!(["shelf_only"]));
    assert_eq!(receipt["missing_in_shelf"], json!(["wire_only"]));
    assert_eq!(receipt["value_mismatch"], json!([]));

    let via_run = run(&json!({
        "shelf": [["shelf_only", "s-1"], ["shared", "k-1"]],
        "wire": [["shared", "k-1"], ["wire_only", "w-1"]]
    }))
    .expect("one-sided keys must still produce a receipt");
    assert_eq!(via_run, receipt);
}
