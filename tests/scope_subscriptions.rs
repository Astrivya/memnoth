//! Wave-6 F104 — three receipt tests for the memory admin pack.
//!
//! Pass: promote/demote/unchanged transitions are receipted, subscriptions
//! fire only for facts that actually changed, and the quality ratio
//! carries its denominator and basis. Named refusal: a scope outside the
//! supplied order is refused by fact and scope name. Honest empty: no
//! facts yields a null quality score, no firings and no coverage claim.
//!
//! Pure, in-process checks: no filesystem, network, model or clock. The
//! module is included by path so this test compiles with plain
//! `rustc --test`; the one-line `lib.rs` wiring is reported separately.

#[path = "../src/scope_subscriptions.rs"]
mod scope_subscriptions;

use scope_subscriptions::{QUALITY_BASIS, SCHEMA, run};
use serde_json::{Value, json};

fn scopes() -> Value {
    json!(["private", "shared", "public"])
}

#[test]
fn pass_transitions_receipted_and_subscriptions_fire_on_change_only() {
    let receipt = run(&json!({
        "scopes": scopes(),
        "facts": [
            { "id": "f-up", "from": "private", "to": "shared", "verified": true, "contradicted": false },
            { "id": "f-down", "from": "public", "to": "private", "verified": true, "contradicted": false },
            { "id": "f-same", "from": "shared", "to": "shared", "verified": false, "contradicted": false },
        ],
        "subscriptions": [
            { "id": "s-up", "watch": "f-up" },
            { "id": "s-same", "watch": "f-same" },
        ],
    }))
    .expect("pass receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["transitions"][0]["direction"], json!("promote"));
    assert_eq!(receipt["transitions"][0]["changed"], json!(true));
    assert_eq!(receipt["transitions"][1]["direction"], json!("demote"));
    assert_eq!(receipt["transitions"][2]["direction"], json!("unchanged"));
    assert_eq!(receipt["transitions"][2]["changed"], json!(false));

    assert_eq!(receipt["fired"], json!([{ "id": "s-up", "watch": "f-up" }]));
    assert_eq!(
        receipt["not_fired"],
        json!([{ "id": "s-same", "watch": "f-same" }])
    );

    assert_eq!(receipt["total_facts"], json!(3));
    assert_eq!(receipt["quality_facts"], json!(2));
    assert_eq!(receipt["quality_score"].as_f64(), Some(2.0 / 3.0));
    assert_eq!(receipt["quality_basis"], json!(QUALITY_BASIS));
}

#[test]
fn named_refusal_rejects_unknown_scope_by_fact_and_scope_name() {
    let refused = run(&json!({
        "scopes": scopes(),
        "facts": [
            { "id": "fact-x", "from": "private", "to": "unknown-scope" },
        ],
    }))
    .expect_err("a scope outside the order must be refused");
    let message = refused.to_string();

    assert!(
        message.contains("fact-x"),
        "refusal names the fact: {message}"
    );
    assert!(
        message.contains("unknown-scope"),
        "refusal names the bad scope: {message}"
    );
}

#[test]
fn honest_empty_reports_null_quality_and_no_firings() {
    let receipt = run(&json!({"scopes": scopes()})).expect("empty receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["transitions"], json!([]));
    assert_eq!(receipt["fired"], json!([]));
    assert_eq!(receipt["not_fired"], json!([]));
    assert_eq!(receipt["total_facts"], json!(0));
    assert!(receipt["quality_score"].is_null());
    assert_eq!(receipt["quality_basis"], json!(QUALITY_BASIS));
    assert_eq!(receipt["empty"], json!(true));
}
