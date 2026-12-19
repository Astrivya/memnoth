//! Wave-6 HA-22 permission-approvals classification core: one table classifies every
//! tool, and the audit screen is checked against that same table.
//!
//! The bug this guards against is a screen that says one thing and behaviour
//! that does another: an approval prompt labelled "read" for a tool that
//! actually writes makes the approval meaningless, because the person approved
//! a read and got a write. So there is exactly one classification table,
//! [`CLASSIFICATION_TABLE`], [`classify`] is the only function that reads it
//! for a decision, and [`screen`] re-derives every row's label with
//! [`classify`] and flags any row whose displayed label disagrees — by tool
//! name. The screen cannot drift from behaviour without showing up in the
//! receipt.
//!
//! Classification is fail-closed. A tool named in the table as a read tool is
//! `"read"`; a tool named in the table as a write tool is `"write"`; and any
//! tool not in the table at all — unknown, empty, or misspelt — is also
//! `"write"`. An unrecognised name can therefore never be under-classified as
//! a read. Deciding that a new tool is read-only is an explicit edit to the
//! table, never a default.
//!
//! This module is pure: no files, no network, no clock, no state. [`run`] is
//! the JSON-shaped entry point a caller wires to a transport.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-permission-class/1";

/// Classification of a tool that only reads.
pub const READ: &str = "read";
/// Classification of a tool that writes, and of everything unknown.
pub const WRITE: &str = "write";

/// The single classification table: `(tool name, classification)` pairs.
///
/// Both read and write tools are listed explicitly, so the table can be
/// audited as a whole. Membership in the read set is the only way to be
/// classified `"read"`; [`classify`] falls back to `"write"` for anything
/// absent, which is what makes an unlisted tool fail closed.
pub const CLASSIFICATION_TABLE: &[(&str, &str)] = &[
    // Read-only tools.
    ("cat", READ),
    ("exists", READ),
    ("fetch", READ),
    ("fetch_file", READ),
    ("get_diagnostics", READ),
    ("get_file", READ),
    ("glob", READ),
    ("grep", READ),
    ("head_file", READ),
    ("list_dir", READ),
    ("list_directory", READ),
    ("list_files", READ),
    ("ls", READ),
    ("read", READ),
    ("read_file", READ),
    ("search", READ),
    ("search_code", READ),
    ("search_files", READ),
    ("stat", READ),
    ("stat_file", READ),
    ("view", READ),
    ("view_file", READ),
    // Writing tools.
    ("append", WRITE),
    ("append_file", WRITE),
    ("apply_patch", WRITE),
    ("copy", WRITE),
    ("copy_file", WRITE),
    ("create", WRITE),
    ("create_file", WRITE),
    ("delete", WRITE),
    ("delete_file", WRITE),
    ("edit", WRITE),
    ("edit_file", WRITE),
    ("execute", WRITE),
    ("exec", WRITE),
    ("mkdir", WRITE),
    ("move", WRITE),
    ("move_file", WRITE),
    ("patch", WRITE),
    ("remove", WRITE),
    ("remove_file", WRITE),
    ("rename", WRITE),
    ("rename_file", WRITE),
    ("replace", WRITE),
    ("rm", WRITE),
    ("run_command", WRITE),
    ("run_shell", WRITE),
    ("save", WRITE),
    ("save_file", WRITE),
    ("shell", WRITE),
    ("write", WRITE),
    ("write_file", WRITE),
];

/// Normalise a tool name for table lookup: trim, lowercase, and drop any
/// namespace prefix (`server.read_file` and `server::read_file` both name the
/// tool `read_file`). Only the final segment decides, so a trailing write
/// verb cannot hide behind a read-looking prefix.
fn normalise_tool(tool: &str) -> String {
    let lowered = tool.trim().to_ascii_lowercase();
    let segment = lowered
        .rsplit(['.', ':'])
        .find(|part| !part.is_empty())
        .unwrap_or("");
    segment.to_string()
}

/// Look `tool` up in [`CLASSIFICATION_TABLE`], returning `None` for a tool the
/// table does not name.
fn lookup(tool: &str) -> Option<&'static str> {
    let name = normalise_tool(tool);
    if name.is_empty() {
        return None;
    }
    CLASSIFICATION_TABLE
        .iter()
        .find(|(entry, _)| *entry == name)
        .map(|(_, classification)| *classification)
}

/// Classify a tool by name: `"read"` for a known read tool, `"write"` for a
/// known write tool, and `"write"` for anything unknown.
///
/// The fallback is the security property: classification never
/// under-classifies. A tool that is new, renamed, namespaced oddly, or simply
/// absent from [`CLASSIFICATION_TABLE`] is treated as a write, so it gets the
/// stricter approval path until someone explicitly lists it as read-only.
pub fn classify(tool: &str) -> &'static str {
    lookup(tool).unwrap_or(WRITE)
}

/// Normalise a label shown on a screen before comparing it with
/// [`classify`]: trim, lowercase, and fold the unambiguous spellings of a
/// read-only label onto `"read"`. Anything else is compared as written, so an
/// invented label like `"safe"` still counts as a disagreement.
fn normalise_label(label: &str) -> String {
    let lowered = label.trim().to_ascii_lowercase();
    match lowered.as_str() {
        "read-only" | "readonly" => READ.to_string(),
        other => other.to_string(),
    }
}

