//! `mn context timeline <entity-or-id>` — bi-temporal belief timeline.
//!
//! Reads the engine's own history (`memnoth_engine::vault_history`) plus the
//! hash-chained `belief_events` ledger. Nothing here re-derives SQL for
//! supersession; changed values come from the journaled `entity_versions`
//! snapshots where the vault recorded them.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use memnoth_engine::{
    BeliefEventColumn, MemoryEngine, belief_events_where, entity_history,
    vault_history::lineage_ids,
};
use rusqlite::OptionalExtension;
use serde_json::{Value, json};

use crate::context::AppContext;
use crate::output::{ErrorOutcome, ExitCode, Outcome, rfc3339};

fn open_vault(ctx: &AppContext) -> Result<MemoryEngine, ErrorOutcome> {
    ctx.open_vault().map_err(|error| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(error.to_string())
            .with_fix("run `memnoth vault init` to create the vault")
    })
}

fn not_found(target: &str) -> ErrorOutcome {
    ErrorOutcome::not_found(format!("no belief named or numbered `{target}`"))
        .with_fix("run `memnoth context search <query>` to find a belief")
}

fn parse_entity_id(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    for prefix in ["vault://entity/", "vault:entity:"] {
        if let Some(rest) = raw.strip_prefix(prefix)
            && let Ok(id) = rest.parse::<i64>()
        {
            return Some(id);
        }
    }
    raw.parse::<i64>().ok()
}

struct EntityRow {
    kind: String,
    name: String,
    summary: Option<String>,
    confidence: f64,
    valid_from: i64,
    valid_to: Option<i64>,
    invalid_at: Option<i64>,
    metadata: String,
}

