//! Focused receipt tests for governed-defaults equality (MC-45).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `governed_defaults` is exported from the library,
//! this file can switch to `use memnoth::governed_defaults::…` without
//! changing a test body. Every test reads the receipt returned by `run`,
//! because the receipt is the contract a caller actually sees.

#[path = "../src/governed_defaults.rs"]
mod governed_defaults;

use governed_defaults::{SCHEMA, run};
use serde_json::{Value, json};

fn args(advertised: Value, callable: Value) -> Value {
    json!({ "advertised": advertised, "callable": callable })
}

/// Identical advertised and callable sets are equal, whatever the input
/// order: the comparison is a sorted set compare, and neither side repeats.
#[test]
fn identical_sets_are_equal() {
    let receipt = run(&args(json!(["beta", "alpha"]), json!(["alpha", "beta"])))
        .expect("identical sets must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["equal"], json!(true));
    assert_eq!(receipt["advertised"], json!(["alpha", "beta"]));
    assert_eq!(receipt["callable"], json!(["alpha", "beta"]));
    assert_eq!(receipt["advertised_not_callable"], json!([]));
    assert_eq!(receipt["callable_not_advertised"], json!([]));
    assert_eq!(receipt["advertised_duplicates"], json!([]));
    assert_eq!(receipt["callable_duplicates"], json!([]));
}

/// A default advertised but not callable makes the sets unequal, and the
/// receipt names it under `advertised_not_callable`.
#[test]
fn advertised_only_default_is_named() {
    let receipt = run(&args(json!(["alpha", "beta"]), json!(["alpha"])))
        .expect("an advertised-only default must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["equal"], json!(false));
    assert_eq!(receipt["advertised_not_callable"], json!(["beta"]));
    assert_eq!(receipt["callable_not_advertised"], json!([]));
}

/// A default callable but not advertised makes the sets unequal, and the
/// receipt names it under `callable_not_advertised`.
#[test]
fn callable_only_default_is_named() {
    let receipt = run(&args(json!(["alpha"]), json!(["alpha", "gamma"])))
        .expect("a callable-only default must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["equal"], json!(false));
    assert_eq!(receipt["advertised_not_callable"], json!([]));
    assert_eq!(receipt["callable_not_advertised"], json!(["gamma"]));
}
