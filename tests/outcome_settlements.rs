//! Wave-6 F51 - receipt tests for the outcome settlement gate.
//!
//! The module is included by path because another change owns the `pub mod`
//! line in `src/lib.rs`. Each test reads the receipt returned by `verdict` or
//! `run`, since the receipt is the contract a caller actually sees.
//!
//! Three cases pin the contract: a voluntary settlement inside the caller's
//! dispute bar goes live, disputes above the bar name their refusal, and an
//! empty slice kills with a null rate rather than a flattering zero.

#![allow(dead_code)]

#[path = "../src/outcome_settlements.rs"]
mod outcome_settlements;

use outcome_settlements::{KillReason, SCHEMA, Settlement, run, run_json, verdict};
use serde_json::{Value, json};

fn settlement(reference: &str, settled: bool, disputed: bool) -> Settlement {
    Settlement {
        reference: reference.to_string(),
        settled,
        disputed,
    }
}

fn wire(row: &Settlement) -> Value {
    json!({
        "reference": row.reference,
        "settled": row.settled,
        "disputed": row.disputed,
    })
}

#[test]
fn voluntary_settlements_inside_the_bar_go_live() {
    let rows = vec![settlement("outcome-a", true, false)];

    let receipt = verdict(&rows, 0);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["verdict"], "live");
    assert_eq!(receipt["live"], true);
    assert!(receipt["reason"].is_null());
    assert_eq!(receipt["rows"], 1);
    assert_eq!(receipt["settlements"], 1);
    assert_eq!(receipt["disputes"], 0);
    assert_eq!(receipt["dispute_rate_permille"], 0);
    assert_eq!(receipt["bar_permille"], 0);

    // A rate exactly at the bar is still inside it.
    let four = vec![
        settlement("a", true, true),
        settlement("b", true, false),
        settlement("c", true, false),
        settlement("d", true, false),
    ];
    let at_bar = verdict(&four, 250);
    assert_eq!(at_bar["verdict"], "live");
    assert_eq!(at_bar["dispute_rate_permille"], 250);

    let rendered: Vec<Value> = rows.iter().map(wire).collect();
    let args = json!({ "bar_permille": 0, "settlements": &rendered });
    assert_eq!(run(&args).expect("a well-formed gate passes"), receipt);
    assert_eq!(
        run_json(&args.to_string()).expect("a JSON string passes"),
        receipt
    );
}

#[test]
fn disputes_above_the_bar_name_the_refusal() {
    let rows = vec![settlement("a", true, true), settlement("b", true, false)];

    let receipt = verdict(&rows, 100);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["verdict"], "kill");
    assert_eq!(receipt["live"], false);
    assert_eq!(receipt["reason"], KillReason::DisputeRateAboveBar.as_str());
    assert_eq!(receipt["dispute_rate_permille"], 500);
    assert_eq!(receipt["bar_permille"], 100);

    // Rows but no voluntary settlement kill under a different named reason.
    let unsettled = verdict(&[settlement("a", false, false)], 1_000);
    assert_eq!(
        unsettled["reason"],
        KillReason::NoVoluntarySettlements.as_str()
    );
    assert_eq!(unsettled["dispute_rate_permille"], 0);

    let rendered: Vec<Value> = rows.iter().map(wire).collect();
    let args = json!({ "bar_permille": 100, "settlements": &rendered });
    assert_eq!(
        run(&args).expect("a killed gate is still a receipt"),
        receipt
    );

    // A bar the caller never supplied is an error, not an invented tolerance.
    assert!(run(&json!({ "settlements": &rendered })).is_err());
    assert!(run(&json!({ "bar_permille": 0, "settlements": [{ "settled": true }] })).is_err());
}

#[test]
fn no_rows_kills_honestly_with_a_null_rate() {
    let receipt = run(&json!({ "bar_permille": 0 })).expect("an empty slice is a valid kill");

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["verdict"], "kill");
    assert_eq!(receipt["live"], false);
    assert_eq!(receipt["reason"], KillReason::NoRows.as_str());
    assert_eq!(receipt["rows"], 0);
    assert_eq!(receipt["settlements"], 0);
    assert_eq!(receipt["disputes"], 0);
    assert!(receipt["dispute_rate_permille"].is_null());
    assert_eq!(receipt["settlement_rows"], json!([]));
    assert_eq!(verdict(&[], 0), receipt);
}
