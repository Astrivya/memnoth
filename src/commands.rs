use anyhow::{Context, Result};
use memnoth_capability::Profile;
use memnoth_skills::{SkillCommand as SkillsSkillCommand, execute_skill_command};

use crate::auth::{auth_status, login, logout, whoami};
use crate::cli::{
    AuthCommand, ConnectCommand, KgCommand, McpCommand, McpProfileCommand, SkillCommand,
    TeamLocalCommand, TeamsCommand, VaultCommand, Verb,
};
use crate::completion::{Shell, install, render_completions, uninstall};
use crate::context::AppContext;
use crate::output::{ErrorOutcome, ExitCode, Outcome, confirm};
use serde_json::json;

use crate::{
    acp, agents, audit_cmd, automation, bench, billing, budget, cloud, config_cmd, connect, demo,
    docs, doctor, extension, feedback, keys, kg, mcp, open, org, projects, receipt, sandbox, serve,
    session_cmd, setup, team, teams, telemetry, trust, update_cmd, vault, watch, worktree,
};
/// Convert a `serde_json` value into the comparison-pages core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn comparison_pages_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::comparison_pages::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::comparison_pages::Value::Null,
        serde_json::Value::Bool(flag) => crate::comparison_pages::Value::Bool(*flag),
        serde_json::Value::Number(number) => {
            crate::comparison_pages::Value::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("comparison-pages numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => crate::comparison_pages::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::comparison_pages::Value::Arr(
            items
                .iter()
                .map(comparison_pages_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::comparison_pages::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), comparison_pages_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Convert a `serde_json` value into the cross-host-receipts core's own
/// `Value`. Numbers must be unsigned integers; anything else is refused.
fn cross_host_receipts_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::cross_host_receipts::Value> {
    use crate::cross_host_receipts::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("cross-host-receipts numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(cross_host_receipts_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), cross_host_receipts_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one comparison-pages request and return its receipt as JSON.
fn comparison_pages_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::comparison_pages::run(&comparison_pages_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("comparison-pages result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the temporal-rectangle core's own `Value`.
/// The core has no array variant, so an array is refused at the edge.
fn temporal_rectangle_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::temporal_rectangle::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::temporal_rectangle::Value::Null,
        serde_json::Value::Bool(flag) => crate::temporal_rectangle::Value::Bool(*flag),
        serde_json::Value::Number(number) => {
            crate::temporal_rectangle::Value::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("temporal-rectangle numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => crate::temporal_rectangle::Value::Str(text.clone()),
        serde_json::Value::Array(_) => {
            return Err(anyhow::anyhow!(
                "temporal-rectangle input must not contain arrays"
            ));
        }
        serde_json::Value::Object(fields) => crate::temporal_rectangle::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), temporal_rectangle_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .collect(),
        ),
    })
}

/// Render a temporal-rectangle receipt value as `serde_json`.
fn temporal_rectangle_value_to_serde(
    value: &crate::temporal_rectangle::Value,
) -> serde_json::Value {
    match value {
        crate::temporal_rectangle::Value::Null => serde_json::Value::Null,
        crate::temporal_rectangle::Value::Bool(flag) => serde_json::Value::Bool(*flag),
        crate::temporal_rectangle::Value::Num(number) => json!(*number),
        crate::temporal_rectangle::Value::Str(text) => serde_json::Value::String(text.clone()),
        crate::temporal_rectangle::Value::Obj(fields) => serde_json::Value::Object(
            fields
                .iter()
                .map(|(name, item)| (name.clone(), temporal_rectangle_value_to_serde(item)))
                .collect(),
        ),
    }
}

/// Run one temporal-rectangle request and return its receipt as JSON.
fn temporal_rectangle_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::temporal_rectangle::run(&temporal_rectangle_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(temporal_rectangle_value_to_serde(&result))
}

/// Convert a `serde_json` value into the shadow-git core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn shadow_git_value_from_serde(value: &serde_json::Value) -> Result<crate::shadow_git::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::shadow_git::Value::Null,
        serde_json::Value::Bool(flag) => crate::shadow_git::Value::Bool(*flag),
        serde_json::Value::Number(number) => crate::shadow_git::Value::Num(
            number
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("shadow-git numbers must be unsigned integers"))?,
        ),
        serde_json::Value::String(text) => crate::shadow_git::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::shadow_git::Value::Arr(
            items
                .iter()
                .map(shadow_git_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::shadow_git::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), shadow_git_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one shadow-git request and return its receipt as JSON.
fn shadow_git_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::shadow_git::run(&shadow_git_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("shadow-git result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the rehearsal core's own `Value`.
///
/// The core stays dependency-free, so the wire conversion lives here at the
/// dispatch edge. Numbers must be unsigned integers: a prediction receipt
/// only ever carries counts, and anything else is not a receipt this core made.
fn rehearsals_value_from_serde(value: &serde_json::Value) -> Result<crate::rehearsals::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::rehearsals::Value::Null,
        serde_json::Value::Bool(flag) => crate::rehearsals::Value::Bool(*flag),
        serde_json::Value::Number(number) => {
            crate::rehearsals::Value::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("rehearsals receipt numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => crate::rehearsals::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::rehearsals::Value::Arr(
            items
                .iter()
                .map(rehearsals_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::rehearsals::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), rehearsals_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one rehearsal from its JSON argument: predict from an `incident`
/// bundle and replay that receipt, or replay a supplied receipt as-is.
fn rehearsals_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = match value.get("incident").and_then(serde_json::Value::as_str) {
        Some(incident) => crate::rehearsals::run(&crate::rehearsals::predict(incident))?,
        None => crate::rehearsals::run(&rehearsals_value_from_serde(value)?)?,
    };
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("rehearsals result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the self-healing core's own `Value`.
///
/// The core stays dependency-free, so the wire conversion lives here at the
/// dispatch edge. Numbers must be unsigned integers: a heal receipt only ever
/// carries counts, and anything else is not a receipt this core made.
fn self_healing_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::self_healing_graph::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::self_healing_graph::Value::Null,
        serde_json::Value::Bool(flag) => crate::self_healing_graph::Value::Bool(*flag),
        serde_json::Value::Number(number) => {
            crate::self_healing_graph::Value::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("self-healing receipt numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => crate::self_healing_graph::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::self_healing_graph::Value::Arr(
            items
                .iter()
                .map(self_healing_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::self_healing_graph::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), self_healing_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run the self-healing graph over one edges JSON value: a bare array of
/// `[source, target, tier]` rows, or an object with an `edges` array.
fn self_healing_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let value = if value.is_array() {
        json!({ "edges": value })
    } else {
        value.clone()
    };
    let result = crate::self_healing_graph::run(&self_healing_value_from_serde(&value)?)
        .map_err(|error| anyhow::anyhow!("{}", error.message()))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("self-healing result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the allowlist-export core's own `Value`.
///
/// The core stays dependency-free and has no null, so the wire conversion
/// lives here at the dispatch edge. Numbers must be unsigned integers:
/// tool permits carry only names, hints and a destructive flag, and
/// anything else is a caller error, never a guess at safe.
fn allowlist_export_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::allowlist_export::Value> {
    Ok(match value {
        serde_json::Value::Null => {
            return Err(anyhow::anyhow!(
                "allowlist-export input must not contain null"
            ));
        }
        serde_json::Value::Bool(flag) => crate::allowlist_export::Value::Bool(*flag),
        serde_json::Value::Number(number) => {
            crate::allowlist_export::Value::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("allowlist-export numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => crate::allowlist_export::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::allowlist_export::Value::Arr(
            items
                .iter()
                .map(allowlist_export_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::allowlist_export::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), allowlist_export_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// `mn allowlist-export '<json>'` — export non-destructive tools from one
/// tools JSON argument; destructive tools are excluded and named, never
/// exported as safe.
fn run_allowlist_export(args: &crate::cli::AllowlistExportArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid allowlist-export arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local =
        allowlist_export_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::allowlist_export::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("allowlist-export", text, data))
}

/// `mn custody-badges '<json>'` — custody badges for one entries JSON
/// argument: names only, never a secret value.
fn run_custody_badges(args: &crate::cli::CustodyBadgesArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid custody-badges arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::custody_badges::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("custody-badges", text, data))
}

/// `mn capability-receipt '<json>'` — hosted capability receipt from one
/// scopes/meter/charged JSON argument. The core reads only scopes and
/// meter numbers, so any `token_secret` field is ignored, never echoed.
fn run_capability_receipt(
    args: &crate::cli::CapabilityReceiptArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid capability-receipt arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::capability_receipt::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("capability-receipt", text, data))
}

/// `mn catalogue-entry '<json>'` — translate one catalogue entry into a
/// receipt: npm requires an exact pin, http passes through, others refused.
fn run_catalogue_entry(args: &crate::cli::CatalogueEntryArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid catalogue-entry arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::catalogue_entry::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("catalogue-entry", text, data))
}

/// `mn cliff-identity-probe '<json>'` — prove a repo re-resolved to the same
/// vault at two distinct times at or before the supplied cliff deadline.
fn run_cliff_identity_probe(
    args: &crate::cli::CliffIdentityProbeArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid cliff-identity-probe arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data =
        crate::cliff_identity_probe::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("cliff-identity-probe", text, data))
}

/// Convert a `serde_json` value into the audience-kid core's own `Value`.
/// Numbers must be unsigned integers: an admission receipt carries only
/// non-negative sequence values.
fn audience_kid_value_from_serde(value: &serde_json::Value) -> Result<crate::audience_kid::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::audience_kid::Value::Null,
        serde_json::Value::Bool(flag) => crate::audience_kid::Value::Bool(*flag),
        serde_json::Value::Number(number) => crate::audience_kid::Value::Num(
            number
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("audience-kid numbers must be unsigned integers"))?,
        ),
        serde_json::Value::String(text) => crate::audience_kid::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::audience_kid::Value::Arr(
            items
                .iter()
                .map(audience_kid_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::audience_kid::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), audience_kid_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// `mn audience-kid '<json>'` — judge one token for audience/key/revocation.
/// A refused token is still an `Ok` receipt carrying `admitted: false`.
fn run_audience_kid(args: &crate::cli::AudienceKidArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid audience-kid arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = audience_kid_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::audience_kid::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("audience-kid", text, data))
}

/// Convert a `serde_json` value into the integrations core's own `Value`.
///
/// The core stays dependency-free, so the wire conversion lives here at the
/// dispatch edge. Numbers must be integers: connector and item payloads are
/// names, flags and strings, and a float here is a caller error, not a guess.
fn integrations_value_from_serde(value: &serde_json::Value) -> Result<crate::integrations::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::integrations::Value::Null,
        serde_json::Value::Bool(flag) => crate::integrations::Value::Bool(*flag),
        serde_json::Value::Number(number) => crate::integrations::Value::Num(
            number
                .as_i64()
                .or_else(|| number.as_u64().and_then(|u| i64::try_from(u).ok()))
                .ok_or_else(|| anyhow::anyhow!("integrations numbers must be integers"))?,
        ),
        serde_json::Value::String(text) => crate::integrations::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::integrations::Value::Arr(
            items
                .iter()
                .map(integrations_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::integrations::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), integrations_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Parse one explicit boolean flag value (`true`/`false`, any case).
fn parse_bool_flag(value: &str, flag: &str) -> Result<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(anyhow::anyhow!(
            "{flag} must be true or false, got {other:?}"
        )),
    }
}

/// Parse one explicit unsigned-integer flag value.
fn parse_u64_flag(value: &str, flag: &str) -> Result<u64> {
    value
        .trim()
        .parse::<u64>()
        .map_err(|_| anyhow::anyhow!("{flag} must be a non-negative integer"))
}

/// Convert a `serde_json` value into the dual-harness core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn dual_harness_value_from_serde(value: &serde_json::Value) -> Result<crate::dual_harness::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::dual_harness::Value::Null,
        serde_json::Value::Bool(flag) => crate::dual_harness::Value::Bool(*flag),
        serde_json::Value::Number(number) => crate::dual_harness::Value::Num(
            number
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("dual-harness numbers must be unsigned integers"))?,
        ),
        serde_json::Value::String(text) => crate::dual_harness::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::dual_harness::Value::Arr(
            items
                .iter()
                .map(dual_harness_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::dual_harness::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), dual_harness_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run the dual-harness receipt over one harnesses JSON value.
fn dual_harness_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::dual_harness::run(&dual_harness_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{}", error.message()))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("dual-harness result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the enabled-emission core's own `Value`.
/// That core carries only booleans, unsigned integers, strings and flat
/// objects, so nulls and arrays are refused at the edge.
fn enabled_emission_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::enabled_emission::Value> {
    Ok(match value {
        serde_json::Value::Bool(flag) => crate::enabled_emission::Value::Bool(*flag),
        serde_json::Value::Number(number) => {
            crate::enabled_emission::Value::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("enabled-emission numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => crate::enabled_emission::Value::Str(text.clone()),
        serde_json::Value::Object(fields) => crate::enabled_emission::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), enabled_emission_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Null | serde_json::Value::Array(_) => {
            anyhow::bail!("enabled-emission arguments must be a flat JSON object")
        }
    })
}

/// Build the enabled-emission request object: the positional JSON object (or
/// an empty one) with explicit flags winning over it. The `timeout` alias is
/// folded into `timeout_ms` when the long name is absent.
fn enabled_emission_args_value(
    args: &crate::cli::EnabledEmissionArgs,
) -> Result<serde_json::Value> {
    let mut object = match &args.input {
        Some(raw) => {
            let parsed: serde_json::Value =
                serde_json::from_str(raw).context("invalid enabled-emission arguments")?;
            match parsed {
                serde_json::Value::Object(fields) => fields,
                _ => {
                    return Err(anyhow::anyhow!(
                        "enabled-emission input must be a JSON object with kind, enabled, timeout_ms and direct"
                    ));
                }
            }
        }
        None => serde_json::Map::new(),
    };
    if !object.contains_key("timeout_ms")
        && let Some(timeout) = object.remove("timeout")
    {
        object.insert("timeout_ms".to_string(), timeout);
    }
    if let Some(kind) = &args.kind {
        object.insert("kind".to_string(), json!(kind));
    }
    if let Some(enabled) = &args.enabled {
        object.insert(
            "enabled".to_string(),
            json!(parse_bool_flag(enabled, "--enabled")?),
        );
    }
    if let Some(timeout_ms) = &args.timeout_ms {
        object.insert(
            "timeout_ms".to_string(),
            json!(parse_u64_flag(timeout_ms, "--timeout-ms")?),
        );
    }
    if let Some(direct) = &args.direct {
        object.insert(
            "direct".to_string(),
            json!(parse_bool_flag(direct, "--direct")?),
        );
    }
    Ok(serde_json::Value::Object(object))
}

/// Run one enabled-emission request and return its receipt as JSON.
fn enabled_emission_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::enabled_emission::run(&enabled_emission_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json())
        .map_err(|error| anyhow::anyhow!("enabled-emission result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the V2-fields core's own `Value`.
fn v2_fields_value_from_serde(value: &serde_json::Value) -> Result<crate::v2_fields::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::v2_fields::Value::Null,
        serde_json::Value::Bool(flag) => crate::v2_fields::Value::Bool(*flag),
        serde_json::Value::Number(number) => crate::v2_fields::Value::Num(
            number
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("v2-fields numbers must be unsigned integers"))?,
        ),
        serde_json::Value::String(text) => crate::v2_fields::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::v2_fields::Value::Arr(
            items
                .iter()
                .map(v2_fields_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::v2_fields::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), v2_fields_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run the V2-fields emission over one fields JSON value.
fn v2_fields_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::v2_fields::run(&v2_fields_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json())
        .map_err(|error| anyhow::anyhow!("v2-fields result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the timeout-policy core's own `Value`.
fn timeout_policy_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::timeout_policy::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::timeout_policy::Value::Null,
        serde_json::Value::Bool(flag) => crate::timeout_policy::Value::Bool(*flag),
        serde_json::Value::Number(number) => {
            crate::timeout_policy::Value::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("timeout-policy numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => crate::timeout_policy::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::timeout_policy::Value::Arr(
            items
                .iter()
                .map(timeout_policy_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::timeout_policy::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), timeout_policy_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Build the timeout-policy request object: the positional JSON object (or
/// an empty one) with explicit flags winning over it. The `startup` and
/// `call` aliases fold into their long names when those are absent.
fn timeout_policy_args_value(args: &crate::cli::TimeoutPolicyArgs) -> Result<serde_json::Value> {
    let mut object = match &args.input {
        Some(raw) => {
            let parsed: serde_json::Value =
                serde_json::from_str(raw).context("invalid timeout-policy arguments")?;
            match parsed {
                serde_json::Value::Object(fields) => fields,
                _ => {
                    return Err(anyhow::anyhow!(
                        "timeout-policy input must be a JSON object with startup_timeout_ms, call_timeout_ms, read_only and mutating"
                    ));
                }
            }
        }
        None => serde_json::Map::new(),
    };
    for (alias, long) in [
        ("startup", "startup_timeout_ms"),
        ("call", "call_timeout_ms"),
    ] {
        if !object.contains_key(long)
            && let Some(value) = object.remove(alias)
        {
            object.insert(long.to_string(), value);
        }
    }
    if let Some(startup) = &args.startup_timeout_ms {
        object.insert(
            "startup_timeout_ms".to_string(),
            json!(parse_u64_flag(startup, "--startup-ms")?),
        );
    }
    if let Some(call) = &args.call_timeout_ms {
        object.insert(
            "call_timeout_ms".to_string(),
            json!(parse_u64_flag(call, "--call-ms")?),
        );
    }
    if let Some(read_only) = &args.read_only {
        object.insert(
            "read_only".to_string(),
            json!(parse_bool_flag(read_only, "--read-only")?),
        );
    }
    if let Some(mutating) = &args.mutating {
        let parsed: serde_json::Value =
            serde_json::from_str(mutating).context("invalid --mutating JSON")?;
        object.insert("mutating".to_string(), parsed);
    }
    if let Some(approval) = &args.approval {
        object.insert("approval".to_string(), json!(approval));
    }
    Ok(serde_json::Value::Object(object))
}

/// Run one timeout-policy request and return its receipt as JSON.
fn timeout_policy_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::timeout_policy::run(&timeout_policy_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json())
        .map_err(|error| anyhow::anyhow!("timeout-policy result was not valid JSON: {error}"))
}

/// Run the provenance-chain walk over one steps JSON value.
///
/// Accepts a bare steps array or an object with a `steps` array. Each step is
/// `{id, from, to, hash}`; a step without a `hash` is sealed from the object's
/// `secret` when one is given. The receipt carries the walked hashes and,
/// when `secret` plus `verify_id` are given, the offline per-step verdict.
/// A walk that does not reach the terminal is an error, never a receipt.
fn provenance_chain_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let secret = value.get("secret").and_then(serde_json::Value::as_str);
    let rows = value
        .as_array()
        .or_else(|| value.get("steps").and_then(serde_json::Value::as_array))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "provenance-chain needs a steps array of {{id, from, to, hash}} objects"
            )
        })?;
    let mut steps = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let id = row
            .get("id")
            .and_then(serde_json::Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| anyhow::anyhow!("provenance step {index} needs a non-empty id"))?;
        let text = |name: &str| -> Result<String> {
            match row.get(name) {
                None | Some(serde_json::Value::Null) => Ok(String::new()),
                Some(serde_json::Value::String(text)) => Ok(text.clone()),
                Some(_) => Err(anyhow::anyhow!(
                    "provenance step {index} \"{name}\" must be a string"
                )),
            }
        };
        let from = text("from")?;
        let to = text("to")?;
        let hash = text("hash")?;
        let step = if hash.is_empty() {
            match secret {
                Some(secret) => crate::provenance_chain::seal(id, &from, &to, secret),
                None => {
                    return Err(anyhow::anyhow!(
                        "provenance step {index} needs a hash (or a secret to seal it)"
                    ));
                }
            }
        } else {
            crate::provenance_chain::Step {
                id: id.to_string(),
                from,
                to,
                hash,
            }
        };
        steps.push(step);
    }
    let hashes = crate::provenance_chain::chain(&steps)
        .map_err(|error| anyhow::anyhow!("provenance chain does not walk: {error}"))?;
    let verified = match (
        secret,
        value.get("verify_id").and_then(serde_json::Value::as_str),
    ) {
        (Some(secret), Some(id)) => Some(crate::provenance_chain::verify_at(&steps, id, secret)),
        _ => None,
    };
    Ok(json!({
        "kind": "provenance_chain",
        "step_count": steps.len(),
        "hashes": hashes,
        "walkable": true,
        "verified": verified,
    }))
}

/// Convert a `serde_json` value into the MCP firewall core's own `Value`.
///
/// The core stays dependency-free, so the wire conversion lives here at the
/// dispatch edge. Its shape has no null, so a null anywhere in the argument
/// is an error rather than a silent admission; numbers must be unsigned.
fn mcp_firewall_value_from_serde(value: &serde_json::Value) -> Result<crate::mcp_firewall::Value> {
    use crate::mcp_firewall::Value as FirewallValue;
    Ok(match value {
        serde_json::Value::Bool(flag) => FirewallValue::Bool(*flag),
        serde_json::Value::Number(number) => FirewallValue::Num(
            number
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("mcp-firewall numbers must be unsigned integers"))?,
        ),
        serde_json::Value::String(text) => FirewallValue::Str(text.clone()),
        serde_json::Value::Array(items) => FirewallValue::Arr(
            items
                .iter()
                .map(mcp_firewall_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => FirewallValue::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), mcp_firewall_value_from_serde(item)?)))
                .collect::<Result<std::collections::BTreeMap<_, _>>>()?,
        ),
        serde_json::Value::Null => {
            anyhow::bail!("mcp-firewall arguments must not contain null")
        }
    })
}

/// Convert an MCP firewall receipt back into a `serde_json` value.
fn mcp_firewall_value_to_serde(value: &crate::mcp_firewall::Value) -> serde_json::Value {
    use crate::mcp_firewall::Value as FirewallValue;
    match value {
        FirewallValue::Bool(flag) => serde_json::Value::Bool(*flag),
        FirewallValue::Num(number) => serde_json::json!(number),
        FirewallValue::Str(text) => serde_json::Value::String(text.clone()),
        FirewallValue::Arr(items) => {
            serde_json::Value::Array(items.iter().map(mcp_firewall_value_to_serde).collect())
        }
        FirewallValue::Obj(fields) => serde_json::Value::Object(
            fields
                .iter()
                .map(|(name, item)| (name.clone(), mcp_firewall_value_to_serde(item)))
                .collect(),
        ),
    }
}

/// Run one MCP firewall decision from its JSON argument.
///
/// The receipt comes from the core's `run`, and the boolean production path
/// `admit` is checked against it: `admit` knows nothing of the caller's
/// `pivot` flag, so the expected verdict is `admit` minus the receipt's own
/// `pivot_blocked`. A disagreement is an error, never a silent admission.
fn mcp_firewall_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let local = mcp_firewall_value_from_serde(value)?;
    let receipt = crate::mcp_firewall::run(&local)
        .map_err(|error| anyhow::anyhow!("mcp-firewall: {error}"))?;
    let data = mcp_firewall_value_to_serde(&receipt);

    let tool = value
        .get("tool")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("mcp-firewall needs a string 'tool'"))?;
    let class = value
        .get("class")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("mcp-firewall needs a string 'class'"))?;
    let mut owned_policy: Vec<(String, bool)> = Vec::new();
    if let Some(rules) = value.get("policy").and_then(serde_json::Value::as_array) {
        for rule in rules {
            let pair = rule
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("each mcp-firewall policy rule must be a pair"))?;
            let key = pair
                .first()
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("each policy rule key must be a string"))?;
            let allowed = pair
                .get(1)
                .and_then(serde_json::Value::as_bool)
                .ok_or_else(|| anyhow::anyhow!("each policy rule value must be a boolean"))?;
            owned_policy.push((key.to_owned(), allowed));
        }
    }
    let refs: Vec<(&str, bool)> = owned_policy
        .iter()
        .map(|(key, allowed)| (key.as_str(), *allowed))
        .collect();
    let pivot_blocked = data
        .get("pivot_blocked")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let expected = crate::mcp_firewall::admit(tool, class, &refs) && !pivot_blocked;
    let admitted = data
        .get("admitted")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if expected != admitted {
        anyhow::bail!("mcp-firewall verdict disagreement: admit={expected} receipt={admitted}");
    }
    Ok(data)
}

/// Run one staged restore from its JSON argument.
///
/// The model is `{"store": {path: text}, "live": path, "staged": text,
/// "checksum": hex}` (`expected_checksum` is accepted for `checksum`).
/// Store values and the staged replacement are strings; their bytes are
/// what the core stages, verifies and swaps. The receipt is the core's
/// own, parsed back to `serde_json` at this edge: a missing live entry
/// and a checksum mismatch are receipts, not errors, and leave the
/// store exactly as given.
fn staged_restore_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let live = value
        .get("live")
        .and_then(serde_json::Value::as_str)
        .filter(|live| !live.is_empty())
        .ok_or_else(|| anyhow::anyhow!("staged-restore needs a non-empty string 'live'"))?;
    let staged = value
        .get("staged")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("staged-restore needs a string 'staged'"))?;
    let checksum = value
        .get("checksum")
        .or_else(|| value.get("expected_checksum"))
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            anyhow::anyhow!("staged-restore needs a string 'checksum' (or 'expected_checksum')")
        })?;
    let mut store: std::collections::BTreeMap<String, Vec<u8>> = std::collections::BTreeMap::new();
    match value.get("store") {
        None => {}
        Some(raw) => {
            let entries = raw.as_object().ok_or_else(|| {
                anyhow::anyhow!("staged-restore 'store' must be an object mapping paths to strings")
            })?;
            for (path, text) in entries {
                let text = text.as_str().ok_or_else(|| {
                    anyhow::anyhow!("staged-restore store entry '{path}' must be a string")
                })?;
                store.insert(path.clone(), text.as_bytes().to_vec());
            }
        }
    }
    let receipt = crate::staged_restore::restore(&mut store, live, staged.as_bytes(), checksum);
    serde_json::from_str(&receipt.to_json_string())
        .map_err(|error| anyhow::anyhow!("staged-restore result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the failure-recovery core's own `Value`.
/// The core stays dependency-free, so the wire conversion lives here at the
/// dispatch edge. Numbers must be unsigned integers; anything else is refused.
fn failure_recovery_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::failure_recovery::Value> {
    use crate::failure_recovery::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("failure-recovery numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(failure_recovery_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), failure_recovery_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// `mn live-host-smoke '<json>'` — decide whether a live smoke run is
/// permitted and whether the real home was left untouched; a skipped receipt
/// never reads as a pass and an unmeasured guard is never satisfied.
fn run_live_host_smoke(args: &crate::cli::LiveHostSmokeArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid live-host-smoke arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::live_host_smoke::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("live-host-smoke", text, data))
}

/// `mn org-brain-answers '<json>'` — answer a question from cited sources
/// only; an uncited or unmatched source is trimmed, never turned into a claim.
fn run_org_brain_answers(args: &crate::cli::OrgBrainAnswersArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid org-brain-answers arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::org_brain_answers::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("org-brain-answers", text, data))
}

/// `mn orphan-reaper '<json>'` — name the pids to tree-kill: alive processes
/// whose owner host is not among the live hosts; a live-host or dead process
/// is never named.
fn run_orphan_reaper(args: &crate::cli::OrphanReaperArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid orphan-reaper arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::orphan_reaper::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("orphan-reaper", text, data))
}

/// `mn permissions-drill '<json>'` — effective allow/ask/deny per tool, with
/// floor locks; a mutating tool reachable via a floor allow is flagged by name.
fn run_permissions_drill(args: &crate::cli::PermissionsDrillArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid permissions-drill arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::permissions_drill::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("permissions-drill", text, data))
}

/// `mn memory-forensics '<json>'` — replay a fact-operation log and return the
/// exact-rederivation / redaction-closure receipt; a mismatch or a surviving
/// redaction is an error, never a partial receipt.
fn run_memory_forensics(args: &crate::cli::MemoryForensicsArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid memory-forensics arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::memory_forensics::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("memory-forensics", text, data))
}

/// `mn epistemic-calibration '<json>'` — score asserted vs calibrated
/// confidence on held-out outcomes; a strictly lower calibrated mean is a win,
/// otherwise the receipt is report-only.
fn run_epistemic_calibration(
    args: &crate::cli::EpistemicCalibrationArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid epistemic-calibration arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data =
        crate::epistemic_calibration::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("epistemic-calibration", text, data))
}

/// `mn meeting-to-memory '<json>'` — score a meeting fixture against the
/// speaker-misattribution ceiling and reviewer-acceptance floor.
fn run_meeting_to_memory(args: &crate::cli::MeetingToMemoryArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid meeting-to-memory arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::meeting_to_memory::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("meeting-to-memory", text, data))
}

/// `mn customer-isolation '<json>'` — audit a formed bundle against a roster;
/// any cross-customer mention is a leak and is refused by name.
fn run_customer_isolation(
    args: &crate::cli::CustomerIsolationArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid customer-isolation arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::customer_isolation::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("customer-isolation", text, data))
}

/// `mn partner-federation-core '<json>'` — replay sign/revoke events and
/// return the effective-grant receipt; a sign without a disclosure
/// certificate is refused by name.
fn run_partner_federation_core(
    args: &crate::cli::PartnerFederationCoreArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid partner-federation-core arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data =
        crate::partner_federation_core::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("partner-federation-core", text, data))
}

/// `mn skills-library '<json>'` — export a pinned skills manifest or import
/// one; a tampered body or pinned flag is refused, never partially imported.
fn run_skills_library(args: &crate::cli::SkillsLibraryArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid skills-library arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::skills_library::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("skills-library", text, data))
}

/// `mn team-context-api '<json>'` — decide one external call under policy and
/// report the eval suite beside it, naming every mismatch.
fn run_team_context_api(args: &crate::cli::TeamContextApiArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid team-context-api arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::team_context_api::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("team-context-api", text, data))
}

/// `mn shared-sessions '<json>'` — admit a provenance packet into shared
/// memory only when a distinct approver reviewed it; refusals stay named.
fn run_shared_sessions(args: &crate::cli::SharedSessionsArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid shared-sessions arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::shared_sessions::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("shared-sessions", text, data))
}

/// `mn community-governance '<json>'` — count published policies against their
/// total and name every audit past its cadence; the module owns its JSON shape.
fn run_community_governance(
    args: &crate::cli::CommunityGovernanceArgs,
) -> Result<Outcome, ErrorOutcome> {
    let own = crate::community_governance::from_json(&args.input).ok_or_else(|| {
        ErrorOutcome::from_anyhow(&anyhow::anyhow!("invalid community-governance arguments"))
    })?;
    let receipt = crate::community_governance::run(&own)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("community-governance", text, data))
}

/// `mn failure-recovery '<json>'` — classify one wire-shaped sync attempt and
/// return its receipt: a duplicate call id is never re-executed, a connect
/// timeout is retried, and an idle timeout is surfaced, not recorded as applied.
fn run_failure_recovery(args: &crate::cli::FailureRecoveryArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid failure-recovery arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let own =
        failure_recovery_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::failure_recovery::run(&own)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("failure-recovery", text, data))
}

/// Convert a `serde_json` value into the host-e2e-harness core's own `Value`.
/// The core stays dependency-free, so the wire conversion lives here at the
/// dispatch edge. Numbers must be unsigned integers; anything else is refused.
fn host_e2e_harness_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::host_e2e_harness::Value> {
    use crate::host_e2e_harness::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("host-e2e-harness numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(host_e2e_harness_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), host_e2e_harness_value_from_serde(item)?)))
                .collect::<Result<std::collections::BTreeMap<_, _>>>()?,
        ),
    })
}

/// `mn host-e2e-harness '<json>'` — score caller-supplied per-host fixtures.
/// Nothing here probes a live host: every receipt is honest about being
/// hermetic and names the hosts and aspects that fail.
fn run_host_e2e_harness(args: &crate::cli::HostE2EHarnessArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid host-e2e-harness arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let own =
        host_e2e_harness_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::host_e2e_harness::run(&own)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("host-e2e-harness", text, data))
}

/// Convert a `serde_json` value into the air-gapped-vault core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn airgapped_vault_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::airgapped_vault::Value> {
    use crate::airgapped_vault::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("airgapped-vault numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(airgapped_vault_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), airgapped_vault_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// `mn airgapped-vault '<json>'` — audit the recorded outbound attempts of a
/// team vault; a private list is never fabricated into a clean receipt.
fn run_airgapped_vault(args: &crate::cli::AirgappedVaultArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid airgapped-vault arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local =
        airgapped_vault_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::airgapped_vault::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{}", e.message())))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("airgapped-vault", text, data))
}

/// `mn docs-mcp '<json>'` — serve a public documentation page or list the
/// public surface; a private page behaves exactly as an unregistered path.
fn run_docs_mcp(args: &crate::cli::DocsMcpArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid docs-mcp arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::docs_mcp::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("docs-mcp", text, data))
}

/// `mn template-gallery '<json>'` — instantiate a body's placeholders or list
/// forked templates; unknown ids and non-string values are refused.
fn run_template_gallery(args: &crate::cli::TemplateGalleryArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid template-gallery arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::template_gallery::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("template-gallery", text, data))
}

/// `mn integration-directory '<json>'` — count origin-tagged activations
/// against the full activation denominator; untagged rows are named, never
/// counted as tagged.
fn run_integration_directory(
    args: &crate::cli::IntegrationDirectoryArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid integration-directory arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data =
        crate::integration_directory::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("integration-directory", text, data))
}

/// `mn memory-dividends '<json>'` — credit follows behaviour change, not
/// deposits; raw counts travel beside the rate they earned.
fn run_memory_dividends(args: &crate::cli::MemoryDividendsArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid memory-dividends arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::memory_dividends::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("memory-dividends", text, data))
}

/// `mn outcome-settlements '<json>'` — a voluntary-settlement gate over an
/// integer dispute rate with the caller's bar as the denominator's tolerance.
fn run_outcome_settlements(
    args: &crate::cli::OutcomeSettlementsArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid outcome-settlements arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data =
        crate::outcome_settlements::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("outcome-settlements", text, data))
}

/// `mn memory-api-pilots '<json>'` — a pilot qualifies only when volume and
/// duration both hold for the same harness.
fn run_memory_api_pilots(args: &crate::cli::MemoryApiPilotsArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid memory-api-pilots arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::memory_api_pilots::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("memory-api-pilots", text, data))
}

/// `mn white-label '<json>'` — a bundle lives only on a positive spread and a
/// bounded support load; no amount is embedded in the code.
fn run_white_label(args: &crate::cli::WhiteLabelArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid white-label arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::white_label::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("white-label", text, data))
}

/// `mn cliff-concierge '<json>'` — every wave must complete at or before its
/// own cliff deadline; a late wave is named, never averaged into a pass.
fn run_cliff_concierge(args: &crate::cli::CliffConciergeArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid cliff-concierge arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::cliff_concierge::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("cliff-concierge", text, data))
}

/// `mn backup-drills '<json>'` — replay tombstones and later deletions so a
/// restore never resurrects a subject that was removed.
fn run_backup_drills(args: &crate::cli::BackupDrillsArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid backup-drills arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::backup_drills::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("backup-drills", text, data))
}

/// `mn eval-ops '<json>'` — publish or re-check a frozen eval bundle; a rerun
/// lands only on the exact bundle that was published.
fn run_eval_ops(args: &crate::cli::EvalOpsArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid eval-ops arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::eval_ops::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("eval-ops", text, data))
}

