//! Wave-6 F55 — three receipt tests for the charter gate: a signed, funded
//! charter passes; a short, unfunded charter is killed with its gaps named;
//! an empty charter set is reported honestly.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads receipt fields directly.

#[allow(dead_code)]
#[path = "../src/charter_gate.rs"]
mod charter_gate;

use charter_gate::{SCHEMA, Value, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{}' in {:?}", key, value)),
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

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn charter(org: &str, signed: bool, funded: bool) -> Value {
    Value::Obj(vec![
        ("org".to_owned(), text(org)),
        ("signed".to_owned(), Value::Bool(signed)),
        ("funded".to_owned(), Value::Bool(funded)),
    ])
}

#[test]
fn two_signed_orgs_with_a_funded_pool_go_live() {
    let received = run(&Value::Obj(vec![(
        "charters".to_owned(),
        Value::Arr(vec![
            charter("org-a", true, true),
            charter("org-b", true, false),
            charter("org-c", false, true),
        ]),
    )]))
    .expect("charter receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-charter-gate/1");
    assert_eq!(as_str(field(&received, "verdict")), "live");
    assert!(as_bool(field(&received, "live")));
    assert_eq!(as_num(field(&received, "distinct_signed_orgs")), 2);
    assert!(as_bool(field(&received, "pool_funded")));
    assert!(as_arr(field(&received, "gaps")).is_empty());
    assert_eq!(*field(&received, "reason"), Value::Null);
    let names: Vec<&str> = as_arr(field(&received, "signed_orgs"))
        .iter()
        .map(as_str)
        .collect();
    assert_eq!(names, ["org-a", "org-b"]);
    assert!(
        received
            .to_json_string()
            .contains("\"schema\":\"mn-charter-gate/1\"")
    );
}

#[test]
fn too_few_signers_and_an_unfunded_pool_name_their_gaps() {
    let received = run(&Value::Arr(vec![charter("only-org", true, false)]))
        .expect("a kill still produces a receipt");

    assert_eq!(as_str(field(&received, "verdict")), "kill");
    assert!(!as_bool(field(&received, "live")));
    assert_eq!(as_num(field(&received, "distinct_signed_orgs")), 1);
    assert!(!as_bool(field(&received, "pool_funded")));
    assert_eq!(
        as_str(field(&received, "reason")),
        "insufficient_signers_and_pool_unfunded"
    );
    let gaps: Vec<&str> = as_arr(field(&received, "gaps"))
        .iter()
        .map(as_str)
        .collect();
    assert_eq!(gaps, ["insufficient_signers", "pool_unfunded"]);

    let error = run(&Value::Arr(vec![Value::Obj(vec![(
        "org".to_owned(),
        Value::Num(7),
    )])]))
    .expect_err("a malformed charter emits no receipt");
    assert!(error.contains("'org'"), "{error}");
}

#[test]
fn no_charters_report_zero_signers_and_both_gaps() {
    let received = run(&Value::Obj(vec![])).expect("empty charter receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_str(field(&received, "verdict")), "kill");
    assert_eq!(as_num(field(&received, "distinct_signed_orgs")), 0);
    assert!(!as_bool(field(&received, "pool_funded")));
    assert!(as_arr(field(&received, "signed_orgs")).is_empty());
    assert!(as_arr(field(&received, "funded_orgs")).is_empty());
    assert_eq!(
        as_str(field(&received, "reason")),
        "insufficient_signers_and_pool_unfunded"
    );
}
