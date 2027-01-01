//! The temporal vault, through the engine's own semantics.
//!
//! Nothing here re-derives SQL: history and contradiction queries are the
//! engine's (`memnoth_engine::vault_history`, written for this delegation), and
//! every write goes through `add_entity` / `ingest_observation_idempotent`, so a
//! fact recorded from the CLI is the same row the MCP tools read.
//!
//! The three questions the vault exists to answer:
//!
//! * `asof` — what was believed at an instant, reconstructed from validity
//!   windows rather than from a mutable row.
//! * `history` — every version of one belief, with the reason it closed.
//! * `contradictions` — both sources kept, neither averaged into one answer
//!   that is true of neither.

use anyhow::{Context, Result, bail};
use memnoth_engine::{
    BeliefEvent, BeliefEventColumn, Entity, EntityKind, MemoryEngine, Relation, aliases_of,
    belief_events_where, merge_entities, normalize_instant, now_ms, vault_timeline,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::context::AppContext;
use crate::output::{
    ErrorOutcome, ExitCode, Outcome, ellipsize, human_bytes, human_count, parse_when, rfc3339,
};

pub mod affected;
/// Local derived-cache purge, called by `forget --purge-cache` after a
/// revocation. Declared here (rather than in `lib.rs`) so this slice stays
/// self-contained; the module source lives in `src/cache_purge.rs`.
#[path = "cache_purge.rs"]
pub mod cache_purge;

/// Observations a fact may be recorded as. An unknown kind is refused rather
/// than stored: `kind` is what the brain feed and reflection select on, so a
/// typo would write a row nothing ever reads.
const OBSERVATION_KINDS: [&str; 5] = ["fact", "decision", "lesson", "gotcha", "correction"];

/// Quote one shell argument when it contains spaces or shell metacharacters.
/// Simple names stay unquoted so hints stay readable.
pub(crate) fn shell_quote_arg(value: &str) -> String {
    if !value.is_empty()
        && value.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | '@' | '+')
        })
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// `--knew` filters entries by when the entity row was recorded as well as its
/// facts. `created_at` is the row's recording instant.
fn entity_recorded_at(engine: &MemoryEngine, entity_id: i64) -> Option<i64> {
    engine
        .connection()
        .query_row(
            "SELECT created_at FROM entities WHERE id = ?1",
            params![entity_id],
            |row| row.get::<_, i64>(0),
        )
        .ok()
}

/// Newest current fact text for an entry whose summary is empty, so an entry
/// saved by an MCP tool (which leaves the entity summary empty) still shows its
/// fact in recall and to the assistant.
fn recall_fallback_summary(engine: &MemoryEngine, entity_id: i64, instant: i64) -> Option<String> {
    let facts = memnoth_engine::vault_history::current_facts(engine, entity_id, instant).ok()?;
    facts.iter().rev().find_map(|fact| {
        fact.get("fact")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| {
                text.lines()
                    .next()
                    .unwrap_or(text)
                    .chars()
                    .take(120)
                    .collect()
            })
    })
}

/// Create or migrate the vault as part of starting a session.
///
/// The vault is local state, not a decision the person should have to make
/// before their first question. This is the startup path (`tui::run`): it
/// creates the file when it is missing and runs the engine's schema migrations
/// when it exists. It returns no report because startup has no place to print
/// one; the home row reads the file after this returns.
pub fn ensure(ctx: &AppContext) -> Result<()> {
    ctx.ensure_home()
        .with_context(|| format!("cannot create {}", ctx.home.display()))?;
    let engine = ctx.open_vault()?;
    // `open_vault` applies the schema. Reading stats proves the result is a
    // usable vault rather than a file that merely exists.
    engine
        .stats()
        .context("cannot read the vault after opening it")?;
    Ok(())
}

/// `memnoth vault init`.
pub fn init(ctx: &AppContext) -> Result<Outcome, ErrorOutcome> {
    init_at(ctx, false)
}

/// `memnoth vault init --local`.
///
/// Creates the vault under `<root>/.memnoth` and writes the opt-in marker, so
/// later commands in this workspace use it instead of `~/.memnoth/vault.db`.
/// The per-user vault is left untouched; this does not migrate data.
pub fn init_local(ctx: &AppContext) -> Result<Outcome, ErrorOutcome> {
    let local_vault =
        crate::context::project_local_vault_path(&ctx.root, &ctx.namespace).map_err(|e| {
            ErrorOutcome::new(
                ExitCode::Unexpected,
                "failed to resolve the project-local vault",
            )
            .with_cause(e.to_string())
            .with_fix("check that the workspace path is readable")
        })?;
    let home_default = memnoth_engine::vault_path(&ctx.home, &ctx.namespace).ok();
    let explicit_configured =
        ctx.config.vault.is_some() || std::env::var_os("MEMNOTH_VAULT").is_some();
    let already_local = ctx.vault_path == local_vault;
    let looks_default_home = home_default
        .as_ref()
        .is_some_and(|path| *path == ctx.vault_path);
    if !already_local && (explicit_configured || !looks_default_home) {
        return Err(ErrorOutcome::usage(
            "--local and an explicit vault path name two different vaults; pass one of them",
        )
        .with_fix("unset MEMNOTH_VAULT or the `vault` config key, or rerun without --local"));
    }

    let local_ctx = AppContext {
        vault_path: local_vault,
        ..ctx.clone()
    };
    let mut outcome = init_at(&local_ctx, true)?;
    let marker = crate::context::enable_project_local_vault(&ctx.root).map_err(|e| {
        ErrorOutcome::new(
            ExitCode::Unexpected,
            "failed to enable the project-local vault",
        )
        .with_cause(e.to_string())
        .with_fix("check permissions on the workspace .memnoth directory")
    })?;
    outcome.data["marker"] = json!(marker.display().to_string());
    outcome.data["gitignored"] = json!(ctx.root.join(".memnoth").join(".gitignore").is_file());
    outcome.text.push_str(&format!(
        "\n  marker     {}\n  scope      project-local (private to this workspace; .memnoth/.gitignore excludes it from git)",
        marker.display()
    ));
    Ok(outcome)
}

fn init_at(ctx: &AppContext, project_local: bool) -> Result<Outcome, ErrorOutcome> {
    ctx.ensure_home().map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to ensure home directory")
            .with_cause(e.to_string())
            .with_fix("check permissions on ~/.memnoth")
            .with_docs_url(crate::context::docs_url("vault/init"))
    })?;
    let engine = ctx.open_vault().map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(e.to_string())
            .with_fix("run `memnoth vault status` to check vault state")
            .with_docs_url(crate::context::docs_url("vault/init"))
    })?;
    let stats = engine.stats().map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to read vault stats")
            .with_cause(e.to_string())
            .with_fix("check vault integrity with `memnoth vault status`")
            .with_docs_url(crate::context::docs_url("vault/init"))
    })?;
    let bytes = std::fs::metadata(&ctx.vault_path)
        .map(|meta| meta.len())
        .unwrap_or(0);
    let real_path =
        crate::context::physical_path(&ctx.vault_path).unwrap_or_else(|| ctx.vault_path.clone());
    let aliased = crate::context::aliased_path(&ctx.vault_path);
    let scope = if project_local {
        "project-local"
    } else {
        "user"
    };

    let mut text = format!("vault ready\n  path       {}\n", ctx.vault_path.display());
    if let Some(real) = &aliased {
        text.push_str(&format!(
            "  real       {} (through a shortcut/junction)\n",
            real.display()
        ));
    }
    text.push_str(&format!(
        "  scope      {scope}\n  namespace  {}\n  entities   {}\n  relations  {}\n  facts      {}\n  bytes      {}\n\nRecord context with `memnoth vault remember <name> -- <fact>`, then ask what was\nbelieved at any instant with `memnoth vault asof --at <date>`.",
        ctx.namespace,
        stats.entities_current,
        stats.relations_current,
        stats.observations_total,
        human_bytes(bytes),
    ));

    Ok(Outcome::new(
        "vault.init",
        text,
        json!({
            "vault": ctx.vault_path.display().to_string(),
            "real_path": real_path.display().to_string(),
            "aliased": aliased.is_some(),
            "scope": scope,
            "namespace": ctx.namespace,
            "entities_current": stats.entities_current,
            "relations_current": stats.relations_current,
            "observations_total": stats.observations_total,
            "bytes": bytes,
            "next_commands": [
                "memnoth vault remember <entity> -- <fact>",
                "memnoth vault asof --at <date>",
                "memnoth vault status",
            ],
        }),
    ))
}

/// `memnoth vault status`.
///
/// Does not create the vault when it is missing: `status` is a question, and a
/// question that initialises the store answers a different one next time.
pub fn status(ctx: &AppContext) -> Result<Outcome, ErrorOutcome> {
    let exists = ctx.vault_path.exists();
    let bytes = std::fs::metadata(&ctx.vault_path)
        .map(|meta| meta.len())
        .unwrap_or(0);
    let namespaces = memnoth_engine::inspect_namespaces(&ctx.home).unwrap_or_default();

    let (stats, notes) = if exists {
        let engine = ctx.open_vault().map_err(|e| {
            ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
                .with_cause(e.to_string())
                .with_fix("run `memnoth vault init` to create the vault")
                .with_docs_url(crate::context::docs_url("vault/status"))
        })?;
        let stats = engine.stats().map_err(|e| {
            ErrorOutcome::new(ExitCode::Unexpected, "failed to read vault stats")
                .with_cause(e.to_string())
                .with_fix("check vault integrity")
                .with_docs_url(crate::context::docs_url("vault/status"))
        })?;
        let integrity = engine
            .integrity_check()
            .unwrap_or_else(|error| format!("unavailable ({error})"));
        let foreign = engine.foreign_key_violations().unwrap_or(0);
        (
            Some(stats),
            vec![
                ("integrity", integrity),
                ("fk_violations", foreign.to_string()),
            ],
        )
    } else {
        (None, vec![])
    };

    let real_path =
        crate::context::physical_path(&ctx.vault_path).unwrap_or_else(|| ctx.vault_path.clone());
    let aliased = crate::context::aliased_path(&ctx.vault_path);
    let scope = if ctx.project_local_vault() {
        "project-local"
    } else {
        "user"
    };
    let mut text = String::new();
    text.push_str("vault\n");
    text.push_str(&format!("  path        {}\n", ctx.vault_path.display()));
    if let Some(real) = &aliased {
        text.push_str(&format!(
            "  real        {} (through a shortcut/junction)\n",
            real.display()
        ));
    }
    text.push_str(&format!("  scope       {scope}\n"));
    text.push_str(&format!("  namespace   {}\n", ctx.namespace));
    text.push_str(&format!(
        "  state       {}\n",
        if exists {
            "initialised"
        } else {
            "missing — run `memnoth vault init`"
        }
    ));
    if let Some(stats) = &stats {
        text.push_str(&format!(
            "  entities    {} ({} total)\n",
            stats.entities_current, stats.entities_total
        ));
        text.push_str(&format!(
            "  relations   {} ({} total)\n",
            stats.relations_current, stats.relations_total
        ));
        text.push_str(&format!("  facts       {}\n", stats.observations_total));
        for (label, value) in &notes {
            text.push_str(&format!("  {label:<11} {value}\n"));
        }
    }
    text.push_str(&format!("  bytes       {}\n", human_bytes(bytes)));
    if namespaces.len() > 1 {
        text.push_str("\nnamespaces\n");
        for ns in &namespaces {
            text.push_str(&format!(
                "  {:<16} {:>8} entities  {:>10}  {}\n",
                ns.name,
                ns.entities_current
                    .map(|count| count.to_string())
                    .unwrap_or_else(|| "unreadable".into()),
                human_bytes(ns.bytes),
                ns.path,
            ));
        }
    }

    let next_commands = if exists {
        vec![
            "memnoth vault remember <entity> -- <fact>",
            "memnoth vault asof --at <date>",
            "memnoth vault history <entity>",
        ]
    } else {
        vec!["memnoth vault init"]
    };

    Ok(Outcome::new(
        "vault.status",
        text,
        json!({
            "vault": ctx.vault_path.display().to_string(),
            "real_path": real_path.display().to_string(),
            "aliased": aliased.is_some(),
            "scope": scope,
            "namespace": ctx.namespace,
            "initialised": exists,
            "bytes": bytes,
            "stats": stats.map(|stats| json!({
                "entities_current": stats.entities_current,
                "entities_total": stats.entities_total,
                "relations_current": stats.relations_current,
                "relations_total": stats.relations_total,
                "observations_total": stats.observations_total,
            })),
            "namespaces": namespaces.iter().map(|ns| json!({
                "name": ns.name,
                "path": ns.path,
                "entities_current": ns.entities_current,
                "bytes": ns.bytes,
            })).collect::<Vec<_>>(),
            "next_commands": next_commands,
        }),
    ))
}

/// `memnoth vault invariants` — the ten memory rules, proved read-only.
///
/// This is a gate, not a report. A violated rule or a proof that could not run
/// exits non-zero; a rule the current schema cannot express is printed as
/// `not_modelled` and never counted as a pass. The checker lives in the engine
/// (`memnoth_engine::store::invariants`) and touches no state: running it must
/// not change the vault it judges.
pub fn invariants(ctx: &AppContext, json_output: bool) -> Result<Outcome, ErrorOutcome> {
    use memnoth_engine::store::invariants::{InvariantStatus, check_invariants};

    let engine = open_for(ctx, "invariants")?;
    let report = check_invariants(engine.connection());

    fn word(status: InvariantStatus) -> &'static str {
        match status {
            InvariantStatus::Pass => "pass",
            InvariantStatus::Violation => "violation",
            InvariantStatus::NotModelled => "not_modelled",
        }
    }

    let mut text = String::from("vault invariants\n");
    for row in &report.rows {
        let count = row
            .affected_count
            .map(|n| format!(" ({n} affected)"))
            .unwrap_or_default();
        text.push_str(&format!(
            "  {:<6} {:<14} {}{}\n",
            row.id,
            word(row.status),
            row.title,
            count
        ));
    }
    let violations = report.violations();
    let not_modelled = report.not_modelled();
    text.push_str(&format!(
        "\n  violations {} · not_modelled {}\n",
        violations.len(),
        not_modelled.len()
    ));
    text.push_str(if report.has_violations() {
        "  gate: FAIL — a rule was violated or a proof could not run\n"
    } else {
        "  gate: pass\n"
    });

    let rows: Vec<Value> = report
        .rows
        .iter()
        .map(|row| {
            json!({
                "id": row.id,
                "title": row.title,
                "status": word(row.status),
                "evidence": row.evidence,
                "affected_count": row.affected_count,
            })
        })
        .collect();
    let data = json!({
        "schema": "mn-invariants/1",
        "vault": ctx.vault_path.display().to_string(),
        "rows": rows,
        "has_violations": report.has_violations(),
        "violations": violations.len(),
        "not_modelled": not_modelled.len(),
        "gate": if report.has_violations() { "fail" } else { "pass" },
    });

    let mut outcome = Outcome::new(
        "vault.invariants",
        if json_output {
            String::new()
        } else {
            text.trim_end().to_string()
        },
        data,
    );
    if report.has_violations() {
        outcome.exit_code = ExitCode::Unexpected as u8;
    }
    Ok(outcome)
}

/// `memnoth vault asof`.
pub fn asof(
    ctx: &AppContext,
    at: Option<&str>,
    knew: Option<&str>,
    name: Option<&str>,
    limit: usize,
) -> Result<Outcome, ErrorOutcome> {
    let mut instant = match at {
        Some(when) => parse_when(when).map_err(|e| {
            ErrorOutcome::new(ExitCode::Unexpected, format!("invalid --at value: {e}"))
                .with_cause("unrecognized date format")
                .with_fix("use RFC 3339 (2026-09-01T00:00:00Z), a date (2026-09-01), or epoch milliseconds")
                .with_docs_url(crate::context::docs_url("vault/asof"))
        })?,
        None => now_ms(),
    };
    let known = knew
        .map(|when| {
            parse_when(when).map_err(|e| {
                ErrorOutcome::new(ExitCode::Unexpected, format!("invalid --knew value: {e}"))
                    .with_cause("unrecognized date format")
                    .with_fix(
                        "use RFC 3339, a date, or epoch milliseconds — the same forms as --at",
                    )
                    .with_docs_url(crate::context::docs_url("vault/asof"))
            })
        })
        .transpose()?;
    // With only `--knew`, reconstruct what the vault knew at that instant: the
    // entity validity and its facts are both read at the knowledge boundary.
    if at.is_none()
        && let Some(known_ms) = known
    {
        instant = known_ms;
    }
    let engine = ctx.open_vault().map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(e.to_string())
            .with_fix("run `memnoth vault init` to create the vault")
            .with_docs_url(crate::context::docs_url("vault/asof"))
    })?;

    let mut asof_total = 0usize;
    let mut entities: Vec<Entity> = match name {
        Some(name) => {
            // Same lineage the MCP `vault_asof` uses. A correction writes its
            // `supersedes`/`superseded_by` stamps in metadata; finding only the
            // literal name stranded the caller on a closed generation (or
            // returned nothing after a rename) while the tool returned the
            // successor.
            let ids = memnoth_engine::vault_history::lineage_ids(&engine, name).map_err(|e| {
                ErrorOutcome::new(ExitCode::Unexpected, "failed to resolve belief lineage")
                    .with_cause(e.to_string())
                    .with_fix("check the entity name spelling")
                    .with_docs_url(crate::context::docs_url("vault/asof"))
            })?;
            let mut found = Vec::new();
            for id in ids {
                if let Some(entity) = engine.entity_at(id, instant).map_err(|e| {
                    ErrorOutcome::new(ExitCode::Unexpected, "failed to read entity history")
                        .with_cause(e.to_string())
                        .with_docs_url(crate::context::docs_url("vault/asof"))
                })? {
                    found.push(entity);
                }
            }
            found.sort_by_key(|entity| entity.valid_from);
            found
        }
        None => {
            let mut all = engine.entities_as_of(instant).map_err(|e| {
                ErrorOutcome::new(ExitCode::Unexpected, "failed to list entities")
                    .with_cause(e.to_string())
                    .with_fix("check vault integrity with `memnoth vault status`")
                    .with_docs_url(crate::context::docs_url("vault/asof"))
            })?;
            // Counted before the cut, because `count` was the truncated length
            // and so could never say that more existed — the one thing a reader
            // of a limited listing needs to know.
            asof_total = all.len();
            all.truncate(limit);
            all
        }
    };

    if let Some(known_ms) = known {
        entities.retain(|entity| {
            entity_recorded_at(&engine, entity.id).is_none_or(|recorded| recorded <= known_ms)
        });
    }
    if name.is_none() {
        asof_total = entities.len();
        entities.truncate(limit);
    }

    let mut facts = Vec::new();
    for entity in &entities {
        let rows = if let Some(known_ms) = known {
            // The second clock: what the vault had learned by `known_ms`, not
            // merely what was true at `instant`. Unrecorded facts are excluded
            // by the engine rather than guessed here.
            memnoth_engine::current_facts_known(&engine, entity.id, instant, known_ms)
                .map_err(|e| vault_failure("asof", "failed to read known facts", e))?
        } else {
            memnoth_engine::vault_history::current_facts(&engine, entity.id, instant).map_err(
                |e| {
                    ErrorOutcome::new(ExitCode::Unexpected, "failed to read observations")
                        .with_cause(e.to_string())
                        .with_fix("check vault integrity with `memnoth vault status`")
                        .with_docs_url(crate::context::docs_url("vault/asof"))
                },
            )?
        };
        for fact in rows {
            let valid_from = fact["valid_from"].as_i64().unwrap_or(0);
            facts.push(json!({
                "entity": entity.name,
                "entity_id": entity.id,
                "content": fact["fact"],
                "kind": fact["kind"],
                "confidence": fact["confidence"],
                "valid_from": valid_from,
                "valid_from_iso": rfc3339(valid_from),
                "recorded_at": fact["date"],
                "source": fact["source"],
                "provenance": {
                    "user": fact["author"],
                    "agent": fact["agent"],
                    "source": fact["source"],
                },
            }));
        }
    }

    let stamp = rfc3339(instant);
    let known_iso = known.map(rfc3339);
    let mut text = format!("as of {stamp}\n");
    if let Some(known_iso) = &known_iso {
        text.push_str(&format!("known by {known_iso}\n"));
    }
    let safe_name = name.map(shell_quote_arg);
    let next_commands = if entities.is_empty() {
        if let Some(name) = safe_name.as_deref() {
            text.push_str("  nothing was believed about this at that instant\n");
            text.push_str(&format!(
                "  (`memnoth vault history {name}` shows every version ever recorded)\n"
            ));
            vec![format!("memnoth vault history {name}")]
        } else {
            text.push_str("  nothing was believed at that instant\n");
            vec!["memnoth vault status".to_string()]
        }
    } else {
        for entity in &entities {
            text.push_str(&format!(
                "  {:<28} {:<9} {:.2}  {}\n",
                ellipsize(&entity.name, 28),
                entity.kind.as_str(),
                entity.confidence,
                entity
                    .summary
                    .as_deref()
                    .unwrap_or("")
                    .lines()
                    .next()
                    .unwrap_or(""),
            ));
        }
        // Only when the cut actually happened: a list that fits says nothing
        // about a limit the reader did not hit.
        if asof_total > entities.len() {
            text.push_str(&format!(
                "\n  showing {} of {} entities (raise --limit, or name one with --name)\n",
                entities.len(),
                asof_total
            ));
        }
        if !facts.is_empty() {
            text.push_str("\nfacts believed then\n");
            for fact in &facts {
                let content = fact["content"].as_str().unwrap_or_default();
                let kind = fact["kind"].as_str().unwrap_or("fact");
                text.push_str(&format!("  [{kind}] {}\n", ellipsize(content, 96)));
            }
        }
        let mut cmds = vec![
            "memnoth vault history <entity>".to_string(),
            "memnoth vault contradictions --name <entity>".to_string(),
        ];
        if let Some(name) = safe_name.as_deref() {
            cmds.push(format!("memnoth vault history {name}"));
        }
        cmds
    };

    Ok(Outcome::new(
        "vault.asof",
        text,
        json!({
            "at": instant,
            "at_iso": stamp,
            "knew": known,
            "knew_iso": known_iso,
            "name": name,
            "entities": entities.iter().map(entity_json).collect::<Vec<_>>(),
            "facts": facts,
            // `count` is what this answer contains; `total` is how many were
            // live then. Two numbers, because a capped list that reports only
            // its own length reads as the whole vault.
            "count": entities.len(),
            "total": asof_total.max(entities.len()),
            "truncated": asof_total > entities.len(),
            "next_commands": next_commands,
        }),
    ))
}

/// `memnoth vault history`.
pub fn history(ctx: &AppContext, name: &str) -> Result<Outcome, ErrorOutcome> {
    let engine = ctx.open_vault().map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(e.to_string())
            .with_fix("run `memnoth vault init` to create the vault")
            .with_docs_url(crate::context::docs_url("vault/history"))
    })?;
    let report = memnoth_engine::vault_history::vault_history(&engine, name).map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to read entity history")
            .with_cause(e.to_string())
            .with_fix("check the entity name spelling")
            .with_docs_url(crate::context::docs_url("vault/history"))
    })?;
    let versions = report["versions"].as_array().cloned().unwrap_or_default();
    // The facts in each version come from the engine's windowed `version_facts`
    // (valid_from < close, valid_to > open): an observation that belonged to a
    // *previous* generation must not be attached to this one just because it
    // shares the entity id. The engine already stamped `chain` with that overlap
    // — re-reading every row for the entity here was an unfiltered overwrite
    // that made two generations look like they believed the same facts.

    let mut text = format!("history of {name}\n");
    let next_commands = if versions.is_empty() {
        text.push_str("  no entity by that name has ever been recorded\n");
        vec![
            format!("memnoth vault recall {}", shell_quote_arg(name)),
            "memnoth vault status".to_string(),
        ]
    } else {
        for version in &versions {
            let from = version["valid_from"].as_i64().unwrap_or(0);
            let to = version["valid_to"].as_i64();
            let via = version["via"].as_str().unwrap_or("name");
            let window = match to {
                Some(to) => format!("{} → {}", rfc3339(from), rfc3339(to)),
                None => format!("{} → now", rfc3339(from)),
            };
            text.push_str(&format!(
                "  #{}  {:<42}  ({via})\n",
                version["entity_id"].as_i64().unwrap_or(0),
                window
            ));
            // Source/date/author chain: each observation that made up this
            // belief, with who recorded it and when. Absent when a version
            // carries no facts (e.g. a bare rename), which is why conditional.
            // `chain` is the engine's provenance-shaped projection: each fact
            // carries `fact`, `author`, `agent`, `date`, `source` and `unknown`.
            // A missing author is null (with "author" named in `unknown`), never
            // filled in with the agent or the OS user.
            if let Some(facts) = version.get("chain").and_then(Value::as_array) {
                for fact in facts {
                    let fact_text = fact["fact"].as_str().unwrap_or("unknown");
                    let source = fact["source"].as_str().unwrap_or("unknown");
                    let author = fact["author"].as_str().unwrap_or("unknown");
                    let date = fact["date"]
                        .as_i64()
                        .map(rfc3339)
                        .unwrap_or_else(|| rfc3339(from));
                    text.push_str(&format!(
                        "      fact:   {fact_text}\n      source: {source}\n      date:   {date}\n      author: {author}\n",
                    ));
                }
            }
            // The reason a window closed is the answer this verb exists to give,
            // and it was only in the JSON — so "why did this change?" printed a
            // list of dates. It is recorded on the journaled rows and absent on
            // a plain rename, which is why this is conditional rather than a
            // blank line under every version.
            if let Some(reason) = version["change_reason"].as_str() {
                text.push_str(&format!("      reason: {reason}\n"));
            }
        }
        vec![
            format!("memnoth vault asof --name {}", name),
            format!("memnoth vault contradictions --name {}", name),
        ]
    };

    Ok(Outcome::new(
        "vault.history",
        text,
        json!({
            "name": name,
            "versions": versions,
            "unattributed_facts": report["unattributed_facts"].clone(),
            "next_commands": next_commands,
        }),
    ))
}

/// `memnoth vault contradictions`.
pub fn contradictions(ctx: &AppContext, name: Option<&str>) -> Result<Outcome, ErrorOutcome> {
    let engine = ctx.open_vault().map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(e.to_string())
            .with_fix("run `memnoth vault init` to create the vault")
            .with_docs_url(crate::context::docs_url("vault/contradictions"))
    })?;
    let report = match name {
        Some(name) => memnoth_engine::vault_contradictions(&engine, name).map_err(|e| {
            ErrorOutcome::new(ExitCode::Unexpected, "failed to read contradictions")
                .with_cause(e.to_string())
                .with_fix("check the entity name spelling")
                .with_docs_url(crate::context::docs_url("vault/contradictions"))
        })?,
        None => memnoth_engine::vault_contradictions_all(&engine).map_err(|e| {
            ErrorOutcome::new(
                ExitCode::Unexpected,
                "failed to read vault-wide contradictions",
            )
            .with_cause(e.to_string())
            .with_fix("check vault integrity with `memnoth vault status`")
            .with_docs_url(crate::context::docs_url("vault/contradictions"))
        })?,
    };
    let rows = report["contradictions"]
        .as_array()
        .cloned()
        .unwrap_or_default();

    let scope = name.unwrap_or("the whole vault");
    let mut text = format!("contradictions in {scope}\n");
    let next_commands = if rows.is_empty() {
        text.push_str(
            "  none: no relation was revoked and no belief was superseded with a reason\n",
        );
        if let Some(name) = name {
            vec![
                format!("memnoth vault history {}", name),
                format!("memnoth vault asof --name {}", name),
            ]
        } else {
            vec!["memnoth vault status".to_string()]
        }
    } else {
        for row in &rows {
            match (row["source"].as_str(), row["target"].as_str()) {
                (Some(source), Some(target)) => {
                    let from = row["valid_from"].as_i64().map(rfc3339).unwrap_or_default();
                    let until = row["revoked_at"].as_i64().map(rfc3339).unwrap_or_default();
                    text.push_str(&format!(
                        "  {source} --{}--> {target}\n    believed {from} → revoked {until}\n    reason: {}\n",
                        row["kind"].as_str().unwrap_or("relation"),
                        row["reason"].as_str().unwrap_or("(none recorded)"),
                    ));
                }
                _ => {
                    // Both sides, not just the closing date. A contradiction is
                    // a pair of beliefs; showing only "previous version closed"
                    // made this verb unable to answer what was disagreed about.
                    let previous_name = row["previous_name"].as_str().unwrap_or("(unnamed)");
                    let from = row["previous_valid_from"]
                        .as_i64()
                        .map(rfc3339)
                        .unwrap_or_default();
                    let until = row["valid_to"].as_i64().map(rfc3339).unwrap_or_default();
                    text.push_str(&format!("  previous: {previous_name}  {from} → {until}\n"));
                    if let Some(summary) = row["previous_summary"].as_str() {
                        text.push_str(&format!("    said: {summary}\n"));
                    }
                    text.push_str(&format!(
                        "    reason: {}\n",
                        row["reason"].as_str().unwrap_or("(none recorded)")
                    ));
                }
            }
        }
        if let Some(current) = report["current_belief"].as_object() {
            let name = current
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("(none)");
            let since = current
                .get("valid_from")
                .and_then(|v| v.as_i64())
                .map(rfc3339)
                .unwrap_or_default();
            text.push_str(&format!("  now believes: {name}  (since {since})\n"));
            for fact in current
                .get("facts")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
            {
                let author = fact["provenance"]["user"].as_str().unwrap_or("unknown");
                text.push_str(&format!(
                    "    [{}] {}  — {author}\n",
                    fact["kind"].as_str().unwrap_or("fact"),
                    ellipsize(fact["content"].as_str().unwrap_or_default(), 96)
                ));
            }
        }
        let mut cmds = vec![
            "memnoth vault history <entity>".to_string(),
            "memnoth vault asof --name <entity>".to_string(),
        ];
        if let Some(name) = name {
            cmds.push(format!("memnoth vault history {}", name));
            cmds.push(format!("memnoth vault asof --name {}", name));
        }
        cmds
    };

    Ok(Outcome::new(
        "vault.contradictions",
        text,
        json!({
            "scope": scope,
            "contradictions": rows,
            "current_belief": report["current_belief"].clone(),
            "next_commands": next_commands,
        }),
    ))
}

