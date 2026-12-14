//! Focused receipt tests for the neural-symbolic promotion gate (F82).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `neural_symbolic` is exported from the
//! library, this file can switch to `use memnoth::neural_symbolic::…`
//! without changing a test body. Every test reads the receipt returned by
//! `run`, because the receipt is the contract a caller actually sees —
//! and every test also checks the pure promotion gate behind it.

#[path = "../src/neural_symbolic.rs"]
mod neural_symbolic;

use neural_symbolic::{SCHEMA, ScoredEdge, promote, run};
use serde_json::{Value, json};

fn edge(from: &str, to: &str, score: f64, verified: bool) -> Value {
    json!({ "from": from, "to": to, "score": score, "verified": verified })
}

fn scored(from: &str, to: &str, score: f64, verified: bool) -> ScoredEdge {
    ScoredEdge {
        from: from.to_string(),
        to: to.to_string(),
        score,
        verified,
    }
}

/// A verified edge is promoted, at any score: verification, not the
/// proposer's confidence, is what earns a place in the graph.
#[test]
fn verified_edge_is_promoted() {
    let candidates = [scored("a", "b", 0.42, true)];
    assert_eq!(
        promote(&candidates),
        vec![("a".to_string(), "b".to_string())]
    );

    let receipt = run(&json!({ "edges": [edge("a", "b", 0.42, true)] }))
        .expect("a verified edge must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["promoted"], json!([{ "from": "a", "to": "b" }]));
    assert_eq!(receipt["blocked"], json!([]));
    assert_eq!(receipt["promoted_count"], json!(1));
    assert_eq!(receipt["blocked_count"], json!(0));
    assert_eq!(receipt["total"], json!(1));
    assert!(
        receipt["rule"]
            .as_str()
            .is_some_and(|text| text.contains("verified")),
        "the receipt must state the verification rule"
    );
}

/// An unverified edge is blocked no matter how high its score: the score
/// is reported for audit, but it never launders the edge into the graph.
#[test]
fn unverified_edge_blocked_despite_high_score() {
    let candidates = [scored("a", "b", 0.42, true), scored("c", "d", 0.99, false)];
    assert_eq!(
        promote(&candidates),
        vec![("a".to_string(), "b".to_string())]
    );

    let receipt = run(&json!({
        "edges": [edge("a", "b", 0.42, true), edge("c", "d", 0.99, false)]
    }))
    .expect("a mixed candidate set must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["promoted"], json!([{ "from": "a", "to": "b" }]));
    assert_eq!(receipt["promoted_count"], json!(1));
    assert_eq!(receipt["blocked_count"], json!(1));
    assert_eq!(receipt["total"], json!(2));

    let blocked = &receipt["blocked"][0];
    assert_eq!(blocked["from"], json!("c"));
    assert_eq!(blocked["to"], json!("d"));
    assert_eq!(blocked["verified"], json!(false));
    let score = blocked["score"]
        .as_f64()
        .expect("blocked edge keeps its score");
    assert!(
        (score - 0.99).abs() < 1e-12,
        "blocked score must stay auditable"
    );
    assert!(
        blocked["reason"]
            .as_str()
            .is_some_and(|text| text.contains("unverified")),
        "a blocked edge must say why it was blocked"
    );
}

/// With no verified edge in the set, nothing is promoted — not even a
/// candidate scored at the maximum.
#[test]
fn no_promotion_without_verification() {
    let candidates = [scored("a", "b", 1.0, false), scored("b", "c", 0.87, false)];
    assert!(promote(&candidates).is_empty());
    assert!(promote(&[]).is_empty());

    let receipt = run(&json!({
        "edges": [edge("a", "b", 1.0, false), edge("b", "c", 0.87, false)]
    }))
    .expect("an all-unverified candidate set must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["promoted"], json!([]));
    assert_eq!(receipt["promoted_count"], json!(0));
    assert_eq!(receipt["blocked_count"], json!(2));
    assert_eq!(receipt["total"], json!(2));
    for blocked in receipt["blocked"].as_array().expect("blocked is an array") {
        assert_eq!(blocked["verified"], json!(false));
        assert!(
            blocked["reason"]
                .as_str()
                .is_some_and(|text| text.contains("unverified")),
            "every blocked edge must say why it was blocked"
        );
    }
}
