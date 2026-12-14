//! Wave-6 F148 — receipt checks for shared sessions and provenance packets.
//!
//! Pure, in-process checks: no network, no model, no filesystem. The module is
//! included by path so this test needs no `lib.rs` wiring; the exact one-line
//! wiring diff is reported separately for the parent session. Every test reads
//! the receipt returned by `run`, because the receipt is the contract a caller
//! actually sees: a claim enters shared memory only when a different person
//! approved it.

#[path = "../src/shared_sessions.rs"]
mod shared_sessions;

use serde_json::{Value, json};
use shared_sessions::{Packet, SCHEMA, admit, run};

fn packet(author: &str, approver: Option<&str>, claim: &str) -> Packet {
    Packet {
        author: author.to_string(),
        approver: approver.map(str::to_string),
        claim: claim.to_string(),
    }
}

/// A packet whose approver differs from its author is admitted: `admit`
/// holds, and the receipt reports the packet as admitted with both people
/// named.
#[test]
fn receipt_distinct_author_and_approver_is_admitted() {
    let p = packet("alice", Some("bob"), "the deploy window moved to friday");
    assert!(admit(&p), "a different approver must admit the packet");

    let args = json!({
        "packets": [{
            "author": "alice",
            "approver": "bob",
            "claim": "the deploy window moved to friday",
        }],
    });
    let receipt = run(&args).expect("reviewed packet must produce a receipt");
    // The JSON-string convenience entry point yields the very same receipt.
    let from_text = shared_sessions::run_json(&args.to_string()).expect("run_json receipt");
    assert_eq!(from_text, receipt);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["count"], json!(1));
    assert_eq!(receipt["admitted_count"], json!(1));
    assert_eq!(receipt["refused_count"], json!(0));

    let verdict = &receipt["packets"][0];
    assert_eq!(verdict["author"], json!("alice"));
    assert_eq!(verdict["approver"], json!("bob"));
    assert_eq!(verdict["claim"], json!("the deploy window moved to friday"));
    assert_eq!(verdict["admitted"], json!(true));
    assert_eq!(verdict["status"], json!("admitted"));
    assert_eq!(verdict["verdict"], json!("admitted"));
    assert_eq!(verdict["reason_code"], json!("admitted"));
    let reason = verdict["reason"].as_str().expect("reason is a string");
    assert!(
        reason.contains("bob"),
        "reason names the approver: {reason}"
    );
    assert_eq!(receipt["verdicts"][0], *verdict);
}

/// Self-approval is refused: the author cannot approve their own claim into
/// shared memory. The receipt still names the packet so the refusal is
/// auditable rather than silent.
#[test]
fn receipt_self_approval_is_refused() {
    let p = packet("alice", Some("alice"), "the deploy window moved to friday");
    assert!(!admit(&p), "self-approval must not admit the packet");

    let receipt = run(&json!({
        "packets": [{
            "author": "alice",
            "approver": "alice",
            "claim": "the deploy window moved to friday",
        }],
    }))
    .expect("self-approved packet must produce a refusal receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["admitted_count"], json!(0));
    assert_eq!(receipt["refused_count"], json!(1));

    let verdict = &receipt["packets"][0];
    assert_eq!(verdict["author"], json!("alice"));
    assert_eq!(verdict["approver"], json!("alice"));
    assert_eq!(verdict["claim"], json!("the deploy window moved to friday"));
    assert_eq!(verdict["admitted"], json!(false));
    assert_eq!(verdict["status"], json!("refused"));
    assert_eq!(verdict["reason_code"], json!("self_approval"));
    let reason = verdict["reason"].as_str().expect("reason is a string");
    assert!(!reason.is_empty());
    assert!(
        reason.contains("own claim"),
        "reason explains the refusal: {reason}"
    );
}

/// A packet with no approver is refused, whether the field is absent or
/// null: nobody reviewed it, so it does not enter shared memory. The claim
/// stays named in the receipt with a null approver.
#[test]
fn receipt_missing_approver_is_refused() {
    let absent = packet("alice", None, "the deploy window moved to friday");
    assert!(
        !admit(&absent),
        "a missing approver must not admit the packet"
    );

    for args in [
        // No `approver` key at all.
        json!({"packets": [{"author": "alice", "claim": "the deploy window moved to friday"}]}),
        // An explicit null approver is the same absence.
        json!({"packets": [{"author": "alice", "approver": null, "claim": "the deploy window moved to friday"}]}),
    ] {
        let receipt: Value = run(&args).expect("unreviewed packet must produce a refusal receipt");
        assert_eq!(receipt["schema"], json!(SCHEMA));
        assert_eq!(receipt["admitted_count"], json!(0), "args: {args}");
        assert_eq!(receipt["refused_count"], json!(1), "args: {args}");

        let verdict = &receipt["packets"][0];
        assert_eq!(verdict["author"], json!("alice"));
        assert_eq!(verdict["approver"], Value::Null);
        assert_eq!(verdict["claim"], json!("the deploy window moved to friday"));
        assert_eq!(verdict["admitted"], json!(false));
        assert_eq!(verdict["status"], json!("refused"));
        assert_eq!(verdict["reason_code"], json!("missing_approver"));
        let reason = verdict["reason"].as_str().expect("reason is a string");
        assert!(!reason.is_empty());
        assert!(
            reason.contains("no approver"),
            "reason explains the refusal: {reason}"
        );
    }
}
