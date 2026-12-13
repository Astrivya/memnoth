//! Focused tests for the standalone verified-expiry rechecker.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once the module is exported from the library, this file
//! can switch to `use memnoth::verified_expiry::…` without changing a test
//! body. Every test reads the receipt returned by `run`, because the receipt
//! is the contract a caller actually sees.

#[path = "../src/verified_expiry.rs"]
mod verified_expiry;

use serde_json::{Value, json};
use verified_expiry::{Decision, Fact, SCHEMA, recheck, run, run_json};

fn sample_fact() -> Fact {
    Fact {
        id: "fact-7".to_string(),
        evidence_hash: "sha256:aaa111".to_string(),
        expires_at: 1_800_000_000_000,
    }
}

fn args(current: &str) -> Value {
    json!({
        "fact": {
            "id": "fact-7",
            "evidence_hash": "sha256:aaa111",
            "expires_at": 1_800_000_000_000_i64
        },
        "current_evidence_hash": current
    })
}

/// Unchanged evidence keeps the fact: the decision is `Kept` and the receipt
/// reports `status: kept` with the unchanged hash on both sides.
#[test]
fn unchanged_evidence_keeps_the_fact() {
    let fact = sample_fact();
    let decision = recheck(&fact, &fact.evidence_hash);
    match &decision {
        Decision::Kept { fact: kept, reason } => {
            assert_eq!(kept, &fact);
            assert!(reason.contains("still verified"));
        }
        other => panic!("expected a kept decision, got {other:?}"),
    }
    assert!(!decision.is_expired());
    assert_eq!(decision.status(), "kept");
    assert_eq!(decision.reason_code(), "evidence_unchanged");

    let receipt = run(&args("sha256:aaa111")).expect("unchanged evidence must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("kept"));
    assert_eq!(receipt["expired"], json!(false));
    assert_eq!(receipt["id"], json!("fact-7"));
    assert_eq!(receipt["evidence_hash"], json!("sha256:aaa111"));
    assert_eq!(receipt["current_evidence_hash"], json!("sha256:aaa111"));

    // The string entry point produces the same receipt as the Value entry point.
    let receipt_from_string = run_json(&args("sha256:aaa111").to_string()).expect("string args");
    assert_eq!(receipt_from_string, receipt);
}

/// Changed evidence expires the fact: the decision is `Expired` and the
/// receipt records the new hash alongside the one the fact was verified with.
#[test]
fn changed_evidence_expires_the_fact() {
    let fact = sample_fact();
    let decision = recheck(&fact, "sha256:bbb222");
    assert!(decision.is_expired());
    assert_eq!(decision.status(), "expired");
    assert_eq!(decision.reason_code(), "evidence_changed");
    assert!(decision.reason().contains("sha256:aaa111"));
    assert!(decision.reason().contains("sha256:bbb222"));

    let receipt = run(&args("sha256:bbb222")).expect("changed evidence must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("expired"));
    assert_eq!(receipt["expired"], json!(true));
    assert_eq!(receipt["evidence_hash"], json!("sha256:aaa111"));
    assert_eq!(receipt["current_evidence_hash"], json!("sha256:bbb222"));
}

/// Expiry is honest, not silent: the receipt still names the fact, keeps its
/// recorded deadline, and carries a non-empty reason that explains the change.
/// A kept fact is equally explicit — it does not rely on an absent expiry.
#[test]
fn expiry_is_honest_not_silent() {
    let expired = run(&args("sha256:bbb222")).expect("expired receipt");
    let object = expired.as_object().expect("receipt is a JSON object");
    for field in [
        "id",
        "status",
        "expired",
        "reason_code",
        "reason",
        "evidence_hash",
        "current_evidence_hash",
        "expires_at",
    ] {
        assert!(object.contains_key(field), "receipt must report '{field}'");
    }
    assert_eq!(expired["id"], json!("fact-7"));
    assert_eq!(expired["expires_at"], json!(1_800_000_000_000_i64));
    assert_eq!(expired["reason_code"], json!("evidence_changed"));
    let reason = expired["reason"].as_str().expect("reason is a string");
    assert!(!reason.is_empty());
    assert!(reason.contains("fact 'fact-7'"));
    assert!(reason.contains("evidence changed"));

    let kept = run(&args("sha256:aaa111")).expect("kept receipt");
    assert_eq!(kept["status"], json!("kept"));
    assert_eq!(kept["reason_code"], json!("evidence_unchanged"));
    assert!(
        kept["reason"].as_str().is_some_and(|text| !text.is_empty()),
        "a kept fact must say why it is still valid"
    );
}
