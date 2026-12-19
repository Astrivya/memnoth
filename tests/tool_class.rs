//! HA-41: one tool-class table decides read / write / destructive, and a
//! destructive tool is unreachable without elevation.
//!
//! Each test reads the receipt returned by `classify`/`reachable`/`run`,
//! because the receipt is the contract a caller sees: a destructive tool
//! classifies as `destructive` (never as a plain write), an unknown tool
//! fails closed to `write` (never a read), and a destructive class is
//! unreachable until the caller is elevated.

#[path = "../src/tool_class.rs"]
mod tool_class;

use serde_json::json;
use tool_class::{DESTRUCTIVE, READ, SCHEMA, WRITE, classify, reachable, run};

/// Destructive names are classified `destructive` — listed rows and
/// unlisted variants of the delete/remove/drop/forget/purge shapes alike —
/// while read and write names keep their own classes.
#[test]
fn destructive_tools_are_classified_destructive() {
    for tool in [
        "delete",
        "delete_file",
        "remove_file",
        "drop_table",
        "forget_file",
        "purge_file",
    ] {
        assert_eq!(classify(tool), DESTRUCTIVE, "tool {tool:?}");
    }
    // Unlisted variants of a destructive shape escalate the same way.
    for tool in ["delete_entry", "remove_entry", "purge_cache"] {
        assert_eq!(classify(tool), DESTRUCTIVE, "tool {tool:?}");
    }
    assert_eq!(classify("read_file"), READ);
    assert_eq!(classify("get_diagnostics"), READ);
    assert_eq!(classify("write_file"), WRITE);

    let receipt = run(&json!({ "tool": "delete_file" })).expect("destructive tool must run");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["tool"], json!("delete_file"));
    assert_eq!(receipt["classification"], json!(DESTRUCTIVE));
    assert_eq!(receipt["class"], json!(DESTRUCTIVE));
    assert_eq!(receipt["known"], json!(true));
    assert_eq!(receipt["destructive"], json!(true));
    assert_eq!(receipt["ok"], json!(true));
}

/// An unknown tool fails closed to `write` — never classified `read` — and
/// its receipt says the table does not know it.
#[test]
fn unknown_tools_fail_closed_never_read() {
    for unknown in ["mystery_tool", "", "frobnicate", "read_mystery"] {
        let class = classify(unknown);
        assert_eq!(class, WRITE, "unknown tool {unknown:?}");
        assert_ne!(class, READ, "unknown tool {unknown:?} must never be read");

        let receipt = run(&json!({ "tool": unknown })).expect("unknown tool must still receipt");
        assert_eq!(receipt["schema"], json!(SCHEMA), "tool {unknown:?}");
        assert_eq!(receipt["classification"], json!(WRITE), "tool {unknown:?}");
        assert_eq!(receipt["class"], json!(WRITE), "tool {unknown:?}");
        assert_eq!(receipt["known"], json!(false), "tool {unknown:?}");
        assert_eq!(receipt["destructive"], json!(false), "tool {unknown:?}");
    }
}

/// A destructive class is unreachable without elevation and reachable with
/// it; read and write classes need no elevation. The batch receipt counts
/// the destructive row it was handed instead of reporting zero.
#[test]
fn destructive_tools_are_unreachable_without_elevation() {
    assert!(!reachable(DESTRUCTIVE, false));
    assert!(reachable(DESTRUCTIVE, true));
    assert!(reachable(READ, false));
    assert!(reachable(WRITE, false));

    let receipt = run(&json!({ "tool": "delete_file" })).expect("destructive tool must run");
    assert_eq!(receipt["classification"], json!(DESTRUCTIVE));
    assert_eq!(receipt["elevated"], json!(false));
    assert_eq!(receipt["reachable"], json!(false));

    let elevated_receipt = run(&json!({ "tool": "delete_file", "elevated": true }))
        .expect("elevated destructive tool must run");
    assert_eq!(elevated_receipt["classification"], json!(DESTRUCTIVE));
    assert_eq!(elevated_receipt["elevated"], json!(true));
    assert_eq!(elevated_receipt["reachable"], json!(true));

    let batch_receipt = run(&json!({
        "tools": ["read_file", "write_file", "delete_file"],
        "elevated": false,
    }))
    .expect("batch must run");
    assert_eq!(batch_receipt["schema"], json!(SCHEMA));
    assert_eq!(batch_receipt["total"], json!(3));
    assert_eq!(batch_receipt["read_count"], json!(1));
    assert_eq!(batch_receipt["write_count"], json!(1));
    assert_eq!(batch_receipt["destructive_count"], json!(1));
    assert_eq!(batch_receipt["unreachable_count"], json!(1));
    assert_eq!(
        batch_receipt["rows"][2]["classification"],
        json!(DESTRUCTIVE)
    );
    assert_eq!(batch_receipt["rows"][2]["reachable"], json!(false));
}
