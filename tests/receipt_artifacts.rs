//! Wave-6 F71 — receipt tests for the shareable receipt-artefact kernel.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified by this suite.

#[allow(dead_code)]
#[path = "../src/receipt_artifacts.rs"]
mod receipt_artifacts;

use receipt_artifacts::{Value, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing field {key} in {value:?}"))
}

fn as_str(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("expected string, got {value:?}"))
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        other => panic!("expected boolean, got {other:?}"),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(n) => *n,
        other => panic!("expected number, got {other:?}"),
    }
}

fn body() -> Value {
    Value::Obj(vec![
        ("commit".to_owned(), Value::Str("abc123".to_owned())),
        ("tests".to_owned(), Value::Num(3)),
        ("clean".to_owned(), Value::Bool(true)),
    ])
}

fn mint(label: &str, body: Value) -> Value {
    run(&Value::Obj(vec![
        ("action".to_owned(), Value::Str("mint".to_owned())),
        ("label".to_owned(), Value::Str(label.to_owned())),
        ("body".to_owned(), body),
    ]))
    .expect("mint with a well-formed body must produce a packet")
}

fn verify(body: Value, digest: &str) -> Result<Value, receipt_artifacts::Error> {
    run(&Value::Obj(vec![
        ("action".to_owned(), Value::Str("verify".to_owned())),
        ("body".to_owned(), body),
        ("packet_digest".to_owned(), Value::Str(digest.to_owned())),
    ]))
}

#[test]
fn verify_reproduces_a_minted_packet() {
    let packet = mint("change-1", body());
    let digest = as_str(field(&packet, "digest")).to_owned();

    assert_eq!(as_str(field(&packet, "schema")), "mn-receipt-artifact/1");
    assert_eq!(as_str(field(&packet, "verdict")), "minted");
    assert!(!digest.is_empty());

    let replay = verify(body(), &digest).expect("verify with the same body must succeed");
    assert_eq!(as_str(field(&replay, "verdict")), "reproduce");
    assert!(as_bool(field(&replay, "reproduced")));
    assert_eq!(as_str(field(&replay, "digest")), digest);
    assert_eq!(as_num(field(field(&replay, "counts"), "verified")), 1);
    assert!(as_bool(field(
        field(&replay, "invariant"),
        "reproduced_matches_verdict"
    )));
}

#[test]
fn tampered_body_is_a_named_refusal_never_a_reproduction() {
    let packet = mint("change-1", body());
    let digest = as_str(field(&packet, "digest")).to_owned();

    let tampered = Value::Obj(vec![
        ("commit".to_owned(), Value::Str("deadbeef".to_owned())),
        ("tests".to_owned(), Value::Num(3)),
        ("clean".to_owned(), Value::Bool(true)),
    ]);
    let replay = verify(tampered, &digest).expect("a mismatched body still produces a receipt");

    assert_eq!(as_str(field(&replay, "verdict")), "refused");
    assert_eq!(as_str(field(&replay, "reason")), "digest_mismatch");
    assert!(!as_bool(field(&replay, "reproduced")));
    assert_eq!(as_num(field(field(&replay, "counts"), "refused")), 1);
    assert!(as_bool(field(
        field(&replay, "invariant"),
        "refused_never_reproduces"
    )));
    // Missing digest is a hard refusal, not a guess.
    assert!(
        run(&Value::Obj(vec![
            ("action".to_owned(), Value::Str("verify".to_owned())),
            ("body".to_owned(), body()),
        ]))
        .is_err()
    );
}

#[test]
fn empty_body_mints_no_shareable_claim() {
    let packet = mint("empty", Value::Obj(Vec::new()));

    assert_eq!(as_str(field(&packet, "status")), "empty");
    assert_eq!(as_str(field(&packet, "verdict")), "empty");
    assert!(!as_bool(field(&packet, "reproduced")));
    assert_eq!(as_num(field(field(&packet, "counts"), "verified")), 0);

    let replay = verify(Value::Obj(Vec::new()), as_str(field(&packet, "digest")))
        .expect("an empty body still produces a receipt");
    assert_eq!(as_str(field(&replay, "verdict")), "empty");
    assert!(!as_bool(field(&replay, "reproduced")));
}