/// `memnoth vault remember`.
pub fn remember(
    ctx: &AppContext,
    name: &str,
    kind: &str,
    confidence: Option<f64>,
    entity_kind: &str,
    text: &[String],
    author: Option<&str>,
) -> Result<Outcome, ErrorOutcome> {
    if name.trim().is_empty() {
        return Err(ErrorOutcome::usage("the entity name is empty")
            .with_cause("no entity name provided")
            .with_fix("provide a non-empty entity name")
            .with_docs_url(crate::context::docs_url("vault/remember")));
    }
    let content = text.join(" ");
    let content = content.trim();
    if content.is_empty() {
        return Err(ErrorOutcome::usage("the fact is empty")
            .with_cause("no fact text provided")
            .with_fix("provide a fact after the `--` separator")
            .with_docs_url(crate::context::docs_url("vault/remember")));
    }
    let kind = kind.trim().to_ascii_lowercase();
    if !OBSERVATION_KINDS.contains(&kind.as_str()) {
        return Err(ErrorOutcome::usage(format!(
            "unknown observation kind {kind:?}; use one of {}",
            OBSERVATION_KINDS.join(", ")
        ))
        .with_cause("invalid observation kind")
        .with_fix("use one of: fact, decision, lesson, gotcha, correction")
        .with_docs_url(crate::context::docs_url("vault/remember")));
    }
    let confidence = confidence.unwrap_or(0.9);
    if !(0.0..=1.0).contains(&confidence) {
        return Err(
            ErrorOutcome::usage("--confidence must be between 0.0 and 1.0")
                .with_cause("confidence value out of range")
                .with_fix("provide a value between 0.0 and 1.0")
                .with_docs_url(crate::context::docs_url("vault/remember")),
        );
    }
    let entity_kind = parse_entity_kind(entity_kind).map_err(|e| {
        ErrorOutcome::usage(e.to_string())
            .with_cause("invalid entity kind")
            .with_fix("use concept, person, file, symbol, decision, project, tool, event or other")
            .with_docs_url(crate::context::docs_url("vault/remember"))
    })?;
    let engine = ctx.open_vault().map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(e.to_string())
            .with_fix("run `memnoth vault init` to create the vault")
            .with_docs_url(crate::context::docs_url("vault/remember"))
    })?;
    let now = now_ms();
    let existing = engine.find_entities_by_name(name, now).map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to search for entity")
            .with_cause(e.to_string())
            .with_fix("check the entity name spelling")
            .with_docs_url(crate::context::docs_url("vault/remember"))
    })?;
    // A brand-new entity takes its first fact as its summary in the same insert;
    // creating then superseding at the same instant left a zero-length closed
    // version that surfaced as a phantom contradiction.
    let summary = ellipsize(content.lines().next().unwrap_or(content), 120);
    let (entity_id, created) = match existing.first() {
        Some(entity) => (entity.id, false),
        None => (
            engine
                .add_entity_full(
                    entity_kind,
                    name,
                    Some(&summary),
                    confidence,
                    now,
                    None,
                    "{}",
                )
                .map_err(|e| {
                    ErrorOutcome::new(ExitCode::Unexpected, "failed to create entity")
                        .with_cause(e.to_string())
                        .with_fix("check the entity parameters")
                        .with_docs_url(crate::context::docs_url("vault/remember"))
                })?,
            true,
        ),
    };
    // Provenance names the person, not just "the CLI". A shared vault whose
    // facts only say an agent wrote them cannot answer the first question a
    // team asks about a belief: who decided this.
    let author = acting_user(author);
    let provenance = json!({"user": author, "agent": "cli"}).to_string();
    // Idempotent: recording the same fact twice on the same day returns the live
    // row instead of writing a second copy that reads as corroboration. The
    // first write keeps its attribution; re-remembering does not re-author it.
    let observation_id = engine
        .ingest_observation_attributed(
            entity_id,
            content,
            &kind,
            confidence,
            now,
            &provenance,
            Some(now),
        )
        .map_err(|e| {
            ErrorOutcome::new(ExitCode::Unexpected, "failed to record fact")
                .with_cause(e.to_string())
                .with_fix("check the fact content and try again")
                .with_docs_url(crate::context::docs_url("vault/remember"))
        })?;

    let text = format!(
        "remembered\n  entity  {name} (#{entity_id}{})\n  kind    {kind}\n  author  {author}\n  fact    {content}\n",
        if created { ", created" } else { "" }
    );

    let next_commands = vec![
        format!("memnoth vault asof --name {}", name),
        format!("memnoth vault history {}", name),
    ];

    Ok(Outcome::new(
        "vault.remember",
        text,
        json!({
            "entity": name,
            "entity_id": entity_id,
            "entity_created": created,
            "observation_id": observation_id,
            "kind": kind,
            "content": content,
            "confidence": confidence,
            "author": author,
            "provenance": serde_json::from_str::<serde_json::Value>(&provenance)
                .unwrap_or(serde_json::Value::Null),
            "recorded_at": now,
            "at": now,
            "next_commands": next_commands,
        }),
    ))
}

/// Who is acting: the explicit flag first, then `MEMNOTH_USER`, then the OS
/// user. `unknown` is honest; the alternative is a fabricated name on a belief.
pub(crate) fn acting_user(explicit: Option<&str>) -> String {
    explicit
        .map(str::to_owned)
        .or_else(|| std::env::var("MEMNOTH_USER").ok())
        .or_else(|| std::env::var("USERNAME").ok())
        .or_else(|| std::env::var("USER").ok())
        .unwrap_or_else(|| "unknown".to_string())
}

/// `memnoth vault propose` — a belief an agent or teammate suggests but does
/// not assert.
///
/// The proposal lands in its own table. That is the enforcement: no reader of
/// the vault has to filter it out, because recall and search read observations
/// and a proposal is not one.
pub fn propose(
    ctx: &AppContext,
    name: &str,
    kind: &str,
    confidence: Option<f64>,
    entity_kind: &str,
    text: &[String],
    author: Option<&str>,
) -> Result<Outcome, ErrorOutcome> {
    let content = text.join(" ");
    let content = content.trim();
    if content.is_empty() {
        return Err(ErrorOutcome::usage("the belief is empty")
            .with_cause("no belief text provided")
            .with_fix("provide the belief after the `--` separator"));
    }
    let kind = kind.trim().to_ascii_lowercase();
    if !OBSERVATION_KINDS.contains(&kind.as_str()) {
        return Err(ErrorOutcome::usage(format!(
            "unknown observation kind {kind:?}; use one of {}",
            OBSERVATION_KINDS.join(", ")
        ))
        .with_fix("use one of: fact, decision, lesson, gotcha, correction"));
    }
    let confidence = confidence.unwrap_or(0.9);
    if !(0.0..=1.0).contains(&confidence) {
        return Err(ErrorOutcome::usage(
            "--confidence must be between 0.0 and 1.0",
        ));
    }
    let entity_kind = parse_entity_kind(entity_kind).map_err(|e| {
        ErrorOutcome::usage(e.to_string())
            .with_fix("use concept, person, file, symbol, decision, project, tool, event or other")
    })?;

    let author = acting_user(author);
    let provenance = json!({"user": author, "agent": "cli"}).to_string();
    let engine = open_for(ctx, "propose")?;
    let now = now_ms();
    let (id, created) = engine
        .propose_belief(
            name,
            entity_kind,
            content,
            &kind,
            confidence,
            &provenance,
            now,
        )
        .map_err(|e| {
            ErrorOutcome::new(ExitCode::Unexpected, "failed to record proposal")
                .with_cause(e.to_string())
                .with_fix("check the entity name and the belief text")
        })?;
    let expires_at = engine
        .proposal(id)
        .ok()
        .flatten()
        .map(|p| p.expires_at)
        .unwrap_or(now);

    let body = if created {
        format!(
            "proposed\n  id       #{id}\n  entity   {name}\n  author   {author}\n  belief   {content}\n  expires  {}\n  this is not a belief yet; `memnoth vault approve {id}` makes it one\n",
            crate::output::rfc3339(expires_at)
        )
    } else {
        format!(
            "proposed\n  id       #{id} (an identical belief is already waiting; joined, not duplicated)\n  entity   {name}\n  belief   {content}\n"
        )
    };

    Ok(Outcome::new(
        "vault.propose",
        body.trim_end(),
        json!({
            "id": id,
            "created": created,
            "entity": name,
            "content": content,
            "kind": kind,
            "confidence": confidence,
            "author": author,
            "expires_at": expires_at,
            "status": "proposed",
            "next_commands": [
                format!("memnoth vault approve {id}"),
                format!("memnoth vault reject {id} --reason \"…\""),
            ],
        }),
    ))
}

/// `memnoth vault proposals` — what is waiting, and what already expired.
pub fn proposals(
    ctx: &AppContext,
    status: Option<&str>,
    json_output: bool,
) -> Result<Outcome, ErrorOutcome> {
    let status = status.map(|s| s.trim().to_ascii_lowercase());
    if let Some(s) = status.as_deref()
        && !["proposed", "accepted", "rejected", "expired"].contains(&s)
    {
        return Err(
            ErrorOutcome::usage(format!("unknown proposal status {s:?}"))
                .with_fix("use proposed, accepted, rejected or expired"),
        );
    }
    let engine = open_for(ctx, "proposals")?;
    let now = now_ms();
    let list = engine.list_proposals(status.as_deref(), now).map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to read proposals")
            .with_cause(e.to_string())
            .with_fix("check vault integrity with `memnoth vault status`")
    })?;

    let waiting = list.iter().filter(|p| p.status == "proposed").count();
    let mut body = format!(
        "proposals  {waiting} waiting{} of {}\n",
        if list.len() == waiting {
            String::new()
        } else {
            format!(", {} decided or expired", list.len() - waiting)
        },
        list.len()
    );
    if list.is_empty() {
        body.push_str("  nothing proposed; unattended writes land here first\n");
    } else {
        body.push_str("  id   status     entity                 belief\n");
        for p in &list {
            let detail = if p.status == "proposed" {
                format!("expires {}", crate::output::rfc3339(p.expires_at))
            } else if let Some(reason) = &p.decision_reason {
                format!("rejected: {reason}")
            } else if let Some(by) = &p.decided_by {
                format!("{by} {}", p.status)
            } else {
                p.status.clone()
            };
            body.push_str(&format!(
                "  #{:<4} {:<9} {:<22} {} ({detail})\n",
                p.id,
                p.status,
                ellipsize(&p.entity_name, 22),
                ellipsize(&p.content, 48),
            ));
        }
    }

    let next_commands = if waiting > 0 {
        vec![
            "memnoth vault approve <id>".to_string(),
            "memnoth vault reject <id> --reason \"…\"".to_string(),
        ]
    } else {
        vec!["memnoth vault recall <query>".to_string()]
    };

    let json_data = if json_output {
        json!({
            "proposals": list,
            "count": list.len(),
            "waiting": waiting,
        })
    } else {
        json!({
            "proposals": list,
            "count": list.len(),
            "waiting": waiting,
            "next_commands": next_commands,
        })
    };

    if json_output {
        return Ok(Outcome::new("vault.proposals", "", json_data));
    }
    Ok(Outcome::new("vault.proposals", body.trim_end(), json_data))
}

/// `memnoth vault approve <id>` — the one path from a proposal to a belief.
pub fn approve(ctx: &AppContext, id: i64, by: Option<&str>) -> Result<Outcome, ErrorOutcome> {
    let actor = acting_user(by);
    let engine = open_for(ctx, "approve")?;
    let now = now_ms();
    let proposal = engine.accept_proposal(id, &actor, now).map_err(|e| {
        ErrorOutcome::usage(format!("cannot accept proposal #{id}"))
            .with_cause(e.to_string())
            .with_fix("run `memnoth vault proposals` to see which proposals still wait")
    })?;
    let proposer = serde_json::from_str::<serde_json::Value>(&proposal.provenance)
        .ok()
        .and_then(|v| v.get("user").and_then(|u| u.as_str()).map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_string());
    let body = format!(
        "approved\n  id       #{id}\n  entity   {}\n  belief   {}\n  author   {proposer}\n  approved {actor}\n",
        proposal.entity_name, proposal.content,
    );
    Ok(Outcome::new(
        "vault.approve",
        body.trim_end(),
        json!({
            "id": id,
            "status": proposal.status,
            "observation_id": proposal.observation_id,
            "entity": proposal.entity_name,
            "content": proposal.content,
            "approved_by": actor,
        }),
    ))
}

/// `memnoth vault reject <id>` — a decision that keeps its reason.
pub fn reject(
    ctx: &AppContext,
    id: i64,
    reason: &str,
    by: Option<&str>,
) -> Result<Outcome, ErrorOutcome> {
    let actor = acting_user(by);
    let engine = open_for(ctx, "reject")?;
    let now = now_ms();
    let proposal = engine
        .reject_proposal(id, &actor, reason, now)
        .map_err(|e| {
            ErrorOutcome::usage(format!("cannot reject proposal #{id}"))
                .with_cause(e.to_string())
                .with_fix("run `memnoth vault proposals` to see which proposals still wait")
        })?;
    let body = format!(
        "rejected\n  id       #{id}\n  entity   {}\n  belief   {}\n  by       {actor}\n  reason   {reason}\n",
        proposal.entity_name, proposal.content
    );
    Ok(Outcome::new(
        "vault.reject",
        body.trim_end(),
        json!({
            "id": id,
            "status": proposal.status,
            "entity": proposal.entity_name,
            "reason": reason,
            "rejected_by": actor,
        }),
    ))
}

/// `memnoth vault recall`.
pub fn recall(
    ctx: &AppContext,
    query: &[String],
    limit: usize,
    at: Option<&str>,
) -> Result<Outcome, ErrorOutcome> {
    let query = query.join(" ");
    if query.trim().is_empty() {
        return Err(ErrorOutcome::usage("the query is empty")
            .with_cause("no search query provided")
            .with_fix("provide a search query as positional arguments")
            .with_docs_url(crate::context::docs_url("vault/recall")));
    }
    let instant = match at {
        Some(when) => parse_when(when).map_err(|e| {
            ErrorOutcome::new(ExitCode::Unexpected, format!("invalid --at value: {e}"))
                .with_cause("unrecognized date format")
                .with_fix("use RFC 3339 (2026-09-01T00:00:00Z), a date (2026-09-01), or epoch milliseconds")
                .with_docs_url(crate::context::docs_url("vault/recall"))
        })?,
        None => now_ms(),
    };
    let engine = ctx.open_vault().map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(e.to_string())
            .with_fix("run `memnoth vault init` to create the vault")
            .with_docs_url(crate::context::docs_url("vault/recall"))
    })?;
    let hits = engine.hybrid_search(&query, limit, instant).map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to search vault")
            .with_cause(e.to_string())
            .with_fix("check vault integrity with `memnoth vault status`")
            .with_docs_url(crate::context::docs_url("vault/recall"))
    })?;

    // The correction travels with the belief: every hit is checked against the
    // engine's contradiction ledger in the same call, so an agent acting on a
    // recalled fact sees why the vault changed its mind before it acts. This
    // uses the engine API directly — no provider/model round-trip.
    let names: Vec<&str> = hits
        .iter()
        .map(|(entity, _)| entity.name.as_str())
        .collect();
    let bundle = memnoth_engine::recall_with_contradictions(&engine, &names, instant)
        .map_err(|e| vault_failure("recall", "failed to read contradictions", e))?;
    let warnings: Vec<String> = bundle["warnings"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut text = format!("recall {query:?}\n");
    let next_commands = if hits.is_empty() {
        text.push_str("  nothing in the vault matches; try `memnoth kg search` for code\n");
        vec![
            "memnoth kg search <query>".to_string(),
            "memnoth vault status".to_string(),
        ]
    } else {
        for (entity, score) in &hits {
            let summary = entity
                .summary
                .as_deref()
                .filter(|text| !text.trim().is_empty())
                .map(str::to_string)
                .or_else(|| recall_fallback_summary(&engine, entity.id, instant))
                .unwrap_or_default();
            text.push_str(&format!(
                "  {:<30} {:<9} {:.2}  {}\n",
                ellipsize(&entity.name, 30),
                entity.kind.as_str(),
                score,
                summary.lines().next().unwrap_or(""),
            ));
        }
        text.push_str(&format!(
            "\n  {} of at most {limit}\n",
            human_count(hits.len())
        ));
        if !warnings.is_empty() {
            text.push_str("\n  warnings about recalled beliefs\n");
            for warning in &warnings {
                text.push_str(&format!("    {warning}\n"));
            }
        }
        let mut cmds = vec![
            "memnoth vault asof --name <entity>".to_string(),
            "memnoth vault history <entity>".to_string(),
        ];
        if let Some((entity, _)) = hits.first() {
            let quoted = shell_quote_arg(&entity.name);
            cmds.push(format!("memnoth vault asof --name {quoted}"));
            cmds.push(format!("memnoth vault history {quoted}"));
        }
        text.push_str("\n  next:\n");
        for cmd in &cmds {
            text.push_str(&format!("    {cmd}\n"));
        }
        cmds
    };

    Ok(Outcome::new(
        "vault.recall",
        text,
        json!({
            "query": query,
            "at": instant,
            "hits": hits.iter().map(|(entity, score)| {
                let mut value = entity_json(entity);
                if (value["summary"].is_null()
                    || value["summary"].as_str().is_some_and(|text| text.trim().is_empty()))
                    && let Some(summary) = recall_fallback_summary(&engine, entity.id, instant)
                {
                    value["summary"] = json!(summary);
                }
                value["score"] = json!(score);
                value
            }).collect::<Vec<_>>(),
            "count": hits.len(),
            "warnings": warnings,
            "contradictions": bundle["contradictions"].clone(),
            "next_commands": next_commands,
        }),
    ))
}

/// `memnoth vault forget` — retract a belief with a reason.
///
/// Kept as the four-argument entry point used by the current command dispatch.
/// The `--purge-cache` flag handling lives in [`forget_with_cache_purge`], which
/// this wrapper calls with purging disabled; wiring the CLI flag only has to
/// call that function with `purge_cache = true`.
pub fn forget(
    ctx: &AppContext,
    name: &str,
    reason: &str,
    apply: bool,
) -> Result<Outcome, ErrorOutcome> {
    forget_with_cache_purge(ctx, name, reason, apply, false)
}

/// `memnoth vault forget --purge-cache` — retract a belief, then purge the
/// **local** derived caches keyed by this namespace.
///
/// `purge_cache` is the parsed `--purge-cache` flag. When set (and only when the
/// revocation is actually applied), every local embedding/response entry under
/// `ctx.namespace` is invalidated: the revision epoch is advanced, the entries
/// are physically removed and zeroized, and `cache_ttl = 0` is reported so no
/// host may reuse the derived content. This is local only — no hosted or
/// server-side cache is contacted.
pub fn forget_with_cache_purge(
    ctx: &AppContext,
    name: &str,
    reason: &str,
    apply: bool,
    purge_cache: bool,
) -> Result<Outcome, ErrorOutcome> {
    let engine = ctx.open_vault().map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(e.to_string())
            .with_fix("run `memnoth vault status` to check vault state")
            .with_docs_url(crate::context::docs_url("vault"))
    })?;
    let now = now_ms();

    // Find the entity
    let entities = engine.find_entities_by_name(name, now).map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to search for entity")
            .with_cause(e.to_string())
            .with_fix("check the entity name spelling")
            .with_docs_url(crate::context::docs_url("vault/forget"))
    })?;
    let entity = entities.first().ok_or_else(|| {
        ErrorOutcome::not_found(format!("no current entity named {name:?}"))
            .with_cause("entity not found in vault")
            .with_fix(format!(
                "use `memnoth vault recall {name}` to search for similar names"
            ))
            .with_docs_url(crate::context::docs_url("vault/forget"))
    })?;

    if !apply {
        // Dry run: show what would be forgotten
        let mut text = format!(
            "dry run: would forget\n  entity  {name} (#{})\n  reason  {reason}\n\nrun with --apply to confirm",
            entity.id
        );
        if purge_cache {
            text.push_str(&format!(
                "\n  --purge-cache: would purge local derived caches for namespace {} (cache_ttl=0)",
                ctx.namespace
            ));
        }
        return Ok(Outcome::new(
            "vault.forget",
            text,
            json!({
                "entity": name,
                "entity_id": entity.id,
                "reason": reason,
                "dry_run": true,
                "purge_cache": purge_cache,
                "next_commands": [
                    format!("memnoth vault forget {} --reason \"{}\" --apply", name, reason),
                    format!("memnoth vault history {}", name),
                ],
            }),
        ));
    }

    // Apply: revoke the entity
    engine.revoke_entity(entity.id, reason, now).map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to forget entity")
            .with_cause(e.to_string())
            .with_fix("check the reason and try again")
            .with_docs_url(crate::context::docs_url("vault/forget"))
    })?;

    // After the revocation, purge local derived content keyed by this
    // namespace. This is a local act: it never contacts a hosted cache.
    let purge_report = if purge_cache {
        Some(cache_purge::purge_for_revocation(&ctx.namespace))
    } else {
        None
    };

    let mut text = format!(
        "forgotten\n  entity  {name} (#{})\n  reason  {reason}\n\n`memnoth vault history {name}` shows the full chain; `memnoth vault recall {name}` no longer returns it.",
        entity.id
    );
    if let Some(report) = &purge_report {
        text.push_str(&format!(
            "\n\nlocal cache purge\n  namespace     {}\n  entries       {} removed\n  epoch         {}\n  cache_ttl     0\n  this is local only; no hosted cache was contacted.",
            report.namespace, report.purged_entries, report.epoch
        ));
    }

    Ok(Outcome::new(
        "vault.forget",
        text,
        json!({
            "entity": name,
            "entity_id": entity.id,
            "reason": reason,
            "at": now,
            "purge_cache": purge_cache,
            "cache_ttl": purge_report.as_ref().map(|r| json!(r.cache_ttl)).unwrap_or(Value::Null),
            "cache_purge": purge_report.as_ref().map(|r| json!({
                "namespace": r.namespace,
                "purged_entries": r.purged_entries,
                "epoch": r.epoch,
                "cache_ttl": r.cache_ttl,
                "scope": "local",
            })).unwrap_or(Value::Null),
            "next_commands": [
                format!("memnoth vault history {}", name),
                format!("memnoth vault contradictions --name {}", name),
            ],
        }),
    ))
}

// ── Forget verification (offline, verify-only) ─────────────────────────────
//
// A forget today stores no separate receipt file. The record it leaves in
// the vault is a trio written by the revocation path: the entity row closed
// at the forget instant (`valid_to`, with its `content_hash`), a journal
// row in `entity_versions` (`change_reason = "revoked: <reason>"`), and a
// hash-chained `belief.revoked` row in the belief-events ledger. The JSON
// [`forget_with_cache_purge`] returns (`entity`, `entity_id`, `reason`,
// `at`) is the caller-facing copy of that record.
//
// The helpers below check a record in that existing shape against a vault
// without writing anything: the trio must be present and agree with the
// record (ids, instant, reason, and hash where the record carries one),
// and the target must be absent from every live serving lane probed here.
// [`ForgetVerdict::Verified`] covers exactly those enumerated lanes. It
// makes no claim about raw storage: history rows (journal snapshots and
// observation rows whose own window is still open) stay in the vault by
// design so an as-of question before the forget still answers, and
// [`ForgetLaneCounts::observation_rows_live_window`] reports that stored
// count separately. A reader that serves observation rows without joining
// the owning entity's validity window must not treat a verified result as
// covering its path.

/// One surface a forget verification probes. `Tombstone` is the stored
/// revocation record itself; the rest are live serving lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForgetLane {
    /// The stored revocation record (closed row, journal, ledger row).
    Tombstone,
    /// Entities found by exact name at the probe instant.
    ByName,
    /// The entity row itself, read at the probe instant.
    EntityAt,
    /// current-entity listing.
    Current,
    /// Entity full-text search at the probe instant.
    EntityFts,
    /// Hybrid recall search at the probe instant.
    Hybrid,
    /// Observations reachable through a live entity row at the probe instant.
    Observations,
}

impl ForgetLane {
    /// Stable label used in verification output.
    pub fn as_str(&self) -> &'static str {
        match self {
            ForgetLane::Tombstone => "tombstone",
            ForgetLane::ByName => "by_name",
            ForgetLane::EntityAt => "entity_at",
            ForgetLane::Current => "current",
            ForgetLane::EntityFts => "entity_fts",
            ForgetLane::Hybrid => "hybrid",
            ForgetLane::Observations => "observations",
        }
    }
}

/// What a forget verification found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForgetVerdict {
    /// A matching revocation record is stored and no probed lane serves
    /// the target.
    Verified,
    /// Something still serves the target, or the stored record does not
    /// match the record presented. The lane names where it was found.
    ResidueFound { lane: ForgetLane },
    /// No stored revocation record backs the record presented: the entity
    /// row, its journal row, or its ledger row is absent.
    NoRecord,
}

impl ForgetVerdict {
    /// The lane a residue verdict names, when there is one.
    pub fn lane(&self) -> Option<ForgetLane> {
        match self {
            ForgetVerdict::Verified | ForgetVerdict::NoRecord => None,
            ForgetVerdict::ResidueFound { lane } => Some(*lane),
        }
    }
}

/// Per-lane hit counts from one verification. Live lanes count rows for the
/// target id only; every lane is expected to read zero for a verified
/// forget. `tombstone_records` is 1 only when the full stored revocation
/// record is present and matches the record presented.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForgetLaneCounts {
    /// 1 when closed row, journal row and ledger row all match.
    pub tombstone_records: usize,
    pub by_name: usize,
    pub entity_at: usize,
    pub current: usize,
    pub entity_fts: usize,
    pub hybrid: usize,
    /// Observations served through a live entity row.
    pub observations: usize,
    /// Stored observation rows whose own window is open at the probe
    /// instant, whether or not any lane serves them. Storage, not serving:
    /// retained for as-of history, reported so a verified result is never
    /// read as "no bytes remain".
    pub observation_rows_live_window: usize,
}

impl ForgetLaneCounts {
    /// Hits counted in one lane.
    pub fn count(&self, lane: ForgetLane) -> usize {
        match lane {
            ForgetLane::Tombstone => self.tombstone_records,
            ForgetLane::ByName => self.by_name,
            ForgetLane::EntityAt => self.entity_at,
            ForgetLane::Current => self.current,
            ForgetLane::EntityFts => self.entity_fts,
            ForgetLane::Hybrid => self.hybrid,
            ForgetLane::Observations => self.observations,
        }
    }
}

