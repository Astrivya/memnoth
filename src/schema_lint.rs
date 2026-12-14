//! Wave-6 MC-23 tools-schema-compat core: lint caller-supplied tool schemas
//! across profiles, with named failures and no green claim behind an empty
//! input.
//!
//! The backlog item names a 12-rule lint (L1–L12) over all profiles. This
//! module enforces only the checks the item text actually specifies, by the
//! names that text gives them: closed inputs (`additionalProperties: false`),
//! an honest destructive set, structured `kg_more.args`, and advertised
//! bytes truth. It never claims that an unlisted rule passed.
//!
//! This module does no I/O. It spawns no process, opens no socket, reads no
//! config, reads no clock, and measures no real server. A caller supplies
//! profiles (each with a name and a list of tool objects) and the honest
//! destructive set; the lint is a pure function of those inputs.
//!
//! Two properties are load-bearing:
//!
//! * **Failures are named, never folded into a green.** Each failing tool
//!   contributes one `{profile, tool, check, reason}` row; a hidden
//!   destructive tool is named rather than silently dropped.
//! * **An empty input is honest.** With no tools to lint, [`run`] reports
//!   `empty` — never a clean-looking `pass` with nothing behind it.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-tools-schema-lint/1";

/// The checks this core runs, by the names the item text gives them.
///
/// The item names a 12-rule lint (L1–L12) but does not map these checks to
/// rule numbers, so none are assigned here: claiming a number would invent
/// a contract the item text does not state.
pub const CHECKS: &[&str] = &[
    "closed_inputs",
    "honest_destructive",
    "kg_more_args_structured",
    "advertised_bytes_truth",
];

/// One honest line for an input with no tools to lint.
pub const EMPTY_NOTE: &str =
    "No tools supplied: nothing was linted, so no clean result is claimed.";

/// One profile: its label and the tool objects a caller wants linted.
struct Profile<'a> {
    name: String,
    tools: Vec<&'a Value>,
}

/// Parse the caller's profile list. A missing `profiles` key means no
/// profiles; a malformed one is a named error, not an empty-looking receipt.
fn profiles_from(args: &Value) -> Result<Vec<Profile<'_>>> {
    let Some(raw) = args.get("profiles") else {
        return Ok(Vec::new());
    };
    let array = raw
        .as_array()
        .ok_or_else(|| anyhow!("schema lint profiles must be an array"))?;
    let mut profiles = Vec::with_capacity(array.len());
    for entry in array {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| anyhow!("schema lint profile needs a non-empty name"))?;
        let tools = match entry.get("tools") {
            Some(Value::Array(tools)) => tools.iter().collect(),
            None => Vec::new(),
            Some(_) => bail!("schema lint profile tools must be an array"),
        };
        profiles.push(Profile {
            name: name.to_string(),
            tools,
        });
    }
    Ok(profiles)
}

/// The caller-supplied honest destructive set: tool names that really do
/// carry out a destructive action. A missing set is empty, never a wildcard.
fn destructive_from(args: &Value) -> Result<Vec<&str>> {
    let Some(raw) = args.get("destructive") else {
        return Ok(Vec::new());
    };
    let array = raw
        .as_array()
        .ok_or_else(|| anyhow!("schema lint destructive set must be an array"))?;
    array
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .ok_or_else(|| anyhow!("schema lint destructive names must be strings"))
        })
        .collect()
}

