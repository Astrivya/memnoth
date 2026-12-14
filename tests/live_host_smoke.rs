//! Receipt tests for the live-host smoke core (MC-55).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Every test reads the receipt returned by [`gate`]
//! or [`run`], because the receipt is the contract a caller actually sees.

#[path = "../src/live_host_smoke.rs"]
mod live_host_smoke;

use live_host_smoke::{GATE_ENV, SCHEMA, gate, guard_ok, run};
use serde_json::{Value, json};

fn pair(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// Gate off skips honestly: a missing or wrong gate value is `skipped`
/// with a named reason, and never reads as a pass.
#[test]
fn gate_off_skips_honestly_and_never_passes() {
    let missing = gate(&[]);
    assert_eq!(missing["schema"], json!(SCHEMA));
    assert_eq!(missing["decision"], json!("skipped"));
    assert_eq!(missing["live"], json!(false));
    assert_eq!(missing["allowed"], json!(false));
    assert_eq!(missing["skipped"], json!(true));
    assert_eq!(missing["passed"], json!(false));
    assert_eq!(missing["live_host_spawning"], json!(false));
    assert_eq!(missing["reason_code"], json!("gate_closed_missing_env"));
    assert!(
        missing["reason"]
            .as_str()
            .is_some_and(|text| text.contains(GATE_ENV)),
        "a skip must name the missing gate variable: {missing}"
    );

    let wrong_value = gate(&[pair(GATE_ENV, "0")]);
    assert_eq!(wrong_value["decision"], json!("skipped"));
    assert_eq!(wrong_value["reason_code"], json!("gate_closed_wrong_value"));
    assert_eq!(wrong_value["passed"], json!(false));

    let receipt = run(&json!({ "env": {} })).expect("gate off still produces a receipt");
    assert_eq!(receipt["decision"], json!("skipped"));
    assert_eq!(receipt["passed"], json!(false));
    assert_eq!(receipt["guard_ok"], Value::Null);
}

/// Gate on allows: `MN_HOST_SMOKE=1` opens the gate. Permission is not a
/// pass — the core spawns no host, so `passed` stays false and the receipt
/// says so.
#[test]
fn gate_on_allows_the_live_decision_without_claiming_a_pass() {
    let allowed = gate(&[pair(GATE_ENV, "1")]);
    assert_eq!(allowed["schema"], json!(SCHEMA));
    assert_eq!(allowed["decision"], json!("live"));
    assert_eq!(allowed["live"], json!(true));
    assert_eq!(allowed["allowed"], json!(true));
    assert_eq!(allowed["skipped"], json!(false));
    assert_eq!(allowed["passed"], json!(false));
    assert_eq!(allowed["live_host_spawning"], json!(false));
    assert_eq!(allowed["reason_code"], json!("gate_open"));

    let receipt = run(&json!({
        "env": [[GATE_ENV, "1"]],
        "before_hash": "abc123",
        "after_hash": "abc123",
    }))
    .expect("gate on must produce a receipt");
    assert_eq!(receipt["decision"], json!("live"));
    assert_eq!(receipt["passed"], json!(false));
    assert_eq!(receipt["guard_checked"], json!(true));
    assert_eq!(receipt["guard_ok"], json!(true));
    assert_eq!(receipt["real_home_untouched"], json!(true));
}

/// A changed real-home hash fails the guard: untouched holds exactly when
/// the hashes are equal.
#[test]
fn hash_mismatch_fails_the_home_guard() {
    assert!(guard_ok("abc123", "abc123"));
    assert!(!guard_ok("abc123", "def456"));

    let receipt = run(&json!({
        "env": { GATE_ENV: "1" },
        "before_hash": "abc123",
        "after_hash": "def456",
    }))
    .expect("gate on with mismatched hashes must still produce a receipt");
    assert_eq!(receipt["decision"], json!("live"));
    assert_eq!(receipt["guard_checked"], json!(true));
    assert_eq!(receipt["guard_ok"], json!(false));
    assert_eq!(receipt["real_home_untouched"], json!(false));
    assert_eq!(receipt["passed"], json!(false));
    assert!(
        receipt["guard_reason"]
            .as_str()
            .is_some_and(|text| text.contains("changed")),
        "a failed guard must say why it failed: {receipt}"
    );
}