/// Convert a `serde_json` value into the routing-consent core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn routing_consent_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::routing_consent::Value> {
    use crate::routing_consent::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("routing-consent numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(routing_consent_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), routing_consent_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one routing-consent request and return its receipt as JSON.
fn routing_consent_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::routing_consent::run(&routing_consent_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("routing-consent result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the lineage-timeline core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn lineage_timeline_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::lineage_timeline::Value> {
    use crate::lineage_timeline::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("lineage-timeline numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(lineage_timeline_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), lineage_timeline_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one lineage-timeline request and return its receipt as JSON.
fn lineage_timeline_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::lineage_timeline::run(&lineage_timeline_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("lineage-timeline result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the decision-lineage core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn decision_lineage_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::decision_lineage::Value> {
    use crate::decision_lineage::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("decision-lineage numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(decision_lineage_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), decision_lineage_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one decision-lineage request and return its receipt as JSON.
fn decision_lineage_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::decision_lineage::run(&decision_lineage_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("decision-lineage result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the onboarding-ladder core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn onboarding_ladder_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::onboarding_ladder::Value> {
    use crate::onboarding_ladder::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("onboarding-ladder numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(onboarding_ladder_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), onboarding_ladder_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one onboarding-ladder request and return its receipt as JSON.
fn onboarding_ladder_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::onboarding_ladder::run(&onboarding_ladder_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("onboarding-ladder result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the capsule-seal core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn capsule_seal_value_from_serde(value: &serde_json::Value) -> Result<crate::capsule_seal::Value> {
    use crate::capsule_seal::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(
            number
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("capsule-seal numbers must be unsigned integers"))?,
        ),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(capsule_seal_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), capsule_seal_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one capsule-seal request and return its receipt as JSON.
fn capsule_seal_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::capsule_seal::run(&capsule_seal_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("capsule-seal result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the summary-proof core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn summary_proof_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::summary_proof::Value> {
    use crate::summary_proof::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("summary-proof numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(summary_proof_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), summary_proof_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one summary-proof request and return its receipt as JSON.
fn summary_proof_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::summary_proof::run(&summary_proof_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("summary-proof result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the teammate-persona core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn teammate_persona_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::teammate_persona::Value> {
    use crate::teammate_persona::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("teammate-persona numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(teammate_persona_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), teammate_persona_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one teammate-persona request and return its receipt as JSON.
fn teammate_persona_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::teammate_persona::run(&teammate_persona_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("teammate-persona result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the sandbox-red-team core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn sandbox_red_team_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::sandbox_red_team::Value> {
    use crate::sandbox_red_team::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("sandbox-red-team numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(sandbox_red_team_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), sandbox_red_team_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one sandbox-red-team request and return its receipt as JSON.
fn sandbox_red_team_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::sandbox_red_team::run(&sandbox_red_team_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("sandbox-red-team result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the memory-compile core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn memory_compile_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::memory_compile::Value> {
    use crate::memory_compile::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("memory-compile numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(memory_compile_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), memory_compile_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one memory-compile request and return its receipt as JSON.
fn memory_compile_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::memory_compile::run(&memory_compile_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("memory-compile result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the disclosure-proof core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn disclosure_proof_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::disclosure_proof::Value> {
    use crate::disclosure_proof::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("disclosure-proof numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(disclosure_proof_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), disclosure_proof_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one disclosure-proof request and return its receipt as JSON.
fn disclosure_proof_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::disclosure_proof::run(&disclosure_proof_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("disclosure-proof result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the poison-quarantine core's own `Value`.
/// Integer scores map to `Num`, fractional scores to `Float`; a non-numeric
/// value is refused at the edge.
fn poison_quarantine_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::poison_quarantine::Value> {
    use crate::poison_quarantine::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => match number.as_u64() {
            Some(integer) => V::Num(integer),
            None => V::Float(
                number
                    .as_f64()
                    .ok_or_else(|| anyhow::anyhow!("poison-quarantine scores must be numbers"))?,
            ),
        },
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(poison_quarantine_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), poison_quarantine_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one poison-quarantine request and return its receipt as JSON.
fn poison_quarantine_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::poison_quarantine::run(&poison_quarantine_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("poison-quarantine result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the evidence-pack core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn evidence_pack_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::evidence_pack::Value> {
    use crate::evidence_pack::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("evidence-pack numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(evidence_pack_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), evidence_pack_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one evidence-pack request and return its receipt as JSON.
fn evidence_pack_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::evidence_pack::run(&evidence_pack_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("evidence-pack result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the deadman-switch core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn deadman_switch_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::deadman_switch::Value> {
    use crate::deadman_switch::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("deadman-switch numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(deadman_switch_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), deadman_switch_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one deadman-switch request and return its receipt as JSON.
fn deadman_switch_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::deadman_switch::run(&deadman_switch_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("deadman-switch result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the annotations-hints-trust core's own
/// `Value`. Numbers must be unsigned integers; anything else is refused at
/// the edge.
fn annotations_hints_trust_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::annotations_hints_trust::Value> {
    use crate::annotations_hints_trust::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("annotations-hints-trust numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(annotations_hints_trust_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| {
                    Ok((
                        name.clone(),
                        annotations_hints_trust_value_from_serde(item)?,
                    ))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Render an annotations-hints-trust receipt value as `serde_json`.
fn annotations_hints_trust_value_to_serde(
    value: &crate::annotations_hints_trust::Value,
) -> serde_json::Value {
    use crate::annotations_hints_trust::Value as V;
    match value {
        V::Null => serde_json::Value::Null,
        V::Bool(flag) => serde_json::Value::Bool(*flag),
        V::Num(number) => json!(*number),
        V::Str(text) => serde_json::Value::String(text.clone()),
        V::Arr(items) => serde_json::Value::Array(
            items
                .iter()
                .map(annotations_hints_trust_value_to_serde)
                .collect(),
        ),
        V::Obj(fields) => serde_json::Value::Object(
            fields
                .iter()
                .map(|(name, item)| (name.clone(), annotations_hints_trust_value_to_serde(item)))
                .collect(),
        ),
    }
}

/// Run one annotations-hints-trust request and return its receipt as JSON.
fn annotations_hints_trust_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result =
        crate::annotations_hints_trust::run(&annotations_hints_trust_value_from_serde(value)?)
            .map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(annotations_hints_trust_value_to_serde(&result))
}

/// Build the JSON-RPC pre-dispatch envelope from the CLI's JSON argument.
/// `has_id` is true when the caller supplies either a boolean `has_id` or an
/// `id` field; `known_tool` defaults to false so an unknown tool is refused
/// rather than assumed known.
fn jsonrpc_validate_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::jsonrpc_validate::Value> {
    let method = value
        .get("method")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string();
    let has_id = match value.get("has_id") {
        Some(flag) => flag
            .as_bool()
            .ok_or_else(|| anyhow::anyhow!("'has_id' must be a boolean"))?,
        None => value.get("id").is_some(),
    };
    let tool = value
        .get("tool")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let known_tool = match value.get("known_tool") {
        Some(flag) => flag
            .as_bool()
            .ok_or_else(|| anyhow::anyhow!("'known_tool' must be a boolean"))?,
        None => false,
    };
    Ok(crate::jsonrpc_validate::Value {
        method,
        has_id,
        tool,
        known_tool,
    })
}

/// Run the JSON-RPC pre-dispatch gate. A refused request gets a receipt with
/// its structured code and message instead of a dispatched result.
fn jsonrpc_validate_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let envelope = jsonrpc_validate_value_from_serde(value)?;
    Ok(match crate::jsonrpc_validate::run(&envelope) {
        Ok(accepted) => json!({
            "valid": true,
            "method": accepted.method,
            "has_id": accepted.has_id,
            "tool": accepted.tool,
            "known_tool": accepted.known_tool,
        }),
        Err((code, message)) => json!({
            "valid": false,
            "code": code,
            "message": message,
        }),
    })
}

/// Convert a `serde_json` value into the pagination-follower core's own
/// `Value`. Numbers must be unsigned integers; anything else is refused at
/// the edge.
fn pagination_follower_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::pagination_follower::Value> {
    use crate::pagination_follower::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("pagination-follower numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(pagination_follower_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), pagination_follower_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one pagination-follower request and return its receipt as JSON.
fn pagination_follower_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::pagination_follower::run(&pagination_follower_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("pagination-follower result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the metering-liability core's own `Value`.
/// Numbers must be signed integers; anything else is refused at the edge.
fn metering_liability_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::metering_liability::Value> {
    use crate::metering_liability::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_i64().ok_or_else(|| {
            anyhow::anyhow!("metering-liability numbers must be signed integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(metering_liability_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), metering_liability_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one metering-liability request and return its receipt as JSON.
fn metering_liability_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::metering_liability::run(&metering_liability_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("metering-liability result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the palette-honesty core's own `Value`.
/// Numbers must be signed integers; anything else is refused at the edge.
fn palette_honesty_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::palette_honesty::Value> {
    use crate::palette_honesty::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            V::Num(number.as_i64().ok_or_else(|| {
                anyhow::anyhow!("palette-honesty numbers must be signed integers")
            })?)
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(palette_honesty_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), palette_honesty_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one palette-honesty request and return its receipt as JSON.
fn palette_honesty_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::palette_honesty::run(&palette_honesty_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("palette-honesty result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the evidence-change-expiry core's own `Value`.
/// Numbers must be signed integers; anything else is refused at the edge.
fn evidence_change_expiry_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::evidence_change_expiry::Value> {
    use crate::evidence_change_expiry::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_i64().ok_or_else(|| {
            anyhow::anyhow!("evidence-change-expiry numbers must be signed integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(evidence_change_expiry_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| {
                    Ok((name.clone(), evidence_change_expiry_value_from_serde(item)?))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one evidence-change-expiry request and return its receipt as JSON.
fn evidence_change_expiry_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result =
        crate::evidence_change_expiry::run(&evidence_change_expiry_value_from_serde(value)?)
            .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string()).map_err(|error| {
        anyhow::anyhow!("evidence-change-expiry result was not valid JSON: {error}")
    })
}

/// Convert a `serde_json` value into the task-context-manifest core's own `Value`.
/// Numbers must be signed integers; anything else is refused at the edge.
fn task_context_manifest_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::task_context_manifest::Value> {
    use crate::task_context_manifest::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_i64().ok_or_else(|| {
            anyhow::anyhow!("task-context-manifest numbers must be signed integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(task_context_manifest_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| {
                    Ok((name.clone(), task_context_manifest_value_from_serde(item)?))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one task-context-manifest request and return its receipt as JSON.
fn task_context_manifest_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::task_context_manifest::run(&task_context_manifest_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string()).map_err(|error| {
        anyhow::anyhow!("task-context-manifest result was not valid JSON: {error}")
    })
}

/// Convert a `serde_json` value into the graph-sync-roundtrip core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn graph_sync_roundtrip_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::graph_sync_roundtrip::Value> {
    use crate::graph_sync_roundtrip::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("graph-sync-roundtrip numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(graph_sync_roundtrip_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| {
                    Ok((name.clone(), graph_sync_roundtrip_value_from_serde(item)?))
                })
                .collect::<Result<std::collections::BTreeMap<_, _>>>()?,
        ),
    })
}

/// Run one graph-sync-roundtrip request and return its receipt as JSON.
fn graph_sync_roundtrip_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::graph_sync_roundtrip::run(&graph_sync_roundtrip_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json())
        .map_err(|error| anyhow::anyhow!("graph-sync-roundtrip result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the transcript-visibility core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn transcript_visibility_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::transcript_visibility::Value> {
    use crate::transcript_visibility::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("transcript-visibility numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(transcript_visibility_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| {
                    Ok((name.clone(), transcript_visibility_value_from_serde(item)?))
                })
                .collect::<Result<std::collections::BTreeMap<_, _>>>()?,
        ),
    })
}

/// Run one transcript-visibility request and return its receipt as JSON.
fn transcript_visibility_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::transcript_visibility::run(&transcript_visibility_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json()).map_err(|error| {
        anyhow::anyhow!("transcript-visibility result was not valid JSON: {error}")
    })
}

/// Convert a `serde_json` value into the cost-grounding core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn cost_grounding_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::cost_grounding::Value> {
    use crate::cost_grounding::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("cost-grounding numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(cost_grounding_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), cost_grounding_value_from_serde(item)?)))
                .collect::<Result<std::collections::BTreeMap<_, _>>>()?,
        ),
    })
}

/// Run one cost-grounding request and return its receipt as JSON.
fn cost_grounding_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::cost_grounding::run(&cost_grounding_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json())
        .map_err(|error| anyhow::anyhow!("cost-grounding result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the claim-revision core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn claim_revision_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::claim_revision::Value> {
    use crate::claim_revision::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("claim-revision numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(claim_revision_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), claim_revision_value_from_serde(item)?)))
                .collect::<Result<std::collections::BTreeMap<_, _>>>()?,
        ),
    })
}

/// Run one claim-revision request and return its receipt as JSON.
fn claim_revision_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::claim_revision::run(&claim_revision_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json())
        .map_err(|error| anyhow::anyhow!("claim-revision result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the watchdog-proposals core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn watchdog_proposals_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::watchdog_proposals::Value> {
    use crate::watchdog_proposals::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("watchdog-proposals numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(watchdog_proposals_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), watchdog_proposals_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one watchdog-proposals request and return its receipt as JSON.
fn watchdog_proposals_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::watchdog_proposals::run(&watchdog_proposals_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("watchdog-proposals result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the twin-receipt-parity core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn twin_receipt_parity_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::twin_receipt_parity::Value> {
    use crate::twin_receipt_parity::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("twin-receipt-parity numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(twin_receipt_parity_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), twin_receipt_parity_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one twin-receipt-parity request and return its receipt as JSON.
fn twin_receipt_parity_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::twin_receipt_parity::run(&twin_receipt_parity_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("twin-receipt-parity result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the neural-symbolic-promotion core's own `Value`.
/// Integers map to `Num`, fractional numbers to `Float`; a non-numeric value is refused.
fn neural_symbolic_promotion_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::neural_symbolic_promotion::Value> {
    use crate::neural_symbolic_promotion::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => match number.as_u64() {
            Some(integer) => V::Num(integer),
            None => V::Float(number.as_f64().ok_or_else(|| {
                anyhow::anyhow!("neural-symbolic-promotion scores must be numbers")
            })?),
        },
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(neural_symbolic_promotion_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| {
                    Ok((
                        name.clone(),
                        neural_symbolic_promotion_value_from_serde(item)?,
                    ))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one neural-symbolic-promotion request and return its receipt as JSON.
fn neural_symbolic_promotion_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result =
        crate::neural_symbolic_promotion::run(&neural_symbolic_promotion_value_from_serde(value)?)
            .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string()).map_err(|error| {
        anyhow::anyhow!("neural-symbolic-promotion result was not valid JSON: {error}")
    })
}

/// Convert a `serde_json` value into the twin-reconcile-gate core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn twin_reconcile_gate_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::twin_reconcile_gate::Value> {
    use crate::twin_reconcile_gate::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("twin-reconcile-gate numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(twin_reconcile_gate_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), twin_reconcile_gate_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one twin-reconcile-gate request and return its receipt as JSON.
fn twin_reconcile_gate_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::twin_reconcile_gate::run(&twin_reconcile_gate_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("twin-reconcile-gate result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the skill-evolution-gate core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn skill_evolution_gate_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::skill_evolution_gate::Value> {
    use crate::skill_evolution_gate::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("skill-evolution-gate numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(skill_evolution_gate_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| {
                    Ok((name.clone(), skill_evolution_gate_value_from_serde(item)?))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one skill-evolution-gate request and return its receipt as JSON.
fn skill_evolution_gate_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::skill_evolution_gate::run(&skill_evolution_gate_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("skill-evolution-gate result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the causal-tier-gate core's own `Value`.
/// Integers map to `Num`, fractional numbers to `Float`; a non-numeric value is refused.
fn causal_tier_gate_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::causal_tier_gate::Value> {
    use crate::causal_tier_gate::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            match number.as_u64() {
                Some(integer) => V::Num(integer),
                None => V::Float(number.as_f64().ok_or_else(|| {
                    anyhow::anyhow!("causal-tier-gate confidence must be a number")
                })?),
            }
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(causal_tier_gate_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), causal_tier_gate_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one causal-tier-gate request and return its receipt as JSON.
fn causal_tier_gate_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::causal_tier_gate::run(&causal_tier_gate_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("causal-tier-gate result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the index-exit-receipt core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn index_exit_receipt_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::index_exit_receipt::Value> {
    use crate::index_exit_receipt::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("index-exit-receipt numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(index_exit_receipt_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), index_exit_receipt_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one index-exit-receipt request and return its receipt as JSON.
fn index_exit_receipt_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::index_exit_receipt::run(&index_exit_receipt_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("index-exit-receipt result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the wiki-citation-gate core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn wiki_citation_gate_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::wiki_citation_gate::Value> {
    use crate::wiki_citation_gate::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("wiki-citation-gate numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(wiki_citation_gate_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), wiki_citation_gate_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one wiki-citation-gate request and return its receipt as JSON.
fn wiki_citation_gate_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::wiki_citation_gate::run(&wiki_citation_gate_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("wiki-citation-gate result was not valid JSON: {error}"))
}

// HA-05/HA-12/HA-29 cores are std-only and define their own JSON `Value`
// with an i64 number variant. Each dispatch arm converts a serde_json::Value
// into that shape and reads the receipt back through `to_json_string`.

/// Convert parsed JSON into the install-gate core's own `Value`.
fn install_gate_value_from_serde(value: &serde_json::Value) -> Result<crate::install_gate::Value> {
    use crate::install_gate::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(
            number
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("install-gate numbers must be 64-bit integers"))?,
        ),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(install_gate_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), install_gate_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Convert parsed JSON into the help-dedupe core's own `Value`.
fn help_dedupe_value_from_serde(value: &serde_json::Value) -> Result<crate::help_dedupe::Value> {
    use crate::help_dedupe::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(
            number
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("help-dedupe numbers must be 64-bit integers"))?,
        ),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(help_dedupe_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), help_dedupe_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Convert parsed JSON into the key-source core's own `Value`.
fn key_source_value_from_serde(value: &serde_json::Value) -> Result<crate::key_source::Value> {
    use crate::key_source::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(
            number
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("key-source numbers must be 64-bit integers"))?,
        ),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(key_source_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), key_source_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// `mn mcp connect` must not make a person run `mn auth login` first in the
/// normal path: reuse the stored credential, or start the device login once
/// when there is a terminal to show the one-time link in.
fn ensure_mcp_signed_in(ctx: &AppContext) -> Result<()> {
    if crate::cloud::signed_in_client(ctx).is_ok() {
        return Ok(());
    }
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        anyhow::bail!("not signed in. Run `mn auth login` first, then retry `mn mcp connect`.");
    }
    login(
        ctx,
        &crate::cli::AuthLoginArgs {
            no_browser: false,
            with_token: None,
            client_name: Some("memnoth-cli".to_string()),
            tier: None,
        },
    )
    .context("sign-in failed; run `mn auth login`, then retry `mn mcp connect`")?;
    crate::cloud::signed_in_client(ctx)
        .context("sign-in did not store a usable credential; run `mn auth login`")?;
    Ok(())
}

pub fn execute(ctx: &AppContext, verb: &Verb) -> Result<Outcome, ErrorOutcome> {
    match verb {
        Verb::Session(args) => match &args.action {
            crate::cli::SessionCommand::Start(start) => session_cmd::start(
                ctx,
                start.name.as_deref(),
                start.resume.as_deref(),
                start.model.as_deref(),
            )
            .map_err(|e| ErrorOutcome::from_anyhow(&e)),
            crate::cli::SessionCommand::Resume(resume) => {
                session_cmd::resume(ctx, &resume.name).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            crate::cli::SessionCommand::List(list) => {
                session_cmd::list(ctx, list.json).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            crate::cli::SessionCommand::Status(status) => {
                session_cmd::status(ctx, status.name.as_deref(), status.json)
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            crate::cli::SessionCommand::Stop(stop) => session_cmd::stop(ctx, stop.name.as_deref())
                .map_err(|e| ErrorOutcome::from_anyhow(&e)),
            crate::cli::SessionCommand::Effort(effort) => {
                session_cmd::effort(ctx, effort.name.as_deref(), &effort.level, effort.json)
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            crate::cli::SessionCommand::Replay(replay) => session_cmd::replay(
                ctx,
                &replay.name,
                replay.from_turn,
                replay.max_turns,
                replay.model.as_deref(),
                &replay.format,
                replay.output.as_deref(),
                replay.diff,
                ctx.json,
            )
            .map_err(|e| ErrorOutcome::from_anyhow(&e)),
            crate::cli::SessionCommand::Attach(attach) => session_cmd::attach(
                ctx,
                &attach.name,
                attach.output.as_deref(),
                attach.include_vault,
                attach.include_kg,
                attach.json,
            )
            .map_err(|e| ErrorOutcome::from_anyhow(&e)),
            crate::cli::SessionCommand::Handoff(handoff) => session_cmd::handoff(
                ctx,
                &handoff.bundle,
                handoff.name.as_deref(),
                handoff.workspace.as_deref(),
                handoff.json,
            )
            .map_err(|e| ErrorOutcome::from_anyhow(&e)),
            crate::cli::SessionCommand::FromClaude(import) => {
                session_cmd::from_claude(ctx, &import.path, import.name.as_deref())
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            crate::cli::SessionCommand::FromCodex(import) => {
                session_cmd::from_codex(ctx, &import.path, import.name.as_deref())
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            crate::cli::SessionCommand::FromOmp(import) => {
                session_cmd::from_omp(ctx, &import.path, import.name.as_deref())
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            crate::cli::SessionCommand::Exec(exec) => session_cmd::exec(
                ctx,
                exec.cmd.clone(),
                exec.session.as_deref(),
                &exec.policy,
                exec.network,
                exec.write_outside,
                exec.timeout,
                exec.json,
            )
            .map_err(|e| ErrorOutcome::from_anyhow(&e)),
        },
        Verb::Ask(args) => crate::ask::run(ctx, args),
        Verb::Doctor(args) => doctor::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Receipt(args) => receipt::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Audit(args) => audit_cmd::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Vault(args) => match &args.action {
            VaultCommand::Init => vault::init(ctx),
            VaultCommand::Status => vault::status(ctx),
            VaultCommand::Invariants { json } => vault::invariants(ctx, *json),
            VaultCommand::AsOf {
                at,
                knew,
                name,
                limit,
            } => vault::asof(ctx, at.as_deref(), knew.as_deref(), name.as_deref(), *limit),
            VaultCommand::History { name } => vault::history(ctx, name),
            VaultCommand::Contradictions { name } => vault::contradictions(ctx, name.as_deref()),
            VaultCommand::Remember {
                name,
                kind,
                confidence,
                entity_kind,
                text,
                author,
            } => vault::remember(
                ctx,
                name,
                kind,
                *confidence,
                entity_kind,
                text,
                author.as_deref(),
            ),
            VaultCommand::Propose {
                name,
                kind,
                confidence,
                entity_kind,
                text,
                author,
            } => vault::propose(
                ctx,
                name,
                kind,
                *confidence,
                entity_kind,
                text,
                author.as_deref(),
            ),
            VaultCommand::Proposals { status, json } => {
                vault::proposals(ctx, status.as_deref(), *json)
            }
            VaultCommand::Approve { id, by } => vault::approve(ctx, *id, by.as_deref()),
            VaultCommand::Reject { id, reason, by } => {
                vault::reject(ctx, *id, reason, by.as_deref())
            }
            VaultCommand::Recall { query, limit, at } => {
                vault::recall(ctx, query, *limit, at.as_deref())
            }
            VaultCommand::Forget {
                name,
                reason,
                apply,
            } => vault::forget(ctx, name, reason, *apply),
            VaultCommand::Correct {
                name,
                new_name,
                summary,
                confidence,
                reason,
            } => vault::correct(
                ctx,
                name,
                new_name.as_deref(),
                summary.as_deref(),
                *confidence,
                reason,
            ),
            VaultCommand::Link {
                source,
                target,
                kind,
                confidence,
                reason,
            } => vault::link(ctx, source, target, kind, *confidence, reason),
            VaultCommand::Unlink {
                source,
                target,
                kind,
                reason,
            } => vault::unlink(ctx, source, target, kind, reason),
            VaultCommand::Search {
                query,
                limit,
                semantic,
                at,
            } => vault::search(ctx, query, *limit, *semantic, at.as_deref()),
            VaultCommand::Export {
                output,
                format,
                include_history,
                kind,
            } => vault::export(
                ctx,
                output.as_deref(),
                format,
                *include_history,
                kind.as_deref(),
            ),
            VaultCommand::Import {
                input,
                format,
                dry_run,
                on_conflict,
            } => vault::import(ctx, input.as_deref(), format, *dry_run, on_conflict),
            VaultCommand::Gc { keep, apply } => vault::gc(ctx, *keep, *apply),
            VaultCommand::Prune { keep_days, apply } => vault::prune(ctx, *keep_days, *apply),
            VaultCommand::Reindex { embeddings, full } => vault::reindex(ctx, *embeddings, *full),
            VaultCommand::Stats { json, growth } => vault::stats(ctx, *json, *growth),
            VaultCommand::Backup {
                output,
                include_wal,
                compress,
            } => vault::backup(ctx, output, *include_wal, *compress),
            VaultCommand::Restore {
                input,
                verify,
                force,
            } => vault::restore(ctx, input, *verify, *force),
            VaultCommand::Audit { limit, kind, json } => {
                vault::audit(ctx, *limit, kind.as_deref(), *json)
            }
            VaultCommand::Merge { from, into, reason } => vault::merge(ctx, from, into, reason),
            VaultCommand::Duplicates { at, json } => vault::duplicates(ctx, at.as_deref(), *json),
            VaultCommand::Top { limit, kind, at } => {
                vault::top(ctx, *limit, kind.as_deref(), at.as_deref())
            }
            VaultCommand::Timeline {
                limit,
                at,
                kind,
                include_observations,
            } => vault::timeline(
                ctx,
                *limit,
                at.as_deref(),
                kind.as_deref(),
                *include_observations,
            ),
            VaultCommand::Explain { name, at } => vault::explain(ctx, name, at.as_deref()),
            VaultCommand::Graph {
                name,
                depth,
                at,
                json,
            } => vault::graph(ctx, name, *depth, at.as_deref(), *json),
        },
        Verb::Kg(args) => match &args.action {
            KgCommand::Index { full, no_embed } => {
                let mut progress = |line: &str| {
                    // An interactive host owns the terminal: raw lines written
                    // to stderr interleave with its frames and corrupt the
                    // screen. Send structured progress there instead.
                    if let Some(tx) = &ctx.progress_tx {
                        let _ = tx.send(line.to_string());
                    } else if !ctx.quiet && !ctx.json {
                        eprintln!("{line}");
                    }
                };
                let report = kg::index(ctx, *full, *no_embed, &mut progress)
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                crate::report::graph_snapshot(ctx);
                let data = serde_json::to_value(&report)
                    .context("serialize kg index report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("kg.index", kg::render_index(&report), data))
            }
            KgCommand::Status => {
                let status = kg::status(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&status)
                    .context("serialize kg status")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("kg.status", kg::render_status(&status), data))
            }
            KgCommand::Impact { symbol, depth } => {
                let report =
                    kg::impact(ctx, symbol, *depth).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg impact report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("kg.impact", kg::render_impact(&report), data))
            }
            KgCommand::Search { query, limit } => {
                let hits =
                    kg::search(ctx, query, *limit).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::json!({
                    "query": query.join(" "),
                    "hits": hits,
                    "count": hits.len(),
                });
                Ok(Outcome::new("kg.search", kg::render_search(&hits), data))
            }
            KgCommand::Explore { symbol } => {
                let report = kg::explore(ctx, symbol).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg explore report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "kg.explore",
                    kg::render_explore(&report),
                    data,
                ))
            }
            KgCommand::Refs { symbol, limit } => {
                let report =
                    kg::refs(ctx, symbol, *limit).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg refs report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("kg.refs", kg::render_refs(&report), data))
            }
            KgCommand::Callers { symbol, limit } => {
                let report =
                    kg::callers(ctx, symbol, *limit).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg callers report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "kg.callers",
                    kg::render_callers(&report),
                    data,
                ))
            }
            KgCommand::Callees { symbol, limit } => {
                let report =
                    kg::callees(ctx, symbol, *limit).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg callees report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "kg.callees",
                    kg::render_callees(&report),
                    data,
                ))
            }
            KgCommand::Def { symbol } => {
                let report = kg::def(ctx, symbol).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg def report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("kg.def", kg::render_def(&report), data))
            }
            KgCommand::DiffImpact { staged } => {
                let report =
                    kg::diff_impact(ctx, *staged).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg diff-impact report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "kg.diff_impact",
                    kg::render_diff_impact(&report),
                    data,
                ))
            }
            KgCommand::Semdiff { base, head } => {
                let receipt = kg::semantic_diff_refs(ctx, base, head)
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&receipt)
                    .context("serialize kg semdiff receipt")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "kg.semdiff",
                    kg::render_semdiff(&receipt),
                    data,
                ))
            }
            KgCommand::Callpath { from, to } => {
                let report =
                    kg::callpath(ctx, from, to).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg callpath report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "kg.callpath",
                    kg::render_callpath(&report),
                    data,
                ))
            }
            KgCommand::Outline { file } => {
                let report = kg::outline(ctx, file).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg outline report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "kg.outline",
                    kg::render_outline(&report),
                    data,
                ))
            }
            KgCommand::Tree { dir } => {
                let report = kg::tree(ctx, dir).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg tree report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("kg.tree", kg::render_tree(&report), data))
            }
            KgCommand::Review { staged, base } => {
                let report = kg::review(ctx, *staged, base.as_deref())
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg review report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("kg.review", kg::render_review(&report), data))
            }
            KgCommand::TestsFor { symbol } => {
                let report =
                    kg::tests_for(ctx, symbol).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg tests-for report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "kg.tests_for",
                    kg::render_tests_for(&report),
                    data,
                ))
            }
            KgCommand::Owners { path } => {
                let report = kg::owners(ctx, path).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg owners report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("kg.owners", kg::render_owners(&report), data))
            }
            KgCommand::DeadCode => {
                let report = kg::dead_code(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg dead-code report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "kg.dead_code",
                    kg::render_dead_code(&report),
                    data,
                ))
            }
            KgCommand::Cycles => {
                let report = kg::cycles(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg cycles report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("kg.cycles", kg::render_cycles(&report), data))
            }
            KgCommand::Hotspots => {
                let report = kg::hotspots(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg hotspots report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "kg.hotspots",
                    kg::render_hotspots(&report),
                    data,
                ))
            }
            KgCommand::UnusedExports => {
                let report = kg::unused_exports(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg unused-exports report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "kg.unused_exports",
                    kg::render_unused_exports(&report),
                    data,
                ))
            }
            KgCommand::Deps { file } => {
                let report = kg::deps(ctx, file).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg deps report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("kg.deps", kg::render_deps(&report), data))
            }
            KgCommand::Query { expr } => {
                let report = kg::query(ctx, expr).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg query report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("kg.query", kg::render_query(&report), data))
            }
            // Both of these are the same long-running processes `memnoth watch`
            // and `memnoth serve` run; delegating is what makes `kg serve`
            // actually bind the port it prints instead of reporting one it never
            // opened. The `kg` verb takes no flags of its own, so the defaults
            // are the ones a reader of `memnoth kg serve --help` expects.
            KgCommand::Watch => watch::run(
                ctx,
                &crate::cli::WatchArgs {
                    port: None,
                    debounce: 500,
                    vault_changes: false,
                    once: false,
                    json: ctx.json,
                },
            ),
            KgCommand::Serve { port } => {
                let runtime = tokio::runtime::Runtime::new()
                    .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
                runtime.block_on(serve::run(
                    ctx,
                    &crate::cli::ServeArgs {
                        port: *port,
                        host: "127.0.0.1".to_string(),
                        cors: false,
                        token: None,
                        graph_path: None,
                        json: ctx.json,
                    },
                ))
            }
            KgCommand::Viz { limit } => {
                let report = kg::viz(ctx, *limit).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize kg visualization report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let index_note = report
                    .index_update
                    .as_ref()
                    .map(|update| {
                        format!(
                            " · auto-indexed locally ({}, {} ms)",
                            if update.full_rebuild {
                                "full rebuild"
                            } else {
                                "incremental update"
                            },
                            update.elapsed_ms
                        )
                    })
                    .unwrap_or_default();
                Ok(Outcome::new(
                    "kg.viz",
                    format!(
                        "Opened code graph · {} symbols · {} mention links · {} omitted{}",
                        report.symbols, report.edges, report.omitted_symbols, index_note
                    ),
                    data,
                ))
            }
        },
        Verb::Mcp(args) => match &args.action {
            McpCommand::Serve { http, db, profile } => {
                let profile_opt = mcp_profile(profile)?;
                mcp::serve(ctx, *http, db.clone(), profile_opt)
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))
                    .map(|()| {
                        if *http {
                            Outcome::inline("mcp.serve", "MCP server stopped.")
                        } else {
                            // Protocol purity: on stdio, stdout is the
                            // JSON-RPC wire — a parting prose line there
                            // corrupts framing for every host. The stopped
                            // note goes to stderr and the outcome text is
                            // empty (the emitter prints one blank line;
                            // suppressing even that needs the lib.rs emit
                            // hook reported with this change).
                            eprintln!("MCP server stopped.");
                            Outcome::new("mcp.serve", "", serde_json::json!({}))
                        }
                    })
            }
            McpCommand::Doctor => {
                let report = mcp::doctor(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let mut outcome = Outcome::new(
                    "mcp.doctor",
                    mcp::render_doctor(&report),
                    serde_json::to_value(&report).unwrap_or_default(),
                );
                if !report.ok {
                    outcome.exit_code = ExitCode::Unexpected as u8;
                }
                Ok(outcome)
            }
            McpCommand::Manifest { compact } => {
                // Kept behind a local helper so this is the only place that
                // depends on the host-manifest implementation.
                fn host_manifest() -> Vec<serde_json::Value> {
                    crate::mcp::clients::manifest()
                }
                let data = serde_json::to_value(host_manifest())
                    .context("serialize mcp manifest")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let text = if *compact {
                    serde_json::to_string(&data)
                } else {
                    serde_json::to_string_pretty(&data)
                }
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
                Ok(Outcome::new("mcp.manifest", text, data))
            }
            McpCommand::Add {
                clients,
                profile,
                url,
                token,
                token_env,
                local,
                db,
                team,
                allow_writes,
                dry_run,
            } => {
                let profile_opt = mcp_profile(profile)?;
                let report = mcp::add(
                    ctx,
                    mcp::AddOptions {
                        client_names: clients,
                        profile: profile_opt,
                        url: url.as_deref(),
                        token: token.as_deref(),
                        token_env: token_env.clone(),
                        local: *local,
                        db: db.clone(),
                        team: team.as_deref(),
                        allow_writes: *allow_writes,
                        dry_run: *dry_run,
                        home: None,
                    },
                )
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize mcp add report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let mut outcome = Outcome::new("mcp.add", mcp::render_add(&report), data);
                // An attempted verification that failed gates the script:
                // the config may be written, but `add` must not exit 0 over
                // a probe that could not initialize.
                if report
                    .verification
                    .as_ref()
                    .is_some_and(|verification| verification.attempted && !verification.ok)
                {
                    outcome.exit_code = ExitCode::Unexpected as u8;
                }
                Ok(outcome)
            }
            McpCommand::Call {
                tool,
                args: args_json,
                profile,
                allow_writes,
            } => {
                let profile_opt = match mcp_profile(profile)? {
                    Some(profile) => profile,
                    None => {
                        parse_profile(&ctx.profile()).map_err(|e| ErrorOutcome::from_anyhow(&e))?
                    }
                };
                let value = mcp::call(ctx, tool, args_json, profile_opt, *allow_writes)
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "mcp.call",
                    mcp::render_call(tool, &value),
                    value,
                ))
            }
            McpCommand::Selftest => {
                let report = mcp::selftest_inner(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize mcp selftest report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "mcp.selftest",
                    mcp::render_selftest(&report),
                    data,
                ))
            }
            McpCommand::Remove {
                clients,
                token,
                dry_run,
            } => {
                let report = mcp::remove(ctx, clients, *token, *dry_run)
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize mcp remove report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let mut outcome = Outcome::new("mcp.remove", mcp::render_remove(&report), data);
                // A removal that could not remove (still registered, manual
                // step required) is a failure a script must see.
                if report.results.iter().any(|row| !row.ok) {
                    outcome.exit_code = ExitCode::Unexpected as u8;
                }
                Ok(outcome)
            }
            McpCommand::List => {
                let report = mcp::list(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize mcp list report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("mcp.list", mcp::render_list(&report), data))
            }
            McpCommand::Activity { json } => {
                let now = memnoth_session::now_ms();
                // Age-based retention on read: a small but ancient ledger is
                // still stale, and a write threshold alone would never clean it.
                mcp::compact_activity(&ctx.home, now);
                let stats = crate::stats::read_mcp(&ctx.home, now);
                let data = serde_json::to_value(&stats)
                    .context("serialize mcp activity")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let text = if *json {
                    serde_json::to_string_pretty(&data)
                        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?
                } else {
                    let agents = stats
                        .top_clients
                        .iter()
                        .map(|(name, calls)| format!("{name} ({calls})"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let last = stats
                        .last_ms
                        .map(|at| format!("{}s ago", now.saturating_sub(at) / 1000))
                        .unwrap_or_else(|| "never".to_string());
                    if stats.present {
                        format!(
                            "mcp activity · {} calls · {} errors · {} agents\n  by agent: {}\n  last call: {last}",
                            stats.calls,
                            stats.errors,
                            stats.top_clients.len(),
                            if agents.is_empty() { "none" } else { &agents }
                        )
                    } else {
                        "mcp activity · no ledger yet\n  start `memnoth mcp serve` and call a tool"
                            .to_string()
                    }
                };
                Ok(Outcome::new("mcp.activity", text, data))
            }
            McpCommand::Sync => {
                let accepted = crate::report::sync_local_mcp(ctx);
                let text = if accepted > 0 {
                    format!("mcp sync · {accepted} daily record(s) accepted")
                } else {
                    "mcp sync · no changes to send (already synced, telemetry off, or signed out)"
                        .to_string()
                };
                Ok(Outcome::new(
                    "mcp.sync",
                    text,
                    serde_json::json!({ "accepted_days": accepted }),
                ))
            }
            McpCommand::Apply { json: _ } => {
                let report =
                    mcp::apply_remote_actions(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let mut text = format!(
                    "mcp apply · device {}\n  {} applied · {} failed\n",
                    report.device_key, report.applied, report.failed
                );
                if report.skipped > 0 {
                    text.push_str(&format!(
                        "  {} skipped for another project (run there to apply)\n",
                        report.skipped
                    ));
                }
                for row in &report.results {
                    text.push_str(&format!(
                        "  {} {} {}\n    {}\n",
                        if row.ok { "ok" } else { "failed" },
                        row.kind,
                        row.target,
                        row.detail
                    ));
                }
                let data = serde_json::to_value(&report)
                    .context("serialize MCP apply report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let outcome = Outcome::new("mcp.apply", text, data);
                Ok(if report.failed > 0 {
                    Outcome {
                        exit_code: ExitCode::Unexpected as u8,
                        ..outcome
                    }
                } else {
                    outcome
                })
            }
            McpCommand::Connect {
                code,
                name,
                project,
                foreground,
                interval,
                json,
            } => {
                ensure_mcp_signed_in(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let device =
                    mcp::pair_device(ctx, code.as_deref(), name.as_deref(), project.as_deref())
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let mut warnings: Vec<String> = Vec::new();
                let mut snapshot_uploaded = false;
                match mcp::upload_context_snapshot(ctx) {
                    Ok(_) => snapshot_uploaded = true,
                    Err(error) => warnings.push(format!("snapshot upload failed: {error:#}")),
                }
                let _ = crate::report::sync_local_mcp(ctx);
                let interval = (*interval).max(1);
                let mut companion_pid: Option<u32> = None;
                if let Err(error) = mcp::stop_companion(ctx) {
                    warnings.push(format!("old companion was not replaced cleanly: {error:#}"));
                }
                if !*foreground {
                    let pid = mcp::spawn_companion(ctx, interval)
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                    companion_pid = Some(pid);
                }
                let device_name = device.device_name.clone();
                let mut text = format!(
                    "Connected this computer ({device_name}). Memnoth will finish setting up your agents and apply changes automatically."
                );
                text.push_str(&format!("\n  device  {}", device.device_key));
                if let Some(project) = &device.project {
                    text.push_str(&format!("\n  project {project}"));
                }
                if let Some(pid) = companion_pid {
                    text.push_str(&format!(
                        "\n  companion running in the background (pid {pid})"
                    ));
                } else {
                    text.push_str("\n  companion running in this terminal");
                }
                for warning in &warnings {
                    text.push_str(&format!("\n  warning: {warning}"));
                }
                let data = serde_json::json!({
                    "device": device,
                    "companion_pid": companion_pid,
                    "foreground": *foreground,
                    "interval_seconds": interval,
                    "snapshot_uploaded": snapshot_uploaded,
                    "warnings": warnings,
                });
                if *foreground {
                    if *json || ctx.json {
                        let preview = Outcome::new("mcp.connect", text.clone(), data.clone());
                        crate::output::emit(true, &preview);
                    } else {
                        println!("{text}");
                    }
                    mcp::run_watch(ctx, interval, 60, false)
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                    Ok(Outcome::new("mcp.connect", text, data))
                } else {
                    let mut outcome = Outcome::new("mcp.connect", text, data);
                    if *json && !ctx.json {
                        crate::output::emit(true, &outcome);
                        outcome.text.clear();
                    }
                    Ok(outcome)
                }
            }
            McpCommand::Disconnect { json } => {
                let report = mcp::disconnect(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let mut text = String::from("Disconnected this computer.");
                if report.companion_stopped {
                    text.push_str("\n  stopped the background companion");
                } else {
                    text.push_str("\n  no background companion was running");
                }
                if report.cloud_deleted {
                    text.push_str("\n  removed this computer from your account");
                }
                if let Some(detail) = &report.detail {
                    text.push_str(&format!("\n  {detail}"));
                }
                let data = serde_json::to_value(&report)
                    .context("serialize MCP disconnect report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let mut outcome = Outcome::new("mcp.disconnect", text, data);
                if *json && !ctx.json {
                    crate::output::emit(true, &outcome);
                    outcome.text.clear();
                }
                Ok(outcome)
            }
            McpCommand::Watch {
                interval,
                snapshot_every,
                quiet,
            } => {
                mcp::run_watch(ctx, *interval, *snapshot_every, *quiet)
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("mcp.watch", "", serde_json::json!({})))
            }
            McpCommand::Test {
                tool,
                profile,
                allow_writes,
                clients,
                upload,
            } => {
                if !clients.is_empty() {
                    if profile.is_some() {
                        return Err(ErrorOutcome::new(
                            ExitCode::Usage,
                            "--profile cannot be combined with --clients".to_string(),
                        )
                        .with_fix(
                            "the registered client config supplies the profile; verify the CLI itself without --clients",
                        ));
                    }
                    if *allow_writes {
                        return Err(ErrorOutcome::new(
                            ExitCode::Usage,
                            "--allow-writes cannot be combined with --clients".to_string(),
                        )
                        .with_fix(
                            "host verification launches the registered client config unchanged",
                        ));
                    }
                    let kinds = mcp::parse_host_clients(clients)
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                    let mut text = String::new();
                    let mut data_clients = Vec::new();
                    let mut any_failed = false;
                    for kind in kinds {
                        let host = mcp::test_registered_client(ctx, kind, tool.as_deref())
                            .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                        let report = &host.report;
                        let denial_failed = report
                            .expected_denial
                            .as_ref()
                            .is_some_and(|denial| !denial.denied);
                        if !report.tools_list_ok || !report.call_ok || denial_failed {
                            any_failed = true;
                        }
                        let mut host_text = mcp::render_host_test(&host);
                        let mut host_data = serde_json::to_value(&host)
                            .context("serialize mcp host test report")
                            .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                        if *upload {
                            let receipt = mcp::upload_receipt_for_client(ctx, &host).map_err(|e| {
                                let error = e.context(
                                    "could not upload the connection receipt; run `mn auth login` if signed out",
                                );
                                ErrorOutcome::from_anyhow(&error)
                            })?;
                            host_text.push_str(&format!(
                                "  receipt    uploaded {} ({})\n",
                                receipt.id, receipt.handshake.status
                            ));
                            if let Some(project) = &receipt.project {
                                host_text.push_str(&format!("  project    {project}\n"));
                            }
                            if let Some(object) = host_data.as_object_mut() {
                                object.insert("receipt".to_string(), serde_json::json!(receipt));
                            }
                        }
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(&host_text);
                        data_clients.push(host_data);
                    }
                    let mut outcome = Outcome::new(
                        "mcp.test",
                        text,
                        serde_json::json!({ "clients": data_clients }),
                    );
                    if any_failed {
                        outcome.exit_code = ExitCode::Unexpected as u8;
                    }
                    return Ok(outcome);
                }
                let profile_opt = mcp_profile(profile)?;
                let report = mcp::test(ctx, tool.as_deref(), profile_opt, *allow_writes)
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let mut text = mcp::render_test(&report);
                let mut data = serde_json::to_value(&report)
                    .context("serialize mcp test report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                if *upload {
                    let receipt = mcp::upload_receipt(ctx, &report).map_err(|e| {
                        let error = e.context(
                            "could not upload the connection receipt; run `mn auth login` if signed out",
                        );
                        ErrorOutcome::from_anyhow(&error)
                    })?;
                    text.push_str(&format!(
                        "  receipt    uploaded {} ({})\n",
                        receipt.id, receipt.handshake.status
                    ));
                    if let Some(project) = &receipt.project {
                        text.push_str(&format!("  project    {project}\n"));
                    }
                    if let Some(object) = data.as_object_mut() {
                        object.insert("receipt".to_string(), serde_json::json!(receipt));
                    }
                }
                let mut outcome = Outcome::new("mcp.test", text, data);
                // A test that prints `failed` and still exits 0 cannot gate a
                // script or a CI step. An unexpected successful write under a
                // read-only registration is a failed policy check too.
                let denial_failed = report
                    .expected_denial
                    .as_ref()
                    .is_some_and(|denial| !denial.denied);
                if !report.tools_list_ok || !report.call_ok || denial_failed {
                    outcome.exit_code = ExitCode::Unexpected as u8;
                }
                Ok(outcome)
            }
            McpCommand::Token { json: _ } => {
                let report = mcp::token(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize mcp token report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("mcp.token", mcp::render_token(&report), data))
            }
            McpCommand::Logs {
                session,
                tail,
                json: _,
            } => {
                let report = mcp::logs_impl(ctx, session.clone(), *tail, ctx.json)
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize mcp logs report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("mcp.logs", mcp::render_logs(&report), data))
            }
            McpCommand::Profile { action } => match action {
                McpProfileCommand::Show { json: _ } => {
                    let report =
                        mcp::profile_show(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                    let data = serde_json::to_value(&report)
                        .context("serialize mcp profile show report")
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                    Ok(Outcome::new(
                        "mcp.profile.show",
                        mcp::render_profile_show(&report),
                        data,
                    ))
                }
                McpProfileCommand::Set { profile } => {
                    let report = mcp::profile_set(ctx, profile)
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                    let data = serde_json::to_value(&report)
                        .context("serialize mcp profile set report")
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                    Ok(Outcome::new(
                        "mcp.profile.set",
                        mcp::render_profile_set(&report),
                        data,
                    ))
                }
            },
            McpCommand::Exposes { json: _ } => {
                let report = mcp::exposes(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize mcp exposes report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "mcp.exposes",
                    mcp::render_exposes(&report),
                    data,
                ))
            }
            McpCommand::Restart { server, force } => {
                let report = mcp::restart_impl(ctx, server.clone(), *force)
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize mcp restart report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "mcp.restart",
                    mcp::render_restart(&report),
                    data,
                ))
            }
        },
        Verb::Auth(args) => match &args.action {
            AuthCommand::Login(args) => login(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
            AuthCommand::Logout(args) => {
                logout(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            AuthCommand::Status(args) => {
                auth_status(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            AuthCommand::Whoami(args) => {
                whoami(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
        },
        Verb::Sync(args) => {
            crate::sync::run_sync_top(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
        }
        Verb::Teams(args) => match &args.action {
            TeamsCommand::Join(args) => {
                teams::join(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::List(args) => {
                teams::list(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Create(args) => {
                teams::create(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Members(args) => {
                teams::members(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Rename(args) => {
                teams::rename(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Delete(args) => {
                teams::delete(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::AddMember(args) => {
                teams::add_member(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::RemoveMember(args) => {
                teams::remove_member(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Claim(args) => {
                team::claim(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Release(args) => {
                team::release(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Tasks(args) => {
                team::tasks(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Inbox(args) => {
                team::inbox(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Presence(args) => {
                team::presence(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Lock(args) => {
                team::lock(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Handoff(args) => {
                team::handoff(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Review(args) => {
                team::review(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Audit(args) => {
                team::audit(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Namespace(args) => team::team_namespace(ctx, args.action.as_deref())
                .map_err(|e| ErrorOutcome::from_anyhow(&e)),
            TeamsCommand::Provenance(args) => {
                team::team_provenance(ctx, args.limit).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Disputed(_args) => {
                team::team_disputed(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::Enforce(_args) => {
                team::enforce(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            TeamsCommand::ImportExport(args) => {
                // Honest stub: this verb never imported or exported anything —
                // it printed the requested path back as if work had happened.
                // Say so plainly and point at the console instead.
                let output = format!(
                    "mn teams import-export is not available in this build: session \
                     transcript import/export is not implemented. Export via the \
                     console: {}\n",
                    crate::context::console_url("teams")
                );
                Ok(Outcome::new(
                    "team.import_export",
                    output,
                    json!({
                        "available": false,
                        "from_claude": args.from_claude.clone(),
                        "from_codex": args.from_codex.clone(),
                        "from_omp": args.from_omp.clone(),
                        "export": args.export.clone(),
                        "format": args.format.clone(),
                    }),
                ))
            }
        },
        // D28: the singular `team` verb is a local-only surface. It never
        // reaches an account, an organization, a seat count or a cloud
        // endpoint; every arm below answers about this machine only.
        Verb::Team(args) => match &args.action {
            Some(TeamLocalCommand::Namespace) => {
                local_team_namespace(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            Some(TeamLocalCommand::Inbox) => {
                local_team_inbox(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            Some(TeamLocalCommand::Attribution) => {
                local_team_attribution(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            Some(TeamLocalCommand::Memory) => {
                local_team_memory(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            None => local_team_status(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        },
        Verb::Cloud(args) => cloud::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Config(args) => match &args.action {
            crate::cli::ConfigCommand::Get(args) => {
                config_cmd::get(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            crate::cli::ConfigCommand::Set(args) => {
                config_cmd::set(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            crate::cli::ConfigCommand::List(args) => {
                config_cmd::list(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            crate::cli::ConfigCommand::Edit(args) => {
                config_cmd::edit(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            crate::cli::ConfigCommand::Explain(args) => config_cmd::explain(ctx, args),
        },
        Verb::Update(args) => update_cmd::execute_update(ctx, args),
        Verb::Install(args) => update_cmd::execute_install(ctx, args),
        Verb::Uninstall(args) => update_cmd::execute_uninstall(ctx, args),
        Verb::SetTheme(theme) => {
            let mut config = ctx.config.clone();
            config.ui.get_or_insert_with(Default::default).theme = Some(theme.id().to_string());
            config
                .save(&ctx.config_path)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            Ok(Outcome::new(
                "set-theme",
                format!(
                    "Theme set to {} ({}).\nNext: `mn session` to see it.",
                    theme.label(),
                    theme.id()
                ),
                serde_json::json!({
                    "theme": theme.id(),
                    "label": theme.label(),
                    "config": ctx.config_path.display().to_string(),
                }),
            ))
        }
        Verb::SetScreenReader(mode) => {
            let mut config = ctx.config.clone();
            config.ui.get_or_insert_with(Default::default).screen_reader =
                Some(mode.as_str().to_string());
            config
                .save(&ctx.config_path)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            Ok(Outcome::new(
                "set-screen-reader",
                format!(
                    "Screen reader mode set to {}.\nNext: `mn session` to see it.",
                    mode.as_str()
                ),
                serde_json::json!({
                    "screen_reader": mode.as_str(),
                    "config": ctx.config_path.display().to_string(),
                }),
            ))
        }
        Verb::Sandbox(args) => sandbox::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Completion(args) => match &args.action {
            crate::cli::CompletionCommand::Show(show_args) => {
                let shell = match show_args.shell.as_str() {
                    "bash" => Shell::Bash,
                    "zsh" => Shell::Zsh,
                    "fish" => Shell::Fish,
                    "powershell" => Shell::PowerShell,
                    "elvish" => Shell::Elvish,
                    _ => Shell::Bash,
                };
                let bytes = render_completions(shell).map_err(|e| ErrorOutcome::from_anyhow(&e))?;

                if let Some(path) = &show_args.output {
                    if show_args.check {
                        let existing = match std::fs::read(path) {
                            Ok(existing) => existing,
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                                return Err(ErrorOutcome::not_found(format!(
                                    "{} does not exist, so there is nothing to compare",
                                    path.display()
                                ))
                                .with_fix(format!(
                                    "run `mn completion show --shell {} --output {}`",
                                    show_args.shell,
                                    path.display()
                                )));
                            }
                            Err(error) => {
                                return Err(ErrorOutcome::new(
                                    ExitCode::Unexpected,
                                    format!("cannot read {}: {error}", path.display()),
                                ));
                            }
                        };
                        if existing != bytes {
                            return Err(ErrorOutcome::new(
                                ExitCode::Unexpected,
                                format!(
                                    "{} is stale: the command surface and the completion disagree",
                                    path.display()
                                ),
                            )
                            .with_fix(format!(
                                "run `mn completion show --shell {} --output {}` and review the diff",
                                show_args.shell,
                                path.display()
                            )));
                        }
                        return Ok(Outcome::new(
                            "completion.show",
                            format!(
                                "{} matches the generated {shell:?} completion",
                                path.display()
                            ),
                            serde_json::json!({
                                "output": path.display().to_string(),
                                "shell": format!("{shell:?}"),
                                "check": true,
                                "matches": true,
                            }),
                        ));
                    }

                    std::fs::write(path, &bytes).map_err(|error| {
                        ErrorOutcome::new(
                            ExitCode::Unexpected,
                            format!("cannot write {}: {error}", path.display()),
                        )
                    })?;
                    return Ok(Outcome::new(
                        "completion.show",
                        format!("Wrote {shell:?} completions to {}", path.display()),
                        serde_json::json!({
                            "output": path.display().to_string(),
                            "shell": format!("{shell:?}"),
                        }),
                    ));
                }

                // The script is the answer. Returning it as the outcome text
                // keeps `emit` from appending a prose line to a file a shell
                // will source.
                Ok(Outcome::new(
                    "completion.show",
                    String::from_utf8_lossy(&bytes).into_owned(),
                    serde_json::json!({ "shell": format!("{shell:?}") }),
                ))
            }
            crate::cli::CompletionCommand::Install(install_args) => {
                let shell = install_args.shell.as_deref().and_then(|s| match s {
                    "bash" => Some(Shell::Bash),
                    "zsh" => Some(Shell::Zsh),
                    "fish" => Some(Shell::Fish),
                    "powershell" => Some(Shell::PowerShell),
                    "elvish" => Some(Shell::Elvish),
                    _ => None,
                });
                let label = shell.map(|s| format!("{s:?}"));
                install(shell).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "completion.install",
                    match &label {
                        Some(name) => format!("Installed {name} completions."),
                        None => "Installed completions for the detected shell.".to_string(),
                    },
                    serde_json::json!({ "shell": label }),
                ))
            }
            crate::cli::CompletionCommand::Uninstall(uninstall_args) => {
                let shell = uninstall_args.shell.as_deref().and_then(|s| match s {
                    "bash" => Some(Shell::Bash),
                    "zsh" => Some(Shell::Zsh),
                    "fish" => Some(Shell::Fish),
                    "powershell" => Some(Shell::PowerShell),
                    "elvish" => Some(Shell::Elvish),
                    _ => None,
                });
                uninstall(shell).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new(
                    "completion.uninstall",
                    "Uninstalled completions.".to_string(),
                    serde_json::json!({ "shell": shell.map(|s| format!("{s:?}")) }),
                ))
            }
        },
        Verb::Setup(args) => setup::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Telemetry(args) => {
            telemetry::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
        }
        Verb::Privacy(args) => {
            crate::sync::run_privacy(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
        }
        Verb::Billing(args) => billing::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Projects(args) => projects::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Keys(args) => keys::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Org(args) => org::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Skills(args) => {
            // `skill remove` deletes a file tree. Ask here, in front of the
            // skill crate's own `--force` rule, so a piped run refuses with the
            // documented exit 2 and names `--yes` instead of surfacing a
            // lower-level "use --force" error.
            if let SkillCommand::Remove(remove) = &args.action
                && !remove.dry_run
                && !confirm(
                    &format!("Remove skill '{}'?", remove.name),
                    remove.yes || remove.force,
                )?
            {
                return Ok(Outcome::new(
                    "skills.remove",
                    "Cancelled; nothing was removed.
",
                    serde_json::json!({ "cancelled": true, "name": remove.name }),
                ));
            }
            // Which verb answered is part of the answer: `skill list --json`
            // and `skill run --json` both return a document, and a script has
            // to be able to tell them apart without re-reading the command.
            let action = match &args.action {
                SkillCommand::Add(_) => "add",
                SkillCommand::List(_) => "list",
                SkillCommand::Remove(_) => "remove",
                SkillCommand::Run(_) => "run",
                SkillCommand::Edit(_) => "edit",
            };
            let skill_cmd = match &args.action {
                SkillCommand::Add(a) => {
                    SkillsSkillCommand::Add(memnoth_skills::commands::AddArgs {
                        path: a.path.clone(),
                        name: a.name.clone(),
                    })
                }
                SkillCommand::List(a) => {
                    SkillsSkillCommand::List(memnoth_skills::commands::ListArgs {
                        detail: a.detail,
                        tag: a.tag.clone(),
                        json: a.json,
                    })
                }
                SkillCommand::Remove(a) => {
                    SkillsSkillCommand::Remove(memnoth_skills::commands::RemoveArgs {
                        name: a.name.clone(),
                        yes: a.yes,
                        dry_run: a.dry_run,
                        force: a.force,
                    })
                }
                SkillCommand::Run(a) => {
                    SkillsSkillCommand::Run(memnoth_skills::commands::RunArgs {
                        name: a.name.clone(),
                        args: a.args.clone(),
                        json: a.json,
                    })
                }
                SkillCommand::Edit(a) => {
                    SkillsSkillCommand::Edit(memnoth_skills::commands::EditArgs {
                        name: a.name.clone(),
                        editor: a.editor.clone(),
                    })
                }
            };
            let result =
                execute_skill_command(skill_cmd).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            // `--json` already makes the skill crate print a document, so lift
            // that document instead of handing the pipe an empty object. A
            // plain-text answer is carried as the message it printed.
            let mut data = match serde_json::from_str::<serde_json::Value>(&result) {
                Ok(value @ serde_json::Value::Object(_)) => value,
                Ok(value @ serde_json::Value::Array(_)) => serde_json::json!({ "result": value }),
                _ => serde_json::json!({ "message": result.clone() }),
            };
            data["action"] = serde_json::json!(action);
            Ok(Outcome::new("skill", result, data))
        }
        Verb::Open(args) => open::run(ctx, args),
        Verb::Connect(args) => match &args.action {
            Some(ConnectCommand::Add(args)) => {
                connect::connect_add(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            Some(ConnectCommand::List(args)) => {
                connect::connect_list(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            Some(ConnectCommand::Remove(args)) => {
                connect::connect_remove(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            Some(ConnectCommand::Test(args)) => {
                connect::connect_test(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
            }
            // No provider subcommand: the opt-in host watcher (one-shot unless
            // --watch was given). Errors are mapped the same way as the
            // provider actions above.
            None => connect::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        },
        Verb::Feedback(args) => feedback::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Agents(args) => agents::run(ctx, args),
        Verb::Automation(args) => {
            automation::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e))
        }
        Verb::CommitMsg(args) => crate::commit_msg::run(ctx, args),
        Verb::Worktree(args) => worktree::run(ctx, args),
        Verb::Batch(args) => worktree::run_batch_cmd(ctx, args),
        Verb::Parallel(args) => worktree::run_parallel(ctx, args),
        Verb::Docs(args) => docs::run(ctx, args),
        Verb::Version(args) => {
            let mut data = serde_json::json!({
                "version": env!("CARGO_PKG_VERSION"),
                "target": format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
                "commit": option_env!("MEMNOTH_BUILD_COMMIT").unwrap_or("unknown"),
            });
            // The default stays one line: `--version` and `mn version` are
            // pinned by tests and by scripts. The component view is opt-in so
            // a release receipt can name what actually moved.
            let text = if args.components {
                let rows = crate::components::installed(ctx);
                data["components"] = serde_json::to_value(&rows)
                    .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
                if args.json {
                    serde_json::to_string_pretty(&data)
                        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?
                } else {
                    format!(
                        "memnoth {}\n\n{}",
                        env!("CARGO_PKG_VERSION"),
                        crate::components::text(&rows)
                    )
                }
            } else if args.json {
                serde_json::to_string_pretty(&data)
                    .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?
            } else {
                format!("memnoth {}", env!("CARGO_PKG_VERSION"))
            };
            Ok(Outcome::new("version", text, data))
        }
        Verb::Bench(args) => bench::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Help(args) => {
            let mut root = crate::cli::root_command();
            let text = if args.all {
                let registry = memnoth_command::build_p0_registry().build();
                let mut rows: Vec<(String, bool, String)> = registry
                    .all()
                    .map(|spec| {
                        // The `(hidden)` marker follows clap visibility, not
                        // `slash.hidden`: that flag only says "not one of the
                        // twelve public verbs", so feature verbs visible in
                        // `--help` would otherwise be labelled hidden here.
                        // A head clap cannot find falls back to no marker.
                        let hidden = spec
                            .cli_path
                            .first()
                            .map(|head| {
                                if head == "skill" {
                                    "skills"
                                } else {
                                    head.as_str()
                                }
                            })
                            .and_then(|head| root.find_subcommand(head))
                            .is_some_and(|subcommand| subcommand.is_hide_set());
                        (
                            spec.cli_path.join(" "),
                            hidden,
                            spec.slash.description.clone(),
                        )
                    })
                    .collect();
                rows.sort_by(|a, b| a.0.cmp(&b.0));
                let mut text = format!("Every verb this build accepts ({}):\n\n", registry.len());
                for (path, hidden, description) in rows {
                    text.push_str(&format!(
                        "  memnoth {path}{}\n      {description}\n",
                        if hidden { "  (hidden)" } else { "" }
                    ));
                }
                text
            } else if let Some(name) = &args.verb {
                match root.find_subcommand_mut(name) {
                    Some(command) => command.render_long_help().to_string(),
                    None => {
                        return Err(ErrorOutcome::not_found(format!(
                            "no verb named {name:?}"
                        ))
                        .with_fix("run `memnoth help --all` to list every verb, including hidden ones"));
                    }
                }
            } else {
                root.render_help().to_string()
            };
            Ok(Outcome::new(
                "help",
                text,
                serde_json::json!({ "all": args.all, "verb": args.verb }),
            ))
        }
        Verb::Schema(args) => {
            let registry = memnoth_command::build_p0_registry().build();
            let commands: Vec<_> = registry.all().collect();
            let document = serde_json::json!({
                "schema": "memnoth.commands/1",
                "command_count": registry.len(),
                "commands": commands,
            });
            let text = serde_json::to_string_pretty(&document)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;

            if args.check {
                let Some(path) = &args.output else {
                    return Err(ErrorOutcome::usage(
                        "`schema --check` needs --output: there is no file to compare against",
                    )
                    .with_fix("run `mn schema --check --output docs/cli/schema.json`"));
                };
                let existing = match std::fs::read_to_string(path) {
                    Ok(existing) => existing,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        return Err(ErrorOutcome::not_found(format!(
                            "{} does not exist, so there is nothing to compare",
                            path.display()
                        ))
                        .with_fix(format!("run `mn schema --output {}`", path.display())));
                    }
                    Err(error) => {
                        return Err(ErrorOutcome::new(
                            ExitCode::Unexpected,
                            format!("cannot read {}: {error}", path.display()),
                        ));
                    }
                };
                if existing != text {
                    return Err(ErrorOutcome::new(
                        ExitCode::Unexpected,
                        format!(
                            "{} is stale: the registry and the file disagree",
                            path.display()
                        ),
                    )
                    .with_fix(format!(
                        "run `mn schema --output {}` and review the diff",
                        path.display()
                    )));
                }
                return Ok(Outcome::new(
                    "schema",
                    format!("{} matches the registry", path.display()),
                    serde_json::json!({
                        "output": path.display().to_string(),
                        "check": true,
                        "matches": true,
                    }),
                ));
            }

            match &args.output {
                Some(path) => {
                    std::fs::write(path, &text).map_err(|error| {
                        ErrorOutcome::new(
                            ExitCode::Unexpected,
                            format!("cannot write {}: {error}", path.display()),
                        )
                    })?;
                    Ok(Outcome::new(
                        "schema",
                        format!("Registry schema written to {}", path.display()),
                        serde_json::json!({ "output": path.display().to_string() }),
                    ))
                }
                None => Ok(Outcome::new(
                    "schema",
                    text,
                    serde_json::json!({ "command_count": registry.len() }),
                )),
            }
        }
        Verb::Checkpoint(args) => crate::tui::commands::checkpoint::run(ctx, args.name.as_deref()),
        Verb::Undo => crate::tui::commands::undo::run(ctx),
        Verb::Redo => crate::tui::commands::redo::run(ctx),
        Verb::Delegate(args) => crate::tui::commands::delegate::run(ctx, &args.name, &args.task),
        Verb::Merge(args) => crate::tui::commands::merge::run(ctx, &args.branch),
        Verb::Handoff(args) => crate::tui::commands::handoff::run(ctx, args.path.as_deref()),
        Verb::Compact(args) => crate::tui::commands::compact::run(ctx, args.focus.as_deref()),
        Verb::Btw(args) => crate::tui::commands::btw::run(ctx, &args.question),
        Verb::Recap => crate::tui::commands::recap::run(ctx),
        Verb::Export(args) => crate::tui::commands::export::run(ctx, args.path.as_deref()),
        Verb::Rename(args) => crate::tui::commands::rename::run(ctx, &args.name),
        Verb::Keymap(args) => crate::tui::commands::keymap::run(ctx, args),
        Verb::Onboarding => crate::tui::commands::onboarding::run(ctx),
        Verb::Extension(args) => extension::run(ctx, &args.action),
        Verb::Acp(args) => acp::run(&acp::AcpArgs {
            host: args.host.clone(),
            port: args.port,
        })
        .map(|()| {
            Outcome::new(
                "acp",
                "acp server exited",
                serde_json::json!({ "host": args.host, "port": args.port }),
            )
        })
        .map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Watch(args) => watch::run(ctx, args),
        Verb::Serve(args) => {
            let runtime = tokio::runtime::Runtime::new()
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            runtime.block_on(serve::run(ctx, args))
        }
        Verb::Drift(args) => crate::tui::commands::drift::run(ctx, args),
        Verb::Simulate(args) => crate::tui::commands::simulate::run(ctx, args),
        Verb::Lineage(args) => {
            crate::tui::commands::lineage::run(ctx, &args.entity, args.depth, None, ctx.json)
        }
        Verb::Why(args) => crate::tui::commands::why::run(ctx, &args.symbol, args.at.as_deref()),
        Verb::Impact(args) => crate::tui::commands::impact::run(ctx, args),
        Verb::Evidence(args) => {
            let data =
                crate::evidence_links_verb::run(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("evidence", text, data))
        }
        Verb::Plan(args) => {
            crate::tui::commands::plan::run(ctx, args.name.as_deref(), args.step.as_deref())
        }
        Verb::Goal(args) => crate::tui::commands::goal::run(ctx, args.condition.as_deref()),
        Verb::Budget(args) => budget::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Trust(args) => trust::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Cd(args) => crate::cd::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Pwd(_) => Ok(crate::cd::pwd(ctx)),
        Verb::OrgHierarchy(args) => {
            let scopes: Vec<String> = serde_json::from_str(&args.scopes)
                .context("--scopes must be a JSON array of strings")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let refs: Vec<&str> = scopes.iter().map(String::as_str).collect();
            let data = crate::org_hierarchy::explain(&refs, &args.key);
            let text = format!(
                "org-hierarchy {}: {} ({}, {})",
                data["key"].as_str().unwrap_or(&args.key),
                data["decision"].as_str().unwrap_or("not stated"),
                data["scope"].as_str().unwrap_or("no scope"),
                data["reason"].as_str().unwrap_or("no-declaration"),
            );
            Ok(Outcome::new("org-hierarchy", text, data))
        }
        Verb::ServerBudget(args) => {
            let budget: serde_json::Value = serde_json::from_str(&args.budget)
                .context("--budget must be a JSON object")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let ceiling = match budget.get("ceiling").and_then(serde_json::Value::as_u64) {
                Some(ceiling) => ceiling,
                None => {
                    return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                        "--budget.ceiling must be an unsigned integer"
                    )));
                }
            };
            let spent = match budget.get("spent") {
                None => 0,
                Some(value) => match value.as_u64() {
                    Some(spent) => spent,
                    None => {
                        return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                            "--budget.spent must be an unsigned integer"
                        )));
                    }
                },
            };
            let budget_server = budget
                .get("server")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&args.server)
                .to_string();
            let mut budget = crate::server_budgets::ServerBudget {
                server: budget_server,
                ceiling,
                spent,
            };
            let decision = crate::server_budgets::admit(&args.server, args.cost, &mut budget);
            let receipt = decision.receipt();
            let data = json!({
                "server": receipt.server,
                "cost": receipt.cost,
                "ceiling": receipt.ceiling,
                "spent_before": receipt.spent_before,
                "spent_after": receipt.spent_after,
                "allowed": receipt.allowed,
                "reason": receipt.reason.as_str(),
                "remaining": budget.remaining(),
                "exhausted": budget.exhausted(),
            });
            let text = format!(
                "server-budget {} cost={} ceiling={} spent {}->{} {}",
                receipt.server,
                receipt.cost,
                receipt.ceiling,
                receipt.spent_before,
                receipt.spent_after,
                receipt.reason.as_str(),
            );
            let mut outcome = Outcome::new("server-budget", text, data);
            if !decision.allowed() {
                outcome.exit_code = ExitCode::Unexpected as u8;
            }
            Ok(outcome)
        }
        Verb::Demo => demo::run(ctx),
        Verb::Brief => crate::tui::commands::brief::run(ctx),
        Verb::Import(args) => crate::external_import::run(ctx, args),
        Verb::Incognito(args) => crate::incognito::run(args)
            .map(|data| {
                let text = data
                    .get("text")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_string();
                Outcome::new("incognito", text, data)
            })
            .map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::ContextAccessAudit => {
            let data = crate::context_access_audit::audit_reads(&[]);
            let text = format!(
                "context access audit: {} total ({} allowed, {} denied)",
                data.get("total")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0),
                data.get("allowed")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0),
                data.get("denied")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0),
            );
            Ok(Outcome::new("context-access-audit", text, data))
        }
        Verb::TeamPack(args) => {
            let data =
                crate::team_pack_verb::run(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("team-pack", text, data))
        }
        Verb::Counterfactual(args) => {
            let data =
                crate::counterfactual_verb::run(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("counterfactual", text, data))
        }
        Verb::TeamContextSearch(args) => {
            let index: Vec<(String, String)> = args
                .rows
                .iter()
                .map(|row| {
                    row.split_once('=')
                        .map(|(source, content)| (source.to_string(), content.to_string()))
                        .ok_or_else(|| {
                            anyhow::anyhow!("each --row must be SOURCE=CONTENT, got {row:?}")
                        })
                })
                .collect::<anyhow::Result<Vec<_>>>()
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::team_context_search::run(&crate::team_context_search::TeamSearchArgs {
                    query: args.query.join(" "),
                    index,
                })
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("team-context-search", text, data))
        }
        Verb::Glossary(args) => {
            let scope_key = match &args.scope {
                Some(id) => crate::glossary::GlossaryScope::team(id.clone()).key(),
                None => crate::glossary::GlossaryScope::organization().key(),
            };
            let required = |value: &Option<String>, flag: &str| -> anyhow::Result<String> {
                value
                    .clone()
                    .filter(|text| !text.trim().is_empty())
                    .ok_or_else(|| anyhow::anyhow!("glossary {} needs {flag}", args.action))
            };
            let action = match args.action.as_str() {
                "accept" => crate::glossary_verb::GlossaryAction::Accept {
                    term: required(&args.term, "--term <term>")
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?,
                    scope: scope_key,
                    verifier: required(&args.by, "--by <verifier>")
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?,
                },
                "decline" => crate::glossary_verb::GlossaryAction::Decline {
                    term: required(&args.term, "--term <term>")
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?,
                    scope: scope_key,
                    by: required(&args.by, "--by <name>")
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?,
                },
                _ => crate::glossary_verb::GlossaryAction::Sync,
            };
            let engine = ctx
                .open_vault()
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::glossary_verb::run_with(
                &engine,
                &crate::glossary_verb::GlossaryArgs {
                    vault: Some(ctx.vault_path.clone()),
                    scope: args.scope.clone(),
                    action,
                    ..crate::glossary_verb::GlossaryArgs::default()
                },
            )
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("glossary", text, data))
        }
        Verb::BitemporalProof(args) => {
            let data = crate::bitemporal_proof_verb::run(args)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("bitemporal-proof", text, data))
        }
        Verb::PackPassport(args) => {
            let data =
                crate::pack_passport_verb::run(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("pack-passport", text, data))
        }
        Verb::Dreaming(args) => {
            let data = crate::dreaming::run_json(&args.input)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("dreaming", text, data))
        }
        Verb::Antibiotics(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid antibiotics arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::antibiotics::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("antibiotics", text, data))
        }
        Verb::BreakingOracle(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid breaking-oracle arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let (Some(before), Some(after)) = (
                value.get("before").and_then(serde_json::Value::as_str),
                value.get("after").and_then(serde_json::Value::as_str),
            ) else {
                return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                    "args.before and args.after must be strings"
                )));
            };
            let own_args = crate::breaking_oracle::Value::Obj(vec![
                (
                    "before".to_owned(),
                    crate::breaking_oracle::Value::Str(before.to_owned()),
                ),
                (
                    "after".to_owned(),
                    crate::breaking_oracle::Value::Str(after.to_owned()),
                ),
            ]);
            let receipt = crate::breaking_oracle::run(&own_args)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let mut outcome = Outcome::new("breaking-oracle", text, data.clone());
            // The receipt carries the gate: pass 0, break 2, unknown 5.
            outcome.exit_code = data
                .get("exit_code")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(5) as u8;
            Ok(outcome)
        }
        Verb::CapabilityAuctions(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid capability-auctions arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::capability_auctions::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("capability-auctions", text, data))
        }
        Verb::IncidentCommander(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid incident-commander arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::incident_commander::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("incident-commander", text, data))
        }
        Verb::ReviewJury(args) => {
            let receipt = crate::review_jury::run_json(&args.input)
                .map_err(|e| ErrorOutcome::new(ExitCode::Unexpected, e))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
                .context("encode review-jury receipt")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("review-jury", text, data))
        }
        Verb::OvernightShifts(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid overnight shifts arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::overnight_shifts::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("overnight-shifts", text, data))
        }
        Verb::Rehearsals(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid rehearsals arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = rehearsals_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("rehearsals", text, data))
        }
        Verb::TemporalDistill(args) => {
            let receipt = crate::temporal_distill::run_json(&args.input)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
                .context("encode temporal-distill receipt")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("temporal-distill", text, data))
        }
        Verb::ToolChaos(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid tool-chaos arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::tool_chaos::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("tool-chaos", text, data))
        }
        Verb::ExitRamp(args) => exit_ramp_run(args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::ConsentReceipts(args) => {
            consent_receipts_run(args).map_err(|e| ErrorOutcome::from_anyhow(&e))
        }
        Verb::AuditExport(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid audit-export arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let events = match &value {
                serde_json::Value::Array(events) => events.clone(),
                _ => value
                    .get("events")
                    .and_then(serde_json::Value::as_array)
                    .cloned()
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "audit-export needs a JSON array of events, or an object with an `events` array"
                        )
                    })
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?,
            };
            let data = crate::audit_export::build(&events);
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("audit-export", text, data))
        }
        Verb::AmbientConsent(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid ambient-consent arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::ambient_consent::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("ambient-consent", text, data))
        }
        Verb::MarketMaker(args) => {
            let data = crate::market_maker::run_json(&args.input)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("market-maker", text, data))
        }
        Verb::FleetKernel(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid fleet-kernel arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::fleet_kernel::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("fleet-kernel", text, data))
        }
        Verb::ProofTours(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid proof-tours arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::proof_tours::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("proof-tours", text, data))
        }
        Verb::EvidenceRoom(args) => {
            let data = crate::evidence_room::run_json(&args.input)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("evidence-room", text, data))
        }
        Verb::WorldModels(args) => {
            crate::world_models_verb::run(args).map_err(|e| ErrorOutcome::from_anyhow(&e))
        }
        Verb::BranchTournaments(args) => {
            crate::branch_tournaments_verb::run(args).map_err(|e| ErrorOutcome::from_anyhow(&e))
        }
        Verb::Calibration(args) => {
            let labels: serde_json::Value = serde_json::from_str(&args.labels).map_err(|e| {
                ErrorOutcome::from_anyhow(&anyhow::anyhow!("--labels must be JSON: {e}"))
            })?;
            let outcomes: Option<serde_json::Value> = match &args.outcomes {
                None => None,
                Some(json) => Some(serde_json::from_str(json).map_err(|e| {
                    ErrorOutcome::from_anyhow(&anyhow::anyhow!("--outcomes must be JSON: {e}"))
                })?),
            };
            let data = crate::calibration_verb::run(&crate::calibration_verb::CalibrationArgs {
                labels,
                outcomes,
            })
            .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("calibration", text, data))
        }
        Verb::ExpertRouting(args) => {
            let mut candidates: Vec<crate::expert_routing_verb::ExpertCandidate> = args
                .candidates
                .iter()
                .map(|name| crate::expert_routing_verb::ExpertCandidate {
                    name: name.clone(),
                    evidence_refs: Vec::new(),
                    consent: crate::expert_routing_verb::Consent::Accept,
                })
                .collect();
            candidates.extend(args.declined.iter().map(|name| {
                crate::expert_routing_verb::ExpertCandidate {
                    name: name.clone(),
                    evidence_refs: Vec::new(),
                    consent: crate::expert_routing_verb::Consent::Decline,
                }
            }));
            let data =
                crate::expert_routing_verb::run(&crate::expert_routing_verb::ExpertRoutingArgs {
                    question: args.question.clone(),
                    subject: args.subject.clone(),
                    candidates,
                })
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("expert-routing", text, data))
        }
        Verb::ContextCompile(args) => {
            let data = crate::context_compile_verb::run(args)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = data
                .get("plan_text")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| serde_json::to_string_pretty(&data).unwrap_or_default());
            Ok(Outcome::new("context-compile", text, data))
        }
        Verb::HarnessCompatMatrix(args) => {
            let data = crate::harness_compat_matrix_verb::run(args)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("harness-compat-matrix", text, data))
        }
        Verb::SyncConflicts(args) => {
            let offline = sync_conflict_log(args.offline.as_deref(), "--offline")?;
            let incoming = sync_conflict_log(args.incoming.as_deref(), "--incoming")?;
            let data =
                crate::sync_conflicts_verb::run(&crate::sync_conflicts_verb::SyncConflictArgs {
                    offline,
                    incoming,
                    keys: args.keys.clone(),
                    decision: None,
                })
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = data
                .get("summary")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| serde_json::to_string_pretty(&data).unwrap_or_default());
            Ok(Outcome::new("sync-conflicts", text, data))
        }
        Verb::ContextVerify(args) => {
            let verify_args = crate::context_verify_verb::VerifyArgs {
                session: args.session.clone(),
                turn: args.turn,
            };
            let data = crate::context_verify_verb::run(&verify_args)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let rederived =
                data.get("verdict").and_then(serde_json::Value::as_str) == Some("rederived");
            let mut outcome = Outcome::new(
                "context-verify",
                crate::context_verify_verb::render(&data),
                data,
            );
            if !rederived {
                outcome.exit_code = ExitCode::Unexpected as u8;
            }
            Ok(outcome)
        }
        Verb::Env(args) => {
            let data = crate::env_file_verb::run(&crate::env_file_verb::EnvArgs {
                names_only: args.names_only,
                dir: args.dir.clone(),
                env: None,
            })
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = data
                .get("text")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            Ok(Outcome::new("env.explain", text, data))
        }
        Verb::RetrievalExperiments(args) => {
            let mut run_args = crate::retrieval_experiments_verb::RetrievalArgs {
                arm: args.arm.clone(),
                ..Default::default()
            };
            if let Some(fixture) = &args.fixture {
                run_args.fixture = fixture.clone();
            }
            let data = crate::retrieval_experiments_verb::run(&run_args)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("retrieval-experiments", text, data))
        }
        Verb::Prefetch(args) => run_prefetch(args),
        Verb::ToolGenome(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid tool-genome arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::tool_genome::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("tool-genome", text, data))
        }
        Verb::ToolNegotiation(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid tool-negotiation arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::tool_negotiation::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("tool-negotiation", text, data))
        }
        Verb::Freshness(args) => run_freshness(args),
        Verb::AutoReview(args) => {
            let raw = match args.changes.as_deref().or(args.input.as_deref()) {
                Some(raw) => raw,
                None => {
                    return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                        "auto-review needs a changes JSON argument or --changes"
                    )));
                }
            };
            let value: serde_json::Value = serde_json::from_str(raw)
                .context("invalid auto-review arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::auto_review::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("auto-review", text, data))
        }
        Verb::LeafParity(args) => {
            let mut value: serde_json::Value = match &args.input {
                Some(raw) => serde_json::from_str(raw)
                    .context("invalid leaf-parity arguments")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?,
                None => json!({}),
            };
            if !value.is_object() {
                return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                    "leaf-parity JSON argument must be an object with leaves and rows"
                )));
            }
            if let Some(leaves) = &args.leaves {
                let parsed: serde_json::Value = serde_json::from_str(leaves)
                    .context("--leaves must be JSON")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                if let Some(object) = value.as_object_mut() {
                    object.insert("leaves".to_string(), parsed);
                }
            }
            if let Some(rows) = &args.rows {
                let parsed: serde_json::Value = serde_json::from_str(rows)
                    .context("--rows must be JSON")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                if let Some(object) = value.as_object_mut() {
                    object.insert("rows".to_string(), parsed);
                }
            }
            let data =
                crate::leaf_parity::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("leaf-parity", text, data))
        }
        Verb::CompletionParity(args) => {
            let mut value: serde_json::Value = match &args.input {
                Some(raw) => serde_json::from_str(raw)
                    .context("invalid completion-parity arguments")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?,
                None => json!({}),
            };
            if !value.is_object() {
                return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                    "completion-parity JSON argument must be an object with generated and expected"
                )));
            }
            if let Some(generated) = &args.generated {
                let parsed: serde_json::Value = serde_json::from_str(generated)
                    .context("--generated must be JSON")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                if let Some(object) = value.as_object_mut() {
                    object.insert("generated".to_string(), parsed);
                }
            }
            if let Some(expected) = &args.expected {
                let parsed: serde_json::Value = serde_json::from_str(expected)
                    .context("--expected must be JSON")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                if let Some(object) = value.as_object_mut() {
                    object.insert("expected".to_string(), parsed);
                }
            }
            let data =
                crate::completion_parity::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("completion-parity", text, data))
        }
        Verb::OnboardingProved(args) => run_onboarding_proved(args),
        Verb::TeamRules(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.rules)
                .context("invalid team-rules arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::team_rules::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("team-rules", text, data))
        }
        Verb::DelegationProvenance(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.links)
                .context("invalid delegation-provenance arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let value = if value.is_array() {
                json!({ "links": value })
            } else {
                value
            };
            let data = crate::delegation_provenance::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("delegation-provenance", text, data))
        }
        Verb::ProvenanceChain(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.steps)
                .context("invalid provenance-chain arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = provenance_chain_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("provenance-chain", text, data))
        }
        Verb::SelfHealingGraph(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.edges)
                .context("invalid self-healing-graph arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = self_healing_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("self-healing-graph", text, data))
        }
        Verb::AllowlistExport(args) => run_allowlist_export(args),
        Verb::CustodyBadges(args) => run_custody_badges(args),
        Verb::CapabilityReceipt(args) => run_capability_receipt(args),
        Verb::Observability(args) => {
            let mut value: serde_json::Value = match &args.input {
                Some(raw) if !raw.trim().is_empty() => serde_json::from_str(raw)
                    .context("invalid observability arguments")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?,
                _ => json!({}),
            };
            let object = value.as_object_mut().ok_or_else(|| {
                ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                    "observability arguments must be a JSON object with total and failures"
                ))
            })?;
            if let Some(total) = args.total {
                object.insert("total".to_string(), json!(total));
            }
            if let Some(failures) = args.failures {
                object.insert("failures".to_string(), json!(failures));
            }
            if let Some(requests) = args.requests {
                object.insert("requests".to_string(), json!(requests));
            }
            if let Some(rate_limit) = args.rate_limit {
                object.insert("rate_limit".to_string(), json!(rate_limit));
            }
            let data =
                crate::observability::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("observability", text, data))
        }
        Verb::Contradictions(args) => {
            let raw = args.claims.as_ref().or(args.input.as_ref()).ok_or_else(|| {
                ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                    "contradictions needs claims JSON: pass a positional JSON argument or --claims"
                ))
            })?;
            let value: serde_json::Value = serde_json::from_str(raw)
                .context("invalid contradictions arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::contradictions::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("contradictions", text, data))
        }
        Verb::Integrations(args) => {
            let mut fields = serde_json::Map::new();
            if let Some(raw) = &args.input {
                let parsed: serde_json::Value = serde_json::from_str(raw)
                    .context("invalid integrations arguments")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                match parsed {
                    serde_json::Value::Object(map) => fields = map,
                    other => {
                        return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                            "integrations arguments must be a JSON object with connector and items, got {other}"
                        )));
                    }
                }
            }
            if let Some(raw) = &args.connector {
                let parsed: serde_json::Value =
                    serde_json::from_str(raw).unwrap_or_else(|_| json!(raw));
                fields.insert("connector".to_string(), parsed);
            }
            if let Some(raw) = &args.items {
                let parsed: serde_json::Value = serde_json::from_str(raw)
                    .context("invalid integrations --items")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                fields.insert("items".to_string(), parsed);
            }
            let value = serde_json::Value::Object(fields);
            let converted =
                integrations_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let result = crate::integrations::run(&converted)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!(e)))?;
            let data: serde_json::Value = serde_json::from_str(&result.to_json_string())
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("integrations", text, data))
        }
        Verb::CatalogueProbe(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid catalogue-probe arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::catalogue_probe::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("catalogue-probe", text, data))
        }
        Verb::CatalogueEntry(args) => run_catalogue_entry(args),
        Verb::CliffIdentityProbe(args) => run_cliff_identity_probe(args),
        Verb::AudienceKid(args) => run_audience_kid(args),
        Verb::PinHash(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid pin-hash arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::pin_hash::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("pin-hash", text, data))
        }
        Verb::SchemaTax(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid schema-tax arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::schema_tax::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("schema-tax", text, data))
        }
        Verb::McpsFrame(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid mcps-frame arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::mcps_frame::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("mcps-frame", text, data))
        }
        Verb::ProtocolNegotiation(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid protocol-negotiation arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::protocol_negotiation::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("protocol-negotiation", text, data))
        }
        Verb::PromptGating(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid prompt-gating arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::prompt_gating::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("prompt-gating", text, data))
        }
        Verb::SchemaLint(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid schema-lint arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::schema_lint::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("schema-lint", text, data))
        }
        Verb::DualHarness(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.harnesses)
                .context("invalid dual-harness arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = dual_harness_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("dual-harness", text, data))
        }
        Verb::EnabledEmission(args) => {
            let value =
                enabled_emission_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = enabled_emission_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("enabled-emission", text, data))
        }
        Verb::V2Fields(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.fields)
                .context("invalid v2-fields arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = v2_fields_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("v2-fields", text, data))
        }
        Verb::TimeoutPolicy(args) => {
            let value =
                timeout_policy_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = timeout_policy_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("timeout-policy", text, data))
        }
        Verb::TeamCompleteness(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid team-completeness arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::team_completeness::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("team-completeness", text, data))
        }
        Verb::CostAutopilot(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid cost-autopilot arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::cost_autopilot::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("cost-autopilot", text, data))
        }
        Verb::PushApprovals(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid push-approvals arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::push_approvals::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("push-approvals", text, data))
        }
        Verb::GovernedDefaults(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid governed-defaults arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::governed_defaults::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("governed-defaults", text, data))
        }
        Verb::HealthTiers(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid health-tiers arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::health_tiers::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("health-tiers", text, data))
        }
        Verb::ToolBrowser(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid tool-browser arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::tool_browser::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("tool-browser", text, data))
        }
        Verb::NestedInstructions(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid nested-instructions arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::nested_instructions::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("nested-instructions", text, data))
        }
        Verb::TrustOps(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid trust-ops arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::trust_ops::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("trust-ops", text, data))
        }
        Verb::ReviewBots(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid review-bots arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::review_bots::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("review-bots", text, data))
        }
        Verb::RepomapPacking(args) => run_repomap_packing(args),
        Verb::SessionLifecycle(args) => run_session_lifecycle(args),
        Verb::Steering(args) => run_steering(args),
        Verb::TeamRoutingCheck(args) => run_team_routing_check(args),
        Verb::HelpDiscovery(args) => run_help_discovery(args),
        Verb::InputEditing(args) => run_input_editing(args),
        Verb::PresenceVerify(args) => run_presence_verify(args),
        Verb::PlanMode(args) => run_plan_mode(args),
        Verb::ReplayPieces(args) => run_replay_pieces(args),
        Verb::PolicyDecide(args) => run_policy_decide(args),
        Verb::RemedyTable(args) => run_remedy_table(args),
        Verb::SandboxCorpus(args) => run_sandbox_corpus(args),
        Verb::StartupTrace(args) => run_startup_trace(args),
        Verb::ProviderPlans(args) => run_provider_plans(args),
        Verb::ModelStamp(args) => run_model_stamp(args),
        Verb::DecisionPoint(args) => run_decision_point(args),
        Verb::WorktreeSpawn(args) => run_worktree_spawn(args),
        Verb::PermissionClass(args) => run_permission_class(args),
        Verb::HookMatcher(args) => run_hook_matcher(args),
        Verb::ToolClass(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid tool-class arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::tool_class::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("tool-class", text, data))
        }
        Verb::TailCheckpoint(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid tail-checkpoint arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::tail_checkpoint::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("tail-checkpoint", text, data))
        }
        Verb::DelegationDoors(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid delegation-doors arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::delegation_doors::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("delegation-doors", text, data))
        }
        Verb::GtmProgrammes(args) => run_gtm_programmes(args),
        Verb::OssBoundary(args) => run_oss_boundary(args),
        Verb::ProcurementKit(args) => run_procurement_kit(args),
        Verb::SharedDreaming(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid shared-dreaming arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::shared_dreaming_fleet::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("shared-dreaming", text, data))
        }
        Verb::VaultInheritance(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid vault-inheritance arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::vault_inheritance::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("vault-inheritance", text, data))
        }
        Verb::GraphTimeMachine(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid graph-time-machine arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::graph_time_machine::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("graph-time-machine", text, data))
        }
        Verb::Watchdog(args) => run_watchdog(args),
        Verb::RegistryListings(args) => {
            let input = match &args.listings {
                None => json!({ "listings": [] }),
                Some(raw) => {
                    let parsed: serde_json::Value = serde_json::from_str(raw)
                        .context("--listings must be JSON")
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                    match parsed {
                        serde_json::Value::Array(_) => json!({ "listings": parsed }),
                        other @ serde_json::Value::Object(_) => other,
                        other => {
                            return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                                "--listings must be a JSON object with a `listings` array \
                                 or a bare array, got {other}"
                            )));
                        }
                    }
                }
            };
            let data =
                crate::registry_listings::run(&input).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("registry-listings", text, data))
        }
        Verb::ForgetProof(args) => {
            let receipt = crate::forget_proof::run(&crate::forget_proof::Args {
                surfaces: args.surfaces.clone(),
                forgotten: args.forgotten.clone(),
            })
            .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let verified = data
                .get("verified")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let mut outcome = Outcome::new("forget-proof", text, data);
            if !verified {
                outcome.exit_code = ExitCode::Unexpected as u8;
            }
            Ok(outcome)
        }
        Verb::DeletionCertificate(args) => {
            let data = crate::deletion_certificate::run_json(&args.input)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("deletion-certificate", text, data))
        }
        Verb::VerifiedExpiry(args) => {
            let data = crate::verified_expiry::run_json(&args.input)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("verified-expiry", text, data))
        }
        Verb::ToolRepair(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid tool-repair arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let draft = match (
                value.get("broken").and_then(serde_json::Value::as_str),
                value.get("candidate").and_then(serde_json::Value::as_str),
            ) {
                (Some(broken), Some(candidate))
                    if value.get("proposal_hash").is_none() && value.get("proposal").is_none() =>
                {
                    crate::tool_repair::propose(broken, candidate)
                }
                _ => value,
            };
            let data =
                crate::tool_repair::run(&draft).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("tool-repair", text, data))
        }
        Verb::DeprecationRadar(args) => run_deprecation_radar(args),
        Verb::ZeroCharge(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid zero-charge arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let value = match value {
                serde_json::Value::String(outcome) => json!({ "outcome": outcome }),
                other => other,
            };
            let data =
                crate::zero_charge::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("zero-charge", text, data))
        }
        Verb::GuestSharing(args) => {
            let data = crate::guest_sharing::run_json(&args.input)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("guest-sharing", text, data))
        }
        Verb::IncognitoReport(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid incognito-report arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::incognito_report::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("incognito-report", text, data))
        }
        Verb::ReviewInbox(args) => {
            let inbox: serde_json::Value = serde_json::from_str(&args.inbox)
                .context("invalid review-inbox inbox")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let input = json!({
                "action": args.action,
                "id": args.id,
                "inbox": inbox,
            });
            let data =
                crate::review_inbox::run(&input).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = crate::review_inbox::render_review_inbox_receipt(&data);
            Ok(Outcome::new("review-inbox", text, data))
        }
        Verb::NoTokenTax(args) => {
            let data = crate::no_token_tax::run_json(&args.input)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("no-token-tax", text, data))
        }
        Verb::AutoWiki(args) => run_auto_wiki(args),
        Verb::CrossHostNamespace(args) => run_cross_host_namespace(ctx, args),
        Verb::ConsolidationScheduler(args) => run_consolidation_scheduler(args),
        Verb::DeadResurrection(args) => run_dead_resurrection(args),
        Verb::ToolRoaming(args) => run_tool_roaming(args),
        Verb::HostRecipe(args) => run_host_recipe(args),
        Verb::HostTemplates(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid host-templates arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::host_templates::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("host-templates", text, data))
        }
        Verb::HostDiscovery(args) => {
            let value = crate::host_discovery::from_json(&args.input).ok_or_else(|| {
                ErrorOutcome::from_anyhow(&anyhow::anyhow!("invalid host-discovery arguments"))
            })?;
            let receipt = crate::host_discovery::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("host-discovery", text, data))
        }
        Verb::HeadlessRegistration(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid headless-registration arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::headless_registration::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("headless-registration", text, data))
        }
        Verb::WindowsQuoting(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid windows-quoting arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::windows_quoting::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("windows-quoting", text, data))
        }
        Verb::LocalMcpScan(args) => run_local_mcp_scan(args),
        Verb::BenchmarkArena(args) => run_benchmark_arena(args),
        Verb::TeamMcpRegistry(args) => run_team_mcp_registry(args),
        Verb::UsageAnalytics(args) => run_usage_analytics(args),
        Verb::DriftAlarms(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid drift-alarms arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::drift_alarms::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("drift-alarms", text, data))
        }
        Verb::EnvContract(args) => run_env_contract(args),
        Verb::WorkspaceResolver(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid workspace-resolver arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::workspace_resolver::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("workspace-resolver", text, data))
        }
        Verb::ToolFiltering(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid tool-filtering arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::tool_filtering::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("tool-filtering", text, data))
        }
        Verb::VersionSkew(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid version-skew arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::version_skew::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("version-skew", text, data))
        }
        Verb::McpFirewall(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid mcp-firewall arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = mcp_firewall_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("mcp-firewall", text, data))
        }
        Verb::Apprenticeship(args) => run_apprenticeship(args),
        Verb::ChangeSimulation(args) => run_change_simulation(args),
        Verb::OwnershipInference(args) => run_ownership_inference(args),
        Verb::ParcelShipping(args) => run_parcel_shipping(args),
        Verb::SamplingGate(args) => run_sampling_gate(args),
        Verb::RoutingHeaders(args) => run_routing_headers(args),
        Verb::OriginValidation(args) => run_origin_validation(args),
        Verb::OmpConfig(args) => run_omp_config(args),
        Verb::ClineWriter(args) => run_cline_writer(args),
        Verb::GooseWriter(args) => run_goose_writer(args),
        Verb::ContinueBlock(args) => run_continue_block(args),
        Verb::AcpHandshake(args) => run_acp_handshake(args),
        Verb::LspTools(args) => run_lsp_tools(args),
        Verb::ErrorEnvelope(args) => run_error_envelope(args),
        Verb::TokenBudget(args) => run_token_budget(args),
        Verb::CallsLeft(args) => run_calls_left(args),
        Verb::EgressRedactor(args) => run_egress_redactor(args),
        Verb::HttpFallback(args) => run_http_fallback(args),
        Verb::StdioOnly(args) => run_stdio_only(args),
        Verb::ProjectTemplate(args) => run_project_template(args),
        Verb::ComparisonPages(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.rows)
                .context("invalid comparison-pages arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = comparison_pages_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("comparison-pages", text, data))
        }
        Verb::TemporalRectangle(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid temporal-rectangle arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = temporal_rectangle_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("temporal-rectangle", text, data))
        }
        Verb::ShadowGit(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid shadow-git arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = shadow_git_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("shadow-git", text, data))
        }
        Verb::MetricsProgramme(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid metrics-programme arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::metrics_programme::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("metrics-programme", text, data))
        }
        Verb::PilotProgramme(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid pilot-programme arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let pilot_value = pilot_programme_value(&value);
            let receipt = crate::pilot_programme::run(&pilot_value)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
                .context("encode pilot-programme receipt")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("pilot-programme", text, data))
        }
        Verb::ServicesDelivery(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid services-delivery arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::services_delivery::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("services-delivery", text, data))
        }
        Verb::PermissionRetrieval(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid permission-retrieval arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::permission_retrieval::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("permission-retrieval", text, data))
        }
        Verb::ZkLaneMatrix(args) => run_zk_lane_matrix(args),
        Verb::TelemetryPrivacy(args) => run_telemetry_privacy(args),
        Verb::TextGeometry(args) => run_text_geometry(args),
        Verb::ThemeResolver(args) => run_theme_resolver(args),
        Verb::EmbedGenerator(args) => run_embed_generator(args),
        Verb::GovernanceAddon(args) => run_governance_addon(args),
        Verb::SponsoredPacks(args) => run_sponsored_packs(args),
        Verb::MissionBoard(args) => run_mission_board(args),
        Verb::PinnedPacks(args) => run_pinned_packs(args),
        Verb::PerformanceLeagues(args) => run_performance_leagues(args),
        Verb::DockerImportPlan(args) => run_docker_import_plan(args),
        Verb::StreamingRetry(args) => run_streaming_retry(args),
        Verb::RememberedGrants(args) => run_remembered_grants(args),
        Verb::ProposalsWall(args) => run_proposals_wall(args),
        Verb::FrameScheduling(args) => run_frame_scheduling(args),
        Verb::PlainMode(args) => run_plain_mode(args),
        Verb::ToolDiscovery(args) => run_tool_discovery(args),
        Verb::LegalBrandOps(args) => run_legal_brand_ops(args),
        Verb::OpsRota(args) => run_ops_rota(args),
        Verb::DocsDrift(args) => run_docs_drift(args),
        Verb::ImportRoundtrip(args) => run_import_roundtrip(args),
        Verb::TranscriptFind(args) => run_transcript_find(args),
        Verb::KeyStack(args) => run_key_stack(args),
        Verb::PriceNotice(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid price-notice arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::price_notice::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("price-notice", text, data))
        }
        Verb::TaxBreakup(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid tax-breakup arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::tax_breakup::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("tax-breakup", text, data))
        }
        Verb::UpdatePolicy(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid update-policy arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::update_policy::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("update-policy", text, data))
        }
        Verb::StagedRestore(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid staged-restore arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = staged_restore_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let mut outcome = Outcome::new("staged-restore", text, data);
            // A refused restore (missing live, checksum mismatch) is a
            // receipt, not a success: a gate must see the refusal.
            let restored = outcome
                .data
                .get("outcome")
                .and_then(serde_json::Value::as_str)
                == Some(crate::staged_restore::OUTCOME_RESTORED);
            if !restored {
                outcome.exit_code = ExitCode::Unexpected as u8;
            }
            Ok(outcome)
        }
        Verb::ShelfDiff(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid shelf-diff arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::shelf_diff::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let mut outcome = Outcome::new("shelf-diff", text, data);
            let clean = outcome
                .data
                .get("clean")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            if !clean {
                outcome.exit_code = ExitCode::Unexpected as u8;
            }
            Ok(outcome)
        }
        Verb::CorruptionFixture(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid corruption-fixture arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::corruption_fixture::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let mut outcome = Outcome::new("corruption-fixture", text, data);
            // A corrupted graph must never read as a passing check.
            let clean = outcome
                .data
                .get("answers_clean")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            if !clean {
                outcome.exit_code = ExitCode::Unexpected as u8;
            }
            Ok(outcome)
        }
        // Wave-6 P0-01..P0-04 receipt kernels. Each is a CLI-side receipt
        // checker over caller-supplied evidence: it is not cloud enforcement
        // and not proof that any gate passed. A refusal is returned as a
        // receipt carrying its named reason, so a caller can read it.
        Verb::ClaimGate(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid claim-gate arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::claim_gate::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("claim-gate", text, data))
        }
        Verb::IdentityDenial(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid identity-denial arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::identity_denial::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("identity-denial", text, data))
        }
        Verb::BillingAuthority(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid billing-authority arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::billing_authority::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("billing-authority", text, data))
        }
        Verb::McpAudience(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid mcp-audience arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::mcp_audience::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("mcp-audience", text, data))
        }
        // Wave-6 P0-05..P0-08 receipt kernels. Each is a CLI-side checker over
        // caller-supplied evidence: not cloud enforcement, not proof a gate
        // passed. The local `Value` is converted at this edge and the receipt
        // is read back field by field, never from a second source.
        Verb::DeviceApprovalReceipt(args) => run_device_approval_receipt(args),
        Verb::CredentialConfinementReceipt(args) => run_credential_confinement_receipt(args),
        Verb::ScimOrgScopeReceipt(args) => run_scim_org_scope_receipt(args),
        Verb::SessionPkReceipt(args) => run_session_pk_receipt(args),
        // Wave-6 P0-10..P0-12 and P0-16 receipt kernels. Each is a CLI-side
        // checker over caller-supplied evidence: not cloud enforcement and not
        // proof a gate passed. The std-only local `Value` is converted at this
        // edge and the receipt is read back from the kernel, not a second source.
        Verb::PaidWindowReceipt(args) => run_paid_window_receipt(args),
        Verb::AuditDualWriteReceipt(args) => run_audit_dual_write_receipt(args),
        Verb::MoneyLeakReceipt(args) => run_money_leak_receipt(args),
        Verb::ErasureReceipt(args) => run_erasure_receipt(args),
        // Wave-6 F171 host-fixture gate: a bounded checker over caller-supplied
        // host fixtures, NOT the full multi-host pilot proof. It runs no host,
        // opens no socket and reads no repository or index; the std-only local
        // `Value` is converted at this edge and the receipt read from the kernel.
        Verb::HostFixtureGate(args) => run_host_fixture_gate(args),
        Verb::FocusContract(args) => run_focus_contract(args),
        Verb::PtyBudget(args) => run_pty_budget(args),
        Verb::LogsPipeline(args) => run_logs_pipeline(args),
        Verb::ContextLoader(args) => run_context_loader(args),
        Verb::SettledEvidence(args) => run_settled_evidence(args),
        Verb::GraphQuery(args) => run_graph_query(args),
        Verb::RevisionGuard(args) => run_revision_guard(args),
        Verb::SessionLease(args) => run_session_lease(args),
        Verb::MigrationProvenance(args) => run_migration_provenance(args),
        Verb::ConfidentialGate(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid confidential-gate arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::confidential_gate::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("confidential-gate", text, data))
        }
        Verb::CrossHostReceipts(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid cross-host-receipts arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let own = cross_host_receipts_value_from_serde(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let receipt = crate::cross_host_receipts::run(&own)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("cross-host-receipts", text, data))
        }
        Verb::McpDiagnostics(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid mcp-diagnostics arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::mcp_diagnostics::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("mcp-diagnostics", text, data))
        }
        Verb::ConfigLayers(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid config-layers arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::config_layers::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("config-layers", text, data))
        }
        Verb::ConfigMigration(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid config-migration arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::config_migration::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("config-migration", text, data))
        }
        Verb::ConnectFlow(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid connect-flow arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::connect_flow::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("connect-flow", text, data))
        }
        Verb::LiveHostSmoke(args) => run_live_host_smoke(args),
        Verb::OrgBrainAnswers(args) => run_org_brain_answers(args),
        Verb::OrphanReaper(args) => run_orphan_reaper(args),
        Verb::PermissionsDrill(args) => run_permissions_drill(args),
        Verb::FailureRecovery(args) => run_failure_recovery(args),
        Verb::HostE2EHarness(args) => run_host_e2e_harness(args),
        Verb::MemoryForensics(args) => run_memory_forensics(args),
        Verb::EpistemicCalibration(args) => run_epistemic_calibration(args),
        Verb::MeetingToMemory(args) => run_meeting_to_memory(args),
        Verb::CustomerIsolation(args) => run_customer_isolation(args),
        Verb::PartnerFederationCore(args) => run_partner_federation_core(args),
        Verb::SkillsLibrary(args) => run_skills_library(args),
        Verb::TeamContextApi(args) => run_team_context_api(args),
        Verb::SharedSessions(args) => run_shared_sessions(args),
        Verb::CommunityGovernance(args) => run_community_governance(args),
        Verb::ApprovalTiersCore(args) => {
            let data =
                approval_tiers_core_run(&args.input).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("approval-tiers-core", text, data))
        }
        Verb::OauthGrantCore(args) => {
            let data =
                oauth_grant_core_run(&args.input).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("oauth-grant-core", text, data))
        }
        Verb::HookScrubCore(args) => {
            let data =
                hook_scrub_core_run(&args.input).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("hook-scrub-core", text, data))
        }
        Verb::ProfileCapsCore(args) => {
            let data =
                profile_caps_core_run(&args.input).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("profile-caps-core", text, data))
        }
        Verb::HostUpgradeMatrix(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid host-upgrade-matrix arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::host_upgrade_matrix::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("host-upgrade-matrix", text, data))
        }
        Verb::LaborMarketplace(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid labor-marketplace arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::labor_marketplace::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("labor-marketplace", text, data))
        }
        Verb::ProfileIntent(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid profile-intent arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::profile_intent::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("profile-intent", text, data))
        }
        Verb::SandboxPerms(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid sandbox-perms arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::sandbox_perms::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("sandbox-perms", text, data))
        }
        Verb::SkillDiscovery(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid skill-discovery arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::skill_discovery::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("skill-discovery", text, data))
        }
        Verb::SupportBundle(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid support-bundle arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::support_bundle::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("support-bundle", text, data))
        }
        Verb::RoutingConsent(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid routing-consent arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = routing_consent_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("routing-consent", text, data))
        }
        Verb::LineageTimeline(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid lineage-timeline arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = lineage_timeline_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("lineage-timeline", text, data))
        }
        Verb::DecisionLineage(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid decision-lineage arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = decision_lineage_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("decision-lineage", text, data))
        }
        Verb::OnboardingLadder(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid onboarding-ladder arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = onboarding_ladder_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("onboarding-ladder", text, data))
        }
        Verb::CapsuleSeal(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid capsule-seal arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = capsule_seal_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("capsule-seal", text, data))
        }
        Verb::SummaryProof(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid summary-proof arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = summary_proof_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("summary-proof", text, data))
        }
        Verb::TeammatePersona(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid teammate-persona arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = teammate_persona_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("teammate-persona", text, data))
        }
        Verb::SandboxRedTeam(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid sandbox-red-team arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = sandbox_red_team_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("sandbox-red-team", text, data))
        }
        Verb::MemoryCompile(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid memory-compile arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = memory_compile_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("memory-compile", text, data))
        }
        Verb::AnnotationsHintsTrust(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid annotations-hints-trust arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                annotations_hints_trust_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("annotations-hints-trust", text, data))
        }
        Verb::Resumability(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid resumability arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::resumability::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("resumability", text, data))
        }
        Verb::JsonrpcValidate(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid jsonrpc-validate arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = jsonrpc_validate_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("jsonrpc-validate", text, data))
        }
        Verb::PaginationFollower(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid pagination-follower arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                pagination_follower_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("pagination-follower", text, data))
        }
        Verb::DisclosureProof(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid disclosure-proof arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = disclosure_proof_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("disclosure-proof", text, data))
        }
        Verb::PoisonQuarantine(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid poison-quarantine arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = poison_quarantine_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("poison-quarantine", text, data))
        }
        Verb::EvidencePack(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid evidence-pack arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = evidence_pack_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("evidence-pack", text, data))
        }
        Verb::DeadmanSwitch(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid deadman-switch arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = deadman_switch_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("deadman-switch", text, data))
        }
        Verb::MeteringLiability(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid metering-liability arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = metering_liability_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("metering-liability", text, data))
        }
        Verb::PaletteHonesty(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid palette-honesty arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = palette_honesty_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("palette-honesty", text, data))
        }
        Verb::EvidenceChangeExpiry(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid evidence-change-expiry arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                evidence_change_expiry_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("evidence-change-expiry", text, data))
        }
        Verb::TaskContextManifest(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid task-context-manifest arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                task_context_manifest_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("task-context-manifest", text, data))
        }
        Verb::AirgappedVault(args) => run_airgapped_vault(args),
        Verb::DocsMcp(args) => run_docs_mcp(args),
        Verb::TemplateGallery(args) => run_template_gallery(args),
        Verb::IntegrationDirectory(args) => run_integration_directory(args),
        Verb::MemoryDividends(args) => run_memory_dividends(args),
        Verb::OutcomeSettlements(args) => run_outcome_settlements(args),
        Verb::MemoryApiPilots(args) => run_memory_api_pilots(args),
        Verb::WhiteLabel(args) => run_white_label(args),
        Verb::CliffConcierge(args) => run_cliff_concierge(args),
        Verb::BackupDrills(args) => run_backup_drills(args),
        Verb::EvalOps(args) => run_eval_ops(args),
        Verb::CharterGate(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid charter-gate arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let own =
                charter_gate_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let receipt = crate::charter_gate::run(&own)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("charter-gate", text, data))
        }
        Verb::TollRefusal(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid toll-refusal arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let own =
                toll_refusal_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let receipt = crate::toll_refusal::run(&own)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("toll-refusal", text, data))
        }
        Verb::PackClosings(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid pack-closings arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let own = pack_closings_value_from_serde(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let receipt = crate::pack_closings::run(&own)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("pack-closings", text, data))
        }
        Verb::PilotReceipts(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid pilot-receipts arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let own = pilot_receipts_value_from_serde(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let receipt = crate::pilot_receipts::run(&own)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("pilot-receipts", text, data))
        }
        Verb::GraphSyncRoundtrip(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid graph-sync-roundtrip arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                graph_sync_roundtrip_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("graph-sync-roundtrip", text, data))
        }
        Verb::TranscriptVisibility(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid transcript-visibility arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                transcript_visibility_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("transcript-visibility", text, data))
        }
        Verb::CostGrounding(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid cost-grounding arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = cost_grounding_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("cost-grounding", text, data))
        }
        Verb::ClaimRevision(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid claim-revision arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = claim_revision_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("claim-revision", text, data))
        }
        Verb::WatchdogProposals(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid watchdog-proposals arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = watchdog_proposals_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("watchdog-proposals", text, data))
        }
        Verb::TwinReceiptParity(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid twin-receipt-parity arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                twin_receipt_parity_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("twin-receipt-parity", text, data))
        }
        Verb::IndexExitReceipt(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid index-exit-receipt arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = index_exit_receipt_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("index-exit-receipt", text, data))
        }
        Verb::WikiCitationGate(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid wiki-citation-gate arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = wiki_citation_gate_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("wiki-citation-gate", text, data))
        }
        Verb::CustodyGrants(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid custody-grants arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::custody_grants::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("custody-grants", text, data))
        }
        Verb::ScopeSubscriptions(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid scope-subscriptions arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::scope_subscriptions::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("scope-subscriptions", text, data))
        }
        Verb::QueryVerbUnifier(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid query-verb-unifier arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::query_verb_unifier::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("query-verb-unifier", text, data))
        }
        Verb::ScipSeparation(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid scip-separation arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::scip_separation::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("scip-separation", text, data))
        }
        Verb::CoverageEnvelope(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid coverage-envelope arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::coverage_envelope::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("coverage-envelope", text, data))
        }
        Verb::NeuralSymbolicPromotion(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid neural-symbolic-promotion arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                neural_symbolic_promotion_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("neural-symbolic-promotion", text, data))
        }
        Verb::TwinReconcileGate(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid twin-reconcile-gate arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                twin_reconcile_gate_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("twin-reconcile-gate", text, data))
        }
        Verb::SkillEvolutionGate(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid skill-evolution-gate arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                skill_evolution_gate_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("skill-evolution-gate", text, data))
        }
        Verb::ScipTiers(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid scip-tiers arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::scip_tiers::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("scip-tiers", text, data))
        }
        Verb::SkillEvolution(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid skill-evolution arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::skill_evolution::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("skill-evolution", text, data))
        }
        Verb::SyntheticPersonas(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid synthetic-personas arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::synthetic_personas::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("synthetic-personas", text, data))
        }
        Verb::ConsoleCorrectness(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid console-correctness arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::console_correctness::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("console-correctness", text, data))
        }
        Verb::NeuralSymbolic(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid neural-symbolic arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data =
                crate::neural_symbolic::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("neural-symbolic", text, data))
        }
        Verb::OffboardingCapsule(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid offboarding-capsule arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::offboarding_capsule::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("offboarding-capsule", text, data))
        }
        Verb::QuarantineService(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid quarantine-service arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::quarantine_service::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("quarantine-service", text, data))
        }
        Verb::ReferenceArchitecture(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid reference-architecture arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = crate::reference_architecture::run(&value)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("reference-architecture", text, data))
        }
        Verb::CausalTierGate(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid causal-tier-gate arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = causal_tier_gate_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("causal-tier-gate", text, data))
        }
        Verb::InstallGate(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid install-gate arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let own =
                install_gate_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let receipt = crate::install_gate::run(&own)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("install-gate", text, data))
        }
        Verb::HelpDedupe(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid help-dedupe arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let own =
                help_dedupe_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let receipt = crate::help_dedupe::run(&own)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("help-dedupe", text, data))
        }
        Verb::KeySource(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid key-source arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let own =
                key_source_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let receipt = crate::key_source::run(&own)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
            let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("key-source", text, data))
        }
        Verb::SemanticDiff(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid semantic-diff arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = semantic_diff_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("semantic-diff", text, data))
        }
        Verb::ReceiptArtifacts(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid receipt-artifacts arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = receipt_artifacts_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("receipt-artifacts", text, data))
        }
        Verb::SyncV2(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid sync-v2 arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = sync_v2_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("sync-v2", text, data))
        }
        Verb::BlastRadiusV2(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid blast-radius-v2 arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = blast_radius_v2_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("blast-radius-v2", text, data))
        }
        Verb::ReleaseSignature(args) => {
            let value: serde_json::Value = serde_json::from_str(&args.input)
                .context("invalid release-signature arguments")
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let data = release_signature_run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            let text = serde_json::to_string_pretty(&data)
                .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
            Ok(Outcome::new("release-signature", text, data))
        }
    }
}

