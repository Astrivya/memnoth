//! F155 — receipt tests for the cloud ops pack: cost per call measured from
//! real counters, an honest null at zero calls, and headroom against a
//! supplied ceiling.
//!
//! The module is included by path so these tests compile with a plain `rustc
//! --test` as well as under `cargo test`. No existing crate file is modified.

#[allow(dead_code)]
#[path = "../../src/integrations/cloud_ops.rs"]
mod cloud_ops;

use cloud_ops::{Counter, Value};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("receipt carries '{key}'"))
}

/// Receipt 1 — cost per call is the measured total divided by measured calls.
#[test]
fn cost_per_call_is_total_divided_by_calls() {
    let counter = Counter {
        calls: 8,
        total_micros: 1000,
    };
    assert_eq!(cloud_ops::cost_per_call(&counter), Value::UInt(125));

    // A total that does not divide evenly reports the fractional average,
    // still the same measured quotient — never a rounded or guessed rate.
    let uneven = Counter {
        calls: 3,
        total_micros: 1000,
    };
    match cloud_ops::cost_per_call(&uneven) {
        Value::Float(average) => {
            assert!((average - 1000.0 / 3.0).abs() < 1e-9, "{average}");
        }
        other => panic!("expected fractional quotient, got {other:?}"),
    }

    let receipt = cloud_ops::run(&Value::Obj(vec![
        ("calls".to_owned(), Value::UInt(8)),
        ("total_micros".to_owned(), Value::UInt(1000)),
    ]))
    .expect("measured counters build a receipt");
    assert_eq!(
        field(&receipt, "schema"),
        &Value::Str(cloud_ops::SCHEMA.to_owned())
    );
    assert_eq!(field(&receipt, "calls"), &Value::UInt(8));
    assert_eq!(field(&receipt, "total_micros"), &Value::UInt(1000));
    assert_eq!(field(&receipt, "cost_per_call_micros"), &Value::UInt(125));
    assert_eq!(
        field(&receipt, "basis"),
        &Value::Str("measured_counters".to_owned())
    );
    assert!(
        receipt
            .to_json_string()
            .contains("\"cost_per_call_micros\":125"),
        "{}",
        receipt.to_json_string()
    );
}

/// Receipt 2 — zero calls is an honest null, never an estimated cost.
#[test]
fn zero_calls_is_honest_null_never_estimated() {
    for total_micros in [0, 999] {
        let counter = Counter {
            calls: 0,
            total_micros,
        };
        assert_eq!(
            cloud_ops::cost_per_call(&counter),
            Value::Null,
            "calls=0 total_micros={total_micros}"
        );
        assert_ne!(cloud_ops::cost_per_call(&counter), Value::UInt(0));
    }

    let receipt = cloud_ops::run(&Value::Obj(vec![
        ("calls".to_owned(), Value::UInt(0)),
        ("total_micros".to_owned(), Value::UInt(0)),
        ("ceiling_calls".to_owned(), Value::UInt(10)),
    ]))
    .expect("zero calls still builds an honest receipt");
    assert_eq!(field(&receipt, "cost_per_call_micros"), &Value::Null);
    assert!(
        receipt
            .to_json_string()
            .contains("\"cost_per_call_micros\":null"),
        "{}",
        receipt.to_json_string()
    );
}

/// Receipt 3 — headroom is the supplied ceiling minus measured calls.
#[test]
fn headroom_is_ceiling_minus_calls() {
    let counter = Counter {
        calls: 30,
        total_micros: 300,
    };
    assert_eq!(cloud_ops::capacity(&counter, 100), Value::Int(70));
    assert_eq!(
        cloud_ops::capacity(
            &Counter {
                calls: 100,
                total_micros: 0,
            },
            100
        ),
        Value::Int(0)
    );
    // Past the ceiling the headroom goes negative: the overrun is shown,
    // not saturated away to a plausible-looking zero.
    assert_eq!(
        cloud_ops::capacity(
            &Counter {
                calls: 120,
                total_micros: 0,
            },
            100
        ),
        Value::Int(-20)
    );

    let receipt = cloud_ops::run(&Value::Obj(vec![
        ("calls".to_owned(), Value::UInt(30)),
        ("total_micros".to_owned(), Value::UInt(300)),
        ("ceiling_calls".to_owned(), Value::UInt(100)),
    ]))
    .expect("a supplied ceiling builds a headroom receipt");
    assert_eq!(field(&receipt, "ceiling_calls"), &Value::UInt(100));
    assert_eq!(field(&receipt, "headroom_calls"), &Value::Int(70));

    // No ceiling supplied, no headroom invented.
    let open = cloud_ops::run(&Value::Obj(vec![
        ("calls".to_owned(), Value::UInt(30)),
        ("total_micros".to_owned(), Value::UInt(300)),
    ]))
    .expect("counters without a ceiling still build a receipt");
    assert_eq!(field(&open, "ceiling_calls"), &Value::Null);
    assert_eq!(field(&open, "headroom_calls"), &Value::Null);
}
