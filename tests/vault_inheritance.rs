//! F10: three guarantees of the vault-inheritance receipt.
//!
//! A transfer whose grace period has passed is allowed; a vetoed one is
//! refused however late the clock reads; and one checked early is refused
//! with the time remaining stated. Every test reads the receipt returned by
//! `run`, because the receipt is the contract a caller actually sees.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once the module is exported from the library, this file
//! can switch to `use memnoth::vault_inheritance::…` without changing a test
//! body.

#[path = "../src/vault_inheritance.rs"]
mod vault_inheritance;

use serde_json::{Value, json};
use vault_inheritance::{
    Decision, GRACE_PERIOD_MS, REASON_GRACE_NOT_PASSED, REASON_GRACE_PASSED, REASON_VETOED, SCHEMA,
    Transfer, inherit, run, run_json,
};

fn sample_transfer(vetoed: bool) -> Transfer {
    Transfer {
        from: "asha".to_string(),
        to: "ben".to_string(),
        at_ms: 1_000_000,
        vetoed,
    }
}

fn args(transfer: &Transfer, now_ms: u64) -> Value {
    json!({
        "transfer": {
            "from": transfer.from,
            "to": transfer.to,
            "at_ms": transfer.at_ms,
            "vetoed": transfer.vetoed,
        },
        "now_ms": now_ms,
    })
}

/// Grace passed, no veto: allowed. The boundary is inclusive — exactly at
/// `at_ms + GRACE_PERIOD_MS` the transfer may take effect.
#[test]
fn grace_passed_allows_inheritance() {
    let transfer = sample_transfer(false);
    let eligible_at = transfer.at_ms + GRACE_PERIOD_MS;

    assert_eq!(inherit(&transfer, eligible_at), Decision::Allowed);
    assert_eq!(inherit(&transfer, eligible_at + 1), Decision::Allowed);

    let receipt = run(&args(&transfer, eligible_at)).expect("grace-passed receipt");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["status"], "allowed");
    assert_eq!(receipt["allowed"], true);
    assert_eq!(receipt["reason_code"], REASON_GRACE_PASSED);
    assert_eq!(receipt["from"], "asha");
    assert_eq!(receipt["to"], "ben");
    assert_eq!(receipt["at_ms"], transfer.at_ms);
    assert_eq!(receipt["vetoed"], false);
    assert_eq!(receipt["now_ms"], eligible_at);
    assert_eq!(receipt["grace_period_ms"], GRACE_PERIOD_MS);
    assert_eq!(receipt["eligible_at_ms"], eligible_at);
    let reason = receipt["reason"].as_str().expect("reason is a string");
    assert!(reason.contains("grace period passed"), "reason: {reason}");
    assert_eq!(inherit(&transfer, eligible_at).reason(), None);

    // The string entry point produces the same receipt as the Value one.
    let receipt_from_string =
        run_json(&args(&transfer, eligible_at).to_string()).expect("string args");
    assert_eq!(receipt_from_string, receipt);
}

/// Vetoed: refused even far past the grace period. Waiting cannot wash a
/// veto out, and the receipt says so.
#[test]
fn veto_refuses_inheritance() {
    let transfer = sample_transfer(true);
    let now_ms = transfer.at_ms + GRACE_PERIOD_MS + 86_400_000;

    let decision = inherit(&transfer, now_ms);
    assert!(!decision.is_allowed());
    assert_eq!(decision.status(), "refused");
    match &decision {
        Decision::Refused(reason) => {
            assert!(reason.contains("vetoed"), "reason: {reason}");
            assert!(reason.contains("asha"), "reason: {reason}");
            assert!(reason.contains("ben"), "reason: {reason}");
            assert_eq!(decision.reason(), Some(reason.as_str()));
        }
        other => panic!("expected a refused decision, got {other:?}"),
    }

    let receipt = run(&args(&transfer, now_ms)).expect("vetoed receipt");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["status"], "refused");
    assert_eq!(receipt["allowed"], false);
    assert_eq!(receipt["reason_code"], REASON_VETOED);
    assert_eq!(receipt["vetoed"], true);
    assert_eq!(receipt["now_ms"], now_ms);
    assert_eq!(receipt["eligible_at_ms"], transfer.at_ms + GRACE_PERIOD_MS);
    let reason = receipt["reason"].as_str().expect("reason is a string");
    assert!(reason.contains("vetoed"), "reason: {reason}");
}

/// Early: refused with the time remaining stated, including one millisecond
/// before eligibility and a reading before the transfer was recorded.
#[test]
fn early_refuses_inheritance() {
    let transfer = sample_transfer(false);
    let eligible_at = transfer.at_ms + GRACE_PERIOD_MS;

    for now_ms in [transfer.at_ms, eligible_at - 1] {
        match inherit(&transfer, now_ms) {
            Decision::Refused(reason) => {
                assert!(
                    reason.contains("grace period has not passed"),
                    "reason: {reason}"
                );
                assert!(
                    reason.contains(&eligible_at.to_string()),
                    "reason must name the eligible reading: {reason}"
                );
            }
            other => panic!("expected a refused decision at {now_ms}, got {other:?}"),
        }
    }

    let now_ms = eligible_at - 1;
    let receipt = run(&args(&transfer, now_ms)).expect("early receipt");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["status"], "refused");
    assert_eq!(receipt["allowed"], false);
    assert_eq!(receipt["reason_code"], REASON_GRACE_NOT_PASSED);
    assert_eq!(receipt["from"], "asha");
    assert_eq!(receipt["to"], "ben");
    assert_eq!(receipt["eligible_at_ms"], eligible_at);
    let reason = receipt["reason"].as_str().expect("reason is a string");
    assert!(
        reason.contains("1 ms remain"),
        "reason must state the time remaining: {reason}"
    );
}
