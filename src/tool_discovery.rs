//! Wave-6 F110 — tool discovery: load schemas on demand, defer the rest, and
//! measure the bytes not sent.
//!
//! Eagerly loading every tool schema taxes every turn with bytes for tools
//! nobody asked for. [`plan`] partitions a candidate set by search match:
//! matches are `loaded` (their schema is needed now) and non-matches are
//! `deferred` (their schema is explicitly not loaded). The saving is measured
//! from the declared `schema_bytes` of the deferred tools — computed from the
//! inputs, never estimated — so a receipt states exactly how many schema
//! bytes the turn did not pay for.
//!
//! An empty query carries no intent, so it loads nothing: every tool stays
//! deferred and the full schema cost is saved.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Declared schema of the discovery receipt document.
pub const SCHEMA: &str = "mn-tool-discovery/1";

/// One candidate tool as discovery sees it: its name and the size of its
/// schema in bytes. The schema itself is not held here — loading it is the
/// decision [`plan`] makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolMeta {
    /// Tool name, matched case-insensitively against the query.
    pub name: String,
    /// Declared size of this tool's schema, in bytes.
    pub schema_bytes: u64,
}

/// Partition `tools` into loaded matches and deferred non-matches for
/// `query`, with the byte saving computed from the inputs.
///
/// Matching is case-insensitive: every whitespace-separated term of the
/// query must appear in the tool name. A tool that matches is `loaded`
/// (`schema_loaded: true`); a tool that does not is `deferred`
/// (`schema_loaded: false` — its schema is not loaded). An empty or
/// whitespace-only query matches nothing, so nothing is loaded.
///
/// `saved_bytes` is the sum of `schema_bytes` over the deferred tools,
/// which is also `total_bytes - loaded_bytes`; `saved_percent` is that
/// saving as a floor percentage of `total_bytes` (0 when there are no
/// bytes to save). Input order is preserved in both lists.
pub fn plan(tools: &[ToolMeta], query: &str) -> Value {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|term| term.to_ascii_lowercase())
        .collect();

    let mut loaded: Vec<Value> = Vec::new();
    let mut deferred: Vec<Value> = Vec::new();
    let mut loaded_bytes: u64 = 0;
    let mut deferred_bytes: u64 = 0;

    for tool in tools {
        let name = tool.name.to_ascii_lowercase();
        let is_match = !terms.is_empty() && terms.iter().all(|term| name.contains(term.as_str()));
        if is_match {
            loaded_bytes = loaded_bytes.saturating_add(tool.schema_bytes);
            loaded.push(json!({
                "name": tool.name,
                "schema_bytes": tool.schema_bytes,
                "schema_loaded": true,
            }));
        } else {
            deferred_bytes = deferred_bytes.saturating_add(tool.schema_bytes);
            deferred.push(json!({
                "name": tool.name,
                "schema_bytes": tool.schema_bytes,
                "schema_loaded": false,
            }));
        }
    }

    let total_bytes = loaded_bytes.saturating_add(deferred_bytes);
    let saved_bytes = total_bytes.saturating_sub(loaded_bytes);
    let saved_percent = if total_bytes > 0 {
        (saved_bytes.saturating_mul(100)) / total_bytes
    } else {
        0
    };
    let loaded_count = loaded.len();
    let deferred_count = deferred.len();

    json!({
        "schema": SCHEMA,
        "query": query,
        "loaded": loaded,
        "deferred": deferred,
        "loaded_count": loaded_count,
        "deferred_count": deferred_count,
        "total_count": tools.len(),
        "loaded_bytes": loaded_bytes,
        "deferred_bytes": deferred_bytes,
        "total_bytes": total_bytes,
        "saved_bytes": saved_bytes,
        "saved_percent": saved_percent,
    })
}

/// CLI-shaped entry point: read `tools` (an array of `{name, schema_bytes}`)
/// and `query` from a JSON object, plan the discovery, and return the
/// receipt. `query` may be omitted, which is the empty query: nothing is
/// loaded. A missing or wrongly typed tool field is an error — a size is
/// never assumed for savings arithmetic.
pub fn run(args: &Value) -> Result<Value> {
    let query = match args.get("query") {
        None => String::new(),
        Some(Value::String(query)) => query.clone(),
        Some(_) => bail!("tool discovery 'query' must be a string"),
    };

    let tools_value = args
        .get("tools")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("tool discovery requires a 'tools' array"))?;
    let mut tools = Vec::with_capacity(tools_value.len());
    for (index, item) in tools_value.iter().enumerate() {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("tool discovery tools[{index}] requires a string 'name'"))?;
        if name.trim().is_empty() {
            bail!("tool discovery tools[{index}] 'name' must not be empty");
        }
        let schema_bytes = item
            .get("schema_bytes")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                anyhow!(
                    "tool discovery tools[{index}] requires a non-negative integer 'schema_bytes'"
                )
            })?;
        tools.push(ToolMeta {
            name: name.to_string(),
            schema_bytes,
        });
    }

    Ok(plan(&tools, &query))
}
