//! Wave-6 F68 — three receipt tests for the evidence-pack core: a manifest
//! that names exactly what was handed over and re-checks, a named refusal for
//! a malformed item, and an empty pack reported honestly.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Each test asserts receipt fields rather than trusting the
//! module's own summary of what it did.

#[allow(dead_code)]
#[path = "../src/evidence_pack.rs"]
mod evidence_pack;

use evidence_pack::{HASH_ALG, SCHEMA, Value, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{}' in {:?}", key, value)),
        _ => panic!("expected an object, got {:?}", value),
    }
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(text) => text,
        _ => panic!("expected a string, got {:?}", value),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(number) => *number,
        _ => panic!("expected a number, got {:?}", value),
    }
}

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {:?}", value),
    }
}

fn as_obj(value: &Value) -> &[(String, Value)] {
    match value {
        Value::Obj(fields) => fields,
        _ => panic!("expected an object, got {:?}", value),
    }
}

fn item(id: &str, kind: &str, at_ms: u64) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), Value::Str(id.to_owned())),
        ("kind".to_owned(), Value::Str(kind.to_owned())),
        ("at_ms".to_owned(), Value::Num(at_ms)),
    ])
}

fn pack(items: Vec<Value>) -> Value {
    run(&Value::Obj(vec![("items".to_owned(), Value::Arr(items))])).expect("evidence manifest")
}

fn verify(manifest: Value) -> Value {
    run(&Value::Obj(vec![
        ("action".to_owned(), Value::Str("verify".to_owned())),
        ("pack".to_owned(), manifest),
    ]))
    .expect("verify receipt")
}

#[test]
fn manifest_names_every_item_and_rechecks_after_no_edits() {
    let manifest = pack(vec![
        item("e1", "policy", 100),
        item("e2", "attestation", 200),
        item("e3", "policy", 300),
    ]);

    assert_eq!(as_str(field(&manifest, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-evidence-pack/1");
    assert_eq!(as_str(field(&manifest, "hash_alg")), HASH_ALG);
    assert_eq!(as_num(field(&manifest, "total")), 3);
    assert_eq!(as_arr(field(&manifest, "items")).len(), 3);
    assert_eq!(field(&manifest, "empty"), &Value::Bool(false));

    let counts = as_obj(field(&manifest, "counts_by_kind"));
    assert_eq!(counts.len(), 2);
    let count_of = |kind: &str| {
        as_num(
            &counts
                .iter()
                .find(|(name, _)| name == kind)
                .expect("kind counted")
                .1,
        )
    };
    assert_eq!(count_of("policy"), 2);
    assert_eq!(count_of("attestation"), 1);
    assert_eq!(as_str(field(&manifest, "hash")).len(), 16);

    let intact = verify(manifest.clone());
    assert_eq!(field(&intact, "verified"), &Value::Bool(true));

    let mut tampered = manifest.clone();
    if let Value::Obj(ref mut fields) = tampered
        && let Some((_, Value::Arr(rows))) = fields.iter_mut().find(|(name, _)| name == "items")
        && let Value::Obj(ref mut row) = rows[0]
        && let Some((_, Value::Num(at_ms))) = row.iter_mut().find(|(name, _)| name == "at_ms")
    {
        *at_ms = 999;
    }
    let broken = verify(tampered);
    assert_eq!(field(&broken, "verified"), &Value::Bool(false));
    assert!(as_str(field(&broken, "reason")).contains("digest"));
}

#[test]
fn blank_identity_and_unknown_action_are_refused_without_a_manifest() {
    let error = run(&Value::Arr(vec![item("", "policy", 100)]))
        .expect_err("a blank identity emits no manifest");
    assert!(error.contains("evidence.items[0]"), "{error}");
    assert!(error.contains("non-blank"), "{error}");

    let error = run(&Value::Arr(vec![Value::Obj(vec![
        ("id".to_owned(), Value::Str("e1".to_owned())),
        ("kind".to_owned(), Value::Str("policy".to_owned())),
    ])]))
    .expect_err("a missing timestamp emits no manifest");
    assert!(error.contains("at_ms"), "{error}");

    let error = run(&Value::Obj(vec![
        ("action".to_owned(), Value::Str("publish".to_owned())),
        ("items".to_owned(), Value::Arr(vec![])),
    ]))
    .expect_err("an unknown action emits no manifest");
    assert!(error.contains("unknown"), "{error}");
}

#[test]
fn empty_pack_states_zero_without_claiming_evidence() {
    let manifest = pack(vec![]);

    assert_eq!(as_str(field(&manifest, "schema")), SCHEMA);
    assert_eq!(as_num(field(&manifest, "total")), 0);
    assert!(as_arr(field(&manifest, "items")).is_empty());
    assert!(as_obj(field(&manifest, "counts_by_kind")).is_empty());
    assert_eq!(field(&manifest, "empty"), &Value::Bool(true));
    assert!(as_str(field(&manifest, "note")).contains("empty pack"));
    assert_eq!(as_str(field(&manifest, "hash")).len(), 16);

    let receipt = verify(manifest);
    assert_eq!(field(&receipt, "verified"), &Value::Bool(true));
    assert_eq!(as_num(field(&receipt, "total")), 0);
}
