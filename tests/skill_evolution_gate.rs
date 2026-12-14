//! Wave-6 F84 — receipt checks for the bounded skill-evolution gate.
//!
//! Pure, in-process checks: no vault, channel store, network or model. The
//! module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads the receipt returned by `run`.

#[allow(dead_code)]
#[path = "../src/skill_evolution_gate.rs"]
mod skill_evolution_gate;

use skill_evolution_gate::{SCHEMA, Value, run};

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

// Test fixture mirrors the production Proposal shape field-for-field;
// bundling would obscure which input each case exercises.
#[allow(clippy::too_many_arguments)]
fn proposal(
    id: &str,
    class: &str,
    shadow: &str,
    promoter: Option<&str>,
    replay: bool,
    counter: bool,
    elevated: bool,
    attempted: bool,
) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), Value::Str(id.to_owned())),
        ("risk_class".to_owned(), Value::Str(class.to_owned())),
        ("shadow".to_owned(), Value::Str(shadow.to_owned())),
        ("replay_nonempty".to_owned(), Value::Bool(replay)),
        ("counterevidence_open".to_owned(), Value::Bool(counter)),
        ("proposer".to_owned(), Value::Str("miner".to_owned())),
        (
            "promoter".to_owned(),
            promoter.map_or(Value::Null, |name| Value::Str(name.to_owned())),
        ),
        ("elevated_approval".to_owned(), Value::Bool(elevated)),
        ("attempted".to_owned(), Value::Bool(attempted)),
    ])
}

fn ordinary(id: &str, shadow: &str, promoter: Option<&str>, attempted: bool) -> Value {
    proposal(
        id,
        "step-change",
        shadow,
        promoter,
        true,
        false,
        false,
        attempted,
    )
}

fn rollback() -> Value {
    Value::Obj(vec![
        ("from_digest".to_owned(), Value::Str("d2".to_owned())),
        ("to_digest".to_owned(), Value::Str("d1".to_owned())),
        ("actor".to_owned(), Value::Str("lead".to_owned())),
        ("reason".to_owned(), Value::Str("incident".to_owned())),
    ])
}

fn receipt(proposals: Vec<Value>, rollbacks: Vec<Value>) -> Value {
    run(&Value::Obj(vec![
        ("proposals".to_owned(), Value::Arr(proposals)),
        ("rollbacks".to_owned(), Value::Arr(rollbacks)),
    ]))
    .expect("valid input must produce a receipt")
}

/// Pass: a named promoter's signed promotion is recorded, an unattempted
/// proposal is held, a rollback re-points to a prior digest while keeping the
/// bad one, and precision is shown with its denominator.
#[test]
fn receipt_promotion_and_rollback_are_recorded() {
    let received = receipt(
        vec![
            ordinary("p1", "trialled", Some("lead"), true),
            ordinary("p2", "trialled", None, false),
        ],
        vec![rollback()],
    );

    assert_eq!(SCHEMA, "mn-skill-evolution-gate/1");
    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_num(field(&received, "proposed")), 2);
    assert_eq!(as_num(field(&received, "promoted")), 1);
    assert_eq!(as_num(field(&received, "refused")), 0);
    assert_eq!(as_num(field(&received, "held")), 1);
    assert_eq!(as_num(field(&received, "precision_num")), 1);
    assert_eq!(as_num(field(&received, "precision_den")), 2);
    assert!(as_bool(field(&received, "reconciled")));
    assert!(as_bool(field(&received, "rollback_drill_clean")));

    let rows = as_arr(field(&received, "proposals"));
    assert_eq!(as_str(field(&rows[0], "state")), "promoted");
    assert_eq!(as_str(field(&rows[1], "state")), "held");
    let events = as_arr(field(&received, "rollback_events"));
    assert_eq!(as_str(field(&events[0], "to_digest")), "d1");
    assert!(as_bool(field(&events[0], "bad_version_kept")));
}

/// Named refusal: a proposer promoting its own patch, an untried patch, an
/// unapproved higher-risk change and unresolved counterevidence each name a
/// reason; malformed rows are refused with no receipt.
#[test]
fn receipt_unsafe_promotions_are_refused() {
    let cases = [
        (
            ordinary("p", "trialled", Some("miner"), true),
            "proposer-is-promoter",
        ),
        (
            ordinary("p", "untrialled", Some("lead"), true),
            "shadow-not-trialled",
        ),
        (
            proposal(
                "p",
                "requires-change",
                "trialled",
                Some("lead"),
                true,
                false,
                false,
                true,
            ),
            "elevated-approval-required",
        ),
        (
            proposal(
                "p",
                "step-change",
                "trialled",
                Some("lead"),
                true,
                true,
                false,
                true,
            ),
            "counterevidence-open",
        ),
        (ordinary("p", "trialled", None, true), "promoter-required"),
    ];
    for (input, expected) in cases {
        let received = receipt(vec![input], vec![]);
        let rows = as_arr(field(&received, "proposals"));
        assert_eq!(as_str(field(&rows[0], "state")), "refused");
        assert_eq!(as_str(field(&rows[0], "reason")), expected);
        assert_eq!(as_num(field(&received, "promoted")), 0);
    }

    let missing_reason = Value::Obj(vec![
        ("proposals".to_owned(), Value::Arr(vec![])),
        (
            "rollbacks".to_owned(),
            Value::Arr(vec![Value::Obj(vec![
                ("from_digest".to_owned(), Value::Str("d2".to_owned())),
                ("to_digest".to_owned(), Value::Str("d1".to_owned())),
                ("actor".to_owned(), Value::Str("lead".to_owned())),
            ])]),
        ),
    ]);
    let err = run(&missing_reason).expect_err("a rollback without a reason is refused");
    assert!(err.contains("rollbacks[0].reason"), "{err}");

    let bad_class = Value::Obj(vec![
        (
            "proposals".to_owned(),
            Value::Arr(vec![Value::Obj(vec![
                ("id".to_owned(), Value::Str("p".to_owned())),
                ("risk_class".to_owned(), Value::Str("guess".to_owned())),
            ])]),
        ),
        ("rollbacks".to_owned(), Value::Arr(vec![])),
    ]);
    let err = run(&bad_class).expect_err("an unknown risk class is refused");
    assert!(err.contains("proposals[0].risk_class"), "{err}");
}

/// Honest empty: no proposals and no rollback events produce zero counts, a
/// null precision with no denominator, and no claim that a drill passed.
#[test]
fn receipt_empty_inputs_are_honest() {
    let received = receipt(vec![], vec![]);
    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert!(as_bool(field(&received, "empty")));
    for key in ["proposed", "promoted", "refused", "held"] {
        assert_eq!(as_num(field(&received, key)), 0, "{key} must be zero");
    }
    assert!(matches!(field(&received, "precision_num"), Value::Null));
    assert!(matches!(field(&received, "precision_den"), Value::Null));
    assert!(matches!(
        field(&received, "rollback_drill_clean"),
        Value::Null
    ));
    assert!(as_bool(field(&received, "reconciled")));
}
