//! F55 — receipt tests for data trusts.
//!
//! The module is included by path because another change owns the
//! `pub mod data_trusts;` line in `src/lib.rs`. The exact one-line wiring diff
//! is reported separately for the parent session. Each test inspects the
//! receipt JSON returned by `verdict`/`run`, so the receipt itself is what is
//! under test.
//!
//! The three cases pin the contract: two distinct signed and funded
//! organisations are live, a single signer kills naming the signer gap, and
//! two signers with an unfunded pool kill naming the funding gap.

#![allow(dead_code)]

#[path = "../../src/evidence/data_trusts.rs"]
mod data_trusts;

use data_trusts as dt;
use serde_json::{Value, json};

fn charter(org: &str, signed: bool, funded: bool) -> dt::Charter {
    dt::Charter {
        org: org.to_string(),
        signed,
        funded,
    }
}

/// Render a charter in the wire shape [`dt::run`] reads.
fn wire(c: &dt::Charter) -> Value {
    json!({ "org": c.org, "signed": c.signed, "funded": c.funded })
}

#[test]
fn two_signed_and_funded_orgs_are_live() {
    let charters = vec![charter("alpha", true, true), charter("beta", true, true)];

    let receipt = dt::verdict(&charters);
    assert_eq!(receipt["schema"], dt::SCHEMA);
    assert_eq!(receipt["verdict"], "live");
    assert_eq!(receipt["live"], true);
    assert_eq!(receipt["distinct_signed_orgs"], 2);
    assert_eq!(receipt["min_signed_orgs"], dt::MIN_SIGNED_ORGS);
    assert_eq!(receipt["signed_orgs"], json!(["alpha", "beta"]));
    assert_eq!(receipt["pool_funded"], true);
    assert_eq!(receipt["funded_orgs"], json!(["alpha", "beta"]));
    assert!(receipt["reason"].is_null());
    assert_eq!(receipt["gaps"], json!([]));
    assert_eq!(
        receipt["charters"],
        json!([
            { "org": "alpha", "signed": true, "funded": true },
            { "org": "beta", "signed": true, "funded": true },
        ])
    );

    // The CLI-facing entry point returns the identical receipt, whether the
    // charters are nested under `charters`, passed as the bare array, or
    // handed over as a JSON string.
    let rows: Vec<Value> = charters.iter().map(wire).collect();
    let from_run = dt::run(&json!({ "charters": &rows })).expect("a well-formed batch must pass");
    assert_eq!(from_run, receipt);
    let from_array = dt::run(&json!(&rows)).expect("a bare array must pass");
    assert_eq!(from_array, receipt);
    let from_json =
        dt::run_json(&json!({ "charters": &rows }).to_string()).expect("JSON string must pass");
    assert_eq!(from_json, receipt);
}

#[test]
fn one_signer_kills_naming_the_signer_gap() {
    // One signed, funded organisation plus a second organisation that has not
    // signed: the pool is funded, but one distinct signer is not enough.
    let charters = vec![charter("alpha", true, true), charter("beta", false, true)];

    let receipt = dt::verdict(&charters);
    assert_eq!(receipt["schema"], dt::SCHEMA);
    assert_eq!(receipt["verdict"], "kill");
    assert_eq!(receipt["live"], false);
    assert_eq!(receipt["distinct_signed_orgs"], 1);
    assert_eq!(receipt["signed_orgs"], json!(["alpha"]));
    assert_eq!(receipt["pool_funded"], true);
    assert_eq!(receipt["reason"], "insufficient_signers");
    assert_eq!(receipt["reason"], dt::GAP_INSUFFICIENT_SIGNERS);
    assert_eq!(receipt["gaps"], json!(["insufficient_signers"]));

    // The same organisation signing twice is still one distinct signer.
    let duplicate = dt::verdict(&[charter("alpha", true, true), charter("alpha", true, true)]);
    assert_eq!(duplicate["verdict"], "kill");
    assert_eq!(duplicate["distinct_signed_orgs"], 1);
    assert_eq!(duplicate["reason"], "insufficient_signers");

    // Zero signers names both gaps, through `verdict` and through `run`.
    let empty = dt::verdict(&[]);
    assert_eq!(empty["verdict"], "kill");
    assert_eq!(empty["distinct_signed_orgs"], 0);
    assert_eq!(empty["reason"], "insufficient_signers_and_pool_unfunded");
    assert_eq!(
        empty["gaps"],
        json!(["insufficient_signers", "pool_unfunded"])
    );
    let from_run = dt::run(&json!({})).expect("an empty set is a valid kill");
    assert_eq!(from_run, empty);
}

#[test]
fn unfunded_pool_kills_naming_the_funding_gap() {
    // Two distinct organisations sign, but neither funds the pool.
    let charters = vec![charter("alpha", true, false), charter("beta", true, false)];

    let receipt = dt::verdict(&charters);
    assert_eq!(receipt["schema"], dt::SCHEMA);
    assert_eq!(receipt["verdict"], "kill");
    assert_eq!(receipt["live"], false);
    assert_eq!(receipt["distinct_signed_orgs"], 2);
    assert_eq!(receipt["signed_orgs"], json!(["alpha", "beta"]));
    assert_eq!(receipt["pool_funded"], false);
    assert_eq!(receipt["funded_orgs"], json!([]));
    assert_eq!(receipt["reason"], "pool_unfunded");
    assert_eq!(receipt["reason"], dt::GAP_POOL_UNFUNDED);
    assert_eq!(receipt["gaps"], json!(["pool_unfunded"]));

    let rows: Vec<Value> = charters.iter().map(wire).collect();
    let from_run = dt::run(&json!({ "charters": &rows })).expect("a well-formed batch must pass");
    assert_eq!(from_run, receipt);
}