/// Convert a `serde_json` value into the semantic-diff core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn semantic_diff_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::semantic_diff::Value> {
    use crate::semantic_diff::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("semantic-diff numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(semantic_diff_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), semantic_diff_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one semantic-diff request and return its receipt as JSON.
fn semantic_diff_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::semantic_diff::run(&semantic_diff_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("semantic-diff result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the receipt-artifacts core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn receipt_artifacts_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::receipt_artifacts::Value> {
    use crate::receipt_artifacts::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("receipt-artifacts numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(receipt_artifacts_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), receipt_artifacts_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one receipt-artifacts request and return its receipt as JSON.
fn receipt_artifacts_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::receipt_artifacts::run(&receipt_artifacts_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("receipt-artifacts result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the sync-v2 core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn sync_v2_value_from_serde(value: &serde_json::Value) -> Result<crate::sync_v2::Value> {
    use crate::sync_v2::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(
            number
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("sync-v2 numbers must be unsigned integers"))?,
        ),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(sync_v2_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), sync_v2_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one sync-v2 request and return its receipt as JSON.
fn sync_v2_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::sync_v2::run(&sync_v2_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("sync-v2 result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the blast-radius-v2 core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn blast_radius_v2_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::blast_radius_v2::Value> {
    use crate::blast_radius_v2::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("blast-radius-v2 numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(blast_radius_v2_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), blast_radius_v2_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one blast-radius-v2 request and return its receipt as JSON.
fn blast_radius_v2_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::blast_radius_v2::run(&blast_radius_v2_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("blast-radius-v2 result was not valid JSON: {error}"))
}

/// Convert a `serde_json` value into the release-signature core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn release_signature_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::release_signature::Value> {
    use crate::release_signature::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("release-signature numbers must be unsigned integers")
        })?),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(release_signature_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), release_signature_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one release-signature request and return its receipt as JSON.
fn release_signature_run(value: &serde_json::Value) -> Result<serde_json::Value> {
    let result = crate::release_signature::run(&release_signature_value_from_serde(value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    serde_json::from_str(&result.to_json_string())
        .map_err(|error| anyhow::anyhow!("release-signature result was not valid JSON: {error}"))
}

/// `mn repomap-packing '<json>'` — rank and pack syms under a byte budget.
/// The core accepts `syms`/`symbols`, `budget`/`budget_bytes` and
/// `map_enabled`/`map_off`; map-off packs nothing and says so.
fn run_repomap_packing(args: &crate::cli::RepomapPackingArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid repomap-packing arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::repomap_packing::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("repomap-packing", text, data))
}

/// `mn session-lifecycle '<json>'` — continue, fork or leniently load.
/// A flat `id`/`name` plus `turns` is normalised into the `session`
/// object the core expects; an id with no session still refuses by name.
fn run_session_lifecycle(args: &crate::cli::SessionLifecycleArgs) -> Result<Outcome, ErrorOutcome> {
    let mut value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid session-lifecycle arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    if let Some(object) = value.as_object_mut()
        && !object.contains_key("session")
    {
        let id = object
            .get("id")
            .or_else(|| object.get("name"))
            .filter(|value| value.is_string())
            .cloned();
        if let (Some(id), Some(turns)) = (id, object.get("turns").cloned()) {
            object.insert("session".to_string(), json!({ "id": id, "turns": turns }));
        }
    }
    let data = crate::session_lifecycle::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("session-lifecycle", text, data))
}

/// `mn steering '<json>'` — enqueue/stage while busy, deliver at a boundary.
/// Flat `pending`/`staged`/`boundary` pass through to the core; an `ops`
/// array of enqueue/stage/boundary entries is folded into those fields.
fn run_steering(args: &crate::cli::SteeringArgs) -> Result<Outcome, ErrorOutcome> {
    let mut value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid steering arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    if let Some(object) = value.as_object_mut()
        && let Some(ops) = object.get("ops").cloned()
    {
        let text = |item: &serde_json::Value, keys: &[&str]| {
            keys.iter()
                .find_map(|key| item.get(key).and_then(serde_json::Value::as_str))
                .map(str::to_string)
        };
        let mut pending = object
            .get("pending")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut staged = object
            .get("staged")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut boundary = object
            .get("boundary")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if let Some(entries) = ops.as_array() {
            for entry in entries {
                if entry.as_str() == Some("boundary") {
                    boundary = true;
                    continue;
                }
                match entry.get("op").and_then(serde_json::Value::as_str) {
                    Some("enqueue" | "enqueue_steer") => {
                        if let Some(msg) = text(entry, &["msg", "message", "text", "steer"]) {
                            pending.push(json!(msg));
                        }
                    }
                    Some("stage" | "stage_mode") => {
                        if let Some(mode) = text(entry, &["mode", "name"]) {
                            staged.push(json!(mode));
                        }
                    }
                    Some("boundary") => boundary = true,
                    _ => {
                        if let Some(msg) = entry.get("enqueue").and_then(serde_json::Value::as_str)
                        {
                            pending.push(json!(msg));
                        } else if let Some(mode) =
                            entry.get("stage").and_then(serde_json::Value::as_str)
                        {
                            staged.push(json!(mode));
                        } else if entry.get("boundary").and_then(serde_json::Value::as_bool)
                            == Some(true)
                        {
                            boundary = true;
                        }
                    }
                }
            }
        }
        if !pending.is_empty() {
            object.insert("pending".to_string(), serde_json::Value::Array(pending));
        }
        if !staged.is_empty() {
            object.insert("staged".to_string(), serde_json::Value::Array(staged));
        }
        if boundary {
            object.insert("boundary".to_string(), json!(true));
        }
        object.remove("ops");
    }
    let data = crate::steering::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("steering", text, data))
}

/// `mn apprenticeship '<json>'` — extract lessons from repeated corrections.
/// A correction repeated in the same context becomes a lesson; a one-off
/// stays a one-off. Explicit `--corrections` wins over the positional object.
fn run_apprenticeship(args: &crate::cli::ApprenticeshipArgs) -> Result<Outcome, ErrorOutcome> {
    let value = apprenticeship_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::apprenticeship::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("apprenticeship", text, data))
}

fn apprenticeship_args_value(args: &crate::cli::ApprenticeshipArgs) -> Result<serde_json::Value> {
    if let Some(corrections) = &args.corrections {
        let parsed: serde_json::Value =
            serde_json::from_str(corrections).context("invalid --corrections JSON")?;
        return Ok(match parsed {
            serde_json::Value::Array(_) => json!({ "corrections": parsed }),
            other => other,
        });
    }
    let input = args.input.as_deref().ok_or_else(|| {
        anyhow::anyhow!("apprenticeship needs a JSON object with a `corrections` array")
    })?;
    let parsed: serde_json::Value =
        serde_json::from_str(input).context("invalid apprenticeship arguments")?;
    Ok(match parsed {
        serde_json::Value::Array(_) => json!({ "corrections": parsed }),
        other => other,
    })
}

/// `mn token-budget '<json>'` — estimate text under the one estimator and
/// report whether the ceiling binds. Explicit `--estimator-id`, `--text`
/// and `--ceiling` win over the positional object.
fn run_token_budget(args: &crate::cli::TokenBudgetArgs) -> Result<Outcome, ErrorOutcome> {
    let value = token_budget_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::token_budget::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("token-budget", text, data))
}

fn token_budget_args_value(args: &crate::cli::TokenBudgetArgs) -> Result<serde_json::Value> {
    let mut object = match &args.input {
        Some(input) => {
            let parsed: serde_json::Value =
                serde_json::from_str(input).context("invalid token-budget arguments")?;
            match parsed {
                serde_json::Value::Object(map) => map,
                _ => {
                    return Err(anyhow::anyhow!(
                        "token-budget input must be a JSON object with `text` and `ceiling`"
                    ));
                }
            }
        }
        None => serde_json::Map::new(),
    };
    if let Some(estimator_id) = &args.estimator_id {
        object.insert("estimator_id".to_string(), json!(estimator_id));
    }
    if let Some(text) = &args.text {
        object.insert("text".to_string(), json!(text));
    }
    if let Some(ceiling) = args.ceiling {
        object.insert("ceiling".to_string(), json!(ceiling));
    }
    Ok(serde_json::Value::Object(object))
}

/// `mn calls-left '<json>'` — derive calls left from the ledger balance by
/// the caller-supplied per-call charge. Explicit `--balance-micros`,
/// `--per-call-micros` and `--displayed` win over the positional object.
fn run_calls_left(args: &crate::cli::CallsLeftArgs) -> Result<Outcome, ErrorOutcome> {
    let value = calls_left_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::calls_left::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("calls-left", text, data))
}

