//! Wave-6 F85 — receipt checks for the bounded causal tier-and-backtest gate.
//!
//! Pure, in-process checks: no repository, git, test runs, network or model.
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads the receipt returned by `run`.

#[allow(dead_code)]
#[path = "../src/causal_tier_gate.rs"]
mod causal_tier_gate;

use causal_tier_gate::{SCHEMA, Value, run};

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

#[allow(clippy::too_many_arguments)]
fn candidate(
    id: &str,
    in_window: bool,
    cochange: bool,
    typed_path: bool,
    confounders_run: bool,
    open: u64,
    intervention: bool,
    flipped: bool,
    placebo: bool,
    confidence: f64,
) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), Value::Str(id.to_owned())),
        ("in_window".to_owned(), Value::Bool(in_window)),
        ("cochange".to_owned(), Value::Bool(cochange)),
        ("typed_path".to_owned(), Value::Bool(typed_path)),
        ("confounders_run".to_owned(), Value::Bool(confounders_run)),
        ("open_confounders".to_owned(), Value::Num(open)),
        ("intervention_run".to_owned(), Value::Bool(intervention)),
        ("flipped".to_owned(), Value::Bool(flipped)),
        ("placebo_nonflip".to_owned(), Value::Bool(placebo)),
        ("confidence".to_owned(), Value::Float(confidence)),
    ])
}

fn backtest(case: &str, top: &str, accepted: &str) -> Value {
    Value::Obj(vec![
        ("case".to_owned(), Value::Str(case.to_owned())),
        ("top_path".to_owned(), Value::Str(top.to_owned())),
        ("accepted_fix".to_owned(), Value::Str(accepted.to_owned())),
    ])
}

fn receipt(candidates: Vec<Value>, cases: Vec<Value>) -> Value {
    run(&Value::Obj(vec![
        ("candidates".to_owned(), Value::Arr(candidates)),
        ("backtest".to_owned(), Value::Arr(cases)),
    ]))
    .expect("valid input must produce a receipt")
}

/// Pass: tiers follow evidence, a high confidence never upgrades a weak
/// candidate, ranks are ordered by tier, and backtest agreement carries its
/// denominator.
#[test]
fn receipt_tiers_follow_evidence_not_confidence() {
    let received = receipt(
        vec![
            candidate("tested", true, true, true, true, 0, true, true, true, 0.1),
            candidate(
                "mechanism",
                true,
                false,
                true,
                true,
                1,
                false,
                false,
                false,
                0.2,
            ),
            candidate(
                "coincidence",
                true,
                false,
                false,
                false,
                0,
                false,
                false,
                false,
                0.99,
            ),
            candidate(
                "no-flip", true, false, true, true, 0, true, false, true, 0.7,
            ),
            candidate(
                "outside", false, false, false, false, 0, false, false, false, 0.9,
            ),
        ],
        vec![
            backtest("c1", "tested", "tested"),
            backtest("c2", "mechanism", "other"),
        ],
    );

    assert_eq!(SCHEMA, "mn-causal-tier-gate/1");
    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_num(field(&received, "count")), 5);
    assert_eq!(as_num(field(&received, "causation_supported")), 1);
    assert_eq!(as_num(field(&received, "plausible_path")), 1);
    assert_eq!(as_num(field(&received, "correlated")), 1);
    assert_eq!(as_num(field(&received, "refuted_by_intervention")), 1);
    assert_eq!(as_num(field(&received, "insufficient")), 1);
    assert_eq!(as_bool(field(&received, "confidence_fused")), false);
    assert_eq!(as_bool(field(&received, "reconciled")), true);
    assert_eq!(as_num(field(&received, "top_path_num")), 1);
    assert_eq!(as_num(field(&received, "top_path_den")), 2);

    let rows = as_arr(field(&received, "candidates"));
    let order: Vec<&str> = rows.iter().map(|row| as_str(field(row, "id"))).collect();
    assert_eq!(
        order,
        vec!["tested", "mechanism", "coincidence", "no-flip", "outside"]
    );
    assert_eq!(as_str(field(&rows[0], "tier")), "CAUSATION-SUPPORTED");
    assert_eq!(as_str(field(&rows[2], "tier")), "CORRELATED");
    assert_eq!(as_str(field(&rows[2], "reason")), "temporal-association");
    assert_eq!(as_str(field(&rows[4], "tier")), "INSUFFICIENT");
}

