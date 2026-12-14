//! Wave-6 P0-16 — three receipt tests for the CLI-side erasure-plan checker:
//! a conforming plan, named refusals for dishonest or missing boundary and
//! lane evidence, and an honest empty receipt when no plan is supplied.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no shared file is changed.
//! Hashes, lane counts and boundary text are caller-supplied data; nothing is
//! erased, anonymised or retained here. This is a CLI-side receipt checker over
//! caller-supplied evidence, not the cloud enforcement path; it proves no gate
//! passed.

#[allow(dead_code)]
#[path = "../src/erasure_receipt.rs"]
mod erasure_receipt;

use erasure_receipt::{SCHEMA, Value, run};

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

fn n(value: u64) -> Value {
    Value::Num(value)
}

fn lane(name: &str, action: &str, records: u64, measured: bool, claims_purged: bool) -> Value {
    Value::Obj(vec![
        ("lane".to_owned(), s(name)),
        ("action".to_owned(), s(action)),
        ("records_estimate".to_owned(), n(records)),
        ("measured".to_owned(), b(measured)),
        ("label_claims_purged".to_owned(), b(claims_purged)),
    ])
}

#[allow(clippy::too_many_arguments)]
fn plan(
    hash: &str,
    cert: &str,
    boundary: &str,
    raw: bool,
    reason_text: bool,
    tombstone: bool,
    lanes: Vec<Value>,
) -> Value {
    Value::Obj(vec![
        ("subject_hash".to_owned(), s(hash)),
        ("certificate_digest".to_owned(), s(cert)),
        ("backup_boundary".to_owned(), s(boundary)),
        ("has_raw_identifier".to_owned(), b(raw)),
        ("has_reason_text".to_owned(), b(reason_text)),
        ("tombstone_present".to_owned(), b(tombstone)),
        ("lanes".to_owned(), Value::Arr(lanes)),
    ])
}

fn args(plan: Option<Value>) -> Value {
    Value::Obj(vec![("plan".to_owned(), plan.unwrap_or(Value::Null))])
}

fn boundary() -> &'static str {
    "backups are not purged now; copies expire by retention"
}

fn conforming_lanes() -> Vec<Value> {
    vec![
        lane("sessions", "purge_now", 3, true, false),
        lane("audit_log", "anonymise", 2, true, false),
        lane(
            "usage_events",
            "retain_under_legal_obligation",
            1,
            true,
            false,
        ),
        lane("backups", "expire_by_retention", 0, true, false),
    ]
}

#[test]
fn honest_plan_conforms() {
    let receipt = run(&args(Some(plan(
        "subject-hash",
        "cert-digest",
        boundary(),
        false,
        false,
        true,
        conforming_lanes(),
    ))))
    .expect("a conforming plan receipts");

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-erasure-receipt/1");
    assert!(as_bool(field(&receipt, "ok")));
    assert_eq!(as_str(field(&receipt, "status")), "conforms");
    assert_eq!(as_str(field(&receipt, "outcome")), "plan_conforms");
    assert_eq!(*field(&receipt, "reason"), Value::Null);
    assert_eq!(as_str(field(&receipt, "subject_hash")), "subject-hash");
    assert_eq!(as_num(field(&receipt, "lanes_checked")), 4);
    assert_eq!(as_num(field(&receipt, "purge_now_records")), 3);
    assert!(as_bool(field(&receipt, "backups_expire_only")));
    assert!(as_bool(field(&receipt, "checked")));
    assert!(as_bool(field(&receipt, "receipt_only")));
}

#[test]
fn dishonest_plan_is_refused_by_name() {
    let cases: Vec<(Value, &str)> = vec![
        (
            plan("h", "d", boundary(), true, false, true, conforming_lanes()),
            "raw_identifier_in_plan",
        ),
        (
            plan("h", "d", boundary(), false, true, true, conforming_lanes()),
            "reason_in_plan",
        ),
        (
            plan("", "d", boundary(), false, false, true, conforming_lanes()),
            "missing_subject_hash",
        ),
        (
            plan("h", "d", "", false, false, true, conforming_lanes()),
            "missing_backup_boundary",
        ),
        (
            plan("h", "", boundary(), false, false, true, conforming_lanes()),
            "missing_certificate_digest",
        ),
        (
            plan(
                "h",
                "d",
                boundary(),
                false,
                false,
                false,
                conforming_lanes(),
            ),
            "missing_tombstone",
        ),
        (
            plan("h", "d", boundary(), false, false, true, Vec::new()),
            "no_lanes",
        ),
        (
            plan(
                "h",
                "d",
                boundary(),
                false,
                false,
                true,
                vec![
                    lane("sessions", "purge_now", 0, false, false),
                    lane("backups", "expire_by_retention", 0, true, false),
                ],
            ),
            "unmeasured_lane_zero_claim",
        ),
        (
            plan(
                "h",
                "d",
                boundary(),
                false,
                false,
                true,
                vec![
                    lane("audit_log", "anonymise", 2, true, true),
                    lane("backups", "expire_by_retention", 0, true, false),
                ],
            ),
            "false_purge_claim",
        ),
        (
            plan(
                "h",
                "d",
                boundary(),
                false,
                false,
                true,
                vec![lane("backups", "purge_now", 2, true, false)],
            ),
            "backup_purge_claim",
        ),
        (
            plan(
                "h",
                "d",
                boundary(),
                false,
                false,
                true,
                vec![lane("sessions", "purge_now", 2, true, false)],
            ),
            "missing_backups_lane",
        ),
        (
            plan(
                "h",
                "d",
                boundary(),
                false,
                false,
                true,
                vec![
                    lane("backups", "expire_by_retention", 0, true, false),
                    lane("sessions", "purge_now", 2, true, false),
                ],
            ),
            "backup_not_last",
        ),
    ];

    for (value, expected) in cases {
        let receipt = run(&args(Some(value))).expect("a dishonest plan still receipts");
        assert!(!as_bool(field(&receipt, "ok")), "{expected}");
        assert_eq!(as_str(field(&receipt, "status")), "refused");
        assert_eq!(as_str(field(&receipt, "reason")), expected);
    }

    let error = run(&args(Some(plan(
        "h",
        "d",
        boundary(),
        false,
        false,
        true,
        vec![
            lane("sessions", "delete_everything", 1, true, false),
            lane("backups", "expire_by_retention", 0, true, false),
        ],
    ))))
    .expect_err("an unknown lane action emits no receipt");
    assert!(
        error.contains("unknown action 'delete_everything'"),
        "{error}"
    );
}

#[test]
fn absent_plan_reports_no_evidence() {
    for empty in [Value::Obj(Vec::new()), args(None)] {
        let receipt = run(&empty).expect("an absent plan receipts honestly");
        assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
        assert!(!as_bool(field(&receipt, "ok")));
        assert_eq!(as_str(field(&receipt, "status")), "no plan evidence");
        assert_eq!(*field(&receipt, "outcome"), Value::Null);
        assert_eq!(*field(&receipt, "reason"), Value::Null);
        assert_eq!(as_num(field(&receipt, "lanes_checked")), 0);
        assert_eq!(as_num(field(&receipt, "purge_now_records")), 0);
        assert!(!as_bool(field(&receipt, "backups_expire_only")));
        assert!(!as_bool(field(&receipt, "checked")));
        assert!(as_bool(field(&receipt, "receipt_only")));
    }
}