fn calls_left_args_value(args: &crate::cli::CallsLeftArgs) -> Result<serde_json::Value> {
    let mut object = match &args.input {
        Some(input) => {
            let parsed: serde_json::Value =
                serde_json::from_str(input).context("invalid calls-left arguments")?;
            match parsed {
                serde_json::Value::Object(map) => map,
                _ => {
                    return Err(anyhow::anyhow!(
                        "calls-left input must be a JSON object with `balance_micros` and `per_call_micros`"
                    ));
                }
            }
        }
        None => serde_json::Map::new(),
    };
    if let Some(balance_micros) = args.balance_micros {
        object.insert("balance_micros".to_string(), json!(balance_micros));
    }
    if let Some(per_call_micros) = args.per_call_micros {
        object.insert("per_call_micros".to_string(), json!(per_call_micros));
    }
    if let Some(displayed) = args.displayed {
        object.insert("displayed".to_string(), json!(displayed));
    }
    Ok(serde_json::Value::Object(object))
}

/// `mn egress-redactor '<json>'` — replace shaped secrets in text with the
/// fixed placeholder; the submitted text never appears in an error.
/// Explicit `--text` wins over the positional object or bare JSON string.
fn run_egress_redactor(args: &crate::cli::EgressRedactorArgs) -> Result<Outcome, ErrorOutcome> {
    let value = if let Some(text) = &args.text {
        json!({ "text": text })
    } else if let Some(input) = &args.input {
        serde_json::from_str(input).unwrap_or_else(|_| json!(input))
    } else {
        serde_json::Value::Null
    };
    let data = crate::egress_redactor::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("egress-redactor", text, data))
}

