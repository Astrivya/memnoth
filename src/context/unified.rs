//! Unified context over the vault and the code graph.
//!
//! One cited vocabulary behind `mn context search|remember|explain|pack|stale`
//! and the matching `/context ...` slash commands. It composes the existing
//! vault engine (`memnoth_engine::MemoryEngine`, observations, provenance,
//! temporal supersession) and the existing code graph (`crate::kg`) rather
//! than introducing a second store: the CLI, the TUI and the MCP surface read
//! one vault and one graph.
//!
//! Read-only commands (`search`, `explain`, `pack`, `stale`) never mutate
//! state. `remember` is the one write, and it goes through the same attributed
//! observation path `vault remember` uses, adding the context `scope` to the
//! observation provenance.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, bail};
use memnoth_engine::vault_history::{lineage_ids, provenance_of};
use memnoth_engine::{Entity, EntityKind, MemoryEngine};
use rusqlite::OptionalExtension;
use serde_json::{Value, json};

use crate::context::AppContext;
use crate::output::{ErrorOutcome, ExitCode, Outcome, ellipsize, parse_when, rfc3339};

/// The observation kinds a context belief may carry. `belief` is accepted as a
/// convenient label and stored as `fact` so the engine vocabulary stays stable.
const CONTEXT_KINDS: [&str; 6] = [
    "belief",
    "fact",
    "decision",
    "lesson",
    "gotcha",
    "correction",
];

/// Which source a unified search should read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceScope {
    All,
    Vault,
    Code,
}

impl SourceScope {
    fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Vault => "vault",
            Self::Code => "code",
        }
    }

    fn includes_vault(self) -> bool {
        matches!(self, Self::All | Self::Vault)
    }

    fn includes_code(self) -> bool {
        matches!(self, Self::All | Self::Code)
    }
}

fn parse_source_scope(raw: &str) -> Result<SourceScope> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "all" | "both" => Ok(SourceScope::All),
        "vault" | "memory" | "beliefs" => Ok(SourceScope::Vault),
        "code" | "graph" | "kg" => Ok(SourceScope::Code),
        other => bail!("scope must be one of all, vault, code (got {other:?})"),
    }
}

fn parse_instant(at: Option<&str>) -> Result<i64, ErrorOutcome> {
    match at {
        None => Ok(memnoth_engine::now_ms()),
        Some(when) => parse_when(when).map_err(|error| {
            ErrorOutcome::usage(format!("invalid --as-of value: {error}"))
                .with_cause("unrecognized date format")
                .with_fix("use RFC 3339 (2026-09-01T00:00:00Z), a date (2026-09-01), or epoch milliseconds")
                .with_docs_url(crate::context::docs_url("context/explain"))
        }),
    }
}

fn open_vault(ctx: &AppContext, action: &'static str) -> Result<MemoryEngine, ErrorOutcome> {
    ctx.open_vault().map_err(|error| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(error.to_string())
            .with_fix("run `memnoth vault init` to create the vault")
            .with_docs_url(crate::context::docs_url(&format!("context/{action}")))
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
        .with_docs_url(crate::context::docs_url(&format!("context/{action}")))
}

fn workspace_label(root: &Path) -> String {
    root.display().to_string().replace('\\', "/")
}

fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4).max(1)
}

fn truncate_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let head: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", head.trim_end())
}

fn query_tokens(query: &str) -> Vec<String> {
    let mut tokens: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|token| token.len() >= 2)
        .map(str::to_ascii_lowercase)
        .collect();
    tokens.sort();
    tokens.dedup();
    tokens
}

fn query_tokens_in_order(query: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    for token in query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|token| token.len() >= 2)
    {
        let lower = token.to_ascii_lowercase();
        if !tokens.contains(&lower) {
            tokens.push(lower);
        }
        if tokens.len() >= 8 {
            break;
        }
    }
    tokens
}

/// Vault retrieval with a forgiving per-token fallback: exact multi-token
/// hybrid search first, then per-token fusion when the AND-shaped FTS query
/// matches nothing.
fn search_vault_hits(
    engine: &MemoryEngine,
    query: &str,
    limit: usize,
    as_of: i64,
) -> Result<Vec<(Entity, f64)>> {
    let exact = engine.hybrid_search(query, limit, as_of)?;
    if !exact.is_empty() {
        return Ok(exact);
    }
    let mut scores: HashMap<i64, f64> = HashMap::new();
    for token in query_tokens_in_order(query) {
        let Ok(hits) = engine.hybrid_search(&token, limit, as_of) else {
            continue;
        };
        for (entity, score) in hits {
            let entry = scores.entry(entity.id).or_insert(0.0);
            *entry = (*entry + score).min(2.0);
        }
        if scores.len() >= limit.saturating_mul(4) {
            break;
        }
    }
    let mut hits: Vec<(Entity, f64)> = Vec::new();
    for (id, score) in scores {
        if let Ok(Some(entity)) = engine.entity_at(id, as_of) {
            hits.push((entity, score));
        }
    }
    hits.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.id.cmp(&b.0.id))
    });
    hits.truncate(limit);
    Ok(hits)
}

/// Read the current facts of one entity as of `as_of`, each carrying its
/// observation id, temporal window, provenance view and context fields.
fn entity_facts(engine: &MemoryEngine, entity_id: i64, as_of: i64) -> Result<Vec<Value>> {
    let conn = engine.connection();
    let mut stmt = conn.prepare(
        "SELECT id, content, kind, confidence, valid_from, valid_to, recorded_at, provenance
           FROM observations
          WHERE entity_id = ?1
            AND valid_from <= ?2
            AND (valid_to IS NULL OR valid_to > ?2)
            AND (invalid_at IS NULL OR invalid_at > ?2)
          ORDER BY valid_from, id",
    )?;
    let rows = stmt.query_map(rusqlite::params![entity_id, as_of], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, f64>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, Option<i64>>(5)?,
            row.get::<_, Option<i64>>(6)?,
            row.get::<_, Option<String>>(7)?,
        ))
    })?;
    let mut facts = Vec::new();
    for row in rows {
        let (id, content, kind, confidence, valid_from, valid_to, recorded_at, provenance) = row?;
        let mut fact = provenance_of(provenance.as_deref(), recorded_at);
        let raw: Option<Value> = provenance
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        let extra = |key: &str| {
            raw.as_ref()
                .and_then(|value| value.get(key))
                .cloned()
                .unwrap_or(Value::Null)
        };
        fact["observation_id"] = json!(id);
        fact["entity_id"] = json!(entity_id);
        fact["content"] = json!(content);
        fact["kind"] = json!(kind);
        fact["confidence"] = json!(confidence);
        fact["valid_from"] = json!(valid_from);
        fact["valid_to"] = json!(valid_to);
        fact["scope"] = extra("scope");
        fact["commit"] = extra("commit");
        fact["reason"] = extra("reason");
        fact["symbol"] = extra("symbol");
        fact["file"] = extra("file");
        fact["citation"] = json!(format!("vault://observation/{id}"));
        facts.push(fact);
    }
    Ok(facts)
}

fn parse_metadata(entity: &Entity) -> Value {
    serde_json::from_str::<Value>(&entity.metadata).unwrap_or(Value::Null)
}

fn entity_metadata_scope(entity: &Entity) -> Option<String> {
    parse_metadata(entity)
        .get("scope")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|scope| !scope.is_empty())
        .map(str::to_owned)
}

fn compact_provenance(fact: &Value) -> Value {
    json!({
        "author": fact["author"].clone(),
        "agent": fact["agent"].clone(),
        "source": fact["source"].clone(),
        "commit": fact["commit"].clone(),
        "scope": fact["scope"].clone(),
        "recorded_at": fact["date"].clone(),
        "valid_from": fact["valid_from"].clone(),
        "reason": fact["reason"].clone(),
        "citation": fact["citation"].clone(),
    })
}

fn fact_scope(fact: &Value, entity_scope: Option<&String>) -> Option<String> {
    fact["scope"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| entity_scope.cloned())
}

/// Build the text snippet for one vault hit from its observation contents,
/// bounded to `max_chars`.
fn build_text(facts: &[Value], summary: Option<&str>, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut out = String::new();
    for fact in facts {
        let content = fact["content"].as_str().unwrap_or_default().trim();
        if content.is_empty() {
            continue;
        }
        let separator = usize::from(!out.is_empty());
        let used = out.chars().count();
        if used + separator + content.chars().count() > max_chars {
            let remaining = max_chars.saturating_sub(used + separator);
            if remaining >= 24 {
                if separator == 1 {
                    out.push(' ');
                }
                out.push_str(&truncate_text(content, remaining));
            }
            break;
        }
        if separator == 1 {
            out.push(' ');
        }
        out.push_str(content);
    }
    if out.is_empty()
        && let Some(summary) = summary.map(str::trim).filter(|value| !value.is_empty())
    {
        out.push_str(&truncate_text(summary, max_chars));
    }
    out
}

fn rank_facts(facts: &mut [Value], tokens: &[String]) {
    facts.sort_by(|a, b| {
        let overlap = |fact: &Value| {
            let lower = fact["content"]
                .as_str()
                .unwrap_or_default()
                .to_ascii_lowercase();
            tokens
                .iter()
                .filter(|token| lower.contains(token.as_str()))
                .count()
        };
        overlap(b)
            .cmp(&overlap(a))
            .then_with(|| {
                b["valid_from"]
                    .as_i64()
                    .unwrap_or(0)
                    .cmp(&a["valid_from"].as_i64().unwrap_or(0))
            })
            .then_with(|| {
                b["observation_id"]
                    .as_i64()
                    .cmp(&a["observation_id"].as_i64())
            })
    });
}

