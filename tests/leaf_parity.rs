//! HA-01 — receipt checks for clap-leaf to registry-row parity.
//!
//! The module is included by path so these tests grade the same pure core the
//! CLI will dispatch to once `src/leaf_parity.rs` is declared in `lib.rs`. No
//! I/O, no network — only leaf names, row names, and the parity receipt they
//! produce. Every test reads the receipt, because the receipt is the contract
//! a caller sees.

#[path = "../src/leaf_parity.rs"]
mod leaf_parity;

use leaf_parity::{SCHEMA, check, run};
use serde_json::json;

fn names(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

/// When every leaf has a row and every row has a leaf, the receipt is clean:
/// no missing row and no phantom row, regardless of input order.
#[test]
fn exact_match_is_clean() {
    let leaves = names(&["kg status", "vault backup", "session start"]);
    let rows = names(&["session start", "kg status", "vault backup"]);

    let receipt = run(&json!({
        "leaves": ["kg status", "vault backup", "session start"],
        "rows": ["session start", "kg status", "vault backup"]
    }))
    .expect("matching leaves and rows must produce a receipt");

    assert_eq!(receipt, check(&leaves, &rows));
    assert_eq!(receipt["kind"], "leaf_parity");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], "clean");
    assert_eq!(receipt["clean"], true);
    assert_eq!(receipt["ok"], true);
    assert_eq!(receipt["total_leaves"], 3);
    assert_eq!(receipt["total_rows"], 3);
    assert_eq!(receipt["matched"], 3);
    assert_eq!(receipt["missing_row"], json!([]));
    assert_eq!(receipt["phantom_row"], json!([]));
    assert_eq!(receipt["missing_rows"], json!([]));
    assert_eq!(receipt["phantom_rows"], json!([]));
}

/// A leaf no registry row covers is named in `missing_row`, sorted, so a verb
/// added to clap without a row cannot ship undetected.
#[test]
fn missing_row_is_named() {
    let leaves = names(&["kg status", "kg index", "auth login"]);
    let rows = names(&["kg status"]);

    let receipt = check(&leaves, &rows);

    assert_eq!(receipt["status"], "mismatch");
    assert_eq!(receipt["clean"], false);
    assert_eq!(receipt["ok"], false);
    assert_eq!(receipt["total_leaves"], 3);
    assert_eq!(receipt["total_rows"], 1);
    assert_eq!(receipt["matched"], 1);
    assert_eq!(receipt["missing_row"], json!(["auth login", "kg index"]));
    assert_eq!(receipt["missing_rows"], json!(["auth login", "kg index"]));
    assert_eq!(receipt["missing_count"], 2);
    assert_eq!(receipt["phantom_row"], json!([]));
    assert_eq!(receipt["phantom_count"], 0);
}

/// A registry row no leaf backs is named in `phantom_row`, sorted, so a row
/// for a verb clap cannot parse cannot describe a product that is not there.
#[test]
fn phantom_row_is_named() {
    let receipt = run(&json!({
        "leaves": ["kg status", "vault backup"],
        "rows": ["vault backup", "doctor deep", "kg status"]
    }))
    .expect("a phantom row must still produce a receipt");

    assert_eq!(receipt["status"], "mismatch");
    assert_eq!(receipt["clean"], false);
    assert_eq!(receipt["ok"], false);
    assert_eq!(receipt["total_leaves"], 2);
    assert_eq!(receipt["total_rows"], 3);
    assert_eq!(receipt["matched"], 2);
    assert_eq!(receipt["missing_row"], json!([]));
    assert_eq!(receipt["missing_count"], 0);
    assert_eq!(receipt["phantom_row"], json!(["doctor deep"]));
    assert_eq!(receipt["phantom_rows"], json!(["doctor deep"]));
    assert_eq!(receipt["phantom_count"], 1);
}
