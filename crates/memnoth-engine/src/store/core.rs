/// Merge one key into an entity's JSON metadata column, normalizing a missing
/// or non-object value to `{}` first. Used for lineage links
/// (`supersedes` / `superseded_by`) so they never clobber other metadata.
fn with_meta_link(metadata: &str, key: &str, value: serde_json::Value) -> String {
    let mut meta: serde_json::Value =
        serde_json::from_str(metadata).unwrap_or(serde_json::Value::Null);
    if !meta.is_object() {
        meta = serde_json::json!({});
    }
    if let Some(obj) = meta.as_object_mut() {
        obj.insert(key.to_string(), value);
    }
    meta.to_string()
}
/// Normalize a write instant to ms.
///
/// Seconds-granularity callers pass Unix seconds (≈1e9–5e9 for 2001–2128);
/// ms callers pass ≈1e12. Only the unambiguous seconds window is promoted
/// (×1000). Everything else — including test-scale ints, date-only midnight
/// ms (T00:00:00Z), and pre-2001 ms — passes through unchanged. Half-open
/// reads (`valid_from <= as_of < valid_to`) then guarantee no double-return
/// at the shared instant.
pub fn normalize_instant(at: i64) -> i64 {
    if (1_000_000_000..5_000_000_000).contains(&at) {
        at * 1000
    } else {
        at
    }
}
/// Half-open interval overlap guard: [a_from, a_to) ∩ [b_from, b_to) ≠ ∅.
/// `None` upper bound = open (∞). Used before any expiry staging.
pub fn intervals_overlap(a_from: i64, a_to: Option<i64>, b_from: i64, b_to: Option<i64>) -> bool {
    let a_end = a_to.unwrap_or(i64::MAX / 2);
    let b_end = b_to.unwrap_or(i64::MAX / 2);
    a_from < b_end && b_from < a_end
}
/// Composite content hash for an entity: kind + canonical name + summary.
/// Stable across re-ingest (zero-LLM idempotent path); case/punctuation
/// folded via canonical form so `Postgres`/`postgres_db` hash together.
pub fn content_hash_entity(kind: &EntityKind, name: &str, summary: Option<&str>) -> String {
    use sha2::{Digest, Sha256};
    let canonical = crate::consolidation::canonical_name(name);
    let mut h = Sha256::new();
    h.update(kind.as_str().as_bytes());
    h.update(b"|");
    h.update(canonical.as_bytes());
    h.update(b"|");
    h.update(summary.unwrap_or("").as_bytes());
    hex::encode(h.finalize())
}
/// Composite content hash for an observation: normalized content + kind.
pub fn content_hash_observation(content: &str, kind: &str) -> String {
    use sha2::{Digest, Sha256};
    let norm = crate::consolidation::canonical_name(content);
    let mut h = Sha256::new();
    h.update(kind.as_bytes());
    h.update(b"|");
    h.update(norm.as_bytes());
    hex::encode(h.finalize())
}
/// Bring a connection to a usable vault: pragmas, then the whole schema in one write
/// transaction.
///
/// Two separate failures made this a function rather than four inline calls:
///
/// * `PRAGMA journal_mode = WAL` answers `SQLITE_BUSY` **without** invoking the busy handler, so
///   two surfaces opening one vault at the same instant produced `database is locked` from a
///   *pragma*. That batch gets a bounded retry of its own.
/// * the schema statements used to run one at a time. `BEGIN IMMEDIATE` takes the write lock up
///   front — the busy handler does cover that — so a second opener queues for the whole migration
///   instead of interleaving with it statement by statement and failing from the middle of it.
fn prepare_schema(conn: &Connection, budget: std::time::Duration) -> Result<()> {
    apply_pragmas(conn, budget)?;
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let built = conn
        .execute_batch(SCHEMA_SQL)
        .map_err(anyhow::Error::from)
        .and_then(|()| apply_w1_migrations(conn));
    // Nothing to roll back by hand: the caller drops the connection on the error path, and
    // closing a connection rolls back its open transaction — so a half-built schema is never left
    // on disk for the next opener to inherit.
    built?;
    conn.execute_batch("COMMIT")?;
    Ok(())
}
fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(inner, _)
            if inner.code == rusqlite::ErrorCode::DatabaseBusy
    )
}
/// `ALTER TABLE ... ADD COLUMN` fails on a vault that already has the column — the normal case
/// for every open after the first — and that one error is expected.
///
/// Everything else is not, and this used to ignore everything: a `SQLITE_BUSY` here was dropped
/// on the floor, so a second opener could carry on against a **partially migrated** vault and
/// only fail later, from a query that needed the missing column.
fn add_column_if_missing(conn: &Connection, ddl: &str) -> Result<()> {
    match conn.execute(ddl, []) {
        Ok(_) => Ok(()),
        Err(rusqlite::Error::SqliteFailure(_, Some(message)))
            if message.contains("duplicate column name") =>
        {
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}
/// Fill `content_hash` on rows that predate it, using the same functions the
/// write path uses so legacy rows participate in dedup again.
fn backfill_content_hashes(conn: &Connection) -> Result<()> {
    let entities: Vec<(i64, String, String, Option<String>)> = {
        let mut stmt = conn
            .prepare("SELECT id, kind, name, summary FROM entities WHERE content_hash IS NULL")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    for (id, kind, name, summary) in entities {
        let kind = EntityKind::from_label(&kind);
        let hash = content_hash_entity(&kind, &name, summary.as_deref());
        conn.execute(
            "UPDATE entities SET content_hash = ?1 WHERE id = ?2",
            rusqlite::params![hash, id],
        )?;
    }

    let observations: Vec<(i64, String, String)> = {
        let mut stmt =
            conn.prepare("SELECT id, content, kind FROM observations WHERE content_hash IS NULL")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    for (id, content, kind) in observations {
        let hash = content_hash_observation(&content, &kind);
        conn.execute(
            "UPDATE observations SET content_hash = ?1 WHERE id = ?2",
            rusqlite::params![hash, id],
        )?;
    }
    Ok(())
}
/// UTC day bucket for `ms`: identical content on different days is a new event
/// (triage golden: different-day=neither), same-day re-ingest is a dup.
pub fn utc_day(ms: i64) -> i64 {
    ms.div_euclid(86_400_000)
}
/// Fold three store component counts into a [`StoreCounts`].
///
/// Pure and allocation-free: it touches no connection and reads no clock, so
/// the result depends only on the three inputs. `total` uses saturating
/// addition, so counting components at or near `usize::MAX` saturates at
/// `usize::MAX` rather than panicking in debug builds or wrapping in release.
pub fn store_counts(beliefs: usize, episodes: usize, edges: usize) -> StoreCounts {
    let total = beliefs.saturating_add(episodes).saturating_add(edges);
    StoreCounts {
        beliefs,
        episodes,
        edges,
        total,
    }
}
