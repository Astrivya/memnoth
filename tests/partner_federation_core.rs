//! Wave-6 F49 — receipt checks for partner-federated memory.
//!
//! Pure, in-process checks: no network, model or filesystem. The module is
//! included by path so this test needs no `lib.rs` wiring; the one-line
//! registration diff is reported separately. Every test reads the receipt
//! returned by `run`, because that receipt is what a caller actually sees.

#[path = "../src/partner_federation_core.rs"]
mod partner_federation_core;

use partner_federation_core::{SCHEMA, run};
use serde_json::json;

fn signed_events() -> serde_json::Value {
    json!({
        "events": [
            { "partner": "partner-a", "action": "sign" },
            { "partner": "partner-b", "action": "sign" },
            { "partner": "partner-a", "action": "revoke" },
        ],
        "certs": {
            "partner-a": "cert-one",
            "partner-b": "cert-two",
        },
    })
}

/// Pass: signed grants are active and a revoked grant is no longer active, so
/// `run` returns the named receipt with both lists in deterministic order.
#[test]
fn receipt_signs_and_revokes_cleanly() {
    let receipt = run(&signed_events()).expect("signed events must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["clean"], json!(true));
    assert_eq!(receipt["empty"], json!(false));
    assert_eq!(receipt["event_count"], json!(3_u64));
    assert_eq!(receipt["active"], json!(["partner-b"]));
    assert_eq!(receipt["revoked"], json!(["partner-a"]));
}

/// Named refusal: a sign without a disclosure certificate, an unknown action
/// and a malformed event are each refused instead of updating grant state.
#[test]
fn receipt_missing_cert_and_bad_events_are_refused() {
    let no_cert = json!({
        "events": [{ "partner": "partner-a", "action": "sign" }],
        "certs": {},
    });
    let err = run(&no_cert).expect_err("sign without a certificate must be refused");
    assert!(
        err.to_string().contains("no disclosure certificate"),
        "refusal must be named: {err}"
    );

    let bad_action = json!({
        "events": [{ "partner": "partner-a", "action": "grant" }],
    });
    let err = run(&bad_action).expect_err("unknown action must be refused");
    assert!(err.to_string().contains("unknown action"), "{err}");

    for bad in [
        json!({ "events": [{ "partner": "partner-a" }] }),
        json!({ "events": [{ "action": "sign" }], "certs": { "partner-a": "c" } }),
        json!({ "events": [{ "partner": "", "action": "sign" }], "certs": { "": "c" } }),
        json!({ "events": "none" }),
        json!({ "events": [], "certs": [] }),
    ] {
        assert!(run(&bad).is_err(), "malformed input must be refused: {bad}");
    }
}

/// Honest empty: no events means no active and no revoked grants. The receipt
/// says so explicitly and grants nobody an active grant.
#[test]
fn receipt_empty_events_are_honest() {
    let receipt = run(&json!({ "events": [] })).expect("empty events must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["clean"], json!(true));
    assert_eq!(receipt["empty"], json!(true));
    assert_eq!(receipt["event_count"], json!(0_u64));
    assert_eq!(receipt["active"], json!([]));
    assert_eq!(receipt["revoked"], json!([]));
}