/// A forget record in the shape stored and returned today: the fields of
/// the `vault.forget` outcome, plus the optional hash bindings a caller
/// may have copied from the stored rows. Absent optional fields are not
/// checked; a present one must match the stored row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgetRecord {
    /// Entity version id the forget closed. Required: it is the only
    /// field that names one version rather than a reusable name.
    pub entity_id: i64,
    /// Entity name at forget time (`entity` in the outcome).
    pub entity_name: Option<String>,
    /// Revocation reason (`reason` in the outcome).
    pub reason: Option<String>,
    /// Forget instant in epoch milliseconds (`at` in the outcome).
    pub at: Option<i64>,
    /// Entity `content_hash`, when the caller recorded one.
    pub content_hash: Option<String>,
    /// Belief-events ledger sequence of the revocation row.
    pub ledger_seq: Option<i64>,
    /// Belief-events ledger hash of the revocation row.
    pub ledger_hash: Option<String>,
}

impl ForgetRecord {
    /// Read a record from a `vault.forget` outcome's JSON data.
    pub fn from_outcome_data(data: &Value) -> Result<Self> {
        let entity_id = data
            .get("entity_id")
            .and_then(Value::as_i64)
            .context("forget record has no integer entity_id")?;
        Ok(Self {
            entity_id,
            entity_name: data
                .get("entity")
                .and_then(Value::as_str)
                .map(str::to_owned),
            reason: data
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_owned),
            at: data.get("at").and_then(Value::as_i64),
            content_hash: data
                .get("content_hash")
                .and_then(Value::as_str)
                .map(str::to_owned),
            ledger_seq: data
                .get("ledger_seq")
                .or_else(|| data.get("seq"))
                .and_then(Value::as_i64),
            ledger_hash: data
                .get("ledger_hash")
                .or_else(|| data.get("hash"))
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }

    /// Write the record back in the `vault.forget` outcome shape
    /// [`Self::from_outcome_data`] reads, so a record can be persisted and
    /// later handed to verification unchanged. Optional fields the record
    /// does not carry are emitted as JSON `null`, which reads back as
    /// `None`.
    pub fn to_outcome_data(&self) -> Value {
        json!({
            "entity": self.entity_name,
            "entity_id": self.entity_id,
            "reason": self.reason,
            "at": self.at,
            "content_hash": self.content_hash,
            "ledger_seq": self.ledger_seq,
            "ledger_hash": self.ledger_hash,
        })
    }
}

/// The outcome of verifying one forget record against one vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgetVerification {
    pub verdict: ForgetVerdict,
    /// Entity version id taken from the record presented.
    pub entity_id: i64,
    pub counts: ForgetLaneCounts,
}

impl ForgetVerification {
    /// Render the verdict and per-lane counts as JSON.
    pub fn to_value(&self) -> Value {
        let (verdict, lane) = match &self.verdict {
            ForgetVerdict::Verified => ("verified", Value::Null),
            ForgetVerdict::ResidueFound { lane } => ("residue_found", json!(lane.as_str())),
            ForgetVerdict::NoRecord => ("no_record", Value::Null),
        };
        json!({
            "verdict": verdict,
            "lane": lane,
            "entity_id": self.entity_id,
            "counts": {
                "tombstone_records": self.counts.tombstone_records,
                "by_name": self.counts.by_name,
                "entity_at": self.counts.entity_at,
                "current": self.counts.current,
                "entity_fts": self.counts.entity_fts,
                "hybrid": self.counts.hybrid,
                "observations": self.counts.observations,
                "observation_rows_live_window": self.counts.observation_rows_live_window,
            },
        })
    }
}

/// Verify one forget record against an open vault at `probe_at`.
///
/// Read-only: nothing is written, migrated by hand, or repaired. Verdict
/// precedence is fixed so a caller can rely on it: a missing stored record
/// reads [`ForgetVerdict::NoRecord`] even when a lane still serves the
/// target; a present record that disagrees with the record presented (or
/// whose own hash seal fails) reads residue in the tombstone lane; only
/// then are live lanes consulted, in declaration order.
pub fn verify_forget_with(
    engine: &MemoryEngine,
    record: &ForgetRecord,
    probe_at: i64,
) -> Result<ForgetVerification> {
    let conn = engine.connection();
    // The stored entity row exactly as it stands, closed or not. The
    // engine's typed reads hide closed rows, so the tombstone half of the
    // check reads the row directly, as `listing_with` does.
    let stored: Option<(String, Option<i64>, Option<String>)> = conn
        .query_row(
            "SELECT name, valid_to, content_hash FROM entities WHERE id = ?1",
            [record.entity_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    // Probe terms: the name on the record first, then the stored row's.
    let probe_name = record
        .entity_name
        .clone()
        .or_else(|| stored.as_ref().map(|(name, _, _)| name.clone()));

    // Live lanes, each counted for the target id only.
    let by_name = match &probe_name {
        Some(name) => engine
            .find_entities_by_name(name, probe_at)?
            .iter()
            .filter(|entity| entity.id == record.entity_id)
            .count(),
        None => 0,
    };
    let entity_at = usize::from(engine.entity_at(record.entity_id, probe_at)?.is_some());
    let current = engine
        .entities_current()?
        .iter()
        .filter(|entity| entity.id == record.entity_id)
        .count();
    let entity_fts = match &probe_name {
        Some(name) if !name.trim().is_empty() => engine
            .search_entities(name, 50, probe_at)?
            .iter()
            .filter(|(entity, _)| entity.id == record.entity_id)
            .count(),
        _ => 0,
    };
    let hybrid = match &probe_name {
        Some(name) if !name.trim().is_empty() => engine
            .hybrid_search(name, 50, probe_at)?
            .iter()
            .filter(|(entity, _)| entity.id == record.entity_id)
            .count(),
        _ => 0,
    };
    // Observations as the live surfaces serve them: through the entity
    // row, so a closed entity serves none here.
    let observations = if entity_at == 0 {
        0
    } else {
        engine.observations_for(record.entity_id, probe_at)?.len()
    };
    let observation_rows_live_window: i64 = conn.query_row(
        "SELECT COUNT(*) FROM observations \
         WHERE entity_id = ?1 AND valid_from <= ?2 \
           AND (valid_to IS NULL OR valid_to > ?2) \
           AND (invalid_at IS NULL OR invalid_at > ?2) \
           AND (forgotten_at IS NULL OR forgotten_at > ?2)",
        params![record.entity_id, probe_at],
        |row| row.get(0),
    )?;

    // Tombstone, part 1: the closed row must agree with the record.
    let stored_valid_to = stored.as_ref().and_then(|(_, valid_to, _)| *valid_to);
    let stored_matches = match &stored {
        Some((name, valid_to, content_hash)) => {
            valid_to.is_some()
                && record
                    .entity_name
                    .as_deref()
                    .is_none_or(|expected| expected == name)
                && record.at.is_none_or(|expected| *valid_to == Some(expected))
                && record
                    .content_hash
                    .as_ref()
                    .is_none_or(|expected| content_hash.as_deref() == Some(expected.as_str()))
        }
        None => false,
    };

    // Tombstone, part 2: the journal row the revocation left behind. The
    // probe reports the row's close instant: presence and agreement are
    // judged separately, because a missing journal reads NoRecord while a
    // present-but-disagreeing one is residue in the tombstone lane.
    let journal_row = match &record.reason {
        Some(reason) => conn
            .query_row(
                "SELECT valid_to FROM entity_versions \
                 WHERE entity_id = ?1 AND change_reason = ?2 \
                 ORDER BY id DESC LIMIT 1",
                params![record.entity_id, format!("revoked: {reason}")],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?,
        None => conn
            .query_row(
                "SELECT valid_to FROM entity_versions \
                 WHERE entity_id = ?1 AND substr(change_reason, 1, 8) = 'revoked:' \
                 ORDER BY id DESC LIMIT 1",
                [record.entity_id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?,
    };
    let journal_present = journal_row.is_some();
    let journal_matches =
        journal_present && stored_valid_to.is_some() && journal_row.flatten() == stored_valid_to;

    // Tombstone, part 3: the hash-chained ledger row. The row has to
    // exist, seal correctly, agree with the record presented (reason and
    // instant), and link to its predecessor.
    let events = belief_events_where(conn, BeliefEventColumn::Entity, record.entity_id, 0)?;
    let revoked: Vec<&BeliefEvent> = events
        .iter()
        .filter(|event| event.action == "belief.revoked")
        .collect();
    let picked = match record.ledger_seq {
        Some(seq) => revoked
            .iter()
            .find(|event| i64::try_from(event.seq).ok() == Some(seq)),
        None => revoked.iter().max_by_key(|event| event.seq),
    };
    let ledger_present = picked.is_some();
    let ledger_matches = match picked {
        Some(event) => {
            event.hash_matches()
                && event.fields_agree()
                && record
                    .reason
                    .as_deref()
                    .is_none_or(|expected| event.reason.as_deref() == Some(expected))
                && record.at.is_none_or(|expected| event.at == expected)
                && record
                    .ledger_hash
                    .as_deref()
                    .is_none_or(|expected| event.hash == expected)
                && belief_event_link_ok(conn, event)?
        }
        None => false,
    };

    let tombstone_matches = stored_matches && journal_matches && ledger_matches;
    let counts = ForgetLaneCounts {
        tombstone_records: usize::from(tombstone_matches),
        by_name,
        entity_at,
        current,
        entity_fts,
        hybrid,
        observations,
        observation_rows_live_window: observation_rows_live_window.max(0) as usize,
    };

    let verdict = if stored.is_none() || !journal_present || !ledger_present {
        ForgetVerdict::NoRecord
    } else if !tombstone_matches {
        ForgetVerdict::ResidueFound {
            lane: ForgetLane::Tombstone,
        }
    } else if let Some(lane) = [
        ForgetLane::ByName,
        ForgetLane::EntityAt,
        ForgetLane::Current,
        ForgetLane::EntityFts,
        ForgetLane::Hybrid,
        ForgetLane::Observations,
    ]
    .into_iter()
    .find(|lane| counts.count(*lane) > 0)
    {
        ForgetVerdict::ResidueFound { lane }
    } else {
        ForgetVerdict::Verified
    };

    Ok(ForgetVerification {
        verdict,
        entity_id: record.entity_id,
        counts,
    })
}

/// The chain link into one ledger row: the first row has no predecessor,
/// every later row must name the hash of the row before it.
fn belief_event_link_ok(conn: &Connection, event: &BeliefEvent) -> Result<bool> {
    if event.seq == 1 {
        return Ok(event.prev.is_empty());
    }
    let previous: Option<String> = conn
        .query_row(
            "SELECT hash FROM belief_events WHERE seq = ?1",
            [event.seq as i64 - 1],
            |row| row.get(0),
        )
        .optional()?;
    Ok(previous.as_deref() == Some(event.prev.as_str()))
}

/// Verify a forget record against the vault at `vault_path` (the local
/// vault database file). Opens the vault exactly as the other vault
/// commands do and writes nothing beyond that open's own housekeeping.
pub fn verify_forget_at_path(
    vault_path: &Path,
    record: &ForgetRecord,
) -> Result<ForgetVerification> {
    let engine = memnoth_engine::open_vault(vault_path)
        .with_context(|| format!("cannot open the vault at {}", vault_path.display()))?;
    let probe_at = now_ms().max(record.at.unwrap_or(i64::MIN));
    verify_forget_with(&engine, record, probe_at)
}

/// Verify a `vault.forget` outcome's JSON data against this context's
/// vault. The probe instant is the later of now and the forget instant on
/// the record, so a record dated in the future is still probed as-of its
/// own close.
pub fn verify_forget(
    ctx: &AppContext,
    receipt: &Value,
) -> Result<ForgetVerification, ErrorOutcome> {
    let record = ForgetRecord::from_outcome_data(receipt).map_err(|e| {
        ErrorOutcome::usage("forget receipt is not usable")
            .with_cause(e.to_string())
            .with_fix("pass the JSON data of a `memnoth vault forget` outcome")
            .with_docs_url(crate::context::docs_url("vault/forget"))
    })?;
    let engine = ctx.open_vault().map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(e.to_string())
            .with_fix("run `memnoth vault status` to check vault state")
            .with_docs_url(crate::context::docs_url("vault"))
    })?;
    let probe_at = now_ms().max(record.at.unwrap_or(i64::MIN));
    verify_forget_with(&engine, &record, probe_at).map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to verify forget")
            .with_cause(e.to_string())
            .with_fix("run `memnoth vault status` to check vault state")
            .with_docs_url(crate::context::docs_url("vault/forget"))
    })
}

/// Emit a forget receipt for a completed verification: the object a
/// caller persists as evidence of the forget. It carries the record's
/// identifying fields and hash bindings, the verdict, and the per-lane
/// counts — never entity or observation content text.
///
/// `verified_at` is the caller-supplied verification instant in epoch
/// milliseconds. Use [`forget_receipt_json`] when the current instant is
/// the one wanted.
///
/// The record fields appear twice, both in the `vault.forget` outcome
/// shape: at the top level, so the persisted receipt itself can be fed
/// back to [`verify_forget`] or [`ForgetRecord::from_outcome_data`]
/// unchanged, and nested under `record` for a reader that wants the
/// record apart from the verdict. `observation_rows_live_window` is
/// stated at the top level, separately from the serving-lane counts
/// (it is also mirrored inside `counts`, matching
/// [`ForgetVerification::to_value`]): it counts stored observation rows
/// whose own window is still open, retained for as-of history. A
/// `verified` verdict over the serving lanes therefore never reads as
/// "no stored rows remain".
pub fn forget_receipt_json_at(
    record: &ForgetRecord,
    verification: &ForgetVerification,
    verified_at: i64,
) -> Value {
    let mut receipt = verification.to_value();
    let record_data = record.to_outcome_data();
    if let Some(obj) = receipt.as_object_mut() {
        obj.insert("schema".to_string(), json!("mn-forget-receipt/1"));
        if let Some(record_obj) = record_data.as_object() {
            for (key, value) in record_obj {
                obj.insert(key.clone(), value.clone());
            }
        }
        obj.insert("record".to_string(), record_data);
        obj.insert(
            "observation_rows_live_window".to_string(),
            json!(verification.counts.observation_rows_live_window),
        );
        obj.insert("verified_at".to_string(), json!(verified_at));
    }
    receipt
}

/// Emit a forget receipt stamped with the current instant. See
/// [`forget_receipt_json_at`] for the shape and the caller-supplied
/// instant variant.
pub fn forget_receipt_json(record: &ForgetRecord, verification: &ForgetVerification) -> Value {
    forget_receipt_json_at(record, verification, now_ms())
}

/// `memnoth vault correct` — supersede a belief with new content.
pub fn correct(
    ctx: &AppContext,
    name: &str,
    new_name: Option<&str>,
    summary: Option<&str>,
    confidence: Option<f64>,
    reason: &str,
) -> Result<Outcome, ErrorOutcome> {
    let engine = ctx.open_vault().map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(e.to_string())
            .with_fix("run `memnoth vault status` to check vault state")
            .with_docs_url(crate::context::docs_url("vault"))
    })?;
    let now = now_ms();

    // Find the entity
    let entities = engine.find_entities_by_name(name, now).map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to search for entity")
            .with_cause(e.to_string())
            .with_fix("check the entity name spelling")
            .with_docs_url(crate::context::docs_url("vault/correct"))
    })?;
    let entity = entities.first().ok_or_else(|| {
        ErrorOutcome::not_found(format!("no current entity named {name:?}"))
            .with_cause("entity not found in vault")
            .with_fix(format!(
                "use `memnoth vault recall {name}` to search for similar names"
            ))
            .with_docs_url(crate::context::docs_url("vault/correct"))
    })?;

    let new_name = new_name.unwrap_or(entity.name.as_str());
    let confidence = confidence.unwrap_or(entity.confidence);
    if !(0.0..=1.0).contains(&confidence) {
        return Err(
            ErrorOutcome::usage("--confidence must be between 0.0 and 1.0")
                .with_cause("confidence value out of range")
                .with_fix("provide a value between 0.0 and 1.0")
                .with_docs_url(crate::context::docs_url("vault/correct")),
        );
    }

    // `mem_supersede`, not the bare `supersede_entity`: the bare call closes the
    // old row and opens an empty successor, so a corrected belief came back with
    // no facts and no graph edges while its history still showed them. The
    // engine's revision copies the facts that are believed now, moves the live
    // edges by closing and reopening them (the past graph keeps its shape), and
    // writes the `supersedes` chain edge, the same path the MCP tool takes.
    let (new_id, facts_copied, relations_rewired) = engine
        .mem_supersede(
            &entity.name,
            Some(new_name),
            summary,
            Some(confidence),
            reason,
            now,
        )
        .map_err(|e| {
            ErrorOutcome::new(ExitCode::Unexpected, "failed to correct entity")
                .with_cause(e.to_string())
                .with_fix("check the parameters and try again")
                .with_docs_url(crate::context::docs_url("vault/correct"))
        })?;
    if let Some(text) = summary.map(str::trim).filter(|text| !text.is_empty()) {
        let provenance = json!({
            "agent": "cli",
            "source": "vault.correct",
            "reason": reason,
        })
        .to_string();
        engine
            .ingest_observation_attributed(
                new_id,
                text,
                "fact",
                confidence,
                now,
                &provenance,
                Some(now),
            )
            .map_err(|e| {
                ErrorOutcome::new(ExitCode::Unexpected, "failed to record corrected fact")
                    .with_cause(e.to_string())
                    .with_fix("check the parameters and try again")
                    .with_docs_url(crate::context::docs_url("vault/correct"))
            })?;
    }

    let text = format!(
        "corrected\n  old     {name} (#{})\n  new     {new_name} (#{new_id})\n  kept    {facts_copied} fact(s), {relations_rewired} relation(s)\n  reason  {reason}\n\n`memnoth vault history {new_name}` shows the full chain; `memnoth vault asof --name {new_name}` returns the corrected belief.",
        entity.id
    );

    Ok(Outcome::new(
        "vault.correct",
        text,
        json!({
            "old_entity": name,
            "old_entity_id": entity.id,
            "new_entity": new_name,
            "new_entity_id": new_id,
            "facts_copied": facts_copied,
            "relations_rewired": relations_rewired,
            "reason": reason,
            "at": now,
            "next_commands": [
                format!("memnoth vault history {}", new_name),
                format!("memnoth vault asof --name {}", new_name),
            ],
        }),
    ))
}

/// Open the vault for a read, with a message that names `vault init` when it is
/// missing rather than reporting a raw SQLite error.
pub fn open_existing(ctx: &AppContext) -> Result<MemoryEngine> {
    if !ctx.vault_path.exists() {
        bail!(
            "no vault at {}; run `memnoth vault init` first",
            ctx.vault_path.display()
        );
    }
    ctx.open_vault()
        .with_context(|| format!("cannot open {}", ctx.vault_path.display()))
}
/// `memnoth vault audit` — chronological feed of vault activity.
///
/// Shows author, timestamp, and action for each belief using the engine's
/// vault_timeline. Returns a JSON envelope with --json.
pub fn audit(
    ctx: &AppContext,
    limit: usize,
    kind_filter: Option<&str>,
    json_output: bool,
) -> Result<Outcome, ErrorOutcome> {
    let engine = ctx.open_vault().map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(e.to_string())
            .with_fix("run `memnoth vault init` to create the vault")
            .with_docs_url(crate::context::docs_url("vault/audit"))
    })?;

    let report = vault_timeline(&engine, limit).map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to read vault timeline")
            .with_cause(e.to_string())
            .with_docs_url(crate::context::docs_url("vault/audit"))
    })?;

    let facts = report["facts"].as_array().cloned().unwrap_or_default();

    // Filter by kind if specified
    let filtered_facts: Vec<Value> = if let Some(kind) = kind_filter {
        facts
            .into_iter()
            .filter(|f| f["kind"].as_str().unwrap_or("") == kind)
            .collect()
    } else {
        facts
    };

    let mut text = String::new();
    let next_commands = if filtered_facts.is_empty() {
        text.push_str("no vault activity recorded\n");
        vec![
            "memnoth vault status".to_string(),
            "memnoth vault remember <name> --kind fact \"...\"".to_string(),
        ]
    } else {
        for fact in &filtered_facts {
            let _id = fact["id"].as_i64().unwrap_or(0);
            let kind = fact["kind"].as_str().unwrap_or("unknown");
            let name = fact["name"].as_str().unwrap_or("");
            let summary = fact["summary"].as_str().unwrap_or("");
            let valid_from = fact["valid_from"].as_i64().unwrap_or(0);
            let valid_to = fact["valid_to"].as_i64();
            let _supersedes = fact["supersedes"].as_i64();
            let superseded_by = fact["superseded_by"].as_i64();
            let reason = fact["reason"].as_str();

            // Determine action based on validity window and supersession
            let action = if valid_to.is_some() {
                if superseded_by.is_some() {
                    "superseded"
                } else {
                    "closed"
                }
            } else {
                "active"
            };

            // Author is the entity kind (who/what created it)
            let author = kind;

            let window = match valid_to {
                Some(to) => format!("{} → {}", rfc3339(valid_from), rfc3339(to)),
                None => format!("{} → now", rfc3339(valid_from)),
            };

            text.push_str(&format!(
                "  [{}] {}  {}  {}  ({})\n",
                author,
                window,
                action,
                name,
                summary.chars().take(60).collect::<String>()
            ));

            if let Some(reason) = reason {
                text.push_str(&format!("      reason: {}\n", reason));
            }
        }

        vec![
            "memnoth vault history <name>".to_string(),
            "memnoth vault contradictions".to_string(),
        ]
    };

    let json_data = if json_output {
        json!({
            "entries": filtered_facts,
            "count": filtered_facts.len(),
            "total": report["count"],
            "active": report["active"],
            "superseded": report["superseded"],
        })
    } else {
        json!({
            "entries": filtered_facts,
            "count": filtered_facts.len(),
            "next_commands": next_commands,
        })
    };

    Ok(Outcome::new("vault.audit", text.trim_end(), json_data))
}

/// `memnoth vault link` — create a relation between two current entities.
pub fn link(
    ctx: &AppContext,
    source: &str,
    target: &str,
    kind: &str,
    confidence: f64,
    reason: &str,
) -> Result<Outcome, ErrorOutcome> {
    let kind = kind.trim();
    if kind.is_empty() {
        return Err(ErrorOutcome::usage("the relation kind is empty")
            .with_fix("name the edge, for example `depends_on` or `implements`"));
    }
    if !(0.0..=1.0).contains(&confidence) {
        return Err(ErrorOutcome::usage(
            "--confidence must be between 0.0 and 1.0",
        ));
    }
    let engine = open_for(ctx, "link")?;
    let now = now_ms();
    let source_entity = find_one(&engine, source, now, "link")?;
    let target_entity = find_one(&engine, target, now, "link")?;
    if source_entity.id == target_entity.id {
        return Err(ErrorOutcome::usage("cannot link an entity to itself")
            .with_fix("choose two different entities"));
    }

    let existing = engine
        .outgoing_relations(source_entity.id, now)
        .map_err(|e| vault_failure("link", "failed to read existing relations", e))?
        .into_iter()
        .find(|relation| relation.target_id == target_entity.id && relation.kind == kind);
    if let Some(relation) = existing {
        return Ok(Outcome::new(
            "vault.link",
            format!(
                "link already exists\n  {} --{}--> {}  (#{}, confidence {:.2})",
                source_entity.name, kind, target_entity.name, relation.id, relation.confidence
            ),
            json!({
                "source": source_entity.name,
                "target": target_entity.name,
                "kind": kind,
                "relation_id": relation.id,
                "created": false,
                "reason": reason,
            }),
        ));
    }

    let relation_id = engine
        .add_relation(source_entity.id, target_entity.id, kind, confidence, now)
        .map_err(|e| vault_failure("link", "failed to create relation", e))?;
    let text = format!(
        "linked\n  {} --{}--> {}  (#{relation_id}, confidence {confidence:.2})\n  reason  {reason}",
        source_entity.name, kind, target_entity.name
    );
    Ok(Outcome::new(
        "vault.link",
        text,
        json!({
            "source": source_entity.name,
            "source_id": source_entity.id,
            "target": target_entity.name,
            "target_id": target_entity.id,
            "kind": kind,
            "confidence": confidence,
            "relation_id": relation_id,
            "created": true,
            "reason": reason,
            "next_commands": [
                format!("memnoth vault graph {}", source_entity.name),
                format!("memnoth vault contradictions --name {}", source_entity.name),
            ],
        }),
    ))
}

/// `memnoth vault unlink` — retract one relation, with a reason.
pub fn unlink(
    ctx: &AppContext,
    source: &str,
    target: &str,
    kind: &str,
    reason: &str,
) -> Result<Outcome, ErrorOutcome> {
    let engine = open_for(ctx, "unlink")?;
    let now = now_ms();
    let source_entity = find_one(&engine, source, now, "unlink")?;
    let target_entity = find_one(&engine, target, now, "unlink")?;
    let relation = engine
        .outgoing_relations(source_entity.id, now)
        .map_err(|e| vault_failure("unlink", "failed to read relations", e))?
        .into_iter()
        .find(|relation| relation.target_id == target_entity.id && relation.kind == kind)
        .ok_or_else(|| {
            ErrorOutcome::not_found(format!(
                "no live `{kind}` relation from {:?} to {:?}",
                source_entity.name, target_entity.name
            ))
            .with_fix(format!(
                "`memnoth vault graph {}` lists the relations that do exist",
                source_entity.name
            ))
        })?;

    engine
        .revoke_relation(relation.id, reason, now)
        .map_err(|e| vault_failure("unlink", "failed to revoke relation", e))?;

    let text = format!(
        "unlinked\n  {} --{}--> {}  (#{})\n  reason  {reason}",
        source_entity.name, kind, target_entity.name, relation.id
    );
    Ok(Outcome::new(
        "vault.unlink",
        text,
        json!({
            "source": source_entity.name,
            "target": target_entity.name,
            "kind": kind,
            "relation_id": relation.id,
            "revoked_at": now,
            "reason": reason,
            "next_commands": [
                format!("memnoth vault history {}", source_entity.name),
                format!("memnoth vault contradictions --name {}", source_entity.name),
            ],
        }),
    ))
}

/// `memnoth vault search` — FTS + graph search; the semantic arm is not built
/// into this binary, and saying so is part of the answer.
pub fn search(
    ctx: &AppContext,
    query: &[String],
    limit: usize,
    semantic: bool,
    at: Option<&str>,
) -> Result<Outcome, ErrorOutcome> {
    let query = query.join(" ");
    if query.trim().is_empty() {
        return Err(ErrorOutcome::usage("the query is empty"));
    }
    let instant = match at {
        Some(when) => parse_when(when).map_err(|e| {
            ErrorOutcome::new(ExitCode::Unexpected, format!("invalid --at value: {e}"))
                .with_fix("use RFC 3339, a date, or epoch milliseconds")
        })?,
        None => now_ms(),
    };
    let engine = open_for(ctx, "search")?;
    let limit = limit.max(1);
    let hits = engine
        .hybrid_search(&query, limit, instant)
        .map_err(|e| vault_failure("search", "failed to search the vault", e))?;

    let mut text = format!("search {query:?}\n");
    if semantic {
        text.push_str(
            "  semantic arm: not built in this binary (no embedding model); results are FTS + graph\n",
        );
    }
    let next_commands = if hits.is_empty() {
        text.push_str("  nothing in the vault matches\n");
        vec![
            "memnoth vault recall <query>".to_string(),
            "memnoth kg search <query>".to_string(),
        ]
    } else {
        for (entity, score) in &hits {
            text.push_str(&format!(
                "  {:<30} {:<9} {:.2}  {}\n",
                ellipsize(&entity.name, 30),
                entity.kind.as_str(),
                score,
                entity
                    .summary
                    .as_deref()
                    .unwrap_or("")
                    .lines()
                    .next()
                    .unwrap_or("")
            ));
        }
        vec![
            "memnoth vault asof --name <entity>".to_string(),
            "memnoth vault history <entity>".to_string(),
        ]
    };

    Ok(Outcome::new(
        "vault.search",
        text.trim_end(),
        json!({
            "query": query,
            "at": instant,
            "limit": limit,
            "semantic": {
                "requested": semantic,
                "available": false,
                "reason": "this build has no embedding model; the FTS + graph arms ran",
            },
            "hits": hits.iter().map(|(entity, score)| {
                let mut value = entity_json(entity);
                value["score"] = json!(score);
                value
            }).collect::<Vec<_>>(),
            "count": hits.len(),
            "next_commands": next_commands,
        }),
    ))
}

