//! Wave-6 P0-11 — three receipt tests for the CLI-side single-writer checker:
//! a conforming dual-write matrix, named refusals for a broken half of the
//! writer, and an honest empty receipt when no mutations are supplied.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no shared file is changed.
//! Lanes, actors, row counts and sink state are caller-supplied data; nothing
//! is written or attributed here. This is a CLI-side receipt checker over
//! caller-supplied evidence, not the cloud enforcement path; it proves no gate
//! passed.

#[allow(dead_code)]
#[path = "../src/audit_dual_write_receipt.rs"]
mod audit_dual_write_receipt;

use audit_dual_write_receipt::{SCHEMA, Value, run};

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

fn as_array(value: &Value) -> &[Value] {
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

fn n(value: u64) -> Value {
    Value::Num(value)
}

#[allow(clippy::too_many_arguments)]
fn mutation(
    lane: &str,
    db: bool,
    tx: bool,
    export: bool,
    actor: bool,
    rows: u64,
    sink: bool,
    drops: bool,
    hand_rolled: bool,
    secret: bool,
) -> Value {
    Value::Obj(vec![
        ("lane".to_owned(), s(lane)),
        ("db_row_written".to_owned(), b(db)),
        ("in_tx".to_owned(), b(tx)),
        ("export_queued".to_owned(), b(export)),
        ("actor_is_caller".to_owned(), b(actor)),
        ("rows_affected".to_owned(), n(rows)),
        ("sink_enabled".to_owned(), b(sink)),
        ("drops_counted".to_owned(), b(drops)),
        ("hand_rolled".to_owned(), b(hand_rolled)),
        ("metadata_has_secret".to_owned(), b(secret)),
    ])
}

fn args(mutations: Vec<Value>) -> Value {
    Value::Obj(vec![("mutations".to_owned(), Value::Arr(mutations))])
}

fn conforms(row: &str) -> Value {
    mutation(row, true, true, true, true, 1, true, false, false, false)
}

#[test]
fn dual_write_matrix_conforms() {
    let receipt = run(&args(vec![
        conforms("team"),
        // No destination configured: export dropped but counted, DB row intact.
        mutation(
            "access", true, true, false, true, 2, false, true, false, false,
        ),
    ]))
    .expect("a conforming mutation matrix receipts");

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-audit-dual-write/1");
    assert!(as_bool(field(&receipt, "ok")));
    assert_eq!(as_str(field(&receipt, "status")), "conforms");
    assert_eq!(as_num(field(&receipt, "lanes_checked")), 2);
    assert_eq!(*field(&receipt, "first_reason"), Value::Null);
    assert!(as_array(field(&receipt, "refusals")).is_empty());

    let outcomes = as_array(field(&receipt, "outcomes"));
    assert_eq!(outcomes.len(), 2);
    assert_eq!(as_str(field(&outcomes[0], "lane")), "team");
    assert_eq!(as_str(field(&outcomes[0], "outcome")), "dual_written");
    assert_eq!(
        as_str(field(&outcomes[1], "outcome")),
        "db_only_counted_drop"
    );
    assert!(as_bool(field(&receipt, "checked")));
    assert!(as_bool(field(&receipt, "receipt_only")));
}

#[test]
fn broken_writer_halves_are_refused_by_name() {
    let cases: Vec<(Value, &str)> = vec![
        (
            mutation(
                "team", false, true, true, true, 1, true, false, false, false,
            ),
            "missing_db_row",
        ),
        (
            mutation(
                "team", true, false, true, true, 1, true, false, false, false,
            ),
            "not_in_transaction",
        ),
        (
            mutation(
                "team", true, true, true, false, 1, true, false, false, false,
            ),
            "actor_not_caller",
        ),
        (
            mutation("team", true, true, true, true, 0, true, false, false, false),
            "no_actual_change",
        ),
        (
            mutation("team", true, true, true, true, 1, true, false, true, false),
            "hand_rolled_path",
        ),
        (
            mutation("team", true, true, true, true, 1, true, false, false, true),
            "secret_in_metadata",
        ),
        (
            mutation(
                "team", true, true, false, true, 1, true, false, false, false,
            ),
            "missing_export",
        ),
        (
            mutation(
                "team", true, true, false, true, 1, false, false, false, false,
            ),
            "silent_drop",
        ),
    ];

    for (row, expected) in cases {
        let receipt = run(&args(vec![row])).expect("a broken half still receipts");
        assert!(!as_bool(field(&receipt, "ok")), "{expected}");
        assert_eq!(as_str(field(&receipt, "status")), "refused");
        assert_eq!(as_str(field(&receipt, "first_reason")), expected);
        let refusals = as_array(field(&receipt, "refusals"));
        assert_eq!(refusals.len(), 1);
        assert_eq!(as_str(field(&refusals[0], "reason")), expected);
    }

    let error = run(&Value::Obj(vec![(
        "mutations".to_owned(),
        Value::Arr(vec![Value::Obj(vec![("lane".to_owned(), s("team"))])]),
    )]))
    .expect_err("a row without flags emits no receipt");
    assert!(
        error.contains("mutations[0].db_row_written is required"),
        "{error}"
    );
}

#[test]
fn absent_mutations_report_no_evidence() {
    for empty in [Value::Obj(Vec::new()), args(Vec::new())] {
        let receipt = run(&empty).expect("absent mutations receipt honestly");
        assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
        assert!(!as_bool(field(&receipt, "ok")));
        assert_eq!(as_str(field(&receipt, "status")), "no mutation evidence");
        assert_eq!(as_num(field(&receipt, "lanes_checked")), 0);
        assert_eq!(*field(&receipt, "first_reason"), Value::Null);
        assert!(as_array(field(&receipt, "refusals")).is_empty());
        assert!(!as_bool(field(&receipt, "checked")));
        assert!(as_bool(field(&receipt, "receipt_only")));
    }
}
