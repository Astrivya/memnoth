//! Wave-6 F57 — three receipt tests for the written-refusal policy: a pass
//! that honours requested lanes with no refusal, a named refusal that forces
//! a hosted request onto the local lane, and an empty request set reported
//! honestly.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads receipt fields directly.

#[allow(dead_code)]
#[path = "../src/toll_refusal.rs"]
mod toll_refusal;

use toll_refusal::{SCHEMA, Value, run};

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

fn request(lane: &str) -> Value {
    Value::Obj(vec![("lane".to_owned(), text(lane))])
}

#[test]
fn requested_lanes_are_honored_without_a_written_refusal() {
    let received = run(&Value::Obj(vec![(
        "requests".to_owned(),
        Value::Arr(vec![request("hosted"), request("local")]),
    )]))
    .expect("routing receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-toll-refusal/1");
    assert!(!as_bool(field(&received, "toll_refused_in_writing")));
    assert_eq!(as_num(field(&received, "requests")), 2);
    assert_eq!(as_num(field(&received, "hosted")), 1);
    assert_eq!(as_num(field(&received, "local")), 1);
    assert_eq!(as_num(field(&received, "forced_local")), 0);

    let rows = as_arr(field(&received, "decisions"));
    assert_eq!(rows.len(), 2);
    assert_eq!(as_str(field(&rows[0], "lane")), "hosted");
    assert!(!as_bool(field(&rows[0], "forced_local")));
    assert_eq!(as_str(field(&rows[1], "lane")), "local");
    assert!(as_str(field(&received, "scope")).contains("no charge amounts"));
}

#[test]
fn a_written_refusal_forces_local_and_names_the_reason() {
    let received = run(&Value::Obj(vec![
        (
            "requests".to_owned(),
            Value::Arr(vec![request("hosted"), request("local")]),
        ),
        ("toll_refused_in_writing".to_owned(), Value::Bool(true)),
    ]))
    .expect("a written refusal still produces a receipt");

    assert!(as_bool(field(&received, "toll_refused_in_writing")));
    assert_eq!(as_num(field(&received, "requests")), 2);
    assert_eq!(as_num(field(&received, "forced_local")), 2);
    assert_eq!(as_num(field(&received, "hosted")), 0);
    assert_eq!(as_num(field(&received, "local")), 2);

    let rows = as_arr(field(&received, "decisions"));
    assert_eq!(as_str(field(&rows[0], "requested")), "hosted");
    assert_eq!(as_str(field(&rows[0], "lane")), "local");
    assert!(as_bool(field(&rows[0], "forced_local")));
    assert_eq!(as_str(field(&rows[0], "reason")), "toll_refused_in_writing");

    let error = run(&Value::Obj(vec![(
        "requests".to_owned(),
        Value::Arr(vec![request("sideways")]),
    )]))
    .expect_err("an unknown lane emits no receipt");
    assert!(error.contains("unknown lane"), "{error}");
}

#[test]
fn no_requests_report_zero_and_no_decisions() {
    let received = run(&Value::Obj(vec![])).expect("empty routing receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_num(field(&received, "requests")), 0);
    assert!(!as_bool(field(&received, "toll_refused_in_writing")));
    assert_eq!(as_num(field(&received, "forced_local")), 0);
    assert_eq!(as_num(field(&received, "local")), 0);
    assert_eq!(as_num(field(&received, "hosted")), 0);
    assert!(as_arr(field(&received, "decisions")).is_empty());
}
