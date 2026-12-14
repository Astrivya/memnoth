//! F127: voice/push approvals admit only a packet they are bound to, and only
//! while it is fresh.
//!
//! Each test reads the receipt returned by `decide`/`run`, because the receipt
//! is the contract a caller sees: a bound-and-fresh approval is admitted, a
//! hash for some other packet is refused as a mismatch, and a correctly bound
//! approval presented at or after expiry is refused as expired.

#[path = "../src/push_approvals.rs"]
mod push_approvals;

use push_approvals::{
    Packet, REASON_BOUND_AND_FRESH, REASON_EXPIRED, REASON_HASH_MISMATCH, SCHEMA, decide, run,
    sha256_hex,
};
use serde_json::{Value, json};

/// SHA-256("abc"), the standard test vector.
const ABC_HASH: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
/// SHA-256 of the 56-byte FIPS 180-4 example, exercising multi-block padding.
const LONG_HASH: &str = "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1";
const LONG_TEXT: &str = "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";

fn packet() -> Packet {
    Packet {
        text: "abc".to_string(),
        expires_at_ms: 2_000,
    }
}

fn args(approved_hash: &str, now_ms: u64) -> Value {
    json!({
        "packet": {"text": "abc", "expires_at_ms": 2_000_u64},
        "approved_hash": approved_hash,
        "now_ms": now_ms,
    })
}

/// A hash bound to the exact packet text, presented before expiry, admits it.
#[test]
fn bound_and_fresh_approval_is_admitted() {
    // The hand-rolled SHA-256 must match the standard vectors first.
    assert_eq!(sha256_hex(b"abc"), ABC_HASH);
    assert_eq!(sha256_hex(LONG_TEXT.as_bytes()), LONG_HASH);
    assert_eq!(packet().hash(), ABC_HASH);

    let receipt = decide(&packet(), ABC_HASH, 1_999);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["admitted"], json!(true));
    assert_eq!(receipt["allowed"], json!(true));
    assert_eq!(receipt["status"], json!("admitted"));
    assert_eq!(receipt["reason_code"], json!(REASON_BOUND_AND_FRESH));
    assert_eq!(receipt["packet_hash"], json!(ABC_HASH));
    assert_eq!(receipt["approved_hash"], json!(ABC_HASH));
    assert_eq!(receipt["expires_at_ms"], json!(2_000_u64));
    assert_eq!(receipt["now_ms"], json!(1_999_u64));

    let via_run = run(&args(ABC_HASH, 1_999)).expect("bound, fresh approval must run");
    assert_eq!(via_run, receipt);
}

/// An approval hash for a different packet refuses, even while fresh.
#[test]
fn wrong_hash_is_refused() {
    let wrong = "0".repeat(64);
    let receipt = decide(&packet(), &wrong, 1_000);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["admitted"], json!(false));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["reason_code"], json!(REASON_HASH_MISMATCH));
    assert_eq!(receipt["packet_hash"], json!(ABC_HASH));
    assert_eq!(receipt["approved_hash"], json!(wrong));
    let reason = receipt["reason"].as_str().expect("reason is a string");
    assert!(reason.contains(&wrong), "reason names the approved hash");
    assert!(reason.contains(ABC_HASH), "reason names the packet hash");

    let via_run = run(&args(&wrong, 1_000)).expect("mismatched approval must still receipt");
    assert_eq!(via_run, receipt);
}

/// A correctly bound approval at or after expiry refuses: expiry is a
/// deadline, and the expiry instant itself is already too late.
#[test]
fn expired_approval_is_refused() {
    for now_ms in [2_000_u64, 2_001, u64::MAX] {
        let receipt = decide(&packet(), ABC_HASH, now_ms);
        assert_eq!(receipt["schema"], json!(SCHEMA));
        assert_eq!(receipt["admitted"], json!(false), "now_ms={now_ms}");
        assert_eq!(receipt["status"], json!("refused"), "now_ms={now_ms}");
        assert_eq!(
            receipt["reason_code"],
            json!(REASON_EXPIRED),
            "now_ms={now_ms}"
        );
        assert_eq!(receipt["packet_hash"], json!(ABC_HASH));
        assert_eq!(receipt["expires_at_ms"], json!(2_000_u64));
        assert_eq!(receipt["now_ms"], json!(now_ms));
        let reason = receipt["reason"].as_str().expect("reason is a string");
        assert!(reason.contains("expired at 2000 ms"), "reason: {reason}");
    }

    let via_run = run(&args(ABC_HASH, 2_000)).expect("expired approval must still receipt");
    assert_eq!(via_run["admitted"], json!(false));
    assert_eq!(via_run["reason_code"], json!(REASON_EXPIRED));
}