/// `mn change-simulation '<json>'` — compare before/after declaration
/// snapshots and report added, removed and changed rows with witnesses.
/// Explicit `--before` / `--after` win over the positional object.
fn run_change_simulation(args: &crate::cli::ChangeSimulationArgs) -> Result<Outcome, ErrorOutcome> {
    let (before, after) =
        change_simulation_snapshots(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let own_list = |lines: &[String]| {
        crate::change_simulation::Value::Arr(
            lines
                .iter()
                .map(|line| crate::change_simulation::Value::Str(line.clone()))
                .collect(),
        )
    };
    let own_args = crate::change_simulation::Value::Obj(std::collections::BTreeMap::from([
        ("before".to_string(), own_list(&before)),
        ("after".to_string(), own_list(&after)),
    ]));
    let receipt = crate::change_simulation::run(&own_args)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("change-simulation", text, data))
}

fn change_simulation_snapshots(
    args: &crate::cli::ChangeSimulationArgs,
) -> Result<(Vec<String>, Vec<String>)> {
    let mut before: Option<serde_json::Value> = None;
    let mut after: Option<serde_json::Value> = None;
    if let Some(input) = &args.input {
        let parsed: serde_json::Value =
            serde_json::from_str(input).context("invalid change-simulation arguments")?;
        match &parsed {
            serde_json::Value::Object(fields) => {
                before = fields.get("before").cloned();
                after = fields.get("after").cloned();
            }
            _ => {
                return Err(anyhow::anyhow!(
                    "change-simulation input must be a JSON object with `before` and `after` arrays"
                ));
            }
        }
    }
    if let Some(raw) = &args.before {
        before = Some(change_simulation_snapshot(raw, "--before")?);
    }
    if let Some(raw) = &args.after {
        after = Some(change_simulation_snapshot(raw, "--after")?);
    }
    let before = change_simulation_strings(
        before.ok_or_else(|| anyhow::anyhow!("change-simulation needs a `before` snapshot"))?,
        "before",
    )?;
    let after = change_simulation_strings(
        after.ok_or_else(|| anyhow::anyhow!("change-simulation needs an `after` snapshot"))?,
        "after",
    )?;
    Ok((before, after))
}

fn change_simulation_snapshot(raw: &str, flag: &str) -> Result<serde_json::Value> {
    match serde_json::from_str(raw) {
        Ok(value @ serde_json::Value::Array(_)) => Ok(value),
        Ok(serde_json::Value::String(text)) => Ok(json!([text])),
        Ok(_) => Err(anyhow::anyhow!(
            "{flag} must be a JSON array of declaration strings"
        )),
        Err(error) => Err(error).with_context(|| format!("invalid {flag} JSON")),
    }
}

fn change_simulation_strings(value: serde_json::Value, key: &str) -> Result<Vec<String>> {
    let items = value
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("'{key}' must be an array of declaration strings"))?;
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| anyhow::anyhow!("'{key}' must contain only declaration strings"))
        })
        .collect()
}

/// `mn ownership-inference --paths '<json>'`: resolve the explicit owner
/// attestation on each supplied path. A path without an attestation abstains
/// and is listed as such; no owner is ever guessed from the path's shape.
fn run_ownership_inference(
    args: &crate::cli::OwnershipInferenceArgs,
) -> Result<Outcome, ErrorOutcome> {
    let parsed: serde_json::Value =
        serde_json::from_str(&args.paths).context("invalid --paths JSON")?;
    let parsed = if parsed.is_array() {
        json!({ "paths": parsed })
    } else {
        parsed
    };
    let local = crate::ownership_inference::from_json(&parsed.to_string()).ok_or_else(|| {
        anyhow::anyhow!(
            "ownership-inference arguments must be a JSON object with a paths array of strings"
        )
    })?;
    let receipt = crate::ownership_inference::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("ownership-inference", text, data))
}

/// `mn parcel-shipping '<json>'`: build a content-hashed parcel manifest
/// from `paths` rows, or verify one supplied parcel against its content.
/// A failed verification is stated in the receipt (`matches: false`).
fn run_parcel_shipping(args: &crate::cli::ParcelShippingArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid parcel-shipping arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::parcel_shipping::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("parcel-shipping", text, data))
}

/// `mn legal-brand-ops '<json>'` — measure review-cadence readiness over
/// the supplied assets at the caller's `now_ms`. An overdue asset is named
/// in the receipt; an empty calendar is `0/0` and never ready.
fn run_legal_brand_ops(args: &crate::cli::LegalBrandOpsArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid legal-brand-ops arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::legal_brand_ops::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("legal-brand-ops", text, data))
}

/// `mn ops-rota '<json>'` — measure runbook exercise recency at the
/// caller's `now_ms`. Stale and never-exercised runbooks are named gaps;
/// an empty rota is `0/0` and never ready.
fn run_ops_rota(args: &crate::cli::OpsRotaArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid ops-rota arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = ops_rota_value_from_json(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::ops_rota::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("ops-rota", text, data))
}

/// Convert a parsed JSON value into the ops rota's own value shape. Numbers
/// must be unsigned integers, matching the core: a fractional or negative
/// timestamp is an error here rather than a silent truncation.
fn ops_rota_value_from_json(value: &serde_json::Value) -> Result<crate::ops_rota::Value> {
    use crate::ops_rota::Value as RotaValue;
    Ok(match value {
        serde_json::Value::Null => RotaValue::Null,
        serde_json::Value::Bool(flag) => RotaValue::Bool(*flag),
        serde_json::Value::Number(number) => RotaValue::Num(number.as_u64().ok_or_else(|| {
            anyhow::anyhow!("ops-rota numbers must be unsigned integers, got {number}")
        })?),
        serde_json::Value::String(text) => RotaValue::Str(text.clone()),
        serde_json::Value::Array(items) => RotaValue::Arr(
            items
                .iter()
                .map(ops_rota_value_from_json)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => RotaValue::Obj(
            fields
                .iter()
                .map(|(key, field)| Ok((key.clone(), ops_rota_value_from_json(field)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// `mn docs-drift '<json>'` — compare documented claims against the current
/// code text at each code reference. Every drifted claim is named in the
/// receipt; a missing code reference is drift, never a clean check.
fn run_docs_drift(args: &crate::cli::DocsDriftArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid docs-drift arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::docs_drift::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("docs-drift", text, data))
}

/// `mn import-roundtrip` — compare before/after id snapshots and name every
/// lost or added id. Explicit `--before`/`--after`/`--kind` win over the
/// positional JSON object; the core refuses a malformed snapshot rather than
/// reporting a clean round trip.
fn run_import_roundtrip(args: &crate::cli::ImportRoundtripArgs) -> Result<Outcome, ErrorOutcome> {
    let mut value = match &args.input {
        Some(raw) => serde_json::from_str(raw)
            .context("invalid import-roundtrip arguments")
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?,
        None => json!({}),
    };
    if !value.is_object() {
        return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
            "import-roundtrip input must be a JSON object with `before` and `after` arrays, \
             got {value}"
        )));
    }
    if let Some(before) = &args.before {
        value["before"] = serde_json::from_str(before)
            .context("invalid --before JSON")
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    }
    if let Some(after) = &args.after {
        value["after"] = serde_json::from_str(after)
            .context("invalid --after JSON")
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    }
    if let Some(kind) = &args.kind {
        value["kind"] = json!(kind);
    }
    let data = crate::import_roundtrip::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("import-roundtrip", text, data))
}

/// `mn transcript-find` — search transcript lines for a needle and report
/// every match, the next match past `--after`, and whether anything sits
/// below the `--seen` mark. Explicit flags win over the positional object.
fn run_transcript_find(args: &crate::cli::TranscriptFindArgs) -> Result<Outcome, ErrorOutcome> {
    let mut value = match &args.input {
        Some(raw) => serde_json::from_str(raw)
            .context("invalid transcript-find arguments")
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?,
        None => json!({}),
    };
    if !value.is_object() {
        return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
            "transcript-find input must be a JSON object with `lines` and `needle`, got {value}"
        )));
    }
    if let Some(lines) = &args.lines {
        value["lines"] = serde_json::from_str(lines)
            .context("invalid --lines JSON")
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    }
    if let Some(needle) = &args.needle {
        value["needle"] = json!(needle);
    }
    if let Some(seen) = args.seen {
        value["seen"] = json!(seen);
    }
    if let Some(after) = args.after {
        value["after"] = json!(after);
    }
    let data = crate::transcript_find::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("transcript-find", text, data))
}

/// `mn key-stack` — peel one layer per key press off a JSON layer stack.
/// Explicit `--layers`/`--key`/`--presses` win over the positional object;
/// a press on an empty stack is reported as the quit signal, never a peel.
fn run_key_stack(args: &crate::cli::KeyStackArgs) -> Result<Outcome, ErrorOutcome> {
    let mut value = match &args.input {
        Some(raw) => serde_json::from_str(raw)
            .context("invalid key-stack arguments")
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?,
        None => json!({}),
    };
    if !value.is_object() {
        return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
            "key-stack input must be a JSON object with `layers` and `key` or `presses`, \
             got {value}"
        )));
    }
    if let Some(layers) = &args.layers {
        value["layers"] = serde_json::from_str(layers)
            .context("invalid --layers JSON")
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    }
    if let Some(presses) = &args.presses {
        value["presses"] = serde_json::from_str(presses)
            .context("invalid --presses JSON")
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    }
    if let Some(key) = &args.key {
        value["key"] = json!(key);
    }
    let data = crate::key_stack::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("key-stack", text, data))
}

/// Build the team-routing-check request object: the positional JSON object
/// (or an empty one) with explicit `--tenant-key` / `--teams` flags winning
/// over it.
fn team_routing_check_args_value(
    args: &crate::cli::TeamRoutingCheckArgs,
) -> Result<serde_json::Value> {
    let mut object = match &args.input {
        None => serde_json::Map::new(),
        Some(raw) => {
            let value: serde_json::Value =
                serde_json::from_str(raw).context("invalid team-routing-check arguments")?;
            match value {
                serde_json::Value::Object(fields) => fields,
                _ => anyhow::bail!("team-routing-check arguments must be a JSON object"),
            }
        }
    };
    if let Some(tenant_key) = &args.tenant_key {
        object.insert("tenant_key".to_string(), json!(tenant_key));
    }
    if let Some(teams) = &args.teams {
        let parsed: serde_json::Value =
            serde_json::from_str(teams).context("invalid team-routing-check --teams")?;
        object.insert("teams".to_string(), parsed);
    }
    Ok(serde_json::Value::Object(object))
}

/// `mn team-routing-check`: grade one tenant key for team-vs-team
/// isolation. An org-keyed key always reports not achievable; isolation
/// is never claimed without an embedded team id.
fn run_team_routing_check(
    args: &crate::cli::TeamRoutingCheckArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value = team_routing_check_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::team_routing_check::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("team-routing-check", text, data))
}

/// Build the help-discovery request object: the positional JSON object (or
/// an empty one) with explicit `--rows` / `--q` / `--all` flags winning
/// over it.
fn help_discovery_args_value(args: &crate::cli::HelpDiscoveryArgs) -> Result<serde_json::Value> {
    let mut object = match &args.input {
        None => serde_json::Map::new(),
        Some(raw) => {
            let value: serde_json::Value =
                serde_json::from_str(raw).context("invalid help-discovery arguments")?;
            match value {
                serde_json::Value::Object(fields) => fields,
                _ => anyhow::bail!("help-discovery arguments must be a JSON object"),
            }
        }
    };
    if let Some(rows) = &args.rows {
        let parsed: serde_json::Value =
            serde_json::from_str(rows).context("invalid help-discovery --rows")?;
        object.insert("rows".to_string(), parsed);
    }
    if let Some(q) = &args.q {
        object.insert("q".to_string(), json!(q));
    }
    if args.all {
        object.insert("all".to_string(), json!(true));
    }
    Ok(serde_json::Value::Object(object))
}

/// Convert a `serde_json` value into the help-discovery core's own
/// `Value`. The core stays dependency-free, so the wire conversion lives
/// here at the dispatch edge. Numbers must be unsigned integers.
fn help_discovery_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::help_discovery::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::help_discovery::Value::Null,
        serde_json::Value::Bool(flag) => crate::help_discovery::Value::Bool(*flag),
        serde_json::Value::Number(number) => crate::help_discovery::Value::Num(
            number
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("help-discovery numbers must be unsigned"))?,
        ),
        serde_json::Value::String(text) => crate::help_discovery::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::help_discovery::Value::Arr(
            items
                .iter()
                .map(help_discovery_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::help_discovery::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), help_discovery_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// `mn help-discovery`: grouped, counted, keyword-searchable help rows.
/// Hidden rows stay out of the listing and search unless asked for.
fn run_help_discovery(args: &crate::cli::HelpDiscoveryArgs) -> Result<Outcome, ErrorOutcome> {
    let value = help_discovery_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let own = help_discovery_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let result = crate::help_discovery::run(&own)
        .map_err(|error| anyhow::anyhow!("{}", error.message()))
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data: serde_json::Value = serde_json::from_str(&result.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("help-discovery", text, data))
}

/// Build the input-editing request object: the positional JSON object (or
/// an empty one) with explicit `--text` / `--cursor` / `--killed` / `--op`
/// / `--ops` flags winning over it.
fn input_editing_args_value(args: &crate::cli::InputEditingArgs) -> Result<serde_json::Value> {
    let mut object = match &args.input {
        None => serde_json::Map::new(),
        Some(raw) => {
            let value: serde_json::Value =
                serde_json::from_str(raw).context("invalid input-editing arguments")?;
            match value {
                serde_json::Value::Object(fields) => fields,
                _ => anyhow::bail!("input-editing arguments must be a JSON object"),
            }
        }
    };
    if let Some(text) = &args.text {
        object.insert("text".to_string(), json!(text));
    }
    if let Some(cursor) = args.cursor {
        object.insert("cursor".to_string(), json!(cursor));
    }
    if let Some(killed) = &args.killed {
        object.insert("killed".to_string(), json!(killed));
    }
    if let Some(op) = &args.op {
        object.insert("op".to_string(), json!(op));
    }
    if let Some(ops) = &args.ops {
        let parsed: serde_json::Value =
            serde_json::from_str(ops).context("invalid input-editing --ops")?;
        object.insert("ops".to_string(), parsed);
    }
    Ok(serde_json::Value::Object(object))
}

/// `mn input-editing`: apply word-motion, kill, yank and undo operations
/// to one line and return the resulting receipt.
fn run_input_editing(args: &crate::cli::InputEditingArgs) -> Result<Outcome, ErrorOutcome> {
    let value = input_editing_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::input_editing::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("input-editing", text, data))
}

/// Build the presence-verify request object: the positional JSON object
/// (or a bare listings array) with an explicit `--listings` flag winning.
fn presence_verify_args_value(args: &crate::cli::PresenceVerifyArgs) -> Result<serde_json::Value> {
    let mut object = match &args.input {
        None => serde_json::Map::new(),
        Some(raw) => {
            let value: serde_json::Value =
                serde_json::from_str(raw).context("invalid presence-verify arguments")?;
            match value {
                serde_json::Value::Object(fields) => fields,
                serde_json::Value::Array(items) => {
                    let mut fields = serde_json::Map::new();
                    fields.insert("listings".to_string(), serde_json::Value::Array(items));
                    fields
                }
                _ => anyhow::bail!("presence-verify arguments must be a JSON object"),
            }
        }
    };
    if let Some(listings) = &args.listings {
        let parsed: serde_json::Value =
            serde_json::from_str(listings).context("invalid presence-verify --listings")?;
        object.insert("listings".to_string(), parsed);
    }
    Ok(serde_json::Value::Object(object))
}

/// `mn presence-verify`: verify a named listing is present with a live
/// detail page; missing and dead-detail listings are named in the receipt.
fn run_presence_verify(args: &crate::cli::PresenceVerifyArgs) -> Result<Outcome, ErrorOutcome> {
    let value = presence_verify_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::presence_verify::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("presence-verify", text, data))
}

/// Build the plan-mode request object: the positional JSON object (or an
/// empty one) with explicit `--op` / `--action` / `--mode` / `--current`
/// / `--approved` flags winning. An `op` field is read as the core's
/// `action` when no `action` was given.
fn plan_mode_args_value(args: &crate::cli::PlanModeArgs) -> Result<serde_json::Value> {
    let mut object = match &args.input {
        None => serde_json::Map::new(),
        Some(raw) => {
            let value: serde_json::Value =
                serde_json::from_str(raw).context("invalid plan-mode arguments")?;
            match value {
                serde_json::Value::Object(fields) => fields,
                _ => anyhow::bail!("plan-mode arguments must be a JSON object"),
            }
        }
    };
    if let Some(op) = &args.op {
        object.insert("op".to_string(), json!(op));
        object.insert("action".to_string(), json!(op));
    }
    if let Some(action) = &args.action {
        object.insert("action".to_string(), json!(action));
    }
    if let Some(mode) = &args.mode {
        object.insert("mode".to_string(), json!(mode));
    }
    if let Some(current) = &args.current {
        object.insert("current".to_string(), json!(current));
    }
    if let Some(approved) = args.approved {
        object.insert("approved".to_string(), json!(approved));
    }
    if !object.contains_key("action")
        && let Some(op) = object.get("op").cloned()
    {
        object.insert("action".to_string(), op);
    }
    Ok(serde_json::Value::Object(object))
}

/// `mn plan-mode`: enter Plan read-only, or move Plan -> Build only with
/// approval; an unapproved plan never becomes writable.
fn run_plan_mode(args: &crate::cli::PlanModeArgs) -> Result<Outcome, ErrorOutcome> {
    let value = plan_mode_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::plan_mode::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("plan-mode", text, data))
}

/// Build the replay-pieces request object: the positional JSON object
/// (or a bare lines array) with an explicit `--lines` flag winning.
fn replay_pieces_args_value(args: &crate::cli::ReplayPiecesArgs) -> Result<serde_json::Value> {
    let mut object = match &args.input {
        None => serde_json::Map::new(),
        Some(raw) => {
            let value: serde_json::Value =
                serde_json::from_str(raw).context("invalid replay-pieces arguments")?;
            match value {
                serde_json::Value::Object(fields) => fields,
                serde_json::Value::Array(items) => {
                    let mut fields = serde_json::Map::new();
                    fields.insert("lines".to_string(), serde_json::Value::Array(items));
                    fields
                }
                _ => anyhow::bail!("replay-pieces arguments must be a JSON object"),
            }
        }
    };
    if let Some(lines) = &args.lines {
        let parsed: serde_json::Value =
            serde_json::from_str(lines).context("invalid replay-pieces --lines")?;
        object.insert("lines".to_string(), parsed);
    }
    Ok(serde_json::Value::Object(object))
}

/// `mn replay-pieces`: re-derive a settled turn from its persisted piece
/// ids; a torn final line is counted, never invented.
fn run_replay_pieces(args: &crate::cli::ReplayPiecesArgs) -> Result<Outcome, ErrorOutcome> {
    let value = replay_pieces_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::replay_pieces::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("replay-pieces", text, data))
}

/// Resolve the `tier` field to a tier, fail-closed: a label `Tier::from_label`
/// accepts (after trim and case fold) wins, then the tier's wire word, and
/// anything else — missing, blank, non-string or unknown — is `T0`, the
/// tier that never runs.
fn policy_decide_tier(value: &serde_json::Value) -> crate::policy_decide::Tier {
    use crate::policy_decide::Tier;
    let raw = value
        .get("tier")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let label = raw.trim().to_ascii_uppercase();
    if let Ok(tier) = Tier::from_label(&label) {
        return tier;
    }
    let wire = raw.trim().to_ascii_lowercase();
    Tier::ALL
        .into_iter()
        .find(|tier| tier.wire_name() == wire)
        .unwrap_or(Tier::T0)
}

/// Resolve the `mode` field through `ModeInput::ALL`; an unknown or missing
/// mode fails closed to `Ask`, the read-only mode that refuses calls above
/// the read floor instead of waiving them.
fn policy_decide_mode(value: &serde_json::Value) -> crate::policy_decide::ModeInput {
    use crate::policy_decide::ModeInput;
    let raw = value
        .get("mode")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .replace('_', "-");
    ModeInput::ALL
        .into_iter()
        .find(|mode| mode.as_str() == raw)
        .unwrap_or(ModeInput::Ask)
}

/// Resolve the `autonomy` field through `AutonomyInput::ALL`; an unknown or
/// missing autonomy fails closed to `Ask`, which waives nothing.
fn policy_decide_autonomy(value: &serde_json::Value) -> crate::policy_decide::AutonomyInput {
    use crate::policy_decide::AutonomyInput;
    let raw = value
        .get("autonomy")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .replace('_', "-");
    AutonomyInput::ALL
        .into_iter()
        .find(|autonomy| autonomy.as_str() == raw)
        .unwrap_or(AutonomyInput::Ask)
}

/// `mn policy-decide '<json>'`: decide consent for one call from its
/// `tier`, `mode` and `autonomy` strings via `policy_decide::decide`. The
/// receipt names the outcome, the effective tier and the deciding rule;
/// unknown strings fail closed (tier `T0`, mode and autonomy `ask`).
fn run_policy_decide(args: &crate::cli::PolicyDecideArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid policy-decide arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    if !value.is_object() {
        return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
            "policy-decide arguments must be a JSON object"
        )));
    }
    let tier = policy_decide_tier(&value);
    let mode = policy_decide_mode(&value);
    let autonomy = policy_decide_autonomy(&value);
    let decision = crate::policy_decide::decide(tier, mode, autonomy);
    let data = json!({
        "outcome": decision.outcome.as_str(),
        "tier": decision.tier.as_str(),
        "rule_id": decision.rule_id,
        "mode": mode.as_str(),
        "autonomy": autonomy.as_str(),
        "allows": decision.allows(),
        "asks": decision.asks(),
        "denies": decision.denies(),
    });
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("policy-decide", text, data))
}

/// Convert a `serde_json` value into the remedy-table core's own `Value`.
/// Numbers must be integers; anything else is refused at the edge.
fn remedy_table_value_from_serde(value: &serde_json::Value) -> Result<crate::remedy_table::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::remedy_table::Value::Null,
        serde_json::Value::Bool(flag) => crate::remedy_table::Value::Bool(*flag),
        serde_json::Value::Number(number) => crate::remedy_table::Value::Int(
            number
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("remedy-table numbers must be integers"))?,
        ),
        serde_json::Value::String(text) => crate::remedy_table::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::remedy_table::Value::Arr(
            items
                .iter()
                .map(remedy_table_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::remedy_table::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), remedy_table_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

fn remedy_table_args_value(args: &crate::cli::RemedyTableArgs) -> Result<serde_json::Value> {
    let mut fields = serde_json::Map::new();
    if let Some(input) = &args.input {
        let parsed: serde_json::Value =
            serde_json::from_str(input).context("invalid remedy-table arguments")?;
        match parsed {
            serde_json::Value::Object(object) => fields.extend(object),
            other => anyhow::bail!(
                "remedy-table arguments must be a JSON object with `code` and `table`, got {other}"
            ),
        }
    }
    if let Some(code) = &args.code {
        fields.insert("code".to_string(), json!(code));
    }
    if let Some(table) = &args.table {
        fields.insert(
            "table".to_string(),
            serde_json::from_str(table).context("invalid --table JSON")?,
        );
    }
    Ok(serde_json::Value::Object(fields))
}

/// `mn remedy-table`: resolve one error code against a remedy table.
/// An unknown code is refused by name; there is no generic fallback row.
fn run_remedy_table(args: &crate::cli::RemedyTableArgs) -> Result<Outcome, ErrorOutcome> {
    let value = remedy_table_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let own = remedy_table_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let result = crate::remedy_table::run(&own)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&result.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("remedy-table", text, data))
}

fn sandbox_corpus_args_value(args: &crate::cli::SandboxCorpusArgs) -> Result<serde_json::Value> {
    if let Some(spawns) = &args.spawns {
        return serde_json::from_str(spawns).context("invalid --spawns JSON");
    }
    match &args.input {
        Some(input) => serde_json::from_str(input).context("invalid sandbox-corpus arguments"),
        None => anyhow::bail!("sandbox-corpus needs a positional JSON argument or --spawns JSON"),
    }
}

/// `mn sandbox-corpus`: audit recorded spawns for confinement. Unconfined
/// spawns and secret-shaped environment values are named by index, path
/// and key only; environment values are never echoed.
fn run_sandbox_corpus(args: &crate::cli::SandboxCorpusArgs) -> Result<Outcome, ErrorOutcome> {
    let value = sandbox_corpus_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::sandbox_corpus::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("sandbox-corpus", text, data))
}

/// Convert a `serde_json` value into the startup-trace core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn startup_trace_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::startup_trace::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::startup_trace::Value::Null,
        serde_json::Value::Bool(flag) => crate::startup_trace::Value::Bool(*flag),
        serde_json::Value::Number(number) => {
            crate::startup_trace::Value::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("startup-trace numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => crate::startup_trace::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::startup_trace::Value::Arr(
            items
                .iter()
                .map(startup_trace_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::startup_trace::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), startup_trace_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .collect(),
        ),
    })
}

fn startup_trace_args_value(args: &crate::cli::StartupTraceArgs) -> Result<serde_json::Value> {
    let mut fields = serde_json::Map::new();
    if let Some(input) = &args.input {
        let parsed: serde_json::Value =
            serde_json::from_str(input).context("invalid startup-trace arguments")?;
        match parsed {
            serde_json::Value::Object(object) => fields.extend(object),
            other => anyhow::bail!(
                "startup-trace arguments must be a JSON object with `segments` and `budgets`, got {other}"
            ),
        }
    }
    if let Some(segments) = &args.segments {
        fields.insert(
            "segments".to_string(),
            serde_json::from_str(segments).context("invalid --segments JSON")?,
        );
    }
    if let Some(budgets) = &args.budgets {
        fields.insert(
            "budgets".to_string(),
            serde_json::from_str(budgets).context("invalid --budgets JSON")?,
        );
    }
    Ok(serde_json::Value::Object(fields))
}

/// `mn startup-trace`: check measured segments against named budgets.
/// Over-budget and unbudgeted segments are named; empty evidence is
/// reported unverified, never as a pass.
fn run_startup_trace(args: &crate::cli::StartupTraceArgs) -> Result<Outcome, ErrorOutcome> {
    let value = startup_trace_args_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let own = startup_trace_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let result = crate::startup_trace::run(&own)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&result.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("startup-trace", text, data))
}

/// `mn context-loader '<json>'`: order `files` root first by path depth,
/// stable within a depth, with provenance named per piece. An empty file
/// list is an honest empty load, never a placeholder piece.
fn run_context_loader(args: &crate::cli::ContextLoaderArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid context-loader arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::context_loader::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("context-loader", text, data))
}

