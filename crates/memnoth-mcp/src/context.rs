//! Unified context model: one cited vocabulary over vault beliefs and the code
//! graph.
//!
//! The canonical tools live here: `context_search`, `context_remember`,
//! `context_correct`, `context_supersede`, `context_forget`, `context_explain`,
//! `context_pack` and `context_stale`. They compose the existing vault engine
//! (`MemoryEngine` observations, provenance, temporal supersession) and the
//! existing graph query path (`kg_tools::call`) rather than introducing a
//! second store. The legacy `mem_*`, `vault_*` and `kg_*` tools keep working
//! beside these.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, bail};
use memnoth_engine::vault_history::{lineage_ids, provenance_of};
use memnoth_engine::{Entity, EntityKind, MemoryEngine};
use rusqlite::OptionalExtension;
use serde_json::{Value, json};

use crate::{
    arg_str, arg_usize, json_quoted, note_access, parse_epoch_ms_value, provenance_fill,
    served_workspace_root,
};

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

fn parse_source_scope(args: &Value) -> Result<SourceScope> {
    match args
        .get("scope")
        .and_then(Value::as_str)
        .unwrap_or("all")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "" | "all" | "both" => Ok(SourceScope::All),
        "vault" | "memory" | "beliefs" => Ok(SourceScope::Vault),
        "code" | "graph" | "kg" => Ok(SourceScope::Code),
        other => bail!("scope must be one of all, vault, code (got {other:?})"),
    }
}

fn string_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn parse_instant(args: &Value, key: &str, default: i64) -> Result<i64> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => parse_epoch_ms_value(value, key),
    }
}

fn confidence_arg(args: &Value, default: f64) -> Result<f64> {
    match args.get("confidence") {
        None | Some(Value::Null) => Ok(default),
        Some(value) => {
            let confidence = value
                .as_f64()
                .ok_or_else(|| anyhow::anyhow!("confidence must be a number between 0 and 1"))?;
            if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
                bail!("confidence must be between 0 and 1 (got {confidence})");
            }
            Ok(confidence)
        }
    }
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

/// Vault retrieval with the same forgiving fallback behavior the legacy
/// `mem_search` has: exact multi-token hybrid search first, then per-token
/// fusion when the AND-shaped FTS query matches nothing. Without this a
/// natural-language ask like "RetryPolicy retries" missed an entity whose fact
/// said "retries" while the entity name said "RetryPolicy".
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
            // Fuse per-token relevance additively, bounded so one repeated
            // token cannot dominate the ranking.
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
/// observation id, temporal window and the existing `provenance_of` view plus
/// the extra fields the context layer records (`scope`, `commit`, `reason`).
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

/// Whether a workspace has either graph layout `kg_*` tools read.
fn code_graph_available(root: &Path) -> bool {
    crate::cli_graph::CliGraph::open(root).is_some()
        || root.join(".memnoth").join("kg.db").is_file()
}

