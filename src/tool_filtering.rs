//! Wave-6 MC-37 — host tool filtering by intersection only.
//!
//! A host admits a fixed set of tools. A profile may only narrow that set
//! further, and a deny list may only remove from it. Filtering is therefore
//! `admitted ∩ profile − deny`: a tool the host did not admit can never
//! appear in the result, no matter what a profile or a caller asks for.
//! Widening is refused by construction — there is no code path here that
//! adds a tool. This module is pure: no files, no network, no clock.
//!
//! [`run`] takes a JSON object with `admitted`, `profile`, `deny` and
//! `requested` string lists and returns a receipt naming the filtered
//! tools and, separately, any requested tools that widening would have
//! needed. A widening attempt is reported by name and excluded, never
//! silently granted.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::HashSet;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-tool-filtering/1";

/// The filtered tool set: `admitted ∩ profile − deny`.
///
/// Order is preserved from `admitted` (not from `profile`), and duplicates
/// in `admitted` collapse to their first occurrence. A tool absent from
/// `admitted` is never returned, even when `profile` names it: the profile
/// can only narrow the admitted set, never widen it. An empty `profile`
/// therefore yields an empty result.
pub fn intersect(admitted: &[String], profile: &[&str], deny: &[&str]) -> Vec<String> {
    let profile: HashSet<&str> = profile.iter().copied().collect();
    let deny: HashSet<&str> = deny.iter().copied().collect();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut kept: Vec<String> = Vec::new();
    for tool in admitted {
        let name = tool.as_str();
        if profile.contains(name) && !deny.contains(name) && seen.insert(name) {
            kept.push(tool.clone());
        }
    }
    kept
}

/// The requested tools that the host did not admit, in request order.
///
/// These are exactly the tools a widening attempt would have to add, so a
/// non-empty result means the request asked for more than was admitted.
/// Duplicates in `requested` collapse to their first occurrence. Callers
/// refuse the widening by excluding these names; [`intersect`] already
/// cannot return them.
pub fn widen_attempt_would_fail(admitted: &[String], requested: &[String]) -> Vec<String> {
    let admitted: HashSet<&str> = admitted.iter().map(String::as_str).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut extras: Vec<String> = Vec::new();
    for tool in requested {
        let name = tool.as_str();
        if !admitted.contains(name) && seen.insert(name) {
            extras.push(tool.clone());
        }
    }
    extras
}

/// Read one optional list-of-strings field. A missing field is an empty
/// list; a present field of any other shape is an error, so malformed
/// input can never silently widen or narrow the result.
fn string_list(args: &Value, field: &str) -> Result<Vec<String>> {
    match args.get(field) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut values: Vec<String> = Vec::with_capacity(items.len());
            for item in items {
                match item.as_str() {
                    Some(text) => values.push(text.to_string()),
                    None => return Err(anyhow!("field '{field}' must be a list of strings")),
                }
            }
            Ok(values)
        }
        Some(_) => Err(anyhow!("field '{field}' must be a list of strings")),
    }
}

/// CLI-shaped entry point: read `admitted`, `profile`, `deny` and
/// `requested` string lists from a JSON object and return the filtering
/// receipt.
///
/// The receipt's `tools` are `admitted ∩ profile − deny` and can never
/// contain a tool the host did not admit. `widening_refused` names every
/// requested tool outside `admitted`; those tools are excluded from
/// `tools` by construction, and [`widen_attempt_would_fail`] reports
/// whether the attempt would fail.
pub fn run(args: &Value) -> Result<Value> {
    let admitted = string_list(args, "admitted")?;
    let profile = string_list(args, "profile")?;
    let deny = string_list(args, "deny")?;
    let requested = string_list(args, "requested")?;

    let profile_refs: Vec<&str> = profile.iter().map(String::as_str).collect();
    let deny_refs: Vec<&str> = deny.iter().map(String::as_str).collect();
    let tools = intersect(&admitted, &profile_refs, &deny_refs);
    let refused = widen_attempt_would_fail(&admitted, &requested);
    let would_fail = !refused.is_empty();

    Ok(json!({
        "schema": SCHEMA,
        "tools": tools,
        "admitted": admitted,
        "widening_refused": refused,
        "widening_attempt_would_fail": would_fail,
    }))
}
