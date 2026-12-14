//! HA-27 receipt tests: the estimator is stamped on the receipt, the
//! ceiling binds even when an override or floor tries to raise it, and an
//! unknown estimator is refused.
//!
//! The module is included by path so these tests run without any change to
//! the library's module list. Integrating it into the binary only adds a
//! `pub mod` line in `src/lib.rs`; the tests keep compiling either way.

#[path = "../src/token_budget.rs"]
mod token_budget;

use serde_json::json;
use token_budget::{ESTIMATOR_ID, Estimate, SCHEMA, binds, estimate, run};

#[test]
fn estimator_is_stamped_on_the_receipt() {
    // The pure estimator and the receipt agree, and both name the estimator.
    assert_eq!(estimate(ESTIMATOR_ID, ""), (ESTIMATOR_ID.to_string(), 0));
    assert_eq!(
        estimate(ESTIMATOR_ID, "abcd"),
        (ESTIMATOR_ID.to_string(), 1)
    );
    assert_eq!(estimate(ESTIMATOR_ID, "abcde").1, 2);
    let est = Estimate::new(ESTIMATOR_ID, "0123456789abcdef");
    assert_eq!(est.estimator_id, ESTIMATOR_ID);
    assert_eq!(est.ceil, 4);

    let receipt = run(&json!({
        "estimator_id": ESTIMATOR_ID,
        "text": "0123456789abcdef",
        "ceiling": 100,
    }))
    .expect("known estimator and text within ceiling");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["estimator_id"], ESTIMATOR_ID);
    assert_eq!(receipt["ceil"], est.ceil);
    assert_eq!(receipt["chars"], 16);
    assert_eq!(receipt["ceiling"], 100);
    assert_eq!(receipt["effective_ceiling"], 100);
    assert_eq!(receipt["binds"], false);
    assert_eq!(receipt["admitted"], true);

    // Omitting the id defaults to this build's estimator — still stamped.
    let defaulted = run(&json!({ "text": "abcd", "ceiling": 100 }))
        .expect("omitted estimator_id defaults to the one estimator");
    assert_eq!(defaulted["estimator_id"], ESTIMATOR_ID);
}

#[test]
fn ceiling_binds_and_an_override_cannot_raise_it() {
    // 80 chars -> ceil 20 against a ceiling of 10: the ceiling binds.
    assert!(binds(20, 10));
    assert!(!binds(10, 10), "exactly at the ceiling still fits");
    assert!(!binds(9, 10));

    let text = "a".repeat(80);
    let receipt = run(&json!({
        "estimator_id": ESTIMATOR_ID,
        "text": text,
        "ceiling": 10,
        "override_ceiling": 1000,
        "env_floor": 5000,
    }))
    .expect("over-ceiling estimate still produces a receipt");
    assert_eq!(receipt["estimator_id"], ESTIMATOR_ID);
    assert_eq!(receipt["ceil"], 20);
    assert_eq!(receipt["ceiling"], 10);
    assert_eq!(
        receipt["effective_ceiling"], 10,
        "neither override nor floor may raise the ceiling (no max clamp)"
    );
    assert_eq!(receipt["floor"], 5000);
    assert_eq!(receipt["floor_would_raise"], true);
    assert_eq!(receipt["binds"], true);
    assert_eq!(receipt["admitted"], false);

    // An override may tighten, and a floor below the ceiling moves nothing.
    let tightened = run(&json!({
        "text": text,
        "ceiling": 100,
        "override": 5,
        "floor": 3,
    }))
    .expect("tightening override");
    assert_eq!(tightened["effective_ceiling"], 5);
    assert_eq!(tightened["binds"], true);
    let floored =
        run(&json!({ "text": text, "ceiling": 100, "floor": 3 })).expect("floor below ceiling");
    assert_eq!(floored["effective_ceiling"], 100);
    assert_eq!(floored["binds"], false);
}

#[test]
fn unknown_estimator_is_refused() {
    let args = json!({
        "estimator_id": "bytes-div-4-v1",
        "text": "abcd",
        "ceiling": 10,
    });
    let err = run(&args).expect_err("a foreign estimator must not be stamped");
    let text = err.to_string();
    assert!(text.contains("unknown estimator"), "{text}");
    assert!(text.contains("bytes-div-4-v1"), "{text}");
    assert!(text.contains(ESTIMATOR_ID), "{text}");

    // The pure estimator still stamps whatever id its caller supplies; the
    // receipt gate in `run` is what refuses to issue a receipt under one.
    assert_eq!(
        estimate("bytes-div-4-v1", "abcd"),
        ("bytes-div-4-v1".to_string(), 1)
    );
}
