//! Wave-6 F65 — three receipt tests for the propagation-gate core: a
//! strictly positive gain ships, a named refusal emits no receipt, and no
//! shared keys report an honest quarantine with zero denominators.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Each test asserts receipt fields rather than trusting the
//! module's own summary of what it did.

#[allow(dead_code)]
#[path = "../src/poison_quarantine.rs"]
mod poison_quarantine;

use poison_quarantine::{SCHEMA, Value, run};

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

fn as_float(value: &Value) -> f64 {
    match value {
        Value::Float(number) => *number,
        Value::Num(number) => *number as f64,
        _ => panic!("expected a float, got {:?}", value),
    }
}

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {:?}", value),
    }
}

fn close(left: f64, right: f64) -> bool {
    (left - right).abs() < 1e-9
}

fn pair(key: &str, score: f64) -> Value {
    Value::Arr(vec![Value::Str(key.to_owned()), Value::Float(score)])
}

fn evaluate(local: Vec<Value>, hosted: Vec<Value>) -> Value {
    run(&Value::Obj(vec![
        ("local".to_owned(), Value::Arr(local)),
        ("hosted".to_owned(), Value::Arr(hosted)),
    ]))
    .expect("gate receipt")
}

#[test]
fn positive_gain_ships_and_only_shared_keys_count() {
    let received = evaluate(
        vec![pair("a", 0.4), pair("b", 0.6), pair("orphan", 0.9)],
        vec![pair("a", 0.7), pair("b", 0.9), pair("extra", 0.1)],
    );

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-poison-quarantine/1");
    assert_eq!(as_num(field(&received, "common_count")), 2);
    assert_eq!(as_num(field(&received, "local_denominator")), 2);
    assert_eq!(as_num(field(&received, "hosted_denominator")), 2);
    assert!(close(as_float(field(&received, "local_mean")), 0.5));
    assert!(close(as_float(field(&received, "hosted_mean")), 0.8));
    assert!(close(as_float(field(&received, "gain")), 0.3));
    assert_eq!(
        field(&received, "gain"),
        field(&received, "propagation_gain")
    );
    assert_eq!(as_str(field(&received, "verdict")), "ship");
    assert_eq!(field(&received, "ship"), &Value::Bool(true));

    let local_only = as_arr(field(&received, "local_only_keys"));
    assert_eq!(local_only.len(), 1);
    assert_eq!(as_str(&local_only[0]), "orphan");
    let hosted_only = as_arr(field(&received, "hosted_only_keys"));
    assert_eq!(hosted_only.len(), 1);
    assert_eq!(as_str(&hosted_only[0]), "extra");
}

#[test]
fn unknown_action_and_malformed_scores_are_refused() {
    let error = run(&Value::Obj(vec![
        ("action".to_owned(), Value::Str("migrate".to_owned())),
        ("local".to_owned(), Value::Arr(vec![pair("a", 0.4)])),
        ("hosted".to_owned(), Value::Arr(vec![pair("a", 0.7)])),
    ]))
    .expect_err("an unknown action emits no receipt");
    assert!(error.contains("unknown"), "{error}");

    let error = run(&Value::Obj(vec![
        (
            "local".to_owned(),
            Value::Arr(vec![Value::Arr(vec![Value::Str("a".to_owned())])]),
        ),
        ("hosted".to_owned(), Value::Arr(vec![pair("a", 0.7)])),
    ]))
    .expect_err("a malformed pair emits no receipt");
    assert!(error.contains("two fields"), "{error}");

    let error = run(&Value::Obj(vec![
        (
            "local".to_owned(),
            Value::Arr(vec![Value::Arr(vec![
                Value::Str("a".to_owned()),
                Value::Str("high".to_owned()),
            ])]),
        ),
        ("hosted".to_owned(), Value::Arr(vec![pair("a", 0.7)])),
    ]))
    .expect_err("a non-numeric score emits no receipt");
    assert!(error.contains("number"), "{error}");
}

#[test]
fn no_shared_keys_report_a_zero_gain_and_a_quarantine() {
    let received = evaluate(vec![pair("a", 0.5)], vec![pair("b", 0.9)]);

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_num(field(&received, "common_count")), 0);
    assert_eq!(as_num(field(&received, "local_denominator")), 0);
    assert_eq!(as_num(field(&received, "hosted_denominator")), 0);
    assert!(close(as_float(field(&received, "local_mean")), 0.0));
    assert!(close(as_float(field(&received, "hosted_mean")), 0.0));
    assert!(close(as_float(field(&received, "gain")), 0.0));
    assert_eq!(as_str(field(&received, "verdict")), "kill");
    assert_eq!(field(&received, "ship"), &Value::Bool(false));
    assert!(as_str(field(&received, "note")).contains("no shared keys"));
}
