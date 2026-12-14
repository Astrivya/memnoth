//! Focused receipt tests for the hosted capability receipt (MC-50).
//!
//! The module is included by path so this suite compiles and runs standalone
//! before the library wiring lands. Meter amounts here are arbitrary inputs:
//! the receipt must follow whatever definition it is given.

#[path = "../src/capability_receipt.rs"]
mod capability_receipt;

use capability_receipt::{MeterDef, SCHEMA, receipt, run};
use serde_json::{Value, json};

fn meter() -> MeterDef {
    MeterDef {
        per_call_micros: 41,
        unit: "micros_per_call".to_string(),
    }
}

/// A charge equal to the meter definition, with scopes present, is capable.
#[test]
fn matching_meter_is_capability_ok() {
    let scopes = vec!["hosted:call".to_string()];
    let value = receipt(&scopes, &meter(), 41);
    assert_eq!(value["schema"], json!(SCHEMA));
    assert_eq!(value["capability_ok"], json!(true));
    assert_eq!(value["token_scopes"], json!(["hosted:call"]));
    assert_eq!(value["charged_micros"], json!(41));
    assert_eq!(value["per_call_micros"], json!(41));
    assert_eq!(value["unit"], json!("micros_per_call"));
    assert_eq!(value["mismatch"], Value::Null);
    assert_eq!(value["mismatches"], json!([]));

    // Through `run`, a token secret in the input must never reach the receipt.
    let via_run = run(&json!({
        "token_scopes": ["hosted:call"],
        "per_call_micros": 41,
        "unit": "micros_per_call",
        "charged_micros": 41,
        "token_secret": "do-not-echo-this",
    }))
    .expect("matching input must produce a receipt");
    assert_eq!(via_run["capability_ok"], json!(true));
    assert!(via_run.get("token_secret").is_none());
    assert!(via_run.get("token").is_none());
    assert!(
        !via_run.to_string().contains("do-not-echo-this"),
        "the token secret must never appear in a receipt"
    );
}

/// A charge that differs from the meter definition is refused by name.
#[test]
fn charge_mismatch_is_named() {
    let scopes = vec!["hosted:call".to_string()];
    let value = receipt(&scopes, &meter(), 40);
    assert_eq!(value["capability_ok"], json!(false));
    assert_eq!(value["meter_match"], json!(false));
    assert_eq!(value["mismatch"], json!("charged_micros"));
    assert_eq!(value["mismatches"], json!(["charged_micros"]));
    assert_eq!(value["charged_micros"], json!(40));
    assert_eq!(value["per_call_micros"], json!(41));
}

/// No scopes means no capability, even when the charge matches the meter.
#[test]
fn empty_scopes_are_refused() {
    let value = receipt(&[], &meter(), 41);
    assert_eq!(value["capability_ok"], json!(false));
    assert_eq!(value["scopes_present"], json!(false));
    assert_eq!(value["meter_match"], json!(true));
    assert_eq!(value["mismatch"], json!("token_scopes"));
    assert_eq!(value["mismatches"], json!(["token_scopes"]));
    assert_eq!(value["token_scopes"], json!([]));

    let via_run = run(&json!({
        "token_scopes": [],
        "per_call_micros": 41,
        "charged_micros": 41,
    }))
    .expect("empty scopes must produce a refused receipt, not an error");
    assert_eq!(via_run["capability_ok"], json!(false));
    assert_eq!(via_run["mismatch"], json!("token_scopes"));
}
