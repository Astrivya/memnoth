//! Wave-6 F154 — receipt tests for the transcript visibility narrowing core.
//!
//! Compiled with plain `rustc --test` as well as under `cargo test`: the module
//! is pulled in by path, so no change to `src/lib.rs` is needed to run these.
//! Each test inspects the receipt returned by `run` and by the direct `check`
//! entry, because the receipt is the contract a caller actually sees.

#[allow(dead_code)]
#[path = "../src/transcript_visibility.rs"]
mod transcript_visibility;

use std::collections::BTreeMap;

use transcript_visibility::{AUDIT_ACTION, Error, SCHEMA, Transcript, Value, check, run};

fn transcripts(entries: &[(&str, &[&str])]) -> Vec<Transcript> {
    entries
        .iter()
        .map(|(id, viewers)| {
            Transcript::new(
                *id,
                viewers.iter().map(|viewer| (*viewer).to_string()).collect(),
            )
        })
        .collect()
}

fn args(viewer: &str, entries: &[(&str, &[&str])]) -> Value {
    Value::Obj(BTreeMap::from([
        ("viewer".to_string(), Value::Str(viewer.to_string())),
        (
            "transcripts".to_string(),
            Value::Arr(
                entries
                    .iter()
                    .map(|(id, viewers)| {
                        Value::Obj(BTreeMap::from([
                            ("id".to_string(), Value::Str((*id).to_string())),
                            (
                                "allowed_viewers".to_string(),
                                Value::Arr(
                                    viewers
                                        .iter()
                                        .map(|viewer| Value::Str((*viewer).to_string()))
                                        .collect(),
                                ),
                            ),
                        ]))
                    })
                    .collect(),
            ),
        ),
    ]))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing `{key}`"))
}

/// Narrowing passes: only explicitly granted transcripts are visible, and
/// every requested transcript leaves an allow or deny audit row.
#[test]
fn narrowing_passes_and_audits_every_decision() {
    let entries: [(&str, &[&str]); 3] =
        [("t1", &["alice"]), ("t2", &["bob"]), ("t3", &[" alice "])];
    let direct = check("alice", &transcripts(&entries));
    let receipt = run(&args("alice", &entries)).expect("valid grants produce a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "viewer"), &Value::Str("alice".to_string()));
    assert_eq!(field(&receipt, "requested_count"), &Value::Num(3));
    assert_eq!(field(&receipt, "visible_count"), &Value::Num(2));
    assert_eq!(field(&receipt, "denied_count"), &Value::Num(1));
    assert_eq!(
        field(&receipt, "visible_ids"),
        &Value::Arr(vec![
            Value::Str("t1".to_string()),
            Value::Str("t3".to_string()),
        ])
    );
    assert_eq!(
        field(&receipt, "denied_ids"),
        &Value::Arr(vec![Value::Str("t2".to_string())])
    );
    assert_eq!(field(&receipt, "passed"), &Value::Bool(true));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(true));
    assert_eq!(field(&receipt, "status"), &Value::Str("pass".to_string()));

    let audit = field(&receipt, "audit_read");
    assert_eq!(audit.get("recorded"), Some(&Value::Bool(true)));
    assert_eq!(
        audit.get("action"),
        Some(&Value::Str(AUDIT_ACTION.to_string()))
    );
    assert_eq!(audit.get("actor"), Some(&Value::Str("alice".to_string())));
    let decisions = audit
        .get("decisions")
        .and_then(Value::as_array)
        .expect("a pass records one decision per transcript");
    assert_eq!(
        decisions.len(),
        3,
        "no narrowed-away read is left unrecorded"
    );
    let deny_rows: Vec<&Value> = decisions
        .iter()
        .filter(|row| row.get("decision") == Some(&Value::Str("deny".to_string())))
        .collect();
    assert_eq!(deny_rows.len(), 1);
    assert_eq!(deny_rows[0].get("id"), Some(&Value::Str("t2".to_string())));
}

/// A repeated id and an empty viewer are named refusals, and structurally
/// malformed input is an error that names the offending index.
#[test]
fn duplicate_id_and_empty_viewer_are_named_refusals() {
    let duplicates: [(&str, &[&str]); 2] = [("shared", &["alice"]), ("shared", &["alice"])];
    let receipt = run(&args("alice", &duplicates)).expect("a refusal is still a receipt");
    assert_eq!(receipt, check("alice", &transcripts(&duplicates)));
    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("refused".to_string())
    );
    assert_eq!(field(&receipt, "passed"), &Value::Bool(false));
    let reason = field(&receipt, "reason")
        .as_str()
        .expect("a refusal names its reason");
    assert!(
        reason.contains("duplicate"),
        "reason names the cause: {reason}"
    );
    assert!(reason.contains("shared"), "reason names the id: {reason}");
    assert_eq!(
        field(&receipt, "audit_read").get("decision"),
        Some(&Value::Str("refuse".to_string()))
    );

    let no_viewer = check("", &transcripts(&[("t1", &["alice"])]));
    assert_eq!(
        field(&no_viewer, "status"),
        &Value::Str("refused".to_string())
    );
    assert!(
        field(&no_viewer, "reason")
            .as_str()
            .is_some_and(|reason| reason.contains("viewer is empty"))
    );

    let malformed = Value::Obj(BTreeMap::from([
        ("viewer".to_string(), Value::Str("alice".to_string())),
        (
            "transcripts".to_string(),
            Value::Arr(vec![Value::Obj(BTreeMap::from([
                ("id".to_string(), Value::Str("t1".to_string())),
                ("allowed_viewers".to_string(), Value::Num(1)),
            ]))]),
        ),
    ]));
    let error: Error = run(&malformed).expect_err("wrongly typed grants are refused");
    assert!(
        error.message().contains('0'),
        "error names the index: {error}"
    );
    assert!(
        error.message().contains("allowed_viewers"),
        "error names the field: {error}"
    );
}

/// No transcripts narrow nothing: the receipt is honest unverifiability with
/// an empty audit decision list, never an empty success.
#[test]
fn empty_transcripts_are_honest_unverified() {
    let direct = check("alice", &[]);
    let receipt = run(&args("alice", &[])).expect("empty evidence still gets a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "requested_count"), &Value::Num(0));
    assert_eq!(field(&receipt, "visible_count"), &Value::Num(0));
    assert_eq!(field(&receipt, "denied_count"), &Value::Num(0));
    assert_eq!(field(&receipt, "visible_ids"), &Value::Arr(Vec::new()));
    assert_eq!(field(&receipt, "denied_ids"), &Value::Arr(Vec::new()));
    assert_eq!(field(&receipt, "passed"), &Value::Bool(false));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(false));
    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("unverified".to_string())
    );
    let audit = field(&receipt, "audit_read");
    assert_eq!(audit.get("recorded"), Some(&Value::Bool(true)));
    assert_eq!(audit.get("decisions"), Some(&Value::Arr(Vec::new())));
    assert_eq!(audit.get("decision"), Some(&Value::Str("none".to_string())));
    assert!(
        field(&receipt, "reason")
            .as_str()
            .is_some_and(|reason| reason.contains("unverified"))
    );

    let missing_viewer = Value::Obj(BTreeMap::new());
    assert!(
        run(&missing_viewer)
            .expect_err("a viewer is required")
            .message()
            .contains("viewer")
    );
}
