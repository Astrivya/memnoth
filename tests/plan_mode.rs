//! Receipt tests for the HA-21 plan-mode workflow core.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once the module is exported from the library, this file
//! can switch to `use memnoth::plan_mode::…` without changing a test body.
//! Every test reads the receipt returned by the functions under test,
//! because the receipt is the contract a caller actually sees.

#[path = "../src/plan_mode.rs"]
mod plan_mode;

use plan_mode::{SCHEMA, enter_plan, may_write, run, transition};
use serde_json::json;

/// `/plan` always lands in read-only Plan: entering from Build (or from
/// Plan, an empty string, or an unknown word) never preserves a writable
/// state, and the write gate agrees with the receipt.
#[test]
fn enter_plan_lands_read_only() {
    let from_build = enter_plan("build");
    assert_eq!(from_build["schema"], json!(SCHEMA));
    assert_eq!(from_build["mode"], json!("plan"));
    assert_eq!(from_build["previous_mode"], json!("build"));
    assert_eq!(from_build["may_write"], json!(false));
    assert_eq!(from_build["read_only"], json!(true));
    assert_eq!(from_build["chat_only"], json!(true));
    assert_eq!(from_build["approved"], json!(false));
    assert_eq!(from_build["transitioned"], json!(true));
    assert!(!may_write("plan"));

    for current in ["plan", "", "anything"] {
        let receipt = enter_plan(current);
        assert_eq!(receipt["mode"], json!("plan"), "from {current:?}");
        assert_eq!(receipt["may_write"], json!(false), "from {current:?}");
        assert_eq!(receipt["read_only"], json!(true), "from {current:?}");
        assert_eq!(receipt["chat_only"], json!(true), "from {current:?}");
    }

    let via_run = run(&json!({ "action": "enter_plan", "current": "build" }))
        .expect("enter_plan receipt via run");
    assert_eq!(via_run["mode"], json!("plan"));
    assert_eq!(via_run["may_write"], json!(false));
    assert_eq!(via_run["read_only"], json!(true));
}

/// Without approval there is no transition: an unapproved Plan -> Build
/// attempt stays in read-only Plan, and the gate still refuses writes.
#[test]
fn unapproved_transition_stays_plan() {
    let receipt = transition("plan", false);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["mode"], json!("plan"));
    assert_eq!(receipt["previous_mode"], json!("plan"));
    assert_eq!(receipt["approved"], json!(false));
    assert_eq!(receipt["transitioned"], json!(false));
    assert_eq!(receipt["may_write"], json!(false));
    assert_eq!(receipt["read_only"], json!(true));
    assert_eq!(receipt["chat_only"], json!(true));
    assert!(!may_write(&receipt["mode"].as_str().expect("mode string")));

    // Already building stays building, approval or not.
    let building = transition("build", false);
    assert_eq!(building["mode"], json!("build"));
    assert_eq!(building["transitioned"], json!(false));

    let via_run = run(&json!({ "action": "transition", "mode": "plan", "approved": false }))
        .expect("unapproved transition receipt via run");
    assert_eq!(via_run["mode"], json!("plan"));
    assert_eq!(via_run["may_write"], json!(false));
}

/// Approval is the whole gate: an approved Plan -> Build transition lands
/// in Build, and `may_write` flips from false to true on the settled mode.
#[test]
fn approved_transition_flips_may_write() {
    assert!(!may_write("plan"), "Plan starts read-only");

    let receipt = transition("plan", true);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["mode"], json!("build"));
    assert_eq!(receipt["previous_mode"], json!("plan"));
    assert_eq!(receipt["approved"], json!(true));
    assert_eq!(receipt["transitioned"], json!(true));
    assert_eq!(receipt["may_write"], json!(true));
    assert_eq!(receipt["read_only"], json!(false));
    assert_eq!(receipt["chat_only"], json!(false));

    let settled = receipt["mode"].as_str().expect("mode string");
    assert!(may_write(settled), "Build may write after approval");
    assert!(may_write("build"));
    assert!(!may_write("plan"), "Plan itself still may not write");

    let via_run = run(&json!({ "action": "transition", "mode": "plan", "approved": true }))
        .expect("approved transition receipt via run");
    assert_eq!(via_run["mode"], json!("build"));
    assert_eq!(via_run["may_write"], json!(true));
}
