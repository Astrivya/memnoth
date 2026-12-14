//! Focused receipt tests for the own-data metrics programme (F165).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Every test reads the receipt returned by `run`
//! or `compute`, because the receipt is the contract a caller actually sees.

#[path = "../src/metrics_programme.rs"]
mod metrics_programme;

use metrics_programme::{Cohort, SCHEMA, compute, run};
use serde_json::{Value, json};

fn args(cac_micros: u64, ltv_micros: u64, customers: u64) -> Value {
    json!({
        "cac_micros": cac_micros,
        "ltv_micros": ltv_micros,
        "customers": customers,
    })
}

/// The payback multiple comes from this cohort's own CAC and LTV totals,
/// with the denominator stated beside it.
#[test]
fn payback_multiple_is_computed_from_own_data() {
    let cohort = Cohort {
        cac_micros: 2_000_000,
        ltv_micros: 5_000_000,
        customers: 10,
    };
    let direct = compute(&cohort);
    assert_eq!(direct["payback_multiple"], json!(2.5));

    let receipt = run(&args(2_000_000, 5_000_000, 10)).expect("valid cohort must receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("computed"));
    assert_eq!(receipt["source"], json!("own_data"));
    assert_eq!(receipt["borrowed_rate_substituted"], json!(false));
    assert_eq!(receipt["payback_multiple"], json!(2.5));
    assert_eq!(receipt["ltv_to_cac_multiple"], json!(2.5));
    assert_eq!(receipt["payback_multiple_numerator"], json!(5));
    assert_eq!(receipt["payback_multiple_denominator"], json!(2));
    assert_eq!(
        receipt["payback_multiple_denominator_micros"],
        json!(2_000_000)
    );
    assert_eq!(receipt["denominator"], json!(2_000_000));
}

/// Zero customers means there is no own-data cohort: the multiple is
/// refused as null instead of being filled in from a borrowed rate.
#[test]
fn zero_customers_is_refused_without_a_borrowed_rate() {
    let receipt = run(&args(2_000_000, 5_000_000, 0)).expect("zero cohort must receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["source"], json!("own_data"));
    assert_eq!(receipt["borrowed_rate_substituted"], json!(false));
    assert_eq!(receipt["payback_multiple"], Value::Null);
    assert_eq!(receipt["ltv_to_cac_multiple"], Value::Null);
    assert_eq!(receipt["payback_multiple_numerator"], Value::Null);
    assert_eq!(receipt["payback_multiple_denominator"], Value::Null);
    let reason = receipt["reason"].as_str().expect("refusal must say why");
    assert!(reason.contains("zero customers"), "reason: {reason}");
    assert!(
        reason.contains("no borrowed rate is substituted"),
        "reason: {reason}"
    );
}

/// The counts the receipt is built from are present, unchanged, in the
/// receipt a caller sees.
#[test]
fn cohort_counts_are_present_in_the_receipt() {
    let receipt = run(&args(3_000_000, 9_000_000, 25)).expect("valid cohort must receipt");
    assert_eq!(receipt["customers"], json!(25));
    assert_eq!(receipt["cac_micros"], json!(3_000_000));
    assert_eq!(receipt["ltv_micros"], json!(9_000_000));
    assert_eq!(receipt["denominator_customers"], json!(25));
    assert_eq!(receipt["payback_multiple"], json!(3.0));
}