/// Convert a `serde_json` value into the settled-evidence core's own
/// `Value`. Numbers must be unsigned integers; anything else is refused
/// at the edge.
fn settled_evidence_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::settled_evidence::Value> {
    use crate::settled_evidence::Value as SettledValue;
    Ok(match value {
        serde_json::Value::Null => SettledValue::Null,
        serde_json::Value::Bool(flag) => SettledValue::Bool(*flag),
        serde_json::Value::Number(number) => {
            SettledValue::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("settled-evidence numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => SettledValue::Str(text.clone()),
        serde_json::Value::Array(items) => SettledValue::Arr(
            items
                .iter()
                .map(settled_evidence_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => SettledValue::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), settled_evidence_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// `mn settled-evidence '<json>'`: capture settled id classes verbatim
/// and, when `known` is supplied, flag every unresolvable id by class
/// and position. Without `known`, resolvability stays unknown.
fn run_settled_evidence(args: &crate::cli::SettledEvidenceArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid settled-evidence arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local =
        settled_evidence_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::settled_evidence::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("settled-evidence", text, data))
}

/// Convert a `serde_json` value into the graph-query core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn graph_query_value_from_serde(value: &serde_json::Value) -> Result<crate::graph_query::Value> {
    use crate::graph_query::Value as GraphValue;
    Ok(match value {
        serde_json::Value::Null => GraphValue::Null,
        serde_json::Value::Bool(flag) => GraphValue::Bool(*flag),
        serde_json::Value::Number(number) => GraphValue::Num(
            number
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("graph-query numbers must be unsigned integers"))?,
        ),
        serde_json::Value::String(text) => GraphValue::Str(text.clone()),
        serde_json::Value::Array(items) => GraphValue::Arr(
            items
                .iter()
                .map(graph_query_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => GraphValue::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), graph_query_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// `mn graph-query '<json>'`: answer rows at or above the precision
/// `floor`, applying the optional `cap` (default 100) and labelling any
/// truncation instead of silently dropping rows.
fn run_graph_query(args: &crate::cli::GraphQueryArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid graph-query arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = graph_query_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::graph_query::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("graph-query", text, data))
}

/// `mn revision-guard '<json>'` — gate one write on the revision token the
/// writer captured: a matching token on a writable document applies, a stale
/// token is refused with both checksums named, and a read-only document
/// refuses before the token is compared.
fn run_revision_guard(args: &crate::cli::RevisionGuardArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid revision-guard arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::revision_guard::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("revision-guard", text, data))
}

/// `mn session-lease '<json>'` — decide one fenced session-lease claim:
/// a newer generation fences the holder out, an equal generation held by
/// another session needs a fork, and a redelivered idempotency key is
/// already-applied. The receipt names the lease left in effect.
fn run_session_lease(args: &crate::cli::SessionLeaseArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid session-lease arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::session_lease::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("session-lease", text, data))
}

/// `mn migration-provenance '<json>'` — carry records forward only when both
/// id and origin are present, copied verbatim; a record missing either is
/// named in `dropped`, never reminted or restamped.
fn run_migration_provenance(
    args: &crate::cli::MigrationProvenanceArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid migration-provenance arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data =
        crate::migration_provenance::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("migration-provenance", text, data))
}

/// `mn provider-plans '<json>'`: select the plans for exactly one provider
/// from caller-supplied plans. An unknown provider yields an empty plan
/// list and a `null` usage endpoint; another provider's plans are never
/// substituted.
fn run_provider_plans(args: &crate::cli::ProviderPlansArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid provider-plans arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::provider_plans::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("provider-plans", text, data))
}

/// `mn model-stamp '<json>'`: gate the stamp now in effect against the
/// stamp taken at routing time. An exact match passes; any drift refuses
/// with every drifted field named and a restamp required.
fn run_model_stamp(args: &crate::cli::ModelStampArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid model-stamp arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::model_stamp::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("model-stamp", text, data))
}

/// Convert a `serde_json` value into the decision-point core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn decision_point_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::decision_point::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::decision_point::Value::Null,
        serde_json::Value::Bool(flag) => crate::decision_point::Value::Bool(*flag),
        serde_json::Value::Number(number) => {
            crate::decision_point::Value::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("decision-point numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => crate::decision_point::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::decision_point::Value::Arr(
            items
                .iter()
                .map(decision_point_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::decision_point::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), decision_point_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// `mn decision-point '<json>'`: decide one tool call from its consent
/// tier and autonomy word via `decision_point::decide`. An unknown tier or
/// autonomy word fails closed to `deny` on the receipt.
fn run_decision_point(args: &crate::cli::DecisionPointArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid decision-point arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    if !value.is_object() {
        return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
            "decision-point arguments must be a JSON object"
        )));
    }
    let core_value =
        decision_point_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::decision_point::run(&core_value)
        .map_err(|error| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{error}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("decision-point", text, data))
}

/// `mn worktree-spawn '<json>'`: claim one fleet worker only when its
/// worktree was really created, from `worker`, `path` and `create_ok`.
/// A failure is an honest refusal: no claim id is granted.
fn run_worktree_spawn(args: &crate::cli::WorktreeSpawnArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid worktree-spawn arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::worktree_spawn::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("worktree-spawn", text, data))
}

/// `mn permission-class '<json>'`: classify one tool, or audit screen
/// rows, against the one classification table. Unknown tools fail
/// closed to `write`; a screen label that disagrees is flagged by name.
fn run_permission_class(args: &crate::cli::PermissionClassArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid permission-class arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::permission_class::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("permission-class", text, data))
}

/// Convert a `serde_json` value into the hook-matcher core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn hook_matcher_value_from_serde(value: &serde_json::Value) -> Result<crate::hook_matcher::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::hook_matcher::Value::Null,
        serde_json::Value::Bool(flag) => crate::hook_matcher::Value::Bool(*flag),
        serde_json::Value::Number(number) => crate::hook_matcher::Value::Num(
            number
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("hook-matcher numbers must be unsigned integers"))?,
        ),
        serde_json::Value::String(text) => crate::hook_matcher::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::hook_matcher::Value::Arr(
            items
                .iter()
                .map(hook_matcher_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::hook_matcher::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), hook_matcher_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// `mn hook-matcher '<json>'`: decide one event against the supplied
/// hooks, from `event`, `payload` and `hooks`. A malformed verdict
/// denies fail-closed; no matching hook allows by name.
fn run_hook_matcher(args: &crate::cli::HookMatcherArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid hook-matcher arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let own = hook_matcher_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::hook_matcher::run(&own)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("hook-matcher", text, data))
}

/// `mn mission-board '<json>'`: partition work items into running, queued
/// and needs-you lanes. An item needing a human is always in `needs_you`;
/// the lane counts reconcile to the total.
fn run_mission_board(args: &crate::cli::MissionBoardArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid mission-board arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::mission_board::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("mission-board", text, data))
}

/// `mn pinned-packs '<json>'`: publish a pinned pack receipt. Every trimmed
/// entry is named with reason `trimmed`; a blank pin refuses publication.
fn run_pinned_packs(args: &crate::cli::PinnedPacksArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid pinned-packs arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::pinned_packs::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("pinned-packs", text, data))
}

/// `mn performance-leagues '<json>'`: admit one league bundle. At least
/// three entrants and a present report hash is live; anything else is
/// killed with its reason named in the receipt.
fn run_performance_leagues(
    args: &crate::cli::PerformanceLeaguesArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid performance-leagues arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let own = performance_leagues_args_value(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::performance_leagues::run(&own)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("performance-leagues", text, data))
}

/// Convert one parsed JSON object to the league core's own value shape.
/// `entrants` is an unsigned integer and `report_hash` a string; an
/// `entries` array counts as the entrant count when `entrants` is absent.
/// A field of the wrong type is refused, never coerced.
fn performance_leagues_args_value(
    value: &serde_json::Value,
) -> Result<crate::performance_leagues::Value> {
    let fields = value.as_object().ok_or_else(|| {
        anyhow::anyhow!(
            "performance-leagues arguments must be a JSON object with `entrants` and `report_hash`"
        )
    })?;
    let entrants = match fields.get("entrants") {
        None | Some(serde_json::Value::Null) => match fields.get("entries") {
            None | Some(serde_json::Value::Null) => 0,
            Some(serde_json::Value::Array(entries)) => entries.len() as u64,
            Some(_) => anyhow::bail!("`entries` must be an array"),
        },
        Some(serde_json::Value::Number(number)) => number
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("`entrants` must be an unsigned integer"))?,
        Some(_) => anyhow::bail!("`entrants` must be an unsigned integer"),
    };
    let report_hash = match fields.get("report_hash") {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(_) => anyhow::bail!("`report_hash` must be a string"),
    };
    Ok(crate::performance_leagues::Value::Obj(
        std::collections::BTreeMap::from([
            (
                "entrants".to_string(),
                crate::performance_leagues::Value::Num(entrants),
            ),
            (
                "report_hash".to_string(),
                crate::performance_leagues::Value::Str(report_hash),
            ),
        ]),
    ))
}

/// `mn gtm-programmes '<json>'` — report which programmes are backed by a
/// shipped proof artefact and which are gaps or overdue at `now_ms`.
/// Explicit `--programmes` / `--now-ms` win over the positional object.
fn run_gtm_programmes(args: &crate::cli::GtmProgrammesArgs) -> Result<Outcome, ErrorOutcome> {
    let value = gtm_programmes_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::gtm_programmes::run_json(&value.to_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("gtm-programmes", text, data))
}

fn gtm_programmes_value(args: &crate::cli::GtmProgrammesArgs) -> Result<serde_json::Value> {
    let mut fields = serde_json::Map::new();
    if let Some(input) = &args.input {
        let parsed: serde_json::Value =
            serde_json::from_str(input).context("invalid gtm-programmes arguments")?;
        match parsed {
            serde_json::Value::Object(object) => fields.extend(object),
            array @ serde_json::Value::Array(_) => {
                fields.insert("programmes".to_string(), array);
            }
            other => anyhow::bail!(
                "gtm-programmes needs a JSON object with `programmes` and optional \
                 `now_ms`, or a bare programmes array, got {other}"
            ),
        }
    }
    if let Some(programmes) = &args.programmes {
        fields.insert(
            "programmes".to_string(),
            serde_json::from_str(programmes).context("invalid --programmes JSON")?,
        );
    }
    if let Some(now_ms) = args.now_ms {
        fields.insert("now_ms".to_string(), json!(now_ms));
    }
    Ok(serde_json::Value::Object(fields))
}

/// `mn oss-boundary '<json>'` — scan supplied lines for forbidden boundary
/// tokens and report only counts and line numbers, never line text.
/// Explicit `--lines` / `--forbidden` win over the positional object.
fn run_oss_boundary(args: &crate::cli::OssBoundaryArgs) -> Result<Outcome, ErrorOutcome> {
    let value = oss_boundary_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::oss_boundary::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("oss-boundary", text, data))
}

fn oss_boundary_value(args: &crate::cli::OssBoundaryArgs) -> Result<serde_json::Value> {
    let mut fields = serde_json::Map::new();
    if let Some(input) = &args.input {
        let parsed: serde_json::Value =
            serde_json::from_str(input).context("invalid oss-boundary arguments")?;
        match parsed {
            serde_json::Value::Object(object) => fields.extend(object),
            other => anyhow::bail!(
                "oss-boundary needs a JSON object with `lines` and `forbidden` arrays, got {other}"
            ),
        }
    }
    if let Some(lines) = &args.lines {
        fields.insert(
            "lines".to_string(),
            serde_json::from_str(lines).context("invalid --lines JSON")?,
        );
    }
    if let Some(forbidden) = &args.forbidden {
        fields.insert(
            "forbidden".to_string(),
            serde_json::from_str(forbidden).context("invalid --forbidden JSON")?,
        );
    }
    Ok(serde_json::Value::Object(fields))
}

/// `mn procurement-kit '<json>'` — score questionnaire answers: only an
/// answer naming dated evidence resolves. Explicit `--answers` wins over
/// the positional object.
fn run_procurement_kit(args: &crate::cli::ProcurementKitArgs) -> Result<Outcome, ErrorOutcome> {
    let value = procurement_kit_value(args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::procurement_kit::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("procurement-kit", text, data))
}

fn procurement_kit_value(args: &crate::cli::ProcurementKitArgs) -> Result<serde_json::Value> {
    if let Some(answers) = &args.answers {
        let parsed: serde_json::Value =
            serde_json::from_str(answers).context("invalid --answers JSON")?;
        return Ok(match parsed {
            array @ serde_json::Value::Array(_) => json!({ "answers": array }),
            object @ serde_json::Value::Object(_) => object,
            other => anyhow::bail!(
                "--answers must be a JSON array of answer rows or an object with an \
                 `answers` array, got {other}"
            ),
        });
    }
    let input = args.input.as_deref().ok_or_else(|| {
        anyhow::anyhow!("procurement-kit needs a JSON object with an `answers` array")
    })?;
    let parsed: serde_json::Value =
        serde_json::from_str(input).context("invalid procurement-kit arguments")?;
    Ok(match parsed {
        array @ serde_json::Value::Array(_) => json!({ "answers": array }),
        other => other,
    })
}

/// `mn embed-generator '<json>'`: serialise one embed spec (`transport`,
/// `version`, optional `pinned`) into its config, cache always off. An
/// unpinned `stdio` spec is refused, naming the transport.
fn run_embed_generator(args: &crate::cli::EmbedGeneratorArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid embed-generator arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::embed_generator::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("embed-generator", text, data))
}

/// `mn docker-import-plan '<json>'`: plan the import of one tools manifest
/// (`image`, `digest`, `tools`). An unpinned digest is refused in the
/// receipt (`plan_ok: false`), never planned.
fn run_docker_import_plan(
    args: &crate::cli::DockerImportPlanArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid docker-import-plan arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::docker_import_plan::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("docker-import-plan", text, data))
}

/// `mn streaming-retry '<json>'`: classify one reported attempt
/// (`attempt`, `retries_used`) and report whether it may be retried.
/// A retry is only ever advised before the first delta and inside the
/// retry budget; the receipt always carries `duplicate_stream: false`.
fn run_streaming_retry(args: &crate::cli::StreamingRetryArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid streaming-retry arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = streaming_retry_value_from_json(&value)?;
    let receipt = crate::streaming_retry::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("streaming-retry", text, data))
}

/// Convert a parsed JSON value into the streaming-retry core's own
/// dependency-free `Value`. Numbers must be unsigned integers, matching
/// the core's input contract.
fn streaming_retry_value_from_json(
    value: &serde_json::Value,
) -> Result<crate::streaming_retry::Value, ErrorOutcome> {
    use crate::streaming_retry::Value as RetryValue;
    Ok(match value {
        serde_json::Value::Null => RetryValue::Null,
        serde_json::Value::Bool(flag) => RetryValue::Bool(*flag),
        serde_json::Value::Number(number) => RetryValue::Num(number.as_u64().ok_or_else(|| {
            ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                "streaming-retry numbers must be unsigned integers, got {number}"
            ))
        })?),
        serde_json::Value::String(text) => RetryValue::Str(text.clone()),
        serde_json::Value::Array(items) => RetryValue::Arr(
            items
                .iter()
                .map(streaming_retry_value_from_json)
                .collect::<std::result::Result<Vec<_>, ErrorOutcome>>()?,
        ),
        serde_json::Value::Object(fields) => RetryValue::Obj(
            fields
                .iter()
                .map(|(key, field)| Ok((key.clone(), streaming_retry_value_from_json(field)?)))
                .collect::<std::result::Result<Vec<_>, ErrorOutcome>>()?,
        ),
    })
}

/// `mn remembered-grants '<json>'`: decide whether a remembered grant
/// lets a caller skip a prompt for one call (`grants`, `pattern`,
/// `tier`, `now`). Any deny signal among the exact-match grants wins.
fn run_remembered_grants(args: &crate::cli::RememberedGrantsArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid remembered-grants arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::remembered_grants::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("remembered-grants", text, data))
}

/// `mn proposals-wall '<json>'`: pass one memory write (`path`, `facts`)
/// through the wall. A proposed write is admitted and deduped
/// expiry-first; a direct write is refused in the receipt.
fn run_proposals_wall(args: &crate::cli::ProposalsWallArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid proposals-wall arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::proposals_wall::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("proposals-wall", text, data))
}

/// `mn frame-scheduling '<json>'`: apply `marks` in order to a fresh
/// scheduler (duplicates coalesce), then draw one frame. An empty frame
/// is reported empty, never as work done.
fn run_frame_scheduling(args: &crate::cli::FrameSchedulingArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid frame-scheduling arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = frame_scheduling_value_from_json(&value)?;
    let receipt = crate::frame_scheduling::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("frame-scheduling", text, data))
}

/// Convert a parsed JSON value into the frame-scheduling core's own
/// dependency-free `Value`. Numbers must be unsigned integers: marks are
/// region name strings, so any other number is an error here rather than
/// a silently stringified region.
fn frame_scheduling_value_from_json(
    value: &serde_json::Value,
) -> Result<crate::frame_scheduling::Value, ErrorOutcome> {
    use crate::frame_scheduling::Value as FrameValue;
    Ok(match value {
        serde_json::Value::Null => FrameValue::Null,
        serde_json::Value::Bool(flag) => FrameValue::Bool(*flag),
        serde_json::Value::Number(number) => FrameValue::Num(number.as_u64().ok_or_else(|| {
            ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                "frame-scheduling numbers must be unsigned integers, got {number}"
            ))
        })?),
        serde_json::Value::String(text) => FrameValue::Str(text.clone()),
        serde_json::Value::Array(items) => FrameValue::Arr(
            items
                .iter()
                .map(frame_scheduling_value_from_json)
                .collect::<std::result::Result<Vec<_>, ErrorOutcome>>()?,
        ),
        serde_json::Value::Object(fields) => FrameValue::Obj(
            fields
                .iter()
                .map(|(key, field)| Ok((key.clone(), frame_scheduling_value_from_json(field)?)))
                .collect::<std::result::Result<Vec<_>, ErrorOutcome>>()?,
        ),
    })
}

/// `mn plain-mode '<json>'`: render `lines` under the requested mode, then
/// re-sweep the rendered lines. In plain mode the remainder is counted
/// fresh and is zero.
fn run_plain_mode(args: &crate::cli::PlainModeArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid plain-mode arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::plain_mode::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("plain-mode", text, data))
}

/// `mn focus-contract '<json>'` — HA-07: judge `width` and `footers`.
/// Below 88 columns no rail pane may hold focus; a footer that claims a
/// key it cannot deliver is flagged by name.
fn run_focus_contract(args: &crate::cli::FocusContractArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid focus-contract arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = focus_contract_value_from_serde(&value)?;
    let receipt = crate::focus_contract::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("focus-contract", text, data))
}

/// Convert a `serde_json` value into the focus-contract core's own
/// dependency-free `Value`. Numbers must be unsigned integers.
fn focus_contract_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::focus_contract::Value, ErrorOutcome> {
    use crate::focus_contract::Value as FocusValue;
    Ok(match value {
        serde_json::Value::Null => FocusValue::Null,
        serde_json::Value::Bool(flag) => FocusValue::Bool(*flag),
        serde_json::Value::Number(number) => FocusValue::Num(number.as_u64().ok_or_else(|| {
            ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                "focus-contract numbers must be unsigned integers, got {number}"
            ))
        })?),
        serde_json::Value::String(text) => FocusValue::Str(text.clone()),
        serde_json::Value::Array(items) => FocusValue::Arr(
            items
                .iter()
                .map(focus_contract_value_from_serde)
                .collect::<std::result::Result<Vec<_>, ErrorOutcome>>()?,
        ),
        serde_json::Value::Object(fields) => FocusValue::Obj(
            fields
                .iter()
                .map(|(key, field)| Ok((key.clone(), focus_contract_value_from_serde(field)?)))
                .collect::<std::result::Result<Vec<_>, ErrorOutcome>>()?,
        ),
    })
}

/// `mn pty-budget '<json>'` — HA-56: await typed waits against one
/// cumulative budget token. Silence and empty needles never pass.
fn run_pty_budget(args: &crate::cli::PtyBudgetArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid pty-budget arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = pty_budget_value_from_serde(&value)?;
    let receipt = crate::pty_budget::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("pty-budget", text, data))
}

/// Convert a `serde_json` value into the pty-budget core's own
/// dependency-free `Value`. Numbers must be unsigned integers.
fn pty_budget_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::pty_budget::Value, ErrorOutcome> {
    use crate::pty_budget::Value as PtyValue;
    Ok(match value {
        serde_json::Value::Null => PtyValue::Null,
        serde_json::Value::Bool(flag) => PtyValue::Bool(*flag),
        serde_json::Value::Number(number) => PtyValue::Num(number.as_u64().ok_or_else(|| {
            ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                "pty-budget numbers must be unsigned integers, got {number}"
            ))
        })?),
        serde_json::Value::String(text) => PtyValue::Str(text.clone()),
        serde_json::Value::Array(items) => PtyValue::Arr(
            items
                .iter()
                .map(pty_budget_value_from_serde)
                .collect::<std::result::Result<Vec<_>, ErrorOutcome>>()?,
        ),
        serde_json::Value::Object(fields) => PtyValue::Obj(
            fields
                .iter()
                .map(|(key, field)| Ok((key.clone(), pty_budget_value_from_serde(field)?)))
                .collect::<std::result::Result<std::collections::BTreeMap<_, _>, ErrorOutcome>>()?,
        ),
    })
}

/// `mn logs-pipeline '<json>'` — HA-57: scrub log `lines` through the
/// redacting pipeline. Shaped secrets are replaced, absolute paths are
/// relativized, and clean lines pass byte for byte.
fn run_logs_pipeline(args: &crate::cli::LogsPipelineArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid logs-pipeline arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::logs_pipeline::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("logs-pipeline", text, data))
}

/// `mn tool-discovery '<json>'`: partition candidate tools by query match —
/// matches load their schema, non-matches stay deferred, and the saving is
/// the deferred schema bytes computed from the inputs.
fn run_tool_discovery(args: &crate::cli::ToolDiscoveryArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid tool-discovery arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::tool_discovery::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("tool-discovery", text, data))
}

/// Convert a `serde_json` value into the governance core's own `Value`.
/// The core stays dependency-free, so the wire conversion lives here at
/// the dispatch edge.
fn governance_addon_value_from_serde(value: &serde_json::Value) -> crate::governance_addon::Value {
    use crate::governance_addon::Value as GovernanceValue;
    match value {
        serde_json::Value::Null => GovernanceValue::Null,
        serde_json::Value::Bool(flag) => GovernanceValue::Bool(*flag),
        serde_json::Value::Number(number) => match number.as_u64() {
            Some(count) => GovernanceValue::Num(count),
            None => match number.as_f64() {
                Some(rate) => GovernanceValue::Float(rate),
                None => GovernanceValue::Null,
            },
        },
        serde_json::Value::String(text) => GovernanceValue::Str(text.clone()),
        serde_json::Value::Array(items) => GovernanceValue::Arr(
            items
                .iter()
                .map(governance_addon_value_from_serde)
                .collect(),
        ),
        serde_json::Value::Object(fields) => GovernanceValue::Obj(
            fields
                .iter()
                .map(|(name, item)| (name.clone(), governance_addon_value_from_serde(item)))
                .collect(),
        ),
    }
}

/// `mn governance-addon '<json>'`: measure the attach rate over exactly the
/// pilot teams supplied. With no teams the denominator is zero and the
/// rate is null; no rate is ever borrowed or assumed.
fn run_governance_addon(args: &crate::cli::GovernanceAddonArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid governance-addon arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = governance_addon_value_from_serde(&value);
    let receipt = crate::governance_addon::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("governance-addon", text, data))
}

/// `mn sponsored-packs '<json>'`: gate the sponsored lane on the cohorts
/// supplied. Live only with at least one prepaid and settled cohort.
fn run_sponsored_packs(args: &crate::cli::SponsoredPacksArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid sponsored-packs arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::sponsored_packs::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("sponsored-packs", text, data))
}

/// `mn sampling-gate '<json>'`: admit or refuse one sampling, roots or
/// elicitation request. A gated request is admitted only when granted and
/// eliciting; a refusal is a named receipt, never a silent success.
fn run_sampling_gate(args: &crate::cli::SamplingGateArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid sampling-gate arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::sampling_gate::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("sampling-gate", text, data))
}

/// `mn routing-headers '<json>'`: decode the `Mcp-Method`/`Mcp-Name`
/// routing headers and check the method against the expected one. A
/// missing or mismatched header is refused by name.
fn run_routing_headers(args: &crate::cli::RoutingHeadersArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid routing-headers arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = routing_headers_value_from_json(&value)?;
    let receipt = crate::routing_headers::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("routing-headers", text, data))
}

/// Convert a parsed JSON value into the routing-headers dependency-free
/// value shape. Numbers must be unsigned integers: this core decodes
/// header strings, so any other number is an error here rather than a
/// silent truncation downstream.
fn routing_headers_value_from_json(
    value: &serde_json::Value,
) -> Result<crate::routing_headers::Value, ErrorOutcome> {
    use crate::routing_headers::Value as RoutingValue;
    Ok(match value {
        serde_json::Value::Null => RoutingValue::Null,
        serde_json::Value::Bool(flag) => RoutingValue::Bool(*flag),
        serde_json::Value::Number(number) => {
            RoutingValue::Num(number.as_u64().ok_or_else(|| {
                ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                    "routing-headers numbers must be unsigned integers, got {number}"
                ))
            })?)
        }
        serde_json::Value::String(text) => RoutingValue::Str(text.clone()),
        serde_json::Value::Array(items) => RoutingValue::Arr(
            items
                .iter()
                .map(routing_headers_value_from_json)
                .collect::<std::result::Result<Vec<_>, ErrorOutcome>>()?,
        ),
        serde_json::Value::Object(fields) => RoutingValue::Obj(
            fields
                .iter()
                .map(|(key, field)| Ok((key.clone(), routing_headers_value_from_json(field)?)))
                .collect::<std::result::Result<Vec<_>, ErrorOutcome>>()?,
        ),
    })
}

/// `mn origin-validation '<json>'`: judge one `Origin` value against its
/// exact allowlist. A missing or foreign origin is refused by name in the
/// receipt (`ok: false`); the match is byte-for-byte, never a suffix or
/// wildcard.
fn run_origin_validation(args: &crate::cli::OriginValidationArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid origin-validation arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = origin_validation_value_from_json(&value)?;
    let receipt = crate::origin_validation::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("origin-validation", text, data))
}

/// Convert a parsed JSON value into the origin-validation
/// dependency-free value shape. That shape has no number: `origin` and
/// every `allowed` entry are strings, so a JSON number is an error here
/// rather than a silently stringified origin.
fn origin_validation_value_from_json(
    value: &serde_json::Value,
) -> Result<crate::origin_validation::Value, ErrorOutcome> {
    use crate::origin_validation::Value as OriginValue;
    Ok(match value {
        serde_json::Value::Null => OriginValue::Null,
        serde_json::Value::Bool(flag) => OriginValue::Bool(*flag),
        serde_json::Value::Number(number) => {
            return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                "origin-validation numbers have no value shape here, got {number}: \
                 pass origin and allowed entries as strings"
            )));
        }
        serde_json::Value::String(text) => OriginValue::Str(text.clone()),
        serde_json::Value::Array(items) => OriginValue::Arr(
            items
                .iter()
                .map(origin_validation_value_from_json)
                .collect::<std::result::Result<Vec<_>, ErrorOutcome>>()?,
        ),
        serde_json::Value::Object(fields) => OriginValue::Obj(
            fields
                .iter()
                .map(|(key, field)| Ok((key.clone(), origin_validation_value_from_json(field)?)))
                .collect::<std::result::Result<Vec<_>, ErrorOutcome>>()?,
        ),
    })
}

/// `mn telemetry-privacy '<json>'` — HA-42: decide whether collection may
/// proceed (explicit consent, kill-switch outranks it), redact one path, or
/// list the declared egress endpoints exactly as given.
fn run_telemetry_privacy(args: &crate::cli::TelemetryPrivacyArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid telemetry-privacy arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::telemetry_privacy::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("telemetry-privacy", text, data))
}

/// `mn text-geometry '<json>'` — HA-59: measure `text` in display cells and
/// ellipsize it to `max_width` without ever splitting a wide character.
fn run_text_geometry(args: &crate::cli::TextGeometryArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid text-geometry arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local =
        text_geometry_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::text_geometry::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("text-geometry", text, data))
}

/// Convert a `serde_json` value into the text-geometry core's own `Value`.
/// Numbers must be unsigned integers; anything else is refused at the edge.
fn text_geometry_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::text_geometry::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::text_geometry::Value::Null,
        serde_json::Value::Bool(flag) => crate::text_geometry::Value::Bool(*flag),
        serde_json::Value::Number(number) => {
            crate::text_geometry::Value::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("text-geometry numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => crate::text_geometry::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::text_geometry::Value::Arr(
            items
                .iter()
                .map(text_geometry_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::text_geometry::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), text_geometry_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// `mn theme-resolver '<json>'` — HA-11: resolve the effective theme from
/// the environment, config and `no_color` inputs in one place.
fn run_theme_resolver(args: &crate::cli::ThemeResolverArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid theme-resolver arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::theme_resolver::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("theme-resolver", text, data))
}

/// `mn http-fallback '<json>'`: type one entry from its transport and
/// resolve its scope. A refused transport or scope is stated in the
/// receipt (`refused: true`), naming the refused value.
fn run_http_fallback(args: &crate::cli::HttpFallbackArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid http-fallback arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let own = http_fallback_value_from_serde(&value);
    let receipt = crate::http_fallback::run(&own)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!(e)))?;
    let data = http_fallback_value_to_serde(&receipt);
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("http-fallback", text, data))
}

/// Convert a `serde_json` value into the http-fallback core's own `Value`.
///
/// The core stays dependency-free, so the wire conversion lives here at the
/// dispatch edge. Shapes the core cannot carry (arrays and numbers) become
/// null, so `run` still refuses a missing or wrongly typed field by name.
fn http_fallback_value_from_serde(value: &serde_json::Value) -> crate::http_fallback::Value {
    match value {
        serde_json::Value::Null => crate::http_fallback::Value::Null,
        serde_json::Value::Bool(flag) => crate::http_fallback::Value::Bool(*flag),
        serde_json::Value::String(text) => crate::http_fallback::Value::Str(text.clone()),
        serde_json::Value::Array(_) | serde_json::Value::Number(_) => {
            crate::http_fallback::Value::Null
        }
        serde_json::Value::Object(fields) => crate::http_fallback::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| (name.clone(), http_fallback_value_from_serde(item)))
                .collect(),
        ),
    }
}

/// Convert an http-fallback receipt back into a `serde_json` value.
fn http_fallback_value_to_serde(value: &crate::http_fallback::Value) -> serde_json::Value {
    match value {
        crate::http_fallback::Value::Null => serde_json::Value::Null,
        crate::http_fallback::Value::Bool(flag) => serde_json::Value::Bool(*flag),
        crate::http_fallback::Value::Str(text) => serde_json::Value::String(text.clone()),
        crate::http_fallback::Value::Obj(fields) => serde_json::Value::Object(
            fields
                .iter()
                .map(|(name, item)| (name.clone(), http_fallback_value_to_serde(item)))
                .collect(),
        ),
    }
}

/// `mn stdio-only '<json>'`: admit only the stdio transport. A refused
/// transport is stated in the receipt, and trust is never granted: a
/// caller-supplied trust flag cannot leak into the output.
fn run_stdio_only(args: &crate::cli::StdioOnlyArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid stdio-only arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let own = stdio_only_value_from_serde(&value);
    let receipt =
        crate::stdio_only::run(&own).map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!(e)))?;
    let data = stdio_only_value_to_serde(&receipt);
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("stdio-only", text, data))
}

/// Convert a `serde_json` value into the stdio-only core's own `Value`.
///
/// The core stays dependency-free, so the wire conversion lives here at the
/// dispatch edge. Shapes the core cannot carry become `false`, so `run`
/// still refuses a non-object argument or a non-string transport by name.
fn stdio_only_value_from_serde(value: &serde_json::Value) -> crate::stdio_only::Value {
    match value {
        serde_json::Value::Bool(flag) => crate::stdio_only::Value::Bool(*flag),
        serde_json::Value::String(text) => crate::stdio_only::Value::Str(text.clone()),
        serde_json::Value::Object(fields) => crate::stdio_only::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| (name.clone(), stdio_only_value_from_serde(item)))
                .collect(),
        ),
        serde_json::Value::Null | serde_json::Value::Array(_) | serde_json::Value::Number(_) => {
            crate::stdio_only::Value::Bool(false)
        }
    }
}

/// Convert a stdio-only receipt back into a `serde_json` value.
fn stdio_only_value_to_serde(value: &crate::stdio_only::Value) -> serde_json::Value {
    match value {
        crate::stdio_only::Value::Bool(flag) => serde_json::Value::Bool(*flag),
        crate::stdio_only::Value::Str(text) => serde_json::Value::String(text.clone()),
        crate::stdio_only::Value::Obj(fields) => serde_json::Value::Object(
            fields
                .iter()
                .map(|(name, item)| (name.clone(), stdio_only_value_to_serde(item)))
                .collect(),
        ),
    }
}

/// `mn project-template '<json>'`: build one scope template from scope,
/// server and argv, or report whether a project entry shadows a global one.
fn run_project_template(args: &crate::cli::ProjectTemplateArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid project-template arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::project_template::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("project-template", text, data))
}

/// `mn zk-lane-matrix '<json>'`: evaluate the per-lane claim matrix. A
/// claimed-private plaintext lane fails the claim in the receipt, naming
/// every violating lane; unreadable arguments are an error.
fn run_zk_lane_matrix(args: &crate::cli::ZkLaneMatrixArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid zk-lane-matrix arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let own = zk_lane_matrix_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::zk_lane_matrix::run(&own)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!(e)))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("zk-lane-matrix", text, data))
}

/// Convert a `serde_json` value into the zk-lane-matrix core's own `Value`.
///
/// The core stays dependency-free, so the wire conversion lives here at the
/// dispatch edge. Numbers must be unsigned integers: anything else is not
/// a lane matrix this core made, and is refused at the edge.
fn zk_lane_matrix_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::zk_lane_matrix::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::zk_lane_matrix::Value::Null,
        serde_json::Value::Bool(flag) => crate::zk_lane_matrix::Value::Bool(*flag),
        serde_json::Value::Number(number) => {
            crate::zk_lane_matrix::Value::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("zk-lane-matrix numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => crate::zk_lane_matrix::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::zk_lane_matrix::Value::Arr(
            items
                .iter()
                .map(zk_lane_matrix_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::zk_lane_matrix::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), zk_lane_matrix_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

fn writer_input_object(
    raw: Option<&String>,
    verb: &str,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let Some(raw) = raw else {
        return Ok(serde_json::Map::new());
    };
    let parsed: serde_json::Value =
        serde_json::from_str(raw).with_context(|| format!("invalid {verb} arguments"))?;
    match parsed {
        serde_json::Value::Object(map) => Ok(map),
        _ => Err(anyhow::anyhow!("{verb} input must be a JSON object")),
    }
}

fn writer_insert_json(
    map: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    raw: &Option<String>,
    verb: &str,
) -> Result<()> {
    if let Some(raw) = raw {
        let parsed: serde_json::Value = serde_json::from_str(raw)
            .with_context(|| format!("invalid --{} JSON for {verb}", key.replace('_', "-")))?;
        map.insert(key.to_string(), parsed);
    }
    Ok(())
}

fn writer_alias(map: &mut serde_json::Map<String, serde_json::Value>, from: &str, to: &str) {
    if !map.contains_key(to)
        && let Some(value) = map.get(from).cloned()
    {
        map.insert(to.to_string(), value);
    }
}

fn writer_object_value(
    value: serde_json::Value,
    verb: &str,
    field: &str,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    match value {
        serde_json::Value::Object(map) => Ok(map),
        serde_json::Value::String(raw) => {
            let parsed: serde_json::Value = serde_json::from_str(&raw)
                .with_context(|| format!("invalid {verb} `{field}` JSON"))?;
            match parsed {
                serde_json::Value::Object(map) => Ok(map),
                _ => Err(anyhow::anyhow!("{verb} `{field}` must be a JSON object")),
            }
        }
        _ => Err(anyhow::anyhow!("{verb} `{field}` must be a JSON object")),
    }
}

/// Convert a `serde_json` value into the direct-config core's own value.
/// That core is dependency-free and carries no numbers, so a number in
/// these string/array arguments is a malformed call, named as such.
fn omp_config_value_from_serde(value: &serde_json::Value) -> Result<crate::omp_config::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::omp_config::Value::Null,
        serde_json::Value::Bool(flag) => crate::omp_config::Value::Bool(*flag),
        serde_json::Value::Number(_) => {
            anyhow::bail!("omp-config arguments must not contain numbers")
        }
        serde_json::Value::String(text) => crate::omp_config::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::omp_config::Value::Arr(
            items
                .iter()
                .map(omp_config_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::omp_config::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), omp_config_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Direct-JSON stdio config: positional JSON object with `server`, `argv`
/// and optional `env_refs`; explicit flags win over its fields.
fn run_omp_config(args: &crate::cli::OmpConfigArgs) -> Result<Outcome, ErrorOutcome> {
    let mut map = writer_input_object(args.input.as_ref(), "omp-config")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    writer_alias(&mut map, "envRefs", "env_refs");
    if let Some(server) = &args.server {
        map.insert("server".to_string(), json!(server));
    }
    writer_insert_json(&mut map, "argv", &args.argv, "omp-config")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    writer_insert_json(&mut map, "env_refs", &args.env_refs, "omp-config")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let value = serde_json::Value::Object(map);
    let local = omp_config_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::omp_config::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("omp-config", text, data))
}

/// Direct-file merge: positional JSON object with `existing` settings
/// text, `server` and `argv`; an object `existing` is taken as that
/// settings value. Explicit flags win over its fields.
fn run_cline_writer(args: &crate::cli::ClineWriterArgs) -> Result<Outcome, ErrorOutcome> {
    let mut map = writer_input_object(args.input.as_ref(), "cline-writer")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    match map.get("existing").cloned() {
        Some(serde_json::Value::Object(_) | serde_json::Value::Array(_)) => {
            let existing = map
                .get("existing")
                .map(serde_json::Value::to_string)
                .unwrap_or_default();
            map.insert("existing".to_string(), json!(existing));
        }
        Some(serde_json::Value::Null) => {
            map.remove("existing");
        }
        Some(serde_json::Value::String(_)) | None => {}
        Some(_) => {
            return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                "cline-writer `existing` must be settings JSON text or a JSON object"
            )));
        }
    }
    if let Some(existing) = &args.existing {
        map.insert("existing".to_string(), json!(existing));
    }
    if let Some(server) = &args.server {
        map.insert("server".to_string(), json!(server));
    }
    writer_insert_json(&mut map, "argv", &args.argv, "cline-writer")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let value = serde_json::Value::Object(map);
    let data = crate::cline_writer::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("cline-writer", text, data))
}

