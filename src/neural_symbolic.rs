//! Neural-symbolic promotion gate (F82).
//!
//! A scoring pass proposes candidate graph edges with a numeric score. A
//! separate verification pass decides whether an edge is known to hold.
//! This module is the single, pure gate between the two: an edge is promoted
//! into the graph only when it carries `verified == true`. The score is
//! reported on blocked edges for audit, but it never promotes one — a high
//! score on an unverified edge is a suggestion, not evidence, and treating
//! it as promotion would launder confidence into certainty.
//!
//! No files, no network, no clock, no model: [`promote`] is the pure rule
//! and [`run`] is its JSON receipt form.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-neural-symbolic/1";

/// The promotion rule, stated on every receipt so a blocked edge is explained.
pub const PROMOTION_RULE: &str =
    "only verified edges are promoted; a score alone never promotes an edge";

/// One scored candidate edge: `score` is the proposer's number, `verified`
/// is the verifier's decision. They are kept in separate fields so the
/// first can never be read as the second.
#[derive(Debug, Clone, PartialEq)]
pub struct ScoredEdge {
    pub from: String,
    pub to: String,
    pub score: f64,
    pub verified: bool,
}

/// Promote the verified edges in `edges`, in input order.
///
/// This is the whole gate: `verified` decides, `score` does not. An
/// unverified edge is excluded at every score, and a verified edge is
/// promoted at every score — verification, not confidence, is what earns
/// a place in the graph.
pub fn promote(edges: &[ScoredEdge]) -> Vec<(String, String)> {
    edges
        .iter()
        .filter(|edge| edge.verified)
        .map(|edge| (edge.from.clone(), edge.to.clone()))
        .collect()
}

fn parse_edges(args: &Value) -> Result<Vec<ScoredEdge>> {
    let items = args
        .get("edges")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'edges' array"))?;
    let mut edges = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let from = item
            .get("from")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| anyhow!("edges[{index}] has no non-empty 'from' string"))?
            .to_string();
        let to = item
            .get("to")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| anyhow!("edges[{index}] has no non-empty 'to' string"))?
            .to_string();
        let score = item
            .get("score")
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
            .ok_or_else(|| anyhow!("edges[{index}] is missing a finite 'score' number"))?;
        let verified = item
            .get("verified")
            .and_then(Value::as_bool)
            .ok_or_else(|| anyhow!("edges[{index}] is missing a 'verified' boolean"))?;
        edges.push(ScoredEdge {
            from,
            to,
            score,
            verified,
        });
    }
    Ok(edges)
}

/// CLI-shaped entry point: read an `edges` array from a JSON object and
/// return the promotion receipt.
///
/// The receipt lists `promoted` edges (verified only) and `blocked` edges
/// (everything else, with its score kept for audit and the reason it was
/// blocked). Malformed input is an error rather than a silent default: an
/// edge whose verification state is unknown must never be guessed into the
/// graph, and the caller hears about it instead of receiving a receipt that
/// looks clean.
pub fn run(args: &Value) -> Result<Value> {
    let edges = parse_edges(args)?;
    let promoted_pairs = promote(&edges);
    let promoted_count = promoted_pairs.len();
    let blocked_count = edges.iter().filter(|edge| !edge.verified).count();
    let promoted: Vec<Value> = promoted_pairs
        .iter()
        .map(|(from, to)| json!({ "from": from, "to": to }))
        .collect();
    let blocked: Vec<Value> = edges
        .iter()
        .filter(|edge| !edge.verified)
        .map(|edge| {
            json!({
                "from": edge.from,
                "to": edge.to,
                "score": edge.score,
                "verified": false,
                "reason": "unverified: a score alone never promotes an edge",
            })
        })
        .collect();
    Ok(json!({
        "schema": SCHEMA,
        "rule": PROMOTION_RULE,
        "promoted": promoted,
        "blocked": blocked,
        "promoted_count": promoted_count,
        "blocked_count": blocked_count,
        "total": edges.len(),
    }))
}
