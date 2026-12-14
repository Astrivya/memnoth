//! Wave-6 F132 — receipt tests for the evidence-change expiry core.
//!
//! Compiles with a plain `rustc --test` as well as under `cargo test`; the
//! module is included by path so no existing crate file is modified. Each
//! test exercises the `run` receipt API.

#[allow(dead_code)]
#[path = "../src/evidence_change_expiry.rs"]
mod evidence_change_expiry;

use evidence_change_expiry::{SCHEMA, Value, run};

fn input(recorded: &str, observed: &[&str]) -> Value {
    Value::Obj(vec![
        ("evidence_hash".to_owned(), Value::Str(recorded.to_owned())),
        (
            "observed".to_owned(),
            Value::Arr(
                observed
                    .iter()
                    .map(|hash| Value::Str((*hash).to_owned()))
                    .collect(),
            ),
        ),
    ])
}

/// Pass: a differing observation expires the fact and names the first change.
#[test]
fn evidence_change_expires_fact_naming_first_change() {
    let receipt = run(&input("h0", &["h0", "h0", "h1"])).expect("a change must produce a receipt");
    let json = receipt.to_json_string();
    assert!(json.contains("\"schema\":\"mn-evidence-change-expiry/1\""));
    assert!(json.contains("\"status\":\"expired\""));
    assert!(json.contains("\"expired\":true"));
    assert!(
        json.contains("\"changed_at\":2"),
        "first differing index: {json}"
    );
    assert!(json.contains("\"recorded_hash\":\"h0\""));
    assert!(json.contains("\"first_changed_hash\":\"h1\""));
    assert_eq!(receipt.get("schema").and_then(Value::as_str), Some(SCHEMA));
}

/// Named refusal: a missing required field is an error naming that field, so
/// an absent hash can never be read as unchanged evidence.
#[test]
fn missing_evidence_hash_refused_by_field_name() {
    let args = Value::Obj(vec![(
        "observed".to_owned(),
        Value::Arr(vec![Value::Str("h0".to_owned())]),
    )]);
    let error = run(&args).expect_err("a missing recorded hash must be refused");
    assert!(
        error.contains("evidence_hash"),
        "the refusal must name the field, got: {error}"
    );

    let bad = Value::Obj(vec![
        ("evidence_hash".to_owned(), Value::Str("h0".to_owned())),
        (
            "observed".to_owned(),
            Value::Arr(vec![Value::Str("h0".to_owned()), Value::Num(7)]),
        ),
    ]);
    let error = run(&bad).expect_err("a non-string observation must be refused");
    assert!(
        error.contains("observed[1]"),
        "the refusal must name the bad element, got: {error}"
    );
}

/// Honest empty: no observations means the receipt is undecided, not kept.
#[test]
fn empty_observations_receipt_is_undecided() {
    let receipt = run(&input("h0", &[])).expect("an empty observation list must produce a receipt");
    let json = receipt.to_json_string();
    for field in [
        "\"status\":\"no_observations\"",
        "\"expired\":false",
        "\"changed_at\":null",
        "\"observations\":0",
    ] {
        assert!(
            json.contains(field),
            "empty receipt must report {field}: {json}"
        );
    }
    let reason = receipt.get("reason").and_then(Value::as_str).unwrap_or("");
    assert!(reason.contains("cannot be decided"));
}
