//! F11 — receipt tests for the self-healing graph healer.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified.

// Only the healing path is exercised here; the JSON renderer is compiled too
// so it stays checked, but allow dead code for what a test does not call.
#[allow(dead_code)]
#[path = "../src/self_healing_graph.rs"]
mod self_healing_graph;

use self_healing_graph::{Edge, Value, heal, is_llm_suggestion, run};

/// Build one `(source, target, tier)` triple.
fn edge(source: &str, target: &str, tier: &str) -> Edge {
    (source.to_owned(), target.to_owned(), tier.to_owned())
}

/// Wrap triples as the `edges` array `run` reads.
fn args_with(edges: &[Edge]) -> Value {
    Value::Obj(vec![(
        "edges".to_owned(),
        Value::Arr(
            edges
                .iter()
                .map(|(source, target, tier)| {
                    Value::Arr(vec![
                        Value::Str(source.clone()),
                        Value::Str(target.clone()),
                        Value::Str(tier.clone()),
                    ])
                })
                .collect(),
        ),
    )])
}

fn field<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing '{key}'"))
}

fn count(receipt: &Value, key: &str) -> u64 {
    field(receipt, key)
        .as_u64()
        .unwrap_or_else(|| panic!("receipt '{key}' is not a number"))
}

/// A fabricated placeholder edge is removed, and the receipt says so.
#[test]
fn placeholder_edge_is_removed() {
    let edges = [edge("a", "b", "placeholder")];
    assert!(heal(&edges).is_empty(), "a placeholder is not an edge");

    let receipt = run(&args_with(&edges)).expect("heal succeeds");
    assert_eq!(count(&receipt, "offered"), 1);
    assert_eq!(count(&receipt, "kept"), 0);
    assert_eq!(count(&receipt, "removed"), 1);
    assert!(
        field(&receipt, "edges")
            .as_array()
            .expect("receipt 'edges' is an array")
            .is_empty()
    );
}

/// A real edge is kept verbatim: same source, target and tier.
#[test]
fn real_edge_is_kept() {
    let edges = [edge("a", "b", "tree-sitter"), edge("c", "d", "lexical")];
    assert_eq!(heal(&edges), edges, "healing must not rewrite a real edge");

    let receipt = run(&args_with(&edges)).expect("heal succeeds");
    assert_eq!(count(&receipt, "offered"), 2);
    assert_eq!(count(&receipt, "kept"), 2);
    assert_eq!(count(&receipt, "removed"), 0);
    let out = field(&receipt, "edges")
        .as_array()
        .expect("receipt 'edges' is an array");
    assert_eq!(out.len(), 2);
    let first = out[0].as_array().expect("first edge is an array");
    assert_eq!(first[0].as_str(), Some("a"));
    assert_eq!(first[1].as_str(), Some("b"));
    assert_eq!(first[2].as_str(), Some("tree-sitter"), "tier not upgraded");
}

/// Healing invents nothing: output is a subset of input and no model edge is authored.
#[test]
fn no_edge_is_invented() {
    let edges = [
        edge("a", "b", "tree-sitter"),
        edge("a", "c", "placeholder"),
        edge("a", "d", "llm-suggestion"),
    ];
    let healed = heal(&edges);

    // Every row returned was handed in; a model suggestion is never promoted.
    for row in &healed {
        assert!(edges.contains(row), "invented edge {row:?}");
    }
    assert!(
        healed.iter().all(|(_, _, tier)| !is_llm_suggestion(tier)),
        "a model suggestion became an edge"
    );

    let receipt = run(&args_with(&edges)).expect("heal succeeds");
    assert_eq!(count(&receipt, "offered"), 3);
    assert_eq!(count(&receipt, "kept"), 1);
    assert_eq!(count(&receipt, "removed"), 2);
    assert_eq!(count(&receipt, "llm_edges_authored"), 0);
    assert_eq!(count(&receipt, "invented"), 0);
    assert!(
        matches!(field(&receipt, "tier_upgraded"), Value::Bool(false)),
        "tier must not be upgraded by healing"
    );
}
