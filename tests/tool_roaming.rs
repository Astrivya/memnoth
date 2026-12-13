//! F28 — receipt tests for cross-host tool roaming.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test tests/tool_roaming.rs` as well as under `cargo test`.
//! No existing crate file is modified by this suite.

// The tests exercise reconciliation and the receipt gate; allow dead code for
// the parts of the module this file does not call.
#[allow(dead_code)]
#[path = "../src/tool_roaming.rs"]
mod tool_roaming;

use tool_roaming::{HOST_RECEIPT_SCHEMA, SCHEMA, Value, reconcile, run};

/// Pull a named field out of a receipt object, failing loudly if missing.
fn field<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    match receipt {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("receipt has no {key} field: {receipt:?}")),
        other => panic!("receipt is not an object: {other:?}"),
    }
}

fn as_true(value: &Value) -> bool {
    matches!(value, Value::Bool(true))
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(n) => *n,
        other => panic!("expected a number, got {other:?}"),
    }
}

fn as_array(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        other => panic!("expected an array, got {other:?}"),
    }
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(s) => s,
        other => panic!("expected a string, got {other:?}"),
    }
}

/// One host row in the form `reconcile` takes.
fn host(name: &str, counts: &[&str]) -> (String, Vec<String>) {
    (
        name.to_owned(),
        counts.iter().map(|count| (*count).to_owned()).collect(),
    )
}

#[test]
fn reconcile_passes_on_balanced_hosts() {
    // 4 = 2 served + 1 blocked + 1 skipped; 6 = 3 + 2 + 1.
    let receipt = reconcile(&[
        host("terminal", &["4", "2", "1", "1"]),
        host("editor", &["6", "3", "2", "1"]),
    ]);

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_owned()));
    assert!(as_true(field(&receipt, "reconciled")));
    assert_eq!(as_num(field(&receipt, "host_count")), 2);
    assert!(as_array(field(&receipt, "mismatches")).is_empty());
    for host in as_array(field(&receipt, "hosts")) {
        assert!(as_true(field(host, "balanced")), "{host:?}");
    }

    // The gate over an honest ledger succeeds and keeps the schema.
    let final_receipt = run(&receipt).expect("a balanced ledger must pass the gate");
    assert!(as_true(field(&final_receipt, "reconciled")));
    assert_eq!(as_num(field(&final_receipt, "host_count")), 2);
    assert_eq!(
        field(&final_receipt, "schema"),
        &Value::Str(SCHEMA.to_owned())
    );
    assert!(receipt.to_json_string().contains(SCHEMA));
}

#[test]
fn mismatch_is_detected_and_fails_closed() {
    // 5 != 2 + 1 + 1: the offered tool count does not add up.
    let receipt = reconcile(&[
        host("terminal", &["4", "2", "1", "1"]),
        host("editor", &["5", "2", "1", "1"]),
    ]);

    assert!(!as_true(field(&receipt, "reconciled")));
    let mismatches = as_array(field(&receipt, "mismatches"));
    assert_eq!(mismatches.len(), 1);
    assert_eq!(as_str(&mismatches[0]), "editor");

    // The bad host is marked, the good host is still reported honestly.
    let hosts = as_array(field(&receipt, "hosts"));
    assert_eq!(hosts.len(), 2);
    assert!(!as_true(field(&hosts[1], "balanced")));
    assert!(as_true(field(&hosts[0], "balanced")));

    // A malformed report (wrong length, non-numeric) is a mismatch, not a panic.
    let malformed = reconcile(&[
        host("short", &["1", "1", "0"]),
        host("text", &["1", "one", "0", "0"]),
    ]);
    assert!(!as_true(field(&malformed, "reconciled")));
    assert_eq!(as_array(field(&malformed, "mismatches")).len(), 2);

    // The gate refuses a dishonest ledger and names the offending host.
    let error = run(&receipt).expect_err("a mismatch must fail closed");
    assert!(error.message().contains("editor"), "{error}");
    assert!(run(&malformed).is_err());
}

#[test]
fn per_host_receipt_is_present() {
    let receipt = reconcile(&[host("terminal", &["3", "1", "1", "1"])]);
    let final_receipt = run(&receipt).expect("balanced ledger passes");

    let hosts = as_array(field(&final_receipt, "hosts"));
    assert_eq!(hosts.len(), 1);
    let host = &hosts[0];
    assert_eq!(
        field(host, "schema"),
        &Value::Str(HOST_RECEIPT_SCHEMA.to_owned())
    );
    assert_eq!(as_str(field(host, "host")), "terminal");
    assert_eq!(as_num(field(host, "offered")), 3);
    assert_eq!(as_num(field(host, "served")), 1);
    assert_eq!(as_num(field(host, "blocked")), 1);
    assert_eq!(as_num(field(host, "skipped")), 1);
    assert!(as_true(field(host, "balanced")));

    // Every host carries its own string receipt, though the ledger does not.
    let receipt_text = as_str(field(host, "receipt"));
    assert!(receipt_text.contains(HOST_RECEIPT_SCHEMA), "{receipt_text}");
    assert!(receipt_text.contains("terminal"), "{receipt_text}");
    assert!(receipt_text.contains("balanced"), "{receipt_text}");
    // The receipt lives on the host, not at the top level of the ledger.
    assert!(final_receipt.get("receipt").is_none());
}
