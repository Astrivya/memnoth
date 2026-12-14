//! Focused receipt tests for the external-agent handshake core.
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Every test reads the receipt returned by `run`
//! or `attach`, because that is the contract a caller actually sees.

#[path = "../src/acp_handshake.rs"]
mod acp_handshake;

use acp_handshake::{Handshake, SCHEMA, attach, run};
use serde_json::{Value, json};

/// A handshake on the supported protocol with a passing policy check
/// attaches, and the receipt carries the policy receipt id from the
/// input of `run`.
#[test]
fn valid_handshake_attached() {
    let handshake = Handshake {
        agent: "external-agent".to_string(),
        protocol: "acp/1".to_string(),
        policy_ok: true,
    };
    let receipt = attach(&handshake);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["attached"], json!(true));
    assert_eq!(receipt["status"], json!("attached"));
    assert_eq!(receipt["refusal"], Value::Null);
    assert_eq!(receipt["agent"], json!("external-agent"));
    assert_eq!(receipt["protocol"], json!("acp/1"));
    assert_eq!(receipt["policy_ok"], json!(true));

    let receipt = run(&json!({
        "agent": "external-agent",
        "protocol": "acp/1",
        "policy_ok": true,
        "policy_receipt_id": "policy-receipt-1",
    }))
    .expect("a valid handshake must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["attached"], json!(true));
    assert_eq!(receipt["status"], json!("attached"));
    assert_eq!(receipt["refusal"], Value::Null);
    assert_eq!(
        receipt["policy_receipt_id"],
        json!("policy-receipt-1"),
        "the receipt carries the policy receipt id from the input"
    );
}

/// Any protocol other than the supported one is refused by name, even
/// when the policy check passed.
#[test]
fn wrong_protocol_refused_named() {
    let handshake = Handshake {
        agent: "external-agent".to_string(),
        protocol: "a2a/1".to_string(),
        policy_ok: true,
    };
    let receipt = attach(&handshake);
    assert_eq!(receipt["attached"], json!(false));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["refusal"], json!("wrong_protocol"));
    assert_eq!(receipt["refusals"], json!(["wrong_protocol"]));
    let reason = receipt["reason"].as_str().expect("reason is a string");
    assert!(reason.contains("wrong protocol"), "{reason}");
    assert!(reason.contains("acp/1"), "{reason}");

    let receipt = run(&json!({
        "agent": "external-agent",
        "protocol": "a2a/1",
        "policy_ok": true,
        "policy_receipt_id": "policy-receipt-2",
    }))
    .expect("a refused handshake must still produce a receipt");
    assert_eq!(receipt["attached"], json!(false));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["refusal"], json!("wrong_protocol"));
    assert_eq!(receipt["policy_receipt_id"], json!("policy-receipt-2"));
}

/// On the supported protocol, a policy check that did not pass is
/// refused by name; the receipt still carries the policy receipt id
/// from the input so the refusal can be audited.
#[test]
fn policy_not_ok_refused() {
    let handshake = Handshake {
        agent: "external-agent".to_string(),
        protocol: "acp/1".to_string(),
        policy_ok: false,
    };
    let receipt = attach(&handshake);
    assert_eq!(receipt["attached"], json!(false));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["refusal"], json!("policy_not_ok"));
    assert_eq!(receipt["refusals"], json!(["policy_not_ok"]));
    let reason = receipt["reason"].as_str().expect("reason is a string");
    assert!(reason.contains("policy"), "{reason}");

    let receipt = run(&json!({
        "agent": "external-agent",
        "protocol": "acp/1",
        "policy_ok": false,
        "policy_receipt_id": "policy-receipt-3",
    }))
    .expect("a refused handshake must still produce a receipt");
    assert_eq!(receipt["attached"], json!(false));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["refusal"], json!("policy_not_ok"));
    assert_eq!(receipt["policy_receipt_id"], json!("policy-receipt-3"));
}
