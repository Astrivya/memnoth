//! Wave-6 F86 — executing receipt tests for proof-carrying summaries.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing file is modified.
//! Every case reads a receipt, because the receipt is what a caller sees.

#[allow(dead_code)]
#[path = "../src/summary_proof.rs"]
mod summary_proof;

use summary_proof::{Claim, SCHEMA, Value, drill, run, summarise};

fn f<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing field {key}"))
}

fn leaf(text: &str, span: &str, ledger_id: &str) -> Claim {
    Claim::Leaf {
        text: text.to_owned(),
        span: span.to_owned(),
        ledger_id: ledger_id.to_owned(),
    }
}

fn claim_value(claim: &Claim) -> Value {
    match claim {
        Claim::Leaf {
            text,
            span,
            ledger_id,
        } => Value::Obj(vec![
            ("text".to_owned(), Value::Str(text.clone())),
            ("span".to_owned(), Value::Str(span.clone())),
            ("ledger_id".to_owned(), Value::Str(ledger_id.clone())),
        ]),
        Claim::Composite { text, children } => Value::Obj(vec![
            ("text".to_owned(), Value::Str(text.clone())),
            (
                "children".to_owned(),
                Value::Arr(children.iter().map(claim_value).collect()),
            ),
        ]),
    }
}

#[test]
fn pass_drills_and_detects_tampering_and_inheritance() {
    let child_a = leaf("the gate passed", "src/lib.rs:42-58", "ledger-001");
    let child_b = leaf("the vault sealed", "src/vault.rs:10-12", "ledger-002");
    let composite = Claim::Composite {
        text: "both controls held".to_owned(),
        children: vec![child_a.clone(), child_b.clone()],
    };
    let claims = vec![child_a.clone(), child_b.clone(), composite.clone()];
    let receipt = run(&Value::Obj(vec![(
        "claims".to_owned(),
        Value::Arr(claims.iter().map(claim_value).collect()),
    )]))
    .expect("backed claims produce a summary");

    assert_eq!(f(&receipt, "schema").as_str(), Some(SCHEMA));
    assert_eq!(f(&receipt, "claim_count").as_u64(), Some(3));
    assert_eq!(f(&receipt, "backed_count").as_u64(), Some(3));
    assert_eq!(f(&receipt, "unbacked_count").as_u64(), Some(0));
    assert_eq!(receipt, summarise(&claims));

    // Each leaf drills to claim -> span -> ledger.
    for claim in [&child_a, &child_b] {
        let chain = if let Claim::Leaf {
            text,
            span,
            ledger_id,
        } = claim
        {
            format!("{text} -> {span} -> {ledger_id}")
        } else {
            unreachable!()
        };
        assert_eq!(
            drill(&receipt, chain.split(" -> ").next().unwrap()),
            Some(chain)
        );
    }
    // A composite drills too: its proof is inherited from its children.
    assert!(drill(&receipt, "both controls held").is_some());

    // Tamper with a descendant span: the leaf no longer drills, and neither
    // does the composite that inherits from it (recursive inheritance).
    fn tamper_span(line: &mut Value, target: &str, new_span: &str) {
        if line.get("text").and_then(Value::as_str) == Some(target) {
            if let Value::Obj(fields) = line {
                for (key, value) in fields.iter_mut() {
                    if key == "span" {
                        *value = Value::Str(new_span.to_owned());
                    }
                }
            }
        }
        if let Some(children) = line.get_mut("children").and_then(Value::as_array_mut) {
            for child in children {
                tamper_span(child, target, new_span);
            }
        }
    }

    let mut tampered = receipt.clone();
    if let Some(lines) = tampered.get_mut("lines").and_then(Value::as_array_mut) {
        for line in lines {
            tamper_span(line, "the gate passed", "src/lib.rs:999");
        }
    }
    assert_eq!(drill(&tampered, "the gate passed"), None);
    assert_eq!(drill(&tampered, "both controls held"), None);
    // The untouched sibling still drills.
    assert!(drill(&tampered, "the vault sealed").is_some());
}

#[test]
fn named_refusal_unbacked_claim() {
    let no_span = leaf("the gate passed", "", "ledger-001");
    let err = run(&Value::Obj(vec![(
        "claims".to_owned(),
        Value::Arr(vec![claim_value(&no_span)]),
    )]))
    .expect_err("a claim with no span must be refused");
    assert!(err.message().contains("unbacked"), "{}", err.message());
    assert!(err.message().contains("no span"), "{}", err.message());

    let no_ledger = leaf("the gate passed", "src/lib.rs:42-58", "  ");
    let err = run(&Value::Arr(vec![claim_value(&no_ledger)]))
        .expect_err("a claim with no ledger id must be refused");
    assert!(err.message().contains("unbacked"), "{}", err.message());
    assert!(err.message().contains("no ledger_id"), "{}", err.message());

    // A malformed claim is refused, not guessed at.
    let malformed = Value::Obj(vec![(
        "text".to_owned(),
        Value::Str("the gate passed".to_owned()),
    )]);
    assert!(run(&Value::Arr(vec![malformed])).is_err());
}

#[test]
fn honest_empty_no_claims() {
    let receipt = run(&Value::Obj(vec![(
        "claims".to_owned(),
        Value::Arr(Vec::new()),
    )]))
    .expect("no claims is an honest empty, not an error");
    assert_eq!(f(&receipt, "schema").as_str(), Some(SCHEMA));
    assert_eq!(f(&receipt, "claim_count").as_u64(), Some(0));
    assert_eq!(f(&receipt, "backed_count").as_u64(), Some(0));
    assert_eq!(f(&receipt, "unbacked_count").as_u64(), Some(0));
    assert_eq!(f(&receipt, "lines").as_array().map(|a| a.len()), Some(0));
    // Nothing to drill.
    assert_eq!(drill(&receipt, "anything"), None);
    // The bare-array spelling agrees.
    assert_eq!(run(&Value::Arr(Vec::new())).expect("bare empty"), receipt);
}