/// Whether the workspace has a readable, current code graph.
fn code_graph_available(ctx: &AppContext) -> bool {
    ctx.graph_path.is_file()
        && crate::kg::status(ctx)
            .map(|status| status.indexed && !status.wrong_root)
            .unwrap_or(false)
}

/// Read one symbol's definition status from the existing graph module.
/// `Some(true)` resolved, `Some(false)` unresolved in an available graph,
/// `None` when no graph could answer.
fn resolve_symbol(ctx: &AppContext, symbol: &str) -> Option<bool> {
    crate::kg::def(ctx, symbol)
        .ok()
        .map(|report| report.resolved)
}

/// One unified search request's filters and bounds.
struct SearchPlan<'a> {
    scope: SourceScope,
    type_filter: Option<&'a str>,
    belief_scope: Option<&'a str>,
    as_of: i64,
    limit: usize,
    text_chars: usize,
}

fn read_source_line(root: &Path, path: &str, line: i64) -> String {
    if path.is_empty() || line <= 0 {
        return String::new();
    }
    let Ok(text) = std::fs::read_to_string(root.join(path)) else {
        return String::new();
    };
    text.lines()
        .nth((line - 1) as usize)
        .map(str::trim)
        .unwrap_or_default()
        .chars()
        .take(400)
        .collect()
}

/// One unified search candidate set: vault hits and code hits, each already in
/// its own ranking order, with status metadata for the code arm.
fn collect_candidates(
    ctx: &AppContext,
    engine: &MemoryEngine,
    query: &str,
    plan: &SearchPlan<'_>,
) -> Result<(Vec<Value>, Value), ErrorOutcome> {
    let scope = plan.scope;
    let type_filter = plan.type_filter;
    let as_of = plan.as_of;
    let limit = plan.limit;
    let text_chars = plan.text_chars;
    let tokens = query_tokens(query);

    let mut vault_hits: Vec<Value> = Vec::new();
    let mut code_hits: Vec<Value> = Vec::new();
    let mut code_status = json!({"searched": false, "available": null});

    if scope.includes_vault() {
        let over = limit.saturating_mul(3).clamp(limit, 100);
        let found = search_vault_hits(engine, query, over, as_of)
            .map_err(|error| vault_failure("search", "failed to search the vault", error))?;
        for (entity, score) in found {
            if vault_hits.len() >= limit {
                break;
            }
            let entity_scope = entity_metadata_scope(&entity);
            let mut facts = entity_facts(engine, entity.id, as_of)
                .map_err(|error| vault_failure("search", "failed to read observations", error))?;
            for fact in facts.iter_mut() {
                if fact["scope"].is_null()
                    && let Some(scope) = entity_scope.as_deref()
                {
                    fact["scope"] = json!(scope);
                }
            }
            if let Some(want) = plan.belief_scope {
                facts.retain(|fact| {
                    fact["scope"]
                        .as_str()
                        .is_some_and(|value| value.eq_ignore_ascii_case(want))
                });
                if facts.is_empty() {
                    continue;
                }
            }
            if let Some(want) = type_filter {
                let entity_matches = entity.kind.as_str().eq_ignore_ascii_case(want)
                    || matches!(
                        want.to_ascii_lowercase().as_str(),
                        "belief" | "beliefs" | "vault" | "entity"
                    );
                let fact_matches: Vec<Value> = facts
                    .iter()
                    .filter(|fact| {
                        fact["kind"]
                            .as_str()
                            .is_some_and(|kind| kind.eq_ignore_ascii_case(want))
                    })
                    .cloned()
                    .collect();
                if !fact_matches.is_empty() {
                    facts = fact_matches;
                } else if !entity_matches {
                    continue;
                }
            }
            rank_facts(&mut facts, &tokens);
            let text = build_text(&facts, entity.summary.as_deref(), text_chars);
            let facts_out: Vec<Value> = facts.into_iter().take(5).collect();
            let provenance = facts_out
                .first()
                .map(compact_provenance)
                .unwrap_or_else(|| {
                    json!({
                        "author": null, "agent": null, "source": null, "commit": null,
                        "scope": entity_scope.clone(), "recorded_at": null,
                        "valid_from": entity.valid_from, "reason": null, "citation": null,
                    })
                });
            let mut citations: Vec<String> = vec![format!("vault://entity/{}", entity.id)];
            for fact in &facts_out {
                if let Some(citation) = fact["citation"].as_str() {
                    citations.push(citation.to_string());
                }
            }
            vault_hits.push(json!({
                "id": format!("vault:entity:{}", entity.id),
                "source": "vault",
                "type": "belief",
                "kind": entity.kind.as_str(),
                "name": entity.name,
                "title": entity.name,
                "entity_id": entity.id,
                "score": score,
                "summary": entity.summary.clone(),
                "confidence": entity.confidence,
                "valid_from": entity.valid_from,
                "valid_to": entity.valid_to,
                "text": text,
                "facts": facts_out,
                "provenance": provenance,
                "citation": format!("vault://entity/{}", entity.id),
                "citations": citations,
            }));
        }
    }

    if scope.includes_code() {
        code_status["searched"] = json!(true);
        let workspace = workspace_label(&ctx.root);
        match crate::kg::search(ctx, &[query.to_string()], limit) {
            Ok(found) => {
                code_status["available"] = json!(true);
                let total = found.len().max(1);
                for (index, hit) in found.into_iter().enumerate() {
                    if code_hits.len() >= limit {
                        break;
                    }
                    let name = hit.name.clone();
                    let kind = hit.kind.clone();
                    let path = hit.path.clone();
                    let line = hit.line as i64;
                    let container = hit.container.clone().unwrap_or_default();
                    if let Some(want) = type_filter {
                        let lower = want.to_ascii_lowercase();
                        let kind_matches = kind.eq_ignore_ascii_case(want)
                            || matches!(lower.as_str(), "symbol" | "symbols" | "code");
                        if !kind_matches {
                            continue;
                        }
                    }
                    let snippet = read_source_line(&ctx.root, &path, line);
                    let text = if snippet.is_empty() {
                        format!("{kind} {name} at {path}:{line}")
                    } else {
                        truncate_text(&snippet, text_chars)
                    };
                    let score = 1.0 - (index as f64) / (total as f64);
                    code_hits.push(json!({
                        "id": format!("code:{path}:{name}:{line}"),
                        "source": "code",
                        "type": "symbol",
                        "kind": kind,
                        "name": name,
                        "title": format!("{name} ({path}:{line})"),
                        "path": path,
                        "line": line,
                        "container": container,
                        "score": score,
                        "text": text,
                        "provenance": {
                            "kind": "code_graph",
                            "workspace": workspace,
                            "path": path,
                            "line": line,
                            "container": container,
                        },
                        "citation": format!("code://{path}#L{line}"),
                        "citations": [format!("code://{path}#L{line}")],
                    }));
                }
            }
            Err(error) => {
                code_status["available"] = json!(false);
                code_status["reason"] = json!(error.to_string());
            }
        }
    }

    // Reciprocal-rank fusion across sources; vault carries weight 1.0 and code
    // 0.95 so a top vault belief outranks an equally ranked symbol without
    // comparing raw scores from two different ranking systems.
    for (index, item) in vault_hits.iter_mut().enumerate() {
        let relevance = 1.0 / (61.0 + index as f64);
        item["rank"] = json!(index + 1);
        item["relevance"] = json!(relevance);
    }
    for (index, item) in code_hits.iter_mut().enumerate() {
        let relevance = 0.95 / (61.0 + index as f64);
        item["rank"] = json!(index + 1);
        item["relevance"] = json!(relevance);
    }
    let mut combined = vault_hits;
    combined.extend(code_hits);
    combined.sort_by(|a, b| {
        b["relevance"]
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&a["relevance"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a["id"]
                    .as_str()
                    .unwrap_or_default()
                    .cmp(b["id"].as_str().unwrap_or_default())
            })
    });
    for (index, item) in combined.iter_mut().enumerate() {
        item["unified_rank"] = json!(index + 1);
    }
    Ok((combined, code_status))
}

fn render_search_text(
    query: &str,
    scope: &str,
    as_of: i64,
    results: &[Value],
    vault_count: usize,
    code_count: usize,
) -> String {
    let mut text = format!(
        "context search {query:?} (scope={scope}, as_of={})\n",
        rfc3339(as_of)
    );
    if results.is_empty() {
        text.push_str("  no matching beliefs or symbols\n");
        return text.trim_end().to_string();
    }
    for (index, item) in results.iter().enumerate() {
        let source = item["source"].as_str().unwrap_or("?");
        let title = item["title"].as_str().unwrap_or("?");
        let kind = item["kind"].as_str().unwrap_or("");
        let snippet = item["text"].as_str().unwrap_or("");
        let citation = item["citation"].as_str().unwrap_or("");
        text.push_str(&format!(
            "  {}. [{source}] {title} ({kind})\n     {}\n     citation: {citation}\n",
            index + 1,
            ellipsize(snippet.lines().next().unwrap_or(snippet), 120)
        ));
    }
    text.push_str(&format!(
        "\n  {} result(s): {vault_count} vault, {code_count} code\n",
        results.len()
    ));
    text.trim_end().to_string()
}

