use anyhow::{Context, Result};
use memnoth_capability::Profile;
use memnoth_skills::{SkillCommand as SkillsSkillCommand, execute_skill_command};

use crate::auth::{auth_status, login, logout, whoami};
use crate::cli::{
    AuthCommand, ConnectCommand, ContextCommand, KgCommand, McpCommand, McpProfileCommand,
    SkillCommand, TeamLocalCommand, TeamsCommand, VaultCommand, Verb,
};
use crate::completion::{install, parse_shell, render_completions, uninstall};
use crate::context::AppContext;
use crate::output::{ErrorOutcome, ExitCode, Outcome, confirm, prompt_line};
use serde_json::json;

use crate::{
    acp, agents, audit_cmd, automation, bench, billing, budget, cloud, config_cmd, connect, demo,
    docs, doctor, extension, feedback, keys, kg, mcp, open, org, projects, receipt, sandbox, serve,
    session_cmd, setup, team, teams, telemetry, trust, update_cmd, vault, watch, worktree,
};

// HA-05/HA-12/HA-29 cores are std-only and define their own JSON `Value`
// with an i64 number variant. Each dispatch arm converts a serde_json::Value
// into that shape and reads the receipt back through `to_json_string`.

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
            VaultCommand::Init { local } => {
                if *local {
                    vault::init_local(ctx)
                } else {
                    vault::init(ctx)
                }
            }
            VaultCommand::Status => vault::status(ctx),
            VaultCommand::Sync {
                project,
                team,
                dry_run,
            } => vault::sync_cloud_scoped_with_options(
                ctx,
                project.as_deref(),
                team.as_deref(),
                *dry_run,
            ),
            VaultCommand::Invariants { json } => vault::invariants(ctx, *json),
            VaultCommand::AsOf {
                at,
                knew,
                name,
                limit,
            } => vault::asof(ctx, at.as_deref(), knew.as_deref(), name.as_deref(), *limit),
            VaultCommand::History { name } => vault::history(ctx, name),
            VaultCommand::Affected { name, terms, limit } => {
                vault::affected::run(ctx, name, terms, *limit)
            }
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
            KgCommand::Index {
                full,
                no_embed,
                brief,
            } => {
                if let Some(brief) = brief.as_deref() {
                    crate::design_brief::store(ctx, brief).map_err(ErrorOutcome::usage)?;
                }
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
                        host: None,
                        phone: false,
                        allow_prompts: false,
                        yes: false,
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
                no_watch,
                yes,
                interval,
                json,
            } => {
                ensure_mcp_signed_in(ctx).map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let interactive =
                    std::io::IsTerminal::is_terminal(&std::io::stdin()) && !*json && !ctx.json;
                let mut raw_code = code.clone();
                if raw_code.is_none() && interactive {
                    eprintln!("Pair this computer with Memnoth Cloud");
                    eprintln!(
                        "  No inbound ports are opened; this computer connects outbound over HTTPS."
                    );
                    let pasted = prompt_line(
                        "Paste a pairing code or link from your phone or console (leave blank to register directly): ",
                    )?;
                    if !pasted.is_empty() {
                        raw_code = Some(pasted);
                    }
                }
                let parsed_code = match raw_code.as_deref() {
                    Some(raw) => Some(
                        mcp::parse_connect_code(raw).map_err(|e| ErrorOutcome::from_anyhow(&e))?,
                    ),
                    None => None,
                };
                if interactive && !*yes {
                    let device_label = name
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .unwrap_or("this computer");
                    let project_label = project
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .unwrap_or("workspace default");
                    let watcher = if *no_watch {
                        "not started (--no-watch)".to_string()
                    } else if *foreground {
                        "runs in this terminal (foreground)".to_string()
                    } else {
                        format!(
                            "starts in the background (polls every {}s)",
                            (*interval).max(1)
                        )
                    };
                    eprintln!("Pairing summary:");
                    eprintln!("  device:    {device_label}");
                    if let Some(code) = parsed_code.as_deref() {
                        eprintln!("  code:      {code}");
                    }
                    eprintln!("  project:   {project_label}");
                    eprintln!("  companion: {watcher}");
                    if !confirm("Pair this computer and continue?", *yes)? {
                        return Ok(Outcome::new(
                            "mcp.connect",
                            "Cancelled; this computer was not paired.",
                            json!({ "cancelled": true }),
                        ));
                    }
                }
                let device = mcp::pair_device(
                    ctx,
                    parsed_code.as_deref(),
                    name.as_deref(),
                    project.as_deref(),
                )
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
                if !*foreground && !*no_watch {
                    let pid = mcp::spawn_companion(ctx, interval)
                        .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                    companion_pid = Some(pid);
                }
                let watch_started = !*no_watch;
                let device_name = device.device_name.clone();
                let mut text = format!("Connected this computer ({device_name}).");
                if *no_watch {
                    text.push_str(
                        "\n  Paired without starting the background companion. Run `memnoth mcp watch` or `memnoth mcp connect` when you want background syncing.",
                    );
                } else {
                    text.push_str(" Memnoth will finish setting up your agents and apply changes automatically.");
                }
                text.push_str(&format!("\n  device  {}", device.device_key));
                if let Some(project) = &device.project {
                    text.push_str(&format!("\n  project {project}"));
                }
                if let Some(pid) = companion_pid {
                    text.push_str(&format!(
                        "\n  companion running in the background (pid {pid})"
                    ));
                } else if *no_watch {
                    text.push_str("\n  companion not started (--no-watch)");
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
                    "no_watch": *no_watch,
                    "watch_started": watch_started,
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
            McpCommand::Token {
                project,
                team,
                json: _,
            } => {
                let report = mcp::token_with_context(ctx, project.as_deref(), team.as_deref())
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize mcp token report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                Ok(Outcome::new("mcp.token", mcp::render_token(&report), data))
            }
            McpCommand::Refresh {
                clients,
                project,
                team,
            } => {
                let report = mcp::refresh(
                    ctx,
                    mcp::RefreshOptions {
                        client_names: clients,
                        project: project.as_deref(),
                        team: team.as_deref(),
                        home: None,
                    },
                )
                .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let data = serde_json::to_value(&report)
                    .context("serialize mcp refresh report")
                    .map_err(|e| ErrorOutcome::from_anyhow(&e))?;
                let mut outcome = Outcome::new("mcp.refresh", mcp::render_refresh(&report), data);
                if report.failed > 0 {
                    outcome.exit_code = ExitCode::Unexpected as u8;
                }
                Ok(outcome)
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
                if !report.success {
                    let error = ErrorOutcome::new(
                        crate::output::ExitCode::Unexpected,
                        format!("mcp restart failed: {}", report.message),
                    );
                    return Err(if *force {
                        error
                    } else {
                        error.with_fix(
                            "try `memnoth mcp restart --force` to stop the recorded server",
                        )
                    });
                }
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
                let shell = parse_shell(&show_args.shell).ok_or_else(|| {
                    ErrorOutcome::usage(format!(
                        "unsupported shell {:?}; supported shells are bash, zsh, fish, powershell, elvish",
                        show_args.shell
                    ))
                    .with_fix("use --shell bash|zsh|fish|powershell|elvish")
                })?;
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
                let shell = match install_args.shell.as_deref() {
                    Some(value) => Some(parse_shell(value).ok_or_else(|| {
                        ErrorOutcome::usage(format!(
                            "unsupported shell {value:?}; supported shells are bash, zsh, fish, powershell, elvish"
                        ))
                        .with_fix("use --shell bash|zsh|fish|powershell|elvish")
                    })?),
                    None => None,
                };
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
                let shell = match uninstall_args.shell.as_deref() {
                    Some(value) => Some(parse_shell(value).ok_or_else(|| {
                        ErrorOutcome::usage(format!(
                            "unsupported shell {value:?}; supported shells are bash, zsh, fish, powershell, elvish"
                        ))
                        .with_fix("use --shell bash|zsh|fish|powershell|elvish")
                    })?),
                    None => None,
                };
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
        Verb::Handoff(args) => {
            if args.task.is_empty() {
                crate::tui::commands::handoff::run(
                    ctx,
                    args.path.as_deref().or(args.output.as_deref()),
                )
            } else {
                crate::context::handoff::packet(
                    ctx,
                    &args.task,
                    args.budget,
                    args.output.as_deref(),
                    ctx.json,
                )
            }
        }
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
        Verb::Plan(args) => crate::tui::commands::plan::run_args(ctx, args),
        Verb::Goal(args) => crate::tui::commands::goal::run(ctx, args.condition.as_deref()),
        Verb::Budget(args) => budget::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Trust(args) => trust::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Cd(args) => crate::cd::run(ctx, args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
        Verb::Pwd(_) => Ok(crate::cd::pwd(ctx)),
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
        Verb::ExitRamp(args) => exit_ramp_run(args).map_err(|e| ErrorOutcome::from_anyhow(&e)),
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
        Verb::Context(args) => match &args.action {
            ContextCommand::Search {
                query,
                scope,
                type_filter,
                as_of,
                limit,
            } => crate::context::unified::search(
                ctx,
                query,
                scope,
                type_filter.as_deref(),
                as_of.as_deref(),
                *limit,
                ctx.json,
            ),
            ContextCommand::Remember {
                kind,
                text,
                name,
                scope,
                confidence,
            } => crate::context::unified::remember(
                ctx,
                kind,
                text,
                name.as_deref(),
                Some(scope.as_str()),
                *confidence,
                ctx.json,
            ),
            ContextCommand::Explain {
                target,
                symbol,
                id,
                as_of,
            } => crate::context::unified::explain(
                ctx,
                target,
                symbol.as_deref(),
                *id,
                as_of.as_deref(),
                ctx.json,
            ),
            ContextCommand::Pack {
                task,
                budget,
                scope,
                type_filter,
                as_of,
                limit,
            } => crate::context::unified::pack(
                ctx,
                task,
                *budget,
                scope,
                type_filter.as_deref(),
                as_of.as_deref(),
                *limit,
                ctx.json,
            ),
            ContextCommand::Stale { name, scope, limit } => crate::context::unified::stale(
                ctx,
                name.as_deref(),
                scope.as_deref(),
                *limit,
                ctx.json,
            ),
            ContextCommand::Timeline { target, limit } => {
                crate::context::timeline::timeline(ctx, target, *limit, ctx.json)
            }
            ContextCommand::Diff { base, since_ms } => {
                crate::context::diff::diff(ctx, base.as_deref(), *since_ms, ctx.json)
            }
            ContextCommand::Distill { session, apply } => {
                crate::context::distill::distill(ctx, session.as_deref(), *apply, ctx.json)
            }
        },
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
        Verb::Watchdog(args) => run_watchdog(args),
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
        } // Wave-6 P0-01..P0-04 receipt kernels. Each is a CLI-side receipt
          // checker over caller-supplied evidence: it is not cloud enforcement
          // and not proof that any gate passed. A refusal is returned as a
          // receipt carrying its named reason, so a caller can read it.
          // Wave-6 P0-05..P0-08 receipt kernels. Each is a CLI-side checker over
          // caller-supplied evidence: not cloud enforcement, not proof a gate
          // passed. The local `Value` is converted at this edge and the receipt
          // is read back field by field, never from a second source.
          // Wave-6 P0-10..P0-12 and P0-16 receipt kernels. Each is a CLI-side
          // checker over caller-supplied evidence: not cloud enforcement and not
          // proof a gate passed. The std-only local `Value` is converted at this
          // edge and the receipt is read back from the kernel, not a second source.
          // Wave-6 F171 host-fixture gate: a bounded checker over caller-supplied
          // host fixtures, NOT the full multi-host pilot proof. It runs no host,
          // opens no socket and reads no repository or index; the std-only local
          // `Value` is converted at this edge and the receipt read from the kernel.
    }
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

// converts serde JSON into their local `Value` and back, with no second source.
// edge bridge converts serde JSON into that shape and back, with no second source.
