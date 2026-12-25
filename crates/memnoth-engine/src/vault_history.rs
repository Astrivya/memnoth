//! Temporal history and contradiction queries over the vault journal.
//!
//! Lifted from the MCP tool layer (`memnoth-mcp/src/tools_agent.rs`,
//! `entity_chain` / `vault_history` / `vault_contradictions`) so the engine
//! owns its own history semantics and every surface — the MCP tools, the CLI
//! `VaultCommand::{History, Contradictions}` delegations (CLI lane K3), and
//! any future TUI verb — calls one implementation instead of re-deriving the
//! SQL. JSON shapes are identical to the MCP originals so the tool layer can
//! delegate without remapping.
//!
//! Chain semantics: discovery matches every row that carries `name` (as `name`
//! or `canonical_name`) — including *superseded* rows, which keep the name they
//! had — then follows the lineage links `supersede_entity` stamps into
//! `metadata` (`supersedes` / `superseded_by`), so a rename no longer splits
//! the history: querying **either** the pre-rename or post-rename name resolves
//! the whole lineage in both directions, journals included. Rows reached only
//! through a lineage link (not by name) carry `"via": "lineage"` so callers can
//! tell how each row was found. The walk is a visited-set closure, so link
//! cycles cannot loop it.

use crate::store::MemoryEngine;
use anyhow::{Context, Result};
use rusqlite::OptionalExtension;
use rusqlite::params;
use serde_json::{Value, json};

