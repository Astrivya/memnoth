//! Wave-6 F50 - receipt tests for team memory dividends.
//!
//! The module is included by path because another change owns the `pub mod`
//! line in `src/lib.rs`. Each test inspects the receipt returned by `report`
//! or `run`, since the receipt is the contract a caller actually sees.
//!
//! Three cases pin the contract: behaviour change earns a dividend, deposits
//! without behaviour change name the gaming tripwire, and an empty report
//! names `no_receipts` while keeping its denominators visible.

#![allow(dead_code)]

#[path = "../src/memory_dividends.rs"]
mod memory_dividends;

use memory_dividends::{Dividend, GAMING_TRIPWIRE, NO_RECEIPTS, SCHEMA, report, run, run_json};
use serde_json::{Value, json};

fn dividend(contributor: &str, receipts: u64, behaviour_changes: u64) -> Dividend {
    Dividend {
        contributor: contributor.to_string(),
        receipts,
        behaviour_changes,
    }
}

fn wire(row: &Dividend) -> Value {
    json!({
        "contributor": row.contributor,
        "receipts": row.receipts,
        "behaviour_changes": row.behaviour_changes,
    })
}

#[test]
fn behaviour_change_earns_a_dividend() {
    let rows = vec![dividend("alpha", 4, 2), dividend("beta", 2, 1)];

    let receipt = report(&rows);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["verdict"], "earned");
    assert_eq!(receipt["earned"], true);
    assert!(receipt["reason"].is_null());
    assert_eq!(receipt["gaming_tripwire"], false);
    assert_eq!(receipt["flagged_contributors"], json!([]));
    assert_eq!(receipt["contributors"], 2);
    assert_eq!(receipt["total_receipts"], 6);
    assert_eq!(receipt["total_behaviour_changes"], 3);
    assert_eq!(receipt["rows"][0]["earned"], true);
    assert_eq!(receipt["rows"][0]["gaming_tripwire"], false);

    // The CLI-facing entry point returns the same receipt from a wrapped
    // array, a bare array and a JSON string.
    let rendered: Vec<Value> = rows.iter().map(wire).collect();
    let from_run = run(&json!({ "contributors": &rendered })).expect("a well-formed report passes");
    assert_eq!(from_run, receipt);
    let from_array = run(&json!(&rendered)).expect("a bare array passes");
    assert_eq!(from_array, receipt);
    let from_json =
        run_json(&json!({ "contributors": &rendered }).to_string()).expect("a JSON string passes");
    assert_eq!(from_json, receipt);
}

#[test]
fn deposits_without_behaviour_change_name_the_gaming_tripwire() {
    let rows = vec![dividend("alpha", 5, 0), dividend("beta", 2, 1)];

    let receipt = report(&rows);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["verdict"], "flagged");
    assert_eq!(receipt["earned"], false);
    assert_eq!(receipt["reason"], GAMING_TRIPWIRE);
    assert_eq!(receipt["gaming_tripwire"], true);
    assert_eq!(receipt["flagged_contributors"], json!(["alpha"]));
    assert_eq!(receipt["rows"][0]["earned"], false);
    assert_eq!(receipt["rows"][0]["gaming_tripwire"], true);
    assert_eq!(receipt["rows"][1]["gaming_tripwire"], false);

    let rendered: Vec<Value> = rows.iter().map(wire).collect();
    let from_run = run(&json!({ "contributors": &rendered })).expect("a flagged report is valid");
    assert_eq!(from_run, receipt);

    // A row claiming more changes than deposits is refused, never averaged.
    let impossible = json!({ "contributors": [{
        "contributor": "alpha", "receipts": 1, "behaviour_changes": 2
    }]});
    assert!(run(&impossible).is_err());
    assert!(run(&json!({ "contributors": [{ "receipts": 1 }] })).is_err());
}

#[test]
fn empty_report_names_no_receipts_and_keeps_denominators() {
    let receipt = run(&json!({})).expect("an empty report is a valid receipt");

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["verdict"], "empty");
    assert_eq!(receipt["earned"], false);
    assert_eq!(receipt["reason"], NO_RECEIPTS);
    assert_eq!(receipt["gaming_tripwire"], false);
    assert_eq!(receipt["flagged_contributors"], json!([]));
    assert_eq!(receipt["contributors"], 0);
    assert_eq!(receipt["total_receipts"], 0);
    assert_eq!(receipt["total_behaviour_changes"], 0);
    assert_eq!(receipt["rows"], json!([]));
    assert_eq!(report(&[]), receipt);
    assert_eq!(run(&json!([])).expect("a bare empty array passes"), receipt);
}
