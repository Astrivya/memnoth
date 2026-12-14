//! Wave-6 HA-41 tool-class core: one table decides whether a tool reads, writes, or
//! destructively removes, and a destructive tool is unreachable without
//! elevation.
//!
//! The bug this guards against is a classification that reports zero
//! destructive tools while destructive names sit in a write list: the quiet
//! table says nothing destructive exists, so nothing asks, gates, or refuses
//! on that basis. So there is exactly one classification table,
//! [`TOOL_CLASS_TABLE`], [`classify`] is the only function that reads it for a
//! decision, and [`reachable`] takes its answer from the same class strings.
//! A destructive row in the table is `"destructive"` everywhere it surfaces —
//! in [`classify`], in [`reachable`], and in every [`run`] receipt — so the
//! count of destructive tools a receipt reports is the count in the table,
//! never a hardcoded zero.
//!
//! Classification is fail-closed in both directions that matter:
//!
//! * A tool named in the table as a read tool is [`READ`]; a tool named as a
//!   write tool is [`WRITE`]; a tool named as a destructive tool is
//!   [`DESTRUCTIVE`].
//! * A name the table does not list whose segments include a destructive
//!   verb from the table (`delete`, `remove`, `drop`, `forget`, `purge`,
//!   `rm`) is also [`DESTRUCTIVE`]: an unlisted variant of a destructive
//!   shape escalates, it never slips through as a plain write.
//! * Anything else unknown — empty, misspelt, or simply absent — is
//!   [`WRITE`], never [`READ`]. An unrecognised name can therefore never be
//!   under-classified as a read, and deciding that a new tool is read-only
//!   is an explicit edit to the table, never a default.
//!
//! [`reachable`] is the elevation gate on those classes: [`READ`] and
//! [`WRITE`] are reachable in any session, [`DESTRUCTIVE`] only when the
//! caller is elevated, and an unrecognised class string also only when
//! elevated. Elevation defaults to off in [`run`], so a destructive tool
//! named without it is reported unreachable rather than merely warned about.
//!
//! This module is pure: no files, no network, no clock, no state. [`run`] is
//! the JSON-shaped entry point a caller wires to a transport.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-tool-class/1";

/// Classification of a tool that only reads.
pub const READ: &str = "read";
/// Classification of a tool that writes, and of everything unknown.
pub const WRITE: &str = "write";
/// Classification of a tool that deletes, removes, drops, forgets, or purges.
pub const DESTRUCTIVE: &str = "destructive";

/// The single tool-class table: `(tool name, class)` pairs.
///
/// Read, write, and destructive tools are all listed explicitly, so the
/// table can be audited as a whole and the counts in a [`run`] receipt are
/// derived from it. Membership in the read set is the only way to be
/// classified [`READ`]. The single-word destructive rows (`delete`, `drop`,
/// `forget`, `purge`, `remove`, `rm`) double as the destructive patterns:
/// [`classify`] escalates any unlisted name containing one of those segments
/// to [`DESTRUCTIVE`], reading the patterns out of this same table so there
/// is no second list to drift.
pub const TOOL_CLASS_TABLE: &[(&str, &str)] = &[
    // Read-only tools.
    ("cat", READ),
    ("exists", READ),
    ("fetch_file", READ),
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
    ("edit", WRITE),
    ("edit_file", WRITE),
    ("exec", WRITE),
    ("execute", WRITE),
    ("mkdir", WRITE),
    ("move", WRITE),
    ("move_file", WRITE),
    ("patch", WRITE),
    ("rename", WRITE),
    ("rename_file", WRITE),
    ("replace", WRITE),
    ("run_command", WRITE),
    ("run_shell", WRITE),
    ("save", WRITE),
    ("save_file", WRITE),
    ("shell", WRITE),
    ("write", WRITE),
    ("write_file", WRITE),
    // Destructive tools: delete / remove / drop / forget / purge shapes.
    // The single-word rows are the patterns an unlisted variant is matched
    // against; the suffixed rows name the common shapes explicitly.
    ("delete", DESTRUCTIVE),
    ("delete_file", DESTRUCTIVE),
    ("drop", DESTRUCTIVE),
    ("drop_file", DESTRUCTIVE),
    ("drop_table", DESTRUCTIVE),
    ("forget", DESTRUCTIVE),
    ("forget_file", DESTRUCTIVE),
    ("purge", DESTRUCTIVE),
    ("purge_file", DESTRUCTIVE),
    ("remove", DESTRUCTIVE),
    ("remove_file", DESTRUCTIVE),
    ("rm", DESTRUCTIVE),
    ("rm_file", DESTRUCTIVE),
];

