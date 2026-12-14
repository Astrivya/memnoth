//! Wave-6 F53 - receipt tests for the white-label agency vault gate.
//!
//! The module is included by path because another change owns the `pub mod`
//! line in `src/lib.rs`. Each test reads the receipt returned by `verdict` or
//! `run`, since the receipt is the contract a caller actually sees.
//!
//! Three cases pin the contract: a positive spread with a normal support load
//! goes live, an excessive support load names its refusal, and an object with
//! no bundle fields kills honestly with no invented numbers.

#![allow(dead_code)]

#[path = "../src/white_label.rs"]
mod white_label;

use serde_json::json;
use white_label::{Bundle, KillReason, MAX_SUPPORT_MULTIPLE, SCHEMA, run, verdict};

fn bundle(revenue: u64, cost: u64, support: u64, baseline: u64) -> Bundle {
    Bundle {
        revenue_micros: revenue,
        cost_micros: cost,
        support_hours: support,
        baseline_hours: baseline,
    }
}

#[test]
fn positive_spread_with_normal_support_load_goes_live() {
    let rows = bundle(1_200, 900, 4, 4);

    let receipt = verdict(&rows);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["verdict"], "live");
    assert_eq!(receipt["live"], true);
    assert!(receipt["reason"].is_null());
    assert_eq!(receipt["spread_micros"], 300);
    assert_eq!(receipt["support_multiple"], 1);
    assert_eq!(receipt["max_support_multiple"], MAX_SUPPORT_MULTIPLE);
    assert_eq!(
        receipt["bundle"],
        json!({
            "revenue_micros": 1_200,
            "cost_micros": 900,
            "support_hours": 4,
            "baseline_hours": 4,
        })
    );

    let args = json!({
        "revenue_micros": 1_200,
        "cost_micros": 900,
        "support_hours": 4,
        "baseline_hours": 4,
    });
    assert_eq!(run(&args).expect("a well-formed bundle passes"), receipt);

    // Support at the permitted multiple is still inside the gate.
    let at_limit = verdict(&bundle(1_200, 900, 8, 4));
    assert_eq!(at_limit["verdict"], "live");
    assert_eq!(at_limit["support_multiple"], 2);
}

#[test]
fn support_load_above_the_baseline_names_the_refusal() {
    let receipt = verdict(&bundle(1_200, 900, 10, 4));

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["verdict"], "kill");
    assert_eq!(receipt["live"], false);
    assert_eq!(
        receipt["reason"],
        KillReason::SupportLoadAboveBaseline.as_str()
    );
    assert_eq!(receipt["spread_micros"], 300);
    assert_eq!(receipt["support_multiple"], 2);

    // A non-positive spread kills under its own named reason, and a zero
    // baseline admits only zero support hours.
    let no_spread = verdict(&bundle(900, 900, 4, 4));
    assert_eq!(no_spread["reason"], KillReason::NonPositiveSpread.as_str());
    assert_eq!(no_spread["spread_micros"], 0);
    let zero_baseline = verdict(&bundle(1_200, 900, 1, 0));
    assert_eq!(
        zero_baseline["reason"],
        KillReason::SupportLoadAboveBaseline.as_str()
    );
    assert!(zero_baseline["support_multiple"].is_null());

    let args = json!({
        "revenue_micros": 1_200,
        "cost_micros": 900,
        "support_hours": 10,
        "baseline_hours": 4,
    });
    assert_eq!(
        run(&args).expect("a killed bundle is still a receipt"),
        receipt
    );

    // A non-integer field is an error, not a silently defaulted input.
    assert!(run(&json!({ "revenue_micros": 1.5, "cost_micros": 1 })).is_err());
}

#[test]
fn an_empty_bundle_kills_honestly_without_invented_numbers() {
    let receipt = run(&json!({})).expect("an empty bundle is a valid kill");

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["verdict"], "kill");
    assert_eq!(receipt["live"], false);
    assert_eq!(receipt["reason"], KillReason::NoBundle.as_str());
    assert!(receipt["spread_micros"].is_null());
    assert!(receipt["support_multiple"].is_null());
    assert_eq!(receipt["max_support_multiple"], MAX_SUPPORT_MULTIPLE);
    assert!(receipt["bundle"].is_null());
    assert!(run(&json!([])).is_err());
}
