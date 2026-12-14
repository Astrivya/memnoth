//! Wave-6 F139 — provenance chains for subagent delegation.
//!
//! This is a pure core. It answers one narrow question: given the parent→child
//! edges minted when one agent delegates to another, what is the walkable chain
//! from the root to the leaf, which edges are orphans (unreachable from that
//! root), and what grant budget the walkable chain carries? Every input arrives
//! as a value; there is no I/O, no clock, no network and no model work.
//!
//! The module is self-contained — it depends only on `anyhow` and `serde_json`
//! and names no other module — so it can be compiled on its own or pulled into
//! a test directly with `#[path]`.
//!
//! # Edge rules
//!
//! * A [`Link`] is one directed edge: `parent` (optional) → `child`, carrying a
//!   `grant_ms` budget in milliseconds.
//! * The root of a chain is the first edge whose `parent` is `None`. [`chain`]
//!   starts at that edge's `child` and follows the first edge whose `parent`
//!   equals the current node, stopping when no such edge exists. Node ids are
//!   returned root first, including the root.
//! * Walking is cycle-safe: a node already visited ends the walk, so a loop in
//!   the input can never spin forever.
//! * An orphan is any edge that does not contribute to the walkable chain: a
//!   `parent` that names a node off the chain, a second root, or a link in a
//!   disconnected component. Orphans are reported by child id in input order.
//! * The grant budget is the sum of `grant_ms` over the walkable chain only;
//!   orphan grants are deliberately not counted. Sums saturate at `u64::MAX`.

use std::collections::HashSet;

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// One parent→child delegation edge and the authority grant it carried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Parent agent id. `None` marks the root of a chain.
    pub parent: Option<String>,
    /// Child agent id this edge delegates to.
    pub child: String,
    /// Grant budget carried by this edge, in milliseconds.
    pub grant_ms: u64,
}

/// Walk the delegation chain from its root (`parent: None`) to its leaf.
///
/// Returns node ids in order, root first and including the root. An empty input
/// — or one with no root edge — returns an empty vector. Walking follows the
/// first edge whose `parent` equals the current node, and stops at a node that
/// has already been visited so a cycle cannot loop forever.
pub fn chain(links: &[Link]) -> Vec<String> {
    let Some(root) = links.iter().find(|link| link.parent.is_none()) else {
        return Vec::new();
    };

    let mut walk = Vec::new();
    let mut visited = HashSet::new();
    let mut current = root.child.clone();

    while visited.insert(current.clone()) {
        walk.push(current.clone());
        let Some(next) = links
            .iter()
            .find(|link| link.parent.as_deref() == Some(current.as_str()))
            .map(|link| link.child.clone())
        else {
            break;
        };
        current = next;
    }
    walk
}

/// Which links contribute to the walkable chain, in input order.
///
/// The first root edge whose child starts the chain is on the chain; any other
/// root is an orphan. A non-root edge is on the chain when its `parent` names a
/// node on the chain.
fn chain_membership(links: &[Link], chain: &[String]) -> Vec<bool> {
    let mut root_used = false;
    links
        .iter()
        .map(|link| match link.parent.as_deref() {
            None => {
                if !root_used && chain.first().is_some_and(|root| root == &link.child) {
                    root_used = true;
                    true
                } else {
                    false
                }
            }
            Some(parent) => chain.iter().any(|node| node == parent),
        })
        .collect()
}

/// Child ids of every link that is not on the walkable chain, in input order.
///
/// An empty or rootless input makes every link an orphan.
pub fn orphans(links: &[Link]) -> Vec<String> {
    let chain = chain(links);
    chain_membership(links, &chain)
        .into_iter()
        .zip(links)
        .filter(|&(on_chain, _link)| !on_chain)
        .map(|(_on_chain, link)| link.child.clone())
        .collect()
}

/// Sum of `grant_ms` over the walkable chain, in milliseconds.
///
/// Orphan grants are not counted. The sum saturates at `u64::MAX` rather than
/// overflowing. A rootless input has no chain, so its budget is zero.
pub fn grant_budget_ms(links: &[Link]) -> u64 {
    let chain = chain(links);
    chain_membership(links, &chain)
        .into_iter()
        .zip(links)
        .filter(|(on_chain, _)| *on_chain)
        .fold(0u64, |total, (_, link)| total.saturating_add(link.grant_ms))
}

/// Parse the `links` array of an args value into edges.
///
/// Args must be an object with a `links` array. Each link is an object with a
/// non-empty string `child`, a `parent` that is a string or `null` (absent means
/// `null`), and a `grant_ms` non-negative integer. Anything else is refused.
fn parse_links(args: &Value) -> Result<Vec<Link>> {
    let raw = args
        .get("links")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("args must carry a links array"))?;

    let mut links = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        let child = item
            .get("child")
            .and_then(Value::as_str)
            .filter(|child| !child.is_empty())
            .ok_or_else(|| anyhow::anyhow!("link {index} needs a non-empty child"))?
            .to_owned();

        let parent = match item.get("parent") {
            None | Some(Value::Null) => None,
            Some(Value::String(parent)) if !parent.is_empty() => Some(parent.clone()),
            _ => bail!("link {index} parent must be a non-empty string or null"),
        };

        let grant_ms = item
            .get("grant_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow::anyhow!("link {index} needs a non-negative grant_ms"))?;

        links.push(Link {
            parent,
            child,
            grant_ms,
        });
    }
    Ok(links)
}

/// Build a delegation provenance receipt from JSON args.
///
/// Args are the object described by [`parse_links`]. The receipt is a plain
/// object with the walkable `chain`, the `orphans`, the chain's `grant_budget_ms`,
/// the `link_count`, and two summary flags: `walkable` (a root produced a
/// non-empty chain) and `complete` (walkable with no orphans). Malformed args
/// return an error instead of a partial receipt.
pub fn run(args: &Value) -> Result<Value> {
    let links = parse_links(args)?;
    let chain = chain(&links);
    let orphans = orphans(&links);
    let walkable = !chain.is_empty();

    Ok(json!({
        "kind": "delegation_provenance",
        "link_count": links.len(),
        "chain": chain,
        "orphans": orphans,
        "grant_budget_ms": grant_budget_ms(&links),
        "walkable": walkable,
        "complete": walkable && orphans.is_empty(),
    }))
}
