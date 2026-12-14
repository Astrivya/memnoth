//! Wave-6 F83 — receipt checks for the bounded digital-twin missed-event gate.
//!
//! Pure, in-process checks: no filesystem, watcher or hash computation. The
//! module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads the receipt returned by `run`.

#[allow(dead_code)]
#[path = "../src/twin_reconcile_gate.rs"]
mod twin_reconcile_gate;

use twin_reconcile_gate::{SCHEMA, Value, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{}'", key)),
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

fn paths(rows: &[(&str, &str)]) -> Value {
    Value::Obj(
        rows.iter()
            .map(|(path, hash)| ((*path).to_owned(), Value::Str((*hash).to_owned())))
            .collect(),
    )
}

fn receipt(observed: Value, swept: Value, root_match: bool) -> Value {
    run(&Value::Obj(vec![
        ("pinned_root".to_owned(), Value::Str("root-a".to_owned())),
        ("root_match".to_owned(), Value::Bool(root_match)),
        ("observed".to_owned(), observed),
        ("swept".to_owned(), swept),
    ]))
    .expect("valid maps must produce a receipt")
}

/// Pass: a missed edit and a path absent from the hint set are named, the
/// stamp is downgraded, and a clean sweep is stamped current without drift.
#[test]
fn receipt_detects_missed_events_and_downgrades_the_stamp() {
    let received = receipt(
        paths(&[("a", "h1"), ("b", "h2")]),
        paths(&[("a", "h1"), ("b", "CHANGED"), ("c", "h3")]),
        true,
    );
    assert_eq!(SCHEMA, "mn-twin-reconcile-gate/1");
    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_num(field(&received, "offered")), 3);
    assert_eq!(as_num(field(&received, "skipped")), 1);
    assert_eq!(as_num(field(&received, "diverged")), 2);
    assert!(as_bool(field(&received, "reconciled")));
    assert!(!as_bool(field(&received, "verified")));
    assert!(!as_bool(field(&received, "is_current")));
    assert_eq!(as_str(field(&received, "reason")), "watcher-missed-events");

    let missed = as_arr(field(&received, "missed_paths"));
    let names: Vec<&str> = missed.iter().map(as_str).collect();
    assert_eq!(names, vec!["b", "c"]);

    let clean = receipt(paths(&[("a", "h1")]), paths(&[("a", "h1")]), true);
    assert!(as_bool(field(&clean, "verified")));
    assert_eq!(as_str(field(&clean, "reason")), "current");
    assert_eq!(as_num(field(&clean, "diverged")), 0);
}

/// Named refusal: a missing root, a non-boolean flag, a malformed map, a
/// blank path and a blank hash are each refused with the field named.
#[test]
fn receipt_malformed_maps_are_refused() {
    let valid = || paths(&[("a", "h1")]);
    let bad = [
        Value::Obj(vec![
            ("root_match".to_owned(), Value::Bool(true)),
            ("observed".to_owned(), valid()),
            ("swept".to_owned(), valid()),
        ]),
        Value::Obj(vec![
            ("pinned_root".to_owned(), Value::Str("r".to_owned())),
            ("observed".to_owned(), valid()),
            ("swept".to_owned(), valid()),
        ]),
        Value::Obj(vec![
            ("pinned_root".to_owned(), Value::Str("r".to_owned())),
            ("root_match".to_owned(), Value::Str("yes".to_owned())),
            ("observed".to_owned(), valid()),
            ("swept".to_owned(), valid()),
        ]),
        Value::Obj(vec![
            ("pinned_root".to_owned(), Value::Str("r".to_owned())),
            ("root_match".to_owned(), Value::Bool(true)),
            ("observed".to_owned(), Value::Null),
            ("swept".to_owned(), valid()),
        ]),
        Value::Obj(vec![
            ("pinned_root".to_owned(), Value::Str("r".to_owned())),
            ("root_match".to_owned(), Value::Bool(true)),
            ("observed".to_owned(), paths(&[("", "h1")])),
            ("swept".to_owned(), valid()),
        ]),
        Value::Obj(vec![
            ("pinned_root".to_owned(), Value::Str("r".to_owned())),
            ("root_match".to_owned(), Value::Bool(true)),
            ("observed".to_owned(), valid()),
            ("swept".to_owned(), paths(&[("a", "")])),
        ]),
    ];
    for input in &bad {
        let err = run(input).expect_err("malformed input must be refused");
        assert!(
            err.contains("root") || err.contains("observed") || err.contains("swept"),
            "refusal must name the cause: {err}"
        );
    }
}

/// Honest empty: no paths yields zero counts and no invented drift. Without
/// a proven root match it still refuses to claim `verified`.
#[test]
fn receipt_empty_maps_are_honest() {
    let empty = receipt(paths(&[]), paths(&[]), true);
    assert!(as_bool(field(&empty, "empty")));
    assert_eq!(as_num(field(&empty, "offered")), 0);
    assert_eq!(as_num(field(&empty, "skipped")), 0);
    assert_eq!(as_num(field(&empty, "diverged")), 0);
    assert!(as_bool(field(&empty, "reconciled")));
    assert!(as_arr(field(&empty, "missed_paths")).is_empty());
    assert!(as_bool(field(&empty, "verified")));

    let unproven = receipt(paths(&[]), paths(&[]), false);
    assert!(!as_bool(field(&unproven, "verified")));
    assert_eq!(as_str(field(&unproven, "reason")), "root-unproven");
    assert!(as_arr(field(&unproven, "missed_paths")).is_empty());
}