/// Audit screen rows against behaviour.
///
/// Each row is `(tool name, screen label)` — the label the approval screen
/// showed for that tool. Every row is re-classified with [`classify`] (the
/// same function a permission decision uses) and flagged by tool name when
/// the normalised screen label disagrees with the classification. The receipt
/// carries the full per-row detail plus `flagged`, the names of the
/// disagreeing tools, so a mismatch can be acted on without re-reading the
/// screen.
pub fn screen(rows: &[(String, String)]) -> Value {
    let mut detail = Vec::with_capacity(rows.len());
    let mut flagged: Vec<Value> = Vec::new();
    for (tool, label) in rows {
        let classification = classify(tool);
        let shown = normalise_label(label);
        let agrees = shown == classification;
        if !agrees {
            flagged.push(json!(tool));
        }
        detail.push(json!({
            "tool": tool,
            "name": tool,
            "screen_label": label,
            "label": label,
            "classification": classification,
            "expected": classification,
            "known": lookup(tool).is_some(),
            "match": agrees,
            "flagged": !agrees,
        }));
    }
    let mismatch_count = flagged.len();
    json!({
        "schema": SCHEMA,
        "ok": mismatch_count == 0,
        "status": if mismatch_count == 0 { "ok" } else { "mismatch" },
        "total": rows.len(),
        "mismatch_count": mismatch_count,
        "flagged_count": mismatch_count,
        "flagged": flagged,
        "mismatches": detail.iter().filter(|row| row["flagged"] == json!(true)).cloned().collect::<Vec<_>>(),
        "rows": detail,
    })
}

/// Read the screen rows for [`run`] from a JSON value.
///
/// Accepted shapes are an array of `[tool, label]` pairs, an array of objects
/// with a `tool` (or `name`) and a `label` (or `screen_label`) field, or an
/// array of bare tool-name strings, which are paired with their own
/// classification so they trivially agree. Anything else is an error, not a
/// row with an invented label.
fn rows_from_value(value: &Value) -> Result<Vec<(String, String)>> {
    let items = value
        .as_array()
        .ok_or_else(|| anyhow!("'rows' must be an array"))?;
    let mut rows = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let row = match item {
            Value::Array(pair) if pair.len() == 2 => {
                let tool = pair[0]
                    .as_str()
                    .ok_or_else(|| anyhow!("rows[{index}][0] must be a tool-name string"))?
                    .to_string();
                let label = pair[1]
                    .as_str()
                    .ok_or_else(|| anyhow!("rows[{index}][1] must be a screen-label string"))?
                    .to_string();
                (tool, label)
            }
            Value::Object(_) => {
                let tool = item
                    .get("tool")
                    .or_else(|| item.get("name"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("rows[{index}] must name a 'tool' string"))?
                    .to_string();
                let label = item
                    .get("label")
                    .or_else(|| item.get("screen_label"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| classify(&tool).to_string());
                (tool, label)
            }
            Value::String(tool) => (tool.clone(), classify(tool).to_string()),
            _ => {
                return Err(anyhow!(
                    "rows[{index}] must be a [tool, label] pair, an object, or a tool name"
                ));
            }
        };
        rows.push(row);
    }
    Ok(rows)
}

/// JSON-shaped entry point. Three accepted shapes:
///
/// * `{"tool": "read_file"}` classifies one tool. The receipt names the
///   classification and whether the tool was known to the table at all — an
///   unknown tool classifies as `"write"` with `"known": false`.
/// * `{"tool": "write_file", "label": "read"}` screens one row: the label the
///   screen showed for the tool is compared with [`classify`].
/// * `{"rows": [...]}` (or `"screen": [...]`) screens many rows at once; see
///   [`rows_from_value`] for the row shapes. A top-level JSON array is treated
///   as `rows`.
///
/// A missing or wrongly typed tool is an error, never a classification: the
/// fail-closed default applies to unknown *names*, not to shapeless input.
pub fn run(args: &Value) -> Result<Value> {
    if let Some(rows) = args.get("rows").or_else(|| args.get("screen")) {
        return Ok(screen(&rows_from_value(rows)?));
    }
    if args.is_array() {
        return Ok(screen(&rows_from_value(args)?));
    }
    let tool = args
        .get("tool")
        .or_else(|| args.get("name"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'tool' string"))?;
    let classification = classify(tool);
    if let Some(label) = args
        .get("label")
        .or_else(|| args.get("screen_label"))
        .and_then(Value::as_str)
    {
        let mut receipt = screen(&[(tool.to_string(), label.to_string())]);
        receipt["tool"] = json!(tool);
        receipt["classification"] = json!(classification);
        receipt["screen_label"] = json!(label);
        return Ok(receipt);
    }
    Ok(json!({
        "schema": SCHEMA,
        "ok": true,
        "status": "ok",
        "tool": tool,
        "name": tool,
        "classification": classification,
        "class": classification,
        "known": lookup(tool).is_some(),
    }))
}
