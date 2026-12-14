//! Wave-6 F58 — three receipt tests for the pilot-closing gate: two pilots
//! closing using the packs pass, one closing is killed with its gap named,
//! and an empty pilot set is reported honestly.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads receipt fields directly.

#[allow(dead_code)]
#[path = "../src/pack_closings.rs"]
mod pack_closings;

use pack_closings::{SCHEMA, Value, run};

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

fn pilot(id: &str, closed: bool) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), text(id)),
        ("closed_using_pack".to_owned(), Value::Bool(closed)),
    ])
}

#[test]
fn two_pilots_closing_using_the_pack_go_live() {
    let received = run(&Value::Obj(vec![(
        "pilots".to_owned(),
        Value::Arr(vec![
            pilot("pilot-a", true),
            pilot("pilot-b", true),
            pilot("pilot-c", false),
        ]),
    )]))
    .expect("closing receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-pack-closings/1");
    assert_eq!(as_str(field(&received, "verdict")), "live");
    assert!(as_bool(field(&received, "live")));
    assert_eq!(as_num(field(&received, "closed")), 2);
    assert_eq!(as_num(field(&received, "total")), 3);
    assert!(as_arr(field(&received, "gaps")).is_empty());
    assert_eq!(*field(&received, "reason"), Value::Null);
    let ids: Vec<&str> = as_arr(field(&received, "closed_pilots"))
        .iter()
        .map(as_str)
        .collect();
    assert_eq!(ids, ["pilot-a", "pilot-b"]);
}

#[test]
fn one_closing_is_killed_with_its_gap_named() {
    let received = run(&Value::Arr(vec![
        pilot("pilot-a", true),
        pilot("pilot-b", false),
    ]))
    .expect("a kill still produces a receipt");

    assert_eq!(as_str(field(&received, "verdict")), "kill");
    assert!(!as_bool(field(&received, "live")));
    assert_eq!(as_num(field(&received, "closed")), 1);
    assert_eq!(
        as_str(field(&received, "reason")),
        "insufficient_pilot_closings"
    );
    let gaps: Vec<&str> = as_arr(field(&received, "gaps"))
        .iter()
        .map(as_str)
        .collect();
    assert_eq!(gaps, ["insufficient_pilot_closings"]);

    let error = run(&Value::Arr(vec![Value::Obj(vec![(
        "id".to_owned(),
        Value::Num(3),
    )])]))
    .expect_err("a malformed pilot emits no receipt");
    assert!(error.contains("'id'"), "{error}");
}

#[test]
fn no_pilots_report_zero_closings_and_a_named_gap() {
    let received = run(&Value::Obj(vec![])).expect("empty pilot receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_str(field(&received, "verdict")), "kill");
    assert_eq!(as_num(field(&received, "closed")), 0);
    assert_eq!(as_num(field(&received, "total")), 0);
    assert!(as_arr(field(&received, "closed_pilots")).is_empty());
    assert_eq!(
        as_str(field(&received, "reason")),
        "insufficient_pilot_closings"
    );
}
