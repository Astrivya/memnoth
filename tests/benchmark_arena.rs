#![allow(dead_code)] // Included by #[path] here and (once wired) by the library.

//! Receipt tests for the public benchmark arena admission gate.
//!
//! The module is included by source path so these tests grade the same code
//! the CLI will dispatch to once `src/benchmark_arena.rs` is declared in
//! `lib.rs`.

#[path = "../src/benchmark_arena.rs"]
mod benchmark_arena;

use benchmark_arena::{Entry, SCHEMA, admit, sha256_hex};
use serde_json::{Value, json};

/// A report with an honest denominator, plus its matching digest.
fn honest_entry() -> Entry {
    let report = json!({ "denominator": 42, "sample_count": 42, "passed": 30 }).to_string();
    let sha256 = sha256_hex(report.as_bytes());
    Entry {
        runner: "example-runner".to_string(),
        report,
        sha256,
    }
}

fn reason_for(receipt: &Value, runner: &str) -> String {
    receipt["refused_entries"]
        .as_array()
        .expect("refused_entries is an array")
        .iter()
        .find(|row| row["runner"] == runner)
        .expect("the runner has a refusal row")["reason"]
        .as_str()
        .expect("refusal reason is a string")
        .to_string()
}

#[test]
fn valid_entry_is_admitted_with_its_denominator() {
    let receipt = admit(&[honest_entry()]);

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["offered"], 1);
    assert_eq!(receipt["admitted"], 1);
    assert_eq!(receipt["refused"], 0);
    assert_eq!(receipt["reconciles"], true);
    assert_eq!(receipt["admitted_entries"][0]["runner"], "example-runner");
    assert_eq!(receipt["admitted_entries"][0]["denominator"], 42);
    assert!(
        receipt["refused_entries"]
            .as_array()
            .is_some_and(|rows| rows.is_empty())
    );
    assert_eq!(
        receipt["receipt_hash"].as_str().unwrap().len(),
        64,
        "the receipt is bound to a SHA-256 transcript"
    );
}

#[test]
fn missing_hash_is_refused_in_receipt() {
    let mut entry = honest_entry();
    entry.sha256 = String::new();

    let receipt = admit(&[entry]);
    assert_eq!(receipt["offered"], 1);
    assert_eq!(receipt["admitted"], 0);
    assert_eq!(receipt["refused"], 1);
    assert_eq!(receipt["reconciles"], true);
    let reason = reason_for(&receipt, "example-runner");
    assert!(
        reason.contains("sha256") && reason.contains("required"),
        "refusal must name the missing hash: {reason}"
    );
}

#[test]
fn missing_denominator_is_refused_in_receipt() {
    let report = json!({ "passed": 7 }).to_string();
    let entry = Entry {
        runner: "no-denominator".to_string(),
        sha256: sha256_hex(report.as_bytes()),
        report,
    };

    let receipt = admit(&[entry]);
    assert_eq!(receipt["offered"], 1);
    assert_eq!(receipt["admitted"], 0);
    assert_eq!(receipt["refused"], 1);
    assert_eq!(receipt["reconciles"], true);
    let reason = reason_for(&receipt, "no-denominator");
    assert!(
        reason.contains("denominator") && reason.contains("required"),
        "refusal must name the required denominator: {reason}"
    );
}