/// `memnoth vault export` — a portable document, JSON or Markdown.
pub fn export(
    ctx: &AppContext,
    output: Option<&str>,
    format: &str,
    include_history: bool,
    kind: Option<&str>,
) -> Result<Outcome, ErrorOutcome> {
    let format = format.trim().to_ascii_lowercase();
    if format != "json" && format != "markdown" && format != "md" {
        return Err(ErrorOutcome::usage(format!(
            "unknown export format {format:?}; use json or markdown"
        )));
    }
    let engine = open_for(ctx, "export")?;
    let now = now_ms();
    let kind_filter = kind.map(EntityKind::from_label);
    let entities: Vec<Entity> = read_entities(&engine, include_history)?
        .into_iter()
        .filter(|entity| kind_filter.is_none_or(|wanted| entity.kind == wanted))
        .collect();
    let relations: Vec<Relation> = read_relations(&engine, include_history)?;
    let names: std::collections::HashMap<i64, String> = entities
        .iter()
        .map(|entity| (entity.id, entity.name.clone()))
        .collect();

    let mut entity_values = Vec::new();
    let mut markdown = String::from("# memnoth vault export\n\n");
    markdown.push_str(&format!("- exported_at: {}\n", rfc3339(now)));
    markdown.push_str(&format!("- include_history: {include_history}\n\n"));
    for entity in &entities {
        let observations = read_observation_values(&engine, entity.id, now, include_history)?;
        let change_reason: Option<String> = engine
            .connection()
            .query_row(
                "SELECT change_reason FROM entity_versions WHERE entity_id = ?1 \
                 ORDER BY id DESC LIMIT 1",
                params![entity.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| vault_failure("export", "failed to read a change reason", e))?
            .flatten();
        let metadata: Value = serde_json::from_str(&entity.metadata).unwrap_or(Value::Null);
        entity_values.push(json!({
            "id": entity.id,
            "kind": entity.kind.as_str(),
            "name": entity.name,
            "canonical_name": entity.canonical_name,
            "summary": entity.summary,
            "confidence": entity.confidence,
            "valid_from": entity.valid_from,
            "valid_from_iso": rfc3339(entity.valid_from),
            "valid_to": entity.valid_to,
            "metadata": metadata,
            "change_reason": change_reason,
            "observations": observations,
        }));
        markdown.push_str(&format!("## entity: {}\n", escape_markdown(&entity.name)));
        markdown.push_str(&format!("kind: {}\n", entity.kind.as_str()));
        markdown.push_str(&format!("confidence: {:.2}\n", entity.confidence));
        markdown.push_str(&format!(
            "summary: {}\n",
            escape_markdown(entity.summary.as_deref().unwrap_or(""))
        ));
        markdown.push_str(&format!("valid_from: {}\n", entity.valid_from));
        if let Some(to) = entity.valid_to {
            markdown.push_str(&format!("valid_to: {}\n", to));
        }
        markdown.push_str(&format!("metadata: {metadata}\n"));
        if let Some(reason) = &change_reason {
            markdown.push_str(&format!("change_reason: {}\n", escape_markdown(reason)));
        }
        for observation in &observations {
            markdown.push_str(&format!(
                "- [{} {:.2}] {}\n",
                observation["kind"].as_str().unwrap_or("fact"),
                observation["confidence"].as_f64().unwrap_or(0.9),
                escape_markdown(observation["content"].as_str().unwrap_or_default())
            ));
            // Observation-level clocks travel beside the fact, so a Markdown
            // round-trip keeps the window and attribution too.
            markdown.push_str(&format!(
                "  observation_valid_from: {}\n",
                observation["valid_from"].as_i64().unwrap_or(0)
            ));
            if let Some(to) = observation["valid_to"].as_i64() {
                markdown.push_str(&format!("  observation_valid_to: {to}\n"));
            }
            if let Some(at) = observation["recorded_at"].as_i64() {
                markdown.push_str(&format!("  observation_recorded_at: {at}\n"));
            }
            markdown.push_str(&format!(
                "  observation_provenance: {}\n",
                observation["provenance"]
            ));
        }
        markdown.push('\n');
    }

    let mut relation_values = Vec::new();
    for relation in &relations {
        let (Some(source), Some(target)) = (
            names.get(&relation.source_id),
            names.get(&relation.target_id),
        ) else {
            continue;
        };
        relation_values.push(json!({
            "id": relation.id,
            "source": source,
            "target": target,
            "kind": relation.kind,
            "confidence": relation.confidence,
            "valid_from": relation.valid_from,
            "valid_to": relation.valid_to,
        }));
        markdown.push_str(&format!(
            "## relation: {} -> {}\nkind: {}\nconfidence: {:.2}\n\n",
            escape_markdown(source),
            escape_markdown(target),
            relation.kind,
            relation.confidence
        ));
    }

    let document = serde_json::json!({
        "version": 1,
        "format": "memnoth-vault",
        "exported_at": now,
        "exported_at_iso": rfc3339(now),
        "include_history": include_history,
        "entities": entity_values,
        "relations": relation_values,
    });
    let rendered = if format == "json" {
        serde_json::to_string_pretty(&document)
            .map_err(|e| vault_failure("export", "failed to render JSON", e))?
    } else {
        markdown
    };

    let (text, path) = match output {
        Some(path) => {
            if let Some(parent) = Path::new(path)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
            {
                std::fs::create_dir_all(parent)
                    .map_err(|e| vault_failure("export", "failed to create output directory", e))?;
            }
            std::fs::write(path, &rendered)
                .map_err(|e| vault_failure("export", "failed to write export", e))?;
            (
                format!(
                    "exported\n  path       {path}\n  format     {format}\n  entities   {}\n  relations  {}\n  bytes      {}",
                    document["entities"].as_array().map(Vec::len).unwrap_or(0),
                    document["relations"].as_array().map(Vec::len).unwrap_or(0),
                    human_bytes(rendered.len() as u64),
                ),
                Some(path.to_string()),
            )
        }
        None => (rendered.clone(), None),
    };

    Ok(Outcome::new(
        "vault.export",
        text,
        json!({
            "format": format,
            "path": path,
            "entities": document["entities"].as_array().map(Vec::len).unwrap_or(0),
            "relations": document["relations"].as_array().map(Vec::len).unwrap_or(0),
            "include_history": include_history,
            "bytes": rendered.len(),
            "next_commands": [
                "memnoth vault import --input <file>",
                "memnoth vault status",
            ],
        }),
    ))
}

/// `memnoth vault import` — the inverse of `export`, with a dry run.
pub fn import(
    ctx: &AppContext,
    input: Option<&str>,
    format: &str,
    dry_run: bool,
    on_conflict: &str,
) -> Result<Outcome, ErrorOutcome> {
    let format = format.trim().to_ascii_lowercase();
    if format != "json" && format != "markdown" && format != "md" {
        return Err(ErrorOutcome::usage(format!(
            "unknown import format {format:?}; use json or markdown"
        )));
    }
    if !["skip", "overwrite", "merge"].contains(&on_conflict) {
        return Err(ErrorOutcome::usage(format!(
            "unknown conflict strategy {on_conflict:?}; use skip, overwrite or merge"
        )));
    }
    let raw = match input {
        Some(path) => std::fs::read_to_string(path)
            .map_err(|e| vault_failure("import", "failed to read the import file", e))?,
        None => {
            let mut buffer = String::new();
            std::io::stdin()
                .read_to_string(&mut buffer)
                .map_err(|e| vault_failure("import", "failed to read stdin", e))?;
            buffer
        }
    };
    let (entities, relations) = if format == "json" {
        parse_json_import(&raw)?
    } else {
        parse_markdown_import(&raw)?
    };

    let engine = open_for(ctx, "import")?;
    let now = now_ms();
    let mut created = 0usize;
    let mut overwritten = 0usize;
    let mut merged = 0usize;
    let mut skipped = 0usize;
    let mut observations_added = 0usize;
    let mut relations_added = 0usize;

    // Name → row id for the entities this import wrote. Resolving a relation
    // against `now` would miss a generation whose window has already closed.
    let mut imported_ids: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    // Exporting-vault row id -> the row this import created for it, and the
    // created rows whose lineage links still need translating.
    let mut created_ids: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
    let mut created_rows: Vec<(i64, &ImportEntity)> = Vec::new();

    for entity in &entities {
        validate_import_entity(entity, "import")?;
        let existing = engine
            .find_entities_by_name(&entity.name, now)
            .map_err(|e| vault_failure("import", "failed to look up an entity", e))?
            .into_iter()
            .next();
        // A forgotten entry has no current version, so the current-only lookup
        // above never sees it. Match a closed generation by name, kind and
        // window so re-importing the same export is idempotent instead of
        // adding another copy each time.
        let existing_closed: Option<i64> = if existing.is_none() {
            engine
                .connection()
                .query_row(
                    "SELECT id FROM entities WHERE name = ?1 AND kind = ?2 AND valid_from = ?3 AND valid_to IS ?4 ORDER BY id LIMIT 1",
                    params![
                        entity.name,
                        EntityKind::from_label(&entity.kind).as_str(),
                        normalize_instant(entity.valid_from.unwrap_or(now)),
                        entity.valid_to.map(normalize_instant)
                    ],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| vault_failure("import", "failed to look up a forgotten entity", e))?
        } else {
            None
        };
        let entity_id = match existing {
            None if existing_closed.is_some() => {
                skipped += 1;
                imported_ids.insert(entity.name.clone(), existing_closed.unwrap_or(0));
                continue;
            }
            Some(existing) => match on_conflict {
                "skip" => {
                    skipped += 1;
                    continue;
                }
                "overwrite" => {
                    overwritten += 1;
                    if dry_run {
                        existing.id
                    } else {
                        engine
                            .supersede_entity(
                                existing.id,
                                None,
                                Some(&entity.name),
                                entity.summary.as_deref(),
                                Some(entity.confidence),
                                "vault import overwrite",
                                now,
                            )
                            .map_err(|e| {
                                vault_failure("import", "failed to overwrite an entity", e)
                            })?
                    }
                }
                _ => {
                    merged += 1;
                    existing.id
                }
            },
            None => {
                created += 1;
                if dry_run {
                    0
                } else {
                    // The dedicated ingest path writes the full window and
                    // metadata lineage. `add_entity` + a same-instant supersede
                    // only to attach a summary produced two incarnations of a
                    // single exported generation, and lost its close instant.
                    // Lineage links are written after every entity exists,
                    // translated to this vault's ids (see below). Copied
                    // verbatim they named rows by the exporting vault's ids:
                    // a belief claimed to supersede itself, or a row that
                    // did not exist yet and later became an unrelated belief.
                    let mut metadata = entity.metadata.clone();
                    if let Some(object) = metadata.as_object_mut() {
                        for key in LINEAGE_KEYS {
                            object.remove(key);
                        }
                    }
                    let id = engine
                        .add_entity_full(
                            EntityKind::from_label(&entity.kind),
                            &entity.name,
                            entity.summary.as_deref(),
                            entity.confidence,
                            entity.valid_from.unwrap_or(now),
                            entity.valid_to,
                            &metadata.to_string(),
                        )
                        .map_err(|e| vault_failure("import", "failed to create an entity", e))?;
                    if let Some(source_id) = entity.source_id {
                        created_ids.insert(source_id, id);
                    }
                    created_rows.push((id, entity));
                    if let Some(reason) = &entity.change_reason {
                        engine
                            .record_entity_version(
                                id,
                                &json!({
                                    "name": entity.name,
                                    "summary": entity.summary,
                                })
                                .to_string(),
                                entity.valid_from.unwrap_or(now),
                                entity.valid_to,
                                Some(reason),
                            )
                            .map_err(|e| {
                                vault_failure("import", "failed to record a change reason", e)
                            })?;
                    }
                    id
                }
            }
        };
        imported_ids.insert(entity.name.clone(), entity_id);
        if dry_run || entity_id == 0 {
            observations_added += entity.observations.len();
            continue;
        }
        for observation in &entity.observations {
            engine
                .add_observation_full(
                    entity_id,
                    &observation.content,
                    &observation.kind,
                    observation.confidence,
                    observation.valid_from.unwrap_or(now),
                    observation.valid_to,
                    observation.recorded_at,
                    &import_provenance(observation),
                )
                .map_err(|e| vault_failure("import", "failed to record an observation", e))?;
            observations_added += 1;
        }
    }

    if !dry_run {
        relink_imported_lineage(&engine, &created_rows, &created_ids)?;
    }

    for relation in &relations {
        let source = imported_ids.get(&relation.source).copied().or_else(|| {
            engine
                .find_entities_by_name(&relation.source, now)
                .ok()
                .and_then(|rows| rows.first().map(|entity| entity.id))
        });
        let target = imported_ids.get(&relation.target).copied().or_else(|| {
            engine
                .find_entities_by_name(&relation.target, now)
                .ok()
                .and_then(|rows| rows.first().map(|entity| entity.id))
        });
        let (Some(source), Some(target)) = (source, target) else {
            skipped += 1;
            continue;
        };
        if dry_run {
            relations_added += 1;
            continue;
        }
        let exists = engine
            .outgoing_relations(source, relation.valid_from.unwrap_or(now))
            .map_err(|e| vault_failure("import", "failed to read relations", e))?
            .into_iter()
            .any(|edge| edge.target_id == target && edge.kind == relation.kind);
        if exists {
            continue;
        }
        engine
            .add_relation_at(
                source,
                target,
                &relation.kind,
                relation.confidence,
                relation.valid_from.unwrap_or(now),
                relation.valid_to,
                "{}",
                "{}",
            )
            .map_err(|e| vault_failure("import", "failed to create a relation", e))?;
        relations_added += 1;
    }

    let heading = if dry_run {
        "import dry run: nothing was written"
    } else {
        "imported"
    };
    let text = format!(
        "{heading}\n  created        {created}\n  overwritten    {overwritten}\n  merged         {merged}\n  skipped        {skipped}\n  observations   {observations_added}\n  relations      {relations_added}"
    );
    Ok(Outcome::new(
        "vault.import",
        text,
        json!({
            "dry_run": dry_run,
            "format": format,
            "on_conflict": on_conflict,
            "created": created,
            "overwritten": overwritten,
            "merged": merged,
            "skipped": skipped,
            "observations": observations_added,
            "relations": relations_added,
            "next_commands": [
                "memnoth vault status",
                "memnoth vault contradictions",
            ],
        }),
    ))
}

/// Metadata keys that name another entity row by id.
const LINEAGE_KEYS: [&str; 2] = ["supersedes", "superseded_by"];

/// Finish the rows an import created: translate their lineage links and settle
/// their creation instant.
///
/// A link to a row the same import created is rewritten to that row's id here;
/// a link to a row the export did not carry is dropped, because no id in this
/// vault means that row. The creation instant moves back to the earliest
/// `recorded_at` among the row's imported facts: an exported fact keeps the
/// instant it was first recorded, and a row stamped "created now" made every
/// one of them read as recorded before its belief existed (MI-8).
fn relink_imported_lineage(
    engine: &MemoryEngine,
    created_rows: &[(i64, &ImportEntity)],
    created_ids: &std::collections::HashMap<i64, i64>,
) -> Result<(), ErrorOutcome> {
    let conn = engine.connection();
    for (id, entity) in created_rows {
        let links: Vec<(&str, i64)> = LINEAGE_KEYS
            .iter()
            .filter_map(|key| {
                let source = entity.metadata.get(*key)?.as_i64()?;
                Some((*key, *created_ids.get(&source)?))
            })
            .collect();
        if !links.is_empty() {
            let current: String = conn
                .query_row(
                    "SELECT metadata FROM entities WHERE id = ?1",
                    params![id],
                    |row| row.get(0),
                )
                .map_err(|e| vault_failure("import", "failed to read imported metadata", e))?;
            let mut metadata: Value = serde_json::from_str(&current).unwrap_or_else(|_| json!({}));
            if !metadata.is_object() {
                metadata = json!({});
            }
            for (key, target) in links {
                metadata[key] = json!(target);
            }
            conn.execute(
                "UPDATE entities SET metadata = ?1 WHERE id = ?2",
                params![metadata.to_string(), id],
            )
            .map_err(|e| vault_failure("import", "failed to link imported lineage", e))?;
        }
        conn.execute(
            "UPDATE entities SET created_at = MIN(created_at, \
                 COALESCE((SELECT MIN(recorded_at) FROM observations WHERE entity_id = ?1), \
                          created_at)) \
             WHERE id = ?1",
            params![id],
        )
        .map_err(|e| vault_failure("import", "failed to date an imported entity", e))?;
    }
    Ok(())
}

/// `memnoth vault gc` — close observations beyond the newest `keep` per entity.
pub fn gc(ctx: &AppContext, keep: usize, apply: bool) -> Result<Outcome, ErrorOutcome> {
    if keep == 0 {
        return Err(ErrorOutcome::usage("--keep must be at least 1"));
    }
    let engine = open_for(ctx, "gc")?;
    let conn = engine.connection();
    let now = now_ms();
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY entity_id ORDER BY valid_from DESC, id DESC) AS rn FROM observations WHERE valid_to IS NULL) WHERE rn > ?1",
            params![keep as i64],
            |row| row.get(0),
        )
        .map_err(|e| vault_failure("gc", "failed to count stale observations", e))?;

    if apply && count > 0 {
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| vault_failure("gc", "failed to open a transaction", e))?;
        tx.execute(
            "UPDATE observations SET valid_to = ?1 WHERE id IN (SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY entity_id ORDER BY valid_from DESC, id DESC) AS rn FROM observations WHERE valid_to IS NULL) WHERE rn > ?2)",
            params![now, keep as i64],
        )
        .map_err(|e| vault_failure("gc", "failed to close stale observations", e))?;
        tx.commit()
            .map_err(|e| vault_failure("gc", "failed to commit", e))?;
    }

    let text = if apply {
        format!("gc\n  kept per entity  {keep}\n  closed           {count}")
    } else {
        format!(
            "gc dry run\n  kept per entity  {keep}\n  would close      {count}\n\nrun with --apply to close them"
        )
    };
    Ok(Outcome::new(
        "vault.gc",
        text,
        json!({
            "keep": keep,
            "apply": apply,
            "closed": if apply { count } else { 0 },
            "would_close": count,
            "next_commands": ["memnoth vault gc --apply", "memnoth vault status"],
        }),
    ))
}

/// `memnoth vault prune` — remove superseded entities past retention.
pub fn prune(ctx: &AppContext, keep_days: u32, apply: bool) -> Result<Outcome, ErrorOutcome> {
    if keep_days == 0 {
        return Err(ErrorOutcome::usage("--keep-days must be at least 1"));
    }
    let engine = open_for(ctx, "prune")?;
    let conn = engine.connection();
    let cutoff = now_ms() - i64::from(keep_days) * 86_400_000;
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM entities WHERE valid_to IS NOT NULL AND valid_to < ?1",
            params![cutoff],
            |row| row.get(0),
        )
        .map_err(|e| vault_failure("prune", "failed to count superseded entities", e))?;

    if apply && count > 0 {
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| vault_failure("prune", "failed to open a transaction", e))?;
        for statement in [
            "DELETE FROM memory_links WHERE source_id IN (SELECT id FROM entities WHERE valid_to IS NOT NULL AND valid_to < ?1) OR target_id IN (SELECT id FROM entities WHERE valid_to IS NOT NULL AND valid_to < ?1)",
            // relation_versions has an FK to relations: deleting the edge
            // first failed with FOREIGN KEY constraint failed and rolled the
            // whole prune back. Children go before parents.
            "DELETE FROM relation_versions WHERE relation_id IN (SELECT id FROM relations WHERE source_id IN (SELECT id FROM entities WHERE valid_to IS NOT NULL AND valid_to < ?1) OR target_id IN (SELECT id FROM entities WHERE valid_to IS NOT NULL AND valid_to < ?1))",
            "DELETE FROM relations WHERE source_id IN (SELECT id FROM entities WHERE valid_to IS NOT NULL AND valid_to < ?1) OR target_id IN (SELECT id FROM entities WHERE valid_to IS NOT NULL AND valid_to < ?1)",
            // An accepted proposal points at an observation; unlink it rather
            // than deleting the decision that created the fact.
            "UPDATE proposals SET observation_id = NULL WHERE observation_id IN (SELECT id FROM observations WHERE entity_id IN (SELECT id FROM entities WHERE valid_to IS NOT NULL AND valid_to < ?1))",
            "DELETE FROM observations WHERE entity_id IN (SELECT id FROM entities WHERE valid_to IS NOT NULL AND valid_to < ?1)",
            "DELETE FROM entity_versions WHERE entity_id IN (SELECT id FROM entities WHERE valid_to IS NOT NULL AND valid_to < ?1)",
            "DELETE FROM access_stats WHERE entity_id IN (SELECT id FROM entities WHERE valid_to IS NOT NULL AND valid_to < ?1)",
            "DELETE FROM entity_aliases WHERE entity_id IN (SELECT id FROM entities WHERE valid_to IS NOT NULL AND valid_to < ?1)",
            "DELETE FROM entities WHERE valid_to IS NOT NULL AND valid_to < ?1",
        ] {
            tx.execute(statement, params![cutoff])
                .map_err(|e| vault_failure("prune", "failed to prune superseded rows", e))?;
        }
        tx.commit()
            .map_err(|e| vault_failure("prune", "failed to commit", e))?;
        rebuild_fts(&engine)?;
    }

    let text = if apply {
        format!("pruned\n  retention  {keep_days} days\n  removed    {count} entities")
    } else {
        format!(
            "prune dry run\n  retention       {keep_days} days\n  would remove    {count} entities\n\nrun with --apply to remove them"
        )
    };
    Ok(Outcome::new(
        "vault.prune",
        text,
        json!({
            "keep_days": keep_days,
            "apply": apply,
            "cutoff": cutoff,
            "removed": if apply { count } else { 0 },
            "would_remove": count,
            "next_commands": ["memnoth vault prune --apply", "memnoth vault status"],
        }),
    ))
}

/// `memnoth vault reindex` — rebuild the FTS index; embeddings are not built.
pub fn reindex(ctx: &AppContext, embeddings: bool, full: bool) -> Result<Outcome, ErrorOutcome> {
    let engine = open_for(ctx, "reindex")?;
    rebuild_fts(&engine)?;
    if full {
        engine
            .connection()
            .execute_batch("VACUUM;")
            .map_err(|e| vault_failure("reindex", "failed to vacuum the vault", e))?;
    }
    let stats = engine
        .stats()
        .map_err(|e| vault_failure("reindex", "failed to read vault stats", e))?;
    let text = format!(
        "reindexed\n  entities_fts       {} rows\n  observations_fts   {} rows\n  embeddings         {}",
        stats.entities_total,
        stats.observations_total,
        if embeddings {
            "requested, but this build has no embedding model"
        } else {
            "not requested"
        }
    );
    Ok(Outcome::new(
        "vault.reindex",
        text,
        json!({
            "fts_rebuilt": true,
            "vacuumed": full,
            "entities": stats.entities_total,
            "observations": stats.observations_total,
            "embeddings": {
                "requested": embeddings,
                "rebuilt": false,
                "reason": "this build has no embedding model",
            },
            "next_commands": ["memnoth vault status", "memnoth kg index"],
        }),
    ))
}

/// `memnoth vault stats` — counters, size, optional daily growth.
pub fn stats(ctx: &AppContext, json_output: bool, growth: bool) -> Result<Outcome, ErrorOutcome> {
    let engine = open_for(ctx, "stats")?;
    let stats = engine
        .stats()
        .map_err(|e| vault_failure("stats", "failed to read vault stats", e))?;
    let bytes = std::fs::metadata(&ctx.vault_path)
        .map(|meta| meta.len())
        .unwrap_or(0);
    let buckets: Vec<(String, i64)> = if growth {
        let mut stmt = engine
            .connection()
            .prepare(
                "SELECT date(valid_from / 1000, 'unixepoch') AS day, COUNT(*) \
                 FROM entities GROUP BY day ORDER BY day DESC LIMIT 30",
            )
            .map_err(|e| vault_failure("stats", "failed to prepare the growth query", e))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    row.get::<_, i64>(1)?,
                ))
            })
            .map_err(|e| vault_failure("stats", "failed to read growth", e))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| vault_failure("stats", "failed to read growth", e))?
    } else {
        Vec::new()
    };

    let mut text = format!(
        "vault stats\n  entities     {} current / {} total\n  relations    {} current / {} total\n  observations {}\n  bytes        {}",
        stats.entities_current,
        stats.entities_total,
        stats.relations_current,
        stats.relations_total,
        stats.observations_total,
        human_bytes(bytes),
    );
    if growth && !buckets.is_empty() {
        text.push_str("\n\ngrowth (entities per day)\n");
        for (day, count) in &buckets {
            text.push_str(&format!("  {day}  {count}\n"));
        }
    }

    let data = json!({
        "entities_current": stats.entities_current,
        "entities_total": stats.entities_total,
        "relations_current": stats.relations_current,
        "relations_total": stats.relations_total,
        "observations_total": stats.observations_total,
        "bytes": bytes,
        "growth": buckets.iter().map(|(day, count)| json!({"day": day, "entities": count})).collect::<Vec<_>>(),
    });
    let text = if json_output {
        serde_json::to_string_pretty(&data).unwrap_or_default()
    } else {
        text
    };
    Ok(Outcome::new("vault.stats", text, data))
}

/// `memnoth vault backup` — a point-in-time copy of the vault file.
pub fn backup(
    ctx: &AppContext,
    output: &str,
    include_wal: bool,
    compress: bool,
) -> Result<Outcome, ErrorOutcome> {
    if !ctx.vault_path.exists() {
        return Err(ErrorOutcome::not_found(format!(
            "no vault at {}; run `memnoth vault init` first",
            ctx.vault_path.display()
        )));
    }
    let target = PathBuf::from(output);
    if target == ctx.vault_path {
        return Err(ErrorOutcome::usage(
            "the backup path is the vault itself; choose another file",
        ));
    }
    if let Some(parent) = target.parent().filter(|path| !path.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| vault_failure("backup", "failed to create the backup directory", e))?;
    }

    let engine = open_for(ctx, "backup")?;
    engine
        .checkpoint()
        .map_err(|e| vault_failure("backup", "failed to checkpoint the WAL", e))?;
    let copied = if compress {
        // gzip the SQLite file itself. WAL sidecars are not compressed: they
        // are loose files next to the main backup and belong to the
        // uncompressed layout, so they are skipped below and said so in
        // the output.
        let mut source = std::fs::File::open(&ctx.vault_path)
            .map_err(|e| vault_failure("backup", "failed to open the vault", e))?;
        let dest = std::fs::File::create(&target)
            .map_err(|e| vault_failure("backup", "failed to create the backup file", e))?;
        let mut encoder = flate2::write::GzEncoder::new(dest, flate2::Compression::default());
        std::io::copy(&mut source, &mut encoder)
            .map_err(|e| vault_failure("backup", "failed to compress the vault", e))?;
        encoder
            .finish()
            .map_err(|e| vault_failure("backup", "failed to finish the gzip backup", e))?
            .metadata()
            .map_err(|e| vault_failure("backup", "failed to stat the backup", e))?
            .len()
    } else {
        std::fs::copy(&ctx.vault_path, &target)
            .map_err(|e| vault_failure("backup", "failed to copy the vault", e))?
    };

    let mut sidecars = Vec::new();
    if include_wal && !compress {
        for suffix in ["-wal", "-shm"] {
            let source = PathBuf::from(format!("{}{suffix}", ctx.vault_path.display()));
            if !source.exists() {
                continue;
            }
            let destination = PathBuf::from(format!("{}{suffix}", target.display()));
            std::fs::copy(&source, &destination)
                .map_err(|e| vault_failure("backup", "failed to copy a WAL sidecar", e))?;
            sidecars.push(destination.display().to_string());
        }
    }

    let text = format!(
        "backed up\n  from     {}\n  to       {}\n  bytes    {}\n  sidecars {}{}",
        ctx.vault_path.display(),
        target.display(),
        human_bytes(copied),
        if sidecars.is_empty() {
            "none".to_string()
        } else {
            sidecars.join(", ")
        },
        if compress {
            "\n  gzip     yes (WAL sidecars skipped; restore detects gzip by magic bytes)"
        } else {
            ""
        }
    );
    Ok(Outcome::new(
        "vault.backup",
        text,
        json!({
            "from": ctx.vault_path.display().to_string(),
            "to": target.display().to_string(),
            "bytes": copied,
            "include_wal": include_wal && !compress,
            "compressed": compress,
            "sidecars": sidecars,
            "next_commands": [format!("memnoth vault restore --input {}", target.display())],
        }),
    ))
}

