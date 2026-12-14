//! MC-51 — receipt tests for cross-host namespace reconciliation.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test tests/cross_host_receipts.rs` as well as under `cargo test`.

// The tests exercise reconciliation and reporting; allow dead code for the
// parts of the module this file does not call.
#[allow(dead_code)]
#[path = "../src/cross_host_receipts.rs"]
mod cross_host_receipts;

use cross_host_receipts::{Value, reconcile, run};

/// Pull a named field out of a receipt object, failing loudly if it is missing.
fn field<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt has no {key} field: {receipt:?}"))
}

fn is_true(value: &Value) -> bool {
    matches!(value, Value::Bool(true))
}

/// The string items of an array field, in order.
fn strings(value: &Value) -> Vec<String> {
    match value {
        Value::Arr(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .expect("array field holds only strings")
                    .to_owned()
            })
            .collect(),
        other => panic!("expected an array, got {other:?}"),
    }
}

fn receipt(host: &str, vault_key: &str, binding_hash: &str) -> Value {
    Value::Obj(vec![
        ("host".to_owned(), Value::Str(host.to_owned())),
        ("vault_key".to_owned(), Value::Str(vault_key.to_owned())),
        (
            "binding_hash".to_owned(),
            Value::Str(binding_hash.to_owned()),
        ),
    ])
}

#[test]
fn two_hosts_same_vault_are_equal() {
    let receipts = vec![
        (
            "host-a".to_owned(),
            "acme-main".to_owned(),
            "binding-hash-aaa".to_owned(),
        ),
        (
            "host-b".to_owned(),
            "acme-main".to_owned(),
            "binding-hash-aaa".to_owned(),
        ),
    ];

    let verdict = reconcile(&receipts);
    assert!(is_true(field(&verdict, "equal")));
    assert!(is_true(field(&verdict, "can_claim_cross_host")));
    assert!(is_true(field(&verdict, "cross_host")));
    assert_eq!(field(&verdict, "host_count"), &Value::Num(2));
    assert_eq!(strings(field(&verdict, "hosts")), ["host-a", "host-b"]);
    assert_eq!(
        field(&verdict, "vault_key"),
        &Value::Str("acme-main".to_owned())
    );
    assert_eq!(
        field(&verdict, "binding_hash"),
        &Value::Str("binding-hash-aaa".to_owned())
    );
    assert!(strings(field(&verdict, "differing_hosts")).is_empty());
    assert_eq!(field(&verdict, "reason"), &Value::Str("equal".to_owned()));

    // The Value-shaped entry point reaches the same verdict, and reversing
    // the receipts changes nothing: the resolver is order-independent.
    let input = Value::Obj(vec![(
        "receipts".to_owned(),
        Value::Arr(vec![
            receipt("host-a", "acme-main", "binding-hash-aaa"),
            receipt("host-b", "acme-main", "binding-hash-aaa"),
        ]),
    )]);
    let via_run = run(&input).expect("well-formed receipts reconcile");
    assert_eq!(via_run, verdict);

    let mut reversed = receipts;
    reversed.reverse();
    assert!(is_true(field(&reconcile(&reversed), "equal")));
}

#[test]
fn differing_hash_names_the_differing_host() {
    let receipts = vec![
        (
            "host-a".to_owned(),
            "acme-main".to_owned(),
            "binding-hash-aaa".to_owned(),
        ),
        (
            "host-b".to_owned(),
            "acme-main".to_owned(),
            "binding-hash-bbb".to_owned(),
        ),
    ];

    let verdict = reconcile(&receipts);
    assert!(!is_true(field(&verdict, "equal")));
    assert!(!is_true(field(&verdict, "can_claim_cross_host")));
    assert_eq!(
        strings(field(&verdict, "differing_hosts")),
        ["host-b"],
        "the host whose hash disagrees is named: {}",
        verdict.to_json_string()
    );
    assert_eq!(
        field(&verdict, "reason"),
        &Value::Str("differing_receipts".to_owned())
    );
    // The vault key still agrees, so it is reported; no single binding hash
    // is presented as the common one.
    assert_eq!(
        field(&verdict, "vault_key"),
        &Value::Str("acme-main".to_owned())
    );
    assert_eq!(field(&verdict, "binding_hash"), &Value::Null);

    // The bare-array input form names the same host.
    let input = Value::Arr(vec![
        receipt("host-a", "acme-main", "binding-hash-aaa"),
        receipt("host-b", "acme-main", "binding-hash-bbb"),
    ]);
    let via_run = run(&input).expect("well-formed receipts reconcile");
    assert_eq!(strings(field(&via_run, "differing_hosts")), ["host-b"]);
}

#[test]
fn single_host_cannot_claim_cross_host() {
    // Even two agreeing receipts from one host prove nothing about a second
    // host, so the verdict stays honest: not equal, no cross-host claim.
    let receipts = vec![
        (
            "only-host".to_owned(),
            "acme-main".to_owned(),
            "binding-hash-aaa".to_owned(),
        ),
        (
            "only-host".to_owned(),
            "acme-main".to_owned(),
            "binding-hash-aaa".to_owned(),
        ),
    ];

    let verdict = reconcile(&receipts);
    assert!(!is_true(field(&verdict, "equal")));
    assert!(!is_true(field(&verdict, "can_claim_cross_host")));
    assert!(!is_true(field(&verdict, "cross_host")));
    assert_eq!(field(&verdict, "host_count"), &Value::Num(1));
    assert_eq!(strings(field(&verdict, "hosts")), ["only-host"]);
    assert_eq!(
        field(&verdict, "reason"),
        &Value::Str("single_host_cannot_claim_cross_host".to_owned())
    );
    assert_eq!(
        field(&verdict, "claim"),
        &Value::Str("cannot-claim-cross-host".to_owned())
    );
    assert!(strings(field(&verdict, "differing_hosts")).is_empty());

    // Host names come from the input only: no receipts, no hosts named.
    let empty = reconcile(&[]);
    assert!(!is_true(field(&empty, "equal")));
    assert_eq!(field(&empty, "host_count"), &Value::Num(0));
    assert!(strings(field(&empty, "hosts")).is_empty());
}