/// Convert a `serde_json` value into the YAML writer core's own value.
/// That core is dependency-free and carries no numbers, so a number in
/// these string/array arguments is a malformed call, named as such.
fn goose_writer_value_from_serde(value: &serde_json::Value) -> Result<crate::goose_writer::Value> {
    Ok(match value {
        serde_json::Value::Null => crate::goose_writer::Value::Null,
        serde_json::Value::Bool(flag) => crate::goose_writer::Value::Bool(*flag),
        serde_json::Value::Number(_) => {
            anyhow::bail!("goose-writer arguments must not contain numbers")
        }
        serde_json::Value::String(text) => crate::goose_writer::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::goose_writer::Value::Arr(
            items
                .iter()
                .map(goose_writer_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => crate::goose_writer::Value::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), goose_writer_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// YAML extensions writer: positional JSON with an `entry` object and
/// optional `existing` text, or flat entry fields. Explicit flags win.
fn run_goose_writer(args: &crate::cli::GooseWriterArgs) -> Result<Outcome, ErrorOutcome> {
    let mut map = writer_input_object(args.input.as_ref(), "goose-writer")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    if let Some(entry) = map.remove("entry") {
        let mut merged = writer_object_value(entry, "goose-writer", "entry")
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
        for (key, value) in map {
            merged.insert(key, value);
        }
        map = merged;
    }
    if let Some(entry) = &args.entry {
        let parsed: serde_json::Value = serde_json::from_str(entry)
            .context("invalid --entry JSON for goose-writer")
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
        let entry_map = writer_object_value(parsed, "goose-writer", "entry")
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
        for (key, value) in entry_map {
            map.insert(key, value);
        }
    }
    writer_alias(&mut map, "envRefs", "env_refs");
    writer_alias(&mut map, "type", "transport");
    if let Some(existing) = &args.existing {
        map.insert("existing".to_string(), json!(existing));
    }
    if let Some(name) = &args.name {
        map.insert("name".to_string(), json!(name));
    }
    if let Some(transport) = &args.transport {
        map.insert("transport".to_string(), json!(transport));
    }
    writer_insert_json(&mut map, "argv", &args.argv, "goose-writer")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    writer_insert_json(&mut map, "env_refs", &args.env_refs, "goose-writer")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let value = serde_json::Value::Object(map);
    let local = goose_writer_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::goose_writer::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("goose-writer", text, data))
}

/// Standalone YAML block: positional server JSON, flat or wrapped, plus
/// optional `cwd` and `env_refs`. Explicit flags win over its fields.
fn run_continue_block(args: &crate::cli::ContinueBlockArgs) -> Result<Outcome, ErrorOutcome> {
    let mut map = writer_input_object(args.input.as_ref(), "continue-block")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    match map.remove("server") {
        Some(serde_json::Value::Object(server_map)) => {
            let mut merged = server_map;
            for (key, value) in map {
                merged.insert(key, value);
            }
            map = merged;
        }
        Some(serde_json::Value::Null) | None => {}
        Some(serde_json::Value::String(name)) => {
            map.insert("name".to_string(), json!(name));
        }
        Some(_) => {
            return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                "continue-block `server` must be a JSON object"
            )));
        }
    }
    if let Some(server) = &args.server {
        match serde_json::from_str::<serde_json::Value>(server) {
            Ok(serde_json::Value::Object(server_map)) => {
                for (key, value) in server_map {
                    map.insert(key, value);
                }
            }
            _ => {
                map.insert("name".to_string(), json!(server));
            }
        }
    }
    writer_alias(&mut map, "envRefs", "env_refs");
    writer_alias(&mut map, "env", "env_refs");
    if let Some(name) = &args.name {
        map.insert("name".to_string(), json!(name));
    }
    if let Some(command) = &args.command {
        map.insert("command".to_string(), json!(command));
    }
    if let Some(cwd) = &args.cwd {
        map.insert("cwd".to_string(), json!(cwd));
    }
    writer_insert_json(&mut map, "env_refs", &args.env_refs, "continue-block")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let value = serde_json::Value::Object(map);
    let data = crate::continue_block::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("continue-block", text, data))
}

/// External-agent handshake (F113): positional JSON with `agent`,
/// `protocol` and `policy_ok`, or the same fields as explicit flags.
/// Explicit flags win over the positional object.
fn run_acp_handshake(args: &crate::cli::AcpHandshakeArgs) -> Result<Outcome, ErrorOutcome> {
    let mut map = writer_input_object(args.input.as_ref(), "acp-handshake")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    if let Some(agent) = &args.agent {
        map.insert("agent".to_string(), json!(agent));
    }
    if let Some(protocol) = &args.protocol {
        map.insert("protocol".to_string(), json!(protocol));
    }
    if args.policy_ok {
        map.insert("policy_ok".to_string(), json!(true));
    }
    if let Some(policy_receipt_id) = &args.policy_receipt_id {
        map.insert("policy_receipt_id".to_string(), json!(policy_receipt_id));
    }
    let value = serde_json::Value::Object(map);
    let data = crate::acp_handshake::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("acp-handshake", text, data))
}

/// LSP tools (HA-52): positional JSON with `method`, an optional `term`,
/// and `rows` and/or `symbols`, or the same fields as explicit flags.
/// Explicit flags win over the positional object.
fn run_lsp_tools(args: &crate::cli::LspToolsArgs) -> Result<Outcome, ErrorOutcome> {
    let mut map = writer_input_object(args.input.as_ref(), "lsp-tools")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    if let Some(method) = &args.method {
        map.insert("method".to_string(), json!(method));
    }
    if let Some(term) = &args.term {
        map.insert("term".to_string(), json!(term));
    }
    writer_insert_json(&mut map, "rows", &args.rows, "lsp-tools")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    writer_insert_json(&mut map, "symbols", &args.symbols, "lsp-tools")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let value = serde_json::Value::Object(map);
    let local = lsp_tools_value_from_serde(&value);
    let receipt = crate::lsp_tools::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("lsp-tools", text, data))
}

fn lsp_tools_value_from_serde(value: &serde_json::Value) -> crate::lsp_tools::Value {
    match value {
        serde_json::Value::Null => crate::lsp_tools::Value::Null,
        serde_json::Value::Bool(flag) => crate::lsp_tools::Value::Bool(*flag),
        serde_json::Value::Number(number) => {
            crate::lsp_tools::Value::Num(number.as_u64().unwrap_or(0))
        }
        serde_json::Value::String(text) => crate::lsp_tools::Value::Str(text.clone()),
        serde_json::Value::Array(items) => {
            crate::lsp_tools::Value::Arr(items.iter().map(lsp_tools_value_from_serde).collect())
        }
        serde_json::Value::Object(fields) => crate::lsp_tools::Value::Obj(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), lsp_tools_value_from_serde(value)))
                .collect(),
        ),
    }
}

/// Parse-error envelope (HA-03): positional JSON with a `text` or `error`
/// field, or the same fields as explicit flags. Explicit flags win over
/// the positional object.
fn run_error_envelope(args: &crate::cli::ErrorEnvelopeArgs) -> Result<Outcome, ErrorOutcome> {
    let mut map = writer_input_object(args.input.as_ref(), "error-envelope")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    if let Some(text) = &args.text {
        map.insert("text".to_string(), json!(text));
    }
    if let Some(error) = &args.error {
        let parsed: serde_json::Value =
            serde_json::from_str(error).unwrap_or_else(|_| json!(error));
        map.insert("error".to_string(), parsed);
    }
    let value = serde_json::Value::Object(map);
    let local = error_envelope_value_from_serde(&value);
    let receipt = crate::error_envelope::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("error-envelope", text, data))
}

fn error_envelope_value_from_serde(value: &serde_json::Value) -> crate::error_envelope::Value {
    match value {
        serde_json::Value::Null => crate::error_envelope::Value::Null,
        serde_json::Value::Bool(flag) => crate::error_envelope::Value::Bool(*flag),
        serde_json::Value::Number(number) => match number.as_i64() {
            Some(code) => crate::error_envelope::Value::Int(code),
            None => match number.as_u64().and_then(|code| i64::try_from(code).ok()) {
                Some(code) => crate::error_envelope::Value::Int(code),
                None => crate::error_envelope::Value::Str(number.to_string()),
            },
        },
        serde_json::Value::String(text) => crate::error_envelope::Value::Str(text.clone()),
        serde_json::Value::Array(items) => crate::error_envelope::Value::Arr(
            items.iter().map(error_envelope_value_from_serde).collect(),
        ),
        serde_json::Value::Object(fields) => crate::error_envelope::Value::Obj(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), error_envelope_value_from_serde(value)))
                .collect(),
        ),
    }
}

/// `mn team-mcp-registry --server NAME --approved '<json>' [--principal-approved]`
/// — check one call against the team's approved catalog. The catalog is the
/// only gate: the principal's install approval is receipt evidence and never
/// admits a server the team has not approved.
fn run_team_mcp_registry(args: &crate::cli::TeamMcpRegistryArgs) -> Result<Outcome, ErrorOutcome> {
    let approved =
        parse_team_mcp_approved(&args.approved).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let registry = crate::team_mcp_registry::Registry::new(approved.iter().map(String::as_str));
    let decision =
        crate::team_mcp_registry::admit(&registry, &args.server, args.principal_approved);
    let receipt = &decision.receipt;
    let data = json!({
        "schema": receipt.schema,
        "server": receipt.server,
        "verdict": receipt.verdict.as_str(),
        "reason": receipt.reason_str(),
        "principal_approved": receipt.principal_approved,
        "team_approved": receipt.team_approved,
        "approved": registry.approved().collect::<Vec<_>>(),
    });
    let text = format!(
        "team-mcp-registry {} {} principal_approved={} team_approved={}",
        receipt.server,
        receipt.verdict.as_str(),
        receipt.principal_approved,
        receipt.team_approved,
    );
    let mut outcome = Outcome::new("team-mcp-registry", text, data);
    if !decision.is_admitted() {
        outcome.exit_code = ExitCode::Unexpected as u8;
    }
    Ok(outcome)
}

/// The `--approved` shapes: an array of server-name strings, or an object
/// wrapping that array under `approved`.
fn parse_team_mcp_approved(raw: &str) -> Result<Vec<String>> {
    let value: serde_json::Value = serde_json::from_str(raw).context("invalid --approved JSON")?;
    team_mcp_approved_from_value(&value)
}

fn team_mcp_approved_from_value(value: &serde_json::Value) -> Result<Vec<String>> {
    match value {
        serde_json::Value::Array(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| anyhow::anyhow!("--approved entries must be server names"))
            })
            .collect(),
        serde_json::Value::Object(fields) => match fields.get("approved") {
            Some(inner) => team_mcp_approved_from_value(inner),
            None => Err(anyhow::anyhow!(
                "--approved must be a JSON array of server names or an object with an `approved` array"
            )),
        },
        other => Err(anyhow::anyhow!(
            "--approved must be a JSON array of server names, got {other}"
        )),
    }
}

/// `mn usage-analytics '<json>'` — reconcile one offer's counts, then rank
/// its sources. A partition that does not add up is refused, never charted.
fn run_usage_analytics(args: &crate::cli::UsageAnalyticsArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value =
        serde_json::from_str(&args.input).context("invalid usage-analytics JSON")?;
    let offer = parse_usage_analytics_offer(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    crate::usage_analytics::reconcile(&offer).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::usage_analytics::report(&offer);
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("usage-analytics", text, data))
}

/// The offer shapes: flat `{"offered", "shown", "skipped"}` counts, or the
/// same counts nested under `offer`.
fn parse_usage_analytics_offer(value: &serde_json::Value) -> Result<crate::usage_analytics::Offer> {
    let fields = match value.get("offer") {
        Some(inner) => inner
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("`offer` must be a JSON object of counts"))?,
        None => value
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("usage-analytics input must be a JSON object"))?,
    };
    let count = |name: &str| -> Result<usize> {
        fields
            .get(name)
            .and_then(serde_json::Value::as_u64)
            .map(|n| usize::try_from(n).unwrap_or(usize::MAX))
            .ok_or_else(|| anyhow::anyhow!("offer.{name} must be an unsigned integer"))
    };
    Ok(crate::usage_analytics::Offer {
        offered: count("offered")?,
        shown: count("shown")?,
        skipped: count("skipped")?,
    })
}

/// `mn benchmark-arena` — load the submitted JSON bundles (files via
/// `--bundle`, or one inline bundle via `--input`) and return the arena
/// admission receipt. No benchmark, model or network is involved.
fn run_benchmark_arena(args: &crate::cli::BenchmarkArenaArgs) -> Result<Outcome, ErrorOutcome> {
    let mut entries = Vec::new();
    if let Some(input) = &args.input {
        entries =
            parse_benchmark_arena_entries(input).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    }
    let core_args = crate::benchmark_arena::ArenaArgs {
        bundle: args.bundle.clone(),
        entries,
    };
    let data =
        crate::benchmark_arena::run(&core_args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("benchmark-arena", text, data))
}

/// The `--input` shapes: an array of `{"runner", "report", "sha256"}` entry
/// objects, or an object wrapping them under `entries` — the same shapes a
/// `--bundle` file may carry. Missing or non-string fields are refused,
/// never defaulted.
fn parse_benchmark_arena_entries(raw: &str) -> Result<Vec<crate::benchmark_arena::Entry>> {
    let value: serde_json::Value = serde_json::from_str(raw).context("invalid --input JSON")?;
    let rows: &[serde_json::Value] = match &value {
        serde_json::Value::Array(rows) => rows,
        serde_json::Value::Object(object) => match object.get("entries") {
            Some(serde_json::Value::Array(rows)) => rows,
            _ => anyhow::bail!(
                "arena bundle must be an array of entries or an object with an `entries` array"
            ),
        },
        _ => anyhow::bail!(
            "arena bundle must be an array of entries or an object with an `entries` array"
        ),
    };
    rows.iter()
        .map(|row| {
            let field = |key: &str| {
                row.get(key)
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| anyhow::anyhow!("arena entry is missing `{key}`"))
            };
            Ok(crate::benchmark_arena::Entry {
                runner: field("runner")?,
                report: field("report")?,
                sha256: field("sha256")?,
            })
        })
        .collect()
}

/// `mn prefetch` — parse the JSON turn signals, settle the counters against
/// the emitted candidates, and return the shadow-mode receipt. The plan is
/// computed for observation only; nothing is served or injected.
/// `mn auto-wiki --sources '<json>'` — parse the supplied vault and graph
/// sources, regenerate the cited wiki, and return pages, receipts and the
/// Markdown export. Uncited or unresolved claims never reach a page.
fn run_auto_wiki(args: &crate::cli::AutoWikiArgs) -> Result<Outcome, ErrorOutcome> {
    let sources =
        parse_auto_wiki_sources(&args.sources).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let value = crate::auto_wiki::run(&crate::auto_wiki::Args::new(sources))
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&value.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = data
        .get("export")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| serde_json::to_string_pretty(&data).unwrap_or_default());
    Ok(Outcome::new("auto-wiki", text, data))
}

/// The `--sources` shapes: an array of `{"id", "text"}` objects or
/// `[id, text]` pairs, an `{"id": "text"}` map, or an object wrapping any
/// of those under `sources`.
fn parse_auto_wiki_sources(raw: &str) -> Result<Vec<(String, String)>> {
    let value: serde_json::Value = serde_json::from_str(raw).context("invalid --sources JSON")?;
    auto_wiki_sources_from_value(&value)
}

fn auto_wiki_sources_from_value(value: &serde_json::Value) -> Result<Vec<(String, String)>> {
    match value {
        serde_json::Value::Array(items) => items
            .iter()
            .map(|item| match item {
                serde_json::Value::Object(fields) => {
                    let id = fields
                        .get("id")
                        .and_then(serde_json::Value::as_str)
                        .ok_or_else(|| {
                            anyhow::anyhow!("each --sources object needs a string `id`")
                        })?;
                    let text = fields
                        .get("text")
                        .and_then(serde_json::Value::as_str)
                        .ok_or_else(|| {
                            anyhow::anyhow!("each --sources object needs a string `text`")
                        })?;
                    Ok((id.to_owned(), text.to_owned()))
                }
                serde_json::Value::Array(pair) if pair.len() == 2 => {
                    let id = pair[0].as_str().ok_or_else(|| {
                        anyhow::anyhow!("each --sources pair needs a string id first")
                    })?;
                    let text = pair[1].as_str().ok_or_else(|| {
                        anyhow::anyhow!("each --sources pair needs a string text second")
                    })?;
                    Ok((id.to_owned(), text.to_owned()))
                }
                other => Err(anyhow::anyhow!(
                    "--sources entries must be {{\"id\": \"...\", \"text\": \"...\"}} objects \
                     or [id, text] pairs, got {other}"
                )),
            })
            .collect(),
        serde_json::Value::Object(fields) => match fields.get("sources") {
            Some(inner) => auto_wiki_sources_from_value(inner),
            None => fields
                .iter()
                .map(|(id, text)| {
                    text.as_str()
                        .map(|text| (id.clone(), text.to_owned()))
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "--sources map values must be strings, got {text} for id {id}"
                            )
                        })
                })
                .collect(),
        },
        other => Err(anyhow::anyhow!(
            "--sources must be a JSON array of sources or an object mapping \
             source ids to text, got {other}"
        )),
    }
}

/// `mn cross-host-namespace` — parse the committed bindings and the directory
/// to resolve from, then return the resolver receipt. An unbound directory
/// is an honest fail-closed receipt, not an error and not a fallback vault.
fn run_cross_host_namespace(
    ctx: &AppContext,
    args: &crate::cli::CrossHostNamespaceArgs,
) -> Result<Outcome, ErrorOutcome> {
    let mut bindings_value: Option<serde_json::Value> = None;
    let mut cwd = args.cwd.clone();
    if let Some(input) = &args.input {
        let parsed: serde_json::Value =
            serde_json::from_str(input).context("invalid --input JSON")?;
        if let Some(bindings) = parsed.get("bindings") {
            bindings_value = Some(bindings.clone());
        }
        if cwd.is_none() {
            cwd = parsed
                .get("cwd")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
        }
    }
    if let Some(bindings) = &args.bindings {
        bindings_value = Some(serde_json::from_str(bindings).context("invalid --bindings JSON")?);
    }
    let bindings = match &bindings_value {
        Some(value) => {
            parse_cross_host_bindings(value).map_err(|e| ErrorOutcome::from_anyhow(&e))?
        }
        None => Vec::new(),
    };
    let cwd = cwd.unwrap_or_else(|| ctx.root.to_string_lossy().into_owned());
    let value =
        crate::cross_host_namespace::run(&crate::cross_host_namespace::Args { bindings, cwd })
            .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&value.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("cross-host-namespace", text, data))
}

/// Convert a `serde_json::Value` into the dependency-free `env_contract::Value`
/// the core consumes. Env pairs are strings, so numbers become their decimal
/// text; every other shape maps one-to-one.
fn serde_to_env_value(value: &serde_json::Value) -> crate::env_contract::Value {
    use crate::env_contract::Value as Ev;
    match value {
        serde_json::Value::Null => Ev::Null,
        serde_json::Value::Bool(b) => Ev::Bool(*b),
        serde_json::Value::Number(n) => Ev::Str(n.to_string()),
        serde_json::Value::String(s) => Ev::Str(s.clone()),
        serde_json::Value::Array(items) => Ev::Arr(items.iter().map(serde_to_env_value).collect()),
        serde_json::Value::Object(map) => Ev::Obj(
            map.iter()
                .map(|(key, val)| (key.clone(), serde_to_env_value(val)))
                .collect(),
        ),
    }
}

/// `mn env-contract '<json>'` — parse the env merge from one JSON object, run
/// the `mn-env-contract/1` core, and return its receipt. Literal secrets are
/// refused by name in the receipt, never echoed.
fn run_env_contract(args: &crate::cli::EnvContractArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid env-contract arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::env_contract::run(&serde_to_env_value(&value))
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("env-contract", text, data))
}

/// `mn host-recipe '<json>'` — parse one recipe (or the same object under a
/// `recipe` key) and return the render receipt. Only env names reach the
/// rendered config, as `$NAME` references; rendering is never `verified`.
fn run_host_recipe(args: &crate::cli::HostRecipeArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid host-recipe arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let recipe_value = value.get("recipe").unwrap_or(&value);
    let recipe = parse_host_recipe(recipe_value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::host_recipes::run(&crate::host_recipes::RunArgs::from(recipe))
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("host-recipe", text, data))
}

/// Convert parsed JSON into `crate::pilot_programme`'s own value shape: the
/// pilot core is std-only and defines its own `Value`, so the dispatch hands
/// it a converted copy and reads the receipt back through its canonical JSON.
fn pilot_programme_value(value: &serde_json::Value) -> crate::pilot_programme::Value {
    use crate::pilot_programme::Value as PilotValue;
    match value {
        serde_json::Value::Null => PilotValue::Null,
        serde_json::Value::Bool(flag) => PilotValue::Bool(*flag),
        serde_json::Value::Number(number) => match number.as_u64() {
            Some(n) => PilotValue::Num(n),
            None => PilotValue::Float(number.as_f64().unwrap_or(0.0)),
        },
        serde_json::Value::String(text) => PilotValue::Str(text.clone()),
        serde_json::Value::Array(items) => {
            PilotValue::Arr(items.iter().map(pilot_programme_value).collect())
        }
        serde_json::Value::Object(fields) => PilotValue::Obj(
            fields
                .iter()
                .map(|(key, item)| (key.clone(), pilot_programme_value(item)))
                .collect(),
        ),
    }
}

/// The recipe shape: `{"host": "...", "argv": [...], "env": ...}` with a
/// string `host`, a string array `argv`, and `env` as a name-to-value map,
/// `[name, value]` pairs, or `{name, value}` objects.
fn parse_host_recipe(value: &serde_json::Value) -> Result<crate::host_recipes::Recipe> {
    let fields = value.as_object().ok_or_else(|| {
        anyhow::anyhow!("host-recipe needs a JSON object with `host`, `argv` and optional `env`")
    })?;
    let host = fields
        .get("host")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("host-recipe needs a string `host`"))?
        .to_owned();
    let argv = match fields.get("argv") {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| anyhow::anyhow!("host-recipe `argv` entries must be strings"))
            })
            .collect::<Result<Vec<_>>>()?,
        _ => {
            return Err(anyhow::anyhow!(
                "host-recipe needs an `argv` array of strings"
            ));
        }
    };
    let env = parse_host_recipe_env(fields.get("env"))?;
    Ok(crate::host_recipes::Recipe::new(host, argv, env))
}

fn parse_host_recipe_env(value: Option<&serde_json::Value>) -> Result<Vec<(String, String)>> {
    match value {
        None => Ok(Vec::new()),
        Some(serde_json::Value::Object(fields)) => fields
            .iter()
            .map(|(name, item)| {
                item.as_str()
                    .map(|literal| (name.clone(), literal.to_owned()))
                    .ok_or_else(|| anyhow::anyhow!("host-recipe `env` values must be strings"))
            })
            .collect(),
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                serde_json::Value::Array(pair) if pair.len() == 2 => {
                    let name = pair[0].as_str().ok_or_else(|| {
                        anyhow::anyhow!("host-recipe `env` pairs need a string name first")
                    })?;
                    let literal = pair[1].as_str().ok_or_else(|| {
                        anyhow::anyhow!("host-recipe `env` pairs need a string value second")
                    })?;
                    Ok((name.to_owned(), literal.to_owned()))
                }
                serde_json::Value::Object(fields) => {
                    let name = fields
                        .get("name")
                        .and_then(serde_json::Value::as_str)
                        .ok_or_else(|| {
                            anyhow::anyhow!("host-recipe `env` objects need a string `name`")
                        })?;
                    let literal = fields
                        .get("value")
                        .and_then(serde_json::Value::as_str)
                        .ok_or_else(|| {
                            anyhow::anyhow!("host-recipe `env` objects need a string `value`")
                        })?;
                    Ok((name.to_owned(), literal.to_owned()))
                }
                other => Err(anyhow::anyhow!(
                    "host-recipe `env` entries must be [name, value] pairs or \
                     {{name, value}} objects, got {other}"
                )),
            })
            .collect(),
        Some(other) => Err(anyhow::anyhow!(
            "host-recipe `env` must be an object or an array, got {other}"
        )),
    }
}

/// `mn local-mcp-scan '<json>'` — grade caller-supplied tool names, schema
/// sizes and any canary observation. Pure and offline: no discovery, no
/// process, no clock, and an unobserved canary stays `unknown`.
fn run_local_mcp_scan(args: &crate::cli::LocalMcpScanArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid local-mcp-scan arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let scan = value.get("scan").unwrap_or(&value);
    let data = crate::local_mcp_scan::run(scan).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("local-mcp-scan", text, data))
}

/// The `--bindings` shapes: an array of `{"repo", "vault", "hash"}` objects
/// (`namespace` is accepted for `vault`, `hash` defaults to empty), an
/// object wrapping the array under `bindings`, or one binding object.
fn parse_cross_host_bindings(
    value: &serde_json::Value,
) -> Result<Vec<crate::cross_host_namespace::Binding>> {
    match value {
        serde_json::Value::Array(items) => items
            .iter()
            .map(|item| match item {
                serde_json::Value::Object(fields) => cross_host_binding(fields),
                other => Err(anyhow::anyhow!(
                    "--bindings entries must be {{\"repo\": \"...\", \"vault\": \"...\", \
                     \"hash\": \"...\"}} objects, got {other}"
                )),
            })
            .collect(),
        serde_json::Value::Object(fields) => match fields.get("bindings") {
            Some(inner) => parse_cross_host_bindings(inner),
            None => Ok(vec![cross_host_binding(fields)?]),
        },
        other => Err(anyhow::anyhow!(
            "--bindings must be a JSON array of bindings or one binding object, got {other}"
        )),
    }
}

fn cross_host_binding(
    fields: &serde_json::Map<String, serde_json::Value>,
) -> Result<crate::cross_host_namespace::Binding> {
    let repo = fields
        .get("repo")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("each --bindings object needs a string `repo`"))?;
    let vault = fields
        .get("vault")
        .or_else(|| fields.get("namespace"))
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            anyhow::anyhow!("each --bindings object needs a string `vault` (or `namespace`)")
        })?;
    let hash = fields
        .get("hash")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    Ok(crate::cross_host_namespace::Binding::new(
        repo.to_owned(),
        vault.to_owned(),
        hash.to_owned(),
    ))
}

/// `mn tool-roaming --hosts '<json>'` — parse the per-host counts, reconcile
/// them into one ledger, and gate on it: a host whose offered count does not
/// split into served + blocked + skipped fails closed, naming the host.
fn run_tool_roaming(args: &crate::cli::ToolRoamingArgs) -> Result<Outcome, ErrorOutcome> {
    let raw = args
        .hosts
        .as_deref()
        .or(args.input.as_deref())
        .ok_or_else(|| {
            ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                "tool-roaming needs --hosts '<json>' (or --input with a hosts array)"
            ))
        })?;
    let value: serde_json::Value = serde_json::from_str(raw).context("invalid --hosts JSON")?;
    let per_host = parse_tool_roaming_hosts(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    if per_host.is_empty() {
        return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
            "tool-roaming needs at least one host report in --hosts"
        )));
    }
    let receipt = crate::tool_roaming::reconcile(&per_host);
    let gated = crate::tool_roaming::run(&receipt)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&gated.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("tool-roaming", text, data))
}

/// The `--hosts` shapes: an array of `{"host", "offered", "served",
/// "blocked", "skipped"}` objects, an object wrapping any of these under
/// `hosts`, one such object on its own, or a map of host name to a counts
/// object or `[offered, served, blocked, skipped]` array. Counts cross the
/// edge as decimal text, so a missing or non-numeric count reaches the core
/// as a mismatch rather than a guess here.
fn parse_tool_roaming_hosts(value: &serde_json::Value) -> Result<Vec<(String, Vec<String>)>> {
    match value {
        serde_json::Value::Array(items) => items
            .iter()
            .map(|item| match item {
                serde_json::Value::Object(fields) => tool_roaming_host(fields),
                other => Err(anyhow::anyhow!(
                    "--hosts entries must be {{\"host\": \"...\", \"offered\": N, \
                     \"served\": N, \"blocked\": N, \"skipped\": N}} objects, got {other}"
                )),
            })
            .collect(),
        serde_json::Value::Object(fields) => match fields.get("hosts") {
            Some(inner) => parse_tool_roaming_hosts(inner),
            None if fields.contains_key("host") => Ok(vec![tool_roaming_host(fields)?]),
            None => fields
                .iter()
                .map(|(host, counts)| Ok((host.clone(), tool_roaming_counts(counts)?)))
                .collect(),
        },
        other => Err(anyhow::anyhow!(
            "--hosts must be a JSON array of host reports or an object mapping \
             host names to counts, got {other}"
        )),
    }
}

fn tool_roaming_host(
    fields: &serde_json::Map<String, serde_json::Value>,
) -> Result<(String, Vec<String>)> {
    let host = fields
        .get("host")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("each --hosts object needs a string `host`"))?;
    Ok((host.to_owned(), tool_roaming_counts_from_fields(fields)))
}

fn tool_roaming_counts(value: &serde_json::Value) -> Result<Vec<String>> {
    match value {
        serde_json::Value::Object(fields) => Ok(tool_roaming_counts_from_fields(fields)),
        serde_json::Value::Array(items) => Ok(["offered", "served", "blocked", "skipped"]
            .iter()
            .enumerate()
            .map(|(index, _)| tool_roaming_count_text(items.get(index)))
            .collect()),
        other => Err(anyhow::anyhow!(
            "each --hosts count must be an object or [offered, served, blocked, \
             skipped] array, got {other}"
        )),
    }
}

fn tool_roaming_counts_from_fields(
    fields: &serde_json::Map<String, serde_json::Value>,
) -> Vec<String> {
    ["offered", "served", "blocked", "skipped"]
        .iter()
        .map(|key| tool_roaming_count_text(fields.get(*key)))
        .collect()
}

fn tool_roaming_count_text(value: Option<&serde_json::Value>) -> String {
    match value {
        Some(serde_json::Value::Number(number)) => number.to_string(),
        Some(serde_json::Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

/// `mn consolidation-scheduler` — merge the optional `--input` object with
/// explicit `--items`/`--policy` (the explicit flags win), convert to the
/// scheduler's own value shape, and return its propose-only receipt. An
/// unknown policy is an error from the core, never a guessed order.
fn run_consolidation_scheduler(
    args: &crate::cli::ConsolidationSchedulerArgs,
) -> Result<Outcome, ErrorOutcome> {
    let mut value = match &args.input {
        Some(raw) => serde_json::from_str(raw)
            .context("invalid consolidation-scheduler arguments")
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?,
        None => json!({}),
    };
    if !value.is_object() {
        return Err(ErrorOutcome::from_anyhow(&anyhow::anyhow!(
            "consolidation-scheduler input must be a JSON object with `items` and `policy`, \
             got {value}"
        )));
    }
    if let Some(items) = &args.items {
        value["items"] = serde_json::from_str(items)
            .context("invalid --items JSON")
            .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    }
    if let Some(policy) = &args.policy {
        value["policy"] = json!(policy);
    }
    let local = consolidation_value_from_json(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::consolidation_scheduler::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let text = crate::consolidation_scheduler::render_receipt(&receipt);
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json_string())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("consolidation-scheduler", text, data))
}

/// Convert a parsed JSON value into the consolidation scheduler's own value
/// shape. Numbers must be unsigned integers, matching the core: a fractional
/// or negative score is an error here rather than a silent truncation.
fn consolidation_value_from_json(
    value: &serde_json::Value,
) -> Result<crate::consolidation_scheduler::Value> {
    use crate::consolidation_scheduler::Value as SchedulerValue;
    Ok(match value {
        serde_json::Value::Null => SchedulerValue::Null,
        serde_json::Value::Bool(flag) => SchedulerValue::Bool(*flag),
        serde_json::Value::Number(number) => {
            SchedulerValue::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!(
                    "consolidation-scheduler numbers must be unsigned integers, got {number}"
                )
            })?)
        }
        serde_json::Value::String(text) => SchedulerValue::Str(text.clone()),
        serde_json::Value::Array(items) => SchedulerValue::Arr(
            items
                .iter()
                .map(consolidation_value_from_json)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => SchedulerValue::Obj(
            fields
                .iter()
                .map(|(key, field)| Ok((key.clone(), consolidation_value_from_json(field)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// `mn dead-resurrection '<json>'` — stage dead symbols or accept a staged
/// proposal as its owner, and return the core's receipt. Staging alone never
/// revives a symbol; only an owner accept does.
fn run_dead_resurrection(args: &crate::cli::DeadResurrectionArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid dead-resurrection arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let data = crate::dead_resurrection::run(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("dead-resurrection", text, data))
}

/// `mn deprecation-radar '<json>'` -- convert the parsed JSON into the radar's
/// own value shape, run the read-only scan, and return its receipt.
fn run_deprecation_radar(args: &crate::cli::DeprecationRadarArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid deprecation-radar arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let value = if value.is_array() {
        json!({ "tools": value })
    } else {
        value
    };
    let local = radar_value_from_json(&value)?;
    let receipt = crate::deprecation_radar::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data: serde_json::Value = serde_json::from_str(&receipt.to_json())
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("deprecation-radar", text, data))
}

/// Convert a parsed JSON value into the deprecation radar's dependency-free
/// value shape. Numbers must be unsigned integers: a fractional or negative
/// day count is an error here rather than a silent truncation downstream.
fn radar_value_from_json(
    value: &serde_json::Value,
) -> Result<crate::deprecation_radar::Value, ErrorOutcome> {
    use crate::deprecation_radar::Value as RadarValue;
    Ok(match value {
        serde_json::Value::Null => RadarValue::Null,
        serde_json::Value::Bool(flag) => RadarValue::Bool(*flag),
        serde_json::Value::Number(number) => RadarValue::Num(number.as_u64().ok_or_else(|| {
            ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                "deprecation-radar numbers must be unsigned integers, got {number}"
            ))
        })?),
        serde_json::Value::String(text) => RadarValue::Str(text.clone()),
        serde_json::Value::Array(items) => RadarValue::Arr(
            items
                .iter()
                .map(radar_value_from_json)
                .collect::<std::result::Result<Vec<_>, ErrorOutcome>>()?,
        ),
        serde_json::Value::Object(fields) => RadarValue::Obj(
            fields
                .iter()
                .map(|(key, field)| Ok((key.clone(), radar_value_from_json(field)?)))
                .collect::<std::result::Result<Vec<_>, ErrorOutcome>>()?,
        ),
    })
}

fn run_prefetch(args: &crate::cli::PrefetchArgs) -> Result<Outcome, ErrorOutcome> {
    let history =
        parse_turn_signals(args.signals.as_deref()).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let prefetch_args = crate::prefetch_verb::PrefetchArgs {
        history,
        used: args.used,
        wasted: args.wasted,
        missed: args.missed,
        threshold: args.threshold,
        min_support: args.min_support,
        graph_generation: args.graph_generation,
        git_head: args.git_head.clone(),
        vault_as_of: args.vault_as_of,
    };
    let data = crate::prefetch_verb::run(&prefetch_args)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("prefetch", text, data))
}

/// `mn watchdog` — read the JSON signals file, run one propose-only sweep,
/// and return the receipt. No proposal is accepted, dismissed or executed.
fn run_watchdog(args: &crate::cli::WatchdogArgs) -> Result<Outcome, ErrorOutcome> {
    let precision_floor = crate::watchdog::ConfidenceRank::from_spec_str(&args.precision_floor)
        .ok_or_else(|| {
            ErrorOutcome::from_anyhow(&anyhow::anyhow!(
                "--precision-floor must be low, medium or high, got {:?}",
                args.precision_floor
            ))
        })?;
    let (signals, existing, now_ms) =
        load_watchdog_input(args.input.as_deref()).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let watchdog_args = crate::watchdog_verb::WatchdogArgs {
        watchdog_id: args.id.clone(),
        signals,
        existing,
        precision_floor,
        now_ms,
        ..crate::watchdog_verb::WatchdogArgs::default()
    };
    let data =
        crate::watchdog_verb::run(&watchdog_args).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("watchdog", text, data))
}

/// `mn freshness` — evaluate one freshness JSON record at `now_ms` (or the
/// current time) and, when stale, return the reversible demote receipt.
/// Nothing is swept or written.
fn run_freshness(args: &crate::cli::FreshnessArgs) -> Result<Outcome, ErrorOutcome> {
    freshness_outcome(args).map_err(|e| ErrorOutcome::from_anyhow(&e))
}

fn freshness_outcome(args: &crate::cli::FreshnessArgs) -> anyhow::Result<Outcome> {
    let value: serde_json::Value =
        serde_json::from_str(&args.freshness).context("invalid freshness JSON")?;
    let owner = value
        .get("owner")
        .and_then(serde_json::Value::as_str)
        .filter(|owner| !owner.trim().is_empty())
        .context("freshness JSON needs a non-empty \"owner\" string")?;
    let ttl_ms = value
        .get("ttl_ms")
        .and_then(serde_json::Value::as_u64)
        .context("freshness JSON needs a non-negative \"ttl_ms\" number")?;
    let observed_at = value
        .get("observed_at")
        .and_then(serde_json::Value::as_u64)
        .context("freshness JSON needs a non-negative \"observed_at\" number")?;
    let now_ms = match value.get("now_ms") {
        None => crate::session::now_ms().max(0) as u64,
        Some(now) => now
            .as_u64()
            .context("freshness JSON \"now_ms\" must be a non-negative number")?,
    };
    let record = crate::freshness::Freshness::new(owner, ttl_ms, observed_at);
    let state = crate::freshness::evaluate(&record, now_ms);
    let receipt = crate::freshness::demote(&record);
    let data = json!({
        "owner": record.owner,
        "ttl_ms": record.ttl_ms,
        "observed_at": record.observed_at,
        "now_ms": now_ms,
        "state": state.as_str(),
        "fresh": state == crate::freshness::State::Fresh,
        "receipt": if state == crate::freshness::State::Stale {
            json!({
                "owner": receipt.owner,
                "ttl_ms": receipt.ttl_ms,
                "observed_at": receipt.observed_at,
                "state": receipt.state.as_str(),
            })
        } else {
            serde_json::Value::Null
        },
    });
    let text = serde_json::to_string_pretty(&data).context("serialize freshness report")?;
    Ok(Outcome::new("freshness", text, data))
}

/// `mn onboarding-proved` — report one steps JSON argument as proved state.
/// A step counts only when its proof was verified; written alone never
/// completes the flow. Nothing is written.
fn run_onboarding_proved(
    args: &crate::cli::OnboardingProvedArgs,
) -> std::result::Result<Outcome, ErrorOutcome> {
    onboarding_proved_outcome(args).map_err(|e| ErrorOutcome::from_anyhow(&e))
}

fn onboarding_proved_outcome(args: &crate::cli::OnboardingProvedArgs) -> anyhow::Result<Outcome> {
    let value: serde_json::Value =
        serde_json::from_str(&args.steps).context("invalid onboarding steps JSON")?;
    let rows = value
        .as_array()
        .or_else(|| value.get("steps").and_then(serde_json::Value::as_array))
        .context("steps JSON must be an array or an object with a \"steps\" array")?;
    let mut steps = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let name = row
            .get("name")
            .and_then(serde_json::Value::as_str)
            .with_context(|| format!("onboarding step {index} needs a \"name\" string"))?;
        let verified = match row.get("verified") {
            None => false,
            Some(flag) => flag.as_bool().with_context(|| {
                format!("onboarding step {index} \"verified\" must be a boolean")
            })?,
        };
        steps.push(crate::onboarding_proved::Step::new(name, verified));
    }
    let report = crate::onboarding_proved::run(&crate::onboarding_proved::Args { steps })
        .map_err(|error| anyhow::anyhow!("{}", error.message()))?;
    let data: serde_json::Value =
        serde_json::from_str(&report.to_json_string()).context("serialize onboarding report")?;
    let text = serde_json::to_string_pretty(&data).context("serialize onboarding report")?;
    Ok(Outcome::new("onboarding-proved", text, data))
}

fn parse_turn_signals(raw: Option<&str>) -> Result<Vec<crate::prefetch::TurnSignal>> {
    let Some(raw) = raw.filter(|text| !text.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let value: serde_json::Value =
        serde_json::from_str(raw).context("invalid prefetch signals JSON")?;
    let rows = value
        .as_array()
        .context("prefetch signals must be a JSON array")?;
    let mut signals = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let piece_ref = row
            .get("piece_ref")
            .and_then(serde_json::Value::as_str)
            .with_context(|| format!("prefetch signal {index} has no piece_ref"))?;
        let kind_label = row
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .with_context(|| format!("prefetch signal {index} has no kind"))?;
        let kind = match kind_label {
            "symbol_slice" => crate::prefetch::PieceKind::SymbolSlice,
            "blast_row" => crate::prefetch::PieceKind::BlastRow,
            "test_ref" => crate::prefetch::PieceKind::TestRef,
            "decision" => crate::prefetch::PieceKind::Decision,
            "fact" => crate::prefetch::PieceKind::Fact,
            "doc_ref" => crate::prefetch::PieceKind::DocRef,
            "rule_block" => crate::prefetch::PieceKind::RuleBlock,
            other => anyhow::bail!("prefetch signal {index} has unknown kind {other:?}"),
        };
        let used = row
            .get("used")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let at_ms = row
            .get("at_ms")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0);
        signals.push(
            crate::prefetch::TurnSignal::new(piece_ref.to_string(), kind, used, at_ms)
                .map_err(|e| anyhow::anyhow!("prefetch signal {index}: {e}"))?,
        );
    }
    Ok(signals)
}

