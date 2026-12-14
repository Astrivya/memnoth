//! MC-28 — receipt tests for the audience + `kid` admission core.
//!
//! Three receipts: a token with the exact audience, a known `kid` and an
//! unrevoked sequence is admitted; a wrong audience is refused by name;
//! and a revoked sequence is refused even with a valid `kid`. The module
//! is included by path so this test needs no `lib.rs` wiring and compiles
//! on its own with plain `rustc --test`.

#[path = "../src/audience_kid.rs"]
mod audience_kid;

use audience_kid::{Token, Value};

const AUD: &str = "https://memnoth.example/mcp";
const KID: &str = "kid-2026-01";

fn token(aud: &str, kid: &str, revoked_seq: u64) -> Token {
    Token {
        aud: aud.to_string(),
        kid: kid.to_string(),
        revoked_seq,
    }
}

fn known_kids() -> Vec<String> {
    vec![KID.to_string(), "kid-2026-02".to_string()]
}

fn reason(receipt: &Value) -> &str {
    receipt
        .get("reason")
        .and_then(Value::as_str)
        .expect("reason string")
}

#[test]
fn valid_token_admitted() {
    let receipt = audience_kid::admit(&token(AUD, KID, 7), AUD, &known_kids(), &[3, 9]);
    assert_eq!(
        receipt.get("schema").and_then(Value::as_str),
        Some("mn-audience-kid/1")
    );
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(receipt.get("admitted").and_then(Value::as_bool), Some(true));
    assert_eq!(
        receipt.get("outcome").and_then(Value::as_str),
        Some("admitted")
    );
    assert_eq!(reason(&receipt), "admitted");
    assert_eq!(receipt.get("aud").and_then(Value::as_str), Some(AUD));
    assert_eq!(receipt.get("kid").and_then(Value::as_str), Some(KID));
    assert_eq!(receipt.get("revoked_seq").and_then(Value::as_u64), Some(7));

    // The same judgement through the JSON-shaped entry point.
    let via_run = audience_kid::run(&Value::obj([
        (
            "token",
            Value::obj([
                ("aud", Value::Str(AUD.to_string())),
                ("kid", Value::Str(KID.to_string())),
                ("revoked_seq", Value::Num(7)),
            ]),
        ),
        ("expected_aud", Value::Str(AUD.to_string())),
        (
            "known_kids",
            Value::Arr(
                known_kids()
                    .into_iter()
                    .map(Value::Str)
                    .collect::<Vec<Value>>(),
            ),
        ),
        (
            "revoked_seqs",
            Value::Arr(vec![Value::Num(3), Value::Num(9)]),
        ),
    ]))
    .expect("a well-formed admission call must receipt");
    assert_eq!(via_run, receipt);
}

#[test]
fn wrong_audience_refused() {
    // A known `kid` and an unrevoked sequence cannot rescue a token issued
    // for a different audience — including a near miss of the right one.
    for aud in [
        "https://memnoth.example/other",
        "https://memnoth.example/mcp/",
        "https://MEMNOTH.example/mcp",
        "memnoth-mcp",
    ] {
        let receipt = audience_kid::admit(&token(aud, KID, 7), AUD, &known_kids(), &[3, 9]);
        assert_eq!(
            receipt.get("admitted").and_then(Value::as_bool),
            Some(false),
            "{aud}"
        );
        assert_eq!(
            receipt.get("outcome").and_then(Value::as_str),
            Some("refused"),
            "{aud}"
        );
        assert_eq!(reason(&receipt), "wrong_audience", "{aud}");
        assert!(
            receipt.to_json().contains("wrong_audience"),
            "{aud}: refusal not named in receipt"
        );
    }
}

#[test]
fn revoked_seq_refused_even_with_valid_kid() {
    // Correct audience, known `kid`, revoked sequence: refused by name.
    let receipt = audience_kid::admit(&token(AUD, KID, 7), AUD, &known_kids(), &[3, 7, 9]);
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(false));
    assert_eq!(
        receipt.get("admitted").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(reason(&receipt), "revoked");

    // Re-presenting the same sequence under the other known `kid` is
    // laundering, not a fresh token: still refused as revoked.
    let relabelled = audience_kid::admit(
        &token(AUD, "kid-2026-02", 7),
        AUD,
        &known_kids(),
        &[3, 7, 9],
    );
    assert_eq!(
        relabelled.get("admitted").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(reason(&relabelled), "revoked");
}
