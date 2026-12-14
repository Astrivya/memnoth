//! F166 — receipt tests for trial + pilot programme operations.
//!
//! The denominator is qualified pilots only, and the rate is never
//! assumed: a zero denominator reports `success_rate: null`, not a
//! fabricated number. These tests read the receipt row by row — qualified
//! pilots counted against the denominator, an empty qualification set
//! leaving an honest null rate, and unqualified pilots excluded by name.
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`; no existing crate file is
//! modified.

#[allow(dead_code)]
#[path = "../src/pilot_programme.rs"]
mod pilot_programme;

use pilot_programme::{Pilot, Value};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .get(key)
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

fn pilot_row(id: &str, qualified: bool, succeeded: bool) -> Value {
    Value::Obj(
        [
            ("id", Value::Str(id.to_string())),
            ("qualified", Value::Bool(qualified)),
            ("succeeded", Value::Bool(succeeded)),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect(),
    )
}

fn args(rows: Vec<Value>) -> Value {
    Value::Obj(
        [("pilots".to_string(), Value::Arr(rows))]
            .into_iter()
            .collect(),
    )
}

/// Qualified pilots are the denominator, and qualified successes are the
/// numerator: 2 of 3 qualified pilots succeeded, so the rate is 2/3
/// against a denominator of 3 — not against the total alone.
#[test]
fn qualified_pilots_counted_with_denominator() {
    let report = pilot_programme::run(&args(vec![
        pilot_row("alpha", true, true),
        pilot_row("beta", true, true),
        pilot_row("gamma", true, false),
    ]))
    .expect("qualified pilots must produce a receipt");

    assert_eq!(as_str(field(&report, "schema")), "mn-pilot-programme/1");
    assert_eq!(as_num(field(&report, "total")), 3);
    assert_eq!(
        as_num(field(&report, "denominator")),
        3,
        "the denominator is the qualified pilots"
    );
    assert_eq!(as_num(field(&report, "qualified_count")), 3);
    assert_eq!(as_num(field(&report, "success_count")), 2);
    assert_eq!(as_num(field(&report, "succeeded_count")), 2);

    let rate = field(&report, "success_rate")
        .as_f64()
        .expect("a non-zero denominator must yield a numeric rate");
    assert!(
        (rate - 2.0 / 3.0).abs() < 1e-12,
        "success_rate must be successes over the qualified denominator, got {rate}"
    );

    let fraction = field(&report, "success_rate_fraction");
    assert_eq!(as_num(field(fraction, "numerator")), 2);
    assert_eq!(as_num(field(fraction, "denominator")), 3);

    assert_eq!(as_num(field(&report, "excluded_count")), 0);
    assert!(as_arr(field(&report, "excluded_unqualified")).is_empty());
    assert!(as_bool(field(&report, "reconciles")));
    assert_eq!(as_arr(field(&report, "pilots")).len(), 3);
}

/// With no qualified pilot there is no denominator, so the rate is null
/// and never assumed — even when unqualified pilots claim success, and
/// even for an empty programme.
#[test]
fn zero_qualified_reports_honest_null_rate() {
    let pilots = [
        Pilot::new("alpha", false, true),
        Pilot::new("beta", false, false),
    ];
    let report = pilot_programme::evaluate(&pilots);

    assert_eq!(as_num(field(&report, "total")), 2);
    assert_eq!(as_num(field(&report, "denominator")), 0);
    assert_eq!(as_num(field(&report, "qualified_count")), 0);
    assert_eq!(
        as_num(field(&report, "success_count")),
        0,
        "an unqualified success counts nowhere"
    );
    assert_eq!(
        field(&report, "success_rate"),
        &Value::Null,
        "a zero denominator must leave the rate null, never assumed"
    );
    assert_eq!(field(&report, "success_rate_fraction"), &Value::Null);
    assert!(
        report.to_json().contains("\"success_rate\":null"),
        "the rendered receipt must say null where there is no rate"
    );

    let empty = pilot_programme::evaluate(&[]);
    assert_eq!(as_num(field(&empty, "denominator")), 0);
    assert_eq!(field(&empty, "success_rate"), &Value::Null);
}

/// Unqualified pilots are excluded from both counts and named in
/// `excluded_unqualified` (input order), with a per-pilot `counted: false`
/// row — an excluded success does not leak into the numerator.
#[test]
fn unqualified_excluded_by_name() {
    let pilots = [
        Pilot {
            id: "alpha".to_string(),
            qualified: true,
            succeeded: true,
        },
        Pilot {
            id: "beta".to_string(),
            qualified: false,
            succeeded: true,
        },
        Pilot {
            id: "gamma".to_string(),
            qualified: true,
            succeeded: false,
        },
        Pilot {
            id: "delta".to_string(),
            qualified: false,
            succeeded: false,
        },
    ];

    let report = pilot_programme::evaluate(&pilots);

    assert_eq!(as_num(field(&report, "total")), 4);
    assert_eq!(
        as_num(field(&report, "denominator")),
        2,
        "only alpha and gamma qualified"
    );
    assert_eq!(
        as_num(field(&report, "success_count")),
        1,
        "beta succeeded but was unqualified, so it must not count"
    );
    let rate = field(&report, "success_rate")
        .as_f64()
        .expect("a qualified pilot exists, so the rate is numeric");
    assert!((rate - 0.5).abs() < 1e-12, "expected 1/2, got {rate}");

    let excluded: Vec<&str> = as_arr(field(&report, "excluded_unqualified"))
        .iter()
        .map(as_str)
        .collect();
    assert_eq!(
        excluded,
        ["beta", "delta"],
        "every unqualified pilot is excluded by name, in input order"
    );
    assert_eq!(as_num(field(&report, "excluded_count")), 2);
    assert!(as_bool(field(&report, "reconciles")));

    let rows = as_arr(field(&report, "pilots"));
    assert_eq!(rows.len(), 4);
    for (row, pilot) in rows.iter().zip(&pilots) {
        assert_eq!(as_str(field(row, "id")), pilot.id);
        assert_eq!(as_bool(field(row, "qualified")), pilot.qualified);
        assert_eq!(as_bool(field(row, "succeeded")), pilot.succeeded);
        assert_eq!(
            as_bool(field(row, "counted")),
            pilot.qualified,
            "only qualified pilots are counted"
        );
        if pilot.qualified {
            assert_eq!(field(row, "reason"), &Value::Null);
        } else {
            assert_eq!(
                as_str(field(row, "reason")),
                pilot_programme::EXCLUDED_REASON
            );
        }
    }
}
