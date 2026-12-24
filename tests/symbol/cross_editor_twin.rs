//! F94 — receipt tests for the cross-editor twin check.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test tests/cross_editor_twin.rs` as well as under `cargo test`.
//! No existing crate file is modified by this suite.

// The tests exercise reconciliation and reporting; allow dead code for the
// parts of the module this file does not call.
#[allow(dead_code)]
#[path = "../../src/code/cross_editor_twin.rs"]
mod cross_editor_twin;

use cross_editor_twin::{Value, reconcile, run};

/// Pull a named field out of a receipt object, failing loudly if it is missing.
fn field<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    match receipt {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("receipt has no {} field: {:?}", key, receipt)),
        other => panic!("receipt is not an object: {:?}", other),
    }
}

fn is_true(value: &Value) -> bool {
    matches!(value, Value::Bool(true))
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(text) => text,
        other => panic!("expected a string field, found: {:?}", other),
    }
}

#[test]
fn two_identical_receipts_pass_as_twin() {
    let text = "session-ok edits=3 tests=passed\n";
    let receipts = vec![
        ("editor-a".to_owned(), text.to_owned()),
        ("editor-b".to_owned(), text.to_owned()),
    ];

    let receipt = reconcile(&receipts);
    assert!(is_true(field(&receipt, "equal")));
    assert!(is_true(field(&receipt, "twin")));
    assert!(is_true(field(&receipt, "byte_identical")));
    assert_eq!(field(&receipt, "status"), &Value::Str("equal".to_owned()));
    assert_eq!(field(&receipt, "editor_count"), &Value::Num(2));
    assert_eq!(field(&receipt, "receipt_count"), &Value::Num(2));
    assert_eq!(
        field(&receipt, "editors"),
        &Value::Arr(vec![
            Value::Str("editor-a".to_owned()),
            Value::Str("editor-b".to_owned()),
        ])
    );
    assert_eq!(
        field(&receipt, "reference_editor"),
        &Value::Str("editor-a".to_owned())
    );
    assert_eq!(field(&receipt, "differing_editor"), &Value::Null);
    assert_eq!(field(&receipt, "differing_editors"), &Value::Arr(vec![]));

    // The Value-shaped entry point reaches the same receipt.
    let input = Value::Obj(vec![(
        "receipts".to_owned(),
        Value::Arr(vec![
            Value::Obj(vec![
                ("editor".to_owned(), Value::Str("editor-a".to_owned())),
                ("receipt".to_owned(), Value::Str(text.to_owned())),
            ]),
            Value::Arr(vec![
                Value::Str("editor-b".to_owned()),
                Value::Str(text.to_owned()),
            ]),
        ]),
    )]);
    let via_run = run(&input).expect("twin receipt via run");
    assert_eq!(via_run.to_json_string(), receipt.to_json_string());
}

#[test]
fn differing_receipt_names_the_differing_editor() {
    let receipts = vec![
        ("editor-a".to_owned(), "session-ok edits=3".to_owned()),
        ("editor-b".to_owned(), "session-ok edits=4".to_owned()),
        ("editor-c".to_owned(), "session-ok edits=3".to_owned()),
    ];

    let receipt = reconcile(&receipts);
    assert!(!is_true(field(&receipt, "equal")));
    assert!(!is_true(field(&receipt, "twin")));
    assert!(!is_true(field(&receipt, "byte_identical")));
    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("differing".to_owned())
    );
    assert_eq!(
        field(&receipt, "differing_editor"),
        &Value::Str("editor-b".to_owned())
    );
    assert_eq!(
        field(&receipt, "differing_editors"),
        &Value::Arr(vec![Value::Str("editor-b".to_owned())])
    );
    assert_eq!(
        field(&receipt, "reference_editor"),
        &Value::Str("editor-a".to_owned())
    );

    let reason = as_str(field(&receipt, "reason"));
    assert!(
        reason.contains("editor-b"),
        "reason must name the differing editor: {}",
        reason
    );
    assert!(
        receipt.to_json_string().contains("editor-b"),
        "receipt JSON must name the differing editor"
    );

    // A trailing newline is a byte difference, never trimmed away.
    let newline_only = reconcile(&[
        ("editor-a".to_owned(), "same receipt".to_owned()),
        ("editor-b".to_owned(), "same receipt\n".to_owned()),
    ]);
    assert!(!is_true(field(&newline_only, "equal")));
    assert_eq!(
        field(&newline_only, "differing_editor"),
        &Value::Str("editor-b".to_owned())
    );
}

#[test]
fn single_editor_cannot_claim_a_twin() {
    let receipts = vec![("editor-a".to_owned(), "session-ok edits=3".to_owned())];

    let receipt = reconcile(&receipts);
    assert!(!is_true(field(&receipt, "equal")));
    assert!(!is_true(field(&receipt, "twin")));
    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("single_editor".to_owned())
    );
    assert_eq!(field(&receipt, "editor_count"), &Value::Num(1));
    assert_eq!(field(&receipt, "receipt_count"), &Value::Num(1));
    assert_eq!(field(&receipt, "differing_editors"), &Value::Arr(vec![]));
    let reason = as_str(field(&receipt, "reason"));
    assert!(
        reason.contains("single editor"),
        "reason must refuse the twin claim honestly: {}",
        reason
    );

    // Two receipts under one editor name are still a single editor.
    let same_editor = reconcile(&[
        ("editor-a".to_owned(), "session-ok edits=3".to_owned()),
        ("editor-a".to_owned(), "session-ok edits=3".to_owned()),
    ]);
    assert!(!is_true(field(&same_editor, "twin")));
    assert_eq!(
        field(&same_editor, "status"),
        &Value::Str("single_editor".to_owned())
    );

    // No receipts at all cannot claim a twin either.
    let empty = reconcile(&[]);
    assert!(!is_true(field(&empty, "twin")));
    assert_eq!(field(&empty, "status"), &Value::Str("empty".to_owned()));

    // The Value-shaped entry point refuses the claim the same way.
    let input = Value::Obj(vec![(
        "receipts".to_owned(),
        Value::Arr(vec![Value::Arr(vec![
            Value::Str("editor-a".to_owned()),
            Value::Str("session-ok edits=3".to_owned()),
        ])]),
    )]);
    let via_run = run(&input).expect("single-editor receipt via run");
    assert!(!is_true(field(&via_run, "twin")));
    assert_eq!(via_run.to_json_string(), receipt.to_json_string());
}
