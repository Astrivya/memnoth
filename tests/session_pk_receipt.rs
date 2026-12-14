//! Wave-6 P0-08 — three receipt tests for the CLI-side session primary-key
//! checker: one id under two organisations coexisting without cross-org
//! effects, a same-org owner mismatch refused by name, and an honest empty
//! receipt when no rows are supplied.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no shared file is changed.
//! Rows and reports are caller-supplied data; nothing here is persisted.

#[allow(dead_code)]
#[path = "../src/session_pk_receipt.rs"]
mod session_pk_receipt;

use session_pk_receipt::{SCHEMA, Value, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{key}' in {value:?}")),
        _ => panic!("expected an object, got {value:?}"),
    }
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(text) => text,
        _ => panic!("expected a string, got {value:?}"),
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
        Value::Num(number) => *number,
        _ => panic!("expected a number, got {value:?}"),
    }
}

fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn row(org: &str, id: &str, owner: Option<&str>) -> Value {
    Value::Obj(vec![
        ("org".to_owned(), s(org)),
        ("id".to_owned(), s(id)),
        ("owner".to_owned(), owner.map(s).unwrap_or(Value::Null)),
    ])
}

fn args(rows: Vec<Value>, report: Option<Value>) -> Value {
    Value::Obj(vec![
        ("rows".to_owned(), Value::Arr(rows)),
        ("report".to_owned(), report.unwrap_or(Value::Null)),
    ])
}

#[test]
fn same_id_in_two_orgs_coexists_and_a_cross_org_replay_is_inert() {
    let rows = vec![
        row("org-a", "id-1", Some("user-a")),
        row("org-b", "id-1", Some("user-b")),
    ];
    let receipt = run(&args(
        rows.clone(),
        Some(row("org-b", "id-1", Some("user-b"))),
    ))
    .expect("a same-org repeat report receipts");

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-session-pk/1");
    assert!(as_bool(field(&receipt, "ok")));
    assert_eq!(as_str(field(&receipt, "status")), "conforms");
    assert_eq!(as_str(field(&receipt, "outcome")), "updated");
    assert_eq!(*field(&receipt, "reason"), Value::Null);
    assert_eq!(as_num(field(&receipt, "rows_checked")), 2);
    assert_eq!(as_str(field(&receipt, "applied_org")), "org-b");
    assert_eq!(as_str(field(&receipt, "applied_id")), "id-1");
    assert!(as_bool(field(&receipt, "cross_org_inert")));
    assert!(as_bool(field(&receipt, "checked")));
    assert!(as_bool(field(&receipt, "receipt_only")));

    // The same id under a third org is a distinct pair, not an overwrite of
    // either stored row; the receipt names only the reported pair.
    let third = run(&args(rows, Some(row("org-c", "id-1", Some("user-c")))))
        .expect("a new org pair receipts");
    assert!(as_bool(field(&third, "ok")));
    assert_eq!(
        as_str(field(&third, "outcome")),
        "created_cross_org_distinct"
    );
    assert_eq!(as_str(field(&third, "applied_org")), "org-c");
    assert!(as_bool(field(&third, "cross_org_inert")));
}

#[test]
fn same_org_owner_mismatch_is_refused_by_name() {
    let receipt = run(&args(
        vec![row("org-a", "id-1", Some("user-a"))],
        Some(row("org-a", "id-1", Some("user-b"))),
    ))
    .expect("a contradictory owner report still receipts");

    assert!(!as_bool(field(&receipt, "ok")));
    assert_eq!(as_str(field(&receipt, "status")), "refused");
    assert_eq!(as_str(field(&receipt, "outcome")), "owner_mismatch");
    assert_eq!(as_str(field(&receipt, "reason")), "owner_mismatch");
    assert_eq!(as_str(field(&receipt, "applied_org")), "org-a");
    assert_eq!(as_str(field(&receipt, "applied_id")), "id-1");

    // An absent owner on either side asserts no contradiction.
    let filled = run(&args(
        vec![row("org-a", "id-1", None)],
        Some(row("org-a", "id-1", Some("user-b"))),
    ))
    .expect("an ownerless row receipts");
    assert!(as_bool(field(&filled, "ok")));
    assert_eq!(as_str(field(&filled, "outcome")), "updated");
    assert_eq!(*field(&filled, "reason"), Value::Null);

    let error = run(&args(
        Vec::new(),
        Some(Value::Obj(vec![
            ("org".to_owned(), s("org-a")),
            ("owner".to_owned(), Value::Null),
        ])),
    ))
    .expect_err("a report without an id emits no receipt");
    assert!(error.contains("report.id is required"), "{error}");
}

#[test]
fn absent_rows_report_zero_coverage_and_no_claim() {
    for empty in [Value::Obj(Vec::new()), args(Vec::new(), None)] {
        let receipt = run(&empty).expect("an empty row set receipts honestly");
        assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
        assert!(!as_bool(field(&receipt, "ok")));
        assert_eq!(as_str(field(&receipt, "status")), "no session evidence");
        assert_eq!(*field(&receipt, "outcome"), Value::Null);
        assert_eq!(*field(&receipt, "reason"), Value::Null);
        assert_eq!(as_num(field(&receipt, "rows_checked")), 0);
        assert_eq!(*field(&receipt, "applied_org"), Value::Null);
        assert_eq!(*field(&receipt, "applied_id"), Value::Null);
        assert!(!as_bool(field(&receipt, "cross_org_inert")));
        assert!(!as_bool(field(&receipt, "checked")));
        assert!(as_bool(field(&receipt, "receipt_only")));
    }

    // An empty row set with a report is a new pair, not a missing-evidence
    // receipt: it still claims only what the report itself supplies.
    let created =
        run(&args(Vec::new(), Some(row("org-a", "id-2", None)))).expect("a first row receipts");
    assert_eq!(as_str(field(&created, "outcome")), "created");
    assert!(!as_bool(field(&created, "cross_org_inert")));
}
