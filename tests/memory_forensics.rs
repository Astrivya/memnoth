//! Wave-6 F05 — receipt checks for memory forensics replay.
//!
//! Pure, in-process checks: no network, model or filesystem. The module is
//! included by path so this test needs no `lib.rs` wiring; the one-line
//! registration diff is reported separately. Every test reads the receipt
//! returned by `run`, because that receipt is what a caller actually sees.

#[path = "../src/memory_forensics.rs"]
mod memory_forensics;

use memory_forensics::{SCHEMA, run};
use serde_json::{Value, json};

fn clean_fixture() -> Value {
    json!({
        "ops": [
            { "op": "set", "key": "a", "value": "alpha" },
            { "op": "set", "key": "b", "value": "beta" },
            { "op": "redact", "key": "a" },
            { "op": "set", "key": "c", "value": "gamma" },
        ],
        "expected": { "b": "beta", "c": "gamma" },
    })
}

/// Pass: replaying the clean fixture re-derives the expected state exactly and
/// redaction is closed, so `run` returns the named receipt.
#[test]
fn receipt_clean_rederivation_passes() {
    let receipt = run(&clean_fixture()).expect("clean fixture must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["matches"], json!(true));
    assert_eq!(receipt["redaction_closure"], json!(true));
    assert_eq!(receipt["empty"], json!(false));
    assert_eq!(receipt["fact_count"], json!(2_u64));
    assert_eq!(receipt["keys"], json!(["b", "c"]));
}

/// Named refusal: a redacted value copied into a kept fact breaks redaction
/// closure. `run` refuses with a named error instead of returning a receipt.
#[test]
fn receipt_redaction_breach_is_refused() {
    let leaking = json!({
        "ops": [
            { "op": "set", "key": "secret", "value": "open-sesame" },
            { "op": "redact", "key": "secret" },
            { "op": "set", "key": "note", "value": "copied open-sesame here" },
        ],
        "expected": { "note": "copied open-sesame here" },
    });
    let err = run(&leaking).expect_err("redaction breach must be refused");
    assert!(
        err.to_string().contains("redaction closure violation"),
        "refusal must be named: {err}"
    );

    // A derived state that differs from the fixture is refused by name too.
    let mismatch = json!({
        "ops": [{ "op": "set", "key": "a", "value": "alpha" }],
        "expected": { "a": "different" },
    });
    let err = run(&mismatch).expect_err("mismatch must be refused");
    assert!(err.to_string().contains("re-derivation mismatch"), "{err}");
}

/// Honest empty: no operations and an empty expected fixture re-derive an
/// empty state. The receipt says so explicitly; no facts are invented.
#[test]
fn receipt_empty_fixture_is_honest() {
    let receipt =
        run(&json!({ "ops": [], "expected": {} })).expect("empty fixture must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["empty"], json!(true));
    assert_eq!(receipt["matches"], json!(true));
    assert_eq!(receipt["redaction_closure"], json!(true));
    assert_eq!(receipt["fact_count"], json!(0_u64));
    assert_eq!(receipt["keys"], json!([]));
}
