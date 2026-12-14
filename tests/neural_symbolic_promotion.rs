//! Wave-6 F82 — receipt checks for the bounded neural-symbolic promotion gate.
//!
//! Pure, in-process checks: no verifier runs, network, model or filesystem.
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads the receipt returned by `run`.

#[allow(dead_code)]
#[path = "../src/neural_symbolic_promotion.rs"]
mod neural_symbolic_promotion;

use neural_symbolic_promotion::{SCHEMA, Value, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{}'", key)),
        _ => panic!("expected an object, got {:?}", value),
    }
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(text) => text,
        _ => panic!("expected a string, got {:?}", value),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(number) => *number,
        _ => panic!("expected a number, got {:?}", value),
    }
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        _ => panic!("expected a boolean, got {:?}", value),
    }
}

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {:?}", value),
    }
}

fn verdict(verifier: &str, verdict: &str, tier: &str) -> Value {
    Value::Obj(vec![
        ("verifier".to_owned(), Value::Str(verifier.to_owned())),
        ("verdict".to_owned(), Value::Str(verdict.to_owned())),
        ("tier".to_owned(), Value::Str(tier.to_owned())),
        ("resolution".to_owned(), Value::Str(tier.to_owned())),
    ])
}

fn claim(id: &str, score: f64, verdicts: Vec<Value>) -> Value {
    Value::Obj(vec![
        ("claim_id".to_owned(), Value::Str(id.to_owned())),
        ("score".to_owned(), Value::Float(score)),
        ("verdicts".to_owned(), Value::Arr(verdicts)),
    ])
}

fn mixed_claims() -> Value {
    Value::Obj(vec![(
        "claims".to_owned(),
        Value::Arr(vec![
            // High score, no verifier run: must stay a candidate.
            claim("score-only", 0.99, vec![]),
            claim("proved", 0.1, vec![verdict("v-a", "PROVEN", "lsp")]),
            claim(
                "conflict",
                0.5,
                vec![
                    verdict("v-a", "PROVEN", "lsp"),
                    verdict("v-b", "REFUTED", "lexical"),
                ],
            ),
            claim("refuted", 0.8, vec![verdict("v-a", "REFUTED", "lsp")]),
            Value::Obj(vec![
                ("claim_id".to_owned(), Value::Str("tomb".to_owned())),
                ("tombstoned".to_owned(), Value::Bool(true)),
            ]),
        ]),
    )])
}

/// Pass: verdicts decide tiers, a high score launders nothing, conflicting
/// verdicts abstain, and the receipt reconciles.
#[test]
fn receipt_promotion_comes_only_from_a_verifier() {
    let received = run(&mixed_claims()).expect("claims must produce a receipt");
    assert_eq!(SCHEMA, "mn-neural-symbolic-promotion/1");
    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_num(field(&received, "offered")), 5);
    assert_eq!(as_num(field(&received, "proven")), 1);
    assert_eq!(as_num(field(&received, "refuted")), 2);
    assert_eq!(as_num(field(&received, "abstained")), 1);
    assert_eq!(as_num(field(&received, "pending")), 1);
    assert_eq!(as_num(field(&received, "confidence_laundered")), 0);
    assert_eq!(as_bool(field(&received, "reconciled")), true);

    let rows = as_arr(field(&received, "claims"));
    let score_only = &rows[0];
    assert_eq!(as_str(field(score_only, "state")), "pending");
    assert_eq!(as_str(field(score_only, "tier")), "proposed");
    assert_eq!(as_str(field(score_only, "resolution")), "candidate");
    assert!(matches!(field(score_only, "verifier"), Value::Null));

    let proved = &rows[1];
    assert_eq!(as_str(field(proved, "state")), "proven");
    assert_eq!(as_str(field(proved, "tier")), "lsp");
    assert_eq!(as_str(field(proved, "verifier")), "v-a");

    assert_eq!(as_str(field(&rows[2], "state")), "abstained");
    assert_eq!(as_str(field(&rows[2], "reason")), "conflicting-verdicts");
    assert_eq!(as_str(field(&rows[4], "reason")), "tombstoned");
}

/// Named refusal: every malformed claim or verdict is refused with an error
/// naming the row and field, and emits no receipt.
#[test]
fn receipt_malformed_claims_are_refused() {
    let bad = [
        Value::Obj(vec![]),
        Value::Obj(vec![("claims".to_owned(), Value::Null)]),
        Value::Obj(vec![(
            "claims".to_owned(),
            Value::Arr(vec![Value::Obj(vec![(
                "score".to_owned(),
                Value::Float(0.5),
            )])]),
        )]),
        Value::Obj(vec![(
            "claims".to_owned(),
            Value::Arr(vec![Value::Obj(vec![
                ("claim_id".to_owned(), Value::Str("c".to_owned())),
                ("score".to_owned(), Value::Float(1.5)),
            ])]),
        )]),
        Value::Obj(vec![(
            "claims".to_owned(),
            Value::Arr(vec![claim("c", 0.5, vec![verdict("v", "GUESS", "lsp")])]),
        )]),
        Value::Obj(vec![(
            "claims".to_owned(),
            Value::Arr(vec![Value::Obj(vec![
                ("claim_id".to_owned(), Value::Str("c".to_owned())),
                (
                    "verdicts".to_owned(),
                    Value::Arr(vec![Value::Obj(vec![
                        ("verdict".to_owned(), Value::Str("PROVEN".to_owned())),
                        ("tier".to_owned(), Value::Str("lsp".to_owned())),
                        ("resolution".to_owned(), Value::Str("exact".to_owned())),
                    ])]),
                ),
            ])]),
        )]),
    ];
    for input in &bad {
        let err = run(input).expect_err("malformed input must be refused");
        assert!(
            err.contains("claims") || err.contains("verdict") || err.contains("score"),
            "refusal must name the cause: {err}"
        );
    }
}

/// Honest empty: no claims means no promotions and a reconciled zero receipt;
/// an empty set cannot establish a clean record by itself.
#[test]
fn receipt_empty_claims_are_honest() {
    let received = run(&Value::Obj(vec![("claims".to_owned(), Value::Arr(vec![]))]))
        .expect("empty claims must produce a receipt");
    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_bool(field(&received, "empty")), true);
    for key in [
        "offered",
        "proven",
        "refuted",
        "abstained",
        "pending",
        "confidence_laundered",
    ] {
        assert_eq!(as_num(field(&received, key)), 0, "{key} must be zero");
    }
    assert_eq!(as_bool(field(&received, "reconciled")), true);
    assert!(as_arr(field(&received, "claims")).is_empty());
}
