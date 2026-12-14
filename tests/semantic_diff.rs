//! Wave-6 F16 — receipt tests for the offline semantic-diff kernel.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified by this suite.

#[allow(dead_code)]
#[path = "../src/semantic_diff.rs"]
mod semantic_diff;

use semantic_diff::{Value, run};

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

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(n) => *n,
        other => panic!("expected number, got {other:?}"),
    }
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        other => panic!("expected boolean, got {other:?}"),
    }
}

fn symbol(name: &str, kind: &str, path: &str, line: u64) -> Value {
    Value::Obj(vec![
        ("name".to_owned(), Value::Str(name.to_owned())),
        ("kind".to_owned(), Value::Str(kind.to_owned())),
        ("path".to_owned(), Value::Str(path.to_owned())),
        ("container".to_owned(), Value::Null),
        ("exported".to_owned(), Value::Bool(true)),
        ("line".to_owned(), Value::Num(line)),
        ("end_line".to_owned(), Value::Num(line + 1)),
    ])
}

fn snapshot(precision: &str, symbols: Vec<Value>) -> Value {
    Value::Obj(vec![
        ("symbols".to_owned(), Value::Arr(symbols)),
        ("precision".to_owned(), Value::Str(precision.to_owned())),
    ])
}

fn input(base: Value, head: Value) -> Value {
    Value::Obj(vec![("base".to_owned(), base), ("head".to_owned(), head)])
}

#[test]
fn offline_receipt_recomputes_added_removed_and_changed() {
    let base = snapshot(
        "exact",
        vec![
            symbol("keep", "fn", "src/a.rs", 1),
            symbol("gone", "fn", "src/a.rs", 10),
            symbol("moved", "fn", "src/a.rs", 20),
        ],
    );
    let head = snapshot(
        "exact",
        vec![
            symbol("keep", "fn", "src/a.rs", 1),
            symbol("moved", "fn", "src/b.rs", 20),
            symbol("fresh", "fn", "src/a.rs", 30),
        ],
    );

    let first =
        run(&input(base.clone(), head.clone())).expect("well-formed snapshots produce a receipt");
    let second = run(&input(base, head)).expect("the same snapshots must recompute");

    assert_eq!(as_str(field(&first, "schema")), "mn-semantic-diff/1");
    assert_eq!(as_str(field(&first, "status")), "diff");
    assert_eq!(as_str(field(&first, "precision")), "exact");
    assert_eq!(as_num(field(field(&first, "counts"), "added")), 2);
    assert_eq!(as_num(field(field(&first, "counts"), "removed")), 2);
    assert_eq!(as_num(field(field(&first, "counts"), "changed")), 0);
    assert!(as_bool(field(
        field(&first, "invariant"),
        "counts_reconcile"
    )));
    // A third party recomputing offline gets byte-identical receipt and hash.
    assert_eq!(first.to_json_string(), second.to_json_string());
    assert_eq!(
        as_str(field(&first, "fingerprint")),
        as_str(field(&second, "fingerprint"))
    );
    assert!(!as_str(field(&first, "fingerprint")).is_empty());
}

#[test]
fn ambiguous_identity_is_skipped_by_name_not_guessed() {
    let base = snapshot("lexical", vec![symbol("dup", "fn", "src/a.rs", 1)]);
    let head = snapshot(
        "lexical",
        vec![
            symbol("dup", "fn", "src/a.rs", 1),
            symbol("dup", "fn", "src/a.rs", 9),
        ],
    );

    let result =
        run(&input(base, head)).expect("duplicates are well-formed and must produce a receipt");

    let skipped = as_arr(field(&result, "skipped"));
    assert_eq!(skipped.len(), 1);
    assert_eq!(as_str(field(&skipped[0], "reason")), "ambiguous_identity");
    assert_eq!(as_num(field(field(&result, "counts"), "skipped")), 1);
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
    // The ambiguous identity is not reported as a fabricated add/remove.
    assert!(as_arr(field(&result, "added")).is_empty());
    assert!(as_arr(field(&result, "removed")).is_empty());
    assert!(
        !run(&Value::Obj(vec![(
            "base".to_owned(),
            snapshot("exact", Vec::new())
        )]))
        .is_ok()
    );
}

#[test]
fn empty_snapshots_produce_an_empty_receipt() {
    let result = run(&input(
        snapshot("exact", Vec::new()),
        snapshot("exact", Vec::new()),
    ))
    .expect("empty snapshots are well-formed and must produce a receipt");

    assert_eq!(as_str(field(&result, "status")), "empty");
    assert!(as_arr(field(&result, "added")).is_empty());
    assert!(as_arr(field(&result, "removed")).is_empty());
    assert!(as_arr(field(&result, "changed")).is_empty());
    assert!(as_arr(field(&result, "skipped")).is_empty());
    assert_eq!(as_num(field(field(&result, "counts"), "total")), 0);
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
}
