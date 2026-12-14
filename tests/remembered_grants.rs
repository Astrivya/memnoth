//! HA-38: a remembered grant skips the prompt only on an exact,
//! fresh, unrevoked match below tier 3 — and any deny signal wins.
//!
//! Each test reads the receipt returned by `run`, because the receipt
//! is the contract a caller sees: an exact fresh grant skips, a
//! T3-class call never skips, and a revoked grant never skips.

#[path = "../src/remembered_grants.rs"]
mod remembered_grants;

use remembered_grants::{
    Grant, REASON_EXACT_FRESH_GRANT, REASON_EXPIRED_DENY_WINS, REASON_REVOKED_DENY_WINS,
    REASON_TIER_NEVER_GRANTABLE, SCHEMA, may_skip, run,
};
use serde_json::{Value, json};

fn grant(pattern: &str, tier: u8, expires_at_ms: u64, revoked: bool) -> Grant {
    Grant {
        pattern: pattern.to_string(),
        tier,
        expires_at_ms,
        revoked,
    }
}

fn grant_json(pattern: &str, tier: u8, expires_at_ms: u64, revoked: bool) -> Value {
    json!({
        "pattern": pattern,
        "tier": tier,
        "expires_at_ms": expires_at_ms,
        "revoked": revoked,
    })
}

fn args(grants: Vec<Value>, pattern: &str, tier: u8, now_ms: u64) -> Value {
    json!({
        "pattern": pattern,
        "tier": tier,
        "now_ms": now_ms,
        "grants": grants,
    })
}

/// A fresh grant for the exact pattern at the requested tier skips the
/// prompt; anything less than exact does not.
#[test]
fn exact_fresh_grant_skips_the_prompt() {
    let grants = vec![grant("run_command", 2, 2_000, false)];
    assert!(may_skip(&grants, "run_command", 2, 1_500));
    // Exact means exact: no prefix, suffix, case or tier slack, and the
    // expiry instant itself is already expired.
    assert!(!may_skip(&grants, "run_command_extra", 2, 1_500));
    assert!(!may_skip(&grants, "Run_Command", 2, 1_500));
    assert!(!may_skip(&grants, "run_command", 1, 1_500));
    assert!(!may_skip(&grants, "run_command", 2, 2_000));

    let receipt = run(&args(
        vec![grant_json("run_command", 2, 2_000, false)],
        "run_command",
        2,
        1_500,
    ))
    .expect("an exact fresh grant must receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["may_skip"], json!(true));
    assert_eq!(receipt["skippable"], json!(true));
    assert_eq!(receipt["allowed"], json!(true));
    assert_eq!(receipt["status"], json!("skipped"));
    assert_eq!(receipt["reason_code"], json!(REASON_EXACT_FRESH_GRANT));
    assert_eq!(receipt["pattern"], json!("run_command"));
    assert_eq!(receipt["tier"], json!(2));
    assert_eq!(receipt["now_ms"], json!(1_500_u64));
    assert_eq!(receipt["grant_count"], json!(1));
}

/// A T3-class call prompts every time, whatever grant is stored: no
/// fresh grant, at any tier, can skip it.
#[test]
fn t3_never_skips_even_with_an_exact_fresh_grant() {
    let fresh_t2 = vec![grant("run_command", 2, 9_999, false)];
    assert!(!may_skip(&fresh_t2, "run_command", 3, 1_500));
    let fresh_t3 = vec![grant("run_command", 3, 9_999, false)];
    assert!(!may_skip(&fresh_t3, "run_command", 3, 1_500));
    assert!(!may_skip(&fresh_t3, "run_command", 2, 1_500));

    let receipt = run(&args(
        vec![grant_json("run_command", 2, 9_999, false)],
        "run_command",
        3,
        1_500,
    ))
    .expect("a T3 refusal must still receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["may_skip"], json!(false));
    assert_eq!(receipt["skippable"], json!(false));
    assert_eq!(receipt["allowed"], json!(false));
    assert_eq!(receipt["status"], json!("prompt"));
    assert_eq!(receipt["reason_code"], json!(REASON_TIER_NEVER_GRANTABLE));
    assert_eq!(receipt["pattern"], json!("run_command"));
    assert_eq!(receipt["tier"], json!(3));
    assert_eq!(receipt["now_ms"], json!(1_500_u64));
    assert_eq!(receipt["grant_count"], json!(1));
}

/// A revoked grant never skips, and deny wins: a revoked (or expired)
/// exact-match grant vetoes the skip even beside a fresh grant, in
/// either order.
#[test]
fn revoked_grant_never_skips_and_deny_wins() {
    let revoked = grant("run_command", 2, 9_999, true);
    let fresh = grant("run_command", 2, 9_999, false);
    assert!(!may_skip(
        std::slice::from_ref(&revoked),
        "run_command",
        2,
        1_500
    ));
    assert!(!may_skip(
        &[fresh.clone(), revoked.clone()],
        "run_command",
        2,
        1_500
    ));
    assert!(!may_skip(
        &[revoked, fresh.clone()],
        "run_command",
        2,
        1_500
    ));
    let expired = grant("run_command", 2, 1_000, false);
    assert!(!may_skip(&[expired, fresh], "run_command", 2, 1_500));

    let receipt = run(&args(
        vec![
            grant_json("run_command", 2, 9_999, false),
            grant_json("run_command", 2, 9_999, true),
        ],
        "run_command",
        2,
        1_500,
    ))
    .expect("a revoked refusal must still receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["may_skip"], json!(false));
    assert_eq!(receipt["skippable"], json!(false));
    assert_eq!(receipt["allowed"], json!(false));
    assert_eq!(receipt["status"], json!("prompt"));
    assert_eq!(receipt["reason_code"], json!(REASON_REVOKED_DENY_WINS));
    assert_eq!(receipt["pattern"], json!("run_command"));
    assert_eq!(receipt["tier"], json!(2));
    assert_eq!(receipt["now_ms"], json!(1_500_u64));
    assert_eq!(receipt["grant_count"], json!(2));

    let expired_receipt = run(&args(
        vec![grant_json("run_command", 2, 1_000, false)],
        "run_command",
        2,
        1_500,
    ))
    .expect("an expired refusal must still receipt");
    assert_eq!(expired_receipt["may_skip"], json!(false));
    assert_eq!(expired_receipt["status"], json!("prompt"));
    assert_eq!(
        expired_receipt["reason_code"],
        json!(REASON_EXPIRED_DENY_WINS)
    );
}