/// `mn context search` — unified cited search over vault + code graph.
#[allow(clippy::too_many_arguments)]
pub fn search(
    ctx: &AppContext,
    query: &[String],
    scope: &str,
    type_filter: Option<&str>,
    as_of: Option<&str>,
    limit: usize,
    _json_output: bool,
) -> std::result::Result<Outcome, ErrorOutcome> {
    let query = query.join(" ");
    let query = query.trim();
    if query.is_empty() {
        return Err(ErrorOutcome::usage("the search query is empty")
            .with_cause("no query provided")
            .with_fix("run `memnoth context search <query>`")
            .with_docs_url(crate::context::docs_url("context/search")));
    }
    let scope = parse_source_scope(scope).map_err(|error| {
        ErrorOutcome::usage(error.to_string())
            .with_fix("use --scope all, vault or code")
            .with_docs_url(crate::context::docs_url("context/search"))
    })?;
    let type_filter = type_filter.map(str::trim).filter(|value| !value.is_empty());
    let as_of = parse_instant(as_of)?;
    let limit = limit.clamp(1, 50);
    let engine = open_vault(ctx, "search")?;
    let (mut results, code_status) = collect_candidates(
        ctx,
        &engine,
        query,
        &SearchPlan {
            scope,
            type_filter,
            belief_scope: None,
            as_of,
            limit,
            text_chars: 1200,
        },
    )?;
    let total_before = results.len();
    results.truncate(limit);
    let vault_count = results
        .iter()
        .filter(|item| item["source"] == json!("vault"))
        .count();
    let code_count = results.len().saturating_sub(vault_count);
    let top = results
        .first()
        .and_then(|item| item["title"].as_str())
        .map(str::to_owned);
    let next_step = match top {
        Some(title) => format!("memnoth context explain {title:?}"),
        None if type_filter.is_some() => {
            format!("memnoth context search {query:?} without --type")
        }
        None => format!("memnoth context search {query:?} with different terms"),
    };
    let data = json!({
        "tool": "context_search",
        "query": query,
        "scope": scope.label(),
        "as_of_ms": as_of,
        "results": results,
        "count": results.len(),
        "truncated": total_before > limit,
        "sources": {"vault": vault_count, "code": code_count, "code_graph": code_status},
        "next_step": next_step,
        "next_commands": [next_step],
    });
    let text = render_search_text(
        query,
        scope.label(),
        as_of,
        &results,
        vault_count,
        code_count,
    );
    Ok(Outcome::new("context.search", text, data))
}

fn derive_entity_name(content: &str) -> String {
    let words: Vec<&str> = content.split_whitespace().take(8).collect();
    let joined = words.join(" ");
    let trimmed = joined.trim_matches(|c: char| !c.is_alphanumeric());
    if trimmed.is_empty() {
        "remembered".to_string()
    } else {
        trimmed.chars().take(80).collect()
    }
}

/// `mn context remember` — record a belief/fact/decision/lesson/gotcha/
/// correction with scope, provenance and confidence.
pub fn remember(
    ctx: &AppContext,
    kind: &str,
    text: &[String],
    name: Option<&str>,
    scope: Option<&str>,
    confidence: Option<f64>,
    _json_output: bool,
) -> std::result::Result<Outcome, ErrorOutcome> {
    let content = text.join(" ");
    let content = content.trim();
    if content.is_empty() {
        return Err(ErrorOutcome::usage("the fact is empty")
            .with_cause("no content provided")
            .with_fix(
                "provide the belief text after the kind: `memnoth context remember fact <text>`",
            )
            .with_docs_url(crate::context::docs_url("context/remember")));
    }
    let kind = kind.trim().to_ascii_lowercase();
    if !CONTEXT_KINDS.contains(&kind.as_str()) {
        return Err(ErrorOutcome::usage(format!(
            "unknown context kind {kind:?}; use one of {}",
            CONTEXT_KINDS.join(", ")
        ))
        .with_cause("invalid belief kind")
        .with_fix("use one of: belief, fact, decision, lesson, gotcha, correction")
        .with_docs_url(crate::context::docs_url("context/remember")));
    }
    let stored_kind = if kind == "belief" {
        "fact"
    } else {
        kind.as_str()
    };
    let confidence = confidence.unwrap_or(0.9);
    if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
        return Err(
            ErrorOutcome::usage("--confidence must be between 0.0 and 1.0")
                .with_cause("confidence value out of range")
                .with_fix("provide a value between 0.0 and 1.0")
                .with_docs_url(crate::context::docs_url("context/remember")),
        );
    }
    let name = name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| derive_entity_name(content));
    let scope = scope
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("workspace")
        .to_string();
    let engine = open_vault(ctx, "remember")?;
    let now = memnoth_engine::now_ms();
    let existing = engine
        .find_entities_by_name(&name, now)
        .map_err(|error| vault_failure("remember", "failed to search for entity", error))?;
    let author = crate::vault::acting_user(None);
    let (entity_id, created) = match existing.first() {
        Some(entity) => (entity.id, false),
        None => {
            let entity_kind = if stored_kind == "decision" {
                EntityKind::Decision
            } else {
                EntityKind::Concept
            };
            let summary = ellipsize(content.lines().next().unwrap_or(content), 120);
            let metadata = json!({"scope": scope, "created_by": "context_remember"}).to_string();
            let id = engine
                .add_entity_full(
                    entity_kind,
                    &name,
                    Some(&summary),
                    confidence,
                    now,
                    None,
                    &metadata,
                )
                .map_err(|error| vault_failure("remember", "failed to create entity", error))?;
            (id, true)
        }
    };
    let provenance = json!({
        "user": author,
        "agent": "cli",
        "scope": scope,
    })
    .to_string();
    let observation_id = engine
        .ingest_observation_attributed(
            entity_id,
            content,
            stored_kind,
            confidence,
            now,
            &provenance,
            Some(now),
        )
        .map_err(|error| vault_failure("remember", "failed to record belief", error))?;
    let citation = format!("vault://observation/{observation_id}");
    let data = json!({
        "tool": "context_remember",
        "entity_id": entity_id,
        "entity_created": created,
        "observation_id": observation_id,
        "name": name,
        "kind": stored_kind,
        "scope": scope,
        "confidence": confidence,
        "provenance": {
            "author": author,
            "agent": "cli",
            "source": null,
            "commit": null,
            "scope": scope,
        },
        "id": format!("vault:observation:{observation_id}"),
        "entity_id_ref": format!("vault:entity:{entity_id}"),
        "citation": citation,
        "citations": [citation, format!("vault://entity/{entity_id}")],
        "at_ms": now,
        "idempotent": "a duplicate on the same day returns the existing observation id and keeps its original provenance",
    });
    let text = format!(
        "remembered\n  entity       {name} (#{entity_id}{})\n  kind         {stored_kind}\n  scope        {scope}\n  confidence   {confidence:.2}\n  author       {author}\n  observation  #{observation_id}\n  citation     {citation}\n",
        if created { ", created" } else { "" }
    );
    Ok(Outcome::new("context.remember", text, data))
}

fn entity_by_id(engine: &MemoryEngine, id: i64) -> Result<Option<Entity>> {
    engine
        .connection()
        .query_row(
            "SELECT id, kind, name, canonical_name, summary, confidence, valid_from, valid_to, metadata
               FROM entities WHERE id = ?1",
            rusqlite::params![id],
            |row| {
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
            },
        )
        .optional()
        .context("read entity by id")
}

