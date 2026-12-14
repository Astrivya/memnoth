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
            McpCommand::Test {
                tool,
                profile,
                allow_writes,
                upload,
            } => {
                let profile_opt = mcp_profile(profile)?;
                let report = mcp::test(ctx, tool.as_deref(), profile_opt, *allow_writes)
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let mut text = mcp::render_test(&report);
                let mut data = serde_json::to_value(&report)
                    .context("serialize mcp test report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                if *upload {
                    let receipt = mcp::upload_receipt(ctx, &report)
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                    text.push_str("  receipt    uploaded\n");
                    if let Some(object) = data.as_object_mut() {
                        object.insert("receipt".to_string(), serde_json::json!(receipt));
                    }
                }
                let mut outcome = Outcome::new("mcp.test", text, data);
                // A test that prints `failed` and still exits 0 cannot gate a
                // script or a CI step.
                if !report.tools_list_ok || !report.call_ok {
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
            config.ui.get_or_insert_with(Default::default).theme = Some(theme.as_str().to_string());
            config
                .save(&ctx.config_path)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
            Ok(Outcome::new(
                "set-theme",
                format!(
                    "Theme set to {}.\nNext: `mn session` to see it.",
                    theme.as_str()
                ),
                serde_json::json!({
                    "theme": theme.as_str(),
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
            use clap::CommandFactory;

            let mut root = crate::cli::Cli::command();
            let text = if args.all {
                let registry = memnoth_command::build_p0_registry().build();
                let mut rows: Vec<(String, bool, String)> = registry
                    .all()
                    .map(|spec| {
                        (
                            spec.cli_path.join(" "),
                            spec.slash.hidden,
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
            let data = crate::evidence_links_verb::run(&args)
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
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
            let mut run_args = crate::retrieval_experiments_verb::RetrievalArgs::default();
            run_args.arm = args.arm.clone();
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
    }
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
fn exit_ramp_run(args: &crate::cli::ExitRampArgs) -> Result<Outcome> {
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
