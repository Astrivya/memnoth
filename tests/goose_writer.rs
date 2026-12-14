//! MC-09 — receipt tests for the surgical YAML extensions writer.
//!
//! Three receipts: rendering an entry is byte-exact, merging inserts the
//! block under `extensions:` while preserving every existing line (and
//! appends the block when the heading is absent), and a literal env value
//! is refused by name without its value ever appearing. The module is
//! included by path so this suite compiles and runs on its own with plain
//! `rustc --test`; the one-line `lib.rs` wiring is reported separately.
//! Every secret-shaped value below is a synthetic placeholder invented
//! for this file.

#[path = "../src/goose_writer.rs"]
mod goose_writer;

use goose_writer::{Entry, Value, is_ref, merge, render, run, validate};

/// Synthetic placeholder standing in for a literal env value. It has the
/// shape of a secret and is not one.
const SYNTHETIC_LITERAL: &str = "synthetic-literal-secret-value";

/// An array of strings as a [`Value`].
fn strs(items: &[&str]) -> Value {
    Value::Arr(
        items
            .iter()
            .map(|item| Value::Str((*item).to_string()))
            .collect(),
    )
}

/// The entry every receipt in this file renders.
fn sample_entry() -> Entry {
    Entry {
        name: "memnoth".to_string(),
        transport: "stdio".to_string(),
        argv: vec![
            "memnoth".to_string(),
            "mcp".to_string(),
            "serve".to_string(),
        ],
        env_refs: vec!["MN_API_KEY".to_string(), "${env:MN_HOME}".to_string()],
    }
}

/// The exact block [`render`] must emit for [`sample_entry`]: a bare env
/// name renders as `${env:NAME}`, an explicit reference is kept verbatim.
const EXPECTED_BLOCK: &str = "extensions:\n  memnoth:\n    type: stdio\n    enabled: true\n    cmd: memnoth\n    args:\n      - mcp\n      - serve\n    envs:\n      MN_API_KEY: ${env:MN_API_KEY}\n      MN_HOME: ${env:MN_HOME}\n";

#[test]
fn render_exact_block() {
    let entry = sample_entry();
    assert_eq!(render(&entry), EXPECTED_BLOCK);

    // The same render through `run` receipts the block verbatim.
    let receipt = run(&Value::obj([
        ("name", Value::Str("memnoth".to_string())),
        ("transport", Value::Str("stdio".to_string())),
        ("argv", strs(&["memnoth", "mcp", "serve"])),
        ("env_refs", strs(&["MN_API_KEY", "${env:MN_HOME}"])),
        ("existing", Value::Null),
    ]))
    .expect("a well-formed entry must produce a receipt");
    assert_eq!(
        receipt.get("schema").and_then(Value::as_str),
        Some("mn-goose-writer/1")
    );
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        receipt.get("block").and_then(Value::as_str),
        Some(EXPECTED_BLOCK)
    );
    assert_eq!(
        receipt.get("merged").and_then(Value::as_str),
        Some(EXPECTED_BLOCK)
    );
    assert_eq!(
        receipt
            .get("env_refs")
            .and_then(Value::as_arr)
            .map(|items| items.len()),
        Some(2)
    );
    let rendered = receipt.to_json();
    assert!(
        rendered.contains("mn-goose-writer/1"),
        "receipt schema missing: {rendered}"
    );
}

#[test]
fn merge_preserves_existing_lines() {
    let block = render(&sample_entry());
    let existing = "model: example\nprovider: local\nextensions:\n  existing_tool:\n    type: stdio\n    enabled: false\nother: keep\n";
    let expected = "model: example\nprovider: local\nextensions:\n  memnoth:\n    type: stdio\n    enabled: true\n    cmd: memnoth\n    args:\n      - mcp\n      - serve\n    envs:\n      MN_API_KEY: ${env:MN_API_KEY}\n      MN_HOME: ${env:MN_HOME}\n  existing_tool:\n    type: stdio\n    enabled: false\nother: keep\n";
    let merged = merge(existing, &block);
    assert_eq!(merged, expected);
    // Every pre-existing line survives verbatim, in order.
    for line in existing.lines() {
        assert!(merged.contains(line), "existing line lost: {line}");
    }

    // Without an `extensions:` heading the block is appended whole.
    let appended = merge("model: example\n", &block);
    assert_eq!(appended, format!("model: example\n{EXPECTED_BLOCK}"));

    // Through `run`, the merged text is the receipt field.
    let receipt = run(&Value::obj([
        ("name", Value::Str("memnoth".to_string())),
        ("transport", Value::Str("stdio".to_string())),
        ("argv", strs(&["memnoth", "mcp", "serve"])),
        ("env_refs", strs(&["MN_API_KEY", "${env:MN_HOME}"])),
        ("existing", Value::Str(existing.to_string())),
    ]))
    .expect("merging into an existing file must produce a receipt");
    assert_eq!(
        receipt.get("merged").and_then(Value::as_str),
        Some(expected)
    );
}

#[test]
fn literal_secret_refused_by_name() {
    assert!(!is_ref(SYNTHETIC_LITERAL));

    let entry = Entry {
        env_refs: vec![format!("API_KEY={SYNTHETIC_LITERAL}")],
        ..sample_entry()
    };
    let error = validate(&entry).expect_err("a literal env value must be refused");
    assert!(
        error.contains("API_KEY"),
        "refusal must name the variable: {error}"
    );
    assert!(
        !error.contains(SYNTHETIC_LITERAL),
        "refusal leaked the literal: {error}"
    );

    // Through `run` the same refusal is an error, again by name only.
    let error = run(&Value::obj([
        ("name", Value::Str("memnoth".to_string())),
        ("transport", Value::Str("stdio".to_string())),
        ("argv", strs(&["memnoth", "mcp", "serve"])),
        ("env_refs", strs(&[&format!("API_KEY={SYNTHETIC_LITERAL}")])),
    ]))
    .expect_err("a literal env value must refuse the call");
    assert!(
        error.contains("API_KEY"),
        "run refusal must name the variable: {error}"
    );
    assert!(
        !error.contains(SYNTHETIC_LITERAL),
        "run refusal leaked the literal: {error}"
    );
}