fn entity_status(engine: &MemoryEngine, entity_id: i64) -> &'static str {
    let row: Option<(Option<i64>, Option<i64>)> = engine
        .connection()
        .query_row(
            "SELECT invalid_at, valid_to FROM entities WHERE id = ?1",
            rusqlite::params![entity_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    match row {
        Some((Some(_), _)) => "revoked",
        Some((None, Some(_))) => "superseded",
        _ => "current",
    }
}

fn entity_by_name_any(engine: &MemoryEngine, name: &str) -> Result<Option<Entity>> {
    engine
        .connection()
        .query_row(
            "SELECT id, kind, name, canonical_name, summary, confidence, valid_from, valid_to, metadata
               FROM entities WHERE name = ?1
              ORDER BY valid_from DESC, id DESC LIMIT 1",
            rusqlite::params![name],
            |row| {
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
            },
        )
        .optional()
        .context("read entity by name")
}

fn entity_for_observation(engine: &MemoryEngine, observation_id: i64) -> Result<Option<Entity>> {
    let entity_id: Option<i64> = engine
        .connection()
        .query_row(
            "SELECT entity_id FROM observations WHERE id = ?1",
            rusqlite::params![observation_id],
            |row| row.get(0),
        )
        .optional()?;
    match entity_id {
        Some(id) => entity_by_id(engine, id),
        None => Ok(None),
    }
}

fn find_entity_for_explain(
    engine: &MemoryEngine,
    name: &str,
    as_of: i64,
) -> Result<Option<Entity>> {
    if let Some(entity) = engine
        .find_entities_by_name(name, as_of)?
        .into_iter()
        .next()
    {
        return Ok(Some(entity));
    }
    // A closed belief asked for by its literal name explains that revision
    // (status superseded/revoked) instead of silently jumping to a successor.
    if let Some(entity) = entity_by_name_any(engine, name)? {
        return Ok(Some(entity));
    }
    let mut best: Option<Entity> = None;
    for id in lineage_ids(engine, name)? {
        if let Some(entity) = entity_by_id(engine, id)?
            && best
                .as_ref()
                .is_none_or(|current| entity.valid_from >= current.valid_from)
        {
            best = Some(entity);
        }
    }
    Ok(best)
}

fn belief_explain(
    engine: &MemoryEngine,
    entity: Entity,
    as_of: i64,
) -> Result<Value, ErrorOutcome> {
    let entity_scope = entity_metadata_scope(&entity);
    let mut facts = entity_facts(engine, entity.id, as_of)
        .map_err(|error| vault_failure("explain", "failed to read observations", error))?;
    for fact in facts.iter_mut() {
        if fact["scope"].is_null()
            && let Some(scope) = entity_scope.as_deref()
        {
            fact["scope"] = json!(scope);
        }
    }
    let status = entity_status(engine, entity.id);
    let mut citations: Vec<String> = vec![format!("vault://entity/{}", entity.id)];
    let mut sources: BTreeSet<String> = BTreeSet::new();
    let mut provenance: Vec<Value> = Vec::new();
    let mut seen_provenance: HashSet<String> = HashSet::new();
    for fact in &facts {
        if let Some(citation) = fact["citation"].as_str() {
            citations.push(citation.to_string());
        }
        if let Some(source) = fact["source"]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            sources.insert(source.to_string());
        }
        let compact = compact_provenance(fact);
        let key = compact.to_string();
        if seen_provenance.insert(key) {
            provenance.push(compact);
        }
    }
    let relations: Vec<Value> = engine
        .touching_relations(&[entity.id], as_of)
        .map_err(|error| vault_failure("explain", "failed to read relations", error))?
        .into_iter()
        .map(|relation| {
            json!({
                "id": relation.id,
                "source_id": relation.source_id,
                "target_id": relation.target_id,
                "kind": relation.kind,
                "confidence": relation.confidence,
                "valid_from": relation.valid_from,
                "valid_to": relation.valid_to,
            })
        })
        .collect();
    let history = match memnoth_engine::entity_history(engine, &entity.name) {
        Ok(history) => {
            let versions = history["versions"].as_array().cloned().unwrap_or_default();
            let summarized: Vec<Value> = versions
                .iter()
                .map(|version| {
                    json!({
                        "entity_id": version["entity_id"].clone(),
                        "name": version["name"].clone(),
                        "summary": version["summary"].clone(),
                        "valid_from": version["valid_from"].clone(),
                        "valid_to": version["valid_to"].clone(),
                        "change_reason": version["change_reason"].clone(),
                        "via": version["via"].clone(),
                    })
                })
                .collect();
            json!({"count": summarized.len(), "versions": summarized})
        }
        Err(error) => json!({"count": 0, "versions": [], "error": error.to_string()}),
    };
    let history_count = history["count"].as_u64().unwrap_or(0);
    let fact_count = facts.len();
    let why = format!(
        "{} current fact(s) from {} recorded source(s); belief state is {status}; {history_count} revision(s) in history.",
        fact_count,
        sources.len()
    );
    let provenance_count = provenance.len();
    Ok(json!({
        "tool": "context_explain",
        "kind": "belief",
        "found": true,
        "entity": {
            "entity_id": entity.id,
            "id": format!("vault:entity:{}", entity.id),
            "name": entity.name,
            "kind": entity.kind.as_str(),
            "summary": entity.summary,
            "confidence": entity.confidence,
            "valid_from": entity.valid_from,
            "valid_to": entity.valid_to,
            "scope": entity_scope,
            "metadata": parse_metadata(&entity),
            "status": status,
            "citation": format!("vault://entity/{}", entity.id),
        },
        "status": status,
        "as_of_ms": as_of,
        "facts": facts,
        "fact_count": fact_count,
        "sources": sources.into_iter().collect::<Vec<_>>(),
        "citations": citations,
        "provenance": provenance,
        "provenance_count": provenance_count,
        "relations": relations,
        "history": history,
        "why": why,
    }))
}

fn symbol_explain(
    ctx: &AppContext,
    engine: &MemoryEngine,
    symbol: &str,
    as_of: i64,
) -> Result<Value, ErrorOutcome> {
    let workspace = workspace_label(&ctx.root);
    let (supported, report, reason) = match crate::kg::explore(ctx, symbol) {
        Ok(report) => (true, Some(report), Value::Null),
        Err(error) => (false, None, json!(error.to_string())),
    };
    let resolved = report.as_ref().is_some_and(|report| report.resolved);
    let mut definitions: Vec<Value> = Vec::new();
    let mut references: Vec<Value> = Vec::new();
    let mut callers: Vec<Value> = Vec::new();
    let mut callees: Vec<Value> = Vec::new();
    let mut citations: Vec<String> = Vec::new();
    if let Some(report) = &report {
        if let Some(definition) = &report.definition {
            citations.push(format!("code://{}#L{}", definition.path, definition.line));
            definitions.push(json!({
                "path": definition.path,
                "line": definition.line,
                "kind": definition.kind,
                "container": definition.container,
                "snippet": definition.snippet,
            }));
        }
        for hit in &report.references {
            citations.push(format!("code://{}#L{}", hit.path, hit.line));
            references.push(json!({
                "path": hit.path,
                "line": hit.line,
                "kind": hit.kind,
                "context": hit.context,
                "call_shaped": hit.call_shaped,
            }));
        }
        for hit in &report.callers {
            citations.push(format!("code://{}#L{}", hit.path, hit.line));
            callers.push(json!({
                "path": hit.path,
                "line": hit.line,
                "kind": hit.kind,
                "context": hit.context,
                "call_shaped": hit.call_shaped,
            }));
        }
        for hit in &report.callees {
            citations.push(format!("code://{}#L{}", hit.path, hit.line));
            callees.push(json!({
                "path": hit.path,
                "line": hit.line,
                "kind": hit.kind,
                "context": hit.context,
                "call_shaped": hit.call_shaped,
            }));
        }
    }
    let mut seen = HashSet::new();
    citations.retain(|citation| seen.insert(citation.clone()));
    // Related vault beliefs: search the same name and keep vault hits only.
    let related = collect_candidates(
        ctx,
        engine,
        symbol,
        &SearchPlan {
            scope: SourceScope::Vault,
            type_filter: None,
            belief_scope: None,
            as_of,
            limit: 5,
            text_chars: 400,
        },
    )
    .map(|(items, _)| items)
    .unwrap_or_default();
    let why = if !supported {
        format!(
            "code graph unavailable: {}",
            reason.as_str().unwrap_or("not indexed")
        )
    } else if resolved {
        format!(
            "resolved to {} definition(s) with {} reference mention(s) in the indexed graph.",
            definitions.len(),
            references.len()
        )
    } else {
        format!("no declaration resolves `{symbol}` in the indexed graph.")
    };
    Ok(json!({
        "tool": "context_explain",
        "kind": "symbol",
        "found": resolved,
        "symbol": symbol,
        "resolved": resolved,
        "supported": supported,
        "workspace": workspace,
        "precision": Value::Null,
        "definitions": definitions,
        "references": references,
        "callers": callers,
        "callees": callees,
        "sources": [{"kind": "code_graph", "workspace": workspace}],
        "citations": citations,
        "related_beliefs": related,
        "why": why,
        "reason": reason,
        "as_of_ms": as_of,
    }))
}

fn render_belief_explain_text(data: &Value) -> String {
    let entity = &data["entity"];
    let name = entity["name"].as_str().unwrap_or("?");
    let id = entity["entity_id"].as_i64().unwrap_or(0);
    let kind = entity["kind"].as_str().unwrap_or("?");
    let status = data["status"].as_str().unwrap_or("current");
    let confidence = entity["confidence"].as_f64().unwrap_or(0.0);
    let mut text = format!(
        "belief {name} (#{id}, {kind}, confidence {confidence:.2}, {status})\n  citation  vault://entity/{id}\n"
    );
    if let Some(scope) = entity["scope"].as_str() {
        text.push_str(&format!("  scope     {scope}\n"));
    }
    if let Some(summary) = entity["summary"].as_str().filter(|value| !value.is_empty()) {
        text.push_str(&format!("  summary   {summary}\n"));
    }
    let facts = data["facts"].as_array().cloned().unwrap_or_default();
    if facts.is_empty() {
        text.push_str("\n  no current facts\n");
    } else {
        text.push_str("\nfacts\n");
        for fact in &facts {
            let kind = fact["kind"].as_str().unwrap_or("fact");
            let confidence = fact["confidence"].as_f64().unwrap_or(0.0);
            let content = fact["content"].as_str().unwrap_or_default();
            let citation = fact["citation"].as_str().unwrap_or("");
            text.push_str(&format!(
                "  [{kind} {confidence:.2}] {content}\n    {citation}\n"
            ));
        }
    }
    if let Some(provenance) = data["provenance"].as_array()
        && !provenance.is_empty()
    {
        text.push_str("\nprovenance\n");
        for row in provenance {
            text.push_str(&format!(
                "  author={} agent={} scope={} recorded_at={}\n",
                row["author"].as_str().unwrap_or("unknown"),
                row["agent"].as_str().unwrap_or("unknown"),
                row["scope"].as_str().unwrap_or("unknown"),
                row["recorded_at"]
                    .as_i64()
                    .map(rfc3339)
                    .unwrap_or_else(|| "unknown".to_string()),
            ));
        }
    }
    text.push_str(&format!("\nwhy: {}\n", data["why"].as_str().unwrap_or("")));
    text.trim_end().to_string()
}

