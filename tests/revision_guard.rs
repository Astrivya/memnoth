//! Receipt tests for the revision-token concurrent-write core (MC-43).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `revision_guard` is exported from the
//! library, this file can switch to `use memnoth::revision_guard::…`
//! without changing a test body. Every test reads the receipt returned by
//! `write` or `run`, because the receipt is the contract a writer acts on.

#[path = "../src/revision_guard.rs"]
mod revision_guard;

use revision_guard::{DocState, SCHEMA, fnv1a_checksum, run, write};
use serde_json::{Value, json};

/// The same write through the JSON entry point, for adapter parity.
fn receipt_via_run(state: &DocState, expected: &str, new_content: &str) -> Value {
    run(&json!({
        "checksum": state.checksum,
        "expected_checksum": expected,
        "new_content": new_content,
        "read_only": state.read_only,
    }))
    .expect("a well-formed write request must produce a receipt")
}

/// A writer presenting the token it captured when it opened the document
/// applies cleanly, and the receipt hands back the next token.
#[test]
fn matching_revision_applies() {
    let state = DocState::new("hello", false);
    let expected = state.checksum.clone();
    let new_content = "hello, world";

    let receipt = write(&state, &expected, new_content);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("applied"));
    assert_eq!(receipt["ok"], json!(true));
    assert_eq!(receipt["applied"], json!(true));
    assert_eq!(receipt["refused"], json!(false));
    assert_eq!(receipt["expected_checksum"], json!(expected));
    assert_eq!(receipt["actual_checksum"], json!(expected));
    let new_checksum = fnv1a_checksum(new_content);
    assert_ne!(new_checksum, expected);
    assert_eq!(receipt["new_checksum"], json!(new_checksum));
    assert_eq!(receipt["checksum"], json!(new_checksum));
    assert_eq!(receipt["new_content"], json!(new_content));

    let via_run = receipt_via_run(&state, &expected, new_content);
    assert_eq!(via_run["status"], json!("applied"));
    assert_eq!(via_run["new_checksum"], json!(new_checksum));
}

/// A writer holding a stale token is refused by name: the receipt names
/// the expected checksum it presented and the actual checksum the
/// document now holds, and no new content is applied over the intervening
/// edit.
#[test]
fn stale_revision_conflicts_named() {
    let state = DocState::new("hello, world", false);
    let stale = fnv1a_checksum("hello");
    assert_ne!(stale, state.checksum);

    let receipt = write(&state, &stale, "hello, again");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["applied"], json!(false));
    assert_eq!(receipt["refused"], json!(true));
    assert_eq!(receipt["code"], json!("REVISION_CONFLICT"));
    assert_eq!(receipt["expected_checksum"], json!(stale));
    assert_eq!(receipt["actual_checksum"], json!(state.checksum));
    assert_eq!(receipt["new_checksum"], Value::Null);
    let reason: &str = receipt["reason"]
        .as_str()
        .expect("a conflict names its reason");
    assert!(
        reason.contains("REVISION_CONFLICT"),
        "reason must name the conflict code"
    );
    assert!(
        reason.contains(&stale),
        "reason must name the expected checksum"
    );
    assert!(
        reason.contains(&state.checksum),
        "reason must name the actual checksum"
    );

    let via_run = receipt_via_run(&state, &stale, "hello, again");
    assert_eq!(via_run["code"], json!("REVISION_CONFLICT"));
    assert_eq!(via_run["expected_checksum"], json!(stale));
    assert_eq!(via_run["actual_checksum"], json!(state.checksum));
}

/// A read-only document refuses even a write presenting the current
/// token: matching the revision does not buy a write where writes are
/// refused outright.
#[test]
fn read_only_refuses() {
    let state = DocState::new("hello", true);
    let expected = state.checksum.clone();

    let receipt = write(&state, &expected, "hello, world");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["applied"], json!(false));
    assert_eq!(receipt["refused"], json!(true));
    assert_eq!(receipt["code"], json!("READ_ONLY"));
    assert_eq!(receipt["read_only"], json!(true));
    assert_eq!(receipt["actual_checksum"], json!(expected));
    assert_eq!(receipt["new_checksum"], Value::Null);
    let reason: &str = receipt["reason"]
        .as_str()
        .expect("a refusal names its reason");
    assert!(
        reason.contains("READ_ONLY"),
        "reason must name the read-only code"
    );

    let via_run = receipt_via_run(&state, &expected, "hello, world");
    assert_eq!(via_run["code"], json!("READ_ONLY"));
    assert_eq!(via_run["applied"], json!(false));
}
