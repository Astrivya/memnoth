//! F70 — receipt tests for air-gapped team vaults.
//!
//! Zero outbound attempts is the whole claim, so these tests read the
//! receipt row by row: local-only attempts audit clean and complete
//! the pilot, an outbound destination is flagged with that destination
//! named verbatim, and an empty attempt list is reported as unproved
//! rather than clean. The module is included by path so these tests
//! compile with a plain `rustc --test` as well as under `cargo test`;
//! no existing crate file is modified.

#[allow(dead_code)]
#[path = "../src/airgapped_vault.rs"]
mod airgapped_vault;

use airgapped_vault::{Attempt, Value};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{key}'")),
        _ => panic!("expected an object, got {value:?}"),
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
        Value::Num(n) => *n,
        _ => panic!("expected a number, got {value:?}"),
    }
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(s) => s,
        _ => panic!("expected a string, got {value:?}"),
    }
}

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {value:?}"),
    }
}

fn call(attempts: &[Attempt]) -> Value {
    let entries = attempts
        .iter()
        .map(|attempt| {
            Value::Obj(vec![
                ("dest".to_owned(), Value::Str(attempt.dest.clone())),
                ("kind".to_owned(), Value::Str(attempt.kind.clone())),
            ])
        })
        .collect();
    Value::Obj(vec![("attempts".to_owned(), Value::Arr(entries))])
}

fn dests(attempts: &[Attempt]) -> Vec<String> {
    attempts
        .iter()
        .map(|attempt| attempt.dest.clone())
        .collect()
}

/// Local-only attempts: a vault file, a loopback port and a relative
/// data path. Nothing left the machine, so the audit is clean and the
/// destination-only pilot gate agrees.
#[test]
fn local_only_attempts_are_clean() {
    let attempts = [
        Attempt::new("/srv/team/vault.sqlite", "file"),
        Attempt::new("127.0.0.1:8788", "local"),
        Attempt::new("data/team-context.db", "local"),
    ];

    let report = airgapped_vault::audit(&attempts);

    assert!(as_bool(field(&report, "evidence")));
    assert!(as_bool(field(&report, "clean")));
    assert!(as_bool(field(&report, "complete")));
    assert_eq!(as_num(field(&report, "attempts")), 3);
    assert_eq!(as_num(field(&report, "outbound_count")), 0);
    assert!(as_arr(field(&report, "violations")).is_empty());
    let rows = as_arr(field(&report, "rows"));
    assert_eq!(rows.len(), 3);
    for row in rows {
        assert!(!as_bool(field(row, "outbound")));
        assert!(matches!(field(row, "reason"), Value::Null));
    }
    assert!(
        airgapped_vault::complete(&dests(&attempts)),
        "a pilot whose every destination stayed local must complete"
    );

    let via_run =
        airgapped_vault::run(&call(&attempts)).expect("local attempts must produce a receipt");
    assert!(as_bool(field(&via_run, "clean")));
    assert!(as_bool(field(&via_run, "complete")));
    assert_eq!(as_num(field(&via_run, "outbound_count")), 0);
}

/// One outbound destination among local ones: the receipt is not
/// clean, and the violation names that exact destination.
#[test]
fn outbound_dest_is_flagged_by_name() {
    let attempts = [
        Attempt::new("/srv/team/vault.sqlite", "file"),
        Attempt::new("https://sync.example.net/team-vault", "https"),
    ];

    let report = airgapped_vault::audit(&attempts);

    assert!(!as_bool(field(&report, "clean")));
    assert!(!as_bool(field(&report, "complete")));
    assert_eq!(as_num(field(&report, "outbound_count")), 1);
    let violations = as_arr(field(&report, "violations"));
    assert_eq!(violations.len(), 1);
    assert_eq!(
        as_str(field(&violations[0], "dest")),
        "https://sync.example.net/team-vault",
        "the violation must name the outbound destination verbatim"
    );
    assert!(
        report
            .to_json_string()
            .contains("https://sync.example.net/team-vault"),
        "the rendered receipt must carry the flagged destination"
    );
    assert!(
        !airgapped_vault::complete(&dests(&attempts)),
        "a pilot with one outbound destination must not complete"
    );

    let via_run = airgapped_vault::run(&call(&attempts)).expect("an outbound attempt still audits");
    let run_violations = as_arr(field(&via_run, "violations"));
    assert_eq!(run_violations.len(), 1);
    assert_eq!(
        as_str(field(&run_violations[0], "dest")),
        "https://sync.example.net/team-vault"
    );
}

/// No attempts observed: the absence of violations is not evidence of
/// an air gap, so the receipt says unproved and every gate stays shut.
#[test]
fn empty_attempts_are_honest() {
    let report = airgapped_vault::audit(&[]);

    assert_eq!(as_num(field(&report, "attempts")), 0);
    assert_eq!(as_num(field(&report, "outbound_count")), 0);
    assert!(as_arr(field(&report, "violations")).is_empty());
    assert!(
        !as_bool(field(&report, "evidence")),
        "zero attempts observed no evidence"
    );
    assert!(
        !as_bool(field(&report, "clean")),
        "an unobserved vault must not read as clean"
    );
    assert!(!as_bool(field(&report, "complete")));
    assert!(
        as_str(field(&report, "note")).contains("unproved"),
        "the receipt must say the air gap is unproved"
    );
    assert!(
        !airgapped_vault::complete(&[]),
        "an empty pilot has observed nothing and fails closed"
    );

    let via_run = airgapped_vault::run(&call(&[])).expect("an empty list audits honestly");
    assert!(!as_bool(field(&via_run, "evidence")));
    assert!(!as_bool(field(&via_run, "clean")));
    assert!(!as_bool(field(&via_run, "complete")));
}