/// Every check one tool fails, as `(check, reason)` pairs in a fixed order.
///
/// A non-object tool fails the checks that need structure rather than being
/// dropped, so a malformed tool can never pass the lint by disappearing.
fn failures_for<'a>(
    tool: &'a Value,
    name: &str,
    honest: &[&str],
) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();

    // closed inputs: an object schema carrying `additionalProperties: false`.
    let closed = tool
        .get("inputSchema")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("additionalProperties"))
        == Some(&Value::Bool(false));
    if !closed {
        out.push(("closed_inputs", "input_not_closed"));
    }

    // honest destructive set: the declared hint and the supplied set must
    // agree in both directions. A hidden destructive tool is named, not
    // silently accepted.
    let declared = tool
        .get("destructiveHint")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let listed = honest.iter().any(|entry| *entry == name);
    match (declared, listed) {
        (true, false) => out.push(("honest_destructive", "destructive_claim_not_in_honest_set")),
        (false, true) => out.push(("honest_destructive", "destructive_tool_missing_hint")),
        _ => {}
    }

    // structured `kg_more.args`: a structured value, not a bare string or
    // null. Other tools are not subject to this check.
    if name == "kg_more" {
        let structured = tool
            .get("args")
            .is_some_and(|args| args.is_object() || args.is_array());
        if !structured {
            out.push(("kg_more_args_structured", "kg_more_args_not_structured"));
        }
    }

    // advertised bytes truth: the advertised count must equal the serialized
    // byte length of this tool's input schema, exactly as supplied.
    let truthful = tool
        .get("advertised_bytes")
        .and_then(Value::as_u64)
        .zip(serde_json::to_string(tool.get("inputSchema").unwrap_or(&Value::Null)).ok())
        .is_some_and(|(advertised, serialized)| advertised as usize == serialized.len());
    if !truthful {
        out.push(("advertised_bytes_truth", "advertised_bytes_mismatch"));
    }

    out
}

/// Lint caller-supplied tool schemas across profiles and return an auditable
/// receipt. Pure and offline; two calls with the same args are identical.
///
/// `args` is a JSON object with two optional keys:
///
/// * `profiles` — array of `{name, tools}` objects, `tools` being an array of
///   tool objects (default empty).
/// * `destructive` — array of honestly destructive tool names (default empty).
///
/// The receipt carries a per-profile verdict and one named row per failed
/// check. With no tools it reports `empty`; otherwise it reports `pass` only
/// when every check on every tool holds, and `refusal` when any does not.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("schema lint args must be a JSON object");
    }

    let profiles = profiles_from(args)?;
    let honest = destructive_from(args)?;

    let tool_count: usize = profiles.iter().map(|profile| profile.tools.len()).sum();
    if tool_count == 0 {
        return Ok(json!({
            "schema": SCHEMA,
            "offline": true,
            "deterministic": true,
            "status": "empty",
            "empty": true,
            "green": false,
            "checks_run": CHECKS,
            "profile_count": profiles.len(),
            "tool_count": 0,
            "profiles": [],
            "failures": [],
            "note": EMPTY_NOTE,
        }));
    }

    let mut failures = Vec::new();
    let mut profile_rows = Vec::with_capacity(profiles.len());
    for profile in &profiles {
        let mut profile_failures = 0usize;
        for tool in &profile.tools {
            let name = tool.get("name").and_then(Value::as_str).unwrap_or("");
            for (check, reason) in failures_for(tool, name, &honest) {
                failures.push(json!({
                    "profile": profile.name,
                    "tool": name,
                    "check": check,
                    "reason": reason,
                }));
                profile_failures += 1;
            }
        }
        profile_rows.push(json!({
            "name": profile.name,
            "tool_count": profile.tools.len(),
            "failed": profile_failures > 0,
        }));
    }

    let green = failures.is_empty();
    Ok(json!({
        "schema": SCHEMA,
        "offline": true,
        "deterministic": true,
        "status": if green { "pass" } else { "refusal" },
        "empty": false,
        "green": green,
        "checks_run": CHECKS,
        "profile_count": profiles.len(),
        "tool_count": tool_count,
        "profiles": profile_rows,
        "failures": failures,
        "note": if green {
            "Every supplied tool passed every check this core enforces; no unlisted rule is claimed."
        } else {
            "Named checks failed: each failing tool is listed with its check and reason."
        },
    }))
}
