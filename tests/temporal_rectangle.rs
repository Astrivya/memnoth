//! P0-17 receipt tests for the bi-temporal rectangle core.
//!
//! Compiled with plain `rustc --test` as well as `cargo test`: the module is
//! pulled in by path so no change to `src/lib.rs` is needed to run these.
//! Every test reads the verdicts [`contains`] and [`intersect`] return and
//! the receipts [`run`] emits, because the receipt is the contract a caller
//! actually sees.

#[path = "../src/temporal_rectangle.rs"]
mod temporal_rectangle;

use std::collections::BTreeMap;
use temporal_rectangle::{Rect, SCHEMA, Value, contains, intersect, run};

fn rect(valid_from: u64, valid_to: u64, known_from: u64, known_to: u64) -> Rect {
    Rect {
        valid_from,
        valid_to,
        known_from,
        known_to,
    }
}

fn rect_value(r: &Rect) -> Value {
    let mut fields = BTreeMap::new();
    fields.insert("valid_from".to_string(), Value::Num(r.valid_from));
    fields.insert("valid_to".to_string(), Value::Num(r.valid_to));
    fields.insert("known_from".to_string(), Value::Num(r.known_from));
    fields.insert("known_to".to_string(), Value::Num(r.known_to));
    Value::Obj(fields)
}

fn obj(entries: &[(&str, Value)]) -> Value {
    let mut fields = BTreeMap::new();
    for (key, value) in entries {
        fields.insert(key.to_string(), value.clone());
    }
    Value::Obj(fields)
}

/// All four corners of a rectangle are inside it: bounds are inclusive.
#[test]
fn contains_corners_inclusive() {
    let r = rect(10, 20, 30, 40);
    assert!(contains(&r, 10, 30));
    assert!(contains(&r, 10, 40));
    assert!(contains(&r, 20, 30));
    assert!(contains(&r, 20, 40));
    assert!(contains(&r, 15, 35));
    assert!(!contains(&r, 9, 35));
    assert!(!contains(&r, 21, 35));
    assert!(!contains(&r, 15, 29));
    assert!(!contains(&r, 15, 41));

    // An empty rectangle contains nothing, not even its own edge values.
    let empty = rect(21, 20, 30, 40);
    assert!(empty.is_empty());
    assert!(!contains(&empty, 20, 35));
    assert!(!contains(&empty, 21, 35));

    let receipt = run(&obj(&[
        ("op", Value::Str("contains".to_string())),
        ("rect", rect_value(&r)),
        ("valid", Value::Num(20)),
        ("known", Value::Num(40)),
    ]))
    .expect("a corner query must produce a receipt");
    let Value::Obj(fields) = &receipt else {
        panic!("a receipt is a JSON object");
    };
    assert_eq!(fields.get("schema"), Some(&Value::Str(SCHEMA.to_string())));
    assert_eq!(fields.get("contains"), Some(&Value::Bool(true)));
    assert_eq!(fields.get("valid"), Some(&Value::Num(20)));
    assert_eq!(fields.get("known"), Some(&Value::Num(40)));
}

/// Overlapping rectangles clamp to the exact overlap on both axes.
#[test]
fn intersect_overlap_exact() {
    let a = rect(10, 30, 30, 50);
    let b = rect(20, 40, 40, 60);
    let expected = rect(20, 30, 40, 50);
    assert_eq!(intersect(&a, &b), Some(expected));
    assert_eq!(intersect(&b, &a), Some(expected));

    // Touching at one inclusive instant on both axes is a one-point overlap.
    let touching = rect(30, 40, 50, 60);
    assert_eq!(intersect(&a, &touching), Some(rect(30, 30, 50, 50)));

    let receipt = run(&obj(&[
        ("op", Value::Str("intersect".to_string())),
        ("a", rect_value(&a)),
        ("b", rect_value(&b)),
    ]))
    .expect("an overlap query must produce a receipt");
    let Value::Obj(fields) = &receipt else {
        panic!("a receipt is a JSON object");
    };
    assert_eq!(fields.get("schema"), Some(&Value::Str(SCHEMA.to_string())));
    assert_eq!(fields.get("intersect"), Some(&rect_value(&expected)));
    assert_eq!(fields.get("disjoint"), Some(&Value::Bool(false)));
}

/// Disjoint on either axis — valid or known — means no intersection.
#[test]
fn disjoint_none_on_either_axis() {
    let a = rect(0, 9, 0, 50);
    let valid_disjoint = rect(10, 20, 0, 50);
    assert_eq!(intersect(&a, &valid_disjoint), None);

    let known_disjoint = rect(0, 9, 51, 60);
    assert_eq!(intersect(&a, &known_disjoint), None);

    // An empty operand intersects nothing, however wide the other spans.
    let empty = rect(5, 4, 0, 50);
    assert_eq!(intersect(&a, &empty), None);
    assert_eq!(intersect(&empty, &a), None);

    let receipt = run(&obj(&[
        ("op", Value::Str("intersect".to_string())),
        ("a", rect_value(&a)),
        ("b", rect_value(&known_disjoint)),
    ]))
    .expect("a disjoint query must produce a receipt");
    let Value::Obj(fields) = &receipt else {
        panic!("a receipt is a JSON object");
    };
    assert_eq!(fields.get("intersect"), Some(&Value::Null));
    assert_eq!(fields.get("disjoint"), Some(&Value::Bool(true)));
}
