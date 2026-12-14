//! Focused receipt tests for the standalone egress redactor (HA-39).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `egress_redactor` is exported from the
//! library, this file can switch to `use memnoth::egress_redactor::…`
//! without changing a test body. Every secret-shaped value below is a
//! synthetic placeholder invented for this file — no real credential
//! material appears anywhere in it.

#[path = "../src/egress_redactor.rs"]
mod egress_redactor;

use egress_redactor::{SCHEMA, redact, run};
use serde_json::json;

/// Synthetic placeholder standing in for an authorization value. It has
/// the shape of a token and is not one.
const SYNTHETIC_BEARER_VALUE: &str = "synthetic-placeholder-value-0001";

/// Synthetic placeholder standing in for one encoded body line of a PEM
/// block. It is invented text, not key material.
const SYNTHETIC_PEM_BODY_LINE: &str = "c3ludGhldGljLXBsYWNlaG9sZGVyLWxpbmUtMDAwMQ==";

/// A `Bearer` authorization value is replaced in the receipt: the
/// placeholder stands where the value was, the synthetic value appears
/// nowhere in the receipt or the direct redaction, and the surrounding
/// header text survives.
#[test]
fn bearer_value_is_redacted_in_the_receipt() {
    let raw = format!("Authorization: Bearer {SYNTHETIC_BEARER_VALUE} (session 42)");
    let receipt = run(&json!({ "text": raw })).expect("a text payload must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["redacted"], json!(true));
    let shown = receipt["text"]
        .as_str()
        .expect("receipt text must be a string");
    assert!(shown.contains("[REDACTED]"), "placeholder missing: {shown}");
    assert!(
        !shown.contains(SYNTHETIC_BEARER_VALUE),
        "bearer value leaked: {shown}"
    );
    assert!(
        !receipt.to_string().contains(SYNTHETIC_BEARER_VALUE),
        "receipt leaked the raw value: {receipt}"
    );
    assert!(
        !redact(&raw).contains(SYNTHETIC_BEARER_VALUE),
        "direct redaction leaked the raw value"
    );
}

/// A PEM block is replaced as a whole: neither its header line nor its
/// body line survives into the receipt, while the prose around the block
/// does.
#[test]
fn pem_block_is_redacted_in_the_receipt() {
    let raw = format!(
        "key material follows:\n-----BEGIN PRIVATE KEY-----\n{SYNTHETIC_PEM_BODY_LINE}\n-----END PRIVATE KEY-----\nend of input"
    );
    let receipt = run(&json!({ "text": raw })).expect("a text payload must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["redacted"], json!(true));
    let shown = receipt["text"]
        .as_str()
        .expect("receipt text must be a string");
    assert!(shown.contains("[REDACTED]"), "placeholder missing: {shown}");
    assert!(
        !shown.contains("BEGIN PRIVATE KEY"),
        "PEM header leaked: {shown}"
    );
    assert!(
        !shown.contains(SYNTHETIC_PEM_BODY_LINE),
        "PEM body leaked: {shown}"
    );
    assert!(
        shown.contains("key material follows:"),
        "prose before the block must survive: {shown}"
    );
    assert!(
        shown.contains("end of input"),
        "prose after the block must survive: {shown}"
    );
    assert!(
        !receipt.to_string().contains(SYNTHETIC_PEM_BODY_LINE),
        "receipt leaked the PEM body: {receipt}"
    );
}

/// Clean text passes through untouched: the receipt text is byte for byte
/// the input, `redacted` is false, and the direct redaction agrees.
#[test]
fn clean_text_is_untouched() {
    let raw = "The nightly sync finished; the vault index and the session transcript are current.";
    let receipt = run(&json!({ "text": raw })).expect("a text payload must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["text"], json!(raw));
    assert_eq!(receipt["redacted"], json!(false));
    assert_eq!(redact(raw), raw);
}
