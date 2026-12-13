//! F151 — receipt tests for onboarding as proved state.
//!
//! A written proof is not a verified proof. These tests assert the receipt row
//! by row: an unverified step keeps the flow incomplete even when every other
//! step is verified, a fully verified flow completes, and each proof is named
//! for its own step. The module is included by path so these tests compile with
//! a plain `rustc --test` as well as under `cargo test`; no existing crate file
//! is modified.

#[allow(dead_code)]
#[path = "../src/onboarding_proved.rs"]
mod onboarding_proved;

use onboarding_proved::{Args, Step, Value};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{key}'")),
        _ => panic!("expected an object, got {value:?}"),
    }
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        _ => panic!("expected a boolean, got {value:?}"),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(n) => *n,
        _ => panic!("expected a number, got {value:?}"),
    }
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(s) => s,
        _ => panic!("expected a string, got {value:?}"),
    }
}

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {value:?}"),
    }
}

#[test]
fn unverified_step_blocks_completion() {
    let steps = [
        Step::new("auth", true),
        Step::new("vault", false),
        Step::new("mcp", true),
    ];

    let report = onboarding_proved::complete(&steps);

    assert!(!as_bool(field(&report, "complete")));
    assert_eq!(as_num(field(&report, "verified_count")), 2);
    let rows = as_arr(field(&report, "steps"));
    assert_eq!(rows.len(), 3);

    let blocked = &rows[1];
    assert_eq!(as_str(field(blocked, "name")), "vault");
    assert_eq!(as_str(field(blocked, "proof")), "vault:proof");
    assert!(
        as_bool(field(blocked, "written")),
        "the proof exists on disk but existence is not verification"
    );
    assert!(!as_bool(field(blocked, "verified")));
    assert!(
        !onboarding_proved::report_complete(&report),
        "a written-but-unverified proof must never satisfy the gate"
    );

    let no_steps = onboarding_proved::complete(&[]);
    assert!(
        !as_bool(field(&no_steps, "complete")),
        "a flow with no steps has no proofs and fails closed"
    );
}

#[test]
fn all_verified_steps_complete() {
    let report = onboarding_proved::run(&Args {
        steps: vec![
            Step::new("auth", true),
            Step::new("vault", true),
            Step::new("mcp", true),
        ],
    })
    .expect("named steps must produce a receipt");

    assert!(as_bool(field(&report, "complete")));
    assert!(onboarding_proved::report_complete(&report));
    assert_eq!(as_num(field(&report, "verified_count")), 3);
    assert_eq!(as_arr(field(&report, "steps")).len(), 3);
    assert!(
        report.to_json_string().contains("\"complete\":true"),
        "the receipt must render its decision for a program as well as a person"
    );
}

#[test]
fn proof_is_named_per_step() {
    let steps = [Step::new("auth", true), Step::new("vault", false)];

    let report = onboarding_proved::complete(&steps);
    let rows = as_arr(field(&report, "steps"));

    for (row, step) in rows.iter().zip(&steps) {
        assert_eq!(as_str(field(row, "name")), step.name);
        assert_eq!(as_str(field(row, "proof")), step.proof());
        assert_eq!(
            as_str(field(row, "proof")),
            onboarding_proved::proof_name(&step.name)
        );
    }

    let duplicate = onboarding_proved::run(&Args {
        steps: vec![Step::new("auth", true), Step::new("auth", true)],
    });
    assert!(duplicate.is_err(), "two steps may not share one proof name");
}