fn load_watchdog_input(
    path: Option<&std::path::Path>,
) -> Result<(
    Vec<crate::watchdog::Signal>,
    Vec<crate::watchdog::WatchProposal>,
    i64,
)> {
    let Some(path) = path else {
        return Ok((Vec::new(), Vec::new(), 0));
    };
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("read watchdog input {}", path.display()))?;
    let value: serde_json::Value = serde_json::from_str(&raw)
        .with_context(|| format!("parse watchdog input {}", path.display()))?;
    let (signal_rows, existing_rows, now_ms) = match &value {
        serde_json::Value::Array(rows) => (rows.clone(), Vec::new(), 0),
        serde_json::Value::Object(_) => {
            let signals = value
                .get("signals")
                .and_then(serde_json::Value::as_array)
                .cloned()
                .unwrap_or_default();
            let existing = value
                .get("existing")
                .and_then(serde_json::Value::as_array)
                .cloned()
                .unwrap_or_default();
            let now_ms = value
                .get("now_ms")
                .or_else(|| value.get("evaluated_at_ms"))
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0);
            (signals, existing, now_ms)
        }
        _ => anyhow::bail!("watchdog input must be a JSON array or object"),
    };
    let mut signals = Vec::with_capacity(signal_rows.len());
    for (index, row) in signal_rows.iter().enumerate() {
        signals.push(
            parse_watchdog_signal(row)
                .with_context(|| format!("watchdog signal {index} is malformed"))?,
        );
    }
    let mut existing = Vec::with_capacity(existing_rows.len());
    for (index, row) in existing_rows.iter().enumerate() {
        existing.push(
            parse_watchdog_proposal(row)
                .with_context(|| format!("watchdog existing proposal {index} is malformed"))?,
        );
    }
    Ok((signals, existing, now_ms))
}

fn parse_watchdog_evidence(row: &serde_json::Value) -> Result<crate::watchdog::EvidenceRef> {
    Ok(crate::watchdog::EvidenceRef::new(
        row.get("source")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(""),
        row.get("reference")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(""),
        row.get("hash")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(""),
        row.get("observed_at_ms")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0),
    ))
}

fn parse_watchdog_signal(row: &serde_json::Value) -> Result<crate::watchdog::Signal> {
    let kind_label = row
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .context("signal has no kind")?;
    let kind = crate::watchdog::ProposalKind::from_spec_str(kind_label)
        .with_context(|| format!("unknown watchdog signal kind {kind_label:?}"))?;
    let subject = row
        .get("subject")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            row.get("subject_refs")
                .and_then(serde_json::Value::as_array)
                .and_then(|refs| refs.first())
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .context("signal has no subject")?;
    let evidence_rows = row
        .get("evidence_refs")
        .or_else(|| row.get("evidence"))
        .and_then(serde_json::Value::as_array)
        .context("signal has no evidence_refs array")?;
    let mut evidence = Vec::with_capacity(evidence_rows.len());
    for item in evidence_rows {
        evidence.push(parse_watchdog_evidence(item)?);
    }
    let observed_at_ms = row
        .get("observed_at_ms")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    Ok(crate::watchdog::Signal::new(
        kind,
        subject,
        evidence,
        observed_at_ms,
    ))
}

fn parse_watchdog_proposal(row: &serde_json::Value) -> Result<crate::watchdog::WatchProposal> {
    let kind_label = row
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .context("proposal has no kind")?;
    let kind = crate::watchdog::ProposalKind::from_spec_str(kind_label)
        .with_context(|| format!("unknown watchdog proposal kind {kind_label:?}"))?;
    let mut subject_refs: Vec<String> = row
        .get("subject_refs")
        .and_then(serde_json::Value::as_array)
        .map(|refs| {
            refs.iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if subject_refs.is_empty()
        && let Some(subject) = row.get("subject").and_then(serde_json::Value::as_str)
    {
        subject_refs.push(subject.to_string());
    }
    let evidence_rows = row
        .get("evidence")
        .or_else(|| row.get("evidence_refs"))
        .and_then(serde_json::Value::as_array)
        .context("proposal has no evidence array")?;
    let mut evidence = Vec::with_capacity(evidence_rows.len());
    for item in evidence_rows {
        evidence.push(parse_watchdog_evidence(item)?);
    }
    let confidence = row
        .get("confidence")
        .and_then(serde_json::Value::as_str)
        .and_then(crate::watchdog::ConfidenceRank::from_spec_str)
        .unwrap_or(crate::watchdog::ConfidenceRank::High);
    let seen_at_ms = row
        .get("first_seen_at_ms")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    let mut proposal = crate::watchdog::WatchProposal::new(crate::watchdog::ProposalSpec {
        id: row
            .get("id")
            .and_then(serde_json::Value::as_str)
            .context("proposal has no id")?
            .to_string(),
        watchdog_id: row
            .get("watchdog_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string(),
        kind,
        subject_refs,
        evidence,
        confidence,
        suggested_action: row
            .get("suggested_action")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        seen_at_ms,
    })?;
    if let Some(state) = row.get("state").and_then(serde_json::Value::as_str) {
        proposal.state = match state {
            "proposed" => crate::watchdog::ProposalState::Proposed,
            "accepted" => crate::watchdog::ProposalState::Accepted,
            "dismissed" => crate::watchdog::ProposalState::Dismissed,
            "expired" => crate::watchdog::ProposalState::Expired,
            other => anyhow::bail!("unknown watchdog proposal state {other:?}"),
        };
    }
    if let Some(first) = row
        .get("first_seen_at_ms")
        .and_then(serde_json::Value::as_i64)
    {
        proposal.first_seen_at_ms = first;
    }
    if let Some(last) = row
        .get("last_seen_at_ms")
        .and_then(serde_json::Value::as_i64)
    {
        proposal.last_seen_at_ms = last;
    }
    if let Some(sightings) = row.get("sightings").and_then(serde_json::Value::as_u64) {
        proposal.sightings = sightings;
    }
    Ok(proposal)
}

/// `mn exit-ramp <path>` — receipt a code-index export. Secret values are
/// never copied into the outcome; only field names travel in `secret_fields`.
pub(crate) fn exit_ramp_run(args: &crate::cli::ExitRampArgs) -> Result<Outcome> {
    let report = crate::exit_ramp_import::import_file(&args.path)?;
    let items: Vec<serde_json::Value> = report
        .items
        .iter()
        .map(|item| {
            json!({
                "id": item.id,
                "timestamp": item.timestamp,
                "kind": item.kind,
                "disposition": item.disposition.as_str(),
                "reason": item.reason.as_ref().map(|reason| reason.as_str()),
                "secret_fields": item.secret_fields,
            })
        })
        .collect();
    let text = format!(
        "code-index exit ramp: offered {} imported {} quarantined {} skipped {} reconciles {}",
        report.offered,
        report.counts.imported,
        report.counts.quarantined,
        report.counts.skipped,
        report.reconciles
    );
    Ok(Outcome::new(
        "exit-ramp",
        text,
        json!({
            "source": report.source.display().to_string(),
            "offered": report.offered,
            "counts": {
                "imported": report.counts.imported,
                "quarantined": report.counts.quarantined,
                "skipped": report.counts.skipped,
            },
            "reconciles": report.reconciles,
            "items": items,
        }),
    ))
}

/// `mn consent-receipts '<json>'` — check, revoke or list consent receipts.
/// The JSON object names `action`, `subject`, `now_ms` and a `consents`
/// array; a revoked receipt vetoes retrieval at every later clock reading.
fn consent_receipts_run(args: &crate::cli::ConsentReceiptsArgs) -> Result<Outcome> {
    let input: serde_json::Value =
        serde_json::from_str(&args.input).context("invalid consent-receipts arguments")?;
    if !input.is_object() {
        anyhow::bail!("consent-receipts argument must be a JSON object");
    }
    let action_label = match input.get("action") {
        None | Some(serde_json::Value::Null) => "check",
        Some(serde_json::Value::String(label)) => label.as_str(),
        Some(_) => anyhow::bail!("`action` must be a string"),
    };
    let action = crate::consent_receipts::ConsentAction::parse(action_label)
        .ok_or_else(|| anyhow::anyhow!("unknown consent-receipts action `{action_label}`"))?;
    let subject = consent_json_str(&input, "subject")?.unwrap_or_default();
    let now_ms = consent_json_u64(&input, "now_ms")?
        .or(consent_json_u64(&input, "now")?)
        .unwrap_or(0);
    let entries = match input.get("consents").or_else(|| input.get("receipts")) {
        None | Some(serde_json::Value::Null) => &[],
        Some(serde_json::Value::Array(entries)) => entries.as_slice(),
        Some(_) => anyhow::bail!("`consents` must be an array"),
    };
    let mut consents = Vec::new();
    for entry in entries {
        if !entry.is_object() {
            anyhow::bail!("each consent must be a JSON object");
        }
        let entry_subject = consent_json_str(entry, "subject")?.unwrap_or_default();
        let entry_scope = consent_json_str(entry, "scope")?.unwrap_or_default();
        let revoked_at_ms = match consent_json_u64(entry, "revoked_at_ms")? {
            Some(value) => Some(value),
            None if entry.get("revoked") == Some(&serde_json::Value::Bool(true)) => Some(now_ms),
            None => None,
        };
        consents.push(crate::consent_receipts::Consent {
            subject: entry_subject,
            scope: entry_scope,
            revoked_at_ms,
        });
    }
    let consent_args = crate::consent_receipts::ConsentArgs {
        consents,
        action,
        subject,
        now_ms,
    };
    let data = crate::consent_receipts::run(&consent_args)?;
    let text = serde_json::to_string_pretty(&data)?;
    Ok(Outcome::new("consent-receipts", text, data))
}

/// An optional string field of a consent JSON object; absent and null both
/// mean "not supplied".
fn consent_json_str(input: &serde_json::Value, key: &str) -> Result<Option<String>> {
    match input.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => anyhow::bail!("`{key}` must be a string"),
    }
}

/// An optional unsigned-integer field of a consent JSON object.
fn consent_json_u64(input: &serde_json::Value, key: &str) -> Result<Option<u64>> {
    match input.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("`{key}` must be an unsigned integer")),
    }
}

/// Load one sync-conflict log for `sync-conflicts`: an omitted path is an
/// empty log, a present path must hold a `ConflictLog` as JSON.
fn sync_conflict_log(
    path: Option<&std::path::Path>,
    flag: &'static str,
) -> Result<crate::sync_conflicts::ConflictLog, ErrorOutcome> {
    let Some(path) = path else {
        return Ok(crate::sync_conflicts::ConflictLog::new());
    };
    let text = std::fs::read_to_string(path).map_err(|e| {
        ErrorOutcome::from_anyhow(&anyhow::anyhow!(
            "cannot read {flag} {}: {e}",
            path.display()
        ))
    })?;
    serde_json::from_str(&text).map_err(|e| {
        ErrorOutcome::from_anyhow(&anyhow::anyhow!(
            "{flag} {} is not a sync conflict log: {e}",
            path.display()
        ))
    })
}

/* ------------------------- D28: local-only team surface -------------------- */
//
// The hidden `team` verb answers only about this machine. It deliberately
// reads no account, no organization, no seat count and no cloud endpoint:
// before M2 + M5 + M8 there is no shared team memory to show, and a screen
// that implies one is a promise the product cannot keep. Every string here
// carries the literal "on this machine" so a screenshot, a log line or a JSON
// reader cannot mistake it for a remote view.

const LOCAL_QUALIFIER: &str = "on this machine";

/// `mn team namespace` — vault namespaces that are files on this machine.
fn local_team_namespace(ctx: &AppContext) -> anyhow::Result<Outcome> {
    let dir = ctx
        .vault_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    let mut names: Vec<(String, String)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            let name = if file == "vault.db" {
                Some("default".to_string())
            } else {
                file.strip_prefix("vault-")
                    .and_then(|rest| rest.strip_suffix(".db"))
                    .map(str::to_string)
            };
            if let Some(name) = name {
                names.push((name, file));
            }
        }
    }
    names.sort_by(|a, b| a.0.cmp(&b.0));

    let mut text = String::from("Local namespaces on this machine\n");
    text.push_str("--------------------------------\n");
    if names.is_empty() {
        text.push_str("  No vault namespaces are recorded on this machine yet.\n");
    } else {
        for (name, file) in &names {
            text.push_str(&format!("  {name}  ({file})\n"));
        }
    }
    text.push_str(&format!(
        "\nCurrent namespace on this machine: {}\n",
        ctx.namespace
    ));
    text.push_str("Namespaces are local vault files on this machine only.\n");

    let data = json!({
        "scope": "local_only",
        "qualifier": LOCAL_QUALIFIER,
        "namespaces": names.iter().map(|(name, file)| json!({
            "name": name,
            "file": file,
        })).collect::<Vec<serde_json::Value>>(),
        "current": ctx.namespace,
    });
    Ok(Outcome::new("team.namespace", text, data))
}

/// `mn team inbox` — review proposals in the local coordination records.
fn local_team_inbox(ctx: &AppContext) -> anyhow::Result<Outcome> {
    use rusqlite::OpenFlags;

    let path = ctx.coord_path();
    let mut proposals: Vec<serde_json::Value> = Vec::new();
    if path.exists()
        && let Ok(conn) =
            rusqlite::Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        && let Ok(mut stmt) = conn.prepare(
            "SELECT id, from_session, to_session, body FROM coord_messages ORDER BY created_at DESC LIMIT 50",
        )
        && let Ok(rows) = stmt.query_map([], |row| {
            Ok(json!({
                "id": row.get::<_, i64>(0)?,
                "from": row.get::<_, String>(1)?,
                "to": row.get::<_, Option<String>>(2)?,
                "body": row.get::<_, String>(3)?,
            }))
        })
    {
        for row in rows.flatten() {
            let body = row["body"].as_str().unwrap_or("").to_lowercase();
            if body.contains("review") || body.contains("proposal") {
                proposals.push(row);
            }
        }
    }

    let mut text = String::from("Local proposal review inbox on this machine\n");
    text.push_str("--------------------------------------------\n");
    if proposals.is_empty() {
        text.push_str("  No review proposals are recorded on this machine.\n");
    } else {
        for proposal in &proposals {
            text.push_str(&format!(
                "  #{} from {}: {}\n",
                proposal["id"], proposal["from"], proposal["body"]
            ));
        }
    }
    text.push_str("Proposals here are local coordination records on this machine only.\n");

    let data = json!({
        "scope": "local_only",
        "qualifier": LOCAL_QUALIFIER,
        "proposals": proposals,
        "count": proposals.len(),
    });
    Ok(Outcome::new("team.inbox", text, data))
}

/// `mn team attribution` — who recorded the beliefs in the local vault.
fn local_team_attribution(ctx: &AppContext) -> anyhow::Result<Outcome> {
    let mut authors: Vec<String> = Vec::new();
    if ctx.vault_path.exists()
        && let Ok(engine) = crate::vault::open_existing(ctx)
    {
        let now = crate::session::now_ms();
        if let Ok(entities) = engine.entities_as_of(now) {
            for entity in entities {
                if let Ok(facts) =
                    memnoth_engine::vault_history::current_facts(&engine, entity.id, now)
                {
                    for fact in facts {
                        if let Some(author) = fact["author"].as_str()
                            && !author.trim().is_empty()
                            && !authors.iter().any(|known| known.as_str() == author)
                        {
                            authors.push(author.to_string());
                        }
                    }
                }
            }
        }
    }
    authors.sort();

    let mut text = String::from("Local attribution on this machine\n");
    text.push_str("---------------------------------\n");
    if authors.is_empty() {
        text.push_str("  No authors are recorded on this machine yet.\n");
    } else {
        for author in &authors {
            text.push_str(&format!("  {author}\n"));
        }
    }
    text.push_str("Attribution is recorded by the local vault on this machine only.\n");

    let data = json!({
        "scope": "local_only",
        "qualifier": LOCAL_QUALIFIER,
        "authors": authors,
    });
    Ok(Outcome::new("team.attribution", text, data))
}

/// `mn team memory` — the honest state: no team memory before two machines.
fn local_team_memory(_ctx: &AppContext) -> anyhow::Result<Outcome> {
    let text = "\
Team memory on this machine
---------------------------
Team memory requires two-machine restore; not available on this machine.
Local vault files stay on this machine. Nothing is shared from this machine.
";
    let data = json!({
        "scope": "local_only",
        "qualifier": LOCAL_QUALIFIER,
        "status": "not_available",
        "reason": "requires two-machine restore",
    });
    Ok(Outcome::new("team.memory", text, data))
}

/// `mn team` with no subcommand — the four local screens in one answer.
fn local_team_status(ctx: &AppContext) -> anyhow::Result<Outcome> {
    let sections = [
        local_team_namespace(ctx)?,
        local_team_inbox(ctx)?,
        local_team_attribution(ctx)?,
        local_team_memory(ctx)?,
    ];
    let mut text =
        String::from("Local team surface on this machine\n==================================\n");
    for section in &sections {
        text.push('\n');
        text.push_str(&section.text);
    }
    let data = json!({
        "scope": "local_only",
        "qualifier": LOCAL_QUALIFIER,
        "sections": sections.iter().map(|section| json!({
            "command": section.command,
            "data": section.data,
        })).collect::<Vec<serde_json::Value>>(),
    });
    Ok(Outcome::new("team.status", text, data))
}

/// The one-line skill summary the session shows when a `/skill` line is wrong.
///
/// It lives beside the dispatcher because this is the function that turns a
/// skill command into an answer; the TUI quotes it rather than keeping a second
/// copy that could drift.
pub const SKILL_USAGE: &str =
    "usage: /skill add <path> | list | remove <name> | run <name> [args] | edit <name>";

/// A `--profile` value, or the reason it is not one.
///
/// A typo must fail *here*, before a server is spawned or a client's config is
/// written: silently treating `codde` as "no profile" registered the default
/// surface and told the caller nothing.
fn mcp_profile(profile: &Option<String>) -> Result<Option<Profile>, ErrorOutcome> {
    match profile {
        None => Ok(None),
        Some(name) => match Profile::from_name(name) {
            Some(profile) => Ok(Some(profile)),
            None => Err(ErrorOutcome::new(
                crate::output::ExitCode::Usage,
                format!("unknown tool profile: {name}"),
            )
            .with_fix("use micro, memory, coord, code, full or agent")),
        },
    }
}

/// Parse a profile name, naming the valid set on a typo.
pub fn parse_profile(name: &str) -> anyhow::Result<Profile> {
    Profile::from_name(name).ok_or_else(|| {
        anyhow::anyhow!(
            "Unknown profile '{}'. Valid: micro, memory, coord, code, full, agent",
            name
        )
    })
}

// Wave-6 gate cores are std-only and define their own JSON-shaped `Value`.
// Each dispatch arm converts a `serde_json::Value` into that shape and reads
// the receipt back through the core's canonical `to_json_string`.

/// Convert parsed JSON into the charter-gate core's own `Value`.
fn charter_gate_value_from_serde(value: &serde_json::Value) -> Result<crate::charter_gate::Value> {
    use crate::charter_gate::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(
            number
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("charter-gate numbers must be unsigned integers"))?,
        ),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(charter_gate_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), charter_gate_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Convert parsed JSON into the toll-refusal core's own `Value`.
fn toll_refusal_value_from_serde(value: &serde_json::Value) -> Result<crate::toll_refusal::Value> {
    use crate::toll_refusal::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => V::Num(
            number
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("toll-refusal numbers must be unsigned integers"))?,
        ),
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(toll_refusal_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), toll_refusal_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Convert parsed JSON into the pack-closings core's own `Value`.
fn pack_closings_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::pack_closings::Value> {
    use crate::pack_closings::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("pack-closings numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(pack_closings_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), pack_closings_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Convert parsed JSON into the pilot-receipts core's own `Value`.
fn pilot_receipts_value_from_serde(
    value: &serde_json::Value,
) -> Result<crate::pilot_receipts::Value> {
    use crate::pilot_receipts::Value as V;
    Ok(match value {
        serde_json::Value::Null => V::Null,
        serde_json::Value::Bool(flag) => V::Bool(*flag),
        serde_json::Value::Number(number) => {
            V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("pilot-receipts numbers must be unsigned integers")
            })?)
        }
        serde_json::Value::String(text) => V::Str(text.clone()),
        serde_json::Value::Array(items) => V::Arr(
            items
                .iter()
                .map(pilot_receipts_value_from_serde)
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_json::Value::Object(fields) => V::Obj(
            fields
                .iter()
                .map(|(name, item)| Ok((name.clone(), pilot_receipts_value_from_serde(item)?)))
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}

/// Run one approval-tiers-core request and return its receipt as JSON (F109).
fn approval_tiers_core_run(input: &str) -> Result<serde_json::Value> {
    fn from_serde(value: &serde_json::Value) -> Result<crate::approval_tiers_core::Value> {
        use crate::approval_tiers_core::Value as V;
        Ok(match value {
            serde_json::Value::Null => V::Null,
            serde_json::Value::Bool(flag) => V::Bool(*flag),
            serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("approval-tiers-core numbers must be unsigned integers")
            })?),
            serde_json::Value::String(text) => V::Str(text.clone()),
            serde_json::Value::Array(items) => {
                V::Arr(items.iter().map(from_serde).collect::<Result<Vec<_>>>()?)
            }
            serde_json::Value::Object(fields) => V::Obj(
                fields
                    .iter()
                    .map(|(name, item)| Ok((name.clone(), from_serde(item)?)))
                    .collect::<Result<Vec<_>>>()?,
            ),
        })
    }
    fn to_serde(value: &crate::approval_tiers_core::Value) -> serde_json::Value {
        use crate::approval_tiers_core::Value as V;
        match value {
            V::Null => serde_json::Value::Null,
            V::Bool(flag) => serde_json::Value::Bool(*flag),
            V::Num(number) => json!(*number),
            V::Str(text) => serde_json::Value::String(text.clone()),
            V::Arr(items) => serde_json::Value::Array(items.iter().map(to_serde).collect()),
            V::Obj(fields) => serde_json::Value::Object(
                fields
                    .iter()
                    .map(|(name, item)| (name.clone(), to_serde(item)))
                    .collect(),
            ),
        }
    }
    let value: serde_json::Value = serde_json::from_str(input)
        .context("invalid approval-tiers-core arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::approval_tiers_core::run(&from_serde(&value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(to_serde(&receipt))
}

/// Run one oauth-grant-core request and return its receipt as JSON (F112).
fn oauth_grant_core_run(input: &str) -> Result<serde_json::Value> {
    fn from_serde(value: &serde_json::Value) -> Result<crate::oauth_grant_core::Value> {
        use crate::oauth_grant_core::Value as V;
        Ok(match value {
            serde_json::Value::Null => V::Null,
            serde_json::Value::Bool(flag) => V::Bool(*flag),
            serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("oauth-grant-core numbers must be unsigned integers")
            })?),
            serde_json::Value::String(text) => V::Str(text.clone()),
            serde_json::Value::Array(items) => {
                V::Arr(items.iter().map(from_serde).collect::<Result<Vec<_>>>()?)
            }
            serde_json::Value::Object(fields) => V::Obj(
                fields
                    .iter()
                    .map(|(name, item)| Ok((name.clone(), from_serde(item)?)))
                    .collect::<Result<Vec<_>>>()?,
            ),
        })
    }
    fn to_serde(value: &crate::oauth_grant_core::Value) -> serde_json::Value {
        use crate::oauth_grant_core::Value as V;
        match value {
            V::Null => serde_json::Value::Null,
            V::Bool(flag) => serde_json::Value::Bool(*flag),
            V::Num(number) => json!(*number),
            V::Str(text) => serde_json::Value::String(text.clone()),
            V::Arr(items) => serde_json::Value::Array(items.iter().map(to_serde).collect()),
            V::Obj(fields) => serde_json::Value::Object(
                fields
                    .iter()
                    .map(|(name, item)| (name.clone(), to_serde(item)))
                    .collect(),
            ),
        }
    }
    let value: serde_json::Value = serde_json::from_str(input)
        .context("invalid oauth-grant-core arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::oauth_grant_core::run(&from_serde(&value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(to_serde(&receipt))
}

/// Run one hook-scrub-core request and return its receipt as JSON (F114).
fn hook_scrub_core_run(input: &str) -> Result<serde_json::Value> {
    fn from_serde(value: &serde_json::Value) -> Result<crate::hook_scrub_core::Value> {
        use crate::hook_scrub_core::Value as V;
        Ok(match value {
            serde_json::Value::Null => V::Null,
            serde_json::Value::Bool(flag) => V::Bool(*flag),
            serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("hook-scrub-core numbers must be unsigned integers")
            })?),
            serde_json::Value::String(text) => V::Str(text.clone()),
            serde_json::Value::Array(items) => {
                V::Arr(items.iter().map(from_serde).collect::<Result<Vec<_>>>()?)
            }
            serde_json::Value::Object(fields) => V::Obj(
                fields
                    .iter()
                    .map(|(name, item)| Ok((name.clone(), from_serde(item)?)))
                    .collect::<Result<Vec<_>>>()?,
            ),
        })
    }
    fn to_serde(value: &crate::hook_scrub_core::Value) -> serde_json::Value {
        use crate::hook_scrub_core::Value as V;
        match value {
            V::Null => serde_json::Value::Null,
            V::Bool(flag) => serde_json::Value::Bool(*flag),
            V::Num(number) => json!(*number),
            V::Str(text) => serde_json::Value::String(text.clone()),
            V::Arr(items) => serde_json::Value::Array(items.iter().map(to_serde).collect()),
            V::Obj(fields) => serde_json::Value::Object(
                fields
                    .iter()
                    .map(|(name, item)| (name.clone(), to_serde(item)))
                    .collect(),
            ),
        }
    }
    let value: serde_json::Value = serde_json::from_str(input)
        .context("invalid hook-scrub-core arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::hook_scrub_core::run(&from_serde(&value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(to_serde(&receipt))
}

/// Run one profile-caps-core request and return its receipt as JSON (F116).
fn profile_caps_core_run(input: &str) -> Result<serde_json::Value> {
    fn from_serde(value: &serde_json::Value) -> Result<crate::profile_caps_core::Value> {
        use crate::profile_caps_core::Value as V;
        Ok(match value {
            serde_json::Value::Null => V::Null,
            serde_json::Value::Bool(flag) => V::Bool(*flag),
            serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
                anyhow::anyhow!("profile-caps-core numbers must be unsigned integers")
            })?),
            serde_json::Value::String(text) => V::Str(text.clone()),
            serde_json::Value::Array(items) => {
                V::Arr(items.iter().map(from_serde).collect::<Result<Vec<_>>>()?)
            }
            serde_json::Value::Object(fields) => V::Obj(
                fields
                    .iter()
                    .map(|(name, item)| Ok((name.clone(), from_serde(item)?)))
                    .collect::<Result<Vec<_>>>()?,
            ),
        })
    }
    fn to_serde(value: &crate::profile_caps_core::Value) -> serde_json::Value {
        use crate::profile_caps_core::Value as V;
        match value {
            V::Null => serde_json::Value::Null,
            V::Bool(flag) => serde_json::Value::Bool(*flag),
            V::Num(number) => json!(*number),
            V::Str(text) => serde_json::Value::String(text.clone()),
            V::Arr(items) => serde_json::Value::Array(items.iter().map(to_serde).collect()),
            V::Obj(fields) => serde_json::Value::Object(
                fields
                    .iter()
                    .map(|(name, item)| (name.clone(), to_serde(item)))
                    .collect(),
            ),
        }
    }
    let value: serde_json::Value = serde_json::from_str(input)
        .context("invalid profile-caps-core arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::profile_caps_core::run(&from_serde(&value)?)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(to_serde(&receipt))
}

// Wave-6 P0-05..P0-08 kernels are std-only and define their own JSON-shaped
// `Value`. Convert `serde_json::Value` into that shape at the edge, run the
// checker, and read the receipt back field by field with no second source.
macro_rules! p0_receipt_value_bridge {
    ($module:ident, $from:ident, $to:ident) => {
        fn $from(value: &serde_json::Value) -> Result<crate::$module::Value> {
            use crate::$module::Value as V;
            Ok(match value {
                serde_json::Value::Null => V::Null,
                serde_json::Value::Bool(flag) => V::Bool(*flag),
                serde_json::Value::Number(number) => V::Num(number.as_u64().ok_or_else(|| {
                    anyhow::anyhow!(concat!(
                        stringify!($module),
                        " numbers must be unsigned integers"
                    ))
                })?),
                serde_json::Value::String(text) => V::Str(text.clone()),
                serde_json::Value::Array(items) => {
                    V::Arr(items.iter().map($from).collect::<Result<Vec<_>>>()?)
                }
                serde_json::Value::Object(fields) => V::Obj(
                    fields
                        .iter()
                        .map(|(name, item)| Ok((name.clone(), $from(item)?)))
                        .collect::<Result<Vec<_>>>()?,
                ),
            })
        }
        fn $to(value: &crate::$module::Value) -> serde_json::Value {
            use crate::$module::Value as V;
            match value {
                V::Null => serde_json::Value::Null,
                V::Bool(flag) => serde_json::Value::Bool(*flag),
                V::Num(number) => json!(*number),
                V::Str(text) => serde_json::Value::String(text.clone()),
                V::Arr(items) => serde_json::Value::Array(items.iter().map($to).collect()),
                V::Obj(fields) => serde_json::Value::Object(
                    fields
                        .iter()
                        .map(|(name, item)| (name.clone(), $to(item)))
                        .collect(),
                ),
            }
        }
    };
}

p0_receipt_value_bridge!(
    device_approval_receipt,
    device_approval_receipt_value_from_serde,
    device_approval_receipt_value_to_serde
);
p0_receipt_value_bridge!(
    credential_confinement_receipt,
    credential_confinement_receipt_value_from_serde,
    credential_confinement_receipt_value_to_serde
);
p0_receipt_value_bridge!(
    scim_org_scope_receipt,
    scim_org_scope_receipt_value_from_serde,
    scim_org_scope_receipt_value_to_serde
);
p0_receipt_value_bridge!(
    session_pk_receipt,
    session_pk_receipt_value_from_serde,
    session_pk_receipt_value_to_serde
);
// Wave-6 P0-10..P0-12 and P0-16 kernels are std-only too: the same edge bridge
// converts serde JSON into their local `Value` and back, with no second source.
p0_receipt_value_bridge!(
    paid_window_receipt,
    paid_window_receipt_value_from_serde,
    paid_window_receipt_value_to_serde
);
p0_receipt_value_bridge!(
    audit_dual_write_receipt,
    audit_dual_write_receipt_value_from_serde,
    audit_dual_write_receipt_value_to_serde
);
p0_receipt_value_bridge!(
    money_leak_receipt,
    money_leak_receipt_value_from_serde,
    money_leak_receipt_value_to_serde
);
p0_receipt_value_bridge!(
    erasure_receipt,
    erasure_receipt_value_from_serde,
    erasure_receipt_value_to_serde
);
// Wave-6 F171 is a std-only kernel with its own JSON-shaped `Value`; the same
// edge bridge converts serde JSON into that shape and back, with no second source.
p0_receipt_value_bridge!(
    host_fixture_gate,
    host_fixture_gate_value_from_serde,
    host_fixture_gate_value_to_serde
);

/// `mn device-approval-receipt '<json>'` — grade one approval description.
/// The checker reads supplied evidence only: it approves no device, mints no
/// credential and proves no gate passed.
fn run_device_approval_receipt(
    args: &crate::cli::DeviceApprovalReceiptArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid device-approval-receipt arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = device_approval_receipt_value_from_serde(&value)
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::device_approval_receipt::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data = device_approval_receipt_value_to_serde(&receipt);
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("device-approval-receipt", text, data))
}

/// `mn credential-confinement-receipt '<json>'` — grade caller-supplied lanes
/// against one credential. No principal is resolved and no request is served.
fn run_credential_confinement_receipt(
    args: &crate::cli::CredentialConfinementReceiptArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid credential-confinement-receipt arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = credential_confinement_receipt_value_from_serde(&value)
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::credential_confinement_receipt::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data = credential_confinement_receipt_value_to_serde(&receipt);
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("credential-confinement-receipt", text, data))
}

/// `mn scim-org-scope-receipt '<json>'` — grade caller-supplied token rows and
/// org ids for one operation. No token is verified and no directory is read.
fn run_scim_org_scope_receipt(
    args: &crate::cli::ScimOrgScopeReceiptArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid scim-org-scope-receipt arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = scim_org_scope_receipt_value_from_serde(&value)
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::scim_org_scope_receipt::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data = scim_org_scope_receipt_value_to_serde(&receipt);
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("scim-org-scope-receipt", text, data))
}

/// `mn session-pk-receipt '<json>'` — grade caller-supplied stored rows and one
/// report. Nothing is persisted and no migration runs.
fn run_session_pk_receipt(
    args: &crate::cli::SessionPkReceiptArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid session-pk-receipt arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local =
        session_pk_receipt_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::session_pk_receipt::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data = session_pk_receipt_value_to_serde(&receipt);
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("session-pk-receipt", text, data))
}

/// `mn paid-window-receipt '<json>'` — grade one caller-supplied mandate and
/// action. It freezes unpaid writes and floors seats in the receipt only: it
/// moves no money, is not cloud enforcement and proves no gate passed.
fn run_paid_window_receipt(
    args: &crate::cli::PaidWindowReceiptArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid paid-window-receipt arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local =
        paid_window_receipt_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::paid_window_receipt::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data = paid_window_receipt_value_to_serde(&receipt);
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("paid-window-receipt", text, data))
}

/// `mn audit-dual-write-receipt '<json>'` — grade caller-supplied mutation
/// lanes. It writes no audit row and reaches no sink; the receipt is a checker
/// over supplied evidence, not cloud enforcement or proof a gate passed.
fn run_audit_dual_write_receipt(
    args: &crate::cli::AuditDualWriteReceiptArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid audit-dual-write-receipt arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local = audit_dual_write_receipt_value_from_serde(&value)
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::audit_dual_write_receipt::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data = audit_dual_write_receipt_value_to_serde(&receipt);
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("audit-dual-write-receipt", text, data))
}

/// `mn money-leak-receipt '<json>'` — grade caller-supplied ledger events by
/// idempotency and floor. It grants no balance and debits no wallet; the
/// receipt is a checker over supplied evidence, not cloud enforcement or proof
/// a gate passed.
fn run_money_leak_receipt(
    args: &crate::cli::MoneyLeakReceiptArgs,
) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid money-leak-receipt arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local =
        money_leak_receipt_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::money_leak_receipt::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data = money_leak_receipt_value_to_serde(&receipt);
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("money-leak-receipt", text, data))
}

/// `mn erasure-receipt '<json>'` — grade one caller-supplied purge plan against
/// the erasure-honesty rule. It erases and retains nothing; the receipt is a
/// checker over supplied evidence, not cloud enforcement or proof a gate passed.
fn run_erasure_receipt(args: &crate::cli::ErasureReceiptArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid erasure-receipt arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local =
        erasure_receipt_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::erasure_receipt::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data = erasure_receipt_value_to_serde(&receipt);
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("erasure-receipt", text, data))
}

/// `mn host-fixture-gate '<json>'` — grade caller-supplied host fixtures by
/// distinct-host, dated-evidence and count rules. This is a bounded admissibility
/// checker over supplied fixtures, NOT the full multi-host pilot proof: it runs
/// no host, opens no socket and reads no repository or index.
fn run_host_fixture_gate(args: &crate::cli::HostFixtureGateArgs) -> Result<Outcome, ErrorOutcome> {
    let value: serde_json::Value = serde_json::from_str(&args.input)
        .context("invalid host-fixture-gate arguments")
        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let local =
        host_fixture_gate_value_from_serde(&value).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
    let receipt = crate::host_fixture_gate::run(&local)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::anyhow!("{e}")))?;
    let data = host_fixture_gate_value_to_serde(&receipt);
    let text = serde_json::to_string_pretty(&data)
        .map_err(|e| ErrorOutcome::from_anyhow(&anyhow::Error::from(e)))?;
    Ok(Outcome::new("host-fixture-gate", text, data))
}
