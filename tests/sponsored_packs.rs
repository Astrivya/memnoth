//! Receipt tests for the sponsored verified packs gate (F56).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `sponsored_packs` is exported from the
//! library, this file can switch to `use memnoth::sponsored_packs::…`
//! without changing a test body. Every test reads the receipt returned
//! by `run`, because the receipt is the contract a caller actually sees.

#[path = "../src/sponsored_packs.rs"]
mod sponsored_packs;

use serde_json::{Value, json};
use sponsored_packs::{Cohort, SCHEMA, run, verdict};

fn cohort(pack: &str, prepaid: bool, settled: bool) -> Cohort {
    Cohort {
        pack: pack.to_owned(),
        prepaid,
        settled,
    }
}

/// A prepaid and settled cohort makes the lane live.
#[test]
fn prepaid_and_settled_cohort_is_live() {
    let cohorts = vec![cohort("alpha-pack", true, true)];
    assert_eq!(verdict(&cohorts)["verdict"], json!("Live"));

    let receipt = run(&json!({
        "cohorts": [
            { "pack": "alpha-pack", "prepaid": true, "settled": true }
        ]
    }))
    .expect("prepaid and settled cohort must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("Live"));
    assert_eq!(receipt["live"], json!(true));
    assert_eq!(receipt["gap"], Value::Null);
    assert_eq!(receipt["cohorts"], json!(1));
    assert_eq!(receipt["prepaid"], json!(1));
    assert_eq!(receipt["prepaid_settled"], json!(1));
    assert_eq!(receipt["prepaid_unsettled"], json!(0));
    assert_eq!(receipt["settled_prepaid_packs"], json!(["alpha-pack"]));
}

/// Prepaid but not settled does not count: the lane kills and names the gap.
#[test]
fn prepaid_unsettled_cohort_kills() {
    let receipt = run(&json!({
        "cohorts": [
            { "pack": "alpha-pack", "prepaid": true, "settled": false },
            { "pack": "beta-pack", "prepaid": false, "settled": true }
        ]
    }))
    .expect("prepaid unsettled cohort must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("Kill"));
    assert_eq!(receipt["live"], json!(false));
    assert_eq!(receipt["gap"], json!("prepaid_not_settled"));
    assert_eq!(receipt["prepaid_settled"], json!(0));
    assert_eq!(receipt["prepaid_unsettled"], json!(1));
    assert_eq!(receipt["settled_prepaid_packs"], json!([]));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("prepaid-not-settled does not count")),
        "a kill must name why prepaid-not-settled does not count"
    );
}

/// No cohorts at all: the lane kills and names the missing prepaid cohort.
#[test]
fn no_cohorts_kills() {
    let receipt =
        run(&json!({ "cohorts": [] })).expect("an empty cohort set must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("Kill"));
    assert_eq!(receipt["live"], json!(false));
    assert_eq!(receipt["gap"], json!("no_prepaid_cohort"));
    assert_eq!(receipt["cohorts"], json!(0));
    assert_eq!(receipt["prepaid"], json!(0));
    assert_eq!(receipt["prepaid_settled"], json!(0));
    assert_eq!(receipt["prepaid_unsettled"], json!(0));
}