fn load_entity_rows(
    engine: &MemoryEngine,
    ids: &[i64],
) -> Result<HashMap<i64, EntityRow>, ErrorOutcome> {
    let conn = engine.connection();
    let mut rows = HashMap::new();
    for &id in ids {
        let row = conn
            .query_row(
                "SELECT kind, name, summary, confidence, valid_from, valid_to, invalid_at, metadata
                 FROM entities WHERE id = ?1",
                rusqlite::params![id],
                |r| {
                    Ok(EntityRow {
                        kind: r.get(0)?,
                        name: r.get(1)?,
                        summary: r.get(2)?,
                        confidence: r.get(3)?,
                        valid_from: r.get(4)?,
                        valid_to: r.get(5)?,
                        invalid_at: r.get(6)?,
                        metadata: r.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(|error| {
                ErrorOutcome::new(ExitCode::Unexpected, "failed to read entity rows")
                    .with_cause(error.to_string())
            })?;
        if let Some(row) = row {
            rows.insert(id, row);
        }
    }
    Ok(rows)
}

fn resolve_name(engine: &MemoryEngine, target: &str) -> Result<String, ErrorOutcome> {
    let raw = target.trim();
    if raw.is_empty() {
        return Err(
            ErrorOutcome::usage("context timeline needs an entity name or id")
                .with_fix("run `memnoth context timeline <entity-or-id>`"),
        );
    }
    if let Some(id) = parse_entity_id(raw) {
        let name: Option<String> = engine
            .connection()
            .query_row(
                "SELECT name FROM entities WHERE id = ?1",
                rusqlite::params![id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|error| {
                ErrorOutcome::new(ExitCode::Unexpected, "failed to read entity")
                    .with_cause(error.to_string())
            })?;
        return name.ok_or_else(|| not_found(raw));
    }
    let ids = lineage_ids(engine, raw).map_err(|error| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to resolve belief lineage")
            .with_cause(error.to_string())
    })?;
    if ids.is_empty() {
        return Err(not_found(raw));
    }
    Ok(raw.to_string())
}

fn snapshot_field(version: &Value, key: &str) -> Value {
    let snapshot = &version["snapshot"];
    if snapshot.is_object() && !snapshot[key].is_null() {
        snapshot[key].clone()
    } else if !version[key].is_null() {
        version[key].clone()
    } else {
        Value::Null
    }
}

fn push_change(changes: &mut serde_json::Map<String, Value>, field: &str, from: Value, to: Value) {
    if from != to {
        changes.insert(field.to_string(), json!({"from": from, "to": to}));
    }
}

fn render_timeline_text(data: &Value) -> String {
    let name = data["resolved_name"].as_str().unwrap_or("?");
    let ids = data["entity_ids"]
        .as_array()
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_i64)
                .map(|id| format!("#{id}"))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let current = &data["current"];
    let current_name = current["name"].as_str().unwrap_or(name);
    let current_status = current["status"].as_str().unwrap_or("unknown");
    let mut text = format!(
        "timeline of {name} ({ids})\n  current: {current_name} [{current_status}]\n  entries: {} of {} (source: {})\n",
        data["count"].as_u64().unwrap_or(0),
        data["total_entries"].as_u64().unwrap_or(0),
        data["history_source"].as_str().unwrap_or("vault")
    );
    let entries = data["entries"].as_array().cloned().unwrap_or_default();
    if entries.is_empty() {
        text.push_str("  no recorded revisions or events\n");
    }
    for entry in &entries {
        let at = entry["at_ms"].as_i64().unwrap_or(0);
        let kind = entry["kind"].as_str().unwrap_or("?");
        if kind == "event" {
            let action = entry["action"].as_str().unwrap_or("event");
            let actor = entry["actor"].as_str().unwrap_or("(unknown)");
            let reason = entry["reason"].as_str().unwrap_or("");
            text.push_str(&format!(
                "  {}  event {action} by {actor}{}\n",
                rfc3339(at),
                if reason.is_empty() {
                    String::new()
                } else {
                    format!(" — {reason}")
                }
            ));
            continue;
        }
        let status = entry["status"].as_str().unwrap_or("?");
        let entry_name = entry["name"].as_str().unwrap_or("?");
        let entity_id = entry["entity_id"].as_i64().unwrap_or(0);
        text.push_str(&format!(
            "  {}  revision #{entity_id} {entry_name} [{status}]\n",
            rfc3339(at)
        ));
        if let Some(summary) = entry["summary"].as_str().filter(|value| !value.is_empty()) {
            text.push_str(&format!("    summary: {summary}\n"));
        }
        if let Some(reason) = entry["reason"].as_str().filter(|value| !value.is_empty()) {
            text.push_str(&format!("    reason: {reason}\n"));
        }
        if let Some(actors) = entry["actors"].as_array().filter(|items| !items.is_empty()) {
            let joined = actors
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            text.push_str(&format!("    actor: {joined}\n"));
        }
        if let Some(sources) = entry["sources"]
            .as_array()
            .filter(|items| !items.is_empty())
        {
            let joined = sources
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            text.push_str(&format!("    source: {joined}\n"));
        }
        if let Some(facts) = entry["facts"].as_array() {
            for fact in facts.iter().take(3) {
                let content = fact["fact"].as_str().unwrap_or("");
                text.push_str(&format!("    fact: {content}\n"));
            }
        }
        if let Some(changes) = entry["changes"].as_object()
            && !changes.is_empty()
        {
            for (field, change) in changes {
                text.push_str(&format!(
                    "    changed {field}: {} -> {}\n",
                    change["from"], change["to"]
                ));
            }
        }
    }
    if let Some(notes) = data["notes"].as_array() {
        for note in notes {
            if let Some(note) = note.as_str() {
                text.push_str(&format!("  note: {note}\n"));
            }
        }
    }
    text.trim_end().to_string()
}

/// `mn context timeline <entity-or-id> [--limit N]`
pub fn timeline(
    ctx: &AppContext,
    target: &str,
    limit: usize,
    _json_output: bool,
) -> Result<Outcome, ErrorOutcome> {
    let limit = limit.clamp(1, 500);
    let engine = open_vault(ctx)?;
    let name = resolve_name(&engine, target)?;
    let ids = lineage_ids(&engine, &name).map_err(|error| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to resolve belief lineage")
            .with_cause(error.to_string())
    })?;
    if ids.is_empty() {
        return Err(not_found(target));
    }
    let report = entity_history(&engine, &name).map_err(|error| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to read belief history")
            .with_cause(error.to_string())
    })?;
    let rows = load_entity_rows(&engine, &ids)?;
    let now = memnoth_engine::now_ms();

    let versions = report["versions"].as_array().cloned().unwrap_or_default();
    let mut entries: Vec<Value> = Vec::new();
    let mut previous: Option<Value> = None;
    let mut revision_status: BTreeMap<i64, (String, String, i64)> = BTreeMap::new();
    for version in &versions {
        let entity_id = version["entity_id"].as_i64().unwrap_or(0);
        let row = rows.get(&entity_id);
        let snapshot = &version["snapshot"];
        let kind = {
            let value = snapshot_field(version, "kind");
            value
                .as_str()
                .map(str::to_owned)
                .or_else(|| row.map(|row| row.kind.clone()))
                .unwrap_or_else(|| "concept".to_string())
        };
        let version_name = {
            let value = snapshot_field(version, "name");
            value
                .as_str()
                .map(str::to_owned)
                .or_else(|| row.map(|row| row.name.clone()))
                .unwrap_or_else(|| name.clone())
        };
        let summary = {
            let value = snapshot_field(version, "summary");
            if !value.is_null() {
                value
            } else {
                row.and_then(|row| row.summary.clone())
                    .map(Value::String)
                    .unwrap_or(Value::Null)
            }
        };
        let confidence = snapshot
            .get("confidence")
            .and_then(Value::as_f64)
            .or_else(|| row.map(|row| row.confidence));
        let valid_from = version["valid_from"].as_i64().unwrap_or(0);
        let valid_to = version["valid_to"]
            .as_i64()
            .or_else(|| row.and_then(|row| row.valid_to));
        let reason = version["change_reason"].as_str().map(str::to_owned);
        let invalid_at = row.and_then(|row| row.invalid_at);
        let metadata = row.map(|row| row.metadata.as_str()).unwrap_or("");
        let revoked = reason.as_deref().is_some_and(|reason| {
            let lower = reason.to_ascii_lowercase();
            lower.starts_with("revoked") || lower.starts_with("forgotten")
        });
        let status = if valid_to.is_none() && invalid_at.is_none_or(|at| at > now) {
            "current"
        } else if revoked || (valid_to.is_none() && invalid_at.is_some()) {
            "forgotten"
        } else if valid_to.is_some() || metadata.contains("superseded_by") {
            "superseded"
        } else {
            "closed"
        };

        let mut changes = serde_json::Map::new();
        let record = json!({
            "kind": kind,
            "name": version_name,
            "summary": summary.clone(),
            "confidence": confidence,
        });
        if let Some(prev) = previous.as_ref() {
            push_change(
                &mut changes,
                "kind",
                prev["kind"].clone(),
                record["kind"].clone(),
            );
            push_change(
                &mut changes,
                "name",
                prev["name"].clone(),
                record["name"].clone(),
            );
            push_change(
                &mut changes,
                "summary",
                prev["summary"].clone(),
                record["summary"].clone(),
            );
            push_change(
                &mut changes,
                "confidence",
                prev["confidence"].clone(),
                record["confidence"].clone(),
            );
        }
        previous = Some(record);

        let mut facts = Vec::new();
        let mut actors: BTreeSet<String> = BTreeSet::new();
        let mut sources: BTreeSet<String> = BTreeSet::new();
        if let Some(chain) = version["chain"].as_array() {
            for fact in chain {
                if let Some(author) = fact["author"].as_str().filter(|v| !v.is_empty()) {
                    actors.insert(author.to_string());
                }
                if let Some(source) = fact["source"]
                    .as_str()
                    .or_else(|| fact["file"].as_str())
                    .filter(|v| !v.is_empty())
                {
                    sources.insert(source.to_string());
                }
                if facts.len() < 20 {
                    facts.push(json!({
                        "fact": fact["fact"],
                        "kind": fact["kind"],
                        "confidence": fact["confidence"],
                        "author": fact["author"],
                        "source": fact["source"],
                        "date": fact["date"],
                        "valid_from": fact["valid_from"],
                        "valid_to": fact["valid_to"],
                        "citation": format!("vault://entity/{entity_id}"),
                    }));
                }
            }
        }
        let fact_count = version["chain"].as_array().map(Vec::len).unwrap_or(0);
        revision_status.insert(
            entity_id,
            (status.to_string(), version_name.clone(), valid_from),
        );
        entries.push(json!({
            "kind": "revision",
            "entity_id": entity_id,
            "at_ms": valid_from,
            "at_iso": rfc3339(valid_from),
            "valid_from": valid_from,
            "valid_to": valid_to,
            "status": status,
            "belief_kind": kind,
            "name": version_name,
            "summary": summary,
            "confidence": confidence,
            "reason": reason,
            "via": version["via"],
            "actors": actors.into_iter().collect::<Vec<_>>(),
            "sources": sources.into_iter().collect::<Vec<_>>(),
            "facts": facts,
            "fact_count": fact_count,
            "changes": Value::Object(changes),
            "has_snapshot": snapshot.is_object(),
            "citation": format!("vault://entity/{entity_id}"),
        }));
    }

    let mut notes: Vec<String> = Vec::new();
    let mut event_count = 0usize;
    let mut seen_seq: BTreeSet<u64> = BTreeSet::new();
    for &id in &ids {
        let events = belief_events_where(engine.connection(), BeliefEventColumn::Entity, id, 0)
            .map_err(|error| {
                ErrorOutcome::new(ExitCode::Unexpected, "failed to read belief events")
                    .with_cause(error.to_string())
            })?;
        for event in events {
            if !seen_seq.insert(event.seq) {
                continue;
            }
            event_count += 1;
            entries.push(json!({
                "kind": "event",
                "seq": event.seq,
                "entity_id": event.entity_id,
                "observation_id": event.observation_id,
                "at_ms": event.at,
                "at_iso": rfc3339(event.at),
                "action": event.action,
                "actor": event.author,
                "source": "belief_events",
                "target": event.target,
                "outcome": event.outcome,
                "reason": event.reason,
                "approved_by": event.approved_by,
                "supersedes_id": event.supersedes_id,
                "successor_id": event.successor_id,
                "citation": event
                    .entity_id
                    .map(|id| format!("vault://entity/{id}")),
            }));
        }
    }
    if event_count == 0 {
        notes.push(
            "belief_events ledger has no rows for this lineage; revisions come from entity_versions and observation windows"
                .to_string(),
        );
    }

    entries.sort_by(|a, b| {
        let rank = |entry: &Value| if entry["kind"] == "revision" { 0 } else { 1 };
        a["at_ms"]
            .as_i64()
            .cmp(&b["at_ms"].as_i64())
            .then_with(|| rank(a).cmp(&rank(b)))
            .then_with(|| {
                a["entity_id"]
                    .as_i64()
                    .unwrap_or(0)
                    .cmp(&b["entity_id"].as_i64().unwrap_or(0))
            })
            .then_with(|| {
                a["seq"]
                    .as_u64()
                    .unwrap_or(0)
                    .cmp(&b["seq"].as_u64().unwrap_or(0))
            })
            .then_with(|| {
                a["action"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["action"].as_str().unwrap_or(""))
            })
    });
    let total_entries = entries.len();
    let truncated = total_entries > limit;
    if truncated {
        entries = entries.split_off(total_entries - limit);
        notes.push(format!(
            "showing the most recent {limit} of {total_entries} history entries; older entries exist (raise --limit to see them)"
        ));
    }

    let current = {
        let open = rows
            .iter()
            .filter(|(_, row)| row.valid_to.is_none() && row.invalid_at.is_none_or(|at| at > now))
            .max_by_key(|(id, row)| (row.valid_from, **id));
        if let Some((id, row)) = open {
            json!({
                "entity_id": id,
                "name": row.name,
                "status": "current",
            })
        } else {
            let latest = rows.iter().max_by_key(|(id, row)| (row.valid_from, **id));
            match latest {
                Some((id, row)) => {
                    let (status, latest_name, _) =
                        revision_status.get(id).cloned().unwrap_or_else(|| {
                            ("closed".to_string(), row.name.clone(), row.valid_from)
                        });
                    json!({
                        "entity_id": id,
                        "name": latest_name,
                        "status": status,
                    })
                }
                None => json!({
                    "entity_id": ids.first(),
                    "name": name,
                    "status": "unknown",
                }),
            }
        }
    };

    let data = json!({
        "tool": "context_timeline",
        "target": target,
        "resolved_name": name,
        "entity_ids": ids,
        "checked_at_ms": now,
        "current": current,
        "entries": entries,
        "total_entries": total_entries,
        "count": total_entries.min(limit),
        "limit": limit,
        "truncated": truncated,
        "history_source": "vault entity_versions + observation windows + belief_events ledger",
        "notes": notes,
    });
    let text = render_timeline_text(&data);
    Ok(Outcome::new("context.timeline", text, data))
}