/// Split a tool name into its segments for table lookup: trim, drop any
/// namespace prefix (`server.read_file` and `server::read_file` both name
/// the tool `read_file`), split camelCase humps, lowercase, and split on
/// `_`. Only the final namespace segment decides, so a trailing destructive
/// verb cannot hide behind a read-looking prefix.
fn segments(tool: &str) -> Vec<String> {
    let segment = tool
        .trim()
        .rsplit(['.', ':'])
        .find(|part| !part.is_empty())
        .unwrap_or("");
    // Split camelCase humps before lowercasing (`readFile` -> `read_File`),
    // including an acronym boundary (`HTMLFile` -> `HTML_File`).
    let chars: Vec<char> = segment.chars().collect();
    let mut spaced = String::with_capacity(segment.len());
    for (index, &ch) in chars.iter().enumerate() {
        if ch.is_ascii_uppercase() && index > 0 {
            let prev = chars[index - 1];
            let next_is_lower = chars
                .get(index + 1)
                .is_some_and(|next| next.is_ascii_lowercase());
            if prev.is_ascii_lowercase()
                || prev.is_ascii_digit()
                || (prev.is_ascii_uppercase() && next_is_lower)
            {
                spaced.push('_');
            }
        }
        spaced.push(ch);
    }
    spaced
        .to_ascii_lowercase()
        .split('_')
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

/// The normalised name [`lookup`] matches against the table: the segments
/// rejoined, so `server.ReadFile` and `read_file` name the same tool.
fn normalised(tool: &str) -> String {
    segments(tool).join("_")
}

/// Look `tool` up in [`TOOL_CLASS_TABLE`], returning `None` for a tool the
/// table does not name exactly.
fn lookup(tool: &str) -> Option<&'static str> {
    let name = normalised(tool);
    if name.is_empty() {
        return None;
    }
    TOOL_CLASS_TABLE
        .iter()
        .find(|(entry, _)| *entry == name)
        .map(|(_, class)| *class)
}

/// Whether any segment of `tool` is a destructive pattern, where the
/// patterns are the single-word destructive rows of [`TOOL_CLASS_TABLE`]
/// itself — one table, no second list. Read out of the table on every call
/// so the patterns cannot drift from the rows that justify them.
fn has_destructive_segment(tool: &str) -> bool {
    let parts = segments(tool);
    TOOL_CLASS_TABLE
        .iter()
        .filter(|(_, class)| *class == DESTRUCTIVE)
        .map(|(entry, _)| *entry)
        .filter(|entry| !entry.contains('_'))
        .any(|pattern| parts.iter().any(|part| part == pattern))
}

/// Classify a tool by name: [`READ`] for a known read tool, [`WRITE`] for a
/// known write tool, [`DESTRUCTIVE`] for a known destructive tool or any
/// unlisted name carrying a destructive segment, and [`WRITE`] for anything
/// else unknown.
///
/// Two fallbacks, both fail-closed: an unlisted destructive shape escalates
/// to [`DESTRUCTIVE`] rather than passing as a write, and every other
/// unlisted name is [`WRITE`] rather than a read. Classification never
/// under-classifies in either direction.
pub fn classify(tool: &str) -> &'static str {
    match lookup(tool) {
        Some(class) => class,
        None if has_destructive_segment(tool) => DESTRUCTIVE,
        None => WRITE,
    }
}

/// Whether a class returned by [`classify`] may be reached in this session.
///
/// [`READ`] and [`WRITE`] are reachable with or without elevation.
/// [`DESTRUCTIVE`] is reachable only when `elevated` is true. An
/// unrecognised class string fails closed the same way: only reachable when
/// elevated, so a caller cannot reach an unnamed class by inventing its
/// label.
pub fn reachable(class: &str, elevated: bool) -> bool {
    let normalised = class.trim().to_ascii_lowercase();
    if normalised == READ || normalised == WRITE {
        true
    } else if normalised == DESTRUCTIVE {
        elevated
    } else {
        elevated
    }
}

/// Normalise a class string handed to [`run`] directly: the three known
/// labels pass through, anything else falls back to [`WRITE`] — the same
/// fail-closed default [`classify`] applies to unknown tool names.
fn normalise_class(class: &str) -> &'static str {
    match class.trim().to_ascii_lowercase().as_str() {
        READ => READ,
        WRITE => WRITE,
        DESTRUCTIVE => DESTRUCTIVE,
        _ => WRITE,
    }
}

/// Read the `elevated` flag for [`run`]: absent means not elevated, and
/// only a boolean or an unambiguous `"true"`/`"false"` (and `yes`/`no`,
/// `1`/`0`) string counts. Anything else is an error, never a silent
/// elevation.
fn elevated_from(args: &Value) -> Result<bool> {
    match args.get("elevated") {
        None | Some(Value::Bool(false)) => Ok(false),
        Some(Value::Bool(true)) => Ok(true),
        Some(Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => Ok(true),
            "false" | "no" | "0" => Ok(false),
            _ => Err(anyhow!("'elevated' string must be true or false")),
        },
        Some(_) => Err(anyhow!("'elevated' must be a boolean")),
    }
}