fn render_symbol_explain_text(data: &Value) -> String {
    let symbol = data["symbol"].as_str().unwrap_or("?");
    let mut text = format!(
        "symbol {symbol}\n  why: {}\n",
        data["why"].as_str().unwrap_or("")
    );
    for definition in data["definitions"].as_array().into_iter().flatten() {
        let path = definition["path"].as_str().unwrap_or("");
        let line = definition["line"].as_i64().unwrap_or(0);
        let kind = definition["kind"].as_str().unwrap_or("symbol");
        text.push_str(&format!("  definition  {kind} {path}:{line}\n"));
    }
    let citations = data["citations"].as_array().cloned().unwrap_or_default();
    for citation in &citations {
        if let Some(citation) = citation.as_str() {
            text.push_str(&format!("  citation    {citation}\n"));
        }
    }
    let related = data["related_beliefs"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if !related.is_empty() {
        text.push_str("\nrelated beliefs\n");
        for item in &related {
            let title = item["title"].as_str().unwrap_or("?");
            let snippet = item["text"].as_str().unwrap_or("");
            text.push_str(&format!(
                "  {title}: {}\n",
                ellipsize(snippet.lines().next().unwrap_or(snippet), 100)
            ));
        }
    }
    text.trim_end().to_string()
}

/// `mn context explain` — provenance and source chain for a belief or symbol.
pub fn explain(
    ctx: &AppContext,
    target: &str,
    symbol: Option<&str>,
    id: Option<i64>,
    as_of: Option<&str>,
    _json_output: bool,
) -> std::result::Result<Outcome, ErrorOutcome> {
    let as_of = parse_instant(as_of)?;
    let engine = open_vault(ctx, "explain")?;
    if let Some(symbol) = symbol.map(str::trim).filter(|value| !value.is_empty()) {
        let data = symbol_explain(ctx, &engine, symbol, as_of)?;
        let text = render_symbol_explain_text(&data);
        return Ok(Outcome::new("context.explain", text, data));
    }
    if let Some(id) = id {
        let entity = entity_by_id(&engine, id)
            .map_err(|error| vault_failure("explain", "failed to read entity", error))?
            .ok_or_else(|| {
                ErrorOutcome::not_found(format!("no vault entity with id {id}"))
                    .with_fix("run `memnoth context search <query>` to find an entity")
            })?;
        let data = belief_explain(&engine, entity, as_of)?;
        let text = render_belief_explain_text(&data);
        return Ok(Outcome::new("context.explain", text, data));
    }
    let raw = target.trim();
    if raw.is_empty() {
        return Err(
            ErrorOutcome::usage("context explain needs a belief id, name or symbol")
                .with_fix("run `memnoth context explain <id-or-query>`")
                .with_docs_url(crate::context::docs_url("context/explain")),
        );
    }
    // Accept the citations `context search` prints: vault://entity/<id>,
    // vault://observation/<id> and the compact vault:entity:<id> spellings.
    if let Some(reference) = raw
        .strip_prefix("vault://entity/")
        .or_else(|| raw.strip_prefix("vault:entity:"))
        && let Ok(id) = reference.parse::<i64>()
    {
        let entity = entity_by_id(&engine, id)
            .map_err(|error| vault_failure("explain", "failed to read entity", error))?
            .ok_or_else(|| ErrorOutcome::not_found(format!("no vault entity with id {id}")))?;
        let data = belief_explain(&engine, entity, as_of)?;
        let text = render_belief_explain_text(&data);
        return Ok(Outcome::new("context.explain", text, data));
    }
    if let Some(reference) = raw
        .strip_prefix("vault://observation/")
        .or_else(|| raw.strip_prefix("vault:observation:"))
        && let Ok(id) = reference.parse::<i64>()
    {
        let entity = entity_for_observation(&engine, id)
            .map_err(|error| vault_failure("explain", "failed to read observation", error))?
            .ok_or_else(|| ErrorOutcome::not_found(format!("no vault observation with id {id}")))?;
        let data = belief_explain(&engine, entity, as_of)?;
        let text = render_belief_explain_text(&data);
        return Ok(Outcome::new("context.explain", text, data));
    }
    if let Ok(id) = raw.parse::<i64>()
        && let Some(entity) = entity_by_id(&engine, id)
            .map_err(|error| vault_failure("explain", "failed to read entity", error))?
    {
        let data = belief_explain(&engine, entity, as_of)?;
        let text = render_belief_explain_text(&data);
        return Ok(Outcome::new("context.explain", text, data));
    }
    if let Some(entity) = find_entity_for_explain(&engine, raw, as_of)
        .map_err(|error| vault_failure("explain", "failed to search for entity", error))?
    {
        let data = belief_explain(&engine, entity, as_of)?;
        let text = render_belief_explain_text(&data);
        return Ok(Outcome::new("context.explain", text, data));
    }
    if code_graph_available(ctx) || crate::kg::def(ctx, raw).is_ok() {
        let data = symbol_explain(ctx, &engine, raw, as_of)?;
        let text = render_symbol_explain_text(&data);
        return Ok(Outcome::new("context.explain", text, data));
    }
    Err(ErrorOutcome::not_found(format!(
        "no belief named `{raw}` and no code graph is available to explain a symbol"
    ))
    .with_fix("run `memnoth context search <query>` or index the workspace with `memnoth kg index`")
    .with_docs_url(crate::context::docs_url("context/explain")))
}

fn render_pack_text(data: &Value) -> String {
    let task = data["task"].as_str().unwrap_or("?");
    let budget = data["budget_tokens"].as_u64().unwrap_or(0);
    let used = data["used_tokens"].as_u64().unwrap_or(0);
    let remaining = data["remaining_tokens"].as_u64().unwrap_or(0);
    let mut text =
        format!("context pack {task:?}\n  budget {used}/{budget} tokens ({remaining} remaining)\n");
    let items = data["items"].as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        text.push_str("\n  no candidate context fit the budget\n");
    }
    for (index, item) in items.iter().enumerate() {
        let source = item["source"].as_str().unwrap_or("?");
        let title = item["title"].as_str().unwrap_or("?");
        let tokens = item["tokens"].as_u64().unwrap_or(0);
        let truncated = item["truncated"].as_bool().unwrap_or(false);
        let content = item["text"].as_str().unwrap_or("");
        let citation = item["citation"].as_str().unwrap_or("");
        text.push_str(&format!(
            "\n  {}. [{source}] {title} ({tokens} tokens{})\n     {}\n     citation: {citation}\n",
            index + 1,
            if truncated { ", truncated" } else { "" },
            content.lines().collect::<Vec<_>>().join("\n     ")
        ));
    }
    let omitted = data["omitted_count"].as_u64().unwrap_or(0);
    if omitted > 0 {
        text.push_str(&format!("\n  {omitted} candidate(s) omitted for budget\n"));
    }
    let citations = data["citations"].as_array().cloned().unwrap_or_default();
    if !citations.is_empty() {
        text.push_str("\ncitations\n");
        for citation in &citations {
            if let Some(citation) = citation.as_str() {
                text.push_str(&format!("  {citation}\n"));
            }
        }
    }
    text.trim_end().to_string()
}

/// `mn context pack` — token-budgeted, cited context bundle across vault + code.
#[allow(clippy::too_many_arguments)]
pub fn pack(
    ctx: &AppContext,
    task: &[String],
    budget: usize,
    scope: &str,
    type_filter: Option<&str>,
    as_of: Option<&str>,
    limit: usize,
    _json_output: bool,
) -> std::result::Result<Outcome, ErrorOutcome> {
    let task = task.join(" ");
    let task = task.trim();
    if task.is_empty() {
        return Err(ErrorOutcome::usage("the task is empty")
            .with_cause("no task description provided")
            .with_fix("run `memnoth context pack <task>`")
            .with_docs_url(crate::context::docs_url("context/pack")));
    }
    let budget_tokens = budget.clamp(32, 20_000);
    let limit = limit.clamp(1, 50);
    let scope = parse_source_scope(scope).map_err(|error| {
        ErrorOutcome::usage(error.to_string())
            .with_fix("use --scope all, vault or code")
            .with_docs_url(crate::context::docs_url("context/pack"))
    })?;
    let as_of = parse_instant(as_of)?;
    let type_filter = type_filter.map(str::trim).filter(|value| !value.is_empty());
    let engine = open_vault(ctx, "pack")?;
    let (candidates, code_status) = collect_candidates(
        ctx,
        &engine,
        task,
        &SearchPlan {
            scope,
            type_filter,
            belief_scope: None,
            as_of,
            limit,
            text_chars: 2000,
        },
    )?;
    let overhead = 12usize;
    let mut used = 0usize;
    let mut items: Vec<Value> = Vec::new();
    let mut omitted: Vec<Value> = Vec::new();
    let mut citations: Vec<String> = Vec::new();
    let mut seen_citations: HashSet<String> = HashSet::new();
    for candidate in &candidates {
        let raw_text = candidate["text"].as_str().unwrap_or_default().trim();
        let mut text = if raw_text.is_empty() {
            candidate["title"].as_str().unwrap_or_default().to_string()
        } else {
            raw_text.to_string()
        };
        let available = budget_tokens.saturating_sub(used);
        let mut tokens = estimate_tokens(&text) + overhead;
        let mut truncated = false;
        if tokens > available {
            if available <= overhead + 4 {
                omitted.push(json!({
                    "id": candidate["id"],
                    "source": candidate["source"],
                    "title": candidate["title"],
                    "reason": "budget",
                    "tokens_required": tokens,
                }));
                continue;
            }
            let max_chars = (available - overhead).saturating_mul(4);
            text = truncate_text(&text, max_chars);
            tokens = estimate_tokens(&text) + overhead;
            if tokens > available {
                omitted.push(json!({
                    "id": candidate["id"],
                    "source": candidate["source"],
                    "title": candidate["title"],
                    "reason": "budget",
                    "tokens_required": tokens,
                }));
                continue;
            }
            truncated = true;
        }
        used += tokens;
        let mut item = candidate.clone();
        item["text"] = json!(text);
        item["tokens"] = json!(tokens);
        item["truncated"] = json!(truncated);
        if let Some(object) = item.as_object_mut() {
            object.remove("facts");
        }
        if let Some(citation) = item["citation"].as_str()
            && seen_citations.insert(citation.to_string())
        {
            citations.push(citation.to_string());
        }
        if let Some(list) = item["citations"].as_array() {
            for citation in list {
                if let Some(text) = citation.as_str()
                    && seen_citations.insert(text.to_string())
                {
                    citations.push(text.to_string());
                }
            }
        }
        items.push(item);
    }
    let vault_items = items
        .iter()
        .filter(|item| item["source"] == json!("vault"))
        .count();
    let code_items = items.len().saturating_sub(vault_items);
    let data = json!({
        "tool": "context_pack",
        "task": task,
        "scope": scope.label(),
        "as_of_ms": as_of,
        "budget_tokens": budget_tokens,
        "used_tokens": used,
        "remaining_tokens": budget_tokens.saturating_sub(used),
        "estimator": "chars_div_4_plus_12_per_item",
        "items": items,
        "item_count": items.len(),
        "citations": citations,
        "omitted": omitted,
        "omitted_count": omitted.len(),
        "sources": {"vault": vault_items, "code": code_items, "code_graph": code_status},
        "truncated": !omitted.is_empty(),
    });
    let text = render_pack_text(&data);
    Ok(Outcome::new("context.pack", text, data))
}

