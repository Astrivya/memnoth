//! F33 — receipt checks for overnight agent shifts.
//!
//! The module is included by path so these tests grade the same pure core the
//! CLI will dispatch to once `src/overnight_shifts.rs` is declared in
//! `lib.rs`. No I/O, no network — only values and decisions. Every test reads a
//! receipt returned by `run`, because the receipt is the contract a caller sees.

#[path = "../src/overnight_shifts.rs"]
mod overnight_shifts;

use overnight_shifts::{Decision, SCHEMA, merge_allowed, run, run_shift};
use serde_json::json;

/// With no brief a shift takes no action: the decision is `NoBrief` and the
/// receipt reports `acted = false`. A `null` brief is the same as no brief.
#[test]
fn no_brief_means_no_action() {
    assert_eq!(run_shift(None), Decision::NoBrief);
    assert!(!run_shift(None).acts());

    let receipt = run(&json!({ "action": "shift" })).expect("shift receipt without a brief");
    assert_eq!(receipt["kind"], "overnight_shifts");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], "shift");
    assert_eq!(receipt["decision"], "no_brief");
    assert_eq!(receipt["acted"], false);

    let null_brief =
        run(&json!({ "action": "shift", "brief": null })).expect("shift receipt with a null brief");
    assert_eq!(null_brief["decision"], "no_brief");
    assert_eq!(null_brief["acted"], false);
}

/// With a brief a shift acts: the decision is `Act` and the receipt reports
/// `acted = true`. The core only authorizes the act; it does not merge.
#[test]
fn a_brief_means_the_shift_acts() {
    let brief = "shelf candidate patches for morning review";
    assert_eq!(run_shift(Some(brief)), Decision::Act);
    assert!(run_shift(Some(brief)).acts());

    let receipt =
        run(&json!({ "action": "shift", "brief": brief })).expect("shift receipt with a brief");
    assert_eq!(receipt["kind"], "overnight_shifts");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], "shift");
    assert_eq!(receipt["decision"], "act");
    assert_eq!(receipt["acted"], true);
}

/// An overnight merge is always refused, whatever the source: there are zero
/// overnight merges.
#[test]
fn overnight_merge_is_refused() {
    assert!(!merge_allowed("candidate/shift-1"));
    assert!(
        !merge_allowed(""),
        "even an unnamed source cannot merge overnight"
    );
    assert!(
        !merge_allowed("trusted"),
        "no source is ever approved overnight"
    );

    let receipt =
        run(&json!({ "action": "merge", "src": "candidate/shift-1" })).expect("merge receipt");
    assert_eq!(receipt["kind"], "overnight_shifts");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], "merge");
    assert_eq!(receipt["src"], "candidate/shift-1");
    assert_eq!(receipt["allowed"], false);
    assert_eq!(receipt["refused"], true);
}
