//! Wave-6 P0-15 — planted-placeholder fixture: a checker, not a full corruption-detection proof.
//! Planted-corruption fixture core (P0-15).
//!
//! A test fixture that proves the answer path carries **no placeholder
//! edges**: [`plant`] injects one fabricated edge of kind `placeholder`
//! into a graph, [`detect`] returns only those edges — named by their
//! `from`/`to` endpoints — and [`answers_clean`] is true exactly when no
//! placeholder edge is present. A graph that fails [`answers_clean`]
//! must never be answered from.
//!
//! `plant` exists for fixture purposes **only in tests**. It fabricated
//! the very edge the detector then has to find, so a green detector is
//! meaningless unless the planted row is caught by name.
//!
//! Both sides read the one [`PLACEHOLDER_KIND`] constant instead of each
//! spelling the literal, so the planter and the detector cannot drift
//! apart: if the kind is ever renamed, both move together and a stale
//! definition on one side cannot silently disagree with the other.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-corruption-fixture/1";

/// The one kind spelling shared by [`plant`] and [`detect`].
pub const PLACEHOLDER_KIND: &str = "placeholder";

/// `from` endpoint of the fabricated edge [`plant`] injects.
pub const PLANTED_FROM: &str = "__planted_placeholder_from__";

/// `to` endpoint of the fabricated edge [`plant`] injects.
pub const PLANTED_TO: &str = "__planted_placeholder_to__";

/// A directed graph edge, named by its endpoints and its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub kind: String,
}

impl Edge {
    /// A real (non-fixture) edge.
    pub fn new(from: impl Into<String>, to: impl Into<String>, kind: impl Into<String>) -> Self {
        Edge {
            from: from.into(),
            to: to.into(),
            kind: kind.into(),
        }
    }

    /// The fabricated placeholder edge [`plant`] injects.
    fn planted() -> Self {
        Edge {
            from: PLANTED_FROM.to_string(),
            to: PLANTED_TO.to_string(),
            kind: PLACEHOLDER_KIND.to_string(),
        }
    }
}

/// Return a copy of `edges` with one fabricated placeholder edge appended.
///
/// Fixture purposes only, in tests: this is the corruption the detector
/// must catch. The input slice is never mutated.
pub fn plant(edges: &[Edge]) -> Vec<Edge> {
    let mut planted = edges.to_vec();
    planted.push(Edge::planted());
    planted
}

/// Return only the placeholder edges in `edges`, endpoints intact.
///
/// The match is exact and case-sensitive against [`PLACEHOLDER_KIND`],
/// the same constant [`plant`] writes, so the two sides agree by
/// construction. Non-placeholder edges are never returned.
pub fn detect(edges: &[Edge]) -> Vec<Edge> {
    edges
        .iter()
        .filter(|edge| edge.kind == PLACEHOLDER_KIND)
        .cloned()
        .collect()
}

/// True exactly when no placeholder edge is present in `edges`.
///
/// A graph for which this is false carries a fabricated row and must
/// not be answered from.
pub fn answers_clean(edges: &[Edge]) -> bool {
    detect(edges).is_empty()
}

/// Read the `edges` array from the arguments object.
///
/// Every row must be an object with string `from`, `to` and `kind`
/// fields; anything else is an error, so a malformed graph can never
/// be reported as clean.
fn parse_edges(args: &Value) -> Result<Vec<Edge>> {
    let rows = args
        .get("edges")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'edges' array"))?;
    rows.iter()
        .map(|row| {
            let field = |name: &str| {
                row.get(name)
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("edge row missing string '{name}'"))
            };
            Ok(Edge {
                from: field("from")?.to_string(),
                to: field("to")?.to_string(),
                kind: field("kind")?.to_string(),
            })
        })
        .collect()
}

/// CLI-shaped entry point: read `edges` from a JSON object (optionally
/// planting one placeholder edge first when `plant` is true) and return
/// the fixture receipt naming every detected placeholder edge.
///
/// The receipt reports `answers_clean`; a false value means the graph
/// carries a fabricated row and must not be answered from.
pub fn run(args: &Value) -> Result<Value> {
    let edges = parse_edges(args)?;
    let planted = args.get("plant").and_then(Value::as_bool).unwrap_or(false);
    let edges = if planted { plant(&edges) } else { edges };
    let detected = detect(&edges);
    let clean = answers_clean(&edges);
    let reason = if clean {
        "no placeholder edge present; the graph may be answered from"
    } else {
        "placeholder edge present; the graph is corrupted and must not be answered from"
    };
    Ok(json!({
        "schema": SCHEMA,
        "planted": planted,
        "edge_count": edges.len(),
        "detected_count": detected.len(),
        "detected": detected
            .iter()
            .map(|edge| json!({
                "from": edge.from,
                "to": edge.to,
                "kind": edge.kind,
            }))
            .collect::<Vec<_>>(),
        "answers_clean": clean,
        "reason": reason,
    }))
}
