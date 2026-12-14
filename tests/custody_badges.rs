//! MC-44 — receipt checks for custody badges.
//!
//! Pure, in-process checks: no network, no model, no filesystem. The
//! module is included by path so this test needs no `lib.rs` wiring;
//! the exact one-line wiring diff is reported separately for the
//! parent session. Every test reads the receipt returned by `run`
//! (or built by `badge`), because the receipt is the contract a
//! caller actually sees.

#[path = "../src/custody_badges.rs"]
mod custody_badges;

use custody_badges::{Entry, SCHEMA, badge, run};
use serde_json::json;

fn entry(name: &str, env_key: &str, keyed: bool) -> Entry {
    Entry {
        name: name.to_string(),
        env_key: env_key.to_string(),
        keyed,
    }
}

/// A keyed entry with a non-blank `env_key` badges `keyed`, through
/// both `badge` and the `run` receipt.
#[test]
fn receipt_keyed_badge() {
    let keyed_badge = badge(&entry("service-api-key", "SERVICE_API_KEY", true));
    assert_eq!(keyed_badge["name"], json!("service-api-key"));
    assert_eq!(keyed_badge["env_key"], json!("SERVICE_API_KEY"));
    assert_eq!(keyed_badge["badge"], json!("keyed"));
    assert_eq!(keyed_badge["status"], json!("keyed"));
    assert_eq!(keyed_badge["keyed"], json!(true));
    assert_eq!(keyed_badge["values_reported"], json!(false));

    // Surrounding whitespace does not unkey a named variable.
    let padded = badge(&entry("service-api-key", "  SERVICE_API_KEY  ", true));
    assert_eq!(padded["badge"], json!("keyed"));
    assert_eq!(padded["env_key"], json!("SERVICE_API_KEY"));

    let receipt = run(&json!({
        "entries": [
            { "name": "service-api-key", "env_key": "SERVICE_API_KEY", "keyed": true },
        ],
    }))
    .expect("keyed receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["badges"], json!([keyed_badge]));
    assert_eq!(receipt["count"], json!(1_u64));
    assert_eq!(receipt["keyed_count"], json!(1_u64));
    assert_eq!(receipt["blocked_count"], json!(0_u64));
    assert_eq!(receipt["values_reported"], json!(false));
}

/// An unkeyed entry — or a keyed claim with a blank `env_key` — badges
/// `blocked-until-keyed`, still named, never keyed.
#[test]
fn receipt_unkeyed_blocked_named() {
    let unkeyed = badge(&entry("service-api-key", "SERVICE_API_KEY", false));
    assert_eq!(unkeyed["badge"], json!("blocked-until-keyed"));
    assert_eq!(unkeyed["status"], json!("blocked-until-keyed"));
    assert_eq!(unkeyed["name"], json!("service-api-key"));
    assert_eq!(unkeyed["env_key"], json!("SERVICE_API_KEY"));
    assert_eq!(unkeyed["keyed"], json!(false));

    let blank_key = badge(&entry("service-api-key", "   ", true));
    assert_eq!(blank_key["badge"], json!("blocked-until-keyed"));
    assert_eq!(blank_key["name"], json!("service-api-key"));
    assert_eq!(blank_key["env_key"], json!(""));
    assert_eq!(blank_key["keyed"], json!(false));

    let receipt = run(&json!({
        "entries": [
            { "name": "service-api-key", "env_key": "SERVICE_API_KEY", "keyed": false },
            { "name": "standby-token", "env_key": "  ", "keyed": true },
        ],
    }))
    .expect("blocked receipt");
    assert_eq!(receipt["count"], json!(2_u64));
    assert_eq!(receipt["keyed_count"], json!(0_u64));
    assert_eq!(receipt["blocked_count"], json!(2_u64));
    assert_eq!(receipt["badges"][0]["name"], json!("service-api-key"));
    assert_eq!(receipt["badges"][0]["badge"], json!("blocked-until-keyed"));
    assert_eq!(receipt["badges"][1]["name"], json!("standby-token"));
    assert_eq!(receipt["badges"][1]["badge"], json!("blocked-until-keyed"));

    // Blocked rows stay visible by name in the rendered receipt.
    let rendered = receipt.to_string();
    assert!(rendered.contains("service-api-key"), "{rendered}");
    assert!(rendered.contains("standby-token"), "{rendered}");
    assert!(rendered.contains("SERVICE_API_KEY"), "{rendered}");
}

/// A literal `NAME=value` in `env_key` is refused by entry and
/// variable name, and the value after the `=` is echoed nowhere —
/// not in the direct badge, not in the `run` error.
#[test]
fn receipt_literal_value_refused_by_name_without_echoing_value() {
    let secret_value = "sk-live-CUSTODY-BADGE-VALUE-4d2a-do-not-emit";
    let literal = format!("SERVICE_API_KEY={secret_value}");
    let suspect = entry("service-api-key", &literal, true);

    let blocked = badge(&suspect);
    assert_eq!(blocked["badge"], json!("blocked-until-keyed"));
    assert_eq!(blocked["name"], json!("service-api-key"));
    assert_eq!(blocked["env_key"], json!("SERVICE_API_KEY"));
    assert_eq!(blocked["keyed"], json!(false));
    assert!(
        !blocked.to_string().contains(secret_value),
        "a badge must never echo a literal value"
    );

    let refused = run(&json!({
        "entries": [
            { "name": "service-api-key", "env_key": literal, "keyed": true },
        ],
    }))
    .expect_err("a literal env_key value must be refused");
    let message = refused.to_string();
    assert!(
        message.contains("service-api-key"),
        "refusal names the entry: {message}"
    );
    assert!(
        message.contains("SERVICE_API_KEY"),
        "refusal names the env key: {message}"
    );
    assert!(
        !message.contains(secret_value),
        "refusal must not echo the literal value: {message}"
    );
}
