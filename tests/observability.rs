//! Focused receipt tests for the standalone observability module (F121).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `observability` is exported from the library, this
//! file can switch to `use memnoth::observability::…` without changing a test
//! body. Every test reads the receipt returned by `run`, because the receipt
//! is the contract a caller actually sees.

#[path = "../src/observability.rs"]
mod observability;

use observability::{SCHEMA, budget, redact, run};
use serde_json::{Value, json};

fn approx(value: &Value, field: &str, expected: f64) {
    let actual = value[field]
        .as_f64()
        .unwrap_or_else(|| panic!("`{field}` must be a number, got {}", value[field]));
    assert!(
        (actual - expected).abs() < 1e-12,
        "`{field}` is {actual}, expected {expected}"
    );
}

/// The budget is computed over the supplied denominator: 5 failures in 1000
/// requests is a 0.005 error rate, half of the 1% target, with 5 of the 10
/// allowed failures still remaining. An exhausted budget and an over-limit
/// explicit rate-limit pair both read as rate limited.
#[test]
fn budget_is_computed_with_its_denominator() {
    let direct = budget(1000, 5);
    assert_eq!(direct["schema"], json!(SCHEMA));
    assert_eq!(direct["total"], json!(1000));
    assert_eq!(direct["denominator"], json!(1000));
    assert_eq!(direct["failures"], json!(5));
    approx(&direct, "error_rate", 0.005);
    approx(&direct, "slo_target_error_rate", 0.01);
    assert_eq!(direct["allowed_failures"], json!(10));
    assert_eq!(direct["budget_remaining"], json!(5));
    assert_eq!(direct["budget_overrun"], json!(0));
    approx(&direct, "budget_remaining_fraction", 0.5);
    approx(&direct, "budget_consumed_fraction", 0.5);
    assert_eq!(direct["status"], json!("within_budget"));
    assert_eq!(direct["rate_limited"], json!(false));

    let receipt =
        run(&json!({ "total": 1000, "failures": 5 })).expect("known counts must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["denominator"], json!(1000));
    approx(&receipt, "error_rate", 0.005);
    assert_eq!(receipt["budget_remaining"], json!(5));
    assert_eq!(receipt["status"], json!("within_budget"));

    // Five failures in 100 requests spend past the single allowed failure:
    // the budget is exhausted and the advisory is to shed load.
    let exhausted = run(&json!({ "total": 100, "failures": 5 }))
        .expect("exhausted counts must produce a receipt");
    assert_eq!(exhausted["allowed_failures"], json!(1));
    assert_eq!(exhausted["budget_remaining"], json!(0));
    assert_eq!(exhausted["budget_overrun"], json!(4));
    assert_eq!(exhausted["status"], json!("over_budget"));
    assert_eq!(exhausted["rate_limited"], json!(true));

    // An explicit requests/rate_limit pair is stated as supplied, with no
    // window invented around it.
    let limited = run(&json!({
        "total": 1000,
        "failures": 5,
        "requests": 110,
        "rate_limit": 100
    }))
    .expect("a rate-limit pair must produce a receipt");
    assert_eq!(limited["requests"], json!(110));
    assert_eq!(limited["rate_limit"], json!(100));
    assert_eq!(limited["requests_remaining"], json!(0));
    assert_eq!(limited["rate_limited"], json!(true));
}

/// Redaction removes the absolute path and the host before anything is
/// echoed: no drive, no user directory, no Unix home prefix and no host name
/// survives, in the direct `redact` output or in a `run` receipt. Relative
/// paths are preserved.
#[test]
fn redaction_removes_absolute_paths_and_hosts() {
    let raw = "failed at C:\\Users\\alice\\project\\src\\main.rs \
               on build-server-01 (/home/alice/project/logs/app.log) \
               for alice@example.internal; see src/lib.rs";
    let redacted = redact(raw);
    assert!(!redacted.contains("C:"), "drive leaked: {redacted}");
    assert!(!redacted.contains("Users"), "directory leaked: {redacted}");
    assert!(!redacted.contains("alice"), "user leaked: {redacted}");
    assert!(
        !redacted.contains("/home"),
        "home prefix leaked: {redacted}"
    );
    assert!(
        !redacted.contains("build-server-01"),
        "host leaked: {redacted}"
    );
    assert!(
        !redacted.contains("example.internal"),
        "host leaked: {redacted}"
    );
    assert!(
        redacted.contains("<workspace>/main.rs"),
        "workspace-relative id missing: {redacted}"
    );
    assert!(
        redacted.contains("<workspace>/app.log"),
        "workspace-relative id missing: {redacted}"
    );
    assert!(
        redacted.contains("<redacted-host>"),
        "host placeholder missing: {redacted}"
    );
    assert!(
        redacted.contains("src/lib.rs"),
        "relative path must survive: {redacted}"
    );

    let receipt = run(&json!({
        "total": 1000,
        "failures": 5,
        "message": raw
    }))
    .expect("a message must produce a receipt");
    assert_eq!(receipt["message_redacted"], json!(redacted));
    let serialized = receipt.to_string();
    assert!(
        !serialized.contains("alice") && !serialized.contains("/home"),
        "receipt leaked the raw message: {serialized}"
    );
}

/// An unknown total is reported honestly: with no denominator the receipt
/// claims no error rate and no remaining budget — `null` fields and an
/// `unknown` status — instead of inventing a `0%` rate. A direct
/// `budget(0, …)` says the same for a zero denominator.
#[test]
fn unknown_total_is_reported_honestly() {
    let direct = budget(0, 3);
    assert_eq!(direct["denominator"], json!(0));
    assert_eq!(direct["total_known"], json!(false));
    assert_eq!(direct["error_rate"], Value::Null);
    assert_eq!(direct["budget_remaining"], Value::Null);
    assert_eq!(direct["allowed_failures"], Value::Null);
    assert_eq!(direct["status"], json!("unknown"));
    assert_eq!(direct["rate_limited"], Value::Null);

    let receipt =
        run(&json!({ "failures": 3 })).expect("missing total must still produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["total"], Value::Null);
    assert_eq!(receipt["denominator"], Value::Null);
    assert_eq!(receipt["total_known"], json!(false));
    assert_eq!(receipt["failures"], json!(3));
    assert_eq!(receipt["error_rate"], Value::Null);
    assert_eq!(receipt["budget_remaining"], Value::Null);
    assert_eq!(receipt["budget_remaining_fraction"], Value::Null);
    assert_eq!(receipt["status"], json!("unknown"));
    assert_eq!(receipt["rate_limited"], Value::Null);
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("unknown total")),
        "an unknown total must say why no rate is reported: {receipt}"
    );
}
