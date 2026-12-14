//! Wave-6 P0-04 — MCP-audience-separation core: grade a caller-supplied
//! credential and target surface against the narrow audience and cap rules.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence. It is not
//! the cloud enforcement path: it signs no token, verifies no audience claim or
//! signature, reads no expiry and mints nothing. The caller supplies the
//! credential mode, its scope names and the surface being attempted; this
//! module only reports the verdict those supplied facts imply and names the
//! rule that refused it.
//!
//! The narrow rules mirrored here are the ones the item and its receipt name:
//! only a session credential is admitted to the general cloud API, a hosted
//! credential is confined to the metering lane, a static bearer reaches no
//! lane, an `mcp:read`-only credential stays read-capped until `mcp:write` is
//! supplied, a read-only approver cannot mint a write key, and a hosted or
//! static credential cannot mint a session.
//!
//! This module owns no files, clock, network or process. It is a pure function
//! of the JSON value passed to [`run`].

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

/// Schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-p0-04-mcp-audience/1";

/// Note carried by an honest empty receipt.
pub const EMPTY_NOTE: &str = "No credential or surface supplied: no verdict was made.";

const MODES: &[&str] = &["rs256_session", "hs256_hosted", "static_bearer"];
const SURFACES: &[&str] = &["cloud_api", "metering", "mcp_write", "mint"];

struct Credential<'a> {
    mode: &'a str,
    scopes: Vec<&'a str>,
}

/// Parse one caller-supplied credential and the surface it targets. A missing
/// or null credential or surface means no evidence and yields an honest empty
/// receipt; a malformed one is an error.
fn evidence_from(args: &Value) -> Result<Option<(Credential<'_>, &str)>> {
    let raw = match (args.get("credential"), args.get("surface")) {
        (None | Some(Value::Null), _) | (_, None | Some(Value::Null)) => return Ok(None),
        (Some(credential), Some(surface)) => (credential, surface),
    };
    let mode = raw
        .0
        .get("mode")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("MCP audience needs a credential 'mode'"))?;
    if !MODES.contains(&mode) {
        bail!("MCP audience credential mode is not one of the declared modes");
    }
    let scopes = match raw.0.get("scopes") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(rows)) => rows
            .iter()
            .map(|row| {
                row.as_str()
                    .ok_or_else(|| anyhow!("MCP audience 'scopes' entries must be strings"))
            })
            .collect::<Result<Vec<_>>>()?,
        Some(_) => bail!("MCP audience 'scopes' must be an array"),
    };
    let surface = raw
        .1
        .as_str()
        .ok_or_else(|| anyhow!("MCP audience 'surface' must be a string"))?;
    if !SURFACES.contains(&surface) {
        bail!("MCP audience surface is not one of the declared surfaces");
    }
    Ok(Some((Credential { mode, scopes }, surface)))
}

/// Read a caller-supplied mint scope, which must be `read` or `write`.
fn mint_scope<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    let scope = args
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("MCP audience mint needs a '{key}' string"))?;
    if !matches!(scope, "read" | "write") {
        bail!("MCP audience '{key}' must be read or write");
    }
    Ok(scope)
}

/// Grade one supplied credential/surface pair and return an audience receipt.
///
/// `args` is an object with a `credential` object (`mode`, `scopes`) and a
/// `surface` string; the `mint` surface also needs `requested_scope` and
/// `approver_scope`. Absence yields an honest empty receipt. `mcp_read_cap`
/// records that a supplied `mcp:read` scope has no matching `mcp:write`, and
/// `minted_scope` is populated only on the mint surface. Every refused case
/// carries named reasons; no token was verified here.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("MCP audience args must be a JSON object");
    }
    let Some((credential, surface)) = evidence_from(args)? else {
        return Ok(json!({
            "schema": SCHEMA,
            "status": "empty",
            "empty": true,
            "green": false,
            "decision": null,
            "mode": null,
            "surface": null,
            "scopes": [],
            "mcp_scope": false,
            "mcp_read_cap": false,
            "minted_scope": null,
            "reasons": [],
            "note": EMPTY_NOTE,
        }));
    };

    let has_read = credential.scopes.iter().any(|scope| *scope == "mcp:read");
    let has_write = credential.scopes.iter().any(|scope| *scope == "mcp:write");
    let mcp_scope = credential
        .scopes
        .iter()
        .any(|scope| scope.starts_with("mcp:"));
    let mcp_read_cap = has_read && !has_write;

    let mut reasons: Vec<&'static str> = Vec::new();
    let mut minted_scope = Value::Null;
    match surface {
        "cloud_api" => match credential.mode {
            "rs256_session" => {}
            "hs256_hosted" => reasons.push("hosted_jwt_rejected_on_cloud_api"),
            "static_bearer" => reasons.push("static_bearer_rejected"),
            _ => bail!("invalid_state_invariant: mode was not a declared mode"),
        },
        "metering" => {
            if credential.mode == "static_bearer" {
                reasons.push("static_bearer_rejected_on_metering");
            }
        }
        "mcp_write" => {
            if credential.mode == "static_bearer" {
                reasons.push("static_bearer_rejected");
            }
            if mcp_read_cap {
                reasons.push("mcp_read_cap_blocks_write");
            }
        }
        "mint" => {
            if credential.mode != "rs256_session" {
                reasons.push("non_session_cannot_mint");
            }
            let requested = mint_scope(args, "requested_scope")?;
            let approver = mint_scope(args, "approver_scope")?;
            let capped = requested == "write" && approver == "read";
            minted_scope = json!(if capped { "read" } else { requested });
            if capped {
                reasons.push("read_only_cannot_mint_write");
            }
        }
        _ => bail!("invalid_state_invariant: surface was not a declared surface"),
    }

    let allowed = reasons.is_empty();
    Ok(json!({
        "schema": SCHEMA,
        "status": if allowed { "pass" } else { "refusal" },
        "empty": false,
        "green": allowed,
        "decision": if allowed { "allow" } else { "deny" },
        "mode": credential.mode,
        "surface": surface,
        "scopes": credential.scopes,
        "mcp_scope": mcp_scope,
        "mcp_read_cap": mcp_read_cap,
        "minted_scope": minted_scope,
        "reasons": reasons,
        "note": "This grades caller-supplied mode and scope evidence only; no token was verified.",
    }))
}