/// Stage a restore candidate as a unique sibling of `live`, streaming from
/// `source` (decoding gzip when the backup is compressed).
///
/// Returns the byte count, the expected FNV-1a-64 of the bytes written, and
/// the stage path. The stage is flushed and fsynced before this returns, so a
/// later swap only ever renames bytes that are already durable.
fn stage_restore_bytes(
    source: &Path,
    live: &Path,
    compressed: bool,
) -> Result<(u64, String, PathBuf), ErrorOutcome> {
    let parent = live.parent().unwrap_or_else(|| Path::new("."));
    let name = live
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "vault".to_owned());
    let stage = parent.join(format!(".{name}.{}.stage", uuid::Uuid::new_v4()));
    // A restored vault keeps the permissions of the vault it replaces.
    let permissions = std::fs::metadata(live).ok().map(|meta| meta.permissions());

    let mut hasher = crate::staged_restore::Checksum::new();
    let mut written = 0u64;
    {
        use std::io::Write as _;
        let file = std::fs::File::open(source)
            .map_err(|e| vault_failure("restore", "failed to open the backup", e))?;
        let mut reader: Box<dyn Read> = if compressed {
            Box::new(flate2::read::GzDecoder::new(file))
        } else {
            Box::new(file)
        };
        let mut dest = std::fs::File::create(&stage)
            .map_err(|e| vault_failure("restore", "failed to create the restore stage", e))?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let read = reader
                .read(&mut buf)
                .map_err(|e| vault_failure("restore", "failed to read the backup", e))?;
            if read == 0 {
                break;
            }
            dest.write_all(&buf[..read])
                .map_err(|e| vault_failure("restore", "failed to write the restore stage", e))?;
            hasher.update(&buf[..read]);
            written += read as u64;
        }
        dest.flush()
            .map_err(|e| vault_failure("restore", "failed to flush the restore stage", e))?;
        dest.sync_all()
            .map_err(|e| vault_failure("restore", "failed to fsync the restore stage", e))?;
    }
    if let Some(permissions) = permissions {
        std::fs::set_permissions(&stage, permissions)
            .map_err(|e| vault_failure("restore", "failed to set restore stage permissions", e))?;
    }
    Ok((written, hasher.finish(), stage))
}

/// Re-read the staged file and compare its FNV-1a-64 with `expected`.
///
/// This hashes the bytes as they sit in the stage file, not the writer's
/// buffer: the stage file is what the swap would install.
fn verify_restore_stage(stage: &Path, expected: &str) -> Result<bool, ErrorOutcome> {
    let file = std::fs::File::open(stage)
        .map_err(|e| vault_failure("restore", "failed to re-read the restore stage", e))?;
    let mut hasher = crate::staged_restore::Checksum::new();
    let mut buf = [0u8; 64 * 1024];
    let mut reader = std::io::BufReader::new(file);
    loop {
        let read = reader
            .read(&mut buf)
            .map_err(|e| vault_failure("restore", "failed to re-read the restore stage", e))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hasher.finish() == expected)
}

/// Atomically rename a verified stage over `live` and fsync the parent.
fn swap_restore_stage(stage: &Path, live: &Path) -> Result<(), ErrorOutcome> {
    std::fs::rename(stage, live)
        .map_err(|e| vault_failure("restore", "failed to swap the verified stage into place", e))?;
    // Make the rename durable. Windows std cannot open a directory as a File
    // (it needs FILE_FLAG_BACKUP_SEMANTICS), so there the parent sync is
    // best-effort; the staged file itself was already fsynced above.
    if let Some(dir) = live
        .parent()
        .and_then(|parent| std::fs::File::open(parent).ok())
    {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// `memnoth vault restore` — replace the vault from a verified backup.
///
/// P0-14 adopts the `staged_restore` core against real files: the candidate
/// is written to a unique sibling, flushed and fsynced, re-read and checked
/// with the core's FNV-1a-64, and only then renamed over the live vault with
/// the parent fsynced. Live is never truncated in place: a checksum mismatch
/// discards the stage and leaves live byte-identical, and a missing live
/// vault is refused before anything is created.
///
/// Honest limitation: this FNV check proves the staged bytes are the bytes
/// we meant to write. It is not a signature and there is no signed tail
/// checkpoint here, so an audit-log tail truncation remains undetectable
/// (`crates/memnoth-engine/src/audit.rs:809-816`). "Restored" means the
/// staged bytes are intact, not that the audit trail is complete.
pub fn restore(
    ctx: &AppContext,
    input: &str,
    verify: bool,
    force: bool,
) -> Result<Outcome, ErrorOutcome> {
    let source = PathBuf::from(input);
    if !source.exists() {
        return Err(ErrorOutcome::not_found(format!(
            "no backup at {}",
            source.display()
        )));
    }
    if !ctx.vault_path.exists() {
        // `refused_missing_live`: no target to replace, so create nothing —
        // no stage, no parent directory, no vault file.
        return Err(ErrorOutcome::new(
            ExitCode::Conflict,
            format!(
                "{}: no live vault at {} to restore over",
                crate::staged_restore::OUTCOME_REFUSED_MISSING_LIVE,
                ctx.vault_path.display()
            ),
        )
        .with_fix("run `memnoth vault init` first, then re-run restore with --force"));
    }
    if !force {
        // The request is valid; the state is in the way. Retrying the same
        // command against the same vault will keep failing, while `--force`
        // (after checking the backup) succeeds, which is exit 6, not 2.
        return Err(ErrorOutcome::conflict(format!(
            "a vault already exists at {}; restore would replace it",
            ctx.vault_path.display()
        ))
        .with_fix("re-run with --force after checking the backup"));
    }
    // A gzipped backup is recognised by its magic bytes, not its name; the
    // pre-copy SQLite check cannot run on it, so the post-swap integrity
    // check below is the verification for that path.
    let compressed = is_gzip(&source);
    if verify && !compressed {
        verify_sqlite(&source)?;
    }

    let safety = PathBuf::from(format!("{}.pre-restore", ctx.vault_path.display()));
    if let Ok(conn) = rusqlite::Connection::open(&ctx.vault_path) {
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
    std::fs::copy(&ctx.vault_path, &safety)
        .map_err(|e| vault_failure("restore", "failed to save the current vault", e))?;
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{suffix}", ctx.vault_path.display()));
        let _ = std::fs::remove_file(sidecar);
    }
    if let Some(parent) = ctx.vault_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| vault_failure("restore", "failed to create the vault directory", e))?;
    }

    // Stage first. Live is untouched at this point, so anything that fails
    // below leaves it byte-identical to its pre-restore contents.
    let (copied, expected, stage) = stage_restore_bytes(&source, &ctx.vault_path, compressed)?;

    let verified = match verify_restore_stage(&stage, &expected) {
        Ok(verified) => verified,
        Err(err) => {
            let _ = std::fs::remove_file(&stage);
            return Err(err);
        }
    };
    if !verified {
        // Rollback: discard the rejected stage. Live was never written.
        let _ = std::fs::remove_file(&stage);
        return Err(ErrorOutcome::new(
            ExitCode::Unexpected,
            format!(
                "{}: staged checksum mismatch; live vault at {} is unchanged",
                crate::staged_restore::OUTCOME_REFUSED_CHECKSUM_MISMATCH,
                ctx.vault_path.display()
            ),
        )
        .with_fix("re-check the backup and retry; the rejected stage was discarded"));
    }

    if let Err(err) = swap_restore_stage(&stage, &ctx.vault_path) {
        let _ = std::fs::remove_file(&stage);
        return Err(err);
    }

    if verify {
        let engine = open_for(ctx, "restore")?;
        let check = engine
            .integrity_check()
            .map_err(|e| vault_failure("restore", "restored vault failed to open", e))?;
        if check != "ok" {
            return Err(ErrorOutcome::new(
                ExitCode::Unexpected,
                "restored vault failed its integrity check",
            )
            .with_cause(check)
            .with_fix("the previous vault is still at the .pre-restore path"));
        }
    }

    let text = format!(
        "restored\n  from     {}\n  to       {}\n  bytes    {}\n  verified {}\n  safety   {}",
        source.display(),
        ctx.vault_path.display(),
        human_bytes(copied),
        verify,
        if safety.exists() {
            safety.display().to_string()
        } else {
            "none (no previous vault)".to_string()
        }
    );
    Ok(Outcome::new(
        "vault.restore",
        text,
        json!({
            "from": source.display().to_string(),
            "to": ctx.vault_path.display().to_string(),
            "bytes": copied,
            "compressed": compressed,
            "verified": verify,
            "safety_copy": safety.exists().then(|| safety.display().to_string()),
            "next_commands": ["memnoth vault status", "memnoth vault stats"],
        }),
    ))
}

/// Resolve `--at` the same way every temporal verb does.
fn resolve_instant(at: Option<&str>, action: &'static str) -> Result<i64, ErrorOutcome> {
    match at {
        Some(when) => parse_when(when).map_err(|e| {
            ErrorOutcome::new(ExitCode::Unexpected, format!("invalid --at value: {e}"))
                .with_cause("unrecognized date format")
                .with_fix(
                    "use RFC 3339 (2026-09-01T00:00:00Z), a date (2026-09-01), or epoch milliseconds",
                )
                .with_docs_url(crate::context::docs_url(&format!("vault/{action}")))
        }),
        None => Ok(now_ms()),
    }
}

/// A name folded to the form duplicate detection compares: case, whitespace and
/// punctuation do not make two spellings of one entity different.
fn folded_name(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Relations pointing at one entity, in the same shape and window as
/// `outgoing_relations`.
fn incoming_edges(
    engine: &MemoryEngine,
    entity_id: i64,
    at: i64,
) -> Result<Vec<(i64, i64, String, f64)>, ErrorOutcome> {
    let mut stmt = engine
        .connection()
        .prepare(
            "SELECT source_id, kind, confidence FROM relations
             WHERE target_id = ?1 AND revoked_at IS NULL AND valid_from <= ?2
               AND (valid_to IS NULL OR valid_to > ?2)
             ORDER BY kind, source_id",
        )
        .map_err(|e| vault_failure("graph", "failed to read relations", e))?;
    let rows = stmt
        .query_map(params![entity_id, at], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, f64>(2)?,
            ))
        })
        .map_err(|e| vault_failure("graph", "failed to read relations", e))?;
    let mut edges = Vec::new();
    for row in rows {
        let (source_id, kind, confidence) =
            row.map_err(|e| vault_failure("graph", "failed to read relations", e))?;
        edges.push((source_id, entity_id, kind, confidence));
    }
    Ok(edges)
}

fn entity_name(engine: &MemoryEngine, entity_id: i64) -> Option<String> {
    engine
        .connection()
        .query_row(
            "SELECT name FROM entities WHERE id = ?1",
            params![entity_id],
            |row| row.get::<_, String>(0),
        )
        .ok()
}

/// `memnoth vault merge` — fold one entity into another, keeping the history.
pub fn merge(
    ctx: &AppContext,
    from: &str,
    into: &str,
    reason: &str,
) -> Result<Outcome, ErrorOutcome> {
    if from.trim() == into.trim() {
        return Err(ErrorOutcome::usage("cannot merge an entity into itself")
            .with_fix("name two different entities"));
    }
    let engine = open_for(ctx, "merge")?;
    let now = now_ms();
    let source = find_one(&engine, from, now, "merge")?;
    let target = find_one(&engine, into, now, "merge")?;
    merge_entities(&engine, source.id, target.id, reason, now)
        .map_err(|e| vault_failure("merge", "failed to merge entities", e))?;

    let text = format!(
        "merged\n  {} (#{}) -> {} (#{})\n  reason  {reason}\n\n`memnoth vault history {}` keeps the old versions.",
        source.name, source.id, target.name, target.id, target.name
    );
    Ok(Outcome::new(
        "vault.merge",
        text,
        json!({
            "from": source.name,
            "from_id": source.id,
            "into": target.name,
            "into_id": target.id,
            "reason": reason,
            "next_commands": [
                format!("memnoth vault history {}", target.name),
                format!("memnoth vault graph {}", target.name),
            ],
        }),
    ))
}

/// `memnoth vault duplicates` — names that fold to the same string.
pub fn duplicates(
    ctx: &AppContext,
    at: Option<&str>,
    _json: bool,
) -> Result<Outcome, ErrorOutcome> {
    let at = resolve_instant(at, "duplicates")?;
    let engine = open_for(ctx, "duplicates")?;
    let entities = engine
        .entities_as_of(at)
        .map_err(|e| vault_failure("duplicates", "failed to list entities", e))?;

    let mut groups: BTreeMap<String, Vec<&Entity>> = BTreeMap::new();
    for entity in &entities {
        groups
            .entry(folded_name(&entity.name))
            .or_default()
            .push(entity);
    }
    let groups: Vec<(String, Vec<&Entity>)> = groups
        .into_iter()
        .filter(|(_, members)| members.len() > 1)
        .collect();

    let mut text = format!("duplicate candidates as of {}\n", rfc3339(at));
    let next_commands = if groups.is_empty() {
        text.push_str("  none: every live name is distinct when folded\n");
        vec![
            "memnoth vault top".to_string(),
            "memnoth vault status".to_string(),
        ]
    } else {
        for (folded, members) in &groups {
            let names: Vec<&str> = members.iter().map(|e| e.name.as_str()).collect();
            text.push_str(&format!("  {folded}: {}\n", names.join(" | ")));
            text.push_str(&format!(
                "    keep one: memnoth vault merge {:?} --into {:?} --reason \"duplicate\"\n",
                members[0].name,
                members
                    .get(1)
                    .map(|e| e.name.as_str())
                    .unwrap_or(members[0].name.as_str())
            ));
        }
        vec!["memnoth vault merge <from> --into <into> --reason ...".to_string()]
    };

    let data = json!({
        "at": at,
        "at_iso": rfc3339(at),
        "groups": groups
            .iter()
            .map(|(folded, members)| json!({
                "folded": folded,
                "entities": members.iter().map(|entity| entity_json(entity)).collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
        "count": groups.len(),
        "next_commands": next_commands,
    });
    Ok(Outcome::new("vault.duplicates", text.trim_end(), data))
}

/// `memnoth vault top` — entities with the most relations at an instant.
pub fn top(
    ctx: &AppContext,
    limit: usize,
    kind: Option<&str>,
    at: Option<&str>,
) -> Result<Outcome, ErrorOutcome> {
    let at = resolve_instant(at, "top")?;
    let engine = open_for(ctx, "top")?;
    let mut stmt = engine
        .connection()
        .prepare(
            "SELECT e.name, e.kind, COUNT(r.id) AS refs
             FROM entities e
             LEFT JOIN relations r
               ON (r.source_id = e.id OR r.target_id = e.id)
              AND r.revoked_at IS NULL AND r.valid_from <= ?1
              AND (r.valid_to IS NULL OR r.valid_to > ?1)
             WHERE e.valid_from <= ?1 AND (e.valid_to IS NULL OR e.valid_to > ?1)
               AND (?2 IS NULL OR e.kind = ?2)
             GROUP BY e.id, e.name, e.kind
             ORDER BY refs DESC, e.name ASC
             LIMIT ?3",
        )
        .map_err(|e| vault_failure("top", "failed to rank entities", e))?;
    let rows = stmt
        .query_map(params![at, kind, limit as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(|e| vault_failure("top", "failed to rank entities", e))?;

    let mut ranked = Vec::new();
    for row in rows {
        ranked.push(row.map_err(|e| vault_failure("top", "failed to read rank", e))?);
    }

    let mut text = format!("top entities as of {}\n", rfc3339(at));
    let next_commands = if ranked.is_empty() {
        text.push_str("  no entities at this instant\n");
        vec![
            "memnoth vault init".to_string(),
            "memnoth vault remember <name> -- <fact>".to_string(),
        ]
    } else {
        for (name, kind_name, refs) in &ranked {
            text.push_str(&format!("  {refs:>4}  {:<9}  {name}\n", kind_name));
        }
        vec![
            "memnoth vault explain <name>".to_string(),
            "memnoth vault duplicates".to_string(),
        ]
    };

    let data = json!({
        "at": at,
        "at_iso": rfc3339(at),
        "entries": ranked.iter().map(|(name, kind_name, refs)| json!({
            "name": name,
            "kind": kind_name,
            "relations": refs,
        })).collect::<Vec<_>>(),
        "count": ranked.len(),
        "next_commands": next_commands,
    });
    Ok(Outcome::new("vault.top", text.trim_end(), data))
}

/// `memnoth vault timeline` — the activity feed, optionally with observations.
pub fn timeline(
    ctx: &AppContext,
    limit: usize,
    at: Option<&str>,
    kind: Option<&str>,
    include_observations: bool,
) -> Result<Outcome, ErrorOutcome> {
    let at = resolve_instant(at, "timeline")?;
    let engine = open_for(ctx, "timeline")?;
    let report = vault_timeline(&engine, limit)
        .map_err(|e| vault_failure("timeline", "failed to read the timeline", e))?;

    let facts: Vec<Value> = report["facts"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|fact| fact["valid_from"].as_i64().unwrap_or(0) <= at)
        .filter(|fact| match kind {
            Some(wanted) => fact["kind"].as_str() == Some(wanted),
            None => true,
        })
        .collect();

    let observations: Vec<Value> = if include_observations {
        let mut stmt = engine
            .connection()
            .prepare(
                "SELECT o.id, e.name, o.content, o.kind, o.valid_from
                 FROM observations o JOIN entities e ON e.id = o.entity_id
                 WHERE o.valid_from <= ?1 AND (o.valid_to IS NULL OR o.valid_to > ?1)
                   AND (?2 IS NULL OR o.kind = ?2)
                 ORDER BY o.valid_from DESC, o.id DESC LIMIT ?3",
            )
            .map_err(|e| vault_failure("timeline", "failed to read observations", e))?;
        let rows = stmt
            .query_map(params![at, kind, limit as i64], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })
            .map_err(|e| vault_failure("timeline", "failed to read observations", e))?;
        let mut out = Vec::new();
        for row in rows {
            let (id, entity, content, obs_kind, valid_from) =
                row.map_err(|e| vault_failure("timeline", "failed to read observations", e))?;
            out.push(json!({
                "id": id,
                "entity": entity,
                "content": content,
                "kind": obs_kind,
                "valid_from": valid_from,
                "valid_from_iso": rfc3339(valid_from),
            }));
        }
        out
    } else {
        Vec::new()
    };

    let mut text = format!("vault activity up to {}\n", rfc3339(at));
    let next_commands = if facts.is_empty() && observations.is_empty() {
        text.push_str("  nothing recorded in this window\n");
        vec!["memnoth vault remember <name> -- <fact>".to_string()]
    } else {
        for fact in &facts {
            text.push_str(&format!(
                "  [{}] {}  {}  {}\n",
                fact["kind"].as_str().unwrap_or("unknown"),
                rfc3339(fact["valid_from"].as_i64().unwrap_or(0)),
                if fact["valid_to"].is_null() {
                    "active"
                } else {
                    "closed"
                },
                fact["name"].as_str().unwrap_or("")
            ));
        }
        for observation in &observations {
            text.push_str(&format!(
                "  ({} ) {}  [{}] {}\n",
                rfc3339(observation["valid_from"].as_i64().unwrap_or(0)),
                observation["entity"].as_str().unwrap_or(""),
                observation["kind"].as_str().unwrap_or("fact"),
                ellipsize(observation["content"].as_str().unwrap_or(""), 80)
            ));
        }
        vec![format!(
            "memnoth vault explain {}",
            facts
                .first()
                .and_then(|f| f["name"].as_str())
                .unwrap_or("<name>")
        )]
    };

    let data = json!({
        "at": at,
        "at_iso": rfc3339(at),
        "facts": facts,
        "observations": observations,
        "count": facts.len() + observations.len(),
        "next_commands": next_commands,
    });
    Ok(Outcome::new("vault.timeline", text.trim_end(), data))
}

/// `memnoth vault explain` — everything that makes one belief true.
pub fn explain(ctx: &AppContext, name: &str, at: Option<&str>) -> Result<Outcome, ErrorOutcome> {
    let at = resolve_instant(at, "explain")?;
    let engine = open_for(ctx, "explain")?;
    let entity = find_one(&engine, name, at, "explain")?;
    let observations = engine
        .observations_for(entity.id, at)
        .map_err(|e| vault_failure("explain", "failed to read observations", e))?;
    let outgoing = engine
        .outgoing_relations(entity.id, at)
        .map_err(|e| vault_failure("explain", "failed to read relations", e))?;
    let incoming = incoming_edges(&engine, entity.id, at)?;
    let aliases = aliases_of(&engine, entity.id)
        .map_err(|e| vault_failure("explain", "failed to read aliases", e))?;

    let mut text = format!(
        "{} ({}, confidence {:.2})\n  believed from {}",
        entity.name,
        entity.kind.as_str(),
        entity.confidence,
        rfc3339(entity.valid_from)
    );
    match entity.valid_to {
        Some(end) => text.push_str(&format!(" until {}\n", rfc3339(end))),
        None => text.push_str(" until now\n"),
    }
    if let Some(summary) = &entity.summary {
        text.push_str(&format!("  summary  {summary}\n"));
    }
    if !aliases.is_empty() {
        text.push_str(&format!("  aliases  {}\n", aliases.join(", ")));
    }

    if observations.is_empty() {
        text.push_str("\n  no observations recorded\n");
    } else {
        text.push_str("\nobservations\n");
        for observation in &observations {
            text.push_str(&format!(
                "  [{}] {:.2}  {}\n",
                observation.kind,
                observation.confidence,
                ellipsize(&observation.content, 100)
            ));
        }
    }
    if !outgoing.is_empty() || !incoming.is_empty() {
        text.push_str("\nrelations\n");
        for relation in &outgoing {
            text.push_str(&format!(
                "  -> {} --{}--> (confidence {:.2})\n",
                entity_name(&engine, relation.target_id)
                    .unwrap_or_else(|| format!("#{}", relation.target_id)),
                relation.kind,
                relation.confidence
            ));
        }
        for (source_id, _, kind_name, confidence) in &incoming {
            text.push_str(&format!(
                "  <- {} --{}--> (confidence {:.2})\n",
                entity_name(&engine, *source_id).unwrap_or_else(|| format!("#{source_id}")),
                kind_name,
                confidence
            ));
        }
    }

    let data = json!({
        "entity": entity_json(&entity),
        "aliases": aliases,
        "observations": observations.iter().map(|observation| json!({
            "id": observation.id,
            "content": observation.content,
            "kind": observation.kind,
            "confidence": observation.confidence,
            "valid_from": observation.valid_from,
            "valid_from_iso": rfc3339(observation.valid_from),
        })).collect::<Vec<_>>(),
        "outgoing": outgoing.iter().map(|relation| json!({
            "id": relation.id,
            "target": entity_name(&engine, relation.target_id),
            "target_id": relation.target_id,
            "kind": relation.kind,
            "confidence": relation.confidence,
        })).collect::<Vec<_>>(),
        "incoming": incoming.iter().map(|(source_id, _, kind_name, confidence)| json!({
            "source": entity_name(&engine, *source_id),
            "source_id": source_id,
            "kind": kind_name,
            "confidence": confidence,
        })).collect::<Vec<_>>(),
        "next_commands": [
            format!("memnoth vault graph {}", entity.name),
            format!("memnoth vault history {}", entity.name),
        ],
    });
    Ok(Outcome::new("vault.explain", text.trim_end(), data))
}

/// `memnoth vault graph` — a bounded neighborhood around one entity.
pub fn graph(
    ctx: &AppContext,
    name: &str,
    depth: usize,
    at: Option<&str>,
    _json: bool,
) -> Result<Outcome, ErrorOutcome> {
    let at = resolve_instant(at, "graph")?;
    let engine = open_for(ctx, "graph")?;
    let start = find_one(&engine, name, at, "graph")?;

    let mut visited: HashSet<i64> = HashSet::new();
    let mut names: BTreeMap<i64, String> = BTreeMap::new();
    let mut edges: Vec<Value> = Vec::new();
    let mut seen_edges: HashSet<(i64, i64, String)> = HashSet::new();
    let mut queue: VecDeque<(i64, usize)> = VecDeque::new();
    let mut truncated = false;

    names.insert(start.id, start.name.clone());
    visited.insert(start.id);
    queue.push_back((start.id, 0));

    while let Some((entity_id, level)) = queue.pop_front() {
        if level >= depth {
            if !queue.is_empty() {
                truncated = true;
            }
            continue;
        }
        let outgoing = engine
            .outgoing_relations(entity_id, at)
            .map_err(|e| vault_failure("graph", "failed to read relations", e))?;
        let mut local_edges: Vec<(i64, i64, String, f64)> = outgoing
            .iter()
            .map(|relation| {
                (
                    entity_id,
                    relation.target_id,
                    relation.kind.clone(),
                    relation.confidence,
                )
            })
            .collect();
        local_edges.extend(incoming_edges(&engine, entity_id, at)?);

        for (source_id, target_id, kind_name, confidence) in local_edges {
            if !seen_edges.insert((source_id, target_id, kind_name.clone())) {
                continue;
            }
            let source_name = names
                .get(&source_id)
                .cloned()
                .or_else(|| entity_name(&engine, source_id))
                .unwrap_or_else(|| format!("#{source_id}"));
            let target_name = names
                .get(&target_id)
                .cloned()
                .or_else(|| entity_name(&engine, target_id))
                .unwrap_or_else(|| format!("#{target_id}"));
            names
                .entry(source_id)
                .or_insert_with(|| source_name.clone());
            names
                .entry(target_id)
                .or_insert_with(|| target_name.clone());
            edges.push(json!({
                "source": source_name,
                "source_id": source_id,
                "target": target_name,
                "target_id": target_id,
                "kind": kind_name,
                "confidence": confidence,
            }));

            if visited.insert(target_id) {
                queue.push_back((target_id, level + 1));
            }
            if visited.insert(source_id) {
                queue.push_back((source_id, level + 1));
            }
        }
        if visited.len() > 500 {
            truncated = true;
            break;
        }
    }

    let mut text = format!("graph around {} (depth {depth})\n", start.name);
    if edges.is_empty() {
        text.push_str("  no relations in this window\n");
        text.push_str(&format!(
            "  next: `memnoth vault link {} <target> <kind> --reason ...`\n",
            start.name
        ));
    } else {
        for edge in &edges {
            text.push_str(&format!(
                "  {} --{}--> {}\n",
                edge["source"].as_str().unwrap_or(""),
                edge["kind"].as_str().unwrap_or(""),
                edge["target"].as_str().unwrap_or("")
            ));
        }
        if truncated {
            text.push_str(&format!(
                "  ... truncated at {} nodes; raise --depth or narrow the entity\n",
                visited.len()
            ));
        }
    }

    let data = json!({
        "root": start.name,
        "root_id": start.id,
        "depth": depth,
        "at": at,
        "at_iso": rfc3339(at),
        "nodes": names.iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>(),
        "edges": edges,
        "node_count": names.len(),
        "edge_count": edges.len(),
        "truncated": truncated,
    });
    Ok(Outcome::new("vault.graph", text.trim_end(), data))
}

fn open_for(ctx: &AppContext, action: &'static str) -> Result<MemoryEngine, ErrorOutcome> {
    ctx.open_vault().map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(e.to_string())
            .with_fix("run `memnoth vault init` to create the vault")
            .with_docs_url(crate::context::docs_url(&format!("vault/{action}")))
    })
}

fn vault_failure(
    action: &'static str,
    message: &'static str,
    error: impl std::fmt::Display,
) -> ErrorOutcome {
    ErrorOutcome::new(ExitCode::Unexpected, message)
        .with_cause(error.to_string())
        .with_fix("run `memnoth vault status` to check vault state")
        .with_docs_url(crate::context::docs_url(&format!("vault/{action}")))
}

fn find_one(
    engine: &MemoryEngine,
    name: &str,
    at: i64,
    action: &'static str,
) -> Result<Entity, ErrorOutcome> {
    let found = engine
        .find_entities_by_name(name, at)
        .map_err(|e| vault_failure(action, "failed to search for entity", e))?;
    found.into_iter().next().ok_or_else(|| {
        ErrorOutcome::not_found(format!("no current entity named {name:?}"))
            .with_fix(format!(
                "use `memnoth vault recall {name}` to find the right name"
            ))
            .with_docs_url(crate::context::docs_url(&format!("vault/{action}")))
    })
}

fn read_entities(
    engine: &MemoryEngine,
    include_history: bool,
) -> Result<Vec<Entity>, ErrorOutcome> {
    let mut stmt = engine
        .connection()
        .prepare(
            "SELECT id, kind, name, canonical_name, summary, confidence, valid_from, valid_to, metadata \
             FROM entities ORDER BY id",
        )
        .map_err(|e| vault_failure("export", "failed to prepare the entity query", e))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(Entity {
                id: row.get(0)?,
                kind: EntityKind::from_label(&row.get::<_, String>(1)?),
                name: row.get(2)?,
                canonical_name: row.get(3)?,
                summary: row.get(4)?,
                confidence: row.get(5)?,
                valid_from: row.get(6)?,
                valid_to: row.get(7)?,
                metadata: row.get(8)?,
            })
        })
        .map_err(|e| vault_failure("export", "failed to read entities", e))?;
    let mut entities = rows
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| vault_failure("export", "failed to read entities", e))?;
    if !include_history {
        entities.retain(|entity| entity.valid_to.is_none());
    }
    Ok(entities)
}

