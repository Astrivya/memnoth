//! F06 receipts: identical content folds with every origin named, distinct
//! proposals survive untouched, and merging never auto-approves anything.
//!
//! The module is included by path so these tests run without any change to
//! the library's module list. Integrating it into the binary only adds a
//! `pub mod` line in `src/lib.rs`; the tests keep compiling either way.

#[path = "../src/shared_dreaming_fleet.rs"]
mod shared_dreaming_fleet;

use serde_json::json;
use shared_dreaming_fleet::{DreamProposal, SCHEMA, merge, run};

fn proposal(id: &str, content: &str, origin: &str) -> DreamProposal {
    DreamProposal {
        id: id.to_string(),
        content: content.to_string(),
        origin: origin.to_string(),
    }
}

#[test]
fn duplicate_content_merges_with_both_origins_named() {
    let proposals = vec![
        proposal("dream/0001", "a shelved shared reflection", "alice"),
        proposal("dream/0002", "a shelved shared reflection", "bob"),
    ];

    let receipt = merge(&proposals);

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["action"], "merge");
    assert_eq!(receipt["input_count"], 2);
    assert_eq!(
        receipt["count"], 1,
        "identical content folds into one entry"
    );
    assert_eq!(receipt["duplicates_merged"], 1);
    let rows = receipt["proposals"].as_array().expect("proposals array");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0]["id"], "dream/0001",
        "the first arrival names the entry"
    );
    assert_eq!(rows[0]["content"], "a shelved shared reflection");
    assert_eq!(
        rows[0]["ids"],
        json!(["dream/0001", "dream/0002"]),
        "both contributing ids survive the fold"
    );
    assert_eq!(
        rows[0]["origins"],
        json!(["alice", "bob"]),
        "both origins are named on the merged entry"
    );
    assert_eq!(
        rows[0]["provenance"],
        json!([
            {"id": "dream/0001", "origin": "alice"},
            {"id": "dream/0002", "origin": "bob"},
        ]),
        "provenance keeps one row per contributing proposal"
    );
    assert_eq!(
        receipt
            .to_string()
            .matches("a shelved shared reflection")
            .count(),
        1,
        "the shared content appears once, not once per origin"
    );
}

#[test]
fn distinct_proposals_are_preserved() {
    let receipt = run(&json!({
        "action": "merge",
        "proposals": [
            {"id": "dream/0001", "content": "first reflection", "origin": "alice"},
            {"id": "dream/0002", "content": "second reflection", "origin": "bob"},
            {"id": "dream/0003", "content": "third reflection", "origin": "carol"},
        ],
    }))
    .expect("merge receipt");

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["input_count"], 3);
    assert_eq!(receipt["count"], 3, "nothing distinct is folded away");
    assert_eq!(receipt["duplicates_merged"], 0);
    let rows = receipt["proposals"].as_array().expect("proposals array");
    let contents: Vec<&str> = rows
        .iter()
        .map(|row| row["content"].as_str().expect("content string"))
        .collect();
    assert_eq!(
        contents,
        ["first reflection", "second reflection", "third reflection"],
        "distinct proposals keep their content and arrival order"
    );
    for (row, origin) in rows.iter().zip(["alice", "bob", "carol"]) {
        assert_eq!(row["origins"], json!([origin]));
        assert_eq!(row["provenance"][0]["origin"], origin);
    }
}

#[test]
fn nothing_is_auto_approved() {
    let proposals = vec![
        proposal("dream/0001", "shared reflection", "alice"),
        proposal("dream/0002", "shared reflection", "bob"),
        proposal("dream/0003", "a different reflection", "carol"),
    ];
    let merged = merge(&proposals);
    let rows = merged["proposals"].as_array().expect("proposals array");
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(
            row["status"], "Proposed",
            "a merge leaves every entry proposed"
        );
        assert_eq!(row["approved"], false, "a merge never opens the gate");
    }
    assert_eq!(merged["status"], "Proposed");
    assert_eq!(merged["auto_approved"], false);

    // Approval-shaped input is not carried over: even a row that claims to
    // be approved arrives merged and still unapproved.
    let receipt = run(&json!({
        "proposals": [
            {
                "id": "dream/0001",
                "content": "shared reflection",
                "origin": "alice",
                "status": "Approved",
                "approved": true,
            },
            {
                "id": "dream/0002",
                "content": "shared reflection",
                "origin": "bob",
                "status": "Approved",
                "approved": true,
            },
        ],
    }))
    .expect("merge receipt");
    assert_eq!(receipt["auto_approved"], false);
    let rows = receipt["proposals"].as_array().expect("proposals array");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["status"], "Proposed");
    assert_eq!(rows[0]["approved"], false);
    assert!(
        !receipt.to_string().contains("\"Approved\""),
        "no input approval claim survives into the receipt"
    );
}
