//! Receipt tests for the HA-44 nested instruction chain core.
//!
//! The module is included by path so this suite compiles standalone, before
//! `src/lib.rs` exports it; once exported, the same bodies run against the
//! library's own copy with only the import line changed.
//!
//! Three receipt invariants are checked:
//!
//! 1. root-before-leaf order: documents sort by path depth, whatever order
//!    the caller supplied them in;
//! 2. nearer override wins with provenance: a deeper document's `key=value`
//!    replaces an ancestor's for the same key, and the winning entry names
//!    the nearer path — ancestor-only keys are kept, with their own path;
//! 3. over-cap truncation named: when the total body exceeds the cap, the
//!    receipt says so by name — truncated documents and dropped byte count
//!    — and the retained body never exceeds the cap.

#[path = "../src/nested_instructions.rs"]
mod nested_instructions;

use nested_instructions::{Doc, load, run};
use serde_json::json;

fn docs(pairs: &[(&str, &str)]) -> Vec<Doc> {
    pairs
        .iter()
        .map(|(path, body)| Doc {
            path: path.to_string(),
            body: body.to_string(),
        })
        .collect()
}

fn strings(value: &serde_json::Value) -> Vec<&str> {
    value
        .as_array()
        .expect("string list")
        .iter()
        .filter_map(|item| item.as_str())
        .collect()
}

/// Root-before-leaf order: input arrives deepest-first, and the loaded
/// order — in `load` and in the `run` receipt alike — is ancestor first,
/// numbered in sequence.
#[test]
fn root_before_leaf_order() {
    let chain = load(
        &docs(&[
            ("crates/foo/AGENTS.md", "leaf=1\n"),
            ("AGENTS.md", "root=1\n"),
            ("crates/AGENTS.md", "mid=1\n"),
        ]),
        1024,
    );
    let expected = ["AGENTS.md", "crates/AGENTS.md", "crates/foo/AGENTS.md"];
    assert_eq!(strings(&chain["order"]), expected);
    assert_eq!(strings(&chain["sources"]), expected);
    assert_eq!(chain["count"], 3);
    assert_eq!(chain["empty"], false);
    assert_eq!(chain["truncated"], false);
    assert_eq!(chain["truncation"], serde_json::Value::Null);

    let orders: Vec<u64> = chain["docs"]
        .as_array()
        .expect("doc receipts")
        .iter()
        .map(|doc| doc["order"].as_u64().expect("order"))
        .collect();
    assert_eq!(orders, [0, 1, 2]);
    let depths: Vec<u64> = chain["docs"]
        .as_array()
        .expect("doc receipts")
        .iter()
        .map(|doc| doc["depth"].as_u64().expect("depth"))
        .collect();
    assert_eq!(depths, [1, 2, 3]);

    let receipt = run(&json!({
        "cap_bytes": 1024,
        "docs": [
            {"path": "crates/foo/AGENTS.md", "body": "leaf=1\n"},
            {"path": "AGENTS.md", "body": "root=1\n"},
        ]
    }))
    .expect("run loads the chain");
    assert_eq!(
        strings(&receipt["sources"]),
        ["AGENTS.md", "crates/foo/AGENTS.md"]
    );
    assert_eq!(receipt["schema"].as_str(), Some("mn-nested-instructions/1"));
}