/// Observations as the export writes them: the whole temporal record, not the
/// projection `observations_for` returns. `provenance` is parsed so an import
/// can re-emit the same JSON object rather than a stringified copy of it.
/// `metadata` and `change_reason` are named fields even though the observations
/// table stores them inside `provenance`; keeping them explicit in the document
/// means a reader does not have to know that implementation detail.
fn read_observation_values(
    engine: &MemoryEngine,
    entity_id: i64,
    as_of: i64,
    include_history: bool,
) -> Result<Vec<Value>, ErrorOutcome> {
    let sql = if include_history {
        "SELECT id, content, kind, confidence, valid_from, valid_to, recorded_at, provenance \
           FROM observations WHERE entity_id = ?1 \
             AND (invalid_at IS NULL OR invalid_at > ?2) ORDER BY id"
    } else {
        "SELECT id, content, kind, confidence, valid_from, valid_to, recorded_at, provenance \
           FROM observations WHERE entity_id = ?1 \
             AND valid_from <= ?2 AND (valid_to IS NULL OR valid_to > ?2) \
             AND (invalid_at IS NULL OR invalid_at > ?2) ORDER BY id"
    };
    let mut stmt = engine
        .connection()
        .prepare(sql)
        .map_err(|e| vault_failure("export", "failed to prepare the observation query", e))?;
    let rows = stmt
        .query_map(params![entity_id, as_of], |row| {
            let provenance: String = row.get(7)?;
            let parsed: Value = serde_json::from_str(&provenance).unwrap_or(Value::Null);
            let field = |key: &str| parsed.get(key).filter(|value| !value.is_null()).cloned();
            Ok(json!({
                "id": row.get::<_, i64>(0)?,
                "content": row.get::<_, String>(1)?,
                "kind": row.get::<_, String>(2)?,
                "confidence": row.get::<_, f64>(3)?,
                "valid_from": row.get::<_, i64>(4)?,
                "valid_to": row.get::<_, Option<i64>>(5)?,
                "recorded_at": row.get::<_, Option<i64>>(6)?,
                "provenance": parsed.clone(),
                "metadata": field("metadata").unwrap_or_else(|| json!({})),
                "change_reason": field("change_reason"),
            }))
        })
        .map_err(|e| vault_failure("export", "failed to read observations", e))?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| vault_failure("export", "failed to read observations", e))
}

fn read_relations(
    engine: &MemoryEngine,
    include_history: bool,
) -> Result<Vec<Relation>, ErrorOutcome> {
    let mut stmt = engine
        .connection()
        .prepare(
            "SELECT id, source_id, target_id, kind, confidence, valid_from, valid_to, revoked_at, metadata \
             FROM relations ORDER BY id",
        )
        .map_err(|e| vault_failure("export", "failed to prepare the relation query", e))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(Relation {
                id: row.get(0)?,
                source_id: row.get(1)?,
                target_id: row.get(2)?,
                kind: row.get(3)?,
                confidence: row.get(4)?,
                valid_from: row.get(5)?,
                valid_to: row.get(6)?,
                revoked_at: row.get(7)?,
                metadata: row.get(8)?,
            })
        })
        .map_err(|e| vault_failure("export", "failed to read relations", e))?;
    let mut relations = rows
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| vault_failure("export", "failed to read relations", e))?;
    if !include_history {
        relations.retain(|relation| relation.valid_to.is_none() && relation.revoked_at.is_none());
    }
    Ok(relations)
}

fn rebuild_fts(engine: &MemoryEngine) -> Result<(), ErrorOutcome> {
    engine
        .connection()
        .execute_batch(
            "INSERT INTO entities_fts(entities_fts) VALUES('rebuild');\
             INSERT INTO observations_fts(observations_fts) VALUES('rebuild');",
        )
        .map_err(|e| vault_failure("reindex", "failed to rebuild the full-text index", e))
}

/// True when the file starts with the gzip magic (1f 8b).
fn is_gzip(path: &Path) -> bool {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(_) => return false,
    };
    let mut magic = [0u8; 2];
    file.read_exact(&mut magic).is_ok() && magic == [0x1f, 0x8b]
}

fn verify_sqlite(path: &Path) -> Result<(), ErrorOutcome> {
    let mut file = std::fs::File::open(path)
        .map_err(|e| vault_failure("restore", "failed to open the backup", e))?;
    let mut header = [0u8; 16];
    file.read_exact(&mut header)
        .map_err(|e| vault_failure("restore", "the backup is too short to be SQLite", e))?;
    if header != *b"SQLite format 3\0" {
        return Err(
            ErrorOutcome::usage("the backup is not a SQLite database").with_fix(
                "restore only a `vault backup` file (gzip backups are detected automatically)",
            ),
        );
    }
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| vault_failure("restore", "failed to open the backup read-only", e))?;
    let check: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|e| vault_failure("restore", "failed to verify the backup", e))?;
    if check != "ok" {
        return Err(ErrorOutcome::new(
            ExitCode::Unexpected,
            "the backup failed its integrity check",
        )
        .with_cause(check)
        .with_fix("choose another backup; nothing was restored"));
    }
    Ok(())
}

fn escape_markdown(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

#[derive(Debug)]
struct ImportEntity {
    name: String,
    kind: String,
    summary: Option<String>,
    confidence: f64,
    /// None means "use the import instant", the legacy behaviour. A present
    /// window is replayed verbatim so `asof` before and after a correction
    /// reads the same two beliefs in the destination vault.
    valid_from: Option<i64>,
    valid_to: Option<i64>,
    metadata: Value,
    change_reason: Option<String>,
    observations: Vec<ImportObservation>,
    /// The row id in the vault that wrote the export. Lineage links in
    /// `metadata` (`supersedes`, `superseded_by`) name rows by this id, which
    /// means nothing in the destination vault until it is mapped.
    source_id: Option<i64>,
}

#[derive(Debug)]
struct ImportObservation {
    content: String,
    kind: String,
    confidence: f64,
    valid_from: Option<i64>,
    valid_to: Option<i64>,
    recorded_at: Option<i64>,
    provenance: Value,
    metadata: Value,
    change_reason: Option<String>,
}

#[derive(Debug)]
struct ImportRelation {
    source: String,
    target: String,
    kind: String,
    confidence: f64,
    valid_from: Option<i64>,
    valid_to: Option<i64>,
}

fn temporal_int(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(Value::as_i64)
}

/// Rebuild the stored provenance object from the document's explicit fields.
/// `metadata` and `change_reason` have no observation columns of their own —
/// they travel inside `provenance` — but the exported document exposes them so
/// a reader never needs to know that.
fn import_provenance(observation: &ImportObservation) -> String {
    let mut provenance = observation.provenance.clone();
    if !provenance.is_object() {
        provenance = json!({});
    }
    if let Some(object) = provenance.as_object_mut() {
        object.insert("metadata".to_string(), observation.metadata.clone());
        match &observation.change_reason {
            Some(reason) => {
                object.insert("change_reason".to_string(), json!(reason));
            }
            None => {
                object.remove("change_reason");
            }
        }
    }
    provenance.to_string()
}

fn parse_json_import(raw: &str) -> Result<(Vec<ImportEntity>, Vec<ImportRelation>), ErrorOutcome> {
    let document: Value = serde_json::from_str(raw)
        .map_err(|e| ErrorOutcome::usage(format!("invalid JSON import: {e}")))?;
    let mut entities = Vec::new();
    for value in document
        .get("entities")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let name = value
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| ErrorOutcome::usage("an entity in the import has no name"))?
            .to_string();
        let mut observations = Vec::new();
        for observation in value
            .get("observations")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            if let Some(content) = observation.as_str() {
                observations.push(ImportObservation {
                    content: content.to_string(),
                    kind: "fact".to_string(),
                    confidence: 0.9,
                    valid_from: None,
                    valid_to: None,
                    recorded_at: None,
                    provenance: json!({}),
                    metadata: json!({}),
                    change_reason: None,
                });
                continue;
            }
            let content = observation
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ErrorOutcome::usage(format!("an observation on {name:?} has no content"))
                })?
                .to_string();
            observations.push(ImportObservation {
                content,
                kind: observation
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("fact")
                    .to_string(),
                confidence: observation
                    .get("confidence")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.9),
                valid_from: temporal_int(&observation, "valid_from"),
                valid_to: temporal_int(&observation, "valid_to"),
                recorded_at: temporal_int(&observation, "recorded_at"),
                provenance: observation
                    .get("provenance")
                    .filter(|value| value.is_object())
                    .cloned()
                    .unwrap_or_else(|| json!({})),
                metadata: observation
                    .get("metadata")
                    .filter(|value| !value.is_null())
                    .cloned()
                    .unwrap_or_else(|| json!({})),
                change_reason: observation
                    .get("change_reason")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        }
        entities.push(ImportEntity {
            name,
            kind: value
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("concept")
                .to_string(),
            summary: value
                .get("summary")
                .and_then(Value::as_str)
                .map(str::to_string),
            confidence: value
                .get("confidence")
                .and_then(Value::as_f64)
                .unwrap_or(0.9),
            valid_from: temporal_int(&value, "valid_from"),
            valid_to: temporal_int(&value, "valid_to"),
            metadata: value
                .get("metadata")
                .filter(|value| value.is_object())
                .cloned()
                .unwrap_or_else(|| json!({})),
            change_reason: value
                .get("change_reason")
                .and_then(Value::as_str)
                .map(str::to_string),
            observations,
            source_id: value.get("id").and_then(Value::as_i64),
        });
    }
    let mut relations = Vec::new();
    for value in document
        .get("relations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let (Some(source), Some(target)) = (
            value.get("source").and_then(Value::as_str),
            value.get("target").and_then(Value::as_str),
        ) else {
            continue;
        };
        relations.push(ImportRelation {
            source: source.to_string(),
            target: target.to_string(),
            kind: value
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("related_to")
                .to_string(),
            confidence: value
                .get("confidence")
                .and_then(Value::as_f64)
                .unwrap_or(1.0),
            valid_from: temporal_int(&value, "valid_from"),
            valid_to: temporal_int(&value, "valid_to"),
        });
    }
    Ok((entities, relations))
}

