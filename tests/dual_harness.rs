//! MC-07 — receipt tests for the dual-harness receipt core.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test tests/dual_harness.rs` as well as under `cargo test`.
//! Each test inspects the receipt returned by `verify`, never an internal
//! counter, so the receipt itself is what is under test.

// The tests exercise verification and reporting; allow dead code for the
// parts of the module this file does not call.
#[allow(dead_code)]
#[path = "../src/dual_harness.rs"]
mod dual_harness;

use dual_harness::{Harness, Value, run, verify};

/// Pull a named field out of a receipt object, failing loudly if it is missing.
fn field<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt has no {key} field: {receipt:?}"))
}

fn is_true(value: &Value) -> bool {
    matches!(value, Value::Bool(true))
}

/// The string items of an array field, in order.
fn strings(value: &Value) -> Vec<String> {
    match value {
        Value::Arr(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .expect("array field holds only strings")
                    .to_owned()
            })
            .collect(),
        other => panic!("expected an array, got {other:?}"),
    }
}

/// The per-harness rows of a receipt, in input order.
fn rows(receipt: &Value) -> &Vec<Value> {
    match field(receipt, "harnesses") {
        Value::Arr(rows) => rows,
        other => panic!("harnesses must be an array, got {other:?}"),
    }
}

#[test]
fn both_listed_with_env_refs_is_dual_ok() {
    let harnesses = vec![
        Harness {
            kind: "harness-a".to_owned(),
            listed: true,
            env: vec![
                ("API_KEY".to_owned(), "{env:API_KEY}".to_owned()),
                ("REGION".to_owned(), "$REGION".to_owned()),
            ],
        },
        Harness {
            kind: "harness-b".to_owned(),
            listed: true,
            env: vec![("API_KEY".to_owned(), "${API_KEY}".to_owned())],
        },
    ];

    let receipt = verify(&harnesses);
    assert_eq!(
        field(&receipt, "schema"),
        &Value::Str(dual_harness::SCHEMA.to_owned())
    );
    assert!(is_true(field(&receipt, "dual_ok")), "{receipt:?}");
    assert!(is_true(field(&receipt, "both_listed")));
    assert_eq!(field(&receipt, "harness_count"), &Value::Num(2));
    assert_eq!(field(&receipt, "listed_count"), &Value::Num(2));
    assert!(strings(field(&receipt, "literal_keys")).is_empty());
    assert_eq!(field(&receipt, "reason"), &Value::Str("dual_ok".to_owned()));

    let harness_rows = rows(&receipt);
    assert_eq!(harness_rows.len(), 2);
    for row in harness_rows {
        assert!(is_true(field(row, "listed")));
        assert!(is_true(field(row, "ok")));
        assert!(strings(field(row, "literal_keys")).is_empty());
    }
    assert_eq!(
        field(&harness_rows[0], "kind"),
        &Value::Str("harness-a".to_owned())
    );
    assert_eq!(
        field(&harness_rows[1], "kind"),
        &Value::Str("harness-b".to_owned())
    );

    // The Value-shaped entry point reaches the identical receipt.
    let input = Value::Obj(vec![(
        "harnesses".to_owned(),
        Value::Arr(vec![
            Value::Obj(vec![
                ("kind".to_owned(), Value::Str("harness-a".to_owned())),
                ("listed".to_owned(), Value::Bool(true)),
                (
                    "env".to_owned(),
                    Value::Obj(vec![
                        ("API_KEY".to_owned(), Value::Str("{env:API_KEY}".to_owned())),
                        ("REGION".to_owned(), Value::Str("$REGION".to_owned())),
                    ]),
                ),
            ]),
            Value::Obj(vec![
                ("kind".to_owned(), Value::Str("harness-b".to_owned())),
                ("listed".to_owned(), Value::Bool(true)),
                (
                    "env".to_owned(),
                    Value::Obj(vec![(
                        "API_KEY".to_owned(),
                        Value::Str("${API_KEY}".to_owned()),
                    )]),
                ),
            ]),
        ]),
    )]);
    let via_run = run(&input).expect("well-formed harnesses verify");
    assert_eq!(via_run, receipt);
}

#[test]
fn one_missing_listed_is_flagged() {
    let harnesses = vec![
        Harness {
            kind: "harness-a".to_owned(),
            listed: true,
            env: vec![("API_KEY".to_owned(), "{env:API_KEY}".to_owned())],
        },
        Harness {
            kind: "harness-b".to_owned(),
            listed: false,
            env: vec![("API_KEY".to_owned(), "$API_KEY".to_owned())],
        },
    ];

    let receipt = verify(&harnesses);
    assert!(!is_true(field(&receipt, "dual_ok")), "{receipt:?}");
    assert!(!is_true(field(&receipt, "both_listed")));
    assert_eq!(field(&receipt, "listed_count"), &Value::Num(1));
    assert_eq!(
        field(&receipt, "reason"),
        &Value::Str("not_both_listed".to_owned())
    );
    // Both entries still use references, so nothing is a literal: the only
    // failure is the second harness not listing the server.
    assert!(strings(field(&receipt, "literal_keys")).is_empty());

    let harness_rows = rows(&receipt);
    assert_eq!(harness_rows.len(), 2);
    assert_eq!(
        field(&harness_rows[0], "kind"),
        &Value::Str("harness-a".to_owned())
    );
    assert!(is_true(field(&harness_rows[0], "listed")));
    assert!(is_true(field(&harness_rows[0], "ok")));
    assert_eq!(
        field(&harness_rows[1], "kind"),
        &Value::Str("harness-b".to_owned())
    );
    assert!(!is_true(field(&harness_rows[1], "listed")));
    assert!(!is_true(field(&harness_rows[1], "ok")));
}

#[test]
fn literal_bearer_is_flagged_by_key_only() {
    let secret = "literal-token-value-12345";
    let harnesses = vec![
        Harness {
            kind: "harness-a".to_owned(),
            listed: true,
            env: vec![("AUTHORIZATION".to_owned(), format!("Bearer {secret}"))],
        },
        Harness {
            kind: "harness-b".to_owned(),
            listed: true,
            env: vec![("API_KEY".to_owned(), "{env:API_KEY}".to_owned())],
        },
    ];

    let receipt = verify(&harnesses);
    assert!(!is_true(field(&receipt, "dual_ok")), "{receipt:?}");
    assert!(is_true(field(&receipt, "both_listed")));
    assert_eq!(
        field(&receipt, "reason"),
        &Value::Str("literal_env_value".to_owned())
    );
    assert_eq!(
        strings(field(&receipt, "literal_keys")),
        ["AUTHORIZATION"],
        "the literal is named by key: {}",
        receipt.to_json_string()
    );

    let harness_rows = rows(&receipt);
    assert_eq!(
        strings(field(&harness_rows[0], "literal_keys")),
        ["AUTHORIZATION"]
    );
    assert!(!is_true(field(&harness_rows[0], "ok")));
    assert!(is_true(field(&harness_rows[1], "ok")));

    // The receipt refuses the literal by key only: the secret itself never
    // appears anywhere in the rendered receipt.
    let rendered = receipt.to_json_string();
    assert!(
        !rendered.contains(secret),
        "receipt leaks the literal: {rendered}"
    );
    assert!(
        !rendered.contains("Bearer"),
        "receipt leaks the literal: {rendered}"
    );
}
