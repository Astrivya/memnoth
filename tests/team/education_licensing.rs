//! F59 — receipt tests for education/research licensing.
//!
//! The licence stays live only with at least three pilots each publishing a
//! receipt, counted against the denominator of pilots supplied. These tests
//! read the receipt row by row: three published pilots live, two published
//! pilots killed with the gap named, and an unpublished pilot named rather
//! than dropped. The module is included by path so these tests compile with
//! a plain `rustc --test` as well as under `cargo test`; no existing crate
//! file is modified.

#[allow(dead_code)]
#[path = "../../src/team/education_licensing.rs"]
mod education_licensing;

use std::collections::BTreeMap;

use education_licensing::{KillReason, Pilot, SCHEMA, Value, run, verdict};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing `{key}`"))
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

fn pilot(id: &str, kind: &str, published_receipt: bool) -> Pilot {
    Pilot::new(id, kind, published_receipt)
}

fn pilot_row(id: &str, kind: &str, published_receipt: bool) -> Value {
    Value::Obj(BTreeMap::from([
        ("id".to_string(), Value::Str(id.to_string())),
        ("kind".to_string(), Value::Str(kind.to_string())),
        (
            "published_receipt".to_string(),
            Value::Bool(published_receipt),
        ),
    ]))
}

fn input(pilots: &[Pilot]) -> Value {
    Value::Obj(BTreeMap::from([(
        "pilots".to_string(),
        Value::Arr(
            pilots
                .iter()
                .map(|p| pilot_row(&p.id, &p.kind, p.published_receipt))
                .collect(),
        ),
    )]))
}

/// Three course/lab pilots, each publishing a receipt, are live — counted
/// 3 against a denominator of 3, through `verdict` and `run` alike.
#[test]
fn receipt_three_published_pilots_live() {
    let pilots = [
        pilot("course-101", "course", true),
        pilot("lab-a", "lab", true),
        pilot("course-202", "course", true),
    ];
    let direct = verdict(&pilots);
    let receipt = run(&input(&pilots)).expect("three published pilots produce a receipt");
    assert_eq!(direct, receipt, "run and verdict agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(as_str(field(&receipt, "decision")), "live");
    assert_eq!(as_str(field(&receipt, "verdict")), "live");
    assert!(as_bool(field(&receipt, "live")));
    assert_eq!(field(&receipt, "reason"), &Value::Null);
    assert_eq!(field(&receipt, "gap"), &Value::Null);
    assert_eq!(as_num(field(&receipt, "threshold")), 3);
    assert_eq!(as_num(field(&receipt, "total")), 3);
    assert_eq!(as_num(field(&receipt, "denominator")), 3);
    assert_eq!(as_num(field(&receipt, "published_count")), 3);
    assert_eq!(as_num(field(&receipt, "numerator")), 3);
    let fraction = field(&receipt, "published_fraction");
    assert_eq!(as_num(field(fraction, "numerator")), 3);
    assert_eq!(as_num(field(fraction, "denominator")), 3);
    assert_eq!(as_num(field(&receipt, "unpublished_count")), 0);
    assert!(as_arr(field(&receipt, "unpublished_pilots")).is_empty());
    assert!(as_bool(field(&receipt, "reconciles")));

    let rows = as_arr(field(&receipt, "pilots"));
    assert_eq!(rows.len(), 3);
    assert_eq!(as_str(field(&rows[0], "id")), "course-101");
    assert_eq!(as_str(field(&rows[0], "kind")), "course");
    assert!(as_bool(field(&rows[0], "published_receipt")));
    assert!(as_bool(field(&rows[0], "counted")));
    assert_eq!(as_str(field(&rows[1], "kind")), "lab");

    let digest = as_str(field(&receipt, "receipt_hash"));
    assert_eq!(digest.len(), 16, "the receipt is bound to its pilots");
}

/// Two published pilots kill the licence even though every supplied pilot
/// published: the receipt names the gap of one more publishing pilot.
#[test]
fn receipt_two_published_pilots_killed_with_named_gap() {
    let pilots = [
        pilot("course-101", "course", true),
        pilot("lab-a", "lab", true),
    ];
    let receipt = verdict(&pilots);

    assert_eq!(as_str(field(&receipt, "decision")), "kill");
    assert_eq!(as_str(field(&receipt, "verdict")), "kill");
    assert!(!as_bool(field(&receipt, "live")));
    assert_eq!(
        as_str(field(&receipt, "reason")),
        "insufficient_published_pilots"
    );
    assert_eq!(
        as_str(field(&receipt, "reason")),
        KillReason::InsufficientPublishedPilots.as_str()
    );
    let gap = as_str(field(&receipt, "gap"));
    assert!(
        gap.contains("needs 1 more"),
        "a kill names its gap, got: {gap}"
    );
    assert!(gap.contains("2/3"), "the gap states the count, got: {gap}");
    assert_eq!(as_num(field(&receipt, "published_count")), 2);
    assert_eq!(as_num(field(&receipt, "denominator")), 2);
    assert_eq!(as_num(field(&receipt, "threshold")), 3);
    assert!(as_arr(field(&receipt, "unpublished_pilots")).is_empty());

    // No pilots at all is the same named kill through `run`, never live.
    let empty = run(&Value::Obj(BTreeMap::new())).expect("an empty set produces a receipt");
    assert_eq!(as_str(field(&empty, "decision")), "kill");
    assert_eq!(
        as_str(field(&empty, "reason")),
        KillReason::InsufficientPublishedPilots.as_str()
    );
    assert_eq!(as_num(field(&empty, "denominator")), 0);
}

/// Meeting the count of three is not enough when a fourth pilot did not
/// publish: that pilot is killed by name, counted 3 against a denominator
/// of 4.
#[test]
fn receipt_unpublished_pilot_named() {
    let pilots = [
        pilot("course-101", "course", true),
        pilot("lab-a", "lab", true),
        pilot("course-202", "course", true),
        pilot("lab-b", "lab", false),
    ];
    let receipt = run(&input(&pilots)).expect("a mixed pilot set produces a receipt");

    assert_eq!(as_str(field(&receipt, "decision")), "kill");
    assert!(!as_bool(field(&receipt, "live")));
    assert_eq!(as_str(field(&receipt, "reason")), "unpublished_pilots");
    assert_eq!(
        as_str(field(&receipt, "reason")),
        KillReason::UnpublishedPilots.as_str()
    );
    assert_eq!(as_num(field(&receipt, "published_count")), 3);
    assert_eq!(as_num(field(&receipt, "total")), 4);
    assert_eq!(as_num(field(&receipt, "denominator")), 4);
    let fraction = field(&receipt, "published_fraction");
    assert_eq!(as_num(field(fraction, "numerator")), 3);
    assert_eq!(as_num(field(fraction, "denominator")), 4);

    let unpublished = as_arr(field(&receipt, "unpublished_pilots"));
    assert_eq!(unpublished.len(), 1);
    assert_eq!(as_str(&unpublished[0]), "lab-b");
    assert_eq!(as_num(field(&receipt, "unpublished_count")), 1);
    let gap = as_str(field(&receipt, "gap"));
    assert!(gap.contains("lab-b"), "the gap names the pilot, got: {gap}");

    let rows = as_arr(field(&receipt, "pilots"));
    let lab_b = rows
        .iter()
        .find(|row| as_str(field(row, "id")) == "lab-b")
        .expect("the unpublished pilot row is present");
    assert!(!as_bool(field(lab_b, "published_receipt")));
    assert!(!as_bool(field(lab_b, "counted")));
}