fn parse_markdown_import(
    raw: &str,
) -> Result<(Vec<ImportEntity>, Vec<ImportRelation>), ErrorOutcome> {
    let mut entities = Vec::new();
    let mut relations = Vec::new();
    let mut entity: Option<ImportEntity> = None;
    let mut relation: Option<ImportRelation> = None;

    let flush_relation = |relation: &mut Option<ImportRelation>,
                          relations: &mut Vec<ImportRelation>| {
        if let Some(finished) = relation.take() {
            relations.push(finished);
        }
    };

    for raw_line in raw.lines() {
        let line = raw_line.trim_end();
        if let Some(rest) = line.strip_prefix("## entity: ") {
            if let Some(finished) = entity.take() {
                entities.push(finished);
            }
            flush_relation(&mut relation, &mut relations);
            entity = Some(ImportEntity {
                name: rest.trim().to_string(),
                kind: "concept".to_string(),
                summary: None,
                confidence: 0.9,
                valid_from: None,
                valid_to: None,
                metadata: json!({}),
                change_reason: None,
                observations: Vec::new(),
                source_id: None,
            });
            continue;
        }
        if let Some(rest) = line.strip_prefix("## relation: ") {
            if let Some(finished) = entity.take() {
                entities.push(finished);
            }
            flush_relation(&mut relation, &mut relations);
            let (source, target) = rest.split_once(" -> ").ok_or_else(|| {
                ErrorOutcome::usage(format!(
                    "relation header {rest:?} is not `source -> target`"
                ))
            })?;
            relation = Some(ImportRelation {
                source: source.trim().to_string(),
                target: target.trim().to_string(),
                kind: "related_to".to_string(),
                confidence: 1.0,
                valid_from: None,
                valid_to: None,
            });
            continue;
        }
        if let Some(rest) = line.strip_prefix("- [") {
            let Some(close) = rest.find(']') else {
                continue;
            };
            if let Some(entity) = entity.as_mut() {
                let head = &rest[..close];
                let content = rest[close + 1..].trim_start().to_string();
                let mut parts = head.split_whitespace();
                entity.observations.push(ImportObservation {
                    kind: parts.next().unwrap_or("fact").to_string(),
                    confidence: parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.9),
                    content,
                    valid_from: None,
                    valid_to: None,
                    recorded_at: None,
                    provenance: json!({}),
                    metadata: json!({}),
                    change_reason: None,
                });
            }
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim();
            let value = value.trim();
            if let Some(relation) = relation.as_mut() {
                match key {
                    "kind" => relation.kind = value.to_string(),
                    "confidence" => {
                        relation.confidence = value.parse().unwrap_or(1.0);
                    }
                    "valid_from" => relation.valid_from = value.parse().ok(),
                    "valid_to" => relation.valid_to = value.parse().ok(),
                    _ => {}
                }
            } else if let Some(entity) = entity.as_mut() {
                match key {
                    "kind" => entity.kind = value.to_string(),
                    "confidence" => entity.confidence = value.parse().unwrap_or(0.9),
                    "summary" => {
                        entity.summary = (!value.is_empty()).then(|| value.to_string());
                    }
                    "valid_from" => entity.valid_from = value.parse().ok(),
                    "valid_to" => entity.valid_to = value.parse().ok(),
                    "change_reason" => {
                        entity.change_reason = (!value.is_empty()).then(|| value.to_string());
                    }
                    "metadata" => {
                        entity.metadata = serde_json::from_str(value).unwrap_or_else(|_| json!({}));
                    }
                    // Observation-level lines follow the fact they describe.
                    "observation_valid_from" => {
                        if let Some(last) = entity.observations.last_mut() {
                            last.valid_from = value.parse().ok();
                        }
                    }
                    "observation_valid_to" => {
                        if let Some(last) = entity.observations.last_mut() {
                            last.valid_to = value.parse().ok();
                        }
                    }
                    "observation_recorded_at" => {
                        if let Some(last) = entity.observations.last_mut() {
                            last.recorded_at = value.parse().ok();
                        }
                    }
                    "observation_provenance" => {
                        if let Some(last) = entity.observations.last_mut() {
                            last.provenance =
                                serde_json::from_str(value).unwrap_or_else(|_| json!({}));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    if let Some(finished) = entity.take() {
        entities.push(finished);
    }
    flush_relation(&mut relation, &mut relations);
    Ok((entities, relations))
}

fn validate_import_entity(entity: &ImportEntity, action: &'static str) -> Result<(), ErrorOutcome> {
    if entity.name.trim().is_empty() {
        return Err(ErrorOutcome::usage(
            "an entity in the import has an empty name",
        ));
    }
    if !(0.0..=1.0).contains(&entity.confidence) {
        return Err(ErrorOutcome::usage(format!(
            "entity {:?} has confidence {} outside 0.0–1.0",
            entity.name, entity.confidence
        ))
        .with_docs_url(crate::context::docs_url(&format!("vault/{action}"))));
    }
    for observation in &entity.observations {
        if !OBSERVATION_KINDS.contains(&observation.kind.as_str()) {
            return Err(ErrorOutcome::usage(format!(
                "unknown observation kind {:?} on entity {:?}",
                observation.kind, entity.name
            ))
            .with_fix("use fact, decision, lesson, gotcha or correction"));
        }
        if !(0.0..=1.0).contains(&observation.confidence) {
            return Err(ErrorOutcome::usage(format!(
                "observation on {:?} has confidence {} outside 0.0–1.0",
                entity.name, observation.confidence
            )));
        }
    }
    Ok(())
}

fn parse_entity_kind(label: &str) -> Result<EntityKind> {
    let label = label.trim().to_ascii_lowercase();
    let kind = EntityKind::from_label(&label);
    if kind == EntityKind::Other && label != "other" {
        bail!(
            "unknown entity kind {label:?}; use concept, person, file, symbol, decision, project, tool, event or other"
        );
    }
    Ok(kind)
}

fn entity_json(entity: &Entity) -> Value {
    json!({
        "id": entity.id,
        "kind": entity.kind.as_str(),
        "name": entity.name,
        "canonical_name": entity.canonical_name,
        "summary": entity.summary,
        "confidence": entity.confidence,
        "valid_from": entity.valid_from,
        "valid_from_iso": rfc3339(entity.valid_from),
        "valid_to": entity.valid_to,
        "valid_to_iso": entity.valid_to.map(rfc3339),
    })
}

/// Render a one-line vault summary: `vault <path> facts=<n> receipts=<n>`,
/// with no trailing newline.
///
/// `<path>` is the vault path via [`Path::display`], and the two counts are
/// taken as given. Pure: no I/O and no state read, so identical arguments
/// render identically.
pub fn render_vault_summary_text(path: &Path, facts: usize, receipts: usize) -> String {
    format!(
        "vault {} facts={} receipts={}",
        path.display(),
        facts,
        receipts
    )
}

/// Push local vault facts into the cloud console projection, then pull cloud
/// edits/new beliefs back into this local vault.
///
/// This is the explicit bridge between the local CLI vault and the console's
/// plaintext `Vault` belief projection. It is not the encrypted whole-vault
/// snapshot (`mn sync now` / `mn sync restore` with a recovery phrase).
/// Local observations are deduplicated by a deterministic content key; cloud
/// beliefs are applied locally by content hash so a browser edit becomes a new
/// observation with cloud provenance while local history is kept. Nothing runs
/// in the background and nothing leaves the machine unless the caller invokes
/// `mn vault sync`, `mn sync now`, or another explicit cloud action.
pub fn sync_cloud(
    ctx: &AppContext,
    project_override: Option<&str>,
) -> Result<Outcome, ErrorOutcome> {
    sync_cloud_scoped(ctx, project_override, None)
}

/// `mn vault sync [--project <id>] [--team <id>]` — explicit plaintext belief
/// projection sync. `--project` and `--team` are mutually exclusive; team
/// scope tags pushed observations with that team id and pulls only that
/// team's beliefs. Neither is the encrypted whole-vault snapshot.
pub fn sync_cloud_scoped(
    ctx: &AppContext,
    project_override: Option<&str>,
    team_override: Option<&str>,
) -> Result<Outcome, ErrorOutcome> {
    sync_cloud_scoped_with_options(ctx, project_override, team_override, false)
}

/// [`sync_cloud_scoped`] with an explicit `--dry-run` preview. A dry run asks
/// the server to validate the import without persisting it, reads the pull
/// pages, and never writes to the local vault.
pub fn sync_cloud_scoped_with_options(
    ctx: &AppContext,
    project_override: Option<&str>,
    team_override: Option<&str>,
    dry_run: bool,
) -> Result<Outcome, ErrorOutcome> {
    let project_override = project_override
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let team_override = team_override
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if project_override.is_some() && team_override.is_some() {
        return Err(ErrorOutcome::usage(
            "--project and --team cannot be combined; choose one scope",
        )
        .with_fix("use either `mn vault sync --project <id>` or `mn vault sync --team <id>`"));
    }
    let client = crate::cloud::signed_in_client(ctx).map_err(|error| {
        ErrorOutcome::new(ExitCode::Unexpected, "cannot sync the vault to the console")
            .with_cause(error.to_string())
            .with_fix("run `mn auth login` or set MEMNOTH_API_KEY")
    })?;
    sync_cloud_scoped_with_client_options(ctx, &client, project_override, team_override, dry_run)
}

/// Same bridge with an already-authenticated client (`mn sync now` reuses one).
pub fn sync_cloud_with_client(
    ctx: &AppContext,
    client: &memnoth_cloud_client::CloudClient,
    project_override: Option<&str>,
) -> Result<Outcome, ErrorOutcome> {
    sync_cloud_scoped_with_client(ctx, client, project_override, None)
}

/// Team-aware variant of [`sync_cloud_with_client`]. Preserves the caller's
/// project override and team override as separate scopes; team scope ignores
/// the selected-project default and never sends a project id.
pub fn sync_cloud_scoped_with_client(
    ctx: &AppContext,
    client: &memnoth_cloud_client::CloudClient,
    project_override: Option<&str>,
    team_override: Option<&str>,
) -> Result<Outcome, ErrorOutcome> {
    sync_cloud_scoped_with_client_options(ctx, client, project_override, team_override, false)
}

/// Team-aware implementation with the dry-run flag.
pub fn sync_cloud_scoped_with_client_options(
    ctx: &AppContext,
    client: &memnoth_cloud_client::CloudClient,
    project_override: Option<&str>,
    team_override: Option<&str>,
    dry_run: bool,
) -> Result<Outcome, ErrorOutcome> {
    let project_override = project_override
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let team_override = team_override
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if project_override.is_some() && team_override.is_some() {
        return Err(ErrorOutcome::usage(
            "--project and --team cannot be combined; choose one scope",
        )
        .with_fix("use either `mn vault sync --project <id>` or `mn vault sync --team <id>`"));
    }
    let team = team_override.map(str::to_string);
    let project = if team.is_some() {
        None
    } else {
        project_override
            .map(str::to_string)
            .or_else(|| crate::report::project_id(ctx))
    };
    // Best-effort context: the org is reported so a user can see where the
    // beliefs landed, but a failed read must not block the sync itself (the
    // import call below will surface an auth error if the credential is bad).
    let active_org = client.org().ok();
    let scope_description = match (&team, &project) {
        (Some(team_id), _) => format!("team {team_id}"),
        (None, Some(project_id)) => format!("project {project_id}"),
        (None, None) => "org-wide scope".to_string(),
    };
    let engine = ctx.open_vault().map_err(|error| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open the local vault")
            .with_cause(error.to_string())
            .with_fix("run `memnoth vault init` first")
    })?;
    let now = now_ms();

    // 1. Push every current local fact to the console projection.
    let entities = read_entities(&engine, false)?;
    let mut items = Vec::new();
    for entity in &entities {
        let observations = read_observation_values(&engine, entity.id, now, false)?;
        for observation in observations {
            let content = observation["content"].as_str().unwrap_or("").trim();
            if content.is_empty() {
                continue;
            }
            let kind = observation["kind"].as_str().unwrap_or("fact");
            let key_input = match team.as_deref() {
                Some(team_id) => format!(
                    "cli:team:{}:{}:{}:{}:{}",
                    team_id, ctx.namespace, entity.name, kind, content
                ),
                None => {
                    format!("cli:{}:{}:{}:{}", ctx.namespace, entity.name, kind, content)
                }
            };
            let digest = format!("{:x}", Sha256::digest(key_input.as_bytes()));
            let key = format!("cli:{digest}");
            items.push(memnoth_cloud_client::types::VaultImportItem {
                entity_name: entity.name.clone(),
                entity_kind: Some(entity.kind.as_str().to_string()),
                content: content.to_string(),
                kind: Some(kind.to_string()),
                confidence: observation["confidence"]
                    .as_f64()
                    .or(Some(entity.confidence)),
                provenance: Some(observation["provenance"].clone()),
                idempotency_key: Some(key.clone()),
                source: Some("cli".to_string()),
                source_ref: Some(key),
            });
        }
    }

    let mut pushed = 0usize;
    let mut duplicates = 0usize;
    let mut invalid = 0usize;
    let mut import_errors: Vec<String> = Vec::new();
    let mut team_name: Option<String> = None;
    for chunk in items.chunks(500) {
        let result = client
            .import_vault_beliefs(&memnoth_cloud_client::VaultImportRequest {
                project_id: project.clone(),
                team_id: team.clone(),
                dry_run,
                items: chunk.to_vec(),
            })
            .map_err(|error| {
                cloud_scope_failure("push", &scope_description, active_org.as_ref(), &error)
            })?;
        pushed += effective_created(&result);
        duplicates += result.duplicates;
        invalid += result.invalid;
        if team_name.is_none() {
            team_name = result.beliefs.iter().find_map(|belief| {
                belief
                    .team_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
            });
        }
        for error in result.errors {
            import_errors.push(format!("item {}: {}", error.index, error.error));
        }
    }

    // 2. Pull every cloud belief page in the server's deterministic order and
    //    apply any fact this local vault does not already hold as an open
    //    observation. A non-open (retracted) cloud belief is counted and
    //    skipped; local history is never deleted by this bridge. The provenance
    //    names the cloud source and belief id, so a console edit is auditable
    //    locally too. A dry run counts what would apply and writes nothing.
    const PAGE_LIMIT: i64 = 5_000;
    let mut pulled = 0usize;
    let mut skipped = 0usize;
    let mut retracted = 0usize;
    let mut would_apply_seen: HashSet<String> = HashSet::new();
    let mut offset = 0i64;
    loop {
        let list = client
            .vault_beliefs_with_params(&memnoth_cloud_client::VaultBeliefListParams {
                project: project.clone(),
                team: team.clone(),
                query: None,
                status: None,
                limit: PAGE_LIMIT,
                offset,
            })
            .map_err(|error| {
                cloud_scope_failure("pull", &scope_description, active_org.as_ref(), &error)
            })?;
        let page_len = list.beliefs.len() as i64;
        for belief in list.beliefs {
            if let Some(team_id) = team.as_deref() {
                if belief
                    .team_id
                    .as_deref()
                    .is_some_and(|row_team| row_team != team_id)
                {
                    continue;
                }
                if team_name.is_none() {
                    team_name = belief
                        .team_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_string);
                }
            }
            if team.is_none() && project.is_none() && belief.project_id.is_some() {
                continue;
            }
            if belief.status != "open" {
                retracted += 1;
                continue;
            }
            let content = belief.content.trim();
            if content.is_empty() {
                continue;
            }
            let existing_entity = engine
                .find_entities_by_name(&belief.entity_name, now)
                .map_err(|error| vault_failure("sync", "failed to look up a belief entity", error))?
                .into_iter()
                .next();
            if dry_run {
                let already_local = match &existing_entity {
                    Some(entity) => {
                        let existing =
                            engine.observations_for(entity.id, now).map_err(|error| {
                                vault_failure("sync", "failed to read local observations", error)
                            })?;
                        existing.iter().any(|observation| {
                            observation.content == content && observation.kind == belief.kind
                        })
                    }
                    None => false,
                };
                let key = format!(
                    "{}\u{1f}{}\u{1f}{}",
                    belief.entity_name, belief.kind, content
                );
                if already_local || !would_apply_seen.insert(key) {
                    skipped += 1;
                } else {
                    pulled += 1;
                }
                continue;
            }
            let entity_id = match existing_entity {
                Some(entity) => entity.id,
                None => engine
                    .add_entity(
                        EntityKind::from_label(&belief.entity_kind),
                        &belief.entity_name,
                        belief.confidence,
                        now,
                    )
                    .map_err(|error| {
                        vault_failure("sync", "failed to create a cloud belief entity", error)
                    })?,
            };
            let existing = engine.observations_for(entity_id, now).map_err(|error| {
                vault_failure("sync", "failed to read local observations", error)
            })?;
            if existing.iter().any(|observation| {
                observation.content == content && observation.kind == belief.kind
            }) {
                skipped += 1;
                continue;
            }
            let provenance = json!({
                "user": belief.updated_by_email.clone().or(belief.created_by_email.clone()).unwrap_or_else(|| "cloud".to_string()),
                "agent": "cloud",
                "source": "console",
                "belief_id": belief.id,
                "revision": belief.revision,
                "source_kind": belief.source,
            });
            let valid_from = chrono::DateTime::parse_from_rfc3339(&belief.valid_from)
                .map(|when| when.timestamp_millis())
                .unwrap_or(now);
            engine
                .ingest_observation_attributed(
                    entity_id,
                    content,
                    &belief.kind,
                    belief.confidence,
                    valid_from,
                    &provenance.to_string(),
                    Some(now),
                )
                .map_err(|error| {
                    vault_failure("sync", "failed to apply a cloud belief locally", error)
                })?;
            pulled += 1;
        }
        if page_len == 0 {
            break;
        }
        offset = offset.saturating_add(page_len);
        // The server echoes the limit it applied (it clamps what a caller
        // sends). A short page or reaching the reported total ends the walk;
        // a full page keeps going so beliefs past any fixed cap are not lost.
        let page_limit = if list.limit > 0 {
            list.limit
        } else {
            PAGE_LIMIT
        };
        if page_len < page_limit || offset >= list.total {
            break;
        }
    }

    let scope = if team.is_some() {
        "team"
    } else if project.is_some() {
        "project"
    } else {
        "org"
    };
    let scope_label = match (&team, &team_name, &project) {
        (Some(id), Some(name), _) => format!("team {name} ({id})"),
        (Some(id), None, _) => format!("team {id}"),
        (None, _, Some(project)) => format!("project {project}"),
        _ => "org-wide".to_string(),
    };
    let org_label = match &active_org {
        Some(org) if !org.name.trim().is_empty() && org.name != org.slug => {
            format!("{} ({})", org.name, org.slug)
        }
        Some(org) => org.slug.clone(),
        None => "unknown".to_string(),
    };
    let hint = if team.is_none() && project.is_none() {
        Some(
            "no project selected: beliefs sync org-wide, and console project views filter by \
             project so they may be hidden; select one with `mn projects use <id>` or run \
             `mn vault sync --project <id>`"
                .to_string(),
        )
    } else {
        None
    };
    let hint_line = hint
        .as_deref()
        .map(|hint| format!("\n  hint       {hint}"))
        .unwrap_or_default();
    let text = if dry_run {
        format!(
            "vault sync dry run (no changes written)\n  org        {org_label}\n  scope      {scope_label}\n  would push {} new ({} already present, {} invalid)\n  would pull {} to apply ({} already local, {} retracted skipped){}",
            pushed, duplicates, invalid, pulled, skipped, retracted, hint_line
        )
    } else {
        format!(
            "vault sync complete\n  org        {org_label}\n  scope      {scope_label}\n  pushed     {} new ({} already present, {} invalid)\n  pulled     {} applied ({} already local, {} retracted skipped){}",
            pushed, duplicates, invalid, pulled, skipped, retracted, hint_line
        )
    };
    Ok(Outcome::new(
        "vault.sync",
        text,
        json!({
            "dry_run": dry_run,
            "scope": scope,
            "project_id": project,
            "team_id": team,
            "team_name": team_name,
            "org_slug": active_org.as_ref().map(|org| org.slug.clone()),
            "org_name": active_org.as_ref().map(|org| org.name.clone()),
            "org": active_org.as_ref().map(|org| json!({
                "slug": org.slug,
                "name": org.name,
                "role": org.role,
            })),
            "hint": hint,
            "pushed": pushed,
            "duplicates": duplicates,
            "invalid": invalid,
            "pull_applied": pulled,
            "pull_skipped": skipped,
            "retracted_skipped": retracted,
            "errors": import_errors,
        }),
    ))
}

/// Count rows the import created. The server has been observed returning
/// `created: 0` while `beliefs` lists the rows it inserted, so a non-empty
/// created list must count as a push even when the counter is behind.
fn effective_created(result: &memnoth_cloud_client::VaultImportResult) -> usize {
    result.created.max(result.beliefs.len())
}

/// Turn a rejected project/team/org request into an actionable error naming the
/// active org and the commands that fix or diagnose the scope mismatch.
fn cloud_scope_failure(
    action: &str,
    scope: &str,
    org: Option<&memnoth_cloud_client::OrgInfo>,
    error: &memnoth_cloud_client::CloudError,
) -> ErrorOutcome {
    use memnoth_cloud_client::CloudError;
    let org_label = match org {
        Some(org) if !org.name.trim().is_empty() && org.name != org.slug => {
            format!("{} ({})", org.name, org.slug)
        }
        Some(org) => org.slug.clone(),
        None => "unknown org (run `mn auth status`)".to_string(),
    };
    let rejected = matches!(
        error,
        CloudError::NotFound(_) | CloudError::ClientError { status: 403, .. }
    );
    if rejected {
        let reason = match error {
            CloudError::NotFound(_) => "not found or not accessible",
            CloudError::ClientError { status: 403, .. } => "access denied",
            _ => "rejected",
        };
        return ErrorOutcome::new(
            ExitCode::Unexpected,
            format!(
                "failed to {action} vault beliefs: {scope} was rejected ({reason}) in org {org_label}"
            ),
        )
        .with_cause(error.to_string())
        .with_fix(
            "run `mn projects list` (and `mn teams list` for team scope) to see what this org \
             exposes, or `mn org switch-org <slug>` if the scope belongs to another organization \
             (`mn org orgs` lists your organizations)",
        );
    }
    ErrorOutcome::new(
        ExitCode::Unexpected,
        format!("failed to {action} vault beliefs: {scope} in org {org_label}"),
    )
    .with_cause(error.to_string())
    .with_fix("check `mn auth status` and try `mn vault sync` again")
}

#[cfg(test)]
mod vault_summary_tests {
    use super::*;

    #[test]
    fn renders_an_absolute_path_with_counts() {
        let path = Path::new("/home/user/.memnoth/vault.db");
        assert_eq!(
            render_vault_summary_text(path, 3, 2),
            "vault /home/user/.memnoth/vault.db facts=3 receipts=2"
        );
    }

    #[test]
    fn renders_a_relative_path_with_counts() {
        let path = Path::new("vault.db");
        assert_eq!(
            render_vault_summary_text(path, 1, 4),
            "vault vault.db facts=1 receipts=4"
        );
    }

    #[test]
    fn renders_zero_counts_on_one_line() {
        let path = Path::new("vault.db");
        let rendered = render_vault_summary_text(path, 0, 0);
        assert_eq!(rendered, "vault vault.db facts=0 receipts=0");
        assert!(!rendered.contains('\n'), "summary must be a single line");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(dir: &std::path::Path) -> AppContext {
        AppContext {
            root: dir.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: dir.join("home"),
            vault_path: dir.join("home").join("vault.db"),
            namespace: "default".into(),
            graph_path: dir.join("graph.db"),
            sessions_dir: dir.join("home").join("sessions"),
            config_path: dir.join("home").join("config.toml"),
            exe_path: std::path::PathBuf::from("memnoth"),
            config: crate::context::Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
        }
    }

    fn temp(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("memnoth-vault-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn history_prints_the_fact_and_its_source_under_separate_labels() {
        let dir = temp("history-source");
        let ctx = context(&dir);
        init(&ctx).unwrap();
        let engine = ctx.open_vault().unwrap();
        let now = now_ms();
        let entity = engine
            .add_entity(memnoth_engine::EntityKind::Other, "Cache", 0.9, now)
            .unwrap();
        engine
            .ingest_observation_attributed(
                entity,
                "TTL is ten minutes",
                "fact",
                0.9,
                now,
                r#"{"user":"asha","source":"docs/cache.md"}"#,
                Some(now),
            )
            .unwrap();
        drop(engine);
        let text = history(&ctx, "Cache").unwrap().text;
        assert!(text.contains("fact:   TTL is ten minutes"), "{text}");
        assert!(text.contains("source: docs/cache.md"), "{text}");
        assert!(text.contains("author: asha"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remember_refuses_empty_names_and_facts() {
        let dir = temp("empty-values");
        let ctx = context(&dir);
        init(&ctx).unwrap();
        for (name, fact) in [("", "valid fact"), ("   ", "valid fact"), ("Valid", "   ")] {
            assert!(
                remember(&ctx, name, "fact", None, "concept", &[fact.into()], None).is_err(),
                "empty value must be refused: name={name:?} fact={fact:?}"
            );
        }
        let engine = ctx.open_vault().unwrap();
        assert_eq!(
            engine.stats().unwrap().entities_total,
            0,
            "refused input must store nothing"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_correction_keeps_the_beliefs_facts_and_edges() {
        let dir = temp("correct-keeps");
        let ctx = context(&dir);
        init(&ctx).unwrap();
        for (entity, fact) in [
            ("payments", "uses Stripe"),
            ("payments", "retries failed charges 3 times"),
            ("billing", "invoices monthly"),
        ] {
            remember(&ctx, entity, "fact", None, "concept", &[fact.into()], None).unwrap();
        }
        let engine = ctx.open_vault().unwrap();
        let now = now_ms();
        let payments = engine.find_entities_by_name("payments", now).unwrap()[0].id;
        let billing = engine.find_entities_by_name("billing", now).unwrap()[0].id;
        engine
            .add_relation(payments, billing, "depends_on", 1.0, now - 10)
            .unwrap();
        drop(engine);

        let outcome = correct(
            &ctx,
            "payments",
            None,
            Some("uses Stripe for cards"),
            None,
            "clarify",
        )
        .unwrap();
        assert_eq!(outcome.data["facts_copied"], 2, "{}", outcome.data);
        assert_eq!(outcome.data["relations_rewired"], 1, "{}", outcome.data);

        let engine = ctx.open_vault().unwrap();
        let later = now_ms() + 1;
        let current = engine.find_entities_by_name("payments", later).unwrap()[0].clone();
        assert_ne!(current.id, payments, "a correction opens a successor");
        assert_eq!(current.summary.as_deref(), Some("uses Stripe for cards"));
        let mut facts: Vec<String> = engine
            .observations_for(current.id, later)
            .unwrap()
            .into_iter()
            .map(|fact| fact.content)
            .collect();
        facts.sort();
        assert_eq!(
            facts,
            vec![
                "retries failed charges 3 times",
                "uses Stripe",
                "uses Stripe for cards"
            ]
        );
        let edges = engine.outgoing_relations(current.id, later).unwrap();
        assert!(
            edges
                .iter()
                .any(|edge| edge.kind == "depends_on" && edge.target_id == billing),
            "{edges:?}"
        );
        let report = memnoth_engine::store::invariants::check_invariants(engine.connection());
        assert!(
            !report.has_violations(),
            "a correction must keep every memory invariant: {:?}",
            report.violations()
        );
        // The past keeps its shape: the old revision still has its own edge.
        let before = engine.outgoing_relations(payments, now - 5).unwrap();
        assert!(
            before.iter().any(|edge| edge.kind == "depends_on"),
            "{before:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fact_gets_a_date_and_asof_reconstructs_the_belief() {
        let dir = temp("asof");
        let ctx = context(&dir);
        init(&ctx).unwrap();
        remember(
            &ctx,
            "auth",
            "decision",
            Some(0.8),
            "decision",
            &["use".into(), "httpOnly".into(), "cookies".into()],
            None,
        )
        .unwrap();

        let engine = ctx.open_vault().unwrap();
        let observation = &engine.find_entities_by_name("auth", now_ms()).unwrap()[0];
        let before = observation.valid_from - 1;

        let outcome = asof(&ctx, Some(&before.to_string()), None, Some("auth"), 10).unwrap();
        assert_eq!(
            outcome.data["count"], 0,
            "nothing was believed before the fact"
        );
        let outcome = asof(&ctx, None, None, Some("auth"), 10).unwrap();
        assert_eq!(outcome.data["count"], 1);
        assert_eq!(outcome.data["facts"][0]["kind"], "decision");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remember_is_idempotent_for_the_same_fact() {
        let dir = temp("idem");
        let ctx = context(&dir);
        init(&ctx).unwrap();
        let first = remember(&ctx, "x", "fact", None, "concept", &["same".into()], None).unwrap();
        let second = remember(&ctx, "x", "fact", None, "concept", &["same".into()], None).unwrap();
        assert_eq!(
            first.data["observation_id"], second.data["observation_id"],
            "the same fact on the same day must not be stored twice"
        );
        let engine = ctx.open_vault().unwrap();
        assert_eq!(engine.stats().unwrap().observations_total, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_kind_is_refused_rather_than_stored() {
        let dir = temp("kind");
        let ctx = context(&dir);
        init(&ctx).unwrap();
        let error = remember(&ctx, "x", "opionion", None, "concept", &["y".into()], None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown observation kind"), "{error}");
        let error = remember(&ctx, "x", "fact", None, "widget", &["y".into()], None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown entity kind"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_creates_and_migrates_the_vault_without_a_verb() {
        let dir = temp("ensure");
        let ctx = context(&dir);
        assert!(!ctx.vault_path.exists());
        ensure(&ctx).unwrap();
        assert!(ctx.vault_path.is_file());
        let first = ctx.open_vault().unwrap().stats().unwrap();
        assert_eq!(first.observations_total, 0);
        // A second launch reuses it rather than failing or duplicating data.
        ensure(&ctx).unwrap();
        let second = ctx.open_vault().unwrap().stats().unwrap();
        assert_eq!(second.entities_total, first.entities_total);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_does_not_create_a_missing_vault() {
        let dir = temp("status");
        let ctx = context(&dir);
        let outcome = status(&ctx).unwrap();
        assert_eq!(outcome.data["initialised"], false);
        assert!(!ctx.vault_path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_init_creates_the_workspace_vault_marker_and_gitignore() {
        let dir = temp("local-init");
        let ctx = context(&dir);
        let outcome = init_local(&ctx).unwrap();
        let local = dir.join(".memnoth").join("vault.db");
        assert!(local.is_file(), "local vault created");
        assert!(dir.join(".memnoth").join("local-vault").is_file());
        let ignore = std::fs::read_to_string(dir.join(".memnoth").join(".gitignore")).unwrap();
        assert!(ignore.contains('*'), "{ignore}");
        assert_eq!(outcome.data["scope"], "project-local");
        assert_eq!(outcome.data["vault"], local.display().to_string());
        assert!(
            !dir.join("home").join("vault.db").exists(),
            "user vault untouched"
        );
        let status = status(&ctx).unwrap();
        assert_eq!(
            status.data["initialised"], false,
            "plain ctx still points at the user vault"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forget_verification_passes_after_forget_and_leaves_the_sibling_live() {
        let dir = temp("forgetverify");
        let ctx = context(&dir);
        init(&ctx).unwrap();
        remember(
            &ctx,
            "canarytarget",
            "fact",
            None,
            "concept",
            &["needs".into(), "gone".into()],
            None,
        )
        .unwrap();
        remember(
            &ctx,
            "siblingtarget",
            "fact",
            None,
            "concept",
            &["stays".into(), "here".into()],
            None,
        )
        .unwrap();

        let outcome = forget(&ctx, "canarytarget", "test cleanup", true).unwrap();
        let verification = verify_forget(&ctx, &outcome.data).unwrap();
        assert_eq!(
            verification.verdict,
            ForgetVerdict::Verified,
            "{verification:?}"
        );
        assert_eq!(verification.counts.tombstone_records, 1);
        assert_eq!(verification.counts.by_name, 0);
        assert_eq!(verification.counts.entity_at, 0);
        assert_eq!(verification.counts.current, 0);
        assert_eq!(verification.counts.entity_fts, 0);
        assert_eq!(verification.counts.hybrid, 0);
        assert_eq!(verification.counts.observations, 0);
        // History storage is retained for as-of reads, and reported as
        // storage rather than serving.
        assert_eq!(verification.counts.observation_rows_live_window, 1);
        assert_eq!(verification.to_value()["verdict"], "verified");

        // The path form reaches the same verdict on the same vault.
        let record = ForgetRecord::from_outcome_data(&outcome.data).unwrap();
        assert_eq!(
            verify_forget_at_path(&ctx.vault_path, &record)
                .unwrap()
                .verdict,
            ForgetVerdict::Verified
        );

        // The sibling was not touched, and no record backs forgetting it.
        let engine = ctx.open_vault().unwrap();
        let sibling = engine
            .find_entities_by_name("siblingtarget", now_ms())
            .unwrap();
        assert_eq!(sibling.len(), 1);
        assert_eq!(
            engine
                .observations_for(sibling[0].id, now_ms())
                .unwrap()
                .len(),
            1
        );
        let sibling_record = ForgetRecord {
            entity_id: sibling[0].id,
            entity_name: Some("siblingtarget".into()),
            reason: Some("test cleanup".into()),
            at: Some(now_ms()),
            content_hash: None,
            ledger_seq: None,
            ledger_hash: None,
        };
        assert_eq!(
            verify_forget_with(&engine, &sibling_record, now_ms())
                .unwrap()
                .verdict,
            ForgetVerdict::NoRecord
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forget_verification_reports_no_record_when_the_tombstone_is_missing() {
        let dir = temp("forgetmissing");
        let ctx = context(&dir);
        init(&ctx).unwrap();
        remember(
            &ctx,
            "orphantarget",
            "fact",
            None,
            "concept",
            &["never".into(), "forgotten".into()],
            None,
        )
        .unwrap();

        // A record presented for a fact that was never forgotten has no
        // stored revocation behind it.
        let engine = ctx.open_vault().unwrap();
        let live = engine
            .find_entities_by_name("orphantarget", now_ms())
            .unwrap();
        assert_eq!(live.len(), 1);
        let fabricated = ForgetRecord {
            entity_id: live[0].id,
            entity_name: Some("orphantarget".into()),
            reason: Some("never applied".into()),
            at: Some(now_ms()),
            content_hash: None,
            ledger_seq: None,
            ledger_hash: None,
        };
        assert_eq!(
            verify_forget_with(&engine, &fabricated, now_ms())
                .unwrap()
                .verdict,
            ForgetVerdict::NoRecord
        );
        drop(engine);

        // Forgetting for real and then removing the stored revocation
        // rows leaves the same verdict: the record is gone, not verified.
        let outcome = forget(&ctx, "orphantarget", "never applied", true).unwrap();
        let record = ForgetRecord::from_outcome_data(&outcome.data).unwrap();
        let engine = ctx.open_vault().unwrap();
        engine
            .connection()
            .execute(
                "DELETE FROM belief_events \
                 WHERE entity_id = ?1 AND action = 'belief.revoked'",
                params![record.entity_id],
            )
            .unwrap();
        engine
            .connection()
            .execute(
                "DELETE FROM entity_versions \
                 WHERE entity_id = ?1 AND substr(change_reason, 1, 8) = 'revoked:'",
                params![record.entity_id],
            )
            .unwrap();
        assert_eq!(
            verify_forget_with(&engine, &record, now_ms())
                .unwrap()
                .verdict,
            ForgetVerdict::NoRecord
        );

        // Receipt JSON without an entity id is not a record at all.
        assert!(ForgetRecord::from_outcome_data(&json!({"entity": "x"})).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forget_verification_reports_residue_when_the_tombstone_is_tampered() {
        let dir = temp("forgettamper");
        let ctx = context(&dir);
        init(&ctx).unwrap();
        remember(
            &ctx,
            "tampertarget",
            "fact",
            None,
            "concept",
            &["handle".into(), "carefully".into()],
            None,
        )
        .unwrap();
        let outcome = forget(&ctx, "tampertarget", "cleanup", true).unwrap();
        let record = ForgetRecord::from_outcome_data(&outcome.data).unwrap();

        let engine = ctx.open_vault().unwrap();
        assert_eq!(
            verify_forget_with(&engine, &record, now_ms())
                .unwrap()
                .verdict,
            ForgetVerdict::Verified
        );

        // Editing a sealed binding column breaks the ledger row's own
        // agreement check, even though its hash was not recomputed.
        engine
            .connection()
            .execute(
                "UPDATE belief_events SET reason = 'tampered' \
                 WHERE entity_id = ?1 AND action = 'belief.revoked'",
                params![record.entity_id],
            )
            .unwrap();
        let tampered = verify_forget_with(&engine, &record, now_ms()).unwrap();
        assert_eq!(
            tampered.verdict,
            ForgetVerdict::ResidueFound {
                lane: ForgetLane::Tombstone
            },
            "{tampered:?}"
        );
        engine
            .connection()
            .execute(
                "UPDATE belief_events SET reason = 'cleanup' \
                 WHERE entity_id = ?1 AND action = 'belief.revoked'",
                params![record.entity_id],
            )
            .unwrap();

        // A hash on the record presented that the stored row does not
        // carry is residue in the same lane.
        let mut wrong_hash = record.clone();
        wrong_hash.content_hash = Some("0".repeat(64));
        assert_eq!(
            verify_forget_with(&engine, &wrong_hash, now_ms())
                .unwrap()
                .verdict,
            ForgetVerdict::ResidueFound {
                lane: ForgetLane::Tombstone
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forget_receipt_round_trips_outcome_to_verified_receipt() {
        let dir = temp("forgetreceipt");
        let ctx = context(&dir);
        init(&ctx).unwrap();
        remember(
            &ctx,
            "receipttarget",
            "fact",
            None,
            "concept",
            &["receiptcanarytoken".into()],
            None,
        )
        .unwrap();

        // Outcome JSON -> record -> verify -> receipt.
        let outcome = forget(&ctx, "receipttarget", "receipt cleanup", true).unwrap();
        let record = ForgetRecord::from_outcome_data(&outcome.data).unwrap();
        let verification = verify_forget(&ctx, &outcome.data).unwrap();
        assert_eq!(verification.verdict, ForgetVerdict::Verified);

        let verified_at = 1_899_999_999_999_i64;
        let receipt = forget_receipt_json_at(&record, &verification, verified_at);
        assert_eq!(receipt["schema"], "mn-forget-receipt/1");
        assert_eq!(receipt["verdict"], "verified");
        assert_eq!(receipt["lane"], Value::Null);
        assert_eq!(receipt["verified_at"], verified_at);
        assert_eq!(receipt["counts"]["tombstone_records"], 1);
        assert_eq!(receipt["counts"]["by_name"], 0);
        assert_eq!(receipt["counts"]["entity_at"], 0);
        assert_eq!(receipt["counts"]["current"], 0);
        assert_eq!(receipt["counts"]["entity_fts"], 0);
        assert_eq!(receipt["counts"]["hybrid"], 0);
        assert_eq!(receipt["counts"]["observations"], 0);
        // Storage stated separately from the serving lanes, and mirrored
        // in counts: a verified forget still retains the history row.
        assert_eq!(receipt["observation_rows_live_window"], 1);
        assert_eq!(receipt["counts"]["observation_rows_live_window"], 1);
        // The record fields the caller persists.
        assert_eq!(receipt["entity_id"], outcome.data["entity_id"]);
        assert_eq!(receipt["entity"], "receipttarget");
        assert_eq!(receipt["reason"], "receipt cleanup");
        assert_eq!(receipt["at"], outcome.data["at"]);
        assert_eq!(receipt["record"], record.to_outcome_data());

        // The persisted receipt is exactly what verify consumes: it
        // reads back to the same record at the top level and nested,
        // and verifies against the vault unchanged.
        assert_eq!(ForgetRecord::from_outcome_data(&receipt).unwrap(), record);
        assert_eq!(
            ForgetRecord::from_outcome_data(&receipt["record"]).unwrap(),
            record
        );
        assert_eq!(
            verify_forget(&ctx, &receipt).unwrap().verdict,
            ForgetVerdict::Verified
        );

        // No entity or observation content body rides along: the
        // remembered text and any content field stay out of the receipt.
        let serialized = receipt.to_string();
        assert!(!serialized.contains("receiptcanarytoken"), "{serialized}");
        assert!(receipt.get("content").is_none(), "{receipt}");
        assert!(receipt["record"].get("content").is_none(), "{receipt}");

        // The two-argument form stamps the current instant.
        let before = now_ms();
        let stamped = forget_receipt_json(&record, &verification);
        let after = now_ms();
        let stamp = stamped["verified_at"].as_i64().unwrap();
        assert!((before..=after).contains(&stamp), "{stamped}");
        assert_eq!(stamped["schema"], "mn-forget-receipt/1");
        assert_eq!(stamped["verdict"], "verified");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forget_receipt_json_renders_residue_verdict_and_record() {
        // A record carrying every optional binding round-trips through
        // the outcome shape unchanged.
        let record = ForgetRecord {
            entity_id: 42,
            entity_name: Some("residuetarget".into()),
            reason: Some("cleanup".into()),
            at: Some(1_700_000_000_000),
            content_hash: Some("a".repeat(64)),
            ledger_seq: Some(7),
            ledger_hash: Some("b".repeat(64)),
        };
        assert_eq!(
            ForgetRecord::from_outcome_data(&record.to_outcome_data()).unwrap(),
            record
        );

        let verification = ForgetVerification {
            verdict: ForgetVerdict::ResidueFound {
                lane: ForgetLane::Hybrid,
            },
            entity_id: record.entity_id,
            counts: ForgetLaneCounts {
                tombstone_records: 1,
                hybrid: 2,
                observation_rows_live_window: 3,
                ..ForgetLaneCounts::default()
            },
        };
        let receipt = forget_receipt_json_at(&record, &verification, 1_700_000_123_456);
        assert_eq!(receipt["schema"], "mn-forget-receipt/1");
        assert_eq!(receipt["verdict"], "residue_found");
        assert_eq!(receipt["lane"], "hybrid");
        assert_eq!(receipt["counts"]["tombstone_records"], 1);
        assert_eq!(receipt["counts"]["hybrid"], 2);
        assert_eq!(receipt["observation_rows_live_window"], 3);
        assert_eq!(receipt["counts"]["observation_rows_live_window"], 3);
        assert_eq!(receipt["verified_at"], 1_700_000_123_456i64);
        assert_eq!(receipt["entity_id"], 42);
        assert_eq!(receipt["entity"], "residuetarget");
        assert_eq!(receipt["content_hash"], "a".repeat(64));
        assert_eq!(receipt["ledger_seq"], 7);
        assert_eq!(receipt["ledger_hash"], "b".repeat(64));
        // The nested record is the outcome-shape emission.
        assert_eq!(
            ForgetRecord::from_outcome_data(&receipt["record"]).unwrap(),
            record
        );
        assert!(receipt["record"].get("content").is_none());
    }
    #[test]
    fn asof_with_knew_excludes_later_entries_and_shows_then_text() {
        let dir = temp("asof-knew");
        let ctx = context(&dir);
        init(&ctx).unwrap();
        remember(
            &ctx,
            "Port",
            "fact",
            None,
            "concept",
            &["8080".into()],
            None,
        )
        .unwrap();
        let early = now_ms();
        std::thread::sleep(std::time::Duration::from_millis(5));
        remember(
            &ctx,
            "Later",
            "fact",
            None,
            "concept",
            &["added later".into()],
            None,
        )
        .unwrap();
        let old = asof(&ctx, None, Some("2020-01-01"), None, 200).unwrap();
        assert_eq!(
            old.data["entities"].as_array().unwrap().len(),
            0,
            "{}",
            old.text
        );
        let early_iso = rfc3339(early);
        let before = asof(&ctx, None, Some(&early_iso), None, 200).unwrap();
        let text = before.text;
        assert!(text.contains("Port"), "{text}");
        assert!(
            !text.contains("Later"),
            "later entry must not be listed: {text}"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        correct(&ctx, "Port", None, Some("9090"), None, "fix port").unwrap();
        let before_correction = asof(&ctx, None, Some(&early_iso), None, 200).unwrap();
        assert!(
            before_correction.text.contains("8080"),
            "{}",
            before_correction.text
        );
        assert!(
            !before_correction.text.contains("9090"),
            "{}",
            before_correction.text
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recall_shows_mcp_created_blank_summary_and_quotes_hint_names() {
        let dir = temp("recall-fallback");
        let ctx = context(&dir);
        init(&ctx).unwrap();
        let engine = ctx.open_vault().unwrap();
        let now = now_ms();
        let id = engine
            .add_entity(memnoth_engine::EntityKind::Decision, "Queue", 0.9, now)
            .unwrap();
        engine
            .ingest_observation_attributed(
                id,
                "We use RabbitMQ for the queue",
                "decision",
                0.9,
                now,
                "{}",
                Some(now),
            )
            .unwrap();
        let quoted = engine
            .add_entity(memnoth_engine::EntityKind::Other, "Port Number", 0.9, now)
            .unwrap();
        engine
            .ingest_observation_attributed(quoted, "8080", "fact", 0.9, now, "{}", Some(now))
            .unwrap();
        drop(engine);
        let recalled = recall(&ctx, &["Queue".into()], 10, None).unwrap();
        assert!(recalled.text.contains("RabbitMQ"), "{}", recalled.text);
        assert_eq!(
            recalled.data["hits"][0]["summary"],
            serde_json::json!("We use RabbitMQ for the queue")
        );
        let spaced = recall(&ctx, &["Port".into()], 10, None).unwrap();
        let hints = spaced.data["next_commands"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|value| value.as_str())
            .collect::<Vec<_>>();
        assert!(
            hints
                .iter()
                .any(|hint| hint.contains("--name 'Port Number'")),
            "{hints:?}"
        );
        assert!(
            spaced.text.contains("--name 'Port Number'"),
            "{}",
            spaced.text
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ── The Vault surface's read model ─────────────────────────────────────────
//
// A surface must not parse command prose back into fields: a hand-written
// mirror of a real type is exactly how `UsageTotals` drifted from the wire.
// These rows are the fields, read once per open.

/// One belief, as the Vault surface draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct VaultBelief {
    pub id: i64,
    pub kind: String,
    pub content: String,
    /// `None` means it was never recorded — not zero.
    pub confidence: Option<f64>,
    pub valid_from: i64,
    /// `None` = still believed.
    pub valid_to: Option<i64>,
}

/// One entity and the beliefs attached to it.
#[derive(Debug, Clone, PartialEq)]
pub struct VaultEntry {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub summary: String,
    pub valid_from: i64,
    /// `None` = this is the current version.
    pub valid_to: Option<i64>,
    /// The version this one replaced, when it is a correction.
    pub supersedes: Option<i64>,
    /// The version that replaced this one, once it is closed.
    ///
    /// The engine writes both ends (`metadata.supersedes` on the successor and
    /// `metadata.superseded_by` on the closed row), so a chain reads the same
    /// walked forwards or backwards. The surface prints them; it does not
    /// reconstruct them from a receipt's prose.
    pub superseded_by: Option<i64>,
    pub beliefs: Vec<VaultBelief>,
}

/// The whole vault, as a browse surface needs it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VaultListing {
    pub entries: Vec<VaultEntry>,
    pub entities: usize,
    pub total_beliefs: usize,
    /// Closed beliefs: counted, never listed. History belongs behind explicit
    /// inspection, not as struck-through rows in the current view.
    pub superseded: usize,
}

/// Read the vault through the CLI's own context.
pub fn listing(ctx: &AppContext, limit: usize) -> Result<VaultListing> {
    listing_with(&open_existing(ctx)?, limit)
}

/// Every version of one entity, oldest first — the chain a correction receipt
/// points at.
///
pub fn chain(ctx: &AppContext, name: &str) -> Result<Vec<VaultEntry>> {
    chain_with(&open_existing(ctx)?, name)
}

/// Read the vault from an open engine. `limit` caps entities, and every
/// entity's beliefs come with it so the surface never issues a query per row
/// while drawing.
pub fn listing_with(engine: &memnoth_engine::MemoryEngine, limit: usize) -> Result<VaultListing> {
    let conn = engine.connection();
    let mut entities = conn.prepare(
        "SELECT id, kind, name, COALESCE(summary, ''), valid_from, valid_to,
                COALESCE(metadata, '{}')
         FROM entities
         WHERE valid_to IS NULL
         ORDER BY name COLLATE NOCASE
         LIMIT ?1",
    )?;
    let rows = entities
        .query_map([limit as i64], read_entry)?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    let mut by_entity: std::collections::HashMap<i64, Vec<VaultBelief>> =
        std::collections::HashMap::new();
    if !rows.is_empty() {
        let now = memnoth_engine::now_ms();
        let placeholders = std::iter::repeat_n("?", rows.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT entity_id, id, kind, content, confidence, valid_from, valid_to
             FROM observations
             WHERE entity_id IN ({placeholders})
               AND (invalid_at IS NULL OR invalid_at > ?)
             ORDER BY entity_id, valid_from DESC, id DESC"
        );
        let mut values: Vec<i64> = rows.iter().map(|entry| entry.id).collect();
        values.push(now);
        let mut beliefs = conn.prepare(&sql)?;
        let fetched = beliefs
            .query_map(rusqlite::params_from_iter(values), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    VaultBelief {
                        id: row.get(1)?,
                        kind: row.get(2)?,
                        content: row.get(3)?,
                        confidence: row.get(4)?,
                        valid_from: row.get(5)?,
                        valid_to: row.get(6)?,
                    },
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for (entity_id, belief) in fetched {
            by_entity.entry(entity_id).or_default().push(belief);
        }
    }

    let mut entries = Vec::with_capacity(rows.len());
    let mut total_beliefs = 0;
    for mut entry in rows {
        let found = by_entity.remove(&entry.id).unwrap_or_default();
        total_beliefs += found.len();
        entry.beliefs = found;
        entries.push(entry);
    }

    let superseded: i64 = conn.query_row(
        "SELECT COUNT(*) FROM observations WHERE valid_to IS NOT NULL",
        [],
        |row| row.get(0),
    )?;

    Ok(VaultListing {
        entities: entries.len(),
        entries,
        total_beliefs,
        superseded: superseded as usize,
    })
}

/// Every version of one entity, oldest first.
///
/// Matched case-insensitively on the name; the chain is what makes a correction
/// legible after the fact, so closed rows are included here and nowhere in the
/// current view.
pub fn chain_with(engine: &memnoth_engine::MemoryEngine, name: &str) -> Result<Vec<VaultEntry>> {
    let conn = engine.connection();
    let mut versions = conn.prepare(
        "SELECT id, kind, name, COALESCE(summary, ''), valid_from, valid_to,
                COALESCE(metadata, '{}')
         FROM entities
         WHERE name = ?1 COLLATE NOCASE
         ORDER BY valid_from ASC, id ASC",
    )?;
    let mut rows = versions
        .query_map([name], read_entry)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for entry in &mut rows {
        entry.beliefs = beliefs_for(conn, entry.id)?;
    }
    Ok(rows)
}

/// One entity row, without its beliefs.
fn read_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<VaultEntry> {
    let metadata: String = row.get(6)?;
    let lineage = serde_json::from_str::<Value>(&metadata).ok();
    let link = |key: &str| {
        lineage
            .as_ref()
            .and_then(|value| value.get(key))
            .and_then(Value::as_i64)
    };
    Ok(VaultEntry {
        id: row.get(0)?,
        kind: row.get(1)?,
        name: row.get(2)?,
        summary: row.get(3)?,
        valid_from: row.get(4)?,
        valid_to: row.get(5)?,
        supersedes: link("supersedes"),
        superseded_by: link("superseded_by"),
        beliefs: Vec::new(),
    })
}

/// The beliefs under one entity, newest first.
fn beliefs_for(conn: &rusqlite::Connection, entity_id: i64) -> Result<Vec<VaultBelief>> {
    let mut beliefs = conn.prepare(
        "SELECT id, kind, content, confidence, valid_from, valid_to
         FROM observations
         WHERE entity_id = ?1
         ORDER BY valid_from DESC",
    )?;
    let found = beliefs
        .query_map([entity_id], |row| {
            Ok(VaultBelief {
                id: row.get(0)?,
                kind: row.get(1)?,
                content: row.get(2)?,
                confidence: row.get(3)?,
                valid_from: row.get(4)?,
                valid_to: row.get(5)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(found)
}

#[cfg(test)]
mod listing_tests {
    use super::*;

    #[test]
    fn a_listing_is_fields_not_prose() {
        let engine = memnoth_engine::MemoryEngine::open_in_memory().expect("in-memory vault");
        engine
            .add_entity(memnoth_engine::EntityKind::Concept, "alpha", 0.9, 1)
            .expect("entity");
        let listing = listing_with(&engine, 10).expect("listing");
        assert_eq!(listing.entities, 1);
        assert_eq!(listing.entries[0].name, "alpha");
        assert_eq!(listing.entries[0].kind, "concept");
        assert_eq!(listing.total_beliefs, 0, "the belief list starts empty");
        assert_eq!(listing.superseded, 0);
    }

    #[test]
    fn a_correction_links_the_replacement_to_what_it_superseded() {
        let engine = memnoth_engine::MemoryEngine::open_in_memory().expect("in-memory vault");
        let old = engine
            .add_entity(memnoth_engine::EntityKind::Concept, "alpha", 0.9, 1)
            .expect("entity");
        let new = engine
            .supersede_entity(old, None, None, Some("corrected"), Some(0.9), "wrong", 5)
            .expect("successor");

        // The current view has one version; the chain has both, and each names
        // the other. A surface that only read entities would lose the link.
        let listing = listing_with(&engine, 10).expect("listing");
        assert_eq!(listing.entities, 1);
        assert_eq!(listing.entries[0].id, new);
        assert_eq!(listing.entries[0].supersedes, Some(old));
        assert_eq!(listing.entries[0].summary, "corrected");

        let chain = chain_with(&engine, "ALPHA").expect("chain");
        assert_eq!(chain.len(), 2, "the closed version is part of the chain");
        assert_eq!(chain[0].id, old);
        assert_eq!(chain[0].superseded_by, Some(new));
        assert!(chain[0].valid_to.is_some());
        assert!(chain[1].valid_to.is_none());
        assert_eq!(chain[1].supersedes, Some(old));
    }
}

#[cfg(test)]
mod sync_cloud_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    fn context(dir: &std::path::Path) -> AppContext {
        AppContext {
            root: dir.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: dir.join("home"),
            vault_path: dir.join("home").join("vault.db"),
            namespace: "default".into(),
            graph_path: dir.join("graph.db"),
            sessions_dir: dir.join("home").join("sessions"),
            config_path: dir.join("home").join("config.toml"),
            exe_path: std::path::PathBuf::from("memnoth"),
            config: crate::context::Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
        }
    }

    fn belief_json(id: &str, status: &str, content: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "project_id": null,
            "project_name": null,
            "entity_name": "ignored",
            "entity_kind": "concept",
            "content": content,
            "kind": "fact",
            "confidence": 0.9,
            "status": status,
            "revision": 1,
            "valid_from": "2026-12-01T00:00:00Z",
            "recorded_at": "2026-12-01T00:00:00Z",
            "updated_at": "2026-12-01T00:00:00Z",
            "source": "web",
            "source_ref": null,
            "content_hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "provenance": {},
            "created_by_email": null,
            "updated_by_email": null
        })
    }

    fn team_belief_json(
        id: &str,
        status: &str,
        content: &str,
        team_id: &str,
        team_name: &str,
    ) -> serde_json::Value {
        let mut belief = belief_json(id, status, content);
        belief["team_id"] = serde_json::json!(team_id);
        belief["team_name"] = serde_json::json!(team_name);
        belief
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> Vec<u8> {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let read = stream.read(&mut chunk).unwrap_or(0);
            if read == 0 {
                break None;
            }
            raw.extend_from_slice(&chunk[..read]);
            if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                break Some(position + 4);
            }
        };
        if let Some(end) = header_end {
            let headers = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
            let content_length = headers
                .lines()
                .find_map(|line| {
                    line.strip_prefix("content-length:")
                        .and_then(|value| value.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            while raw.len() < end + content_length {
                let read = stream.read(&mut chunk).unwrap_or(0);
                if read == 0 {
                    break;
                }
                raw.extend_from_slice(&chunk[..read]);
            }
        }
        raw
    }

    fn write_json_response(stream: &mut std::net::TcpStream, body: &str) {
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(body.as_bytes());
        let _ = stream.flush();
        let _ = stream.shutdown(std::net::Shutdown::Write);
    }

    #[test]
    fn pull_walks_past_the_old_five_thousand_cap_and_counts_retracted_rows() {
        // Every open belief has empty content, so applying the pages costs no
        // local writes; the test is about the pagination boundary and the
        // retracted counter, not engine insertion speed.
        let page_one: Vec<_> = (0..5_000)
            .map(|index| belief_json(&format!("b{index}"), "open", " "))
            .collect();
        let page_two = vec![belief_json("retracted", "retracted", "gone")];
        let org_body = serde_json::json!({
            "org": {
                "slug": "default",
                "name": "Default",
                "plan": "free",
                "role": "owner"
            }
        })
        .to_string();
        let pages = [
            org_body,
            serde_json::json!({
                "beliefs": page_one,
                "total": 5_001,
                "limit": 5_000,
                "offset": 0
            })
            .to_string(),
            serde_json::json!({
                "beliefs": page_two,
                "total": 5_001,
                "limit": 5_000,
                "offset": 5_000
            })
            .to_string(),
        ];

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake cloud");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let address = listener.local_addr().expect("fake cloud address");
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            let started = Instant::now();
            while requests.len() < pages.len() && started.elapsed() < Duration::from_secs(10) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // BSD/macOS can inherit O_NONBLOCK from the listener;
                        // a large page body then hits WouldBlock mid-write and
                        // truncates the response. Force blocking writes and a
                        // graceful write-side shutdown before dropping.
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut raw = Vec::new();
                        let mut chunk = [0u8; 1024];
                        loop {
                            let read = stream.read(&mut chunk).unwrap_or(0);
                            if read == 0 {
                                break;
                            }
                            raw.extend_from_slice(&chunk[..read]);
                            if raw.windows(4).any(|window| window == b"\r\n\r\n") {
                                break;
                            }
                        }
                        let text = String::from_utf8_lossy(&raw);
                        requests.push(text.lines().next().unwrap_or("").to_string());
                        let body = &pages[requests.len() - 1];
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(body.as_bytes());
                        let _ = stream.flush();
                        let _ = stream.shutdown(std::net::Shutdown::Write);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
            requests
        });

        let dir =
            std::env::temp_dir().join(format!("memnoth-vault-sync-pages-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = context(&dir);
        init(&ctx).unwrap();
        let mut client =
            memnoth_cloud_client::CloudClient::with_base_url(&format!("http://{address}")).unwrap();
        client.set_auth_token("test-token".into());

        let outcome = sync_cloud_with_client(&ctx, &client, None).expect("vault sync");
        let requests = server.join().expect("fake cloud thread");

        assert_eq!(
            requests.len(),
            3,
            "org lookup and both pages must be requested: {requests:?}"
        );
        assert!(
            requests[0].starts_with("GET /api/v1/org "),
            "{:?}",
            requests[0]
        );
        assert!(
            requests[1].starts_with("GET /api/v1/vault/beliefs?limit=5000 "),
            "{:?}",
            requests[1]
        );
        assert!(
            requests[2].starts_with("GET /api/v1/vault/beliefs?limit=5000&offset=5000 "),
            "{:?}",
            requests[2]
        );
        assert_eq!(outcome.data["pull_applied"], 0);
        assert_eq!(outcome.data["retracted_skipped"], 1);
        assert_eq!(outcome.data["project_id"], serde_json::Value::Null);
        assert_eq!(outcome.data["team_id"], serde_json::Value::Null);
        assert_eq!(outcome.data["scope"], "org");
        assert_eq!(outcome.data["org_slug"], "default");
        assert_eq!(outcome.data["org_name"], "Default");
        assert!(
            outcome.data["hint"]
                .as_str()
                .is_some_and(|hint| hint.contains("mn projects use <id>")
                    && hint.contains("mn vault sync --project <id>")),
            "org-wide sync must carry an actionable project hint: {}",
            outcome.data["hint"]
        );
        let text = outcome.text;
        assert!(text.contains("retracted skipped"), "{text}");
        assert!(text.contains("Default (default)"), "{text}");
        assert!(text.contains("hint"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Serve a small scripted sequence of JSON responses and return the request
    /// lines received. The first request is always the active-org lookup.
    fn serve_json(
        responses: Vec<(u16, String)>,
        expected: usize,
    ) -> (String, std::thread::JoinHandle<Vec<(String, String)>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake cloud");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let address = listener.local_addr().expect("fake cloud address");
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            let started = Instant::now();
            while requests.len() < expected && started.elapsed() < Duration::from_secs(10) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let raw = read_http_request(&mut stream);
                        let text = String::from_utf8_lossy(&raw).to_string();
                        let first_line = text.lines().next().unwrap_or("").to_string();
                        let body = text
                            .split_once("\r\n\r\n")
                            .map(|(_, body)| body.to_string())
                            .unwrap_or_default();
                        requests.push((first_line, body));
                        let (status, response) = &responses[requests.len() - 1];
                        let reason = if *status == 200 { "OK" } else { "Error" };
                        let header = format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            response.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.flush();
                        let _ = stream.shutdown(std::net::Shutdown::Write);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
            requests
        });
        (format!("http://{address}"), server)
    }

    fn org_envelope(slug: &str, name: &str) -> (u16, String) {
        (
            200,
            serde_json::json!({
                "org": { "slug": slug, "name": name, "plan": "pro", "role": "owner" }
            })
            .to_string(),
        )
    }

    #[test]
    fn project_scope_pushes_with_the_selected_project_and_reports_org() {
        let import_body = serde_json::json!({
            "dry_run": false,
            "created": 1,
            "duplicates": 0,
            "invalid": 0,
            "errors": [],
            "beliefs": [belief_json("b_new", "open", "local project fact")]
        })
        .to_string();
        let page_body = serde_json::json!({
            "beliefs": [],
            "total": 0,
            "limit": 5_000,
            "offset": 0
        })
        .to_string();
        let (base, server) = serve_json(
            vec![
                org_envelope("memnoth", "Memnoth"),
                (200, import_body),
                (200, page_body),
            ],
            3,
        );
        let dir =
            std::env::temp_dir().join(format!("memnoth-vault-project-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = context(&dir);
        init(&ctx).unwrap();
        {
            let engine = ctx.open_vault().expect("local vault");
            let now = now_ms();
            let entity = engine
                .add_entity(EntityKind::Concept, "deploy", 0.9, now)
                .expect("entity");
            engine
                .ingest_observation_attributed(
                    entity,
                    "local project fact",
                    "decision",
                    0.9,
                    now,
                    "{}",
                    Some(now),
                )
                .expect("observation");
        }
        let mut client = memnoth_cloud_client::CloudClient::with_base_url(&base).unwrap();
        client.set_auth_token("test-token".into());

        let outcome = sync_cloud_scoped_with_client(&ctx, &client, Some("proj_1"), None)
            .expect("project-scoped sync");
        let requests = server.join().expect("fake cloud thread");

        assert_eq!(requests[0].0, "GET /api/v1/org HTTP/1.1");
        assert!(
            requests[1]
                .0
                .starts_with("POST /api/v1/vault/beliefs/import ")
        );
        let import: serde_json::Value = serde_json::from_str(&requests[1].1).expect("import body");
        assert_eq!(import["project_id"], "proj_1");
        assert!(import.get("team_id").is_none(), "{import}");
        assert!(
            requests[2]
                .0
                .starts_with("GET /api/v1/vault/beliefs?project=proj_1&limit=5000 "),
            "{:?}",
            requests[2].0
        );
        assert_eq!(outcome.data["scope"], "project");
        assert_eq!(outcome.data["project_id"], "proj_1");
        assert_eq!(outcome.data["org_slug"], "memnoth");
        assert_eq!(outcome.data["org_name"], "Memnoth");
        assert!(outcome.data["hint"].is_null(), "{}", outcome.data);
        assert_eq!(outcome.data["pushed"], 1);
        assert!(outcome.text.contains("project proj_1"), "{}", outcome.text);
        assert!(
            outcome.text.contains("Memnoth (memnoth)"),
            "{}",
            outcome.text
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_created_count_is_recovered_from_returned_beliefs() {
        // Regression: a production import returned `created: 0` while it
        // inserted four beliefs and listed all four under `beliefs`; the next
        // run saw four duplicates. The first sync must report the pushes.
        let beliefs: Vec<_> = (0..4)
            .map(|index| {
                let mut belief = belief_json(&format!("b{index}"), "open", "local fact");
                belief["project_id"] = serde_json::json!("proj_1");
                belief
            })
            .collect();
        let import_body = serde_json::json!({
            "dry_run": false,
            "created": 0,
            "duplicates": 0,
            "invalid": 0,
            "errors": [],
            "beliefs": beliefs
        })
        .to_string();
        let page_body = serde_json::json!({
            "beliefs": [],
            "total": 0,
            "limit": 5_000,
            "offset": 0
        })
        .to_string();
        let (base, server) = serve_json(
            vec![
                org_envelope("default", "Default"),
                (200, import_body),
                (200, page_body),
            ],
            3,
        );
        let dir = std::env::temp_dir().join(format!(
            "memnoth-vault-created-count-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = context(&dir);
        init(&ctx).unwrap();
        {
            let engine = ctx.open_vault().expect("local vault");
            let now = now_ms();
            for index in 0..4 {
                let entity = engine
                    .add_entity(EntityKind::Concept, &format!("e{index}"), 0.9, now)
                    .expect("entity");
                engine
                    .ingest_observation_attributed(
                        entity,
                        "local fact",
                        "fact",
                        0.9,
                        now,
                        "{}",
                        Some(now),
                    )
                    .expect("observation");
            }
        }
        let mut client = memnoth_cloud_client::CloudClient::with_base_url(&base).unwrap();
        client.set_auth_token("test-token".into());

        let outcome = sync_cloud_scoped_with_client(&ctx, &client, Some("proj_1"), None)
            .expect("project-scoped sync");
        let _requests = server.join().expect("fake cloud thread");

        assert_eq!(outcome.data["pushed"], 4, "{}", outcome.data);
        assert_eq!(outcome.data["duplicates"], 0);
        assert!(
            outcome.text.contains("pushed     4 new"),
            "{}",
            outcome.text
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dry_run_previews_without_writing_locally() {
        let import_body = serde_json::json!({
            "dry_run": true,
            "created": 1,
            "duplicates": 0,
            "invalid": 0,
            "errors": [],
            "beliefs": []
        })
        .to_string();
        let page_body = serde_json::json!({
            "beliefs": [belief_json("b_remote", "open", "remote preview fact")],
            "total": 1,
            "limit": 5_000,
            "offset": 0
        })
        .to_string();
        let (base, server) = serve_json(
            vec![
                org_envelope("memnoth", "Memnoth"),
                (200, import_body),
                (200, page_body),
            ],
            3,
        );
        let dir =
            std::env::temp_dir().join(format!("memnoth-vault-dry-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = context(&dir);
        init(&ctx).unwrap();
        {
            let engine = ctx.open_vault().expect("local vault");
            let now = now_ms();
            let entity = engine
                .add_entity(EntityKind::Concept, "deploy", 0.9, now)
                .expect("entity");
            engine
                .ingest_observation_attributed(
                    entity,
                    "local preview fact",
                    "decision",
                    0.9,
                    now,
                    "{}",
                    Some(now),
                )
                .expect("observation");
        }
        let mut client = memnoth_cloud_client::CloudClient::with_base_url(&base).unwrap();
        client.set_auth_token("test-token".into());

        let outcome =
            sync_cloud_scoped_with_client_options(&ctx, &client, Some("proj_1"), None, true)
                .expect("dry-run sync");
        let requests = server.join().expect("fake cloud thread");

        let import: serde_json::Value = serde_json::from_str(&requests[1].1).expect("import body");
        assert_eq!(import["dry_run"], true);
        assert_eq!(outcome.data["dry_run"], true);
        assert_eq!(outcome.data["pushed"], 1);
        assert_eq!(outcome.data["pull_applied"], 1);
        assert!(outcome.text.contains("dry run"), "{}", outcome.text);
        assert!(
            outcome.text.contains("no changes written"),
            "{}",
            outcome.text
        );

        // Nothing from the remote page was inserted locally.
        let engine = ctx.open_vault().expect("local vault");
        let now = now_ms();
        let entity = engine
            .find_entities_by_name("ignored", now)
            .expect("lookup")
            .into_iter()
            .next();
        assert!(entity.is_none(), "dry run must not create remote entities");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scope_refusal_names_active_org_and_fix_commands() {
        let (base, server) = serve_json(
            vec![
                org_envelope("memnoth", "Memnoth"),
                (404, r#"{"error":"project not found"}"#.to_string()),
            ],
            2,
        );
        let dir = std::env::temp_dir().join(format!(
            "memnoth-vault-scope-refusal-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = context(&dir);
        init(&ctx).unwrap();
        let mut client = memnoth_cloud_client::CloudClient::with_base_url(&base).unwrap();
        client.set_auth_token("test-token".into());

        let error = sync_cloud_scoped_with_client(&ctx, &client, Some("missing_proj"), None)
            .expect_err("404 scope must fail clearly");
        let _ = server.join();

        assert_eq!(error.code, 1);
        assert!(
            error.message.contains("Memnoth (memnoth)"),
            "message must name the active org: {}",
            error.message
        );
        assert!(
            error.message.contains("project missing_proj"),
            "{}",
            error.message
        );
        let fix = error.fix.unwrap_or_default();
        assert!(fix.contains("mn projects list"), "{fix}");
        assert!(fix.contains("mn org switch-org <slug>"), "{fix}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn team_scope_tags_pushes_and_pulls_only_that_teams_beliefs() {
        let import_body = serde_json::json!({
            "dry_run": false,
            "created": 1,
            "duplicates": 0,
            "invalid": 0,
            "errors": [],
            "beliefs": [team_belief_json(
                "b_created",
                "open",
                "local team fact",
                "team_1",
                "Platform"
            )]
        })
        .to_string();
        let page_body = serde_json::json!({
            "beliefs": [
                team_belief_json("b_team", "open", "remote team fact", "team_1", "Platform"),
                team_belief_json("b_other", "open", "other team secret", "team_2", "Other"),
                team_belief_json("b_retired", "retracted", "retired team fact", "team_1", "Platform")
            ],
            "total": 3,
            "limit": 5_000,
            "offset": 0
        })
        .to_string();

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake cloud");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let address = listener.local_addr().expect("fake cloud address");
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            let responses = [
                serde_json::json!({
                    "org": { "slug": "memnoth", "name": "Memnoth", "plan": "pro", "role": "owner" }
                })
                .to_string(),
                import_body,
                page_body,
            ];
            let started = Instant::now();
            while requests.len() < responses.len() && started.elapsed() < Duration::from_secs(10) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let raw = read_http_request(&mut stream);
                        let text = String::from_utf8_lossy(&raw).to_string();
                        let first_line = text.lines().next().unwrap_or("").to_string();
                        let body = text
                            .split_once("\r\n\r\n")
                            .map(|(_, body)| body.to_string())
                            .unwrap_or_default();
                        requests.push((first_line, body));
                        write_json_response(&mut stream, &responses[requests.len() - 1]);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
            requests
        });

        let dir =
            std::env::temp_dir().join(format!("memnoth-vault-team-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = context(&dir);
        init(&ctx).unwrap();
        {
            let engine = ctx.open_vault().expect("local vault");
            let now = now_ms();
            let entity = engine
                .add_entity(EntityKind::Concept, "deploy", 0.9, now)
                .expect("entity");
            engine
                .ingest_observation_attributed(
                    entity,
                    "local team fact",
                    "decision",
                    0.9,
                    now,
                    "{}",
                    Some(now),
                )
                .expect("observation");
        }
        let mut client =
            memnoth_cloud_client::CloudClient::with_base_url(&format!("http://{address}")).unwrap();
        client.set_auth_token("test-token".into());

        let outcome =
            sync_cloud_scoped_with_client(&ctx, &client, None, Some("team_1")).expect("vault sync");
        let requests = server.join().expect("fake cloud thread");

        assert_eq!(requests.len(), 3, "org, import then pull: {requests:?}");
        assert!(
            requests[0].0.starts_with("GET /api/v1/org "),
            "{:?}",
            requests[0].0
        );
        assert!(
            requests[1]
                .0
                .starts_with("POST /api/v1/vault/beliefs/import "),
            "{:?}",
            requests[1].0
        );
        let import: serde_json::Value =
            serde_json::from_str(&requests[1].1).expect("import request body");
        assert_eq!(import["team_id"], "team_1");
        assert!(import.get("project_id").is_none(), "{import}");
        assert_eq!(import["items"][0]["content"], "local team fact");
        assert!(
            requests[2]
                .0
                .starts_with("GET /api/v1/vault/beliefs?team=team_1&limit=5000 "),
            "{:?}",
            requests[2].0
        );

        assert_eq!(outcome.data["scope"], "team");
        assert_eq!(outcome.data["team_id"], "team_1");
        assert_eq!(outcome.data["team_name"], "Platform");
        assert_eq!(outcome.data["project_id"], serde_json::Value::Null);
        assert_eq!(outcome.data["org_slug"], "memnoth");
        assert_eq!(outcome.data["org_name"], "Memnoth");
        assert!(outcome.data["hint"].is_null());
        assert_eq!(outcome.data["pushed"], 1);
        assert_eq!(outcome.data["pull_applied"], 1);
        assert_eq!(outcome.data["retracted_skipped"], 1);
        assert!(
            outcome.text.contains("team Platform (team_1)"),
            "{}",
            outcome.text
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_and_team_scopes_are_rejected_together_before_network() {
        let dir = std::env::temp_dir().join(format!(
            "memnoth-vault-scope-conflict-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = context(&dir);
        let client =
            memnoth_cloud_client::CloudClient::with_base_url("http://127.0.0.1:9").unwrap();
        let error = sync_cloud_scoped_with_client(&ctx, &client, Some("p1"), Some("team_1"))
            .expect_err("mutually exclusive scopes");
        assert!(
            error
                .message
                .contains("--project and --team cannot be combined"),
            "{}",
            error.message
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
