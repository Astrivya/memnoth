//! Wave-6 F138 — receipt tests for the task-context load manifest core.
//!
//! Compiles with a plain `rustc --test` as well as under `cargo test`; the
//! module is included by path so no existing crate file is modified. Each
//! test exercises the `run` receipt API.

#[allow(dead_code)]
#[path = "../src/task_context_manifest.rs"]
mod task_context_manifest;

use task_context_manifest::{Value, run};

fn item(loaded_from: &str, as_of: &str, reasons: &[&str]) -> Value {
    Value::Obj(vec![
        ("loaded_from".to_owned(), Value::Str(loaded_from.to_owned())),
        ("as_of".to_owned(), Value::Str(as_of.to_owned())),
        (
            "trim_reasons".to_owned(),
            Value::Arr(
                reasons
                    .iter()
                    .map(|reason| Value::Str((*reason).to_owned()))
                    .collect(),
            ),
        ),
    ])
}

fn input(task: &str, items: Vec<Value>) -> Value {
    Value::Obj(vec![
        ("task".to_owned(), Value::Str(task.to_owned())),
        ("items".to_owned(), Value::Arr(items)),
    ])
}

/// Pass: each recorded load carries its loaded-from, as-of and trim reasons
/// into the manifest on request.
#[test]
fn manifest_reports_provenance_for_each_load() {
    let receipt = run(&input(
        "task-1",
        vec![item("vault/note-7", "rev-3", &["over-budget"])],
    ))
    .expect("a complete manifest must produce a receipt");
    let json = receipt.to_json_string();
    assert!(json.contains("\"schema\":\"mn-task-context-manifest/1\""));
    assert!(json.contains("\"task\":\"task-1\""));
    assert!(json.contains("\"items\":1"));
    assert!(json.contains("\"loaded_from\":\"vault/note-7\""));
    assert!(json.contains("\"as_of\":\"rev-3\""));
    assert!(json.contains("\"trim_reasons\":[\"over-budget\"]"));
    assert!(json.contains("\"empty\":false"));
}

/// Named refusal: an item without provenance is an error naming the index and
/// field, so it cannot be shown as a complete manifest entry.
#[test]
fn item_missing_provenance_refused_by_index_and_field() {
    let bad = Value::Obj(vec![(
        "loaded_from".to_owned(),
        Value::Str("vault/note-7".to_owned()),
    )]);
    let error = run(&input(
        "task-1",
        vec![item("vault/note-7", "rev-3", &[]), bad],
    ))
    .expect_err("an item without as_of must be refused");
    assert!(
        error.contains("items[1]") && error.contains("as_of"),
        "the refusal must name the bad index and field, got: {error}"
    );

    let blank = Value::Obj(vec![("task".to_owned(), Value::Str(String::new()))]);
    let error = run(&blank).expect_err("a blank task id must be refused");
    assert!(
        error.contains("task"),
        "the refusal must name the field, got: {error}"
    );
}

/// Honest empty: no loads means an explicitly empty manifest, not a claim
/// that context was loaded.
#[test]
fn empty_manifest_receipt_is_honest() {
    let receipt = run(&input("task-1", vec![])).expect("an empty manifest must produce a receipt");
    let json = receipt.to_json_string();
    for field in ["\"items\":0", "\"entries\":[]", "\"empty\":true"] {
        assert!(
            json.contains(field),
            "empty receipt must report {field}: {json}"
        );
    }
    let reason = receipt.get("reason").and_then(Value::as_str).unwrap_or("");
    assert!(reason.contains("manifest is empty"));
}
