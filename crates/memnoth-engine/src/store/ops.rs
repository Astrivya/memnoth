/// The `created_at` stamp for a row whose window opens at `valid_from`.
///
/// Wall-clock now, but never later than the instant the row describes. Callers
/// take `now` once and stamp both the row's `valid_from` and its first fact's
/// `recorded_at` with it; reading the clock again here made the row look
/// created a millisecond after its own fact, which failed MI-8 ("a fact is
/// never recorded before its belief existed") whenever the clock ticked in
/// between. `created_at` is read by nothing else.
pub fn created_at_for(valid_from: i64) -> i64 {
    now_ms().min(valid_from)
}
/// The pragma batch, retried while another connection holds the file.
///
/// Bounded by the same budget as `busy_timeout`, because this exists to cover the one statement
/// SQLite will not wait for; a retry that outlived the timeout would just be a slower failure.
fn apply_pragmas(conn: &Connection, budget: std::time::Duration) -> Result<()> {
    let started = std::time::Instant::now();
    let mut wait = std::time::Duration::from_millis(5);
    loop {
        match conn.execute_batch(PRAGMA_SQL) {
            Ok(()) => return Ok(()),
            Err(error) if is_busy(&error) && started.elapsed() + wait < budget => {
                std::thread::sleep(wait);
                wait = (wait * 2).min(std::time::Duration::from_millis(100));
            }
            Err(error) => return Err(error.into()),
        }
    }
}
/// W1 schema migrations for pre-W1 vault files: ADD COLUMN when missing,
/// CREATE memory_links when missing. Idempotent; ignores duplicate-column.
fn apply_w1_migrations(conn: &Connection) -> Result<()> {
    for ddl in [
        "ALTER TABLE entities ADD COLUMN content_hash TEXT",
        "ALTER TABLE entities ADD COLUMN invalid_at INTEGER",
        "ALTER TABLE relations ADD COLUMN invalid_at INTEGER",
        "ALTER TABLE observations ADD COLUMN content_hash TEXT",
        "ALTER TABLE observations ADD COLUMN invalid_at INTEGER",
        // T3: attribution. `recorded_at` is when we learned it, distinct from
        // `valid_from` (when it was true); `provenance` names the person and
        // agent that wrote it. Additive, so an old vault opens unchanged.
        "ALTER TABLE observations ADD COLUMN recorded_at INTEGER",
        "ALTER TABLE observations ADD COLUMN provenance TEXT NOT NULL DEFAULT '{}'",
        // W2 runner columns (additive, defaulted; backfilled below).
        "ALTER TABLE entities ADD COLUMN proof_count INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE entities ADD COLUMN consolidated_at INTEGER",
        "ALTER TABLE entities ADD COLUMN generation INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE entities ADD COLUMN base_checksum TEXT",
        // v5: predicate-level beliefs and retraction trust. Additive with
        // defaults so an older vault opens unchanged. `recorded_at` and
        // `provenance` are NOT re-added here — observations already gained
        // them in T3, and relations gain their own copies below.
        "ALTER TABLE relations ADD COLUMN recorded_at INTEGER",
        "ALTER TABLE relations ADD COLUMN forgotten_at INTEGER",
        "ALTER TABLE relations ADD COLUMN provenance TEXT NOT NULL DEFAULT '{}'",
        "ALTER TABLE observations ADD COLUMN predicate TEXT",
        "ALTER TABLE observations ADD COLUMN object TEXT",
        "ALTER TABLE observations ADD COLUMN forgotten_at INTEGER",
        "ALTER TABLE observations ADD COLUMN trust INTEGER NOT NULL DEFAULT 2",
        "ALTER TABLE observations ADD COLUMN episode_id INTEGER",
        "ALTER TABLE observations ADD COLUMN idem_key TEXT",
    ] {
        add_column_if_missing(conn, ddl)?;
    }

    // Before the unique open-belief index exists, close any duplicate open
    // (entity, predicate) pair. Nothing writes a non-NULL predicate yet, so on
    // real vaults this is a no-op; it exists so a future fixture with duplicate
    // predicates cannot make `open` fail with a constraint error. The losing
    // rows are closed at the successor's valid_from (half-open windows), never
    // deleted, so the history stays answerable.
    conn.execute(
        "UPDATE observations AS o \
            SET valid_to = ( \
              SELECT MIN(n.valid_from) FROM observations n \
               WHERE n.entity_id = o.entity_id AND n.predicate = o.predicate \
                 AND n.id > o.id AND n.valid_to IS NULL \
            ) \
          WHERE o.valid_to IS NULL AND o.predicate IS NOT NULL \
            AND EXISTS ( \
              SELECT 1 FROM observations n \
               WHERE n.entity_id = o.entity_id AND n.predicate = o.predicate \
                 AND n.id > o.id AND n.valid_to IS NULL \
            )",
        [],
    )?;

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS memory_links (
            id          INTEGER PRIMARY KEY,
            source_id   INTEGER NOT NULL REFERENCES entities(id),
            target_id   INTEGER NOT NULL REFERENCES entities(id),
            kind        TEXT    NOT NULL,
            reason      TEXT,
            created_at  INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_memory_links_source ON memory_links(source_id);
        CREATE INDEX IF NOT EXISTS idx_memory_links_target ON memory_links(target_id);
        CREATE INDEX IF NOT EXISTS idx_memory_links_kind   ON memory_links(kind);
        CREATE TABLE IF NOT EXISTS consolidation_watermark (
            id          INTEGER PRIMARY KEY CHECK (id = 1),
            last_run_at INTEGER NOT NULL DEFAULT 0
        );
        INSERT OR IGNORE INTO consolidation_watermark (id, last_run_at) VALUES (1, 0);
        CREATE INDEX IF NOT EXISTS idx_entities_content_hash ON entities(content_hash);
        CREATE INDEX IF NOT EXISTS idx_entities_invalid_at   ON entities(invalid_at);
        CREATE INDEX IF NOT EXISTS idx_entities_canonical    ON entities(canonical_name);
        CREATE INDEX IF NOT EXISTS idx_entities_valid_from   ON entities(valid_from);
        -- Drop the pre-W1 definition (`WHERE valid_to IS NULL`) so an
        -- expiry-staged row stops blocking a fresh belief under the same name.
        -- `IF NOT EXISTS` alone could not replace an existing index.
        DROP INDEX IF EXISTS idx_entities_open_belief;
        CREATE UNIQUE INDEX idx_entities_open_belief ON entities(name)
          WHERE valid_to IS NULL AND invalid_at IS NULL;
        CREATE INDEX IF NOT EXISTS idx_entities_consolidated_at ON entities(consolidated_at);
        CREATE INDEX IF NOT EXISTS idx_relations_invalid_at ON relations(invalid_at);
        CREATE INDEX IF NOT EXISTS idx_observations_content_hash ON observations(content_hash);
        CREATE INDEX IF NOT EXISTS idx_observations_invalid_at ON observations(invalid_at);
        CREATE INDEX IF NOT EXISTS idx_observations_recorded_at ON observations(recorded_at);
        CREATE INDEX IF NOT EXISTS idx_observations_predicate ON observations(predicate);
        CREATE INDEX IF NOT EXISTS idx_relations_recorded_at ON relations(recorded_at);
        -- MI-3: at most one open observation per (entity, predicate). Predicate
        -- is NULL on legacy rows, and the partial index excludes them, so a
        -- legacy vault can never be forced into a false violation by a guess.
        CREATE UNIQUE INDEX IF NOT EXISTS obs_one_open_per_predicate
          ON observations(entity_id, predicate)
          WHERE valid_to IS NULL AND forgotten_at IS NULL AND predicate IS NOT NULL;
        -- Deterministic re-derivation after a migration or a re-ingest.
        CREATE UNIQUE INDEX IF NOT EXISTS obs_idem
          ON observations(idem_key) WHERE idem_key IS NOT NULL;",
    )?;
    // Backfill content hashes for rows written pre-W1.
    //
    // This must compute the *real* hash: `content_hash` is the idempotency key
    // for the zero-LLM re-ingest path, so a random value here means every
    // legacy row looks new forever and re-ingest duplicates the whole vault.
    // (It previously used `randomblob(8)`, which is exactly that bug.)
    // SQL cannot do it — the hash folds through `canonical_name` — so it is a
    // Rust loop over the NULL rows.
    backfill_content_hashes(conn)?;

    // Schema version. Set only now that the W1/W2 shape is what a fresh open
    // guarantees; support can read this to know what a user's file contains,
    // and future migrations can key off it instead of trying DDL and
    // swallowing the error.
    // 4 adds `proposals`; the table itself is created by `SCHEMA_SQL` with
    // `IF NOT EXISTS`, so an existing vault gains it on the next open. The
    // version is bumped so support can tell a pre-proposals file from a
    // post-proposals one without guessing from the schema.
    // 5 adds predicate/object/trust/episode_id/idem_key and the unique open
    // belief index. The version is written only after every column, index and
    // duplicate-resolution pass above has succeeded, so a failed migration
    // cannot leave a file that claims v5 but lacks the v5 shape.
    //
    // Belief-events ledger (VLT-05). Additive (`CREATE TABLE/INDEX IF NOT
    // EXISTS`), so every vault — fresh or pre-existing — gains it on open
    // without a version bump past 5. This batch is the single source of truth
    // for the ledger DDL (`belief_events::BELIEF_EVENTS_SCHEMA_SQL`); it is
    // deliberately not duplicated in `schema.rs`'s `SCHEMA_SQL`.
    conn.execute_batch(crate::store::belief_events::BELIEF_EVENTS_SCHEMA_SQL)?;
    conn.execute_batch("PRAGMA user_version = 5;")?;
    Ok(())
}
