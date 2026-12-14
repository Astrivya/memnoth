//! Wave-6 F171 — receipt tests for the bounded host-fixture gate.
//!
//! This exercises a bounded checker over caller-supplied host fixtures, NOT
//! the full multi-host pilot proof; no host is run by these tests.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified by this suite.

#[allow(dead_code)]
#[path = "../src/host_fixture_gate.rs"]
mod host_fixture_gate;

use host_fixture_gate::{Value, run};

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

fn fixture(host: &str, evidence_date: &str, result: &str) -> Value {
    Value::Obj(vec![
        ("host".to_owned(), Value::Str(host.to_owned())),
        (
            "evidence_date".to_owned(),
            Value::Str(evidence_date.to_owned()),
        ),
        ("result".to_owned(), Value::Str(result.to_owned())),
    ])
}

fn bundle(fixtures: Vec<Value>) -> Value {
    Value::Obj(vec![("fixtures".to_owned(), Value::Arr(fixtures))])
}

#[test]
fn three_distinct_dated_fixtures_are_live() {
    let input = bundle(vec![
        fixture("host-a", "2026-12-01", "fail_closed"),
        fixture("host-b", "2026-12-02", "fail_closed"),
        fixture("host-c", "2026-12-03", "fail_closed"),
    ]);

    let result = run(&input).expect("well-formed fixtures must produce a receipt");

    assert_eq!(as_str(field(&result, "schema")), "mn-host-fixture-gate/1");
    assert_eq!(as_str(field(&result, "status")), "live");
    assert!(as_bool(field(&result, "live")));
    assert!(as_bool(field(&result, "pass")));
    assert_eq!(as_num(field(&result, "fixture_count")), 3);
    assert_eq!(as_num(field(&result, "host_count")), 3);
    assert_eq!(as_num(field(&result, "min_distinct_hosts")), 3);
    assert_eq!(
        as_arr(field(&result, "hosts")),
        &[
            Value::Str("host-a".to_owned()),
            Value::Str("host-b".to_owned()),
            Value::Str("host-c".to_owned()),
        ]
    );
    assert!(as_bool(field(
        field(&result, "invariant"),
        "at_least_three_distinct_hosts"
    )));
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
    assert!(!as_bool(field(&result, "behavior_verified")));
    assert!(result.to_json_string().contains("mn-host-fixture-gate/1"));
}

#[test]
fn duplicate_undated_and_short_bundles_are_named_refusals() {
    let duplicated = bundle(vec![
        fixture("host-a", "2026-12-01", "fail_closed"),
        fixture("host-a", "2026-12-02", "fail_closed"),
        fixture("host-b", "2026-12-01", "fail_closed"),
        fixture("host-c", "2026-12-01", "fail_closed"),
    ]);
    let result = run(&duplicated).expect("well-formed fixtures must produce a receipt");
    assert_eq!(as_str(field(&result, "status")), "duplicate_host");
    assert!(!as_bool(field(&result, "live")));
    assert!(!as_bool(field(&result, "pass")));
    assert_eq!(
        as_arr(field(&result, "duplicate_hosts")),
        &[Value::Str("host-a".to_owned())]
    );
    assert!(as_str(field(&result, "reason")).contains("host-a"));
    assert!(!as_bool(field(
        field(&result, "invariant"),
        "no_duplicate_hosts"
    )));

    let undated = bundle(vec![
        fixture("host-a", "2026-12-01", "fail_closed"),
        fixture("host-b", "", "fail_closed"),
        fixture("host-c", "2026-12-01", "fail_closed"),
    ]);
    let result = run(&undated).expect("well-formed fixtures must produce a receipt");
    assert_eq!(as_str(field(&result, "status")), "undated_evidence");
    assert!(!as_bool(field(&result, "pass")));
    assert_eq!(
        as_arr(field(&result, "undated_hosts")),
        &[Value::Str("host-b".to_owned())]
    );
    assert!(as_str(field(&result, "reason")).contains("no dated evidence"));
    assert!(!as_bool(field(
        field(&result, "invariant"),
        "all_evidence_dated"
    )));

    let short = bundle(vec![
        fixture("host-a", "2026-12-01", "fail_closed"),
        fixture("host-b", "2026-12-02", "fail_closed"),
    ]);
    let result = run(&short).expect("well-formed fixtures must produce a receipt");
    assert_eq!(as_str(field(&result, "status")), "insufficient_hosts");
    assert!(!as_bool(field(&result, "live")));
    assert!(!as_bool(field(&result, "pass")));
    assert_eq!(as_num(field(&result, "host_count")), 2);
    assert!(as_str(field(&result, "reason")).contains("at least 3"));
    assert!(!as_bool(field(
        field(&result, "invariant"),
        "at_least_three_distinct_hosts"
    )));
}

#[test]
fn no_fixtures_is_honest_empty_not_a_pass() {
    let input = bundle(Vec::new());

    let result = run(&input).expect("an empty fixture set is well-formed");

    assert_eq!(as_str(field(&result, "status")), "empty");
    assert!(!as_bool(field(&result, "live")));
    assert!(!as_bool(field(&result, "pass")));
    assert_eq!(as_num(field(&result, "fixture_count")), 0);
    assert_eq!(as_num(field(&result, "host_count")), 0);
    assert!(as_arr(field(&result, "hosts")).is_empty());
    assert!(as_arr(field(&result, "supplied_evidence")).is_empty());
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
}
