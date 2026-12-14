//! Wave-6 MC-16 — tool browser completeness: a tool is only shown as usable when
//! its advertised metadata is complete, and only advertised tools may be
//! called or spawned.
//!
//! This module does no I/O. It spawns no process and opens no socket. A
//! caller supplies the [`ToolMeta`] rows it already has and [`inspect`]
//! returns a receipt saying, by name, which tools are complete, which are
//! callable, and which break the rules.
//!
//! Completeness has three parts, and a tool missing any of them is named
//! incomplete rather than silently treated as ready:
//!
//! * a non-blank `title`;
//! * an output schema (`has_output_schema`);
//! * at least [`MIN_HINTS`] hints.
//!
//! Callability is stricter still: a tool is callable only when it is
//! advertised *and* complete. A hidden (not advertised) tool is therefore
//! never callable, however complete its metadata is.
//!
//! Finally, spawning follows the same line: `spawned` must be false for a
//! tool that is not advertised. A spawned disabled tool is reported as a
//! violation by name instead of passing as an ordinary row.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt tag emitted by [`run`].
pub const RECEIPT_SCHEMA: &str = "mn-tool-browser/1";

/// Minimum number of hints a tool must carry to count as complete.
pub const MIN_HINTS: usize = 4;

/// One tool as the browser sees it: the metadata completeness is judged
/// on, whether the tool is advertised, and whether it was spawned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolMeta {
    pub name: String,
    pub title: Option<String>,
    pub has_output_schema: bool,
    pub hints: Vec<String>,
    pub advertised: bool,
    pub spawned: bool,
}

/// Why a tool is incomplete, as short machine-readable codes. A title
/// that is absent or blank, a missing output schema, and fewer than
/// [`MIN_HINTS`] hints each contribute one code.
fn missing_parts(tool: &ToolMeta) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if tool
        .title
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        missing.push("missing_title");
    }
    if !tool.has_output_schema {
        missing.push("missing_output_schema");
    }
    if tool.hints.len() < MIN_HINTS {
        missing.push("insufficient_hints");
    }
    missing
}

/// Rule breaks for a tool. The only rule [`inspect`] can observe is a
/// spawned tool that is not advertised: disabled tools must never be
/// spawned, so `spawned` alongside `advertised: false` is a violation.
fn violations_for(tool: &ToolMeta) -> Vec<&'static str> {
    if tool.spawned && !tool.advertised {
        vec!["spawned_disabled_tool"]
    } else {
        Vec::new()
    }
}

/// Inspect `tools` and return the completeness receipt.
///
/// Every tool is classified in input order:
///
/// * `complete` — it has a title, an output schema, and at least
///   [`MIN_HINTS`] hints. The codes for whatever is missing are listed
///   under `missing` either way.
/// * `callable` — it is advertised and complete. Hidden tools are never
///   callable, and neither are incomplete ones.
/// * `violations` — `spawned_disabled_tool` when a tool that is not
///   advertised was spawned. Disabled tools must never be spawned.
///
/// The receipt also lists tool names directly: `complete`, `incomplete`
/// (every tool that is not complete, named), `callable`, `hidden` (not
/// advertised), and `violations` (one `{name, violation}` entry per rule
/// break), with counts for each. Nothing here spawns, calls or probes a
/// tool — those decisions stay with the caller, bound by this receipt.
pub fn inspect(tools: &[ToolMeta]) -> Value {
    let mut rows: Vec<Value> = Vec::with_capacity(tools.len());
    let mut complete_names: Vec<String> = Vec::new();
    let mut incomplete_names: Vec<String> = Vec::new();
    let mut callable_names: Vec<String> = Vec::new();
    let mut hidden_names: Vec<String> = Vec::new();
    let mut violation_rows: Vec<Value> = Vec::new();

    for tool in tools {
        let missing = missing_parts(tool);
        let complete = missing.is_empty();
        let callable = tool.advertised && complete;
        let violations = violations_for(tool);

        if complete {
            complete_names.push(tool.name.clone());
        } else {
            incomplete_names.push(tool.name.clone());
        }
        if callable {
            callable_names.push(tool.name.clone());
        }
        if !tool.advertised {
            hidden_names.push(tool.name.clone());
        }
        for violation in &violations {
            violation_rows.push(json!({
                "name": tool.name,
                "violation": violation,
            }));
        }

        rows.push(json!({
            "name": tool.name,
            "title": tool.title,
            "has_output_schema": tool.has_output_schema,
            "hints": tool.hints,
            "hint_count": tool.hints.len(),
            "advertised": tool.advertised,
            "spawned": tool.spawned,
            "complete": complete,
            "callable": callable,
            "missing": missing,
            "violations": violations,
        }));
    }

    let callable_count = callable_names.len();
    let complete_count = complete_names.len();
    let incomplete_count = incomplete_names.len();
    let hidden_count = hidden_names.len();
    let violation_count = violation_rows.len();

    json!({
        "schema": RECEIPT_SCHEMA,
        "tools": rows,
        "total_count": tools.len(),
        "complete": complete_names,
        "incomplete": incomplete_names,
        "callable": callable_names,
        "hidden": hidden_names,
        "violations": violation_rows,
        "complete_count": complete_count,
        "incomplete_count": incomplete_count,
        "callable_count": callable_count,
        "hidden_count": hidden_count,
        "violation_count": violation_count,
    })
}

