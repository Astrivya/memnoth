//! Focused receipt tests for the planted-corruption fixture core (P0-15).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `corruption_fixture` is exported from the
//! library, this file can switch to `use memnoth::corruption_fixture::…`
//! without changing a test body. Every test reads the receipt returned
//! by `run`, because the receipt is the contract a caller actually sees:
//! no placeholder edge may appear in an answer, and a graph carrying one
//! must be reported by name instead of answered from.

#[path = "../src/corruption_fixture.rs"]
mod corruption_fixture;

use corruption_fixture::{
    Edge, PLACEHOLDER_KIND, PLANTED_FROM, PLANTED_TO, SCHEMA, answers_clean, detect, plant, run,
};
use serde_json::{Value, json};

fn real_edges() -> Vec<Edge> {
    vec![
        Edge::new("parser", "ast", "contains"),
        Edge::new("ast", "indexer", "feeds"),
    ]
}

fn args(edges: &[Edge], plant: bool) -> Value {
    json!({
        "edges": edges
            .iter()
            .map(|edge| json!({
                "from": edge.from,
                "to": edge.to,
                "kind": edge.kind,
            }))
            .collect::<Vec<_>>(),
        "plant": plant,
    })
}

/// A planted placeholder edge is detected by name: the receipt names its
/// endpoints, and the graph no longer answers clean.
#[test]
fn planted_placeholder_detected_by_name() {
    let clean = real_edges();
    assert!(answers_clean(&clean));

    let corrupted = plant(&clean);
    assert_eq!(
        corrupted.len(),
        clean.len() + 1,
        "plant adds exactly one row"
    );
    assert_eq!(clean.len(), 2, "plant must not mutate its input");
    let found = detect(&corrupted);
    assert_eq!(
        found,
        vec![Edge {
            from: PLANTED_FROM.to_string(),
            to: PLANTED_TO.to_string(),
            kind: PLACEHOLDER_KIND.to_string(),
        }]
    );
    assert!(!answers_clean(&corrupted));

    let receipt = run(&args(&clean, true)).expect("planted graph must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["planted"], json!(true));
    assert_eq!(receipt["edge_count"], json!(3));
    assert_eq!(receipt["detected_count"], json!(1));
    assert_eq!(receipt["detected"][0]["from"], json!(PLANTED_FROM));
    assert_eq!(receipt["detected"][0]["to"], json!(PLANTED_TO));
    assert_eq!(receipt["detected"][0]["kind"], json!(PLACEHOLDER_KIND));
    assert_eq!(receipt["answers_clean"], json!(false));
}

/// A graph with no placeholder edge answers clean: nothing detected and
/// the receipt says so.
#[test]
fn clean_graph_answers_clean() {
    let clean = real_edges();
    assert!(detect(&clean).is_empty());
    assert!(answers_clean(&clean));

    let receipt = run(&args(&clean, false)).expect("clean graph must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["planted"], json!(false));
    assert_eq!(receipt["edge_count"], json!(2));
    assert_eq!(receipt["detected_count"], json!(0));
    assert_eq!(receipt["detected"], json!([]));
    assert_eq!(receipt["answers_clean"], json!(true));
}

/// In a mixed graph only the placeholder row is named: real edges are
/// never reported as corruption, wherever the planted row sits.
#[test]
fn mixed_graph_names_only_placeholder_row() {
    let mut mixed = real_edges();
    mixed.insert(
        1,
        Edge {
            from: "ghost-source".to_string(),
            to: "ghost-target".to_string(),
            kind: PLACEHOLDER_KIND.to_string(),
        },
    );
    mixed.push(Edge::new("indexer", "store", "writes"));

    let found = detect(&mixed);
    assert_eq!(
        found,
        vec![Edge {
            from: "ghost-source".to_string(),
            to: "ghost-target".to_string(),
            kind: PLACEHOLDER_KIND.to_string(),
        }],
        "only the placeholder row may be detected"
    );
    assert!(!answers_clean(&mixed));

    let receipt = run(&args(&mixed, false)).expect("mixed graph must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["edge_count"], json!(4));
    assert_eq!(receipt["detected_count"], json!(1));
    assert_eq!(receipt["detected"][0]["from"], json!("ghost-source"));
    assert_eq!(receipt["detected"][0]["to"], json!("ghost-target"));
    assert_eq!(receipt["detected"][0]["kind"], json!(PLACEHOLDER_KIND));
    assert_eq!(receipt["answers_clean"], json!(false));
}
