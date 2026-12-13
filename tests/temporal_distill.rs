//! F09 receipt tests: a distilled `believed(V,K)` statement matches the raw
//! answer, a mismatch is detected, and both clocks are exact at their bounds.
//!
//! Compiled with plain `rustc --test` as well as `cargo test`: the module is
//! pulled in by path so no change to `src/lib.rs` is needed to run these.

#[path = "../src/temporal_distill.rs"]
mod temporal_distill;

use std::collections::BTreeMap;

use temporal_distill::{
    Assert, DistillError, SCHEMA, Value, distill, equivalent, from_json, run, run_json,
};

fn obj(fields: &[(&str, Value)]) -> Value {
    Value::Obj(
        fields
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect::<BTreeMap<_, _>>(),
    )
}

#[test]
fn distill_matches_raw_believed() {
    let assertion = Assert::new(1_735_689_600_123, 1_735_689_742_987, "svc listens on 8080");
    let statement = distill(&assertion);
    assert_eq!(
        statement,
        "believed(V=1735689600123,K=1735689742987) svc listens on 8080"
    );

    // The raw believed(V,K) answer and the bare claim are both equivalent.
    assert!(equivalent(&assertion, &statement));
    assert!(equivalent(&assertion, "  svc listens on 8080  "));
    assert!(equivalent(
        &assertion,
        "believed(V=1735689600123,K=1735689742987) svc listens on 8080"
    ));

    // The wire receipt carries the same statement and the same verdict,
    // including when the assertion is nested under its own key.
    let args = obj(&[
        (
            "assert",
            obj(&[
                ("valid_ms", Value::Num(assertion.valid_ms)),
                ("known_ms", Value::Num(assertion.known_ms)),
                ("text", Value::Str(assertion.text.clone())),
            ]),
        ),
        ("raw", Value::Str(statement.clone())),
    ]);
    let receipt = run(&args).expect("distillation receipt");
    assert_eq!(receipt.get("schema"), Some(&Value::Str(SCHEMA.to_string())));
    assert_eq!(receipt.get("statement"), Some(&Value::Str(statement)));
    assert_eq!(receipt.get("equivalent"), Some(&Value::Bool(true)));

    // The receipt travels as plain canonical JSON and replays byte-identically.
    let wire = receipt.to_json();
    assert_eq!(from_json(&wire), Some(receipt.clone()));
    let flat = obj(&[
        ("valid_ms", Value::Num(assertion.valid_ms)),
        ("known_ms", Value::Num(assertion.known_ms)),
        ("text", Value::Str(assertion.text.clone())),
        ("raw", Value::Str("svc listens on 8080".to_string())),
    ])
    .to_json();
    assert_eq!(run_json(&flat), Ok(receipt));
}

#[test]
fn mismatch_is_detected() {
    let assertion = Assert::new(2_000, 3_000, "queue is drained");
    let wrong_claim = "believed(V=2000,K=3000) queue is full";
    let wrong_valid = "believed(V=1999,K=3000) queue is drained";
    let wrong_known = "believed(V=2000,K=3001) queue is drained";

    assert!(!equivalent(&assertion, wrong_claim));
    assert!(!equivalent(&assertion, wrong_valid));
    assert!(!equivalent(&assertion, wrong_known));
    assert!(!equivalent(&assertion, "queue is drained, but maybe"));
    assert!(!equivalent(&assertion, "believed(V=2000,K=3000)"));
    assert!(!equivalent(&assertion, ""));

    let receipt = run(&obj(&[
        ("valid_ms", Value::Num(assertion.valid_ms)),
        ("known_ms", Value::Num(assertion.known_ms)),
        ("text", Value::Str(assertion.text.clone())),
        ("raw", Value::Str(wrong_claim.to_string())),
    ]))
    .expect("a mismatch still produces a receipt");
    assert_eq!(receipt.get("equivalent"), Some(&Value::Bool(false)));

    // Missing or blank fields are refused, never filled with plausible values.
    assert_eq!(
        run(&obj(&[
            ("valid_ms", Value::Num(1)),
            ("text", Value::Str("x".to_string())),
        ])),
        Err(DistillError::MissingField("known_ms"))
    );
    assert_eq!(
        run(&obj(&[
            ("valid_ms", Value::Num(1)),
            ("known_ms", Value::Num(2)),
            ("text", Value::Str("  ".to_string())),
        ])),
        Err(DistillError::EmptyText)
    );
    assert_eq!(run_json("{}"), Err(DistillError::MissingField("valid_ms")));
}

#[test]
fn boundary_exact() {
    let edge = Assert::new(0, u64::MAX, "boundary");
    let statement = distill(&edge);
    assert_eq!(statement, "believed(V=0,K=18446744073709551615) boundary");
    assert!(equivalent(&edge, &statement));
    assert!(!equivalent(
        &edge,
        "believed(V=1,K=18446744073709551615) boundary"
    ));
    assert!(!equivalent(
        &edge,
        "believed(V=0,K=18446744073709551614) boundary"
    ));

    // Ordinary cuts are exact integers too: no rounding, no nearby window.
    let mid = Assert::new(1_000, 2_000, "x");
    assert!(equivalent(&mid, "believed(V=1000,K=2000) x"));
    assert!(!equivalent(&mid, "believed(V=999,K=2000) x"));
    assert!(!equivalent(&mid, "believed(V=1000,K=1999) x"));
    assert!(!equivalent(&mid, "believed(V=1000,K=2000) y"));

    // A claim that literally starts with the statement prefix is still
    // judged as its own text, so its clocks are not reinterpreted.
    let nested = Assert::new(9, 9, "believed(V=1,K=2) nested");
    assert!(equivalent(&nested, "believed(V=1,K=2) nested"));
    assert!(equivalent(&nested, &distill(&nested)));
}
