//! Wave-6 F63 — three receipt tests for selective disclosure: a bundle that
//! reveals chosen claims and hides the rest, a named refusal for a secret
//! identity, and an empty bundle reported honestly.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Each test asserts receipt fields rather than trusting the
//! module's own summary of what it did.

#[allow(dead_code)]
#[path = "../src/disclosure_proof.rs"]
mod disclosure_proof;

use disclosure_proof::{SCHEMA, Value, run};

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

fn maybe_field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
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

fn claim(name: &str, value: &str, disclosure: &str) -> Value {
    Value::Obj(vec![
        ("name".to_owned(), Value::Str(name.to_owned())),
        ("value".to_owned(), Value::Str(value.to_owned())),
        ("disclosure".to_owned(), Value::Str(disclosure.to_owned())),
    ])
}

fn present(claims: Vec<Value>) -> Value {
    run(&Value::Obj(vec![("claims".to_owned(), Value::Arr(claims))])).expect("disclosure bundle")
}

#[test]
fn revealed_values_show_and_withheld_values_hide_but_digest_binds_them() {
    let bundle = present(vec![
        claim("name", "ada", "reveal"),
        claim("email", "hidden@example", "withhold"),
        claim("role", "reviewer", "reveal"),
    ]);

    assert_eq!(as_str(field(&bundle, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-disclosure-proof/1");
    assert_eq!(as_num(field(&bundle, "total")), 3);
    assert_eq!(as_num(field(&bundle, "revealed")), 2);
    assert_eq!(as_num(field(&bundle, "withheld")), 1);

    let rows = as_arr(field(&bundle, "claims"));
    assert_eq!(rows.len(), 3);
    assert_eq!(as_str(field(&rows[0], "state")), "revealed");
    assert_eq!(as_str(field(&rows[0], "value")), "ada");
    assert_eq!(as_str(field(&rows[1], "state")), "withheld");
    assert!(maybe_field(&rows[1], "value").is_none());
    assert!(
        as_str(field(&rows[1], "digest"))
            .chars()
            .all(|c| c.is_ascii_hexdigit())
    );
    assert!(as_str(field(&bundle, "root")).len() == 16);

    let intact = run(&Value::Obj(vec![
        ("action".to_owned(), Value::Str("verify".to_owned())),
        ("bundle".to_owned(), bundle.clone()),
    ]))
    .expect("verify receipt");
    assert_eq!(field(&intact, "verified"), &Value::Bool(true));

    let mut tampered = bundle.clone();
    if let Value::Obj(ref mut fields) = tampered
        && let Some((_, Value::Arr(rows))) = fields.iter_mut().find(|(name, _)| name == "claims")
        && let Value::Obj(ref mut row) = rows[0]
        && let Some((_, Value::Str(value))) = row.iter_mut().find(|(name, _)| name == "value")
    {
        *value = "changed".to_owned();
    }
    let broken = run(&Value::Obj(vec![
        ("action".to_owned(), Value::Str("verify".to_owned())),
        ("bundle".to_owned(), tampered),
    ]))
    .expect("tampering is reported, not thrown");
    assert_eq!(field(&broken, "verified"), &Value::Bool(false));
    assert!(as_str(field(&broken, "reason")).contains("digest"));
}

#[test]
fn denied_identity_and_unknown_disclosure_are_refused_without_a_bundle() {
    let error = run(&Value::Arr(vec![
        claim("name", "ada", "reveal"),
        claim("ssn", "secret", "denied"),
    ]))
    .expect_err("a secret identity emits no bundle");
    assert!(error.contains("denied"), "{error}");
    assert!(error.contains("secret identity"), "{error}");

    let error = run(&Value::Arr(vec![claim("name", "ada", "rank")]))
        .expect_err("an unrecorded disposition emits no bundle");
    assert!(error.contains("rank"), "{error}");
}

#[test]
fn empty_claims_yield_an_empty_bundle_without_invented_identities() {
    let bundle = present(vec![]);

    assert_eq!(as_str(field(&bundle, "schema")), SCHEMA);
    assert_eq!(as_num(field(&bundle, "total")), 0);
    assert_eq!(as_num(field(&bundle, "revealed")), 0);
    assert_eq!(as_num(field(&bundle, "withheld")), 0);
    assert!(as_arr(field(&bundle, "claims")).is_empty());
    assert_eq!(field(&bundle, "empty"), &Value::Bool(true));
    assert!(as_str(field(&bundle, "note")).contains("empty bundle"));
    assert_eq!(as_str(field(&bundle, "root")).len(), 16);
}
