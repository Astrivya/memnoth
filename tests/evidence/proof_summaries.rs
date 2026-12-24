//! F86 — receipt tests for proof-carrying summaries.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing file is modified.
//!
//! Every case reads a receipt, because the receipt is what a caller sees.

#[allow(dead_code)]
#[path = "../../src/evidence/proof_summaries.rs"]
mod proof_summaries;

use proof_summaries::{Claim, SCHEMA, Value, drill, run, summarise};

fn f<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing field {key}"))
}

fn claims() -> Vec<Claim> {
    vec![
        Claim {
            text: "the gate passed".to_owned(),
            span: "src/lib.rs:42-58".to_owned(),
            ledger_id: "ledger-001".to_owned(),
        },
        Claim {
            text: "the vault sealed".to_owned(),
            span: "src/vault.rs:10-12".to_owned(),
            ledger_id: "ledger-002".to_owned(),
        },
        Claim {
            text: "the graph indexed".to_owned(),
            span: "src/kg/mod.rs:7".to_owned(),
            ledger_id: "ledger-003".to_owned(),
        },
    ]
}

fn claim_value(claim: &Claim) -> Value {
    Value::Obj(vec![
        ("text".to_owned(), Value::Str(claim.text.clone())),
        ("span".to_owned(), Value::Str(claim.span.clone())),
        ("ledger_id".to_owned(), Value::Str(claim.ledger_id.clone())),
    ])
}

#[test]
fn every_line_drills_to_span_and_ledger() {
    let claims = claims();
    let summary = summarise(&claims);

    assert_eq!(f(&summary, "schema").as_str(), Some(SCHEMA));
    assert_eq!(f(&summary, "claim_count").as_u64(), Some(3));
    assert_eq!(f(&summary, "backed_count").as_u64(), Some(3));
    assert_eq!(f(&summary, "unbacked_count").as_u64(), Some(0));

    let lines = f(&summary, "lines").as_array().expect("summary lines");
    assert_eq!(lines.len(), claims.len());
    for (line, claim) in lines.iter().zip(&claims) {
        assert_eq!(f(line, "claim").as_str(), Some(claim.text.as_str()));
        assert_eq!(f(line, "span").as_str(), Some(claim.span.as_str()));
        assert_eq!(
            f(line, "ledger_id").as_str(),
            Some(claim.ledger_id.as_str())
        );
        assert_eq!(f(line, "backed").as_bool(), Some(true));
        assert_eq!(
            f(line, "line").as_str(),
            Some(format!("{} -> {} -> {}", claim.text, claim.span, claim.ledger_id).as_str())
        );
        let proof = f(line, "proof").as_str().expect("proof digest");
        assert_eq!(proof.len(), 16, "proof is a 16-char digest: {proof}");

        let drilled = drill(&summary, &claim.text).expect("every line drills");
        assert_eq!(
            drilled,
            format!("{} -> {} -> {}", claim.text, claim.span, claim.ledger_id)
        );
        assert!(drilled.contains(&claim.span), "drill reaches the span");
        assert!(
            drilled.contains(&claim.ledger_id),
            "drill reaches the ledger"
        );
    }

    let rendered = f(&summary, "summary").as_str().expect("summary text");
    for claim in &claims {
        assert!(rendered.contains(&claim.text));
        assert!(rendered.contains(&claim.span));
        assert!(rendered.contains(&claim.ledger_id));
    }
    assert_eq!(drill(&summary, "a claim that was never made"), None);

    let via_run = run(&Value::Obj(vec![(
        "claims".to_owned(),
        Value::Arr(claims.iter().map(claim_value).collect()),
    )]))
    .expect("backed claims produce a summary");
    assert_eq!(via_run, summary);
}

#[test]
fn unbacked_claim_is_refused() {
    let no_span = Claim {
        text: "the gate passed".to_owned(),
        span: String::new(),
        ledger_id: "ledger-001".to_owned(),
    };
    let err = run(&Value::Obj(vec![(
        "claims".to_owned(),
        Value::Arr(vec![claim_value(&no_span)]),
    )]))
    .expect_err("a claim with no span must be refused");
    assert!(err.message().contains("unbacked"), "{}", err.message());
    assert!(err.message().contains("no span"), "{}", err.message());

    let no_ledger = Claim {
        text: "the gate passed".to_owned(),
        span: "src/lib.rs:42-58".to_owned(),
        ledger_id: "  ".to_owned(),
    };
    let err = run(&Value::Obj(vec![(
        "claims".to_owned(),
        Value::Arr(vec![claim_value(&no_ledger)]),
    )]))
    .expect_err("a claim with no ledger id must be refused");
    assert!(err.message().contains("unbacked"), "{}", err.message());
    assert!(err.message().contains("no ledger_id"), "{}", err.message());

    // A missing span field is refused too, not guessed at.
    let incomplete = Value::Obj(vec![
        ("text".to_owned(), Value::Str("the gate passed".to_owned())),
        ("ledger_id".to_owned(), Value::Str("ledger-001".to_owned())),
    ]);
    assert!(run(&Value::Arr(vec![incomplete])).is_err());

    // summarise itself drops nothing: the unbacked claim is reported,
    // flagged, and does not drill anywhere.
    let summary = summarise(std::slice::from_ref(&no_span));
    assert_eq!(f(&summary, "unbacked_count").as_u64(), Some(1));
    let lines = f(&summary, "lines").as_array().expect("summary lines");
    assert_eq!(f(&lines[0], "backed").as_bool(), Some(false));
    assert_eq!(drill(&summary, &no_span.text), None);
}

#[test]
fn tampered_span_is_detected() {
    let claims = claims();
    let mut summary = summarise(&claims);
    let target = claims[0].clone();
    assert!(
        drill(&summary, &target.text).is_some(),
        "the untampered line drills"
    );

    // Rewrite the span after the summary was produced.
    if let Value::Obj(fields) = &mut summary {
        for (key, value) in fields.iter_mut() {
            if key != "lines" {
                continue;
            }
            if let Value::Arr(lines) = value {
                for line in lines.iter_mut() {
                    if let Value::Obj(line_fields) = line {
                        let is_target = line_fields
                            .iter()
                            .any(|(k, v)| k == "claim" && v.as_str() == Some(target.text.as_str()));
                        if is_target {
                            for (k, v) in line_fields.iter_mut() {
                                if k == "span" {
                                    *v = Value::Str("src/lib.rs:999".to_owned());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    assert_eq!(
        drill(&summary, &target.text),
        None,
        "a tampered span must not drill"
    );
    // The untouched lines still drill to their own span and ledger entry.
    for claim in &claims[1..] {
        assert_eq!(
            drill(&summary, &claim.text),
            Some(format!(
                "{} -> {} -> {}",
                claim.text, claim.span, claim.ledger_id
            ))
        );
    }
}
