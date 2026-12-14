//! Wave-6 MC-08 — Direct-file merge core for one host's MCP settings.
//!
//! This module is the merge-logic core only. It takes the text already in
//! the host's settings file, inserts or replaces one server entry in the
//! `mcpServers` object, and hands the merged JSON text back. It invokes no
//! host CLI, reads no file and writes no file: locating the settings file,
//! reading its current bytes, and writing the merged text back (atomically
//! or otherwise) remain the caller's job.
//!
//! The entry this module writes uses flat transport fields — `command`,
//! `args`, `env`, `disabled` and `alwaysAllow` sit side by side on the
//! entry itself, with no nested transport object. Every other server, and
//! every other top-level setting already in the file, is preserved
//! untouched; only the named server's entry is set or replaced.

use anyhow::{Result, anyhow};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-cline-writer/1";

/// The top-level object holding one entry per server in the settings file.
pub const SERVERS_KEY: &str = "mcpServers";

/// Check the inputs every entry point shares: a named server and a
/// non-empty argv whose first element (the command) is not blank.
fn validate(server: &str, argv: &[String]) -> std::result::Result<(), String> {
    if server.trim().is_empty() {
        return Err("server name must not be empty".to_string());
    }
    if argv.is_empty() || argv[0].trim().is_empty() {
        return Err("argv must name a command".to_string());
    }
    Ok(())
}

/// Build the flat entry stored under one server name: the command is the
/// first argv element, the rest are its arguments, and the remaining
/// transport fields are the empty/default values for a local stdio server.
fn flat_entry(argv: &[String]) -> Value {
    json!({
        "command": argv[0],
        "args": argv[1..],
        "env": {},
        "disabled": false,
        "alwaysAllow": [],
    })
}

/// Merge one server into the settings text already read from disk.
///
/// `existing` is the current file content: empty or whitespace-only text
/// starts from an empty object, and `{}` does the same. Invalid JSON, a
/// root that is not an object, or an `mcpServers` value that is not an
/// object are named errors rather than a guessed repair. All entries other
/// than `server` — other servers and unrelated top-level settings alike —
/// survive byte-for-byte at the value level; `server`'s own previous entry,
/// if any, is replaced wholesale by the flat entry for `argv`.
///
/// The returned text is compact JSON. Persisting it is the caller's job.
pub fn merge(existing: &str, server: &str, argv: &[String]) -> std::result::Result<String, String> {
    validate(server, argv)?;

    let mut root = if existing.trim().is_empty() {
        Map::new()
    } else {
        let value: Value = serde_json::from_str(existing)
            .map_err(|error| format!("existing config is not valid JSON: {error}"))?;
        match value {
            Value::Object(map) => map,
            _ => {
                return Err("existing config must be a JSON object".to_string());
            }
        }
    };

    let servers = root
        .entry(SERVERS_KEY.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let servers = match servers {
        Value::Object(map) => map,
        _ => {
            return Err(format!(
                "existing config: {SERVERS_KEY} must be a JSON object"
            ));
        }
    };
    servers.insert(server.to_string(), flat_entry(argv));

    serde_json::to_string(&Value::Object(root))
        .map_err(|error| format!("merged config does not serialize: {error}"))
}

/// The same merge over the plain string model: a list of
/// `(server, joined argv)` pairs in, the full merged list out.
///
/// Every existing key is preserved, only `server`'s value is set (to
/// `argv` joined with single spaces) or replaced, and the result is sorted
/// by key so two runs over the same input agree exactly. A repeated key in
/// `existing` keeps its last recorded value.
pub fn merge_map(
    existing: &[(String, String)],
    server: &str,
    argv: &[String],
) -> Vec<(String, String)> {
    let mut merged: BTreeMap<String, String> = BTreeMap::new();
    for (name, joined) in existing {
        merged.insert(name.clone(), joined.clone());
    }
    merged.insert(server.to_string(), argv.join(" "));
    merged.into_iter().collect()
}

/// JSON-shaped entry point over [`merge`].
///
/// Reads `server` (required string), `argv` (required array of strings)
/// and `existing` (optional settings text, empty when absent) from `args`.
/// The receipt carries the merged settings both parsed (`merged`) and as
/// text (`text`), the sorted server names now present, and the counts —
/// the same text [`merge`] returns, so a caller can write `text` straight
/// back to the file it read `existing` from.
pub fn run(args: &Value) -> Result<Value> {
    let server = args
        .get("server")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| anyhow!("'server' must be a non-empty string"))?
        .to_string();

    let argv_value = args
        .get("argv")
        .ok_or_else(|| anyhow!("'argv' must be an array of strings"))?;
    let argv_items = argv_value
        .as_array()
        .ok_or_else(|| anyhow!("'argv' must be an array of strings"))?;
    let mut argv: Vec<String> = Vec::with_capacity(argv_items.len());
    for item in argv_items {
        let part = item
            .as_str()
            .ok_or_else(|| anyhow!("'argv' must be an array of strings"))?;
        argv.push(part.to_string());
    }
    if argv.is_empty() || argv[0].trim().is_empty() {
        return Err(anyhow!("'argv' must name a command"));
    }

    let existing = match args.get("existing") {
        Some(value) => value
            .as_str()
            .ok_or_else(|| anyhow!("'existing' must be settings JSON text"))?
            .to_string(),
        None => String::new(),
    };
    let existing_servers = count_existing_servers(&existing)?;

    let text = merge(&existing, &server, &argv).map_err(|error| anyhow!(error))?;
    let merged: Value = serde_json::from_str(&text)
        .map_err(|error| anyhow!("merged config does not parse: {error}"))?;

    let mut names: Vec<String> = merged
        .get(SERVERS_KEY)
        .and_then(Value::as_object)
        .map(|servers| servers.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();

    Ok(json!({
        "schema": SCHEMA,
        "mode": "direct-file-merge",
        "server": server,
        "command": argv[0],
        "args": argv[1..],
        "ok": true,
        "merged": merged,
        "text": text,
        "servers": names,
        "counts": {
            "existing_servers": existing_servers,
            "servers": names.len(),
        },
    }))
}

/// Count the servers already in `existing` text, for the receipt. Empty
/// text counts zero; a present but malformed `mcpServers` is an error the
/// same way [`merge`] names it, never a guessed zero.
fn count_existing_servers(existing: &str) -> Result<usize> {
    if existing.trim().is_empty() {
        return Ok(0);
    }
    let value: Value = serde_json::from_str(existing)
        .map_err(|error| anyhow!("existing config is not valid JSON: {error}"))?;
    let root = value
        .as_object()
        .ok_or_else(|| anyhow!("existing config must be a JSON object"))?;
    match root.get(SERVERS_KEY) {
        Some(Value::Object(servers)) => Ok(servers.len()),
        Some(_) => Err(anyhow!(
            "existing config: {SERVERS_KEY} must be a JSON object"
        )),
        None => Ok(0),
    }
}