/// One receipt row: the tool, its class from [`classify`], whether the
/// table names it exactly, and whether it is reachable at this elevation.
fn row(tool: &str, elevated: bool) -> Value {
    let class = classify(tool);
    json!({
        "tool": tool,
        "name": tool,
        "classification": class,
        "class": class,
        "known": lookup(tool).is_some(),
        "destructive_pattern": has_destructive_segment(tool),
        "destructive": class == DESTRUCTIVE,
        "elevated": elevated,
        "reachable": reachable(class, elevated),
    })
}

/// Receipt for a batch of tools at one elevation. The counts are tallied
/// from the rows [`classify`] produced — a batch containing destructive
/// tools reports a non-zero `destructive_count`, so a receipt can never
/// claim zero destructive tools over a list that contains them.
fn batch(tools: &[String], elevated: bool) -> Value {
    let rows: Vec<Value> = tools.iter().map(|tool| row(tool, elevated)).collect();
    let destructive_count = rows
        .iter()
        .filter(|entry| entry["classification"] == json!(DESTRUCTIVE))
        .count();
    let write_count = rows
        .iter()
        .filter(|entry| entry["classification"] == json!(WRITE))
        .count();
    let read_count = rows
        .iter()
        .filter(|entry| entry["classification"] == json!(READ))
        .count();
    let unreachable_count = rows
        .iter()
        .filter(|entry| entry["reachable"] == json!(false))
        .count();
    json!({
        "schema": SCHEMA,
        "ok": true,
        "status": "ok",
        "elevated": elevated,
        "total": rows.len(),
        "read_count": read_count,
        "write_count": write_count,
        "destructive_count": destructive_count,
        "unreachable_count": unreachable_count,
        "rows": rows,
    })
}

/// Read a batch of tool names for [`run`] from a JSON value that must be an
/// array of tool-name strings.
fn tools_from_value(value: &Value) -> Result<Vec<String>> {
    let items = value
        .as_array()
        .ok_or_else(|| anyhow!("'tools' must be an array"))?;
    let mut tools = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let tool = item
            .as_str()
            .ok_or_else(|| anyhow!("tools[{index}] must be a tool-name string"))?;
        tools.push(tool.to_string());
    }
    Ok(tools)
}

/// JSON-shaped entry point. Accepted shapes:
///
/// * `{"tool": "delete_file"}` classifies one tool at the default
///   (not elevated) elevation. The receipt names the classification, whether
///   the table names the tool exactly (`"known"`), whether it matched a
///   destructive pattern, and whether it is `"reachable"` at this elevation.
/// * `{"tool": "delete_file", "elevated": true}` — same, with elevation: a
///   destructive tool is reachable only in this shape.
/// * `{"class": "destructive", "elevated": false}` classifies one class
///   string directly; unknown class strings fall back to `"write"` the way
///   unknown tool names do.
/// * `{"tools": ["read_file", "delete_file"]}` (optionally with
///   `"elevated"`) classifies a batch; a top-level JSON array of tool-name
///   strings is the same batch at the default elevation.
///
/// A missing or wrongly typed tool is an error, never a classification: the
/// fail-closed default applies to unknown *names*, not to shapeless input.
pub fn run(args: &Value) -> Result<Value> {
    let elevated = elevated_from(args)?;
    if let Some(tools) = args.get("tools") {
        return Ok(batch(&tools_from_value(tools)?, elevated));
    }
    if args.is_array() {
        return Ok(batch(&tools_from_value(args)?, elevated));
    }
    if let Some(tool) = args
        .get("tool")
        .or_else(|| args.get("name"))
        .and_then(Value::as_str)
    {
        let mut receipt = row(tool, elevated);
        receipt["schema"] = json!(SCHEMA);
        receipt["ok"] = json!(true);
        receipt["status"] = json!("ok");
        return Ok(receipt);
    }
    if let Some(class) = args.get("class").and_then(Value::as_str) {
        let classification = normalise_class(class);
        return Ok(json!({
            "schema": SCHEMA,
            "ok": true,
            "status": "ok",
            "classification": classification,
            "class": classification,
            "requested_class": class,
            "known": class.trim().to_ascii_lowercase() == classification,
            "destructive": classification == DESTRUCTIVE,
            "elevated": elevated,
            "reachable": reachable(classification, elevated),
        }));
    }
    Err(anyhow!("missing 'tool' string"))
}
