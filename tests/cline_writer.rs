//! Focused receipt tests for the direct-file merge core (MC-08).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `cline_writer` is exported from the library,
//! this file can switch to `use memnoth::cline_writer::…` without changing
//! a test body. Every test reads the merged text (or the `run` receipt)
//! back through JSON, because that returned text is the contract a caller
//! writes to disk.

#[path = "../src/cline_writer.rs"]
mod cline_writer;

use cline_writer::{SCHEMA, merge, merge_map, run};
use serde_json::{Value, json};

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| part.to_string()).collect()
}

fn flat_entry() -> Value {
    json!({
        "command": "memnoth",
        "args": ["mcp", "serve"],
        "env": {},
        "disabled": false,
        "alwaysAllow": [],
    })
}

/// Merging into a populated settings file preserves every other server
/// (and unrelated top-level settings) exactly, and adds the new server
/// with flat transport fields.
#[test]
fn merge_preserves_other_servers() {
    let existing = r#"{
        "theme": "dark",
        "mcpServers": {
            "other": {"command": "node", "args": ["other.js"], "env": {"A": "1"}, "disabled": false},
            "also": {"url": "https://example.test/mcp"}
        }
    }"#;

    let merged_text = merge(existing, "memnoth", &argv(&["memnoth", "mcp", "serve"]))
        .expect("merge into a populated config must succeed");
    let merged: Value = serde_json::from_str(&merged_text).expect("merged text parses");

    assert_eq!(merged["theme"], json!("dark"));
    assert_eq!(
        merged["mcpServers"]["other"],
        json!({"command": "node", "args": ["other.js"], "env": {"A": "1"}, "disabled": false}),
        "an untouched server survives verbatim"
    );
    assert_eq!(
        merged["mcpServers"]["also"],
        json!({"url": "https://example.test/mcp"})
    );
    assert_eq!(merged["mcpServers"]["memnoth"], flat_entry());
    assert_eq!(merged["mcpServers"].as_object().unwrap().len(), 3);

    // The string model agrees: existing keys preserved, sorted output.
    let pairs = vec![
        ("other".to_string(), "node other.js".to_string()),
        ("also".to_string(), "https://example.test/mcp".to_string()),
    ];
    assert_eq!(
        merge_map(&pairs, "memnoth", &argv(&["memnoth", "mcp", "serve"])),
        vec![
            ("also".to_string(), "https://example.test/mcp".to_string()),
            ("memnoth".to_string(), "memnoth mcp serve".to_string()),
            ("other".to_string(), "node other.js".to_string()),
        ]
    );

    // The receipt entry point reports the same merged state.
    let receipt = run(&json!({
        "existing": existing,
        "server": "memnoth",
        "argv": ["memnoth", "mcp", "serve"],
    }))
    .expect("run must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["ok"], json!(true));
    assert_eq!(receipt["servers"], json!(["also", "memnoth", "other"]));
    assert_eq!(receipt["counts"]["existing_servers"], json!(2));
    assert_eq!(receipt["counts"]["servers"], json!(3));
    assert_eq!(receipt["merged"], merged);
    assert_eq!(receipt["text"], json!(merged_text));
}

/// Replacing a server already in the file swaps only its own entry — the
/// old entry's extra fields go, the new flat entry lands, and neighbours
/// are untouched. The count of servers does not change.
#[test]
fn merge_replaces_only_own_server() {
    let existing = r#"{
        "mcpServers": {
            "memnoth": {"command": "old-binary", "headers": {"Authorization": "Bearer stale"}, "timeout": 5},
            "other": {"command": "node", "args": ["other.js"]}
        }
    }"#;

    let merged_text = merge(existing, "memnoth", &argv(&["memnoth", "mcp", "serve"]))
        .expect("replacing an existing server must succeed");
    let merged: Value = serde_json::from_str(&merged_text).expect("merged text parses");

    assert_eq!(merged["mcpServers"]["memnoth"], flat_entry());
    assert!(
        merged["mcpServers"]["memnoth"].get("headers").is_none(),
        "the replaced entry keeps nothing of its previous shape"
    );
    assert_eq!(
        merged["mcpServers"]["other"],
        json!({"command": "node", "args": ["other.js"]})
    );
    assert_eq!(merged["mcpServers"].as_object().unwrap().len(), 2);

    // The string model replaces only its own key, in sorted order.
    let pairs = vec![
        ("other".to_string(), "node other.js".to_string()),
        ("memnoth".to_string(), "old-binary --stale".to_string()),
    ];
    assert_eq!(
        merge_map(&pairs, "memnoth", &argv(&["memnoth", "mcp", "serve"])),
        vec![
            ("memnoth".to_string(), "memnoth mcp serve".to_string()),
            ("other".to_string(), "node other.js".to_string()),
        ]
    );
}

/// Empty existing text (and an empty object) starts a fresh settings
/// value holding exactly the one merged server.
#[test]
fn merge_empty_existing_works() {
    for existing in ["", "  \n", "{}"] {
        let merged_text = merge(existing, "memnoth", &argv(&["memnoth", "mcp", "serve"]))
            .expect("merge into empty existing must succeed");
        let merged: Value = serde_json::from_str(&merged_text).expect("merged text parses");
        assert_eq!(merged["mcpServers"]["memnoth"], flat_entry());
        assert_eq!(merged["mcpServers"].as_object().unwrap().len(), 1);
        assert_eq!(merged.as_object().unwrap().len(), 1);
    }

    assert_eq!(
        merge_map(&[], "memnoth", &argv(&["memnoth", "mcp", "serve"])),
        vec![("memnoth".to_string(), "memnoth mcp serve".to_string())]
    );

    // No `existing` field at all: the receipt still carries one server.
    let receipt = run(&json!({
        "server": "memnoth",
        "argv": ["memnoth", "mcp", "serve"],
    }))
    .expect("run with empty existing must produce a receipt");
    assert_eq!(receipt["merged"]["mcpServers"]["memnoth"], flat_entry());
    assert_eq!(receipt["servers"], json!(["memnoth"]));
    assert_eq!(receipt["counts"]["existing_servers"], json!(0));
    assert_eq!(receipt["counts"]["servers"], json!(1));
}