/// Read one symbol's definition status from the existing graph tools, using
/// the same CLI-graph/legacy-store fallback as `kg_def`. `Some(true)` resolved,
/// `Some(false)` unresolved in an available graph, `None` when no graph/tool
/// could answer.
fn resolve_symbol(root: &Path, symbol: &str) -> Option<bool> {
    let workspace = crate::kg_tools::display_path(root);
    match crate::kg_tools::call("kg_def", &json!({"workspace": workspace, "symbol": symbol})) {
        Ok(value) if value["supported"] == json!(false) => None,
        Ok(value) => Some(value["resolved"] == json!(true)),
        Err(_) => None,
    }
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

/// One unified search candidate set: vault hits and code hits, each already in
/// its own ranking order, with status metadata for the code arm.
fn collect_candidates(
    engine: &MemoryEngine,
    vault: Option<&Path>,
    query: &str,
    plan: &SearchPlan<'_>,
) -> Result<(Vec<Value>, Value)> {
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
        let found = search_vault_hits(engine, query, over, as_of)?;
        for (entity, score) in found {
            if vault_hits.len() >= limit {
                break;
            }
            note_access(engine, entity.id, as_of);
            let entity_scope = entity_metadata_scope(&entity);
            let mut facts = entity_facts(engine, entity.id, as_of)?;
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
        let root = served_workspace_root(vault);
        if let Some(root) = root {
            let workspace = crate::kg_tools::display_path(&root);
            match crate::kg_tools::call(
                "kg_search",
                &json!({"workspace": workspace, "query": query, "limit": limit}),
            ) {
                Ok(found) if found["supported"] == json!(false) => {
                    code_status["available"] = json!(false);
                    code_status["reason"] = found["reason"].clone();
                }
                Ok(found) => {
                    code_status["available"] = json!(true);
                    let hits = found["hits"].as_array().cloned().unwrap_or_default();
                    let total = hits.len().max(1);
                    for (index, hit) in hits.into_iter().enumerate() {
                        if code_hits.len() >= limit {
                            break;
                        }
                        let name = hit["name"].as_str().unwrap_or_default().to_string();
                        let kind = hit["kind"].as_str().unwrap_or("symbol").to_string();
                        let path = hit["path"].as_str().unwrap_or_default().to_string();
                        let line = hit["line"].as_i64().unwrap_or(0);
                        let container = hit["container"].as_str().unwrap_or_default();
                        if let Some(want) = type_filter {
                            let lower = want.to_ascii_lowercase();
                            let kind_matches = kind.eq_ignore_ascii_case(want)
                                || matches!(lower.as_str(), "symbol" | "symbols" | "code");
                            if !kind_matches {
                                continue;
                            }
                        }
                        let snippet = read_source_minus(&root, &path, line);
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
                                "workspace": crate::kg_tools::display_path(&root),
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
        } else {
            code_status["available"] = json!(false);
            code_status["reason"] = json!("no trusted workspace root is available");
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

fn read_source_minus(root: &Path, path: &str, line: i64) -> String {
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

/// `context_search` — unified cited search over vault + code graph.
pub(crate) fn search(engine: &MemoryEngine, vault: Option<&Path>, args: &Value) -> Result<Value> {
    let query = arg_str(args, "query")?;
    if query.trim().is_empty() {
        bail!("query must not be empty");
    }
    let scope = parse_source_scope(args)?;
    let type_filter = string_arg(args, "type").or_else(|| string_arg(args, "kind"));
    let belief_scope = string_arg(args, "belief_scope");
    let as_of = parse_instant(args, "as_of", memnoth_engine::now_ms())?;
    let limit = arg_usize(args, "limit", 10).clamp(1, 50);
    let text_chars = arg_usize(args, "text_chars", 1200);
    let (mut results, code_status) = collect_candidates(
        engine,
        vault,
        &query,
        &SearchPlan {
            scope,
            type_filter: type_filter.as_deref(),
            belief_scope: belief_scope.as_deref(),
            as_of,
            limit,
            text_chars,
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
        Some(title) => format!("context_explain {{\"name\": {}}}", json_quoted(&title)),
        None if type_filter.is_some() || belief_scope.is_some() => {
            format!(
                "context_search {{\"query\": {}}} without filters",
                json_quoted(&query)
            )
        }
        None => format!(
            "context_search {{\"query\": {}}} with different terms",
            json_quoted(&query)
        ),
    };
    Ok(json!({
        "tool": "context_search",
        "query": query,
        "scope": scope.label(),
        "as_of_ms": as_of,
        "results": results,
        "count": results.len(),
        "truncated": total_before > limit,
        "sources": {"vault": vault_count, "code": code_count, "code_graph": code_status},
        "next_step": next_step,
    }))
}

fn default_entity_kind(kind: &str) -> &'static str {
    match kind.to_ascii_lowercase().as_str() {
        "decision" => "decision",
        "lesson" | "gotcha" => "concept",
        "correction" => "concept",
        _ => "concept",
    }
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

/// Build the observation provenance used by context writes. Reuses the
/// existing `provenance_fill` rules (explicit args -> handshake client ->
/// environment identity -> workspace commit) and adds the context fields.
fn context_provenance(
    args: &Value,
    root: Option<&Path>,
    scope: &str,
    reason: Option<&str>,
) -> (String, Value) {
    let (author, source, commit) = provenance_fill(args, root);
    let agent = crate::handshake_client_name().unwrap_or_else(|| "mcp".to_string());
    let mut map = serde_json::Map::new();
    map.insert("agent".to_string(), json!(agent));
    map.insert("source".to_string(), json!(source));
    map.insert("scope".to_string(), json!(scope));
    if let Some(author) = author.as_deref() {
        map.insert("user".to_string(), json!(author));
    }
    if let Some(commit) = commit.as_deref() {
        map.insert("commit".to_string(), json!(commit));
    }
    if let Some(reason) = reason.map(str::trim).filter(|value| !value.is_empty()) {
        map.insert("reason".to_string(), json!(reason));
    }
    let raw = Value::Object(map);
    let mut used = json!({"source": source, "scope": scope});
    if let Some(author) = author.as_deref() {
        used["author"] = json!(author);
    }
    if let Some(commit) = commit.as_deref() {
        used["commit"] = json!(commit);
    }
    (raw.to_string(), used)
}

/// `context_remember` — write a belief/fact/decision/lesson/gotcha/correction
/// with scope, provenance and confidence.
pub(crate) fn remember(engine: &MemoryEngine, vault: Option<&Path>, args: &Value) -> Result<Value> {
    let content = string_arg(args, "content")
        .or_else(|| string_arg(args, "text"))
        .ok_or_else(|| anyhow::anyhow!("missing string argument: content"))?;
    if content.is_empty() {
        bail!("content must not be empty");
    }
    let kind = string_arg(args, "kind")
        .or_else(|| string_arg(args, "type"))
        .unwrap_or_else(|| "fact".to_string())
        .to_ascii_lowercase();
    // "belief" is accepted as a type label but stored as a fact observation so
    // the existing kind vocabulary stays stable.
    let stored_kind = if kind == "belief" {
        "fact"
    } else {
        kind.as_str()
    }
    .to_string();
    let name = string_arg(args, "name")
        .or_else(|| string_arg(args, "entity_name"))
        .or_else(|| string_arg(args, "entity"))
        .unwrap_or_else(|| derive_entity_name(&content));
    let scope = string_arg(args, "scope").unwrap_or_else(|| "workspace".to_string());
    let confidence = confidence_arg(args, 0.9)?;
    let now = memnoth_engine::now_ms();
    let root = served_workspace_root(vault);
    let (author, source, commit) = provenance_fill(args, root.as_deref());
    let (provenance, used) = context_provenance(args, root.as_deref(), &scope, None);
    let entity_id = match engine.find_entities_by_name(&name, now)?.first() {
        Some(existing) => existing.id,
        None => {
            let label = string_arg(args, "entity_kind")
                .unwrap_or_else(|| default_entity_kind(&stored_kind).to_string());
            let entity_kind = EntityKind::from_label(&label);
            let metadata = json!({"scope": scope, "created_by": "context_remember"}).to_string();
            let summary: String = content
                .lines()
                .next()
                .unwrap_or(&content)
                .chars()
                .take(120)
                .collect();
            engine.add_entity_full(
                entity_kind,
                &name,
                Some(&summary),
                confidence,
                now,
                None,
                &metadata,
            )?
        }
    };
    let observation_id = engine.ingest_observation_attributed(
        entity_id,
        &content,
        &stored_kind,
        confidence,
        now,
        &provenance,
        Some(now),
    )?;
    let citation = format!("vault://observation/{observation_id}");
    let mut out = json!({
        "tool": "context_remember",
        "entity_id": entity_id,
        "observation_id": observation_id,
        "name": name,
        "kind": stored_kind,
        "scope": scope,
        "confidence": confidence,
        "provenance_used": used,
        "provenance": {
            "author": author,
            "source": source,
            "commit": commit,
            "scope": scope,
        },
        "id": format!("vault:observation:{observation_id}"),
        "entity_id_ref": format!("vault:entity:{entity_id}"),
        "citation": citation,
        "at_ms": now,
        "idempotent": "a duplicate on the same day returns the existing observation id and keeps its original provenance",
    });
    if author.is_none() && source.is_empty() {
        out["unattributed"] = json!(true);
    }
    Ok(out)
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

/// `context_correct` — fix a wrong belief/fact while keeping history readable.
pub(crate) fn correct(engine: &MemoryEngine, vault: Option<&Path>, args: &Value) -> Result<Value> {
    let name = string_arg(args, "name")
        .or_else(|| string_arg(args, "entity"))
        .ok_or_else(|| anyhow::anyhow!("missing string argument: name"))?;
    let reason = arg_str(args, "reason")?;
    if reason.trim().is_empty() {
        bail!("reason must not be empty");
    }
    let content = string_arg(args, "content");
    let observation_id = args.get("observation_id").and_then(Value::as_i64);
    let new_name = string_arg(args, "new_name");
    let summary = string_arg(args, "summary");
    let confidence = match args.get("confidence") {
        None | Some(Value::Null) => None,
        Some(_) => Some(confidence_arg(args, 0.9)?),
    };
    let revision_requested = new_name.is_some() || summary.is_some() || confidence.is_some();
    if content.is_none() && !revision_requested {
        bail!("context_correct requires at least one of content, new_name, summary, confidence");
    }
    if observation_id.is_some() && revision_requested {
        bail!(
            "context_correct takes either observation_id/content correction or entity-level new_name/summary/confidence, not both"
        );
    }
    if observation_id.is_some() && content.is_none() {
        bail!("context_correct with observation_id requires content");
    }
    let now = memnoth_engine::now_ms();
    let root = served_workspace_root(vault);
    let scope = string_arg(args, "scope").unwrap_or_else(|| "workspace".to_string());
    let (mut provenance, used) = context_provenance(args, root.as_deref(), &scope, Some(&reason));
    let target = engine
        .find_entities_by_name(&name, now)?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("no current entity named `{name}` to correct"))?;

    let mut revised: Option<Value> = None;
    let mut working_id = target.id;
    let mut working_name = target.name.clone();
    if revision_requested {
        let (successor_id, copied, rewired) = engine.mem_supersede(
            &target.name,
            new_name.as_deref(),
            summary.as_deref(),
            confidence,
            &reason,
            now,
        )?;
        working_id = successor_id;
        if let Some(entity) = entity_by_id(engine, successor_id)? {
            working_name = entity.name;
        }
        revised = Some(json!({
            "revised_from": {"entity_id": target.id, "name": target.name},
            "revised_to": {"entity_id": successor_id, "name": working_name},
            "facts_copied": copied,
            "relations_rewired": rewired,
        }));
    }

    let mut closed_observation_id: Option<i64> = None;
    let mut new_observation_id: Option<i64> = None;
    // An explicit observation_id always replaces that fact. A bare
    // name+content correction on an entity with exactly one current fact
    // replaces that fact too, so "correct the belief" does not leave the old
    // claim searchable beside the correction; a multi-fact entity appends a
    // correction instead of guessing which fact was wrong.
    let replace_observation = match observation_id {
        Some(id) => Some(id),
        None if content.is_some() && !revision_requested => {
            let current_ids: Vec<i64> = {
                let mut stmt = engine.connection().prepare(
                    "SELECT id FROM observations
                      WHERE entity_id = ?1 AND valid_from <= ?2
                        AND (valid_to IS NULL OR valid_to > ?2)
                        AND (invalid_at IS NULL OR invalid_at > ?2)
                      ORDER BY id",
                )?;
                let rows = stmt.query_map(rusqlite::params![target.id, now], |row| row.get(0))?;
                rows.filter_map(std::result::Result::ok).collect()
            };
            if current_ids.len() == 1 {
                Some(current_ids[0])
            } else {
                None
            }
        }
        None => None,
    };
    if let Some(obs_id) = replace_observation {
        let row: Option<(i64, String, f64)> = engine
            .connection()
            .query_row(
                "SELECT entity_id, kind, confidence FROM observations
                  WHERE id = ?1 AND valid_to IS NULL AND (invalid_at IS NULL OR invalid_at > ?2)",
                rusqlite::params![obs_id, now],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (owner, old_kind, old_confidence) = match row {
            Some((owner, kind, confidence)) if owner == target.id => (owner, kind, confidence),
            Some(_) => bail!("observation {obs_id} does not belong to entity `{name}`"),
            None => bail!("observation {obs_id} is not a current fact of `{name}`"),
        };
        let _ = owner;
        engine.connection().execute(
            "UPDATE observations SET valid_to = ?1 WHERE id = ?2",
            rusqlite::params![now, obs_id],
        )?;
        closed_observation_id = Some(obs_id);
        let kind = string_arg(args, "kind").unwrap_or(old_kind);
        let text = content.as_deref().unwrap_or_default();
        if let Ok(mut parsed) = serde_json::from_str::<Value>(&provenance) {
            parsed["supersedes_observation"] = json!(obs_id);
            provenance = parsed.to_string();
        }
        new_observation_id = Some(engine.ingest_observation_attributed(
            target.id,
            text,
            &kind,
            confidence.unwrap_or(old_confidence),
            now,
            &provenance,
            Some(now),
        )?);
    } else if let Some(text) = content.as_deref() {
        let kind = string_arg(args, "kind").unwrap_or_else(|| "correction".to_string());
        new_observation_id = Some(engine.ingest_observation_attributed(
            working_id,
            text,
            &kind,
            confidence.unwrap_or(0.9),
            now,
            &provenance,
            Some(now),
        )?);
    }

    let citations: Vec<String> = new_observation_id
        .map(|id| vec![format!("vault://observation/{id}")])
        .unwrap_or_else(|| vec![format!("vault://entity/{working_id}")]);
    Ok(json!({
        "tool": "context_correct",
        "corrected": {
            "entity_id": working_id,
            "name": working_name,
            "previous_entity_id": target.id,
            "previous_name": target.name,
            "status": entity_status(engine, working_id),
        },
        "observation_id": new_observation_id,
        "closed_observation_id": closed_observation_id,
        "revised": revised,
        "reason": reason,
        "at_ms": now,
        "scope": scope,
        "provenance_used": used,
        "citation": citations[0],
        "citations": citations,
        "journaled": true,
        "note": "The previous state is closed, not deleted: earlier instants remain readable and the closed observation's history is preserved.",
    }))
}

/// `context_supersede` — revise an entity's identity/framing through time.
pub(crate) fn supersede(
    engine: &MemoryEngine,
    vault: Option<&Path>,
    args: &Value,
) -> Result<Value> {
    let name = arg_str(args, "name")?;
    let reason = arg_str(args, "reason")?;
    if reason.trim().is_empty() {
        bail!("reason must not be empty");
    }
    let new_name = string_arg(args, "new_name");
    let summary = string_arg(args, "summary");
    let confidence = match args.get("confidence") {
        None | Some(Value::Null) => None,
        Some(_) => Some(confidence_arg(args, 0.9)?),
    };
    let content = string_arg(args, "content");
    let scope = string_arg(args, "scope").unwrap_or_else(|| "workspace".to_string());
    let now = memnoth_engine::now_ms();
    let root = served_workspace_root(vault);
    let (provenance, used) = context_provenance(args, root.as_deref(), &scope, Some(&reason));
    let target = engine
        .find_entities_by_name(&name, now)?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("no current entity named `{name}` to supersede"))?;
    let (successor_id, copied, rewired) = engine.mem_supersede(
        &target.name,
        new_name.as_deref(),
        summary.as_deref(),
        confidence,
        &reason,
        now,
    )?;
    let successor = entity_by_id(engine, successor_id)?;
    let successor_name = successor
        .as_ref()
        .map(|entity| entity.name.clone())
        .unwrap_or_else(|| new_name.clone().unwrap_or_else(|| target.name.clone()));
    let mut observation_id = None;
    if let Some(text) = content.as_deref() {
        observation_id = Some(engine.ingest_observation_attributed(
            successor_id,
            text,
            "fact",
            confidence.unwrap_or(0.9),
            now,
            &provenance,
            Some(now),
        )?);
    }
    let citation = format!("vault://entity/{successor_id}");
    let mut citations = vec![citation.clone()];
    if let Some(id) = observation_id {
        citations.push(format!("vault://observation/{id}"));
    }
    Ok(json!({
        "tool": "context_supersede",
        "superseded": {
            "from": {"entity_id": target.id, "name": target.name},
            "to": {"entity_id": successor_id, "name": successor_name},
        },
        "facts_copied": copied,
        "relations_rewired": rewired,
        "observation_id": observation_id,
        "reason": reason,
        "at_ms": now,
        "scope": scope,
        "provenance_used": used,
        "citation": citation,
        "citations": citations,
        "journaled": true,
        "note": "The previous revision is closed, not deleted: as-of before at_ms still returns it, and history lists both revisions with this reason.",
    }))
}

/// `context_forget` — retract a belief with a journaled reason, never silent.
pub(crate) fn forget(engine: &MemoryEngine, _vault: Option<&Path>, args: &Value) -> Result<Value> {
    let name = arg_str(args, "name")?;
    let reason = arg_str(args, "reason")?;
    if reason.trim().is_empty() {
        bail!("reason must not be empty; forgetting without a reason is silent damage");
    }
    let dry_run = args
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let now = memnoth_engine::now_ms();
    let target = engine
        .find_entities_by_name(&name, now)?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("no current entity named `{name}` to forget"))?;
    if dry_run {
        let facts = entity_facts(engine, target.id, now)?;
        return Ok(json!({
            "tool": "context_forget",
            "dry_run": true,
            "would_forget": {
                "entity_id": target.id,
                "name": target.name,
                "kind": target.kind.as_str(),
                "facts": facts,
            },
            "reason": reason,
            "at_ms": now,
            "citation": format!("vault://entity/{}", target.id),
            "note": "dry run: nothing was changed",
        }));
    }
    engine.revoke_entity(target.id, &reason, now)?;
    Ok(json!({
        "tool": "context_forget",
        "dry_run": false,
        "forgotten": {
            "entity_id": target.id,
            "name": target.name,
            "kind": target.kind.as_str(),
        },
        "reason": reason,
        "at_ms": now,
        "citation": format!("vault://entity/{}", target.id),
        "journaled": true,
        "readable_before_ms": now,
        "note": "Retracted, not deleted: the entity and its facts stay readable as of any instant before at_ms and history reports this reason; current search stops returning it.",
    }))
}

fn belief_explain(engine: &MemoryEngine, entity: Entity, as_of: i64) -> Result<Value> {
    note_access(engine, entity.id, as_of);
    let entity_scope = entity_metadata_scope(&entity);
    let mut facts = entity_facts(engine, entity.id, as_of)?;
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
        .touching_relations(&[entity.id], as_of)?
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
    engine: &MemoryEngine,
    vault: Option<&Path>,
    symbol: &str,
    as_of: i64,
) -> Result<Value> {
    let root = served_workspace_root(vault);
    let workspace = root
        .as_ref()
        .map(|path| crate::kg_tools::display_path(path))
        .unwrap_or_default();
    let found = if root.is_some() {
        crate::kg_tools::call(
            "kg_explore",
            &json!({"workspace": workspace, "query": symbol}),
        )
        .unwrap_or_else(|error| {
            json!({
                "supported": false,
                "reason": error.to_string(),
                "resolved": false,
                "definitions": [],
                "references": [],
                "callers": [],
            })
        })
    } else {
        json!({
            "supported": false,
            "reason": "no trusted workspace root is available",
            "resolved": false,
            "definitions": [],
            "references": [],
            "callers": [],
        })
    };
    let supported = found["supported"].as_bool().unwrap_or(true);
    let resolved = found["resolved"].as_bool().unwrap_or(false);
    let mut citations: Vec<String> = Vec::new();
    if let Some(definitions) = found["definitions"].as_array() {
        for definition in definitions {
            if let (Some(path), Some(line)) = (
                definition["path"]
                    .as_str()
                    .or_else(|| definition["file"].as_str()),
                definition["line"].as_i64(),
            ) {
                citations.push(format!("code://{path}#L{line}"));
            }
        }
    }
    for key in ["references", "callers"] {
        if let Some(rows) = found[key].as_array() {
            for row in rows {
                if let (Some(path), Some(line)) = (
                    row["path"].as_str().or_else(|| row["file"].as_str()),
                    row["line"].as_i64(),
                ) {
                    citations.push(format!("code://{path}#L{line}"));
                }
            }
        }
    }
    let mut seen = HashSet::new();
    citations.retain(|citation| seen.insert(citation.clone()));
    // Related vault beliefs: search the same name and keep vault hits only.
    let related = if root.is_some() {
        collect_candidates(
            engine,
            vault,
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
        .unwrap_or_default()
    } else {
        Vec::new()
    };
    let why = if !supported {
        format!(
            "code graph unavailable: {}",
            found["reason"].as_str().unwrap_or("not indexed")
        )
    } else if resolved {
        let defs = found["definitions"].as_array().map(Vec::len).unwrap_or(0);
        let refs = found["references"].as_array().map(Vec::len).unwrap_or(0);
        format!(
            "resolved to {defs} definition(s) with {refs} reference mention(s) in the indexed graph."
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
        "precision": found["precision"].clone(),
        "definitions": found["definitions"].clone(),
        "references": found["references"].clone(),
        "callers": found["callers"].clone(),
        "sources": [{"kind": "code_graph", "workspace": workspace}],
        "citations": citations,
        "related_beliefs": related,
        "why": why,
        "reason": found["reason"].clone(),
        "as_of_ms": as_of,
    }))
}

/// `context_explain` — provenance/source/why for a belief/fact or symbol.
pub(crate) fn explain(engine: &MemoryEngine, vault: Option<&Path>, args: &Value) -> Result<Value> {
    let as_of = parse_instant(args, "as_of", memnoth_engine::now_ms())?;
    if let Some(symbol) = string_arg(args, "symbol") {
        return symbol_explain(engine, vault, &symbol, as_of);
    }
    if let Some(id) = args.get("id").and_then(Value::as_i64) {
        let entity = entity_by_id(engine, id)?
            .ok_or_else(|| anyhow::anyhow!("no vault entity with id {id}"))?;
        return belief_explain(engine, entity, as_of);
    }
    let name = string_arg(args, "name")
        .or_else(|| string_arg(args, "entity"))
        .ok_or_else(|| anyhow::anyhow!("context_explain requires one of name, symbol, or id"))?;
    if let Some(entity) = find_entity_for_explain(engine, &name, as_of)? {
        return belief_explain(engine, entity, as_of);
    }
    let graph = served_workspace_root(vault).is_some_and(|root| code_graph_available(&root));
    if graph {
        symbol_explain(engine, vault, &name, as_of)
    } else {
        bail!(
            "no belief named `{name}` and no code graph is available to explain a symbol; index the workspace first"
        )
    }
}

/// `context_pack` — token-budgeted, cited context bundle across vault + code.
pub(crate) fn pack(engine: &MemoryEngine, vault: Option<&Path>, args: &Value) -> Result<Value> {
    let task = string_arg(args, "task")
        .or_else(|| string_arg(args, "query"))
        .ok_or_else(|| anyhow::anyhow!("missing string argument: task"))?;
    let budget_tokens = arg_usize(args, "budget_tokens", 1200).clamp(32, 20_000);
    let limit = arg_usize(args, "limit", 20).clamp(1, 50);
    let scope = parse_source_scope(args)?;
    let as_of = parse_instant(args, "as_of", memnoth_engine::now_ms())?;
    let type_filter = string_arg(args, "type");
    let belief_scope = string_arg(args, "belief_scope");
    let (candidates, code_status) = collect_candidates(
        engine,
        vault,
        &task,
        &SearchPlan {
            scope,
            type_filter: type_filter.as_deref(),
            belief_scope: belief_scope.as_deref(),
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
        // Budgeted items keep the citation/provenance envelope and drop the
        // nested fact array that would double the count without adding text.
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
    Ok(json!({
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
    }))
}

/// `context_handoff` — portable, token-budgeted handoff packet for a task.
///
/// Wraps `context_pack` plus `context_stale` and the shared packet assembler
/// (`memnoth_context::handoff`) so the CLI `mn handoff <task>` and this tool
/// produce the same Markdown and token accounting. Goal/plan/session state is
/// read from `$MEMNOTH_HOME` when present; absence degrades to explicit null
/// sections rather than an error.
pub(crate) fn handoff(engine: &MemoryEngine, vault: Option<&Path>, args: &Value) -> Result<Value> {
    let task = string_arg(args, "task")
        .or_else(|| string_arg(args, "query"))
        .ok_or_else(|| anyhow::anyhow!("missing string argument: task"))?;
    let budget = arg_usize(args, "budget_tokens", 0);
    let budget = if budget == 0 {
        arg_usize(args, "budget", 1200)
    } else {
        budget
    };
    let mut pack_args = args.clone();
    if let Some(object) = pack_args.as_object_mut() {
        object.insert("task".to_string(), json!(task));
        object.insert("budget_tokens".to_string(), json!(budget));
    }
    let pack = pack(engine, vault, &pack_args)?;
    let stale_value = stale(engine, vault, &json!({"limit": 100}))?;
    let stale: Vec<Value> = stale_value
        .get("stale")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let session_arg = string_arg(args, "session");
    let home = crate::activity::home();
    let session = home.as_deref().and_then(|home| {
        memnoth_context::handoff::load_session_summary(home, session_arg.as_deref())
    });
    let session_name = session
        .as_ref()
        .and_then(|value| value["name"].as_str())
        .map(str::to_owned);
    let (goal, plan) = match home.as_deref() {
        Some(home) => memnoth_context::handoff::load_goal_plan(
            home,
            session_arg.as_deref().or(session_name.as_deref()),
        ),
        None => (None, None),
    };

    let redacted_task = memnoth_engine::redact(&task);
    let redacted_pack = memnoth_engine::audit::redact_value(&pack);
    let (data, _markdown) =
        memnoth_context::handoff::assemble(memnoth_context::handoff::HandoffInput {
            task: &redacted_task,
            budget_tokens: budget,
            pack: &redacted_pack,
            goal: goal.as_ref(),
            plan: plan.as_ref(),
            session: session.as_ref(),
            stale: &stale,
        });
    Ok(memnoth_engine::audit::redact_value(&data))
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
    let root_text = crate::kg_tools::display_path(root).replace('\\', "/");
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

/// `context_stale` — list current beliefs whose linked files no longer exist or
/// whose linked symbols no longer resolve. Read-only.
pub(crate) fn stale(engine: &MemoryEngine, vault: Option<&Path>, args: &Value) -> Result<Value> {
    let now = memnoth_engine::now_ms();
    let limit = arg_usize(args, "limit", 100).clamp(1, 500);
    let name_filter = string_arg(args, "name").map(|value| value.to_ascii_lowercase());
    let scope_filter = string_arg(args, "scope");
    let root = served_workspace_root(vault);
    let graph_available = root.as_ref().is_some_and(|root| code_graph_available(root));

    let mut entities_checked = 0usize;
    let mut observations_checked = 0usize;
    let mut file_links_checked = 0usize;
    let mut symbol_links_checked = 0usize;
    let mut unverified_links = 0usize;
    let mut stale_rows: Vec<Value> = Vec::new();
    let mut unverified_rows: Vec<Value> = Vec::new();
    let mut seen_stale: HashSet<(i64, String, String)> = HashSet::new();
    let mut symbol_cache: HashMap<String, Option<bool>> = HashMap::new();

    for entity in engine.entities_current()? {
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
        // (kind, value, observation_id, evidence, scope)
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
        let facts = entity_facts(engine, entity.id, now)?;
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
                    let Some(root) = root.as_ref() else {
                        unverified_links += 1;
                        if unverified_rows.len() < limit {
                            unverified_rows.push(json!({
                                "entity_id": entity.id,
                                "name": entity.name,
                                "observation_id": obs_id,
                                "link": {"kind": "file", "value": value},
                                "reason": "no_workspace",
                                "citation": citation,
                            }));
                        }
                        continue;
                    };
                    let Some(relative) = relative_to_root(&value, root) else {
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
                            let resolved =
                                root.as_ref().and_then(|root| resolve_symbol(root, &value));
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
    Ok(json!({
        "tool": "context_stale",
        "checked_at_ms": now,
        "workspace": root
            .as_ref()
            .map(|root| crate::kg_tools::display_path(root))
            .unwrap_or_default(),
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
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_workspace(tag: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "memnoth-context-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".memnoth")).unwrap();
        let db = root.join(".memnoth").join("vault.db");
        (root, db)
    }

    fn dispatch(db: &Path, profile: crate::Profile, name: &str, args: Value) -> Result<Value> {
        let engine = memnoth_engine::open_vault(db)?;
        let coord = memnoth_coord::Coord::open(db)?;
        let meta = json!({crate::META_CLIENT_CAPABILITIES: {"elicitation": {}}});
        let mut params = json!({"name": name, "arguments": args, "_meta": meta.clone()});
        for _ in 0..4 {
            let value = crate::tools_call(&engine, &coord, profile, &params, None, Some(db), None)?;
            if value["resultType"].as_str() == Some(crate::mrtr::INPUT_REQUIRED) {
                let state = value["requestState"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("input_required without requestState"))?;
                let original = params["arguments"].clone();
                params = json!({
                    "name": name,
                    "arguments": original,
                    "_meta": meta,
                    "requestState": state,
                    "inputResponses": {
                        crate::mrtr::CONFIRM_KEY: {"action": "accept", "content": {"confirm": true}}
                    },
                });
                continue;
            }
            return Ok(value);
        }
        bail!("approval loop did not settle")
    }

    #[test]
    fn remember_search_explain_and_correct_round_trip() {
        let (root, db) = temp_workspace("roundtrip");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/retry.rs"), "pub fn retry() {}\n").unwrap();

        let remembered = dispatch(
            &db,
            crate::Profile::Memory,
            "context_remember",
            json!({
                "name": "RetryPolicy",
                "content": "Retries are capped at 3 in src/retry.rs and use `retry`.",
                "kind": "decision",
                "scope": "project",
                "confidence": 0.85,
                "author": "test-user",
                "source": "src/retry.rs",
            }),
        )
        .unwrap();
        let payload = remembered;
        assert_eq!(payload["kind"], json!("decision"));
        assert_eq!(payload["scope"], json!("project"));
        assert_eq!(payload["provenance_used"]["author"], json!("test-user"));
        let obs_id = payload["observation_id"].as_i64().unwrap();
        assert!(
            payload["citation"]
                .as_str()
                .unwrap()
                .contains(&obs_id.to_string())
        );

        let searched = dispatch(
            &db,
            crate::Profile::Memory,
            "context_search",
            json!({"query": "RetryPolicy retries", "scope": "all", "type": "decision"}),
        )
        .unwrap();
        let results = searched["results"].as_array().unwrap();
        assert_eq!(results.len(), 1, "{searched}");
        assert_eq!(results[0]["source"], json!("vault"));
        assert_eq!(results[0]["type"], json!("belief"));
        assert_eq!(results[0]["provenance"]["author"], json!("test-user"));
        assert_eq!(results[0]["provenance"]["scope"], json!("project"));
        assert!(
            results[0]["citation"]
                .as_str()
                .unwrap()
                .starts_with("vault://entity/")
        );

        let explained = dispatch(
            &db,
            crate::Profile::Memory,
            "context_explain",
            json!({"name": "RetryPolicy"}),
        )
        .unwrap();
        assert_eq!(explained["kind"], json!("belief"));
        assert_eq!(explained["entity"]["status"], json!("current"));
        assert!(explained["facts"].as_array().unwrap().iter().any(|fact| {
            fact["observation_id"].as_i64() == Some(obs_id) && fact["author"] == json!("test-user")
        }));
        assert!(!explained["sources"].as_array().unwrap().is_empty());
        assert!(explained["why"].as_str().unwrap().contains("fact"));

        // Correct the specific observation: old one closes, new replacement opens.
        let corrected = dispatch(
            &db,
            crate::Profile::Memory,
            "context_correct",
            json!({
                "name": "RetryPolicy",
                "observation_id": obs_id,
                "content": "Retries are capped at 5 in src/retry.rs.",
                "reason": "cap changed after load test",
                "author": "test-user",
            }),
        )
        .unwrap();
        assert_eq!(corrected["closed_observation_id"], json!(obs_id));
        let new_obs = corrected["observation_id"].as_i64().unwrap();
        assert_ne!(new_obs, obs_id);

        let searched = dispatch(
            &db,
            crate::Profile::Memory,
            "context_search",
            json!({"query": "RetryPolicy retries cap", "scope": "vault"}),
        )
        .unwrap();
        let facts = searched["results"][0]["facts"].as_array().unwrap();
        assert!(
            facts
                .iter()
                .all(|fact| fact["observation_id"].as_i64() != Some(obs_id))
        );
        assert!(
            facts
                .iter()
                .any(|fact| fact["content"].as_str().unwrap().contains("capped at 5"))
        );

        // A bare name+content correction replaces the single current fact.
        let implicit = dispatch(
            &db,
            crate::Profile::Memory,
            "context_correct",
            json!({
                "name": "RetryPolicy",
                "content": "Retries are capped at 7 in src/retry.rs.",
                "reason": "cap raised again",
            }),
        )
        .unwrap();
        assert_eq!(implicit["closed_observation_id"], json!(new_obs));
        let searched = dispatch(
            &db,
            crate::Profile::Memory,
            "context_search",
            json!({"query": "RetryPolicy retries cap", "scope": "vault"}),
        )
        .unwrap();
        let facts = searched["results"][0]["facts"].as_array().unwrap();
        assert!(
            facts
                .iter()
                .all(|fact| !fact["content"].as_str().unwrap().contains("capped at 5"))
        );
        assert!(
            facts
                .iter()
                .any(|fact| fact["content"].as_str().unwrap().contains("capped at 7"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn search_honors_type_scope_and_as_of_filters() {
        let (root, db) = temp_workspace("filters");
        dispatch(
            &db,
            crate::Profile::Memory,
            "context_remember",
            json!({
                "name": "CacheMode",
                "content": "The cache uses per-process LRU.",
                "kind": "fact",
                "scope": "team",
                "author": "alice",
            }),
        )
        .unwrap();
        let early_ms = memnoth_engine::now_ms();
        let searched = dispatch(
            &db,
            crate::Profile::Memory,
            "context_search",
            json!({"query": "CacheMode", "scope": "vault", "as_of": 1}),
        )
        .unwrap();
        assert!(
            searched["results"].as_array().unwrap().is_empty(),
            "{searched}"
        );

        let searched = dispatch(
            &db,
            crate::Profile::Memory,
            "context_search",
            json!({"query": "CacheMode", "scope": "vault", "as_of": early_ms, "type": "decision"}),
        )
        .unwrap();
        assert!(
            searched["results"].as_array().unwrap().is_empty(),
            "type filter must exclude fact: {searched}"
        );

        let searched = dispatch(
            &db,
            crate::Profile::Memory,
            "context_search",
            json!({"query": "CacheMode", "scope": "vault", "belief_scope": "team", "type": "fact"}),
        )
        .unwrap();
        assert_eq!(
            searched["results"].as_array().unwrap().len(),
            1,
            "{searched}"
        );
        assert_eq!(searched["results"][0]["facts"][0]["scope"], json!("team"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remember_is_denied_by_policy_and_refused_when_read_only() {
        let (root, db) = temp_workspace("policy");
        std::fs::write(
            root.join(".memnoth/policy.json"),
            r#"{"deny":["context_remember"]}"#,
        )
        .unwrap();
        let denied = dispatch(
            &db,
            crate::Profile::Memory,
            "context_remember",
            json!({"content": "blocked fact", "name": "Blocked"}),
        );
        assert!(denied.is_err(), "policy must refuse context writes");
        let message = denied.unwrap_err().to_string();
        assert!(
            message.contains("policy.json") || message.contains("denied"),
            "{message}"
        );
        assert!(crate::read_only_refusal("context_remember", true).is_some());
        assert!(crate::read_only_refusal("context_search", true).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn lifecycle_supersede_and_forget_keep_history_and_require_approval() {
        let (root, db) = temp_workspace("lifecycle");
        dispatch(
            &db,
            crate::Profile::Memory,
            "context_remember",
            json!({"name": "OldName", "content": "Original claim", "author": "alice"}),
        )
        .unwrap();

        let dry = dispatch(
            &db,
            crate::Profile::Memory,
            "context_forget",
            json!({"name": "OldName", "reason": "not yet", "dry_run": true}),
        )
        .unwrap();
        assert_eq!(dry["dry_run"], json!(true));
        assert_eq!(dry["would_forget"]["name"], json!("OldName"));

        // Without elicitation the confirmed write is refused, not run unasked.
        let engine = memnoth_engine::open_vault(&db).unwrap();
        let coord = memnoth_coord::Coord::open(&db).unwrap();
        let refused = crate::tools_call(
            &engine,
            &coord,
            crate::Profile::Memory,
            &json!({"name": "context_forget", "arguments": {"name": "OldName", "reason": "wrong"}}),
            None,
            Some(&db),
            None,
        );
        assert!(refused.is_err(), "confirmed write must require approval");
        let message = refused.unwrap_err().to_string();
        assert!(
            message.contains("elicitation") || message.contains("confirmed"),
            "{message}"
        );

        let superseded = dispatch(
            &db,
            crate::Profile::Memory,
            "context_supersede",
            json!({
                "name": "OldName",
                "new_name": "NewName",
                "summary": "Renamed after redesign",
                "reason": "renamed",
                "content": "The redesign moved this belief to NewName.",
            }),
        )
        .unwrap();
        assert_eq!(superseded["superseded"]["from"]["name"], json!("OldName"));
        assert_eq!(superseded["superseded"]["to"]["name"], json!("NewName"));
        assert_eq!(superseded["journaled"], json!(true));

        // The old name explains its closed revision with full history.
        let explained = dispatch(
            &db,
            crate::Profile::Memory,
            "context_explain",
            json!({"name": "OldName"}),
        )
        .unwrap();
        assert_eq!(explained["status"], json!("superseded"), "{explained}");
        assert!(
            explained["history"]["count"].as_u64().unwrap() >= 2,
            "{explained}"
        );

        let forgotten = dispatch(
            &db,
            crate::Profile::Memory,
            "context_forget",
            json!({"name": "NewName", "reason": "no longer true"}),
        )
        .unwrap();
        assert_eq!(forgotten["forgotten"]["name"], json!("NewName"));
        assert_eq!(forgotten["journaled"], json!(true));

        let searched = dispatch(
            &db,
            crate::Profile::Memory,
            "context_search",
            json!({"query": "NewName", "scope": "vault"}),
        )
        .unwrap();
        assert!(
            searched["results"].as_array().unwrap().is_empty(),
            "forgotten belief must leave current search: {searched}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pack_respects_budget_and_emits_citations() {
        let (root, db) = temp_workspace("pack");
        for (name, text) in [
            (
                "Alpha",
                "Alpha service retries three times and writes to audit log.",
            ),
            (
                "Beta",
                "Beta service retries five times and never writes an audit log.",
            ),
        ] {
            dispatch(
                &db,
                crate::Profile::Memory,
                "context_remember",
                json!({"name": name, "content": text, "scope": "project"}),
            )
            .unwrap();
        }
        let packed = dispatch(
            &db,
            crate::Profile::Memory,
            "context_pack",
            json!({"task": "retry policy audit log", "budget_tokens": 120}),
        )
        .unwrap();
        assert!(
            packed["used_tokens"].as_u64().unwrap() <= 120,
            "budget exceeded: {packed}"
        );
        assert!(!packed["items"].as_array().unwrap().is_empty(), "{packed}");
        assert!(
            !packed["citations"].as_array().unwrap().is_empty(),
            "{packed}"
        );
        for item in packed["items"].as_array().unwrap() {
            assert!(item["citation"].is_string(), "{item}");
            assert!(item["provenance"].is_object(), "{item}");
        }
        let tiny = dispatch(
            &db,
            crate::Profile::Memory,
            "context_pack",
            json!({"task": "retry policy audit log", "budget_tokens": 32}),
        )
        .unwrap();
        assert!(tiny["used_tokens"].as_u64().unwrap() <= 32, "{tiny}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_lists_missing_files_and_unresolved_symbols() {
        let (root, db) = temp_workspace("stale");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/present.rs"), "pub fn Present() {}\n").unwrap();
        crate::cli_graph::write_test_graph(&root);

        dispatch(
            &db,
            crate::Profile::Memory,
            "context_remember",
            json!({
                "name": "LostFileBelief",
                "content": "The removed module lives in src/gone.rs.",
                "scope": "project",
            }),
        )
        .unwrap();
        dispatch(
            &db,
            crate::Profile::Memory,
            "context_remember",
            json!({
                "name": "PresentFileBelief",
                "content": "The live module lives in src/present.rs.",
                "scope": "project",
            }),
        )
        .unwrap();
        dispatch(
            &db,
            crate::Profile::Memory,
            "context_remember",
            json!({
                "name": "GoneSymbolBelief",
                "content": "Calls `MissingSymbol` to do the work.",
            }),
        )
        .unwrap();
        let stale = dispatch(&db, crate::Profile::Memory, "context_stale", json!({})).unwrap();
        assert_eq!(stale["graph_available"], json!(true), "{stale}");
        let rows = stale["stale"].as_array().unwrap();
        assert!(
            rows.iter().any(|row| row["reason"] == json!("file_missing")
                && row["link"]["value"] == json!("src/gone.rs")),
            "missing file not reported: {stale}"
        );
        assert!(
            rows.iter()
                .any(|row| row["reason"] == json!("symbol_unresolved")
                    && row["link"]["value"] == json!("MissingSymbol")),
            "unresolved symbol not reported: {stale}"
        );
        assert!(
            !rows
                .iter()
                .any(|row| row["link"]["value"] == json!("src/present.rs")),
            "existing file falsely reported stale: {stale}"
        );
        // Alias resolves to the same canonical stale audit.
        let alias = dispatch(&db, crate::Profile::Memory, "vault_stale", json!({})).unwrap();
        assert_eq!(alias["tool"], json!("context_stale"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn code_profile_context_search_and_explain_include_code_graph() {
        let (root, db) = temp_workspace("code");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub fn probe_symbol() {}\n").unwrap();
        crate::cli_graph::write_test_graph(&root);
        let conn = rusqlite::Connection::open(root.join(".memnoth/graph.db")).unwrap();
        conn.execute(
            "INSERT INTO files (path, language, bytes, mtime_ms, symbols) VALUES ('src/lib.rs','rust',25,1700000000000,1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO symbols (path, name, kind, line, end_line, container, exported)
             VALUES ('src/lib.rs','probe_symbol','fn',1,1,'',1)",
            [],
        )
        .unwrap();
        drop(conn);
        dispatch(
            &db,
            crate::Profile::Memory,
            "context_remember",
            json!({"name": "ProbeNote", "content": "probe_symbol implements the retry probe."}),
        )
        .unwrap();
        let explained = dispatch(
            &db,
            crate::Profile::Code,
            "context_explain",
            json!({"symbol": "probe_symbol"}),
        )
        .unwrap();
        assert_eq!(explained["kind"], json!("symbol"));
        assert_eq!(explained["resolved"], json!(true), "{explained}");
        assert!(!explained["citations"].as_array().unwrap().is_empty());

        let searched = dispatch(
            &db,
            crate::Profile::Code,
            "context_search",
            json!({"query": "probe_symbol", "scope": "all"}),
        )
        .unwrap();
        let rows = searched["results"].as_array().unwrap();
        assert!(
            rows.iter().any(|row| row["source"] == json!("code")),
            "{searched}"
        );
        assert!(
            rows.iter().any(|row| row["source"] == json!("vault")),
            "{searched}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_tool_names_still_dispatch_alongside_context_tools() {
        let (root, db) = temp_workspace("legacy");
        let added = dispatch(
            &db,
            crate::Profile::Memory,
            "mem_add_fact",
            json!({"entity_name": "LegacyFact", "content": "Old tools still work"}),
        )
        .unwrap();
        assert!(added["observation_id"].is_i64(), "{added}");
        let searched = dispatch(
            &db,
            crate::Profile::Memory,
            "mem_search",
            json!({"query": "LegacyFact"}),
        )
        .unwrap();
        assert!(
            searched["results"]
                .as_array()
                .unwrap()
                .iter()
                .any(|hit| hit["name"] == json!("LegacyFact")),
            "{searched}"
        );
        let history = dispatch(
            &db,
            crate::Profile::Memory,
            "vault_history",
            json!({"name": "LegacyFact"}),
        )
        .unwrap();
        assert!(history["versions"].is_array(), "{history}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn context_tools_are_listed_for_their_profiles_and_aliases_resolve() {
        let memory = crate::Profile::Memory.tool_names();
        for name in [
            "context_search",
            "context_remember",
            "context_correct",
            "context_supersede",
            "context_forget",
            "context_explain",
            "context_handoff",
            "context_pack",
            "context_stale",
        ] {
            assert!(
                memory.iter().any(|tool| tool == name),
                "{name} missing from memory: {memory:?}"
            );
        }
        let code = crate::Profile::Code.tool_names();
        assert!(code.iter().any(|tool| tool == "context_search"));
        assert!(code.iter().any(|tool| tool == "context_pack"));
        assert!(code.iter().any(|tool| tool == "context_stale"));
        assert!(code.iter().any(|tool| tool == "context_handoff"));
        assert!(!code.iter().any(|tool| tool == "context_remember"));
    }

    #[test]
    fn context_handoff_returns_budgeted_cited_and_redacted_packet() {
        let (root, db) = temp_workspace("handoff");
        dispatch(
            &db,
            crate::Profile::Memory,
            "context_remember",
            json!({
                "name": "RetryPolicy",
                "content": "Retries are capped at 3; token API_KEY=sk-live-secretvalue1234 is not for handoff.",
                "kind": "decision",
                "scope": "project",
            }),
        )
        .unwrap();
        let out = dispatch(
            &db,
            crate::Profile::Memory,
            "context_handoff",
            json!({"task": "Retries capped", "budget_tokens": 220}),
        )
        .unwrap();
        assert_eq!(out["tool"], "context_handoff");
        assert_eq!(out["schema"], "mn-handoff-packet/1");
        assert!(out["used_tokens"].as_u64().unwrap() <= 220, "{out}");
        assert!(!out["markdown"].as_str().unwrap().is_empty(), "{out}");
        let markdown = out["markdown"].as_str().unwrap();
        assert!(markdown.contains("## Open questions / verify next"));
        assert!(markdown.contains("RetryPolicy"), "{markdown}");
        assert!(
            !markdown.contains("secretvalue1234"),
            "secret leaked into handoff: {markdown}"
        );
        assert!(
            !out.to_string().contains("secretvalue1234"),
            "secret leaked into JSON: {out}"
        );
        assert!(
            out["citations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c.as_str().unwrap_or("").starts_with("vault://")),
            "{out}"
        );
        let code = dispatch(
            &db,
            crate::Profile::Code,
            "context_handoff",
            json!({"task": "Retries capped", "budget_tokens": 64}),
        )
        .unwrap();
        assert!(code["used_tokens"].as_u64().unwrap() <= 64, "{code}");
        let missing = dispatch(&db, crate::Profile::Memory, "context_handoff", json!({}));
        assert!(missing.is_err());
        assert!(crate::read_only_refusal("context_handoff", true).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
