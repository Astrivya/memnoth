//! Wave-6 F161 — receipt tests for the release verification kernel.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified by this suite.

#[allow(dead_code)]
#[path = "../src/release_signature.rs"]
mod release_signature;

use release_signature::{Value, run};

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

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(n) => *n,
        other => panic!("expected number, got {other:?}"),
    }
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        other => panic!("expected boolean, got {other:?}"),
    }
}

fn artifact(name: &str, digest: &str, signature_valid: bool, digest_matches: bool) -> Value {
    Value::Obj(vec![
        ("name".to_owned(), Value::Str(name.to_owned())),
        ("digest".to_owned(), Value::Str(digest.to_owned())),
        ("signature_valid".to_owned(), Value::Bool(signature_valid)),
        ("digest_matches".to_owned(), Value::Bool(digest_matches)),
    ])
}

fn input(artifacts: Vec<Value>, previous: &[&str], rollback: &str) -> Value {
    Value::Obj(vec![
        ("artifacts".to_owned(), Value::Arr(artifacts)),
        (
            "previous_versions".to_owned(),
            Value::Arr(
                previous
                    .iter()
                    .map(|v| Value::Str((*v).to_owned()))
                    .collect(),
            ),
        ),
        ("rollback_to".to_owned(), Value::Str(rollback.to_owned())),
    ])
}

#[test]
fn signed_artifact_verifies_and_present_rollback_is_reachable() {
    let result = run(&input(
        vec![artifact("cli-linux", "abcd", true, true)],
        &["1.0.0", "0.9.0"],
        "1.0.0",
    ))
    .expect("a complete attestation must produce a receipt");

    assert_eq!(as_str(field(&result, "schema")), "mn-release-signature/1");
    assert_eq!(as_str(field(&result, "status")), "checked");
    assert_eq!(as_arr(field(&result, "verified")).len(), 1);
    assert!(as_arr(field(&result, "refused")).is_empty());
    assert_eq!(
        as_str(field(field(&result, "rollback"), "verdict")),
        "reachable"
    );
    assert_eq!(as_num(field(field(&result, "counts"), "verified")), 1);
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
    assert!(as_bool(field(field(&result, "invariant"), "fail_closed")));
}

#[test]
fn unsigned_or_mismatched_artifacts_and_absent_rollback_are_refused() {
    let result = run(&input(
        vec![
            artifact("cli-linux", "abcd", false, true),
            artifact("cli-macos", "beef", true, false),
        ],
        &["1.0.0"],
        "2.0.0",
    ))
    .expect("refusals are recorded, not fatal");

    let refused = as_arr(field(&result, "refused"));
    assert_eq!(refused.len(), 2);
    let reasons: Vec<(&str, &str)> = refused
        .iter()
        .map(|r| (as_str(field(r, "name")), as_str(field(r, "reason"))))
        .collect();
    assert!(reasons.contains(&("cli-linux", "unsigned")));
    assert!(reasons.contains(&("cli-macos", "digest_mismatch")));
    assert!(as_arr(field(&result, "verified")).is_empty());
    assert_eq!(
        as_str(field(field(&result, "rollback"), "verdict")),
        "refused"
    );
    assert_eq!(
        as_str(field(field(&result, "rollback"), "reason")),
        "rollback_target_unavailable"
    );
    assert!(as_bool(field(field(&result, "invariant"), "fail_closed")));
    // Duplicate artifact names are a hard refusal rather than a silent merge.
    assert!(
        run(&input(
            vec![
                artifact("dup", "aa", true, true),
                artifact("dup", "bb", true, true),
            ],
            &[],
            "",
        ))
        .is_err()
    );
}

#[test]
fn no_artifacts_and_no_rollback_produce_an_empty_receipt() {
    let result = run(&input(Vec::new(), &[], ""))
        .expect("an empty gate is well-formed and must produce a receipt");

    assert_eq!(as_str(field(&result, "status")), "empty");
    assert!(as_arr(field(&result, "verified")).is_empty());
    assert!(as_arr(field(&result, "refused")).is_empty());
    assert_eq!(as_str(field(field(&result, "rollback"), "verdict")), "none");
    assert_eq!(as_num(field(field(&result, "counts"), "total")), 0);
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
}