/// The id closure for `name`: every row carrying the name (directly, as
/// canonical name, or as a recorded alias), plus every row linked to it through
/// the `supersedes`/`superseded_by` metadata stamps, in both directions.
///
/// This is the one lineage implementation. The MCP tools and the CLI `asof`
/// both resolve a name through it, so a correction written as metadata by one
/// surface is read the same way by the other.
pub fn lineage_ids(engine: &MemoryEngine, name: &str) -> Result<Vec<i64>> {
    let conn = engine.connection();
    let mut ids: Vec<i64> = Vec::new();

    // Seeds: name matches (a closed generation keeps its name, so this finds
    // every generation that ever carried it), canonical forms, and aliases.
    {
        let canonical = crate::consolidation::canonical_name(name);
        let mut stmt = conn
            .prepare(
                "SELECT id FROM entities WHERE name = ?1 OR canonical_name = ?1 \
                   OR canonical_name = ?2 \
                 UNION \
                 SELECT entity_id FROM entity_aliases WHERE alias = ?1",
            )
            .context("prepare lineage seed query")?;
        let rows = stmt.query_map(params![name, canonical], |r| r.get::<_, i64>(0))?;
        for id in rows {
            let id = id?;
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }

    // Closure: follow supersedes (backward) and superseded_by (forward) from
    // every discovered row. Visited-set walk = the ids vector itself.
    let mut cursor = 0;
    while cursor < ids.len() {
        let id = ids[cursor];
        cursor += 1;
        let meta: Option<String> = conn
            .query_row(
                "SELECT metadata FROM entities WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .ok();
        let Some(meta) = meta else { continue };
        let Ok(parsed) = serde_json::from_str::<Value>(&meta) else {
            continue;
        };
        let Some(obj) = parsed.as_object() else {
            continue;
        };
        for key in ["supersedes", "superseded_by"] {
            if let Some(linked) = obj.get(key).and_then(Value::as_i64)
                && !ids.contains(&linked)
            {
                ids.push(linked);
            }
        }
    }
    Ok(ids)
}

/// Live rows + every journaled snapshot across the lineage, merged and ordered
/// by `valid_from`. Rows found by name carry `"via": "name"`; rows reached only
/// through a lineage link carry `"via": "lineage"`.
fn entity_chain(engine: &MemoryEngine, name: &str) -> Result<Vec<Value>> {
    let conn = engine.connection();
    let ids = lineage_ids(engine, name)?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let name_ids: Vec<i64> = {
        let mut stmt = conn
            .prepare("SELECT id FROM entities WHERE name = ?1 OR canonical_name = ?1")
            .context("prepare live entity query")?;
        let rows = stmt.query_map(params![name], |r| r.get::<_, i64>(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };

    let mut chain = Vec::new();
    for id in ids {
        let via = if name_ids.contains(&id) {
            "name"
        } else {
            "lineage"
        };
        let mut stmt = conn
            .prepare(
                "SELECT id, name, canonical_name, summary, valid_from, valid_to \
                 FROM entities WHERE id = ?1",
            )
            .context("prepare live row query")?;
        if let Ok(row) = stmt.query_row(params![id], |r| {
            Ok(json!({
                "entity_id": r.get::<_, i64>(0)?,
                "name": r.get::<_, String>(1)?,
                "canonical_name": r.get::<_, Option<String>>(2)?,
                "summary": r.get::<_, Option<String>>(3)?,
                "valid_from": r.get::<_, i64>(4)?,
                "valid_to": r.get::<_, Option<i64>>(5)?,
                "via": via,
            }))
        }) {
            chain.push(row);
        }

        let mut stmt = conn
            .prepare(
                "SELECT entity_id, snapshot, valid_from, valid_to, change_reason \
                 FROM entity_versions WHERE entity_id = ?1 ORDER BY valid_from",
            )
            .context("prepare version query")?;
        let rows = stmt.query_map(params![id], |r| {
            let snapshot: String = r.get(1)?;
            let parsed: Value = serde_json::from_str(&snapshot).unwrap_or(Value::Null);
            Ok(json!({
                "entity_id": r.get::<_, i64>(0)?,
                "snapshot": parsed,
                "valid_from": r.get::<_, i64>(2)?,
                "valid_to": r.get::<_, Option<i64>>(3)?,
                "change_reason": r.get::<_, Option<String>>(4)?,
                "via": via,
            }))
        })?;
        for row in rows {
            chain.push(row?);
        }
    }
    chain.sort_by_key(|v| v["valid_from"].as_i64().unwrap_or(0));

    // A live row and the journaled snapshot of the same belief are one version,
    // not two. The snapshot is written when the row is created, so the chain
    // listed every version twice and a two-step history read as four — which
    // undermines the one verb whose whole job is to be the record.
    //
    // They are not duplicates of each other's content, though: the row carries
    // the name, the snapshot carries `change_reason`. So this folds rather than
    // drops, and a field the kept copy lacks is taken from the copy being merged
    // away.
    let mut merged: Vec<Value> = Vec::new();
    for row in chain {
        let entity_id = row["entity_id"].as_i64();
        let valid_from = row["valid_from"].as_i64();
        let valid_to = row["valid_to"].as_i64();
        let existing = merged.iter_mut().find(|kept| {
            kept["entity_id"].as_i64() == entity_id
                && kept["valid_from"].as_i64() == valid_from
                && kept["valid_to"].as_i64() == valid_to
        });
        match existing {
            Some(kept) => {
                for field in ["change_reason", "name", "canonical_name", "snapshot"] {
                    let missing = match kept.get(field) {
                        None | Some(Value::Null) => true,
                        Some(_) => false,
                    };
                    if missing && row.get(field).is_some_and(|value| !value.is_null()) {
                        kept[field] = row[field].clone();
                    }
                }
            }
            None => merged.push(row),
        }
    }
    Ok(merged)
}

/// Every belief the vault holds, superseded ones included, newest first.
///
/// `vault_history` answers "what happened to this named thing"; this answers "what has this vault
/// believed, and what did it stop believing". A timeline needs the second question, because the
/// interesting rows are the ones that are no longer current — they carry the reason the vault
/// changed its mind, which `supersede_entity` journals and nothing else exposes in bulk.
///
/// Supersession is read from the `superseded_by` stamp the supersede atom writes into metadata,
/// and the reason from the newest `entity_versions` row that closed the interval. Both are
/// additions to the row, never rewrites of it: the old belief keeps its own text.
pub fn vault_timeline(engine: &MemoryEngine, limit: usize) -> Result<Value> {
    let conn = engine.connection();
    let limit = limit.clamp(1, 500);
    let mut stmt = conn.prepare(
        "SELECT e.id, e.kind, e.name, e.summary, e.confidence, e.valid_from, e.valid_to,
                e.metadata,
                (SELECT v.change_reason FROM entity_versions v
                  WHERE v.entity_id = e.id ORDER BY v.id DESC LIMIT 1)
           FROM entities e
          ORDER BY e.valid_from DESC, e.id DESC
          LIMIT ?1",
    )?;
    let rows = stmt.query_map(rusqlite::params![limit as i64], |row| {
        let metadata: Option<String> = row.get(7)?;
        let parsed: Option<serde_json::Value> = metadata
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok());
        let stamp = |key: &str| {
            parsed
                .as_ref()
                .and_then(|value| value.get(key))
                .and_then(serde_json::Value::as_i64)
        };
        Ok(json!({
            "id": row.get::<_, i64>(0)?,
            "kind": row.get::<_, String>(1)?,
            "name": row.get::<_, String>(2)?,
            "summary": row.get::<_, Option<String>>(3)?,
            "confidence": row.get::<_, f64>(4)?,
            "valid_from": row.get::<_, i64>(5)?,
            "valid_to": row.get::<_, Option<i64>>(6)?,
            "supersedes": stamp("supersedes"),
            "superseded_by": stamp("superseded_by"),
            "reason": row.get::<_, Option<String>>(8)?,
        }))
    })?;
    let mut facts = Vec::new();
    for row in rows {
        facts.push(row?);
    }
    let active = facts
        .iter()
        .filter(|fact| fact["valid_to"].is_null())
        .count();
    Ok(json!({
        "facts": facts,
        "count": facts.len(),
        "active": active,
        "superseded": facts.len() - active,
    }))
}

/// What is known about where one fact came from: who recorded it, when, and
/// what it points at.
///
/// The rule matches the one a receipt follows: every field is either measured or
/// explicitly `null` with its name in `unknown`. A stored `"unknown"` (or an
/// empty string) is a placeholder, not a name, so it is reported as absent
/// rather than repeated as though somebody had answered. No field is ever filled
/// with a plausible substitute — the agent that wrote a fact is never promoted
/// to the person who authorised it.
pub fn provenance_of(provenance: Option<&str>, recorded_at: Option<i64>) -> Value {
    let parsed = provenance
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .filter(Value::is_object);
    let field = |key: &str| {
        parsed
            .as_ref()
            .and_then(|value| value.get(key))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("unknown"))
            .map(str::to_owned)
    };
    let author = field("user");
    let agent = field("agent");
    let source = field("source")
        .or_else(|| field("url"))
        .or_else(|| field("file"));
    let mut unknown: Vec<&str> = Vec::new();
    if author.is_none() {
        unknown.push("author");
    }
    if source.is_none() {
        unknown.push("source");
    }
    if recorded_at.is_none() {
        unknown.push("date");
    }
    // A row with no provenance at all is a stronger statement than three absent
    // fields, and it is the reason they are absent — so it is said, not implied.
    let note = if parsed.is_none() {
        Value::String("the observation was recorded without provenance".to_string())
    } else {
        Value::Null
    };
    json!({
        "author": author,
        "agent": agent,
        "source": source,
        "run_id": field("run_id"),
        "user": field("user"),
        "turn": field("turn"),
        "file": field("file"),
        "line": field("line"),
        "date": recorded_at,
        "unknown": unknown,
        "recorded": parsed.is_some(),
        "note": note,
    })
}

/// The facts one entity holds at `as_of`, each with its provenance chain.
///
/// Same row shape [`version_facts`] produces, for callers that have an entity id
/// but no version window: a receipt records the beliefs in play at the commit it
/// describes, and every one of them is either attributed or says which fields
/// nobody recorded.
pub fn current_facts(engine: &MemoryEngine, entity_id: i64, as_of: i64) -> Result<Vec<Value>> {
    let conn = engine.connection();
    let mut stmt = conn
        .prepare(
            "SELECT content, kind, confidence, valid_from, valid_to, recorded_at, provenance \
               FROM observations \
              WHERE entity_id = ?1 \
                AND valid_from <= ?2 \
                AND (valid_to IS NULL OR valid_to > ?2) \
                AND (invalid_at IS NULL OR invalid_at > ?2) \
              ORDER BY valid_from, id",
        )
        .context("prepare current fact query")?;
    let rows = stmt.query_map(params![entity_id, as_of], |row| {
        let content: String = row.get(0)?;
        let kind: String = row.get(1)?;
        let confidence: f64 = row.get(2)?;
        let valid_from: i64 = row.get(3)?;
        let valid_to: Option<i64> = row.get(4)?;
        let recorded_at: Option<i64> = row.get(5)?;
        let provenance: Option<String> = row.get(6)?;
        let mut fact = provenance_of(provenance.as_deref(), recorded_at);
        fact["fact"] = Value::String(content);
        fact["kind"] = Value::String(kind);
        fact["confidence"] = json!(confidence);
        fact["valid_from"] = json!(valid_from);
        fact["valid_to"] = json!(valid_to);
        Ok(fact)
    })?;
    let mut facts = Vec::new();
    for row in rows {
        facts.push(row?);
    }
    Ok(facts)
}

/// The facts one entity held at `as_of` that were **already recorded** by
/// `known`: the second clock. Valid time asks what was true then; recorded time
/// asks what the vault had learned by then. A fact with no `recorded_at` is
/// excluded rather than guessed — the SQL comparison against NULL is false for
/// the same reason.
pub fn current_facts_known(
    engine: &MemoryEngine,
    entity_id: i64,
    as_of: i64,
    known: i64,
) -> Result<Vec<Value>> {
    let conn = engine.connection();
    let mut stmt = conn
        .prepare(
            "SELECT content, kind, confidence, valid_from, valid_to, recorded_at, provenance \
               FROM observations \
              WHERE entity_id = ?1 \
                AND valid_from <= ?2 \
                AND (valid_to IS NULL OR valid_to > ?2) \
                AND (invalid_at IS NULL OR invalid_at > ?2) \
                AND recorded_at IS NOT NULL AND recorded_at <= ?3 \
              ORDER BY valid_from, id",
        )
        .context("prepare known-fact query")?;
    let rows = stmt.query_map(params![entity_id, as_of, known], |row| {
        let content: String = row.get(0)?;
        let kind: String = row.get(1)?;
        let confidence: f64 = row.get(2)?;
        let valid_from: i64 = row.get(3)?;
        let valid_to: Option<i64> = row.get(4)?;
        let recorded_at: Option<i64> = row.get(5)?;
        let provenance: Option<String> = row.get(6)?;
        let mut fact = provenance_of(provenance.as_deref(), recorded_at);
        fact["fact"] = Value::String(content);
        fact["kind"] = Value::String(kind);
        fact["confidence"] = json!(confidence);
        fact["valid_from"] = json!(valid_from);
        fact["valid_to"] = json!(valid_to);
        Ok(fact)
    })?;
    let mut facts = Vec::new();
    for row in rows {
        facts.push(row?);
    }
    Ok(facts)
}

/// The facts believed during one version's validity window, each carrying its
/// source/date/author chain.
///
/// The window test is overlap, not containment: a fact recorded before a
/// revision was opened is still part of what that revision believed. `to` is
/// the version's close (or [`i64::MAX`] while it is open).
fn version_facts(engine: &MemoryEngine, entity_id: i64, from: i64, to: i64) -> Result<Vec<Value>> {
    let conn = engine.connection();
    let mut stmt = conn
        .prepare(
            "SELECT content, kind, confidence, valid_from, valid_to, recorded_at, provenance \
               FROM observations \
              WHERE entity_id = ?1 \
                AND valid_from < ?3 \
                AND (valid_to IS NULL OR valid_to > ?2) \
                AND (invalid_at IS NULL OR invalid_at > ?4) \
              ORDER BY valid_from, id",
        )
        .context("prepare version fact query")?;
    let rows = stmt.query_map(params![entity_id, from, to, crate::now_ms()], |row| {
        let content: String = row.get(0)?;
        let kind: String = row.get(1)?;
        let confidence: f64 = row.get(2)?;
        let valid_from: i64 = row.get(3)?;
        let valid_to: Option<i64> = row.get(4)?;
        let recorded_at: Option<i64> = row.get(5)?;
        let provenance: Option<String> = row.get(6)?;
        let mut fact = provenance_of(provenance.as_deref(), recorded_at);
        fact["fact"] = Value::String(content);
        fact["kind"] = Value::String(kind);
        fact["confidence"] = json!(confidence);
        fact["valid_from"] = json!(valid_from);
        fact["valid_to"] = json!(valid_to);
        Ok(fact)
    })?;
    let mut facts = Vec::new();
    for row in rows {
        facts.push(row?);
    }
    Ok(facts)
}

/// Full temporal history of an entity: the live row plus every journaled
/// version, each with its validity window, the reason it closed (where
/// superseded/revoked), and the source → date → author chain behind the facts
/// that version believed.
///
/// `chain` rows answer "who says, when, and where", and `unattributed_facts`
/// counts the rows whose author nobody recorded. A missing author is reported as
/// `null` with `"author"` named in `unknown`; it is never replaced with the
/// agent, the OS user, or the string "unknown" as though it were a name.
pub fn vault_history(engine: &MemoryEngine, name: &str) -> Result<Value> {
    let mut chain = entity_chain(engine, name)?;
    let mut unattributed = 0usize;
    for version in &mut chain {
        let Some(entity_id) = version["entity_id"].as_i64() else {
            continue;
        };
        let from = version["valid_from"].as_i64().unwrap_or(0);
        let to = version["valid_to"].as_i64().unwrap_or(i64::MAX);
        let facts = version_facts(engine, entity_id, from, to)?;
        unattributed += facts.iter().filter(|fact| fact["author"].is_null()).count();
        version["chain"] = Value::Array(facts);
    }
    Ok(json!({
        "entity": name,
        "versions": chain,
        "count": chain.len(),
        "unattributed_facts": unattributed,
    }))
}

/// Contradicted beliefs about an entity: every journaled version that closed
/// with a change reason (supersede / revoke), and every revoked outgoing
/// relation. Use before trusting current belief — if the vault changed its
/// mind, the reason is recorded here.
pub fn vault_contradictions(engine: &MemoryEngine, name: &str) -> Result<Value> {
    let chain = entity_chain(engine, name)?;
    // The chain intentionally carries a generation's live row *and* its journal
    // rows, so the same entity_id appears more than once. De-duplicate before
    // querying: otherwise every contradiction is reported once per occurrence
    // (the MCP original double-counts for exactly this reason).
    let mut ids: Vec<i64> = Vec::new();
    for id in chain.iter().filter_map(|v| v["entity_id"].as_i64()) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let conn = engine.connection();
    let mut contradicted = Vec::new();
    for &id in &ids {
        // journaled entity versions record renames/revokes with reasons
        let mut stmt = conn
            .prepare(
                "SELECT snapshot, valid_from, valid_to, change_reason \
                 FROM entity_versions WHERE entity_id = ?1 AND change_reason IS NOT NULL \
                 ORDER BY valid_from",
            )
            .context("prepare contradiction query")?;
        let rows = stmt.query_map(params![id], |r| {
            let snapshot: String = r.get(0)?;
            let parsed: Value = serde_json::from_str(&snapshot).unwrap_or(Value::Null);
            // The previous belief is the *content* of the disagreement, not
            // just the fact that one happened. Flatten name/summary so a
            // caller (and the CLI text) can show both sides without knowing
            // the journal snapshot's shape.
            let previous_name = parsed
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let previous_summary = parsed
                .get("summary")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Ok(json!({
                "previous": parsed,
                "previous_name": previous_name,
                "previous_summary": previous_summary,
                "previous_valid_from": r.get::<_, Option<i64>>(1)?,
                "valid_to": r.get::<_, Option<i64>>(2)?,
                "reason": r.get::<_, Option<String>>(3)?,
            }))
        })?;
        for row in rows {
            contradicted.push(row?);
        }
        // revoked relations
        let mut rstmt = conn
            .prepare(
                "SELECT source_id, target_id, kind, revoked_at \
                 FROM relations WHERE source_id = ?1 AND revoked_at IS NOT NULL \
                 ORDER BY revoked_at",
            )
            .context("prepare revoked relation query")?;
        let rrows = rstmt.query_map(params![id], |r| {
            Ok(json!({
                "source_id": r.get::<_, i64>(0)?,
                "target_id": r.get::<_, i64>(1)?,
                "kind": r.get::<_, String>(2)?,
                "revoked_at": r.get::<_, Option<i64>>(3)?,
            }))
        })?;
        for row in rrows {
            contradicted.push(row?);
        }
    }
    // The other half of "a contradictory pair is visible": the previous belief
    // is useless without the belief that replaced it, and the current side is
    // the one a caller will act on. It carries its author, because "who says"
    // is part of what makes a contradiction reviewable.
    let current_belief = current_belief_for(engine, &ids)?;

    Ok(json!({
        "entity": name,
        "contradictions": contradicted,
        "count": contradicted.len(),
        "current_belief": current_belief,
        "guidance": "both sides are returned: `previous_*` is the belief that closed and `current_belief` is what the vault holds now; treat the current side with caution where contradictions exist",
    }))
}

/// The open belief across a lineage, with the facts behind it and the author
/// each fact records. `None` when every generation is closed.
fn current_belief_for(engine: &MemoryEngine, ids: &[i64]) -> Result<Value> {
    if ids.is_empty() {
        return Ok(Value::Null);
    }
    let conn = engine.connection();
    for id in ids {
        let row = conn
            .query_row(
                "SELECT id, name, summary, valid_from FROM entities \
                 WHERE id = ?1 AND valid_to IS NULL \
                   AND (invalid_at IS NULL OR invalid_at > ?2)",
                params![id, crate::now_ms()],
                |r| {
                    Ok(json!({
                        "entity_id": r.get::<_, i64>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "summary": r.get::<_, Option<String>>(2)?,
                        "valid_from": r.get::<_, i64>(3)?,
                    }))
                },
            )
            .optional()?;
        let Some(mut current) = row else {
            continue;
        };
        let mut stmt = conn
            .prepare(
                "SELECT content, kind, confidence, valid_from, recorded_at, provenance \
                 FROM observations WHERE entity_id = ?1 AND valid_to IS NULL \
                   AND (invalid_at IS NULL OR invalid_at > ?2) \
                 ORDER BY valid_from, id",
            )
            .context("prepare current belief query")?;
        let facts = stmt
            .query_map(params![id, crate::now_ms()], |r| {
                let provenance: String = r.get(5)?;
                Ok(json!({
                    "content": r.get::<_, String>(0)?,
                    "kind": r.get::<_, String>(1)?,
                    "confidence": r.get::<_, f64>(2)?,
                    "valid_from": r.get::<_, i64>(3)?,
                    "recorded_at": r.get::<_, Option<i64>>(4)?,
                    "provenance": serde_json::from_str::<Value>(&provenance)
                        .unwrap_or(Value::Null),
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        current["facts"] = Value::Array(facts);
        return Ok(current);
    }
    Ok(Value::Null)
}

/// Vault-wide contradiction audit: every explicitly revoked relation with the
/// reason its revocation recorded — **not** scoped to one entity.
///
/// This is the query the CLI's `vault contradictions` verb needs (K3): the
/// name-scoped [`vault_contradictions`] answers "what contradicts *this*
/// belief", while this answers "what anywhere in the vault has been explicitly
/// contradicted". Same journal, two zoom levels — one SQL site in the engine
/// instead of the CLI re-deriving it.
///
/// The engine's model doc is the contract: "Revoke marks explicit
/// contradiction; revoked rows are excluded from 'now' but visible as-of."
pub fn vault_contradictions_all(engine: &MemoryEngine) -> Result<Value> {
    let conn = engine.connection();
    let mut stmt = conn
        .prepare(
            "SELECT r.id, r.kind, r.revoked_at, r.valid_from, r.valid_to, \
             s.name, t.name, \
             (SELECT change_reason FROM relation_versions v \
               WHERE v.relation_id = r.id ORDER BY v.id DESC LIMIT 1) \
             FROM relations r \
             JOIN entities s ON s.id = r.source_id \
             JOIN entities t ON t.id = r.target_id \
             WHERE r.revoked_at IS NOT NULL \
             ORDER BY r.revoked_at DESC",
        )
        .context("prepare vault-wide contradiction query")?;
    let rows = stmt.query_map([], |r| {
        Ok(json!({
            "relation_id": r.get::<_, i64>(0)?,
            "kind": r.get::<_, String>(1)?,
            "revoked_at": r.get::<_, Option<i64>>(2)?,
            "valid_from": r.get::<_, Option<i64>>(3)?,
            "valid_to": r.get::<_, Option<i64>>(4)?,
            "source": r.get::<_, String>(5)?,
            "target": r.get::<_, String>(6)?,
            "reason": r.get::<_, Option<String>>(7)?,
        }))
    })?;
    let mut contradicted = Vec::new();
    for row in rows {
        contradicted.push(row?);
    }

    // The other half of a vault-wide audit: a belief the vault *replaced* is a
    // contradiction too. Name-scoped `vault_contradictions` already reports
    // these from the entity journal; the unscoped verb used to show only
    // revoked relations, so `mn vault contradictions` printed "none" in a
    // vault full of reasoned corrections — exactly the case it exists for.
    let mut estmt = conn
        .prepare(
            "SELECT e.id, e.name, e.summary, e.valid_from, e.valid_to, e.metadata, \
                    (SELECT v.change_reason FROM entity_versions v \
                      WHERE v.entity_id = e.id ORDER BY v.id DESC LIMIT 1) \
               FROM entities e \
              WHERE e.valid_to IS NOT NULL \
                AND EXISTS (SELECT 1 FROM entity_versions v \
                             WHERE v.entity_id = e.id AND v.change_reason IS NOT NULL) \
              ORDER BY e.valid_to DESC",
        )
        .context("prepare vault-wide supersession query")?;
    let generations = estmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, Option<i64>>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, Option<String>>(6)?,
        ))
    })?;
    for generation in generations {
        let (id, name, summary, valid_from, valid_to, metadata, reason) = generation?;
        let successor_id: Option<i64> = serde_json::from_str::<Value>(&metadata)
            .ok()
            .and_then(|value| value.get("superseded_by").and_then(Value::as_i64));
        let successor = successor_id.and_then(|sid| {
            conn.query_row(
                "SELECT name FROM entities WHERE id = ?1",
                params![sid],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
        });
        contradicted.push(json!({
            "entity_id": id,
            "previous_name": name,
            "previous_summary": summary,
            "previous_valid_from": valid_from,
            "valid_to": valid_to,
            "reason": reason,
            "current_belief": successor,
        }));
    }

    Ok(json!({
        "contradictions": contradicted,
        "count": contradicted.len(),
        "guidance": "every revoked relation and every reasoned supersession in the vault; treat related beliefs with caution",
    }))
}

/// What the vault currently believes about each of `names`, together with every
/// recorded reason it changed its mind — returned in **one** call.
///
/// The point is that a caller cannot act on a superseded belief without seeing
/// why it was superseded. Reading a belief and reading its contradiction are
/// two round-trips every other memory system makes the agent choose to spend;
/// here the correction travels with the belief it corrects.
///
/// Returns `{ beliefs: [...], contradictions: [...], warnings: [...], count }`
/// where each warning is a ready-to-use line for an agent or a transcript.
pub fn recall_with_contradictions(
    engine: &MemoryEngine,
    names: &[&str],
    now: i64,
) -> Result<Value> {
    let conn = engine.connection();
    let mut beliefs = Vec::new();
    let mut contradictions = Vec::new();
    let mut warnings = Vec::new();

    for name in names {
        // Current belief: the open row anywhere in the lineage — after a
        // rename the successor carries the new name, so the lookup crosses the
        // lineage link instead of matching the name literally.
        // W1: expiry-staged rows are not current (invalid_at guard).
        let ids = lineage_ids(engine, name)?;
        let mut belief: Option<Value> = None;
        for id in ids {
            let mut stmt = conn.prepare(
                "SELECT id, kind, name, confidence, valid_from FROM entities \
                 WHERE id = ?1 AND valid_to IS NULL
                   AND (invalid_at IS NULL OR invalid_at > ?2)",
            )?;
            let row = stmt
                .query_row(params![id, now], |r| {
                    Ok(json!({
                        "entity_id": r.get::<_, i64>(0)?,
                        "kind": r.get::<_, String>(1)?,
                        "name": r.get::<_, String>(2)?,
                        "confidence": r.get::<_, f64>(3)?,
                        "valid_from": r.get::<_, i64>(4)?,
                    }))
                })
                .ok();
            drop(stmt);
            if let Some(row) = row {
                let newer = belief.as_ref().is_none_or(|b| {
                    row["valid_from"].as_i64().unwrap_or(0) > b["valid_from"].as_i64().unwrap_or(0)
                });
                if newer {
                    belief = Some(row);
                }
            }
        }
        if let Some(b) = &belief {
            beliefs.push(b.clone());
        }

        // Everything the vault changed its mind about, for this name.
        let found = vault_contradictions(engine, name)?;
        if let Some(items) = found["contradictions"].as_array() {
            for item in items {
                if let Some(reason) = item["reason"].as_str() {
                    warnings.push(format!("belief about `{name}` was superseded: {reason}"));
                } else if let Some(kind) = item["kind"].as_str() {
                    warnings.push(format!("relation `{kind}` from `{name}` was revoked"));
                }
                contradictions.push(item.clone());
            }
        }
    }

    Ok(json!({
        "beliefs": beliefs,
        "contradictions": contradictions,
        "warnings": warnings,
        "count": beliefs.len(),
    }))
}

/// Render a list of history event ids as deterministic plain text: one
/// `event <id>` line per entry, in input order, joined by `\n` with no trailing
/// newline. An empty list renders as `no history`.
///
/// `<id>` is taken verbatim from each entry; nothing is sorted, deduplicated,
/// or rewritten. Pure: identical input renders identically.
pub fn render_vault_history(events: &[String]) -> String {
    if events.is_empty() {
        return "no history".to_string();
    }
    events
        .iter()
        .map(|event| format!("event {event}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests;
