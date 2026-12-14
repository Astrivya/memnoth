//! Wave-6 F90 — receipt tests for the proactive watchdog proposals feed.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified by this suite.

#[allow(dead_code)]
#[path = "../src/watchdog_proposals.rs"]
mod watchdog_proposals;

use watchdog_proposals::{Value, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing field {key} in {value:?}"))
}

fn as_arr(value: &Value) -> &[Value] {
    value
        .as_arr()
        .unwrap_or_else(|| panic!("expected array, got {value:?}"))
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

fn signal(id: &str, kind: &str, confidence: u64) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), Value::Str(id.to_owned())),
        ("kind".to_owned(), Value::Str(kind.to_owned())),
        ("confidence".to_owned(), Value::Num(confidence)),
    ])
}

fn decision(id: &str, outcome: &str) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), Value::Str(id.to_owned())),
        ("outcome".to_owned(), Value::Str(outcome.to_owned())),
    ])
}

fn policy() -> Value {
    Value::Obj(vec![
        ("min_confidence".to_owned(), Value::Num(700)),
        ("min_precision".to_owned(), Value::Num(500)),
        ("futility_streak".to_owned(), Value::Num(3)),
    ])
}

fn input(signals: Vec<Value>, decisions: Vec<Value>) -> Value {
    Value::Obj(vec![
        ("signals".to_owned(), Value::Arr(signals)),
        ("decisions".to_owned(), Value::Arr(decisions)),
        ("policy".to_owned(), policy()),
    ])
}

#[test]
fn feed_passes_when_precision_meets_the_callers_bar() {
    let receipt = run(&input(
        vec![
            signal("sig-1", "vault-rot", 900),
            signal("sig-2", "mcp-drift", 800),
        ],
        vec![
            decision("sig-1", "accepted"),
            decision("sig-2", "accepted"),
            decision("sig-3", "dismissed"),
        ],
    ))
    .expect("well-formed batch must produce a receipt");

    assert_eq!(as_str(field(&receipt, "schema")), "mn-watchdog-proposals/1");
    assert_eq!(as_str(field(&receipt, "status")), "active");
    assert_eq!(as_arr(field(&receipt, "proposals")).len(), 2);
    assert!(as_arr(field(&receipt, "refusals")).is_empty());
    assert_eq!(field(&receipt, "precision"), &Value::Num(666));
    assert!(as_bool(field(&receipt, "precision_met")));
    assert!(!as_bool(field(&receipt, "suspend_suggested")));
    assert!(as_bool(field(
        field(&receipt, "invariant"),
        "counts_reconcile"
    )));
    assert!(receipt.to_json_string().contains("mn-watchdog-proposals/1"));
}

#[test]
fn feed_names_its_refusal_and_suggests_suspension_on_futility() {
    let receipt = run(&input(
        vec![
            signal("sig-low", "tool-drift", 400),
            signal("sig-ok", "vault-rot", 900),
        ],
        vec![
            decision("a", "dismissed"),
            decision("b", "dismissed"),
            decision("c", "dismissed"),
        ],
    ))
    .expect("well-formed batch must produce a receipt");

    let refusals = as_arr(field(&receipt, "refusals"));
    assert_eq!(refusals.len(), 1);
    assert_eq!(
        as_str(field(&refusals[0], "reason")),
        "confidence_below_floor"
    );
    assert_eq!(as_str(field(&refusals[0], "id")), "sig-low");
    assert_eq!(as_arr(field(&receipt, "proposals")).len(), 1);
    assert_eq!(as_str(field(&receipt, "status")), "suspend_suggested");
    assert!(as_bool(field(&receipt, "suspend_suggested")));
    assert!(as_str(field(&receipt, "reason")).contains("dismissal streak"));
    assert!(as_bool(field(field(&receipt, "invariant"), "propose_only")));
    assert!(as_bool(field(
        field(&receipt, "invariant"),
        "counts_reconcile"
    )));
}

#[test]
fn empty_batch_is_reported_as_empty_not_as_a_pass() {
    let receipt = run(&input(Vec::new(), Vec::new()))
        .expect("an empty batch is well-formed and must still produce a receipt");

    assert_eq!(as_str(field(&receipt, "status")), "empty");
    assert!(as_arr(field(&receipt, "proposals")).is_empty());
    assert!(as_arr(field(&receipt, "refusals")).is_empty());
    assert_eq!(field(&receipt, "precision"), &Value::Null);
    assert_eq!(field(&receipt, "precision_met"), &Value::Null);
    assert!(!as_bool(field(&receipt, "suspend_suggested")));
    let counts = field(&receipt, "counts");
    assert_eq!(as_num(field(counts, "signals")), 0);
    assert_eq!(as_num(field(counts, "decisions")), 0);
    assert!(as_bool(field(
        field(&receipt, "invariant"),
        "counts_reconcile"
    )));
}
