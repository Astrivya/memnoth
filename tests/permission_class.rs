//! HA-22: one classification table decides behaviour, and the audit screen
//! is checked against that same table.
//!
//! Each test reads the receipt returned by `classify`/`screen`/`run`, because
//! the receipt is the contract a caller sees: a known read tool classifies as
//! `read`, a known write tool (and every unknown tool) classifies as `write`,
//! and a screen row whose label disagrees with the classification is flagged
//! by tool name.

#[path = "../src/permission_class.rs"]
mod permission_class;

use permission_class::{READ, SCHEMA, WRITE, classify, run, screen};
use serde_json::{Value, json};

fn row(tool: &str, label: &str) -> (String, String) {
    (tool.to_string(), label.to_string())
}

fn rows_from_receipt(receipt: &Value) -> &Vec<Value> {
    receipt["rows"]
        .as_array()
        .expect("receipt rows are an array")
}

/// A known read tool is classified `read`, by `classify` and by `run` alike.
#[test]
fn read_tool_is_classified_read() {
    assert_eq!(classify("read_file"), READ);
    assert_eq!(classify("READ_FILE"), READ);

    let receipt = run(&json!({ "tool": "read_file" })).expect("read tool must run");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["tool"], json!("read_file"));
    assert_eq!(receipt["classification"], json!(READ));
    assert_eq!(receipt["class"], json!(READ));
    assert_eq!(receipt["known"], json!(true));
    assert_eq!(receipt["ok"], json!(true));

    // A screen that labels the read tool "read" agrees and flags nothing.
    let audited = screen(&[row("read_file", "read")]);
    assert_eq!(audited["ok"], json!(true));
    assert_eq!(audited["status"], json!("ok"));
    assert_eq!(audited["mismatch_count"], json!(0));
    assert_eq!(audited["flagged"], json!([]));
    let rows = rows_from_receipt(&audited);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["tool"], json!("read_file"));
    assert_eq!(rows[0]["classification"], json!(READ));
    assert_eq!(rows[0]["match"], json!(true));
    assert_eq!(rows[0]["flagged"], json!(false));
}

/// A known write tool is classified `write`, and an unknown tool fails closed
/// to `write` rather than ever being under-classified as a read.
#[test]
fn write_and_unknown_tools_are_classified_write() {
    assert_eq!(classify("write_file"), WRITE);
    assert_eq!(classify("delete_file"), WRITE);

    let receipt = run(&json!({ "tool": "write_file" })).expect("write tool must run");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["tool"], json!("write_file"));
    assert_eq!(receipt["classification"], json!(WRITE));
    assert_eq!(receipt["known"], json!(true));

    // Unknown names are writes the stricter path must approve, never reads.
    for unknown in ["unknown_tool", "", "read_write_file"] {
        assert_eq!(classify(unknown), WRITE, "unknown tool {unknown:?}");
        let receipt = run(&json!({ "tool": unknown })).expect("unknown tool must still receipt");
        assert_eq!(receipt["classification"], json!(WRITE), "tool {unknown:?}");
        assert_eq!(receipt["known"], json!(false), "tool {unknown:?}");
    }
}

/// A screen row whose label disagrees with `classify` is flagged by name, so
/// the display cannot claim "read" for a tool that writes.
#[test]
fn mismatched_screen_label_is_flagged_by_name() {
    let rows = vec![
        row("read_file", "read"),
        row("write_file", "read"),
        row("delete_file", "write"),
    ];
    let receipt = screen(&rows);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["status"], json!("mismatch"));
    assert_eq!(receipt["total"], json!(3));
    assert_eq!(receipt["mismatch_count"], json!(1));
    assert_eq!(receipt["flagged_count"], json!(1));
    assert_eq!(receipt["flagged"], json!(["write_file"]));

    let detail = rows_from_receipt(&receipt);
    assert_eq!(detail.len(), 3);
    assert_eq!(detail[0]["tool"], json!("read_file"));
    assert_eq!(detail[0]["flagged"], json!(false));
    assert_eq!(detail[1]["tool"], json!("write_file"));
    assert_eq!(detail[1]["screen_label"], json!("read"));
    assert_eq!(detail[1]["classification"], json!(WRITE));
    assert_eq!(detail[1]["expected"], json!(WRITE));
    assert_eq!(detail[1]["match"], json!(false));
    assert_eq!(detail[1]["flagged"], json!(true));
    assert_eq!(detail[2]["tool"], json!("delete_file"));
    assert_eq!(detail[2]["flagged"], json!(false));
    assert_eq!(
        receipt["mismatches"][0]["tool"],
        json!("write_file"),
        "the mismatch list names the offending tool"
    );

    // The same audit through `run` returns the same receipt.
    let via_run = run(&json!({
        "rows": [
            ["read_file", "read"],
            ["write_file", "read"],
            ["delete_file", "write"],
        ],
    }))
    .expect("screen audit must run");
    assert_eq!(via_run, receipt);
}
