//! HA-40 receipts: a signed tail checkpoint verifies offline, a truncated
//! tail is detected, and a fork resealed without the secret is refused.
//!
//! These are integrity checks on the seal, not claims about a live audit
//! service. The verifier needs only the presented events, the checkpoint,
//! and the shared secret: no account, no network, no clock.
//!
//! The module is included by path so this suite compiles and runs before
//! the library wiring lands. Once `pub mod tail_checkpoint;` is in
//! `src/lib.rs`, this file can switch to
//! `use memnoth::tail_checkpoint::…` without changing a test body.

#[path = "../src/tail_checkpoint.rs"]
mod tail_checkpoint;

use serde_json::{Value, json};
use tail_checkpoint::{SCHEMA, checkpoint, run, verify};

const SECRET: &str = "tail-checkpoint-test-secret";

fn sample_events() -> Vec<String> {
    vec![
        "boot".to_string(),
        "login:alice".to_string(),
        "write:file-a".to_string(),
        "rotate:key".to_string(),
    ]
}

/// Receipt 1: an intact chain verifies — directly, and through `run`.
#[test]
fn intact_chain_verifies_receipt() {
    let events = sample_events();
    let cp = checkpoint(&events, SECRET);

    assert_eq!(cp["schema"], json!(SCHEMA));
    assert_eq!(cp["event_count"], json!(4));
    for field in ["head_hash", "sig"] {
        let text = cp[field].as_str().expect("sealed field is a string");
        assert_eq!(text.len(), 64, "{field} is a 32-byte digest, hex encoded");
        assert!(
            text.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "{field} must be lowercase hex"
        );
    }
    assert_ne!(
        cp["head_hash"], cp["sig"],
        "the unkeyed head and the keyed signature are different digests"
    );

    assert!(
        verify(&events, &cp, SECRET),
        "the intact chain must verify under the sealing secret"
    );
    assert!(
        !verify(&events, &cp, "a-different-secret"),
        "a different secret must not verify the same checkpoint"
    );

    let sealed = run(&json!({
        "op": "checkpoint",
        "events": events.clone(),
        "secret": SECRET,
    }))
    .expect("checkpoint receipt");
    assert_eq!(sealed["schema"], json!(SCHEMA));
    assert_eq!(sealed["ok"], json!(true));
    assert_eq!(sealed["checkpoint"], cp);

    let verified = run(&json!({
        "op": "verify",
        "events": events,
        "checkpoint": cp,
        "secret": SECRET,
    }))
    .expect("verify receipt");
    assert_eq!(verified["ok"], json!(true));
    assert_eq!(verified["event_count"], json!(4));
    assert_eq!(verified["checkpoint_event_count"], json!(4));
}

/// Receipt 2: dropping events from the tail is detected, however the
/// presented list and the checkpoint count are adjusted.
#[test]
fn truncated_tail_detected_receipt() {
    let events = sample_events();
    let cp = checkpoint(&events, SECRET);
    assert!(verify(&events, &cp, SECRET));

    let truncated: Vec<String> = events[..2].to_vec();
    assert!(
        !verify(&truncated, &cp, SECRET),
        "fewer events than the sealed count must not verify"
    );
    assert!(
        !verify(&[], &cp, SECRET),
        "the empty tail must not verify against a 4-event seal"
    );

    // Rewriting the count to match the short list does not help: the head
    // sealed over the full chain is still the one compared.
    let mut short_count = cp.clone();
    short_count["event_count"] = json!(2);
    assert!(
        !verify(&truncated, &short_count, SECRET),
        "a rewritten count must not rescue a truncated tail"
    );

    // Appending past the sealed tail is the same mismatch in reverse.
    let mut extended = events.clone();
    extended.push("write:file-b".to_string());
    assert!(
        !verify(&extended, &cp, SECRET),
        "events past the sealed tail must not verify"
    );

    let receipt = run(&json!({
        "op": "verify",
        "events": truncated,
        "checkpoint": cp,
        "secret": SECRET,
    }))
    .expect("a truncated tail is a receipt, not an error");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["event_count"], json!(2));
    assert_eq!(receipt["checkpoint_event_count"], json!(4));
}

/// Receipt 3: a forked (reordered) tail fails the head, and a fork
/// resealed without the secret fails the signature — the head is unkeyed
/// and recomputable, the seal is not.
#[test]
fn resealed_fork_without_secret_refused_receipt() {
    let events = sample_events();
    let cp = checkpoint(&events, SECRET);

    let mut forked = events.clone();
    forked.swap(1, 2);
    assert!(
        !verify(&forked, &cp, SECRET),
        "reordered events must fail against the original head"
    );

    // The attacker recomputes the correct head for the fork — anyone can,
    // the chain is unkeyed — but can only seal it under a guessed secret.
    let resealed: Value = checkpoint(&forked, "attacker-guess");
    assert_ne!(
        resealed["head_hash"], cp["head_hash"],
        "the fork has its own, correctly recomputed head"
    );
    assert!(
        verify(&forked, &resealed, "attacker-guess"),
        "the reseal is a valid seal under the guessed secret, so refusal \
         under the real secret is the signature check, not the head"
    );
    assert!(
        !verify(&forked, &resealed, SECRET),
        "a fork resealed without the secret must be refused"
    );

    // Keeping the original signature and swapping in the fork head fails
    // the same check from the other side.
    let mut forged = cp.clone();
    forged["head_hash"] = resealed["head_hash"].clone();
    assert!(
        !verify(&forked, &forged, SECRET),
        "the original signature does not cover the fork head"
    );

    let receipt = run(&json!({
        "op": "verify",
        "events": forked,
        "checkpoint": resealed,
        "secret": SECRET,
    }))
    .expect("a refused reseal is a receipt, not an error");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["event_count"], json!(4));
    assert_eq!(receipt["checkpoint_event_count"], json!(4));
}
