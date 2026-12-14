//! Wave-6 F94 — receipt tests for the cross-editor twin parity check.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified by this suite.

#[allow(dead_code)]
#[path = "../src/twin_receipt_parity.rs"]
mod twin_receipt_parity;

use twin_receipt_parity::{Value, run};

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

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        other => panic!("expected boolean, got {other:?}"),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(n) => *n,
        other => panic!("expected number, got {other:?}"),
    }
}

fn receipt(editor: &str, text: &str) -> Value {
    Value::Obj(vec![
        ("editor".to_owned(), Value::Str(editor.to_owned())),
        ("receipt".to_owned(), Value::Str(text.to_owned())),
    ])
}

#[test]
fn identical_texts_from_two_editors_pass_as_twin() {
    let text = "session-ok edits=3 tests=passed\n";
    let input = Value::Obj(vec![(
        "receipts".to_owned(),
        Value::Arr(vec![receipt("editor-a", text), receipt("editor-b", text)]),
    )]);

    let result = run(&input).expect("well-formed receipts must produce a receipt");

    assert_eq!(as_str(field(&result, "schema")), "mn-twin-parity/1");
    assert_eq!(as_str(field(&result, "status")), "twin");
    assert!(as_bool(field(&result, "twin")));
    assert!(as_bool(field(&result, "equal")));
    assert!(as_bool(field(&result, "byte_identical")));
    assert_eq!(as_num(field(&result, "editor_count")), 2);
    assert_eq!(as_num(field(&result, "receipt_count")), 2);
    assert!(as_bool(field(
        field(&result, "invariant"),
        "at_least_two_editors"
    )));
    assert!(result.to_json_string().contains("mn-twin-parity/1"));
}

#[test]
fn diverging_text_is_a_named_refusal_to_claim_a_twin() {
    let input = Value::Obj(vec![(
        "receipts".to_owned(),
        Value::Arr(vec![
            receipt("editor-a", "session-ok edits=3 tests=passed\n"),
            receipt("editor-b", "session-ok edits=3 tests=passed"),
        ]),
    )]);

    let result = run(&input).expect("well-formed receipts must produce a receipt");

    assert_eq!(as_str(field(&result, "status")), "not_twin");
    assert!(!as_bool(field(&result, "twin")));
    assert!(!as_bool(field(&result, "byte_identical")));
    assert_eq!(
        as_arr(field(&result, "differing_editors")),
        &[Value::Str("editor-b".to_owned())]
    );
    assert!(as_str(field(&result, "reason")).contains("differs byte-for-byte"));
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
}

#[test]
fn no_receipts_is_reported_as_empty_not_as_a_twin() {
    let input = Value::Obj(vec![("receipts".to_owned(), Value::Arr(Vec::new()))]);

    let result = run(&input).expect("an empty receipt set is well-formed");

    assert_eq!(as_str(field(&result, "status")), "empty");
    assert!(!as_bool(field(&result, "twin")));
    assert_eq!(as_num(field(&result, "receipt_count")), 0);
    assert_eq!(as_num(field(&result, "editor_count")), 0);
    assert!(as_arr(field(&result, "editors")).is_empty());
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
}
