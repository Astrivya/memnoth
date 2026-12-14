//! Wave-6 P0-05 — three receipt tests for the CLI-side device-approval
//! checker: conforming cookie-shaped evidence with the lesser poll scope,
//! named refusals for each disallowed approver shape, and an honest empty
//! receipt when no approver evidence is supplied.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no shared file is changed.
//! Every test reads receipt fields directly and asserts only what the
//! supplied evidence supports.

#[allow(dead_code)]
#[path = "../src/device_approval_receipt.rs"]
mod device_approval_receipt;

use device_approval_receipt::{SCHEMA, Value, run};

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

fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn b(value: bool) -> Value {
    Value::Bool(value)
}

fn approver(guest: bool, key_project: Option<&str>, key_scope: Option<&str>, mcp: bool) -> Value {
    Value::Obj(vec![
        ("guest".to_owned(), b(guest)),
        (
            "key_project".to_owned(),
            key_project.map(s).unwrap_or(Value::Null),
        ),
        (
            "key_scope".to_owned(),
            key_scope.map(s).unwrap_or(Value::Null),
        ),
        ("mcp_scope".to_owned(), b(mcp)),
    ])
}

fn args(a: Value, requested: &str, held: &str) -> Value {
    Value::Obj(vec![
        ("approver".to_owned(), a),
        ("requested_scope".to_owned(), s(requested)),
        ("approver_scope".to_owned(), s(held)),
        ("expires_at".to_owned(), s("2026-12-15T00:00:00Z")),
    ])
}

fn refusal(receipt: &Value) -> Option<&str> {
    match field(receipt, "refusal") {
        Value::Null => None,
        Value::Str(text) => Some(text),
        other => panic!("expected a refusal string or null, got {other:?}"),
    }
}

#[test]
fn cookie_approver_conforms_and_poll_mints_the_lesser_scope() {
    let receipt = run(&args(approver(false, None, None, false), "write", "write"))
        .expect("a well-formed cookie approver receipts");

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-device-approval-receipt/1");
    assert!(as_bool(field(&receipt, "ok")));
    assert_eq!(as_str(field(&receipt, "status")), "evidence_conforms");
    assert_eq!(as_str(field(&receipt, "eligibility")), "eligible");
    assert_eq!(refusal(&receipt), None);
    assert_eq!(as_str(field(&receipt, "minted_scope")), "write");
    assert_eq!(
        as_str(field(&receipt, "expires_at")),
        "2026-12-15T00:00:00Z"
    );
    assert!(as_bool(field(&receipt, "checked")));
    assert!(as_bool(field(&receipt, "receipt_only")));

    // A write-capable approver on a read-only request still mints read: the
    // cap is the lesser of the two scopes, never the wider one.
    let read = run(&args(approver(false, None, None, false), "read", "write"))
        .expect("a read-only request receipts");
    assert!(as_bool(field(&read, "ok")));
    assert_eq!(as_str(field(&read, "minted_scope")), "read");
}

#[test]
fn disallowed_approvers_are_refused_by_name_in_enforcement_order() {
    let cases = [
        (approver(true, None, None, false), "guest_role"),
        (
            approver(false, Some("project-1"), None, false),
            "project_bound",
        ),
        (
            approver(false, None, Some("read"), false),
            "read_only_scope",
        ),
        (approver(false, None, None, true), "mcp_token"),
        (approver(false, None, Some("write"), false), "api_key"),
    ];
    for (candidate, expected) in cases {
        let receipt = run(&args(candidate, "write", "write"))
            .expect("a disallowed approver still returns a receipt");
        assert!(!as_bool(field(&receipt, "ok")), "{expected}");
        assert_eq!(as_str(field(&receipt, "status")), "refused", "{expected}");
        assert_eq!(
            as_str(field(&receipt, "eligibility")),
            "refused",
            "{expected}"
        );
        assert_eq!(refusal(&receipt), Some(expected));
        assert_eq!(*field(&receipt, "minted_scope"), Value::Null, "{expected}");
        assert_eq!(*field(&receipt, "expires_at"), Value::Null, "{expected}");
    }

    // When several violations are present, the first in enforcement order is
    // the named refusal; a later violation cannot relabel it.
    let combined = run(&args(
        approver(true, Some("project-1"), Some("read"), true),
        "write",
        "write",
    ))
    .expect("combined refusal receipts");
    assert_eq!(refusal(&combined), Some("guest_role"));

    let error = run(&args(
        approver(false, None, Some("admin"), false),
        "write",
        "write",
    ))
    .expect_err("an unknown scope emits no receipt");
    assert!(error.contains("unknown scope 'admin'"), "{error}");
}

#[test]
fn absent_approver_reports_no_decision_and_no_mint() {
    let receipt = run(&Value::Obj(Vec::new())).expect("an empty object receipts honestly");
    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert!(!as_bool(field(&receipt, "ok")));
    assert_eq!(as_str(field(&receipt, "status")), "no approver evidence");
    assert_eq!(as_str(field(&receipt, "eligibility")), "not_evaluated");
    assert_eq!(refusal(&receipt), None);
    assert_eq!(*field(&receipt, "minted_scope"), Value::Null);
    assert_eq!(*field(&receipt, "expires_at"), Value::Null);
    assert!(!as_bool(field(&receipt, "checked")));
    assert!(as_bool(field(&receipt, "receipt_only")));

    let null_approver = run(&Value::Obj(vec![("approver".to_owned(), Value::Null)]))
        .expect("a null approver receipts honestly");
    assert_eq!(null_approver, receipt);
}