/// Named refusal: malformed rows are refused with the field named, while a
/// candidate with no temporal association is refused in the receipt with a
/// named reason instead of being given a tier.
#[test]
fn receipt_malformed_and_unsupported_candidates_are_refused() {
    let cases = vec![
        Value::Obj(vec![("in_window".to_owned(), Value::Bool(true))]),
        Value::Obj(vec![
            ("id".to_owned(), Value::Str("c".to_owned())),
            ("in_window".to_owned(), Value::Str("yes".to_owned())),
        ]),
        Value::Obj(vec![
            ("id".to_owned(), Value::Str("c".to_owned())),
            ("in_window".to_owned(), Value::Bool(true)),
            ("cochange".to_owned(), Value::Bool(true)),
            ("typed_path".to_owned(), Value::Bool(false)),
            ("confounders_run".to_owned(), Value::Bool(false)),
            (
                "open_confounders".to_owned(),
                Value::Str("three".to_owned()),
            ),
            ("intervention_run".to_owned(), Value::Bool(false)),
            ("flipped".to_owned(), Value::Bool(false)),
            ("placebo_nonflip".to_owned(), Value::Bool(false)),
        ]),
        candidate("c", true, false, false, false, 0, false, false, false, 1.5),
    ];
    for input in &cases[..2] {
        let err = run(&Value::Obj(vec![
            ("candidates".to_owned(), Value::Arr(vec![input.clone()])),
            ("backtest".to_owned(), Value::Arr(vec![])),
        ]))
        .expect_err("missing or non-string id and non-boolean flag are refused");
        assert!(err.contains("candidates[0]"), "{err}");
    }
    for input in &cases[2..] {
        let err = run(&Value::Obj(vec![
            ("candidates".to_owned(), Value::Arr(vec![input.clone()])),
            ("backtest".to_owned(), Value::Arr(vec![])),
        ]))
        .expect_err("invalid number fields are refused");
        assert!(err.contains("candidates[0]"), "{err}");
    }

    let received = receipt(
        vec![candidate(
            "weak", false, false, false, false, 0, false, false, false, 0.99,
        )],
        vec![],
    );
    let rows = as_arr(field(&received, "candidates"));
    assert_eq!(as_str(field(&rows[0], "tier")), "INSUFFICIENT");
    assert_eq!(as_str(field(&rows[0], "reason")), "no-temporal-association");

    let bad_case = Value::Obj(vec![
        ("candidates".to_owned(), Value::Arr(vec![])),
        (
            "backtest".to_owned(),
            Value::Arr(vec![Value::Obj(vec![
                ("case".to_owned(), Value::Str("c".to_owned())),
                ("top_path".to_owned(), Value::Str("p".to_owned())),
            ])]),
        ),
    ]);
    let err = run(&bad_case).expect_err("a case without an accepted fix is refused");
    assert!(err.contains("backtest[0].accepted_fix"), "{err}");
}

/// Honest empty: no candidates and no backtest cases produce zero counts, a
/// null agreement with no denominator, and no tier laundering.
#[test]
fn receipt_empty_inputs_are_honest() {
    let received = receipt(vec![], vec![]);
    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_bool(field(&received, "empty")), true);
    for key in [
        "count",
        "correlated",
        "plausible_path",
        "causation_supported",
        "refuted_by_intervention",
        "insufficient",
    ] {
        assert_eq!(as_num(field(&received, key)), 0, "{key} must be zero");
    }
    assert!(matches!(field(&received, "top_path_num"), Value::Null));
    assert!(matches!(field(&received, "top_path_den"), Value::Null));
    assert!(as_arr(field(&received, "candidates")).is_empty());
    assert_eq!(as_bool(field(&received, "reconciled")), true);
}
