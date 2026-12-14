//! MC-33 — receipt tests for the host env contract (`mn-env-contract/1`).
//!
//! Three receipts: merging preserves untouched keys, a literal secret is
//! flagged by name and never applied, and the ref forms pass. The module is
//! included by path so this test needs no `lib.rs` wiring and compiles on
//! its own with plain `rustc --test`; the exact one-line wiring diff is
//! reported separately for the parent session. Each test inspects the
//! receipt JSON returned by `merge`/`run`, never an internal counter.

#[path = "../src/env_contract.rs"]
mod env_contract;

use env_contract as ec;
use env_contract::Value;

/// One side of a `run` call, as an array of `[key, value]` pairs.
fn pair_list(pairs: &[(&str, &str)]) -> Value {
    Value::Arr(
        pairs
            .iter()
            .map(|(key, value)| {
                Value::Arr(vec![
                    Value::Str((*key).to_string()),
                    Value::Str((*value).to_string()),
                ])
            })
            .collect(),
    )
}

fn names(receipt: &Value, field: &str) -> Vec<String> {
    receipt
        .get(field)
        .and_then(Value::as_arr)
        .expect("receipt name array")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

#[test]
fn merge_preserves_untouched_keys() {
    let existing = vec![
        ("PATH".to_string(), "/usr/bin".to_string()),
        ("API_KEY".to_string(), "{env:MN_API_KEY}".to_string()),
        ("LANG".to_string(), "en_US.UTF-8".to_string()),
    ];
    let updates = vec![
        ("LANG".to_string(), "C.UTF-8".to_string()),
        ("TRACE".to_string(), "debug".to_string()),
    ];

    // Pure merge: untouched keys keep value and position, LANG is replaced
    // in place, and the new key is appended.
    assert_eq!(
        ec::merge(&existing, &updates),
        vec![
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("API_KEY".to_string(), "{env:MN_API_KEY}".to_string()),
            ("LANG".to_string(), "C.UTF-8".to_string()),
            ("TRACE".to_string(), "debug".to_string()),
        ]
    );

    // The same merge through `run` receipts the preservation by name.
    let receipt = ec::run(&Value::obj([
        (
            "existing",
            pair_list(&[
                ("PATH", "/usr/bin"),
                ("API_KEY", "{env:MN_API_KEY}"),
                ("LANG", "en_US.UTF-8"),
            ]),
        ),
        (
            "updates",
            pair_list(&[("LANG", "C.UTF-8"), ("TRACE", "debug")]),
        ),
    ]))
    .expect("a well-formed merge must be accepted");

    assert_eq!(
        receipt.get("schema").and_then(Value::as_str),
        Some("mn-env-contract/1")
    );
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        names(&receipt, "preserved_keys"),
        vec!["PATH".to_string(), "API_KEY".to_string()]
    );
    assert_eq!(
        names(&receipt, "updated_keys"),
        vec!["LANG".to_string(), "TRACE".to_string()]
    );
    assert_eq!(
        names(&receipt, "merged_keys"),
        vec![
            "PATH".to_string(),
            "API_KEY".to_string(),
            "LANG".to_string(),
            "TRACE".to_string(),
        ]
    );
    let rendered = receipt.to_json();
    assert!(
        rendered.contains("/usr/bin"),
        "untouched PATH lost: {rendered}"
    );
    assert!(
        rendered.contains("{env:MN_API_KEY}"),
        "untouched ref lost: {rendered}"
    );
    assert!(
        rendered.contains("C.UTF-8"),
        "update not applied: {rendered}"
    );
}

#[test]
fn literal_secret_flagged() {
    assert!(!ec::is_ref("literal-secret-value"));

    let receipt = ec::run(&Value::obj([
        (
            "existing",
            pair_list(&[("API_KEY", "{env:MN_API_KEY}"), ("PATH", "/usr/bin")]),
        ),
        (
            "updates",
            pair_list(&[("API_KEY", "literal-secret-value"), ("TRACE", "debug")]),
        ),
    ]))
    .expect("a refused update is still a receipt, not an error");

    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(false));
    assert_eq!(names(&receipt, "refused_keys"), vec!["API_KEY".to_string()]);
    // The non-secret update still merges; the secret keeps its old value.
    assert_eq!(names(&receipt, "updated_keys"), vec!["TRACE".to_string()]);
    assert_eq!(
        names(&receipt, "preserved_keys"),
        vec!["API_KEY".to_string(), "PATH".to_string()]
    );

    let violations = receipt
        .get("violations")
        .and_then(Value::as_arr)
        .expect("violations array");
    assert_eq!(violations.len(), 1);
    assert_eq!(
        violations[0].get("kind").and_then(Value::as_str),
        Some("literal_secret")
    );
    assert_eq!(
        violations[0].get("name").and_then(Value::as_str),
        Some("API_KEY")
    );

    // Neutralised: flagged by name, and the literal appears nowhere.
    let rendered = receipt.to_json();
    assert!(
        !rendered.contains("literal-secret-value"),
        "secret value leaked: {rendered}"
    );
    assert!(
        rendered.contains("{env:MN_API_KEY}"),
        "existing ref not preserved: {rendered}"
    );
}

#[test]
fn ref_forms_pass() {
    for form in [
        "{env:MN_API_KEY}",
        "${env:MN_API_KEY}",
        "$MN_API_KEY",
        "${MN_API_KEY}",
    ] {
        assert!(ec::is_ref(form), "ref form refused: {form}");
    }
    for literal in [
        "",
        "$",
        "${}",
        "{env:}",
        "MN_API_KEY",
        "$1ABC",
        "{env:MN_API_KEY}extra",
        "$MN_API_KEY/suffix",
        "prefix${env:MN_API_KEY}",
        "${env:MN_API_KEY",
    ] {
        assert!(!ec::is_ref(literal), "literal accepted as ref: {literal}");
    }

    let receipt = ec::run(&Value::obj([
        ("existing", pair_list(&[("PATH", "/usr/bin")])),
        (
            "updates",
            pair_list(&[
                ("API_KEY", "{env:MN_API_KEY}"),
                ("ACCESS_TOKEN", "$MN_ACCESS_TOKEN"),
                ("MY_SECRET", "${env:MN_SECRET}"),
            ]),
        ),
    ]))
    .expect("ref updates must be accepted");

    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    assert!(
        receipt
            .get("violations")
            .and_then(Value::as_arr)
            .expect("violations array")
            .is_empty()
    );
    assert_eq!(
        names(&receipt, "updated_keys"),
        vec![
            "API_KEY".to_string(),
            "ACCESS_TOKEN".to_string(),
            "MY_SECRET".to_string(),
        ]
    );
    assert_eq!(names(&receipt, "preserved_keys"), vec!["PATH".to_string()]);
    let rendered = receipt.to_json();
    assert!(
        rendered.contains("{env:MN_API_KEY}"),
        "first ref form lost: {rendered}"
    );
    assert!(
        rendered.contains("$MN_ACCESS_TOKEN"),
        "second ref form lost: {rendered}"
    );
    assert!(
        rendered.contains("${env:MN_SECRET}"),
        "third ref form lost: {rendered}"
    );

    // A null side means empty, not an error.
    let from_null = ec::run(&Value::obj([
        ("existing", Value::Null),
        ("updates", pair_list(&[("API_KEY", "$MN_API_KEY")])),
    ]))
    .expect("a null existing side must be accepted as empty");
    assert_eq!(from_null.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        names(&from_null, "merged_keys"),
        vec!["API_KEY".to_string()]
    );
}
