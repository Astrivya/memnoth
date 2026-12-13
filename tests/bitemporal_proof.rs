//! F93 receipt tests for bi-temporal proof packs.
//!
//! Compiled with plain `rustc --test` as well as `cargo test`: the module is
//! pulled in by path so no change to `src/lib.rs` is needed to run these.

#[path = "../src/bitemporal_proof.rs"]
mod bitemporal_proof;

use bitemporal_proof::{Assertion, Value, from_json, pack, verify};

fn sample() -> Assertion {
    Assertion {
        valid_ms: 1_735_689_600_123,
        known_ms: 1_735_689_742_987,
        claim: "the signing key was rotated on tuesday".to_string(),
    }
}

#[test]
fn valid_and_known_times_round_trip_as_distinct_dimensions() {
    let assertion = sample();
    let sealed = pack(&assertion, "correct horse");

    assert!(verify(&sealed, "correct horse"));

    let Value::Obj(fields) = &sealed else {
        panic!("a proof pack is a JSON object");
    };
    assert_ne!(assertion.valid_ms, assertion.known_ms);
    assert_eq!(
        fields.get("valid_ms"),
        Some(&Value::Num(assertion.valid_ms))
    );
    assert_eq!(
        fields.get("known_ms"),
        Some(&Value::Num(assertion.known_ms))
    );
    assert_eq!(
        fields.get("claim"),
        Some(&Value::Str(assertion.claim.clone()))
    );
}

#[test]
fn tampering_or_a_wrong_secret_fails_verification() {
    let assertion = sample();
    let sealed = pack(&assertion, "correct horse");
    assert!(verify(&sealed, "correct horse"));

    let Value::Obj(fields) = &sealed else {
        panic!("a proof pack is a JSON object");
    };

    let mut claim_tamper = fields.clone();
    claim_tamper.insert(
        "claim".to_string(),
        Value::Str("a different claim".to_string()),
    );
    assert!(!verify(&Value::Obj(claim_tamper), "correct horse"));

    let mut valid_tamper = fields.clone();
    valid_tamper.insert("valid_ms".to_string(), Value::Num(assertion.valid_ms + 1));
    assert!(!verify(&Value::Obj(valid_tamper), "correct horse"));

    let mut known_tamper = fields.clone();
    known_tamper.insert("known_ms".to_string(), Value::Num(assertion.known_ms - 1));
    assert!(!verify(&Value::Obj(known_tamper), "correct horse"));

    let mut swapped = fields.clone();
    swapped.insert("valid_ms".to_string(), Value::Num(assertion.known_ms));
    swapped.insert("known_ms".to_string(), Value::Num(assertion.valid_ms));
    assert!(!verify(&Value::Obj(swapped), "correct horse"));

    let mut tag_tamper = fields.clone();
    tag_tamper.insert("tag".to_string(), Value::Str("00".repeat(32)));
    assert!(!verify(&Value::Obj(tag_tamper), "correct horse"));

    let mut extra_field = fields.clone();
    extra_field.insert(
        "note".to_string(),
        Value::Str("unauthenticated".to_string()),
    );
    assert!(!verify(&Value::Obj(extra_field), "correct horse"));

    assert!(!verify(&sealed, "wrong horse"));
}

#[test]
fn offline_verification_needs_only_the_pack_and_the_secret() {
    let assertion = sample();
    let sealed = pack(&assertion, "correct horse");

    // The receipt travels as plain text: no network, no vault, no clock.
    let wire = sealed.to_json();
    let received = from_json(&wire).expect("receipt text parses");
    assert_eq!(received, sealed);

    // Verification reads only the received value and the shared secret. A
    // second independent parse has no access to the original assertion.
    let replayed = from_json(&wire).expect("receipt text parses again");
    assert!(verify(&replayed, "correct horse"));
    assert!(!verify(&replayed, "wrong horse"));
}
