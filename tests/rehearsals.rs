//! F35 — receipt tests for simulated rehearsals.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test tests/rehearsals.rs` as well as under `cargo test`; no
//! existing crate file is modified by this suite. Three receipts are graded:
//! a verdict above the bar, a below-bar report-only, and a bundle where no
//! score may be invented because no live outcome was declared.

#[allow(dead_code)]
#[path = "../src/rehearsals.rs"]
mod rehearsals;

use rehearsals::{RESULT_SCHEMA, SCHEMA, VERDICT_BAR, Value, predict, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing field {key} in {}", value.to_json_string()))
}

fn bundle(title: &str, expect: Option<&str>, signals: &[(&str, &str)]) -> String {
    let mut out = format!("incident: {title}\n");
    if let Some(expect) = expect {
        out.push_str(&format!("expect: {expect}\n"));
    }
    for (name, state) in signals {
        out.push_str(&format!("signal: {name} {state}\n"));
    }
    out
}

/// Three distinct observed signals clear the bar: the verdict is the outcome
/// the bundle declared, and `run` replays that exact verdict and score.
#[test]
fn verdict_is_produced_above_the_bar() {
    let incident = bundle(
        "checkout-latency",
        Some("contained"),
        &[
            ("retry-budget", "observed"),
            ("rollback-ready", "observed"),
            ("oncall-ack", "observed"),
        ],
    );
    let receipt = predict(&incident);

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("verdict".to_string())
    );
    assert_eq!(
        field(&receipt, "verdict"),
        &Value::Str("contained".to_string())
    );
    assert_eq!(field(&receipt, "reason"), &Value::Null);

    let score = field(&receipt, "score").as_object().expect("object score");
    assert_eq!(field_from(score, "clear"), &Value::Num(VERDICT_BAR as u64));
    assert_eq!(field_from(score, "total"), &Value::Num(3));
    assert_eq!(field_from(score, "bar"), &Value::Num(VERDICT_BAR as u64));

    let result = run(&receipt).expect("a verdict receipt runs");
    assert_eq!(
        field(&result, "schema"),
        &Value::Str(RESULT_SCHEMA.to_string())
    );
    assert_eq!(
        field(&result, "status"),
        &Value::Str("executed".to_string())
    );
    assert_eq!(field(&result, "executed"), &Value::Bool(true));
    assert_eq!(field(&result, "verdict"), field(&receipt, "verdict"));
    assert_eq!(field(&result, "score"), field(&receipt, "score"));
    assert!(
        field(&result, "rehearsal_id")
            .as_str()
            .is_some_and(|id| id.len() == 16)
    );
}

fn field_from<'a>(fields: &'a [(String, Value)], key: &str) -> &'a Value {
    fields
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
        .unwrap_or_else(|| panic!("missing score field {key}"))
}

/// One observed signal is below the bar: the receipt is report-only with no
/// verdict and no score, and running it never executes a rehearsal.
#[test]
fn below_the_bar_is_report_only() {
    let incident = bundle(
        "checkout-latency",
        Some("contained"),
        &[("retry-budget", "observed"), ("rollback-ready", "missing")],
    );
    let receipt = predict(&incident);

    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("report-only".to_string())
    );
    assert_eq!(field(&receipt, "verdict"), &Value::Null);
    assert_eq!(field(&receipt, "score"), &Value::Null);
    assert_eq!(field(&receipt, "observed_count"), &Value::Num(1));
    assert_eq!(field(&receipt, "signal_count"), &Value::Num(2));
    assert!(
        field(&receipt, "reason")
            .as_str()
            .is_some_and(|reason| reason.contains("bar"))
    );

    let result = run(&receipt).expect("a report-only receipt still returns a result");
    assert_eq!(
        field(&result, "status"),
        &Value::Str("report-only".to_string())
    );
    assert_eq!(field(&result, "executed"), &Value::Bool(false));
    assert_eq!(field(&result, "verdict"), &Value::Null);
    assert_eq!(field(&result, "score"), &Value::Null);
}

/// Three observed signals are a count, not a prediction. Without a declared
/// outcome the receipt invents neither verdict nor score; a malformed bundle
/// is likewise scoreless, and a malformed receipt is refused by `run`.
#[test]
fn no_score_is_invented_without_a_declared_outcome() {
    let incident = bundle(
        "checkout-latency",
        None,
        &[
            ("retry-budget", "observed"),
            ("rollback-ready", "observed"),
            ("oncall-ack", "observed"),
        ],
    );
    let receipt = predict(&incident);

    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("report-only".to_string())
    );
    assert_eq!(field(&receipt, "expected_outcome"), &Value::Null);
    assert_eq!(field(&receipt, "verdict"), &Value::Null);
    assert_eq!(field(&receipt, "score"), &Value::Null);
    assert_eq!(
        field(&receipt, "observed_count"),
        &Value::Num(VERDICT_BAR as u64)
    );
    assert!(
        field(&receipt, "reason")
            .as_str()
            .is_some_and(|reason| reason.contains("outcome"))
    );

    // A duplicate signal name is malformed evidence: no partial score from
    // the rows that happened to parse before the duplicate.
    let malformed = predict(
        "incident: checkout-latency\nexpect: contained\n\
         signal: retry-budget observed\nsignal: retry-budget observed\n\
         signal: rollback-ready observed\nsignal: oncall-ack observed\n",
    );
    assert_eq!(
        field(&malformed, "status"),
        &Value::Str("report-only".to_string())
    );
    assert_eq!(field(&malformed, "verdict"), &Value::Null);
    assert_eq!(field(&malformed, "score"), &Value::Null);
    assert_eq!(field(&malformed, "signal_count"), &Value::Num(0));

    // Only a well-formed receipt may be run; a non-receipt is an error, not a
    // rehearsal with a filled-in score.
    assert!(run(&Value::Null).is_err());
}
