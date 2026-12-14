//! Wave-6 P0-06 — three receipt tests for the CLI-side credential
//! confinement checker: a bound key conforming on every supplied lane, named
//! refusals for a bound key outside its project and a read-only key on write
//! lanes, and an honest empty receipt when no lanes are supplied.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no shared file is changed.
//! Lane ids are caller-supplied data, not claims about shipped surfaces.

#[allow(dead_code)]
#[path = "../src/credential_confinement_receipt.rs"]
mod credential_confinement_receipt;

use credential_confinement_receipt::{SCHEMA, Value, run};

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

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {value:?}"),
    }
}

fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn b(value: bool) -> Value {
    Value::Bool(value)
}

fn lane(id: &str, project_id: &str, write: bool) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), s(id)),
        ("project_id".to_owned(), s(project_id)),
        ("write".to_owned(), b(write)),
    ])
}

fn args(key_project: Option<&str>, key_scope: Option<&str>, lanes: Value) -> Value {
    Value::Obj(vec![
        (
            "key_project".to_owned(),
            key_project.map(s).unwrap_or(Value::Null),
        ),
        (
            "key_scope".to_owned(),
            key_scope.map(s).unwrap_or(Value::Null),
        ),
        ("lanes".to_owned(), lanes),
    ])
}

#[test]
fn bound_write_key_conforms_on_every_supplied_lane() {
    let lanes = Value::Arr(vec![
        lane("sync", "project-1", true),
        lane("ingest", "project-1", true),
        lane("heartbeat", "project-1", false),
        lane("access-grant", "project-1", true),
        lane("connection-receipts", "project-1", true),
    ]);
    let receipt = run(&args(Some("project-1"), Some("write"), lanes))
        .expect("a bound write key on its own project receipts");

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-credential-confinement/1");
    assert!(as_bool(field(&receipt, "ok")));
    assert_eq!(as_str(field(&receipt, "status")), "conforms");
    assert_eq!(*field(&receipt, "reason"), Value::Null);
    assert_eq!(as_num(field(&receipt, "lanes_checked")), 5);
    assert!(as_bool(field(&receipt, "checked")));
    assert!(as_bool(field(&receipt, "receipt_only")));

    let rows = as_arr(field(&receipt, "rows"));
    assert_eq!(rows.len(), 5);
    let ids: Vec<&str> = rows.iter().map(|row| as_str(field(row, "lane"))).collect();
    assert_eq!(
        ids,
        [
            "sync",
            "ingest",
            "heartbeat",
            "access-grant",
            "connection-receipts"
        ]
    );
    for row in rows {
        assert_eq!(as_str(field(row, "reason")), "allowed");
    }
}

#[test]
fn outside_project_and_read_only_writes_are_refused_by_name() {
    let outside = run(&args(
        Some("project-1"),
        Some("write"),
        Value::Arr(vec![
            lane("ingest", "project-2", true),
            lane("sync", "project-2", false),
        ]),
    ))
    .expect("an outside-project key still receipts");
    assert!(!as_bool(field(&outside, "ok")));
    assert_eq!(as_str(field(&outside, "status")), "refused");
    assert_eq!(as_str(field(&outside, "reason")), "project_not_found");
    for row in as_arr(field(&outside, "rows")) {
        assert_eq!(as_str(field(row, "reason")), "project_not_found");
    }

    let read_only = run(&args(
        Some("project-1"),
        Some("read"),
        Value::Arr(vec![
            lane("access-grant", "project-1", true),
            lane("heartbeat", "project-1", false),
        ]),
    ))
    .expect("a read-only key still receipts");
    assert!(!as_bool(field(&read_only, "ok")));
    assert_eq!(as_str(field(&read_only, "reason")), "read_only_scope");
    let rows = as_arr(field(&read_only, "rows"));
    assert_eq!(as_str(field(&rows[0], "reason")), "read_only_scope");
    assert_eq!(as_str(field(&rows[1], "reason")), "allowed");

    // Binding is reported before scope, so a bound key outside its project
    // never reveals whether it was also read-only.
    let both = run(&args(
        Some("project-1"),
        Some("read"),
        Value::Arr(vec![lane("ingest", "project-2", true)]),
    ))
    .expect("both violations still receipt");
    assert_eq!(as_str(field(&both, "reason")), "project_not_found");

    let error = run(&args(
        None,
        Some("write"),
        Value::Arr(vec![Value::Obj(vec![("write".to_owned(), b(true))])]),
    ))
    .expect_err("a lane without an id emits no receipt");
    assert!(error.contains("lanes[0].id is required"), "{error}");
}

#[test]
fn no_lanes_reports_zero_coverage_and_no_claim() {
    for empty in [
        Value::Obj(Vec::new()),
        args(Some("project-1"), Some("write"), Value::Arr(Vec::new())),
    ] {
        let receipt = run(&empty).expect("an empty lane set receipts honestly");
        assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
        assert!(!as_bool(field(&receipt, "ok")));
        assert_eq!(as_str(field(&receipt, "status")), "no lanes");
        assert_eq!(*field(&receipt, "reason"), Value::Null);
        assert_eq!(as_num(field(&receipt, "lanes_checked")), 0);
        assert!(as_arr(field(&receipt, "rows")).is_empty());
        assert!(!as_bool(field(&receipt, "checked")));
        assert!(as_bool(field(&receipt, "receipt_only")));
    }
}
