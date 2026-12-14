//! Wave-6 MC-36 host-token-costs schema tax core: quantify the schema tax from
//! real bytes inputs, with discovery-first deferral labelled.
//!
//! The caller supplies one [`ToolBytes`] per tool: the host it belongs to,
//! the measured size of its schema in bytes, and whether that schema is
//! loaded into the current context. This module does not measure schemas
//! itself and does not convert bytes into tokens — the method is labelled
//! `bytes-input` on every receipt, so a figure here can only be read as
//! the bytes that were handed in, never as an estimate from another
//! surface.
//!
//! The tax is the loaded bytes only. A deferred schema — one held back by
//! discovery-first loading until it is actually needed — costs `0` while
//! it stays deferred. Its bytes are still recorded under
//! `deferred_bytes`, so the cost avoided by deferral stays visible and
//! reconcilable instead of vanishing from the receipt.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Declared schema of the receipt document.
pub const SCHEMA: &str = "mn-schema-tax/1";

/// The method stamped on every receipt: the tax is summed from the
/// `schema_bytes` inputs exactly as supplied, with no token conversion.
pub const METHOD: &str = "bytes-input";

/// The deferral discipline the `loaded: false` rows are labelled with:
/// a schema is discovered first and loaded only when a turn needs it.
pub const DEFERRAL: &str = "discovery-first";

/// One tool's measured schema size, attributed to one host.
///
/// `loaded` is whether the schema currently sits in the context. A
/// deferred tool (`loaded: false`) contributes its bytes to
/// `deferred_bytes` and nothing at all to the tax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolBytes {
    /// The host this tool belongs to, recorded verbatim.
    pub host: String,
    /// The measured size of this tool's schema, in bytes.
    pub schema_bytes: u64,
    /// Whether the schema is loaded into the current context.
    pub loaded: bool,
}

#[derive(Default)]
struct HostTotals {
    loaded_bytes: u64,
    deferred_bytes: u64,
    loaded_count: u64,
    deferred_count: u64,
}

/// Summarise `tools` into a schema-tax receipt.
///
/// Per host, `loaded_bytes` sums the schemas actually loaded and
/// `deferred_bytes` sums the ones held back under [`DEFERRAL`]. The total
/// tax — `total_tax_bytes`, also reported as `tax_bytes` — is the loaded
/// bytes only: deferred schemas cost `0`, so the top-level tax is exactly
/// the sum of the per-host loaded bytes. Hosts are sorted by name so the
/// receipt is deterministic for a given input set. An empty slice is an
/// honest zero receipt: no hosts, no bytes, no tax — not a missing
/// measurement dressed up as one.
///
/// Sums saturate at `u64::MAX` rather than wrapping or panicking; byte
/// counts that large cannot come from a real schema set.
pub fn report(tools: &[ToolBytes]) -> Value {
    let mut hosts: BTreeMap<&str, HostTotals> = BTreeMap::new();
    let mut loaded_bytes: u64 = 0;
    let mut deferred_bytes: u64 = 0;
    let mut loaded_count: u64 = 0;
    let mut deferred_count: u64 = 0;

    for tool in tools {
        let totals = hosts.entry(tool.host.as_str()).or_default();
        if tool.loaded {
            totals.loaded_bytes = totals.loaded_bytes.saturating_add(tool.schema_bytes);
            totals.loaded_count = totals.loaded_count.saturating_add(1);
            loaded_bytes = loaded_bytes.saturating_add(tool.schema_bytes);
            loaded_count = loaded_count.saturating_add(1);
        } else {
            totals.deferred_bytes = totals.deferred_bytes.saturating_add(tool.schema_bytes);
            totals.deferred_count = totals.deferred_count.saturating_add(1);
            deferred_bytes = deferred_bytes.saturating_add(tool.schema_bytes);
            deferred_count = deferred_count.saturating_add(1);
        }
    }

    let host_rows: Vec<Value> = hosts
        .iter()
        .map(|(host, totals)| {
            json!({
                "host": host,
                "loaded_bytes": totals.loaded_bytes,
                "deferred_bytes": totals.deferred_bytes,
                // Per-host tax is its loaded bytes for the same reason the
                // total tax is: deferred schemas cost 0 while deferred.
                "tax_bytes": totals.loaded_bytes,
                "tool_count": totals.loaded_count.saturating_add(totals.deferred_count),
                "loaded_count": totals.loaded_count,
                "deferred_count": totals.deferred_count,
            })
        })
        .collect();

    json!({
        "schema": SCHEMA,
        "method": METHOD,
        "deferral": DEFERRAL,
        "total_tax_bytes": loaded_bytes,
        "tax_bytes": loaded_bytes,
        "loaded_bytes": loaded_bytes,
        "deferred_bytes": deferred_bytes,
        "tool_count": loaded_count.saturating_add(deferred_count),
        "loaded_count": loaded_count,
        "deferred_count": deferred_count,
        "hosts": host_rows,
    })
}

/// CLI-shaped entry point: read tools from a JSON value, then [`report`].
///
/// Input is an object `{"tools": [...]}` or a bare array of tool objects.
/// Each tool object must carry `host` (string), `schema_bytes`
/// (non-negative integer) and `loaded` (boolean). A missing or mistyped
/// field is an error — no size is assumed and no tool is guessed loaded
/// or deferred. An explicitly empty `tools` array is not an error: it
/// produces the honest zero receipt [`report`] gives for an empty slice.
pub fn run(args: &Value) -> Result<Value> {
    let tools_value = match args {
        Value::Array(_) => args,
        Value::Object(_) => args
            .get("tools")
            .ok_or_else(|| anyhow!("missing 'tools' array of tool objects"))?,
        other => anyhow::bail!(
            "schema-tax arguments must be a 'tools' array or an object holding one, got {}",
            other
        ),
    };
    let entries = tools_value
        .as_array()
        .ok_or_else(|| anyhow!("'tools' must be an array of tool objects"))?;

    let mut tools = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let host = entry
            .get("host")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("tools[{index}] is missing a 'host' string"))?
            .to_string();
        let schema_bytes = entry
            .get("schema_bytes")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                anyhow!("tools[{index}] is missing a 'schema_bytes' non-negative integer")
            })?;
        let loaded = entry
            .get("loaded")
            .and_then(Value::as_bool)
            .ok_or_else(|| anyhow!("tools[{index}] is missing a 'loaded' boolean"))?;
        tools.push(ToolBytes {
            host,
            schema_bytes,
            loaded,
        });
    }
    Ok(report(&tools))
}