const FILE_EXTENSIONS: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "py", "go", "java", "c", "h", "cpp", "hpp", "cc", "cs", "rb",
    "php", "swift", "kt", "kts", "md", "toml", "json", "yaml", "yml", "sql", "sh", "bash", "ps1",
    "css", "scss", "html", "vue", "svelte", "txt", "xml",
];

fn looks_like_path(token: &str) -> bool {
    if token.is_empty() || token.len() > 512 {
        return false;
    }
    if token.contains("://")
        || token.starts_with("mcp:")
        || token.starts_with("vault:")
        || token.starts_with("code:")
        || token.starts_with("mailto:")
    {
        return false;
    }
    if token.contains('*')
        || token.contains('?')
        || token.contains('<')
        || token.contains('>')
        || token.contains('{')
        || token.contains('}')
        || token.contains('|')
        || token.contains('"')
        || token.contains('\'')
        || token.contains('`')
    {
        return false;
    }
    let cleaned = token.trim_end_matches(['.', ',', ';', ':', ')', ']', '}']);
    let base = cleaned.rsplit(['/', '\\']).next().unwrap_or(cleaned);
    let Some((stem, ext)) = base.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() || ext.is_empty() {
        return false;
    }
    FILE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
}

fn normalize_link_path(raw: &str) -> Option<String> {
    let mut text = raw.trim();
    text = text.trim_end_matches(['.', ',', ';', ')', ']', '}', '\'', '"']);
    // Strip a trailing :line or :line:col suffix.
    if let Some((prefix, suffix)) = text.rsplit_once(':') {
        let digits = suffix
            .split(':')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()));
        if !prefix.is_empty() && digits && !prefix.contains(':') {
            text = prefix;
        }
    }
    if let Some(index) = text.find("#L")
        && index > 0
        && text[index + 2..].chars().all(|c| c.is_ascii_digit())
        && !text[index + 2..].is_empty()
    {
        text = &text[..index];
    }
    if !looks_like_path(text) {
        return None;
    }
    Some(text.replace('\\', "/"))
}

fn extract_path_links(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\''
                    | '`'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '<'
                    | '>'
                    | '|'
                    | ','
                    | ';'
                    | '='
            )
    }) {
        if let Some(path) = normalize_link_path(raw) {
            out.push(path);
        }
    }
    out
}

fn is_symbol_token(token: &str) -> bool {
    let token = token.trim_start_matches("r#");
    if token.len() < 4 || token.len() > 200 {
        return false;
    }
    if token.contains('/')
        || token.contains('\\')
        || token.contains(' ')
        || token.contains('<')
        || token.contains('*')
        || token.contains('&')
        || token.contains('(')
    {
        return false;
    }
    let parts: Vec<&str> = token.split("::").collect();
    if parts.iter().any(|part| {
        part.is_empty()
            || !part
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
    }) {
        return false;
    }
    if !token.chars().any(|c| c.is_alphabetic()) {
        return false;
    }
    !matches!(
        token.to_ascii_lowercase().as_str(),
        "true"
            | "false"
            | "null"
            | "none"
            | "fact"
            | "decision"
            | "lesson"
            | "gotcha"
            | "correction"
            | "symbol"
            | "file"
            | "path"
            | "scope"
            | "belief"
    )
}

fn extract_symbol_links(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else {
            break;
        };
        let token = after[..end].trim();
        rest = &after[end + 1..];
        let token = token.strip_suffix("()").unwrap_or(token).trim();
        if is_symbol_token(token) {
            out.push(token.to_string());
        }
    }
    out
}

/// File and symbol evidence links derived from entity metadata
/// (`{file/path/files/paths/symbol/symbols/links}`), kept deliberately simple
/// and explicit so metadata authored by a caller is honored without guessing.
fn metadata_links(entity: &Entity) -> (Vec<String>, Vec<String>) {
    let mut files = Vec::new();
    let mut symbols = Vec::new();
    let metadata = parse_metadata(entity);
    if !metadata.is_object() {
        return (files, symbols);
    }
    let mut push_file = |value: &Value| {
        if let Some(text) = value.as_str()
            && let Some(path) = normalize_link_path(text)
        {
            files.push(path);
        }
    };
    let push_files_from = |value: &Value, out: &mut Vec<String>| match value {
        Value::String(text) => {
            if let Some(path) = normalize_link_path(text) {
                out.push(path);
            }
        }
        Value::Array(items) => {
            for item in items {
                if let Some(text) = item.as_str()
                    && let Some(path) = normalize_link_path(text)
                {
                    out.push(path);
                }
            }
        }
        _ => {}
    };
    for key in ["file", "path", "source"] {
        if let Some(value) = metadata.get(key) {
            push_file(value);
        }
    }
    for key in ["files", "paths"] {
        if let Some(value) = metadata.get(key) {
            push_files_from(value, &mut files);
        }
    }
    let mut push_symbols_from = |value: &Value| match value {
        Value::String(text) => {
            let trimmed = text.trim();
            if is_symbol_token(trimmed) {
                symbols.push(trimmed.to_string());
            }
        }
        Value::Array(items) => {
            for item in items {
                if let Some(text) = item.as_str() {
                    let trimmed = text.trim();
                    if is_symbol_token(trimmed) {
                        symbols.push(trimmed.to_string());
                    }
                }
            }
        }
        _ => {}
    };
    if let Some(value) = metadata.get("symbol") {
        push_symbols_from(value);
    }
    if let Some(value) = metadata.get("symbols") {
        push_symbols_from(value);
    }
    if let Some(value) = metadata.get("symbol_name") {
        push_symbols_from(value);
    }
    if let Some(links) = metadata.get("links").and_then(Value::as_array) {
        for link in links {
            let kind = link["kind"]
                .as_str()
                .or_else(|| link["type"].as_str())
                .unwrap_or_default();
            let value = link["value"]
                .as_str()
                .or_else(|| link["path"].as_str())
                .or_else(|| link["file"].as_str())
                .or_else(|| link["symbol"].as_str())
                .unwrap_or_default();
            match kind.to_ascii_lowercase().as_str() {
                "file" | "path" => {
                    if let Some(path) = normalize_link_path(value) {
                        files.push(path);
                    }
                }
                "symbol" if is_symbol_token(value) => {
                    symbols.push(value.to_string());
                }
                _ => {}
            }
        }
    }
    (files, symbols)
}

