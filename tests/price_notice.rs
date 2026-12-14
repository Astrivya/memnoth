//! F163 receipt tests for the pricing policy pack notice core.
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `price_notice` is exported from the library,
//! this file can switch to `use memnoth::price_notice::…` without changing
//! a test body. Every test reads the receipt returned by `run` and by
//! `check`, because the receipt is the contract a caller actually sees.

#[path = "../src/price_notice.rs"]
mod price_notice;

use price_notice::{Change, REQUIRED_NOTICE_MS, SCHEMA, check, run};
use serde_json::json;

const DAY_MS: u64 = 86_400_000;
const ANNOUNCED_AT_MS: u64 = 1_700_000_000_000;

/// Exactly 90 days of notice with grandfathering is compliant.
#[test]
fn ninety_days_with_grandfathering_is_compliant() {
    let change = Change {
        announced_at_ms: ANNOUNCED_AT_MS,
        effective_at_ms: ANNOUNCED_AT_MS + REQUIRED_NOTICE_MS,
        grandfathers_existing: true,
    };
    assert_eq!(REQUIRED_NOTICE_MS, 7_776_000_000);

    let receipt = check(&change);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("compliant"));
    assert_eq!(receipt["compliant"], json!(true));
    assert_eq!(receipt["announced_at_ms"], json!(ANNOUNCED_AT_MS));
    assert_eq!(
        receipt["effective_at_ms"],
        json!(ANNOUNCED_AT_MS + REQUIRED_NOTICE_MS)
    );
    assert_eq!(receipt["grandfathers_existing"], json!(true));
    assert_eq!(receipt["notice_ms"], json!(7_776_000_000_i64));
    assert_eq!(receipt["notice_days"], json!(90));
    assert_eq!(receipt["required_notice_ms"], json!(7_776_000_000_u64));
    assert_eq!(receipt["required_notice_days"], json!(90));
    assert_eq!(receipt["shortfall_ms"], json!(0));
    assert_eq!(receipt["shortfall_days"], json!(0));
    assert_eq!(receipt["violation_codes"], json!([]));
    assert_eq!(receipt["violations"], json!([]));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("90 days")),
        "a compliant receipt must state the measured notice period"
    );

    let via_run = run(&json!({
        "announced_at_ms": ANNOUNCED_AT_MS,
        "effective_at_ms": ANNOUNCED_AT_MS + REQUIRED_NOTICE_MS,
        "grandfathers_existing": true,
    }))
    .expect("90 days with grandfathering must produce a receipt");
    assert_eq!(via_run, receipt);

    let nested = run(&json!({
        "change": {
            "announced_at_ms": ANNOUNCED_AT_MS,
            "effective_at_ms": ANNOUNCED_AT_MS + REQUIRED_NOTICE_MS,
            "grandfathers_existing": true,
        }
    }))
    .expect("nested change must produce a receipt");
    assert_eq!(nested, receipt);
}

/// 89 days of notice is named as a short-notice violation with the gap.
#[test]
fn eighty_nine_days_is_named_short() {
    let effective_at_ms = ANNOUNCED_AT_MS + 89 * DAY_MS;
    let change = Change {
        announced_at_ms: ANNOUNCED_AT_MS,
        effective_at_ms,
        grandfathers_existing: true,
    };

    let receipt = check(&change);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("violation"));
    assert_eq!(receipt["compliant"], json!(false));
    assert_eq!(receipt["notice_days"], json!(89));
    assert_eq!(receipt["required_notice_days"], json!(90));
    assert_eq!(receipt["shortfall_days"], json!(1));
    assert_eq!(receipt["shortfall_ms"], json!(DAY_MS));
    assert_eq!(receipt["violation_codes"], json!(["short_notice"]));
    let violations = receipt["violations"]
        .as_array()
        .expect("violations is an array");
    assert_eq!(violations.len(), 1);
    let named = violations[0].as_str().expect("violation is a string");
    assert!(named.contains("short_notice"), "violation named: {named}");
    assert!(named.contains("89 days"), "exact gap named: {named}");
    assert!(named.contains("90-day"), "required minimum named: {named}");
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("89 days")),
        "the reason must carry the exact gap"
    );

    let via_run = run(&json!({
        "announced_at_ms": ANNOUNCED_AT_MS,
        "effective_at_ms": effective_at_ms,
        "grandfathers_existing": true,
    }))
    .expect("short notice must still produce a receipt");
    assert_eq!(via_run, receipt);
}

/// A full notice period without grandfathering is still a violation.
#[test]
fn no_grandfathering_is_named() {
    let change = Change {
        announced_at_ms: ANNOUNCED_AT_MS,
        effective_at_ms: ANNOUNCED_AT_MS + REQUIRED_NOTICE_MS,
        grandfathers_existing: false,
    };

    let receipt = check(&change);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("violation"));
    assert_eq!(receipt["compliant"], json!(false));
    assert_eq!(receipt["notice_days"], json!(90));
    assert_eq!(receipt["shortfall_days"], json!(0));
    assert_eq!(receipt["grandfathers_existing"], json!(false));
    assert_eq!(receipt["violation_codes"], json!(["no_grandfathering"]));
    let violations = receipt["violations"]
        .as_array()
        .expect("violations is an array");
    assert_eq!(violations.len(), 1);
    let named = violations[0].as_str().expect("violation is a string");
    assert!(
        named.contains("no_grandfathering"),
        "violation named: {named}"
    );
    assert!(
        named.contains("grandfather existing customers"),
        "violation explained: {named}"
    );
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("no_grandfathering")),
        "the reason must name the missing grandfathering"
    );

    let via_run = run(&json!({
        "announced_at_ms": ANNOUNCED_AT_MS,
        "effective_at_ms": ANNOUNCED_AT_MS + REQUIRED_NOTICE_MS,
        "grandfathers_existing": false,
    }))
    .expect("missing grandfathering must still produce a receipt");
    assert_eq!(via_run, receipt);
}
