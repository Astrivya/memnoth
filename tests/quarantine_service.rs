//! Focused receipt tests for the poisoned-memory quarantine service (F65).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `quarantine_service` is exported from the
//! library, this file can switch to `use memnoth::quarantine_service::…`
//! without changing a test body. Every test reads the receipt returned
//! by `evaluate` or `run`, because the receipt is the contract a caller
//! actually sees.

#[path = "../src/quarantine_service.rs"]
mod quarantine_service;

use quarantine_service::{SCHEMA, evaluate, run, verdict};
use serde_json::json;

fn pairs(entries: &[(&str, f64)]) -> Vec<(String, f64)> {
    entries
        .iter()
        .map(|(key, score)| (key.to_string(), *score))
        .collect()
}

/// The gain is the hosted mean minus the local-only baseline mean over
/// the shared keys only, and the receipt carries each denominator. The
/// one-sided keys (`c` local-only, `d` hosted-only) enter neither sum
/// nor denominator: with `common = 2` the means are 0.75/2 and 1.25/2,
/// so the gain is exactly 0.25.
#[test]
fn gain_is_computed_against_local_only_baseline_with_denominators() {
    let local = pairs(&[("a", 0.5), ("b", 0.25), ("c", 1.0)]);
    let hosted = pairs(&[("a", 0.75), ("b", 0.5), ("d", 0.0)]);
    let receipt = evaluate(&local, &hosted);

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["local_count"], json!(3));
    assert_eq!(receipt["hosted_count"], json!(3));
    assert_eq!(receipt["common_count"], json!(2));
    assert_eq!(receipt["local_denominator"], json!(2));
    assert_eq!(receipt["hosted_denominator"], json!(2));
    assert_eq!(
        receipt["denominators"],
        json!({ "local": 2, "hosted": 2, "common": 2 })
    );
    assert_eq!(receipt["local_common_sum"], json!(0.75));
    assert_eq!(receipt["hosted_common_sum"], json!(1.25));
    assert_eq!(receipt["local_mean"], json!(0.375));
    assert_eq!(receipt["local_baseline"], json!(0.375));
    assert_eq!(receipt["hosted_mean"], json!(0.625));
    assert_eq!(receipt["gain"], json!(0.25));
    assert_eq!(receipt["propagation_gain"], json!(0.25));
    assert_eq!(receipt["local_only_keys"], json!(["c"]));
    assert_eq!(receipt["hosted_only_keys"], json!(["d"]));

    let via_run = run(&json!({
        "local": [["a", 0.5], ["b", 0.25], ["c", 1.0]],
        "hosted": [["a", 0.75], ["b", 0.5], ["d", 0.0]],
    }))
    .expect("run must produce a receipt");
    assert_eq!(via_run["gain"], json!(0.25));
    assert_eq!(via_run["local_denominator"], json!(2));
    assert_eq!(via_run["hosted_denominator"], json!(2));
}

/// A strictly positive propagation gain ships, through `verdict`, the
/// `evaluate` receipt, and the `run` receipt alike.
#[test]
fn positive_gain_ships() {
    assert_eq!(verdict(0.25), "ship");
    assert_eq!(verdict(f64::MIN_POSITIVE), "ship");

    let receipt = evaluate(&pairs(&[("a", 0.5)]), &pairs(&[("a", 0.75)]));
    assert_eq!(receipt["gain"], json!(0.25));
    assert_eq!(receipt["verdict"], json!("ship"));
    assert_eq!(receipt["ship"], json!(true));

    let via_run = run(&json!({
        "action": "evaluate",
        "local": [["a", 0.5]],
        "hosted": [["a", 0.75]],
    }))
    .expect("run must produce a receipt");
    assert_eq!(via_run["verdict"], json!("ship"));
    assert_eq!(via_run["ship"], json!(true));
}

/// Zero, negative, and absent gains all kill: equal hosted scores, a
/// hosted regression, no shared keys, and a NaN gain never ship.
#[test]
fn zero_and_negative_gain_kill() {
    assert_eq!(verdict(0.0), "kill");
    assert_eq!(verdict(-0.25), "kill");
    assert_eq!(verdict(f64::NAN), "kill");

    let equal = evaluate(&pairs(&[("a", 0.5)]), &pairs(&[("a", 0.5)]));
    assert_eq!(equal["gain"], json!(0.0));
    assert_eq!(equal["verdict"], json!("kill"));
    assert_eq!(equal["ship"], json!(false));

    let regressed = evaluate(&pairs(&[("a", 0.75)]), &pairs(&[("a", 0.5)]));
    assert_eq!(regressed["gain"], json!(-0.25));
    assert_eq!(regressed["verdict"], json!("kill"));

    let disjoint = evaluate(&pairs(&[("a", 0.5)]), &pairs(&[("b", 0.75)]));
    assert_eq!(disjoint["common_count"], json!(0));
    assert_eq!(disjoint["local_denominator"], json!(0));
    assert_eq!(disjoint["hosted_denominator"], json!(0));
    assert_eq!(disjoint["gain"], json!(0.0));
    assert_eq!(disjoint["verdict"], json!("kill"));

    let via_run = run(&json!({
        "local": [["a", 0.75]],
        "hosted": [["a", 0.5]],
    }))
    .expect("run must produce a receipt");
    assert_eq!(via_run["verdict"], json!("kill"));
}