fn relative_to_root(value: &str, root: &Path) -> Option<String> {
    let raw = value.replace('\\', "/");
    let root_text = workspace_label(root);
    let root_trimmed = root_text.trim_end_matches('/').to_string();
    let lower_root = root_trimmed.to_ascii_lowercase();
    let lower = raw.to_ascii_lowercase();
    let is_absolute = raw.starts_with('/') || (raw.len() >= 2 && raw.as_bytes()[1] == b':');
    if is_absolute {
        if raw.starts_with('/') && lower.starts_with(&format!("{lower_root}/")) {
            return Some(raw[root_trimmed.len() + 1..].to_string());
        }
        if !raw.starts_with('/') && lower.starts_with(&format!("{lower_root}/")) {
            return Some(raw[root_trimmed.len() + 1..].to_string());
        }
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for segment in raw.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

type EvidenceLink = (
    &'static str,
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
);

/// `mn context stale` — list current beliefs whose linked files no longer exist
/// or whose linked symbols no longer resolve. Read-only.
pub fn stale(
    ctx: &AppContext,
    name: Option<&str>,
    scope: Option<&str>,
    limit: usize,
    _json_output: bool,
) -> std::result::Result<Outcome, ErrorOutcome> {
    let now = memnoth_engine::now_ms();
    let limit = limit.clamp(1, 500);
    let name_filter = name.map(str::to_ascii_lowercase);
    let scope_filter = scope.map(str::trim).filter(|value| !value.is_empty());
    let root = ctx.root.clone();
    let graph_available = code_graph_available(ctx);
    let engine = open_vault(ctx, "stale")?;

    let mut entities_checked = 0usize;
    let mut observations_checked = 0usize;
    let mut file_links_checked = 0usize;
    let mut symbol_links_checked = 0usize;
    let mut unverified_links = 0usize;
    let mut stale_rows: Vec<Value> = Vec::new();
    let mut unverified_rows: Vec<Value> = Vec::new();
    let mut seen_stale: HashSet<(i64, String, String)> = HashSet::new();
    let mut symbol_cache: HashMap<String, Option<bool>> = HashMap::new();

    let entities = engine
        .entities_current()
        .map_err(|error| vault_failure("stale", "failed to read entities", error))?;
    for entity in entities {
        let entity_lower = entity.name.to_ascii_lowercase();
        if let Some(filter) = &name_filter
            && !entity_lower.contains(filter)
        {
            continue;
        }
        entities_checked += 1;
        let entity_scope = entity_metadata_scope(&entity);
        let scope_allowed = |scope: Option<&String>| -> bool {
            match &scope_filter {
                None => true,
                Some(want) => scope.is_some_and(|value| value.eq_ignore_ascii_case(want)),
            }
        };
        let mut links: Vec<EvidenceLink> = Vec::new();
        if entity.kind == EntityKind::File
            && let Some(path) = normalize_link_path(&entity.name)
            && scope_allowed(entity_scope.as_ref())
        {
            links.push((
                "file",
                path,
                None,
                Some(entity.name.clone()),
                entity_scope.clone(),
            ));
        }
        if entity.kind == EntityKind::Symbol && scope_allowed(entity_scope.as_ref()) {
            links.push((
                "symbol",
                entity.name.clone(),
                None,
                Some(entity.name.clone()),
                entity_scope.clone(),
            ));
        }
        let (meta_files, meta_symbols) = metadata_links(&entity);
        if scope_allowed(entity_scope.as_ref()) {
            for path in meta_files {
                links.push(("file", path, None, None, entity_scope.clone()));
            }
            for symbol in meta_symbols {
                links.push(("symbol", symbol, None, None, entity_scope.clone()));
            }
        }
        let facts = entity_facts(&engine, entity.id, now)
            .map_err(|error| vault_failure("stale", "failed to read observations", error))?;
        for fact in &facts {
            observations_checked += 1;
            let fact_scope = fact_scope(fact, entity_scope.as_ref());
            if !scope_allowed(fact_scope.as_ref()) {
                continue;
            }
            let obs_id = fact["observation_id"].as_i64();
            let content = fact["content"].as_str().unwrap_or_default().to_string();
            let evidence = Some(truncate_text(&content, 300));
            if let Some(source) = fact["source"].as_str()
                && let Some(path) = normalize_link_path(source)
            {
                links.push(("file", path, obs_id, evidence.clone(), fact_scope.clone()));
            }
            if let Some(file) = fact["file"].as_str()
                && let Some(path) = normalize_link_path(file)
            {
                links.push(("file", path, obs_id, evidence.clone(), fact_scope.clone()));
            }
            if let Some(symbol) = fact["symbol"].as_str()
                && is_symbol_token(symbol.trim())
            {
                links.push((
                    "symbol",
                    symbol.trim().to_string(),
                    obs_id,
                    evidence.clone(),
                    fact_scope.clone(),
                ));
            }
            for path in extract_path_links(&content) {
                links.push(("file", path, obs_id, evidence.clone(), fact_scope.clone()));
            }
            for symbol in extract_symbol_links(&content) {
                links.push((
                    "symbol",
                    symbol,
                    obs_id,
                    evidence.clone(),
                    fact_scope.clone(),
                ));
            }
        }
        for (kind, value, obs_id, evidence, scope) in links {
            let entity_citation = format!("vault://entity/{}", entity.id);
            let citation = obs_id
                .map(|id| format!("vault://observation/{id}"))
                .unwrap_or_else(|| entity_citation.clone());
            match kind {
                "file" => {
                    file_links_checked += 1;
                    let Some(relative) = relative_to_root(&value, &root) else {
                        unverified_links += 1;
                        if unverified_rows.len() < limit {
                            unverified_rows.push(json!({
                                "entity_id": entity.id,
                                "name": entity.name,
                                "observation_id": obs_id,
                                "link": {"kind": "file", "value": value},
                                "reason": "outside_workspace",
                                "citation": citation,
                            }));
                        }
                        continue;
                    };
                    if root.join(&relative).exists() {
                        continue;
                    }
                    let key = (entity.id, "file".to_string(), relative.clone());
                    if !seen_stale.insert(key) {
                        continue;
                    }
                    stale_rows.push(json!({
                        "entity_id": entity.id,
                        "name": entity.name,
                        "entity_kind": entity.kind.as_str(),
                        "observation_id": obs_id,
                        "reason": "file_missing",
                        "link": {"kind": "file", "value": relative, "raw": value},
                        "evidence": evidence,
                        "scope": scope,
                        "citation": citation,
                        "entity_citation": entity_citation,
                        "checked_at_ms": now,
                    }));
                }
                "symbol" => {
                    symbol_links_checked += 1;
                    let resolution = match symbol_cache.get(&value).copied() {
                        Some(cached) => cached,
                        None => {
                            let resolved = if graph_available {
                                resolve_symbol(ctx, &value)
                            } else {
                                None
                            };
                            symbol_cache.insert(value.clone(), resolved);
                            resolved
                        }
                    };
                    match resolution {
                        Some(false) => {
                            let key = (entity.id, "symbol".to_string(), value.clone());
                            if !seen_stale.insert(key) {
                                continue;
                            }
                            stale_rows.push(json!({
                                "entity_id": entity.id,
                                "name": entity.name,
                                "entity_kind": entity.kind.as_str(),
                                "observation_id": obs_id,
                                "reason": "symbol_unresolved",
                                "link": {"kind": "symbol", "value": value},
                                "evidence": evidence,
                                "scope": scope,
                                "citation": citation,
                                "entity_citation": entity_citation,
                                "checked_at_ms": now,
                            }));
                        }
                        Some(true) => {}
                        None => {
                            unverified_links += 1;
                            if unverified_rows.len() < limit {
                                unverified_rows.push(json!({
                                    "entity_id": entity.id,
                                    "name": entity.name,
                                    "observation_id": obs_id,
                                    "link": {"kind": "symbol", "value": value},
                                    "reason": if graph_available { "symbol_resolution_unavailable" } else { "no_code_graph" },
                                    "citation": citation,
                                }));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Stable output order: by entity id, then reason, then link value.
    stale_rows.sort_by(|a, b| {
        a["entity_id"]
            .as_i64()
            .unwrap_or(0)
            .cmp(&b["entity_id"].as_i64().unwrap_or(0))
            .then_with(|| {
                a["reason"]
                    .as_str()
                    .unwrap_or_default()
                    .cmp(b["reason"].as_str().unwrap_or_default())
            })
            .then_with(|| {
                a["link"]["value"]
                    .as_str()
                    .unwrap_or_default()
                    .cmp(b["link"]["value"].as_str().unwrap_or_default())
            })
    });
    let total_stale = stale_rows.len();
    let stale_entities = stale_rows
        .iter()
        .filter_map(|row| row["entity_id"].as_i64())
        .collect::<HashSet<_>>()
        .len();
    stale_rows.truncate(limit);
    let data = json!({
        "tool": "context_stale",
        "checked_at_ms": now,
        "workspace": workspace_label(&root),
        "graph_available": graph_available,
        "summary": {
            "entities_checked": entities_checked,
            "observations_checked": observations_checked,
            "file_links_checked": file_links_checked,
            "symbol_links_checked": symbol_links_checked,
            "stale_entities": stale_entities,
            "stale_links": total_stale,
            "unverified_links": unverified_links,
        },
        "stale": stale_rows,
        "count": total_stale,
        "truncated": total_stale > limit,
        "unverified": unverified_rows,
        "unverified_count": unverified_links,
        "note": "Read-only audit: file evidence is checked against the served workspace; symbol evidence is checked against the indexed code graph when one exists. Unresolved symbols with no graph are reported under unverified, never as stale.",
    });
    let text = render_stale_text(&data);
    Ok(Outcome::new("context.stale", text, data))
}

fn render_stale_text(data: &Value) -> String {
    let summary = &data["summary"];
    let entities = summary["entities_checked"].as_u64().unwrap_or(0);
    let links = summary["file_links_checked"].as_u64().unwrap_or(0)
        + summary["symbol_links_checked"].as_u64().unwrap_or(0);
    let stale_count = data["count"].as_u64().unwrap_or(0);
    let stale_entities = summary["stale_entities"].as_u64().unwrap_or(0);
    let unverified = data["unverified_count"].as_u64().unwrap_or(0);
    let mut text = format!(
        "context stale\n  checked {entities} entities, {links} evidence links; {stale_count} stale in {stale_entities} entities, {unverified} unverified\n"
    );
    let stale = data["stale"].as_array().cloned().unwrap_or_default();
    if stale.is_empty() {
        text.push_str("  none: every linked file exists and every linked symbol resolves\n");
    } else {
        for row in &stale {
            let name = row["name"].as_str().unwrap_or("?");
            let id = row["entity_id"].as_i64().unwrap_or(0);
            let reason = row["reason"].as_str().unwrap_or("?");
            let kind = row["link"]["kind"].as_str().unwrap_or("?");
            let value = row["link"]["value"].as_str().unwrap_or("?");
            let citation = row["citation"].as_str().unwrap_or("");
            text.push_str(&format!(
                "  {name} (#{id})  {reason}  {kind}={value}  ({citation})\n"
            ));
        }
    }
    if unverified > 0 {
        text.push_str(&format!(
            "  {unverified} link(s) could not be verified (no code graph or path outside workspace)\n"
        ));
    }
    text.trim_end().to_string()
}

/// Re-exported so callers in the CLI/TUI tests can assert the acknowledged
/// kind vocabulary without copying the list.
pub const ALLOWED_KINDS: &[&str] = &CONTEXT_KINDS;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn context(dir: &Path) -> AppContext {
        AppContext {
            root: dir.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: dir.join("home"),
            vault_path: dir.join("home").join("vault.db"),
            namespace: "default".into(),
            graph_path: dir.join(".memnoth").join("graph.db"),
            sessions_dir: dir.join("home").join("sessions"),
            config_path: dir.join("home").join("config.toml"),
            exe_path: PathBuf::from("memnoth"),
            config: crate::context::Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
        }
    }

    fn temp_workspace(tag: &str) -> (PathBuf, AppContext) {
        let root = std::env::temp_dir().join(format!(
            "memnoth-context-unified-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".memnoth")).unwrap();
        let ctx = context(&root);
        crate::vault::init(&ctx).unwrap();
        (root, ctx)
    }

    #[test]
    fn remember_search_explain_and_pack_round_trip() {
        let (root, ctx) = temp_workspace("roundtrip");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/retry.rs"), "pub fn retry() {}\n").unwrap();

        let remembered = remember(
            &ctx,
            "decision",
            &["retries capped at 3".to_string()],
            Some("RetryPolicy"),
            Some("payments"),
            Some(0.8),
            false,
        )
        .expect("remember");
        assert_eq!(remembered.command, "context.remember");
        let entity_id = remembered.data["entity_id"].as_i64().unwrap();
        let observation_id = remembered.data["observation_id"].as_i64().unwrap();
        assert_eq!(remembered.data["kind"], "decision");
        assert_eq!(remembered.data["scope"], "payments");
        assert!(
            remembered.data["citation"]
                .as_str()
                .unwrap()
                .starts_with("vault://observation/")
        );
        assert!(remembered.text.contains("vault://observation/"));

        let found = search(
            &ctx,
            &["RetryPolicy".to_string()],
            "vault",
            None,
            None,
            10,
            false,
        )
        .expect("search");
        assert_eq!(found.command, "context.search");
        let results = found.data["results"].as_array().unwrap();
        assert!(!results.is_empty(), "{:#}", found.data);
        let top = &results[0];
        assert_eq!(top["source"], "vault");
        assert_eq!(top["name"], "RetryPolicy");
        assert_eq!(top["entity_id"], entity_id);
        assert!(
            top["citations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value.as_str() == Some(&format!("vault://entity/{entity_id}")))
        );
        assert!(top["provenance"].is_object());
        assert!(found.text.contains("vault://entity/"));

        let explained = explain(&ctx, "RetryPolicy", None, None, None, false).expect("explain");
        assert_eq!(explained.command, "context.explain");
        assert_eq!(explained.data["kind"], "belief");
        assert_eq!(explained.data["found"], true);
        assert_eq!(explained.data["entity"]["entity_id"], entity_id);
        assert_eq!(explained.data["fact_count"], 1);
        assert_eq!(
            explained.data["facts"][0]["observation_id"],
            json!(observation_id)
        );
        assert!(
            explained.data["facts"][0]["citation"]
                .as_str()
                .unwrap()
                .contains(&observation_id.to_string())
        );
        assert!(!explained.data["provenance"].as_array().unwrap().is_empty());

        let packed = pack(
            &ctx,
            &["retries".to_string()],
            400,
            "vault",
            None,
            None,
            20,
            false,
        )
        .expect("pack");
        assert_eq!(packed.command, "context.pack");
        assert!(!packed.data["items"].as_array().unwrap().is_empty());
        assert!(packed.data["used_tokens"].as_u64().unwrap() <= 400);
        assert!(!packed.data["citations"].as_array().unwrap().is_empty());
        assert_eq!(packed.data["budget_tokens"], 400);
        assert!(packed.text.contains("vault://entity/"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remember_validates_kind_content_and_confidence() {
        let (root, ctx) = temp_workspace("validation");
        let bad_kind = remember(
            &ctx,
            "rumor",
            &["something".to_string()],
            None,
            None,
            None,
            false,
        )
        .expect_err("invalid kind must fail");
        assert_eq!(bad_kind.code, ExitCode::Usage as u8);
        assert!(bad_kind.message.contains("belief"), "{}", bad_kind.message);

        let bad_confidence = remember(
            &ctx,
            "fact",
            &["something".to_string()],
            None,
            None,
            Some(1.5),
            false,
        )
        .expect_err("confidence out of range must fail");
        assert_eq!(bad_confidence.code, ExitCode::Usage as u8);

        let empty = remember(&ctx, "fact", &["   ".to_string()], None, None, None, false)
            .expect_err("empty content must fail");
        assert_eq!(empty.code, ExitCode::Usage as u8);

        // `belief` is accepted and stored as a fact so the vocabulary is stable.
        let stored = remember(
            &ctx,
            "belief",
            &["the cache is warm".to_string()],
            None,
            None,
            None,
            false,
        )
        .expect("belief is accepted");
        assert_eq!(stored.data["kind"], "fact");
        assert_eq!(stored.data["scope"], "workspace");
        assert_eq!(stored.data["name"], "the cache is warm");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn search_honors_scope_type_and_as_of_filters() {
        let (root, ctx) = temp_workspace("filters");
        remember(
            &ctx,
            "decision",
            &["payment retries cap at three".to_string()],
            Some("PaymentRetries"),
            Some("payments"),
            None,
            false,
        )
        .unwrap();

        let vault_hit = search(
            &ctx,
            &["PaymentRetries".to_string()],
            "vault",
            Some("decision"),
            None,
            10,
            false,
        )
        .unwrap();
        assert_eq!(vault_hit.data["count"], 1);

        let wrong_type = search(
            &ctx,
            &["PaymentRetries".to_string()],
            "vault",
            Some("gotcha"),
            None,
            10,
            false,
        )
        .unwrap();
        assert_eq!(wrong_type.data["count"], 0, "{:#}", wrong_type.data);

        let code_only = search(
            &ctx,
            &["PaymentRetries".to_string()],
            "code",
            None,
            None,
            10,
            false,
        )
        .unwrap();
        assert!(
            code_only.data["results"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["source"] == "code")
        );

        let past = search(
            &ctx,
            &["PaymentRetries".to_string()],
            "vault",
            None,
            Some("1970-01-01"),
            10,
            false,
        )
        .unwrap();
        assert_eq!(past.data["count"], 0, "{:#}", past.data);

        let bad_scope = search(
            &ctx,
            &["PaymentRetries".to_string()],
            "nonsense",
            None,
            None,
            10,
            false,
        )
        .expect_err("invalid scope must fail");
        assert_eq!(bad_scope.code, ExitCode::Usage as u8);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pack_respects_budget_and_emits_citations() {
        let (root, ctx) = temp_workspace("pack-budget");
        for fact in [
            "retry backoff starts at 100ms",
            "retry backoff doubles up to 5s",
            "retry attempts are capped at three",
        ] {
            remember(
                &ctx,
                "fact",
                &[fact.to_string()],
                Some("RetryBackoff"),
                None,
                None,
                false,
            )
            .unwrap();
        }
        let tiny = pack(
            &ctx,
            &["retry backoff".to_string()],
            1,
            "vault",
            None,
            None,
            20,
            false,
        )
        .unwrap();
        assert_eq!(tiny.data["budget_tokens"], 32);
        let used = tiny.data["used_tokens"].as_u64().unwrap();
        assert!(used <= 32, "used {used} exceeded budget");
        assert!(
            !tiny.data["items"].as_array().unwrap().is_empty(),
            "{:#}",
            tiny.data
        );
        assert!(!tiny.data["citations"].as_array().unwrap().is_empty());

        let roomy = pack(
            &ctx,
            &["retry backoff".to_string()],
            2000,
            "vault",
            None,
            None,
            20,
            false,
        )
        .unwrap();
        assert!(roomy.data["item_count"].as_u64().unwrap() >= 1);
        assert!(roomy.data["used_tokens"].as_u64().unwrap() <= 2000);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn explain_finds_symbols_in_the_indexed_graph() {
        let (root, ctx) = temp_workspace("symbol");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/retry.rs"), "pub fn retry() {}\n").unwrap();
        let mut progress = |_line: &str| {};
        crate::kg::index(&ctx, false, true, &mut progress).unwrap();

        let explained =
            explain(&ctx, "retry", Some("retry"), None, None, false).expect("explain symbol");
        assert_eq!(explained.data["kind"], "symbol");
        assert_eq!(explained.data["found"], true);
        assert_eq!(explained.data["symbol"], "retry");
        assert!(
            explained.data["citations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value
                    .as_str()
                    .is_some_and(|text| text.starts_with("code://src/retry.rs#L")))
        );
        assert!(explained.text.contains("code://src/retry.rs#L"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_lists_missing_files_and_unresolved_symbols() {
        let (root, ctx) = temp_workspace("stale");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/retry.rs"), "pub fn retry() {}\n").unwrap();
        let mut progress = |_line: &str| {};
        crate::kg::index(&ctx, false, true, &mut progress).unwrap();

        remember(
            &ctx,
            "fact",
            &["retry lives in src/retry.rs and calls `retry`".to_string()],
            Some("RetryPolicy"),
            None,
            None,
            false,
        )
        .unwrap();
        remember(
            &ctx,
            "fact",
            &["cleanup removes src/gone.rs and `GhostSymbol`".to_string()],
            Some("Cleanup"),
            None,
            None,
            false,
        )
        .unwrap();

        let report = stale(&ctx, None, None, 100, false).expect("stale");
        assert_eq!(report.command, "context.stale");
        assert_eq!(report.data["graph_available"], true);
        let rows = report.data["stale"].as_array().unwrap();
        assert!(
            rows.iter().any(|row| {
                row["name"] == "Cleanup"
                    && row["reason"] == "file_missing"
                    && row["link"]["value"] == "src/gone.rs"
            }),
            "{:#}",
            report.data
        );
        assert!(
            rows.iter().any(|row| {
                row["name"] == "Cleanup"
                    && row["reason"] == "symbol_unresolved"
                    && row["link"]["value"] == "GhostSymbol"
            }),
            "{:#}",
            report.data
        );
        assert!(
            !rows
                .iter()
                .any(|row| row["name"] == "RetryPolicy" && row["reason"] == "file_missing"),
            "existing file must not be stale: {:#}",
            report.data
        );
        let filtered = stale(&ctx, Some("Cleanup"), None, 100, false).expect("filtered stale");
        assert_eq!(filtered.data["summary"]["entities_checked"], 1);
        assert!(report.text.contains("src/gone.rs"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
