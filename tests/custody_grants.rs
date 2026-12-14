//! Wave-6 F98 — three receipt tests for the local custody drift board.
//!
//! Pass: pinned and observed digests agree or drift, and the receipt
//! reports active versus suspended grants by name with no secret value.
//! Named refusal: a grant carrying a literal secret field is refused by
//! grant and field name, echoing no value. Honest empty: no grants yields
//! an empty board with zero counts and no health claim.
//!
//! Pure, in-process checks: no keyring, network, model or filesystem. The
//! module is included by path so this test compiles with plain
//! `rustc --test`; the one-line `lib.rs` wiring is reported separately.

#[path = "../src/custody_grants.rs"]
mod custody_grants;

use custody_grants::{SCHEMA, run};
use serde_json::json;

#[test]
fn pass_reports_active_and_drift_suspended_grants_by_name() {
    let receipt = run(&json!({
        "grants": [
            { "name": "tool-a", "secret": "TOOL_A", "pinned": "d1", "observed": "d1" },
            { "name": "tool-b", "secret": "TOOL_B", "pinned": "d2", "observed": "d9" },
        ],
    }))
    .expect("pass receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["count"], json!(2));
    assert_eq!(receipt["active_count"], json!(1));
    assert_eq!(receipt["suspended_count"], json!(1));
    assert_eq!(receipt["central_secrets"], json!(0));
    assert_eq!(receipt["values_reported"], json!(false));
    assert_eq!(receipt["grants"][0]["name"], json!("tool-a"));
    assert_eq!(receipt["grants"][0]["status"], json!("active"));
    assert_eq!(receipt["grants"][0]["drifted"], json!(false));
    assert_eq!(receipt["grants"][1]["name"], json!("tool-b"));
    assert_eq!(receipt["grants"][1]["status"], json!("suspended"));
    assert_eq!(receipt["grants"][1]["drifted"], json!(true));
}

#[test]
fn named_refusal_rejects_literal_secret_field_without_echoing_value() {
    let literal = "literal-secret-value-do-not-emit-7c11";
    let refused = run(&json!({
        "grants": [
            { "name": "tool-a", "secret": "TOOL_A", "value": literal },
        ],
    }))
    .expect_err("a literal secret field must be refused");
    let message = refused.to_string();

    assert!(
        message.contains("tool-a"),
        "refusal names the grant: {message}"
    );
    assert!(
        message.contains("value"),
        "refusal names the field: {message}"
    );
    assert!(
        !message.contains(literal),
        "refusal must not echo the literal value: {message}"
    );
}

#[test]
fn honest_empty_reports_zero_counts_and_no_health_claim() {
    let receipt = run(&json!({"grants": []})).expect("empty receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["grants"], json!([]));
    assert_eq!(receipt["count"], json!(0));
    assert_eq!(receipt["active_count"], json!(0));
    assert_eq!(receipt["suspended_count"], json!(0));
    assert_eq!(receipt["central_secrets"], json!(0));
    assert_eq!(receipt["empty"], json!(true));
}
