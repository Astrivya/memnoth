//! Focused receipt tests for the standalone logs pipeline (HA-57).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `logs_pipeline` is exported from the
//! library, this file can switch to `use memnoth::logs_pipeline::…`
//! without changing a test body. Every secret-shaped value below is a
//! synthetic placeholder invented for this file — no real credential
//! material appears anywhere in it.

#[path = "../src/logs_pipeline.rs"]
mod logs_pipeline;

use logs_pipeline::{SCHEMA, pipeline, redact_line, run};
use serde_json::json;

/// Synthetic placeholder standing in for an authorization value. It has
/// the shape of a token and is not one.
const SYNTHETIC_BEARER_VALUE: &str = "synthetic-placeholder-value-0001";

/// A `Bearer` value is redacted through the pipeline receipt: the
/// placeholder stands where the value was, the synthetic value appears
/// nowhere in the receipt, and the surrounding line survives.
#[test]
fn bearer_value_is_redacted_in_pipeline_receipt() {
    let raw = format!("Authorization: Bearer {SYNTHETIC_BEARER_VALUE} request finished");
    let receipt =
        run(&json!({ "lines": [raw.clone()] })).expect("a lines payload must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["line_count"], json!(1));
    assert_eq!(receipt["redacted_line_count"], json!(1));
    assert_eq!(receipt["changed"], json!(true));
    let shown = receipt["lines"][0]
        .as_str()
        .expect("receipt line must be a string");
    assert_eq!(shown, "Authorization: Bearer [REDACTED] request finished");
    assert!(
        !receipt.to_string().contains(SYNTHETIC_BEARER_VALUE),
        "receipt leaked the raw value: {receipt}"
    );
    assert_eq!(
        pipeline(std::slice::from_ref(&raw)),
        vec!["Authorization: Bearer [REDACTED] request finished".to_string()]
    );
    assert!(!redact_line(&raw).contains(SYNTHETIC_BEARER_VALUE));
}

/// Absolute paths are relativized to `<workspace>/<basename>` in the
/// receipt, for both a drive path with a space in it and a Unix path,
/// with the trailing line reference and the line order preserved.
#[test]
fn absolute_path_is_relativized_in_pipeline_receipt() {
    let lines = vec![
        r"C:\Users\Example User\project\src\main.rs:42 failed to open".to_string(),
        "/home/example/project/src/lib.rs opened for reading".to_string(),
    ];
    let receipt = run(&json!({ "lines": lines })).expect("a lines payload must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["line_count"], json!(2));
    assert_eq!(receipt["redacted_line_count"], json!(2));
    assert_eq!(
        receipt["lines"][0]
            .as_str()
            .expect("receipt line must be a string"),
        "<workspace>/main.rs:42 failed to open"
    );
    assert_eq!(
        receipt["lines"][1]
            .as_str()
            .expect("receipt line must be a string"),
        "<workspace>/lib.rs opened for reading"
    );
    let shown = receipt.to_string();
    assert!(
        !shown.contains("Example User"),
        "receipt leaked a path: {shown}"
    );
    assert!(
        !shown.contains("/home/example"),
        "receipt leaked a path: {shown}"
    );
}

/// A clean line passes through the pipeline byte for byte: the receipt
/// line, the direct redaction, and the pipeline output all equal the
/// input, and the receipt reports no change.
#[test]
fn clean_line_is_byte_identical_in_pipeline_receipt() {
    let raw = "2026-12-14 INFO sync finished; vault index current, 3/4 shards done and/or queued."
        .to_string();
    let receipt =
        run(&json!({ "lines": [raw.clone()] })).expect("a lines payload must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["lines"][0], json!(raw));
    assert_eq!(receipt["redacted_line_count"], json!(0));
    assert_eq!(receipt["changed"], json!(false));
    assert_eq!(redact_line(&raw), raw);
    assert_eq!(pipeline(std::slice::from_ref(&raw)), vec![raw]);
}