/// Parse caller-supplied tools from a JSON object.
///
/// `title` may be absent or `null`; `has_output_schema`, `advertised` and
/// `spawned` default to `false` and `hints` to empty — a missing flag is
/// never read as present, advertised or spawned. A missing or blank
/// `name`, or a wrongly typed field, is an error: a tool is never
/// invented or repaired from guesswork.
fn tools_from(args: &Value) -> Result<Vec<ToolMeta>> {
    if !args.is_object() {
        bail!("tool browser args must be a JSON object");
    }
    let Some(raw) = args.get("tools") else {
        return Ok(Vec::new());
    };
    let Some(array) = raw.as_array() else {
        bail!("tool browser tools must be an array");
    };

    let mut tools = Vec::with_capacity(array.len());
    for (index, item) in array.iter().enumerate() {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("tool browser tools[{index}] requires a string 'name'"))?;
        if name.trim().is_empty() {
            bail!("tool browser tools[{index}] 'name' must not be empty");
        }
        let title = match item.get("title") {
            None | Some(Value::Null) => None,
            Some(Value::String(title)) => Some(title.clone()),
            Some(_) => bail!("tool browser tools[{index}] 'title' must be a string or null"),
        };
        let has_output_schema = match item.get("has_output_schema") {
            None => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => {
                bail!("tool browser tools[{index}] 'has_output_schema' must be a boolean")
            }
        };
        let hints = match item.get("hints") {
            None => Vec::new(),
            Some(Value::Array(values)) => {
                let mut hints = Vec::with_capacity(values.len());
                for hint in values {
                    let Some(hint) = hint.as_str() else {
                        bail!("tool browser tools[{index}] 'hints' must be strings");
                    };
                    hints.push(hint.to_string());
                }
                hints
            }
            Some(_) => bail!("tool browser tools[{index}] 'hints' must be an array"),
        };
        let advertised = match item.get("advertised") {
            None => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => bail!("tool browser tools[{index}] 'advertised' must be a boolean"),
        };
        let spawned = match item.get("spawned") {
            None => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => bail!("tool browser tools[{index}] 'spawned' must be a boolean"),
        };
        tools.push(ToolMeta {
            name: name.to_string(),
            title,
            has_output_schema,
            hints,
            advertised,
            spawned,
        });
    }
    Ok(tools)
}

/// CLI-shaped entry point: read `tools` (an array of
/// `{name, title, has_output_schema, hints, advertised, spawned}`) from a
/// JSON object and return the [`inspect`] receipt. Pure and offline.
pub fn run(args: &Value) -> Result<Value> {
    let tools = tools_from(args)?;
    Ok(inspect(&tools))
}
