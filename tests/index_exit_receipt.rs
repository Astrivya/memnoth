//! Wave-6 F96 — receipt tests for the exit-ramp dry-run import plan.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified by this suite.

#[allow(dead_code)]
#[path = "../src/index_exit_receipt.rs"]
mod index_exit_receipt;

use index_exit_receipt::{Value, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing field {key} in {value:?}"))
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

fn strings(items: &[&str]) -> Value {
    Value::Arr(items.iter().map(|s| Value::Str((*s).to_owned())).collect())
}

fn index(tier: &str, symbols: &[&str], edges: &[&str]) -> Value {
    Value::Obj(vec![
        ("tier".to_owned(), Value::Str(tier.to_owned())),
        ("symbols".to_owned(), strings(symbols)),
        ("edges".to_owned(), strings(edges)),
    ])
}

fn input(index: Value, baseline: Option<u64>) -> Value {
    let mut fields = vec![("index".to_owned(), index)];
    if let Some(count) = baseline {
        fields.push(("baseline_symbols".to_owned(), Value::Num(count)));
    }
    Value::Obj(fields)
}

#[test]
fn resolved_index_plans_a_dry_run_against_a_baseline() {
    let result = run(&input(
        index("resolved", &["s1", "s2", "s3"], &["e1"]),
        Some(2),
    ))
    .expect("well-formed index must produce a receipt");

    assert_eq!(as_str(field(&result, "schema")), "mn-index-exit-receipt/1");
    assert_eq!(as_str(field(&result, "status")), "planned");
    assert_eq!(as_str(field(&result, "tier")), "resolved");
    let plan = field(&result, "plan");
    assert_eq!(as_num(field(plan, "symbols")), 3);
    assert_eq!(as_num(field(plan, "edges")), 1);
    assert_eq!(field(&result, "baseline_symbols"), &Value::Num(2));
    assert!(as_bool(field(&result, "more_than_baseline")));
    assert!(as_bool(field(
        field(&result, "invariant"),
        "no_runtime_import"
    )));
    assert!(result.to_json_string().contains("mn-index-exit-receipt/1"));
}

#[test]
fn name_matched_index_is_a_named_refusal() {
    let result = run(&input(index("lexical", &["s1", "s2"], &[]), None))
        .expect("a lexical index is well-formed and must still produce a receipt");

    assert_eq!(as_str(field(&result, "status")), "refused");
    assert_eq!(as_str(field(&result, "tier")), "lexical");
    assert_eq!(
        as_str(field(&result, "reason")),
        "name-matched index is not a resolved index; no import planned"
    );
    assert_eq!(field(&result, "baseline_symbols"), &Value::Null);
    assert_eq!(field(&result, "more_than_baseline"), &Value::Null);
    assert!(as_bool(field(
        field(&result, "invariant"),
        "no_runtime_import"
    )));
}

#[test]
fn empty_index_is_reported_as_empty_not_as_a_plan() {
    let result = run(&input(index("resolved", &[], &[]), None))
        .expect("an empty index is well-formed and must produce a receipt");

    assert_eq!(as_str(field(&result, "status")), "empty");
    let plan = field(&result, "plan");
    assert_eq!(as_num(field(plan, "symbols")), 0);
    assert_eq!(as_num(field(plan, "edges")), 0);
    assert_eq!(field(&result, "baseline_symbols"), &Value::Null);
    assert_eq!(field(&result, "more_than_baseline"), &Value::Null);
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
}
