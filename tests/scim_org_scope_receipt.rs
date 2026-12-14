//! Wave-6 P0-07 — three receipt tests for the CLI-side provisioning-token
//! scope checker: an org-bound token conforming on every named operation,
//! named refusals for a cross-org target and bad token or org evidence, and an
//! honest empty receipt when no token rows are supplied.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no shared file is changed.
//! Digests and organisation ids are caller-supplied data; no real token is
//! hashed, stored or accepted here.

#[allow(dead_code)]
#[path = "../src/scim_org_scope_receipt.rs"]
mod scim_org_scope_receipt;

use scim_org_scope_receipt::{SCHEMA, Value, run};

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

fn b(value: bool) -> Value {
    Value::Bool(value)
}

fn row(org: &str, digest: &str, revoked: bool) -> Value {
    Value::Obj(vec![
        ("org".to_owned(), s(org)),
        ("digest".to_owned(), s(digest)),
        ("revoked".to_owned(), b(revoked)),
    ])
}

fn args(
    presented: &str,
    rows: Vec<Value>,
    deployment_digest: Option<&str>,
    deployment_org: Option<&str>,
    org_ids: &[&str],
    operation: &str,
    target: &str,
) -> Value {
    Value::Obj(vec![
        ("presented_digest".to_owned(), s(presented)),
        ("token_rows".to_owned(), Value::Arr(rows)),
        (
            "deployment_digest".to_owned(),
            deployment_digest.map(s).unwrap_or(Value::Null),
        ),
        (
            "deployment_org".to_owned(),
            deployment_org.map(s).unwrap_or(Value::Null),
        ),
        (
            "org_ids".to_owned(),
            Value::Arr(org_ids.iter().map(|id| s(id)).collect()),
        ),
        ("operation".to_owned(), s(operation)),
        ("target_org".to_owned(), s(target)),
    ])
}

fn receipt_of(receipt: &Value) -> &str {
    as_str(field(receipt, "reason"))
}

#[test]
fn org_bound_token_conforms_on_every_named_operation() {
    for operation in ["list", "get", "deactivate"] {
        let receipt = run(&args(
            "digest-a",
            vec![row("org-a", "digest-a", false)],
            None,
            None,
            &["org-a", "org-b"],
            operation,
            "org-a",
        ))
        .expect("an org-bound token targeting its own org receipts");

        assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
        assert_eq!(SCHEMA, "mn-scim-org-scope/1");
        assert!(as_bool(field(&receipt, "ok")), "{operation}");
        assert_eq!(as_str(field(&receipt, "status")), "conforms");
        assert_eq!(receipt_of(&receipt), "allowed");
        assert_eq!(as_num(field(&receipt, "rows_checked")), 1);
        assert_eq!(as_str(field(&receipt, "operation")), operation);
        assert_eq!(as_str(field(&receipt, "token_org")), "org-a");
        assert_eq!(as_str(field(&receipt, "resolved_org")), "org-a");
        assert_eq!(as_str(field(&receipt, "target_org")), "org-a");
        assert!(as_bool(field(&receipt, "checked")));
        assert!(as_bool(field(&receipt, "receipt_only")));
    }

    // A deployment token resolves through its named org, not by guessing.
    let deployment = run(&args(
        "env-digest",
        vec![row("org-a", "digest-a", false)],
        Some("env-digest"),
        Some("org-a"),
        &["org-a", "org-b"],
        "list",
        "org-a",
    ))
    .expect("a deployment token receipts");
    assert!(as_bool(field(&deployment, "ok")));
    assert_eq!(receipt_of(&deployment), "allowed");
    assert_eq!(*field(&deployment, "token_org"), Value::Null);
    assert_eq!(as_str(field(&deployment, "resolved_org")), "org-a");
}

#[test]
fn cross_org_targets_and_bad_evidence_are_refused_by_name() {
    for operation in ["list", "get", "deactivate"] {
        let receipt = run(&args(
            "digest-a",
            vec![row("org-a", "digest-a", false)],
            None,
            None,
            &["org-a", "org-b"],
            operation,
            "org-b",
        ))
        .expect("a cross-org target still receipts");
        assert!(!as_bool(field(&receipt, "ok")), "{operation}");
        assert_eq!(as_str(field(&receipt, "status")), "refused", "{operation}");
        assert_eq!(receipt_of(&receipt), "org_mismatch", "{operation}");
        assert_eq!(as_str(field(&receipt, "token_org")), "org-a");
        assert_eq!(as_str(field(&receipt, "resolved_org")), "org-a");
        assert_eq!(as_str(field(&receipt, "target_org")), "org-b");
    }

    let invalid = run(&args(
        "digest-x",
        vec![row("org-a", "digest-a", false)],
        None,
        None,
        &["org-a"],
        "list",
        "org-a",
    ))
    .expect("an unmatched digest still receipts");
    assert_eq!(receipt_of(&invalid), "invalid_token");

    let revoked = run(&args(
        "digest-a",
        vec![row("org-a", "digest-a", true)],
        None,
        None,
        &["org-a"],
        "get",
        "org-a",
    ))
    .expect("a revoked row still receipts");
    assert_eq!(receipt_of(&revoked), "revoked_token");

    let ambiguous = run(&args(
        "digest-a",
        vec![
            row("org-a", "digest-a", false),
            row("org-b", "digest-a", false),
        ],
        None,
        None,
        &["org-a", "org-b"],
        "list",
        "org-a",
    ))
    .expect("an ambiguous digest still receipts");
    assert_eq!(receipt_of(&ambiguous), "token_ambiguous");

    let no_org = run(&args(
        "env-digest",
        vec![row("org-a", "digest-a", false)],
        Some("env-digest"),
        None,
        &[],
        "list",
        "org-a",
    ))
    .expect("no org still receipts");
    assert_eq!(receipt_of(&no_org), "no_org");

    let many_orgs = run(&args(
        "env-digest",
        vec![row("org-a", "digest-a", false)],
        Some("env-digest"),
        None,
        &["org-a", "org-b"],
        "list",
        "org-a",
    ))
    .expect("many orgs still receipts");
    assert_eq!(receipt_of(&many_orgs), "org_ambiguous");

    let error = run(&args(
        "digest-a",
        vec![row("org-a", "digest-a", false)],
        None,
        None,
        &["org-a"],
        "rename",
        "org-a",
    ))
    .expect_err("an unknown operation emits no receipt");
    assert!(error.contains("unknown operation 'rename'"), "{error}");
}

#[test]
fn absent_token_rows_report_no_credential_evidence() {
    for empty in [
        Value::Obj(Vec::new()),
        args(
            "digest-a",
            Vec::new(),
            None,
            None,
            &["org-a"],
            "list",
            "org-a",
        ),
    ] {
        let receipt = run(&empty).expect("an empty token set receipts honestly");
        assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
        assert!(!as_bool(field(&receipt, "ok")));
        assert_eq!(as_str(field(&receipt, "status")), "no token evidence");
        assert_eq!(*field(&receipt, "reason"), Value::Null);
        assert_eq!(as_num(field(&receipt, "rows_checked")), 0);
        assert_eq!(*field(&receipt, "operation"), Value::Null);
        assert_eq!(*field(&receipt, "token_org"), Value::Null);
        assert_eq!(*field(&receipt, "resolved_org"), Value::Null);
        assert_eq!(*field(&receipt, "target_org"), Value::Null);
        assert!(!as_bool(field(&receipt, "checked")));
        assert!(as_bool(field(&receipt, "receipt_only")));
    }
}