/// Nearer override wins with provenance: the leaf's value for a shared key
/// replaces the root's, the winning entry names the leaf path, and keys
/// that only an ancestor defined survive with the ancestor named.
#[test]
fn nearer_override_wins_with_provenance() {
    let chain = load(
        &docs(&[
            (
                "crates/foo/AGENTS.md",
                "# nearer rules\nmode=leaf\nleaf_only=yes\nprose without a key\n",
            ),
            ("AGENTS.md", "mode=root\nroot_only=kept\nshared=root\n"),
            ("crates/AGENTS.md", "shared=mid\n"),
        ]),
        1024,
    );
    assert_eq!(chain["values"]["mode"].as_str(), Some("leaf"));
    assert_eq!(
        chain["keys"]["mode"]["provenance"].as_str(),
        Some("crates/foo/AGENTS.md")
    );
    assert_eq!(chain["keys"]["mode"]["depth"].as_u64(), Some(3));
    assert_eq!(chain["values"]["leaf_only"].as_str(), Some("yes"));
    assert_eq!(
        chain["keys"]["leaf_only"]["provenance"].as_str(),
        Some("crates/foo/AGENTS.md")
    );

    // The middle document wins over the root, and is itself beaten by the
    // leaf where the leaf redefines the key.
    assert_eq!(chain["values"]["shared"].as_str(), Some("mid"));
    assert_eq!(
        chain["keys"]["shared"]["provenance"].as_str(),
        Some("crates/AGENTS.md")
    );
    assert_eq!(chain["values"]["root_only"].as_str(), Some("kept"));
    assert_eq!(
        chain["keys"]["root_only"]["provenance"].as_str(),
        Some("AGENTS.md")
    );
    assert_eq!(
        chain["keys"]["root_only"]["source"].as_str(),
        Some("AGENTS.md")
    );

    let receipt = run(&json!({
        "docs": [
            {"path": "crates/foo/AGENTS.md", "body": "mode=leaf\n"},
            {"path": "AGENTS.md", "body": "mode=root\nroot_only=kept\n"},
        ]
    }))
    .expect("run loads the chain");
    assert_eq!(receipt["values"]["mode"].as_str(), Some("leaf"));
    assert_eq!(
        receipt["keys"]["mode"]["provenance"].as_str(),
        Some("crates/foo/AGENTS.md")
    );
    assert_eq!(receipt["values"]["root_only"].as_str(), Some("kept"));
}

/// Over-cap truncation named: at a 27-byte cap the root body (20 bytes)
/// fits whole and the leaf contributes only its first complete line. The
/// receipt names the leaf as truncated, counts the dropped bytes, and the
/// retained body stays within the cap — the dropped leaf `b=` line is not
/// applied, while the retained leaf `a=` line still wins.
#[test]
fn over_cap_truncation_named() {
    let xs = "x".repeat(10);
    let ys = "y".repeat(10);
    let root_body = format!("a=root\nb={xs}\n");
    let leaf_body = format!("a=leaf\nb={ys}\n");
    assert_eq!(root_body.len(), 20);
    assert_eq!(leaf_body.len(), 20);

    let chain = load(
        &docs(&[
            ("crates/foo/AGENTS.md", &leaf_body),
            ("AGENTS.md", &root_body),
        ]),
        27,
    );
    assert_eq!(chain["cap_bytes"].as_u64(), Some(27));
    assert_eq!(chain["original_bytes"].as_u64(), Some(40));
    assert_eq!(chain["body_bytes"].as_u64(), Some(27));
    assert_eq!(chain["dropped_bytes"].as_u64(), Some(13));
    assert_eq!(chain["truncated"], true);
    let body = chain["body"].as_str().expect("combined body");
    assert_eq!(body.len(), 27, "retained body must stay within the cap");
    assert_eq!(strings(&chain["truncated_docs"]), ["crates/foo/AGENTS.md"]);

    let truncation = &chain["truncation"];
    assert_eq!(truncation["cap_bytes"].as_u64(), Some(27));
    assert_eq!(truncation["original_bytes"].as_u64(), Some(40));
    assert_eq!(truncation["dropped_bytes"].as_u64(), Some(13));
    assert_eq!(
        strings(&truncation["truncated_docs"]),
        ["crates/foo/AGENTS.md"]
    );
    assert!(
        truncation["note"]
            .as_str()
            .is_some_and(|note| note.contains("capped")),
        "the truncation note must name the cap instead of dropping silently"
    );

    let leaf = &chain["docs"][1];
    assert_eq!(leaf["path"].as_str(), Some("crates/foo/AGENTS.md"));
    assert_eq!(leaf["truncated"], true);
    assert_eq!(leaf["dropped_bytes"].as_u64(), Some(13));
    assert_eq!(leaf["body"].as_str(), Some("a=leaf\n"));

    assert_eq!(chain["values"]["a"].as_str(), Some("leaf"));
    assert_eq!(chain["values"]["b"].as_str(), Some(xs.as_str()));

    let receipt = run(&json!({
        "cap_bytes": 27,
        "docs": [
            {"path": "crates/foo/AGENTS.md", "body": leaf_body},
            {"path": "AGENTS.md", "body": root_body},
        ]
    }))
    .expect("run loads the chain");
    assert_eq!(receipt["truncated"], true);
    assert_eq!(
        strings(&receipt["truncation"]["truncated_docs"]),
        ["crates/foo/AGENTS.md"]
    );
    assert_eq!(receipt["values"]["a"].as_str(), Some("leaf"));
}
