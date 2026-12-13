//! Focused receipt tests for the standalone zero-charge meter (F99).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `zero_charge` is exported from the library, this file
//! can switch to `use memnoth::zero_charge::…` without changing a test body.
//! Every test reads the receipt returned by `run`, because the receipt is the
//! contract a caller actually sees.

#[path = "../src/zero_charge.rs"]
mod zero_charge;

use serde_json::{Value, json};
use zero_charge::{CallOutcome, SCHEMA, micros, run};

fn args(outcome: &str) -> Value {
    json!({ "outcome": outcome })
}

/// An admitted hosted call is the metering unit: 200 micros, charged.
#[test]
fn admitted_call_is_charged() {
    assert_eq!(micros(&CallOutcome::Admitted), 200);
    let receipt = run(&args("admitted")).expect("admitted call must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["outcome"], json!("admitted"));
    assert_eq!(receipt["admitted"], json!(true));
    assert_eq!(receipt["micros"], json!(200));
    assert_eq!(receipt["charged"], json!(true));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "a charged call must say why it was charged"
    );
}

/// A refused (denied) call ran no work: zero micros, free.
#[test]
fn refused_call_is_free() {
    assert_eq!(micros(&CallOutcome::Refused), 0);
    let receipt = run(&args("refused")).expect("refused call must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["outcome"], json!("refused"));
    assert_eq!(receipt["admitted"], json!(false));
    assert_eq!(receipt["micros"], json!(0));
    assert_eq!(receipt["charged"], json!(false));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "a free call must say why it was not charged"
    );
}

/// A discovery probe is read-only: zero micros, free.
#[test]
fn discovery_call_is_free() {
    assert_eq!(micros(&CallOutcome::Discovery), 0);
    let receipt = run(&args("discovery")).expect("discovery call must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["outcome"], json!("discovery"));
    assert_eq!(receipt["admitted"], json!(false));
    assert_eq!(receipt["micros"], json!(0));
    assert_eq!(receipt["charged"], json!(false));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "a free call must say why it was not charged"
    );
}
