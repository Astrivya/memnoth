//! MC-47 — receipt tests for the policy allowlist translator core.
//!
//! Three receipts: safe tools are exported with their hints pinned,
//! destructive tools are excluded from the safe set and named under
//! `excluded` (never exported as safe, whatever the hint says), and an
//! empty input exports honestly as empty. The module is included by
//! path so this suite compiles and runs on its own with plain `rustc`;
//! the exact one-line `lib.rs` wiring diff is reported separately for
//! the parent session. Each test inspects the exported lines and the
//! receipt returned by `export`/`run`, never an internal counter.

#[path = "../src/allowlist_export.rs"]
mod allowlist_export;

use allowlist_export::{SCHEMA, ToolPermit, Value, export, run};

fn permit(name: &str, destructive: bool, hint: &str) -> ToolPermit {
    ToolPermit {
        name: name.to_string(),
        destructive,
        hint: hint.to_string(),
    }
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_arr)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Safe tools are exported: one allowlist line per non-destructive tool,
/// in input order, with the caller's hint pinned verbatim on its line.
#[test]
fn safe_tools_exported_with_pinned_hints() {
    let tools = [
        permit("read-file", false, "readOnlyHint=true"),
        permit("list-tools", false, "readOnlyHint=true,idempotent=true"),
    ];
    let receipt = export(&tools);
    assert_eq!(receipt.get("schema").and_then(Value::as_str), Some(SCHEMA));
    assert_eq!(
        strings(receipt.get("allowlist")),
        vec![
            "allow read-file hint=readOnlyHint=true".to_string(),
            "allow list-tools hint=readOnlyHint=true,idempotent=true".to_string(),
        ]
    );
    assert_eq!(
        receipt.get("allowlist_text").and_then(Value::as_str),
        Some(
            "allow read-file hint=readOnlyHint=true\n\
             allow list-tools hint=readOnlyHint=true,idempotent=true\n"
        )
    );
    assert_eq!(
        receipt.get("allowed_count").and_then(Value::as_u64),
        Some(2)
    );
    assert!(strings(receipt.get("excluded")).is_empty());
    assert_eq!(receipt.get("tool_count").and_then(Value::as_u64), Some(2));
    assert_eq!(receipt.get("empty").and_then(Value::as_bool), Some(false));

    let via_run = run(&Value::obj([(
        "tools",
        Value::Arr(vec![
            Value::obj([
                ("name", Value::Str("read-file".to_string())),
                ("destructive", Value::Bool(false)),
                ("hint", Value::Str("readOnlyHint=true".to_string())),
            ]),
            Value::obj([
                ("name", Value::Str("list-tools".to_string())),
                (
                    "hint",
                    Value::Str("readOnlyHint=true,idempotent=true".to_string()),
                ),
            ]),
        ]),
    )]))
    .expect("a safe run must produce a receipt");
    assert_eq!(via_run, receipt);
}

/// Destructive tools are excluded and named: a destructive flag wins
/// over any hint, so the tool never appears in the allowlist lines, and
/// its name appears under `excluded` instead.
#[test]
fn destructive_excluded_and_named() {
    let tools = [
        permit("read-file", false, "readOnlyHint=true"),
        permit("wipe-cache", true, "readOnlyHint=true"),
        permit("clear-store", true, "destructiveHint=true"),
    ];
    let receipt = export(&tools);
    assert_eq!(
        strings(receipt.get("allowlist")),
        vec!["allow read-file hint=readOnlyHint=true".to_string()]
    );
    let text = receipt
        .get("allowlist_text")
        .and_then(Value::as_str)
        .expect("the receipt must carry its allowlist text");
    assert!(
        !text.contains("wipe-cache") && !text.contains("clear-store"),
        "destructive names must never be exported as safe: {text}"
    );
    assert_eq!(
        strings(receipt.get("excluded")),
        vec!["wipe-cache".to_string(), "clear-store".to_string()]
    );
    assert_eq!(
        receipt.get("allowed_count").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        receipt.get("excluded_count").and_then(Value::as_u64),
        Some(2)
    );
    assert_eq!(receipt.get("tool_count").and_then(Value::as_u64), Some(3));
    assert_eq!(receipt.get("empty").and_then(Value::as_bool), Some(false));

    let via_run = run(&Value::obj([(
        "tools",
        Value::Arr(vec![Value::obj([
            ("name", Value::Str("wipe-cache".to_string())),
            ("destructive", Value::Bool(true)),
            ("hint", Value::Str("readOnlyHint=true".to_string())),
        ])]),
    )]))
    .expect("an all-destructive run must still produce a receipt");
    assert!(strings(via_run.get("allowlist")).is_empty());
    assert_eq!(
        via_run.get("allowlist_text").and_then(Value::as_str),
        Some("")
    );
    assert_eq!(
        strings(via_run.get("excluded")),
        vec!["wipe-cache".to_string()]
    );
    let note = via_run
        .get("note")
        .and_then(Value::as_str)
        .expect("the receipt must carry its note");
    assert!(
        note.contains("nothing exported as safe"),
        "the all-excluded note must be honest: {note}"
    );
    let rendered = receipt.to_json();
    assert!(
        rendered.contains("\"excluded\":[\"wipe-cache\",\"clear-store\"]"),
        "the rendered receipt must name the excluded tools: {rendered}"
    );
}

/// An empty input is honest: no allowlist lines are fabricated, the
/// counts are zero, and the receipt says so by name.
#[test]
fn empty_honest() {
    let receipt = export(&[]);
    assert_eq!(receipt.get("schema").and_then(Value::as_str), Some(SCHEMA));
    assert!(strings(receipt.get("allowlist")).is_empty());
    assert_eq!(
        receipt.get("allowlist_text").and_then(Value::as_str),
        Some("")
    );
    assert_eq!(
        receipt.get("allowed_count").and_then(Value::as_u64),
        Some(0)
    );
    assert!(strings(receipt.get("excluded")).is_empty());
    assert_eq!(
        receipt.get("excluded_count").and_then(Value::as_u64),
        Some(0)
    );
    assert_eq!(receipt.get("tool_count").and_then(Value::as_u64), Some(0));
    assert_eq!(receipt.get("empty").and_then(Value::as_bool), Some(true));
    let note = receipt
        .get("note")
        .and_then(Value::as_str)
        .expect("the receipt must carry its note");
    assert!(
        note.contains("no tools supplied"),
        "the empty note must name the cause: {note}"
    );

    let via_run = run(&Value::Obj(vec![])).expect("an empty run must produce a receipt");
    assert_eq!(via_run, receipt);
}
