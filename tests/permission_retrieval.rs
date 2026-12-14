//! F140: permission-aware retrieval — allowed docs reach both lists, denied
//! docs are absent from hits, embeddings and every count except
//! `excluded_count`, and an empty allowlist is an honest empty result.
//!
//! Each test reads the receipt returned by `retrieve`/`run`, because the
//! receipt is the contract a caller sees: a denied id must appear nowhere
//! in its serialised form, not merely be missing from one list.

#[path = "../src/permission_retrieval.rs"]
mod permission_retrieval;

use permission_retrieval::{Doc, SCHEMA, retrieve, run};
use serde_json::{Value, json};

fn doc(id: &str, owner: &str, embedding: &[f64]) -> Doc {
    Doc {
        id: id.to_string(),
        owner: owner.to_string(),
        embedding: embedding.to_vec(),
    }
}

fn ids(receipt: &Value, list: &str) -> Vec<String> {
    receipt[list]
        .as_array()
        .expect("receipt list is an array")
        .iter()
        .map(|entry| {
            entry["id"]
                .as_str()
                .expect("entry id is a string")
                .to_string()
        })
        .collect()
}

/// An allowed owner's doc is present in both `hits` and `embeddings`, with
/// its embedding intact, and the counts describe allowed docs only.
#[test]
fn allowed_present_in_hits_and_embeddings() {
    let docs = vec![
        doc("doc-a", "alice", &[0.1, 0.2]),
        doc("doc-b", "bob", &[0.3, 0.4]),
        doc("doc-c", "alice", &[0.5]),
    ];
    let receipt = retrieve(&docs, &["alice".to_string()]);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["ok"], json!(true));
    assert_eq!(receipt["status"], json!("ok"));
    assert_eq!(receipt["empty"], json!(false));
    assert_eq!(receipt["hit_count"], json!(2));
    assert_eq!(receipt["embedding_count"], json!(2));
    assert_eq!(receipt["excluded_count"], json!(1));

    assert_eq!(ids(&receipt, "hits"), ["doc-a", "doc-c"]);
    assert_eq!(ids(&receipt, "embeddings"), ["doc-a", "doc-c"]);
    assert_eq!(receipt["hits"][0]["owner"], json!("alice"));
    assert_eq!(receipt["hits"][0]["embedding"], json!([0.1, 0.2]));
    assert_eq!(receipt["embeddings"][0]["embedding"], json!([0.1, 0.2]));
    assert_eq!(receipt["hits"][1]["embedding"], json!([0.5]));
    assert_eq!(receipt["embeddings"][1]["embedding"], json!([0.5]));

    // The same receipt through `run`, parsed from JSON docs.
    let via_run = run(&json!({
        "docs": [
            { "id": "doc-a", "owner": "alice", "embedding": [0.1, 0.2] },
            { "id": "doc-b", "owner": "bob", "embedding": [0.3, 0.4] },
            { "id": "doc-c", "owner": "alice", "embedding": [0.5] },
        ],
        "allowed_owners": ["alice"],
    }))
    .expect("well-formed docs must run");
    assert_eq!(via_run, receipt);
}

/// A denied doc is absent from both lists and its id leaks nowhere: not in
/// the serialised receipt, not as an owner, not as an embedding value, and
/// in no count other than `excluded_count`.
#[test]
fn denied_absent_from_both_lists_and_ids_not_leaked() {
    let docs = vec![
        doc("doc-allowed", "alice", &[1.0, 2.0]),
        doc("doc-secret-denied", "mallory", &[9.9, 8.8]),
        doc("doc-eve-secret", "eve", &[7.7]),
    ];
    let receipt = retrieve(&docs, &["alice".to_string()]);

    assert_eq!(ids(&receipt, "hits"), ["doc-allowed"]);
    assert_eq!(ids(&receipt, "embeddings"), ["doc-allowed"]);
    assert_eq!(receipt["hit_count"], json!(1));
    assert_eq!(receipt["embedding_count"], json!(1));
    assert_eq!(receipt["excluded_count"], json!(2));

    let wire = receipt.to_string();
    for leaked in [
        "doc-secret-denied",
        "doc-eve-secret",
        "\"mallory\"",
        "\"eve\"",
        "9.9",
        "8.8",
        "7.7",
    ] {
        assert!(!wire.contains(leaked), "denied detail {leaked:?} leaked");
    }

    // The JSON entry point partitions identically and leaks nothing either.
    let via_run = run(&json!({
        "docs": [
            { "id": "doc-allowed", "owner": "alice", "embedding": [1.0, 2.0] },
            { "id": "doc-secret-denied", "owner": "mallory", "embedding": [9.9, 8.8] },
            { "id": "doc-eve-secret", "owner": "eve", "embedding": [7.7] },
        ],
        "allowed_owners": ["alice"],
    }))
    .expect("well-formed docs must run");
    assert_eq!(via_run, receipt);
    assert!(!via_run.to_string().contains("doc-secret-denied"));
}

/// An empty allowlist allows nobody: the result is honestly empty — no
/// hits, no embeddings, zero counts for both — while every offered doc is
/// accounted for only in `excluded_count`. Nothing is fabricated and no
/// denied id is named.
#[test]
fn empty_allowed_is_honest_empty() {
    let docs = vec![
        doc("doc-a", "alice", &[0.1]),
        doc("doc-b", "bob", &[0.2, 0.3]),
    ];
    let receipt = retrieve(&docs, &[]);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("empty"));
    assert_eq!(receipt["empty"], json!(true));
    assert_eq!(receipt["hits"], json!([]));
    assert_eq!(receipt["embeddings"], json!([]));
    assert_eq!(receipt["hit_count"], json!(0));
    assert_eq!(receipt["embedding_count"], json!(0));
    assert_eq!(receipt["excluded_count"], json!(2));

    let wire = receipt.to_string();
    assert!(
        !wire.contains("doc-a"),
        "denied id leaked into empty receipt"
    );
    assert!(
        !wire.contains("doc-b"),
        "denied id leaked into empty receipt"
    );

    // An explicit empty allowlist and an omitted one both allow nobody.
    let explicit = run(&json!({
        "docs": [
            { "id": "doc-a", "owner": "alice", "embedding": [0.1] },
            { "id": "doc-b", "owner": "bob", "embedding": [0.2, 0.3] },
        ],
        "allowed_owners": [],
    }))
    .expect("an empty allowlist is an honest empty result, not an error");
    assert_eq!(explicit, receipt);

    let omitted = run(&json!({
        "docs": [
            { "id": "doc-a", "owner": "alice", "embedding": [0.1] },
            { "id": "doc-b", "owner": "bob", "embedding": [0.2, 0.3] },
        ],
    }))
    .expect("an omitted allowlist allows nobody rather than everybody");
    assert_eq!(omitted, receipt);
}
