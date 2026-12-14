//! Wave-6 HA-29 — receipt tests for the key-source precedence core.
//!
//! Compiles with a plain `rustc --test` as well as under `cargo test`; the
//! module is included by path so no existing crate file is modified. Each
//! test exercises the `run` receipt API.

#[allow(dead_code)]
#[path = "../src/key_source.rs"]
mod key_source;

use key_source::{Value, run};

fn input(sources: &[(&str, bool, Option<&str>)]) -> Value {
    Value::Obj(vec![(
        "sources".to_owned(),
        Value::Arr(
            sources
                .iter()
                .map(|(name, present, value)| {
                    Value::Obj(vec![
                        ("name".to_owned(), Value::Str((*name).to_owned())),
                        ("present".to_owned(), Value::Bool(*present)),
                        (
                            "value".to_owned(),
                            value.map_or(Value::Null, |text| Value::Str(text.to_owned())),
                        ),
                    ])
                })
                .collect(),
        ),
    )])
}

/// Pass: the first source in read order that carries a value is selected, and
/// later sources with values do not displace it.
#[test]
fn first_source_with_a_value_is_selected() {
    let receipt = run(&input(&[
        ("keyring", true, Some("stored-key")),
        ("environment", true, Some("env-key")),
    ]))
    .expect("a valued source is selected");
    let json = receipt.to_json_string();
    assert!(json.contains("\"source\":\"keyring\""), "{json}");
    assert!(json.contains("\"examined\":2"), "{json}");
    assert!(json.contains("\"empty\":false"), "{json}");
}

/// Named refusal: a source that reports presence with no value is refused by
/// name, so a metadata-only hit cannot be mistaken for a usable key.
#[test]
fn metadata_only_presence_refused_by_name() {
    let error = run(&input(&[("keyring", true, None)]))
        .expect_err("presence without a value must be refused");
    assert!(
        error.contains("keyring"),
        "the refusal must name the source, got: {error}"
    );
    assert!(
        error.contains("check values not metadata"),
        "the refusal must state the invariant, got: {error}"
    );
}

/// Honest empty: no source supplies a value means an explicit empty receipt,
/// not a fabricated selection.
#[test]
fn no_usable_value_receipt_is_honest() {
    let receipt = run(&input(&[
        ("keyring", false, None),
        ("environment", false, None),
    ]))
    .expect("an unusable set must produce a receipt");
    let json = receipt.to_json_string();
    for field in ["\"source\":null", "\"examined\":2", "\"empty\":true"] {
        assert!(
            json.contains(field),
            "empty receipt must report {field}: {json}"
        );
    }
    let reason = receipt.get("reason").and_then(Value::as_str).unwrap_or("");
    assert!(reason.contains("nothing selected"), "{reason}");
}
