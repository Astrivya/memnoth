//! Wave-6 MC-11 — Standalone YAML block core: render one server entry as a self-contained
//! block, with a per-server working directory.
//!
//! The caller supplies one [`Server`] and gets back only that server's block.
//! Nothing here reads, merges into, or rewrites an existing document, so the
//! block can be placed by whoever owns the surrounding file. [`render`] is
//! pure: it touches no files and no environment.
//!
//! Environment entries are references, never values. A reference is the name
//! of a variable the caller will resolve later, so a literal `NAME=value`
//! entry is refused and the refusal names the key only — never the value.

use anyhow::{anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-continue-block/1";

/// One server entry to render as a standalone YAML block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    /// Server name. Must not be empty.
    pub name: String,
    /// Command that launches the server.
    pub command: String,
    /// Working directory for this server alone.
    pub cwd: String,
    /// Environment variable names to pass through, by reference only.
    pub env_refs: Vec<String>,
}

/// Render `s` as a standalone YAML block with `name`, `command`, `cwd` and
/// `env` lines, in that order. The `cwd` line is always present so the
/// working directory travels with this server rather than with the file the
/// block lands in.
///
/// Refused, with the key named but no value shown: an empty `name`, an empty
/// `command`, a blank environment reference, and any reference carrying a
/// literal value in `NAME=value` form.
pub fn render(s: &Server) -> Result<String, String> {
    if s.name.trim().is_empty() {
        return Err("server name must not be empty".to_string());
    }
    if s.command.trim().is_empty() {
        return Err("server command must not be empty".to_string());
    }
    for env_ref in &s.env_refs {
        let reference = env_ref.trim();
        if reference.is_empty() {
            return Err("env reference must not be empty".to_string());
        }
        if let Some((key, _value)) = reference.split_once('=') {
            let key = key.trim();
            if key.is_empty() {
                return Err("env reference carries a literal value with no key".to_string());
            }
            return Err(format!(
                "env reference `{key}` carries a literal value; pass the reference name only"
            ));
        }
    }

    let mut out = String::new();
    out.push_str(&format!("name: {}\n", quoted(s.name.trim())));
    out.push_str(&format!("command: {}\n", quoted(s.command.trim())));
    out.push_str(&format!("cwd: {}\n", quoted(s.cwd.trim())));
    if s.env_refs.is_empty() {
        out.push_str("env: []\n");
    } else {
        out.push_str("env:\n");
        for env_ref in &s.env_refs {
            out.push_str(&format!("  - {}\n", quoted(env_ref.trim())));
        }
    }
    Ok(out)
}

/// CLI-shaped entry point: read one server from a JSON object and return the
/// rendered block as a receipt.
///
/// The object is either the server itself — `{name, command, cwd, env_refs}`
/// — or wraps it under `server`. `cwd` may be absent or null, meaning the cwd
/// line renders empty; `env_refs` may be absent or null, meaning no entries.
/// The receipt carries the rendered `block` plus the name, command, cwd and
/// references it came from, and never an environment value. Malformed input
/// is an error, never an empty block.
pub fn run(input: &Value) -> anyhow::Result<Value> {
    if !input.is_object() {
        bail!("a standalone block call needs a JSON object");
    }
    let server_value = match input.get("server") {
        None | Some(Value::Null) => input,
        Some(nested @ Value::Object(_)) => nested,
        Some(_) => bail!("`server` must be an object"),
    };
    let server = Server {
        name: string_field(server_value, "name")?,
        command: string_field(server_value, "command")?,
        cwd: optional_string_field(server_value, "cwd")?,
        env_refs: string_array_field(server_value, "env_refs")?,
    };
    let block = render(&server).map_err(anyhow::Error::msg)?;
    Ok(json!({
        "schema": SCHEMA,
        "block": block,
        "name": server.name,
        "command": server.command,
        "cwd": server.cwd,
        "env_refs": server.env_refs,
    }))
}

/// Quote `value` as a YAML double-quoted scalar.
fn quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// Read a required string field.
fn string_field(input: &Value, key: &str) -> anyhow::Result<String> {
    match input.get(key) {
        Some(Value::String(value)) => Ok(value.clone()),
        _ => Err(anyhow!("`{key}` must be a string")),
    }
}

/// Read an optional string field; absent or null means empty.
fn optional_string_field(input: &Value, key: &str) -> anyhow::Result<String> {
    match input.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(value)) => Ok(value.clone()),
        _ => Err(anyhow!("`{key}` must be a string")),
    }
}

/// Read an optional array-of-strings field; absent or null means empty.
fn string_array_field(input: &Value, key: &str) -> anyhow::Result<Vec<String>> {
    let entries = match input.get(key) {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(entries)) => entries,
        Some(_) => bail!("`{key}` must be an array of strings"),
    };
    entries
        .iter()
        .map(|entry| match entry {
            Value::String(value) => Ok(value.clone()),
            _ => Err(anyhow!("`{key}` must be an array of strings")),
        })
        .collect()
}
