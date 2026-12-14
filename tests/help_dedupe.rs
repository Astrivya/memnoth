//! Wave-6 HA-12 — receipt tests for the help build-once/dedupe core.
//!
//! Compiles with a plain `rustc --test` as well as under `cargo test`; the
//! module is included by path so no existing crate file is modified. Each
//! test exercises the `run` receipt API.

#[allow(dead_code)]
#[path = "../src/help_dedupe.rs"]
mod help_dedupe;

use help_dedupe::{Value, run};

fn input(rows: &[(&str, &str)]) -> Value {
    Value::Obj(vec![(
        "rows".to_owned(),
        Value::Arr(
            rows.iter()
                .map(|(id, text)| {
                    Value::Obj(vec![
                        ("id".to_owned(), Value::Str((*id).to_owned())),
                        ("text".to_owned(), Value::Str((*text).to_owned())),
                    ])
                })
                .collect(),
        ),
    )])
}

/// Pass: a repeated id with the same text is folded once, so one row is built
/// for every distinct id.
#[test]
fn repeated_identical_rows_are_built_once() {
    let receipt = run(&input(&[
        ("alpha", "one"),
        ("beta", "two"),
        ("alpha", "one"),
    ]))
    .expect("identical repeats fold");
    let json = receipt.to_json_string();
    assert!(json.contains("\"supplied\":3"), "{json}");
    assert!(json.contains("\"built\":2"), "{json}");
    assert!(json.contains("\"duplicates\":1"), "{json}");
    assert!(json.contains("\"empty\":false"), "{json}");
}

/// Named refusal: one id with two different texts is refused by name, so a
/// help surface cannot silently keep one of two conflicting rows.
#[test]
fn conflicting_help_text_refused_by_id() {
    let error = run(&input(&[("alpha", "one"), ("alpha", "two")]))
        .expect_err("conflicting text for one id must be refused");
    assert!(
        error.contains("alpha"),
        "the refusal must name the conflicting id, got: {error}"
    );
    assert!(
        error.contains("conflicting text"),
        "the refusal must state the invariant, got: {error}"
    );
}

/// Honest empty: no rows supplied means an explicit empty receipt, not a
/// build with invented counts.
#[test]
fn empty_rows_receipt_is_honest() {
    let receipt = run(&input(&[])).expect("an empty input must produce a receipt");
    let json = receipt.to_json_string();
    for field in [
        "\"supplied\":0",
        "\"built\":0",
        "\"duplicates\":0",
        "\"rows\":[]",
        "\"empty\":true",
    ] {
        assert!(
            json.contains(field),
            "empty receipt must report {field}: {json}"
        );
    }
    let reason = receipt.get("reason").and_then(Value::as_str).unwrap_or("");
    assert!(reason.contains("nothing built"), "{reason}");
}
