//! SQLite persistence for the v1 code graph.
//!
//! Five tables, no foreign keys, no triggers: `files` (what was walked),
//! `symbols` (what was declared), `refs` (who mentions a name), `meta`
//! (when it was built and from which root), and `shard_generations` (which
//! shard was published at which generation, and when). The graph is a derived
//! artifact — deleting the file is always safe — so the schema favours cheap
//! rebuilds over migrations: `SCHEMA_VERSION` is written to `meta`, and a
//! mismatch is a full rebuild rather than an in-place upgrade.
//!
//! Paths are workspace-relative with forward slashes (`normalize_display_path`'s
//! rule), which is what makes output comparable across platforms and what lets a
//! reference row join a symbol row by string equality.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, params, params_from_iter};

#[cfg(test)]
use super::shards::{CoverageEnvelope, PrecisionTier, ShardGeneration, ShardId};

/// Bumped when the table shape changes; a different value forces a full rebuild.
///
/// 2: reference rows are written only for files this build can read declarations
/// from, and not for generated modules. A graph built under v1 carries mentions
/// from Markdown, CSS and lockfiles, so it is rebuilt rather than trusted.
/// 3: `symbols.exported`, which is what makes `dead-code` and `unused-exports`
/// mean anything outside Rust.
///
/// `shard_generations` does not bump this: it is a new table, which
/// `CREATE TABLE IF NOT EXISTS` can add to a v3 file in place, so an existing
/// graph keeps its rows and gains the table on its next writable open.
pub(crate) const SCHEMA_VERSION: i64 = 3;

/// The columns the incremental diff needs from a file row.
///
/// Language and symbol count live in the same table but are not part of "did
/// this file change", so they are not carried here.
#[derive(Debug, Clone)]
pub(crate) struct FileRow {
    /// Workspace-relative path.
    pub path: String,
    /// Size in bytes when indexed.
    pub bytes: i64,
    /// Modification time in milliseconds when indexed.
    pub mtime_ms: i64,
}

/// Whole-graph counters.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Counts {
    /// Files in the graph.
    pub files: usize,
    /// Declarations found.
    pub symbols: usize,
    /// Mention rows.
    pub references: usize,
}

/// One symbol row.
#[derive(Debug, Clone)]
pub(crate) struct SymbolRow {
    /// Declared name.
    pub name: String,
    /// Declaration kind.
    pub kind: String,
    /// Defining file.
    pub path: String,
    /// Declaration line.
    pub line: usize,
    /// End line.
    pub end_line: usize,
    /// Enclosing declaration.
    pub container: Option<String>,
    /// Whether the declaration is exported from its file.
    pub exported: bool,
}
/// One reference row.
#[derive(Debug, Clone)]
pub(crate) struct RefRow {
    /// Name mentioned.
    pub name: String,
    /// File the mention is in.
    pub path: String,
    /// Line the mention is on.
    pub line: usize,
    /// Enclosing declaration at that line, when known.
    pub container: Option<String>,
}

/// One recorded call edge touching a changed path.
#[derive(Debug, Clone)]
pub(crate) struct CallRow {
    pub caller_name: String,
    pub caller_path: String,
    pub caller_line: usize,
    pub callee_name: String,
    pub callee_path: String,
    pub callee_line: usize,
    pub line: usize,
}

/// A ranked-name match from `search`.
#[derive(Debug, Clone)]
pub(crate) struct SearchRow {
    /// Declared name.
    pub name: String,
    /// Declaration kind.
    pub kind: String,
    /// Defining file.
    pub path: String,
    /// Declaration line.
    pub line: usize,
    /// Enclosing declaration.
    pub container: Option<String>,
}

/// An open graph database.
pub(crate) struct Graph {
    conn: Connection,
}

impl Graph {
    /// Open (creating) the graph and ensure the schema is present.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("cannot open the graph at {}", path.display()))?;
        let graph = Self { conn };
        // WAL lets the session read the graph while a background index writes
        // it. The timeout is for the other writer: a second `mn` auto-indexing
        // the same workspace waits instead of failing on the first frame.
        graph.conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )?;
        graph.init_schema()?;
        Ok(graph)
    }

    /// Open an existing graph read-only. Fails when the file is absent, which is
    /// `status`'s "not indexed" signal rather than an error.
    pub fn open_readonly(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("cannot open the graph at {}", path.display()))?;
        // A checkpoint or schema read can briefly meet the indexer's write
        // lock; wait it out instead of reporting the graph as missing.
        conn.execute_batch("PRAGMA busy_timeout = 5000;")?;
        Ok(Self { conn })
    }

    fn init_schema(&self) -> Result<()> {
        // A version bump can add a column, and `CREATE TABLE IF NOT EXISTS`
        // cannot: an older file keeps its old shape and every write that names
        // the new column fails. The graph is a derived artifact, so a mismatch
        // is a drop and a rebuild, not a migration.
        // The stamp alone is not proof: a build that wrote the new version and
        // then failed on the new column leaves a file that claims to be current
        // while having the old shape, and every later write fails the same way.
        let stored = self.get_meta("schema").ok().flatten();
        let stamped_current = stored
            .as_deref()
            .and_then(|value| value.parse::<i64>().ok())
            == Some(SCHEMA_VERSION);
        if !stamped_current || !self.column_exists("symbols", "exported") {
            self.conn.execute_batch(
                "DROP TABLE IF EXISTS refs;
                 DROP TABLE IF EXISTS symbols;
                 DROP TABLE IF EXISTS files;
                 DROP TABLE IF EXISTS shard_generations;
                 DROP TABLE IF EXISTS meta;",
            )?;
        }
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (
                 key   TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS files (
                 path      TEXT PRIMARY KEY,
                 language  TEXT NOT NULL,
                 bytes     INTEGER NOT NULL,
                 mtime_ms  INTEGER NOT NULL,
                 symbols   INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS symbols (
                 id        INTEGER PRIMARY KEY AUTOINCREMENT,
                 path      TEXT NOT NULL,
                 name      TEXT NOT NULL,
                 kind      TEXT NOT NULL,
                 line      INTEGER NOT NULL,
                 end_line  INTEGER NOT NULL,
                 container TEXT,
                 exported  INTEGER NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS symbols_name ON symbols(name);
             CREATE INDEX IF NOT EXISTS symbols_path ON symbols(path);
             CREATE TABLE IF NOT EXISTS refs (
                 id        INTEGER PRIMARY KEY AUTOINCREMENT,
                 name      TEXT NOT NULL,
                 path      TEXT NOT NULL,
                 line      INTEGER NOT NULL,
                 container TEXT
             );
             CREATE INDEX IF NOT EXISTS refs_name ON refs(name);
             CREATE INDEX IF NOT EXISTS refs_path ON refs(path);
             CREATE TABLE IF NOT EXISTS shard_generations (
                 shard_id   TEXT NOT NULL,
                 generation INTEGER NOT NULL,
                 root       TEXT NOT NULL,
                 created_ms INTEGER NOT NULL,
                 PRIMARY KEY (shard_id, generation)
             );
             CREATE TABLE IF NOT EXISTS calls (
                 caller_name TEXT NOT NULL,
                 caller_path TEXT NOT NULL,
                 caller_line INTEGER NOT NULL,
                 callee_name TEXT NOT NULL,
                 callee_path TEXT NOT NULL,
                 callee_line INTEGER NOT NULL,
                 line        INTEGER NOT NULL,
                 PRIMARY KEY (caller_name, caller_path, callee_name, callee_path, line)
             );
             CREATE INDEX IF NOT EXISTS calls_caller ON calls(caller_name);
             CREATE INDEX IF NOT EXISTS calls_callee ON calls(callee_name);",
        )?;
        self.set_meta("schema", &SCHEMA_VERSION.to_string())
    }

    /// Whether `table` has a column called `column`.
    ///
    /// Used to decide a rebuild, so it has to answer `false` rather than fail
    /// when the table does not exist yet.
    fn column_exists(&self, table: &str, column: &str) -> bool {
        let Ok(mut statement) = self.conn.prepare(&format!("PRAGMA table_info({table})")) else {
            return false;
        };
        let columns: Vec<String> = statement
            .query_map([], |row| row.get::<_, String>(1))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default();
        columns.iter().any(|name| name == column)
    }

    /// Whether this file is a graph this build understands.
    pub fn schema_present(&self) -> bool {
        let present: Option<i64> = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'meta'",
                [],
                |row| row.get(0),
            )
            .ok();
        if present.unwrap_or(0) == 0 {
            return false;
        }
        match self.get_meta("schema") {
            Ok(Some(version)) => version.parse::<i64>().ok() == Some(SCHEMA_VERSION),
            _ => false,
        }
    }

    /// Run `f` inside one write transaction.
    ///
    /// The index writes tens of thousands of rows; without a transaction each
    /// insert is its own durable commit and the build is dominated by fsync.
    pub fn transaction<T>(&mut self, f: impl FnOnce(&Graph) -> Result<T>) -> Result<T> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        match f(self) {
            Ok(value) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(value)
            }
            Err(error) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(error)
            }
        }
    }

    /// Remove every row, keeping the schema.
    pub fn clear(&self) -> Result<()> {
        self.conn.execute_batch(
            "DELETE FROM refs;
             DELETE FROM calls;
             DELETE FROM symbols;
             DELETE FROM files;
             DELETE FROM shard_generations;
             DELETE FROM meta WHERE key <> 'schema';",
        )?;
        Ok(())
    }

    /// Resolve declaration-scoped mentions into directed call edges.
    ///
    /// A mention inside a function-like declaration whose name is also a
    /// function-like declaration becomes `caller -> callee`; ambiguous names
    /// stay as one row per candidate and the consumer can report the residue.
    pub fn rebuild_calls(&self) -> Result<()> {
        self.conn.execute("DELETE FROM calls", [])?;
        // One shared function-kind list: a language whose functions use a new
        // kind cannot be silently left out of the call-edge table.
        let kinds = super::extract::FUNCTION_KINDS
            .iter()
            .map(|kind| format!("'{kind}'"))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "INSERT OR IGNORE INTO calls
                (caller_name, caller_path, caller_line, callee_name, callee_path, callee_line, line)
             SELECT r.container, caller.path, caller.line, r.name, callee.path, callee.line, r.line
             FROM refs r
             JOIN symbols caller
               ON caller.name = r.container AND caller.path = r.path
              AND caller.kind IN ({kinds})
             JOIN symbols callee
               ON callee.name = r.name
              AND callee.kind IN ({kinds})
             WHERE r.container IS NOT NULL AND r.container != ''
               AND r.name != r.container
             GROUP BY r.id, callee.path"
        );
        self.conn.execute(&sql, [])?;
        Ok(())
    }

    /// Whether the reference pass hit its cap and left mentions out.
    pub fn refs_truncated(&self) -> Result<bool> {
        Ok(self.get_meta("refs_truncated")?.as_deref() == Some("1"))
    }

    /// Every file row, for the incremental diff.
    pub fn existing_files(&self) -> Result<Vec<FileRow>> {
        let mut statement = self
            .conn
            .prepare("SELECT path, bytes, mtime_ms FROM files")?;
        let rows = statement.query_map([], |row| {
            Ok(FileRow {
                path: row.get(0)?,
                bytes: row.get(1)?,
                mtime_ms: row.get(2)?,
            })
        })?;
        let mut files = Vec::new();
        for row in rows {
            files.push(row?);
        }
        Ok(files)
    }

    /// Every symbol name currently stored, for the reference-rescan decision.
    pub fn symbol_names(&self) -> Result<BTreeSet<String>> {
        let mut statement = self.conn.prepare("SELECT DISTINCT name FROM symbols")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        let mut names = BTreeSet::new();
        for row in rows {
            names.insert(row?);
        }
        Ok(names)
    }

    /// Delete a file and everything derived from it.
    pub fn delete_file(&self, path: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM refs WHERE path = ?1", params![path])?;
        self.conn
            .execute("DELETE FROM symbols WHERE path = ?1", params![path])?;
        self.conn
            .execute("DELETE FROM files WHERE path = ?1", params![path])?;
        Ok(())
    }

    /// Insert or replace a file row.
    pub fn upsert_file(
        &self,
        path: &str,
        language: &str,
        bytes: i64,
        mtime_ms: i64,
        symbols: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO files (path, language, bytes, mtime_ms, symbols)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(path) DO UPDATE SET
                 language = excluded.language,
                 bytes    = excluded.bytes,
                 mtime_ms = excluded.mtime_ms,
                 symbols  = excluded.symbols",
            params![path, language, bytes, mtime_ms, symbols],
        )?;
        Ok(())
    }

    /// Store one file's declarations.
    pub fn insert_symbols(
        &self,
        path: &str,
        symbols: &[super::extract::ExtractedSymbol],
    ) -> Result<()> {
        let mut statement = self.conn.prepare(
            "INSERT INTO symbols (path, name, kind, line, end_line, container, exported)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        for symbol in symbols {
            statement.execute(params![
                path,
                symbol.name,
                symbol.kind,
                symbol.line as i64,
                symbol.end_line as i64,
                symbol.container,
                symbol.exported as i64,
            ])?;
        }
        Ok(())
    }

    /// Store one file's mention rows.
    pub fn insert_refs(&self, path: &str, refs: &[(String, usize, Option<String>)]) -> Result<()> {
        let mut statement = self
            .conn
            .prepare("INSERT INTO refs (name, path, line, container) VALUES (?1, ?2, ?3, ?4)")?;
        for (name, line, container) in refs {
            statement.execute(params![name, path, *line as i64, container])?;
        }
        Ok(())
    }

    /// Whole-graph counters.
    pub fn counts(&self) -> Result<Counts> {
        let count = |sql: &str| -> Result<usize> {
            let value: i64 = self.conn.query_row(sql, [], |row| row.get(0))?;
            Ok(value.max(0) as usize)
        };
        Ok(Counts {
            files: count("SELECT COUNT(*) FROM files")?,
            symbols: count("SELECT COUNT(*) FROM symbols")?,
            references: count("SELECT COUNT(*) FROM refs")?,
        })
    }

    /// Files and symbols per language, alphabetically.
    pub fn language_counts(&self) -> Result<Vec<super::LanguageCount>> {
        let mut statement = self.conn.prepare(
            "SELECT language, COUNT(*), COALESCE(SUM(symbols), 0)
             FROM files GROUP BY language ORDER BY language",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(super::LanguageCount {
                language: row.get(0)?,
                files: row.get::<_, i64>(1)?.max(0) as usize,
                symbols: row.get::<_, i64>(2)?.max(0) as usize,
            })
        })?;
        let mut counts = Vec::new();
        for row in rows {
            counts.push(row?);
        }
        Ok(counts)
    }

    /// Read a `meta` value.
    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        let value = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .ok();
        Ok(value)
    }

    /// Write a `meta` value.
    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Whether the `shard_generations` table exists in this file.
    ///
    /// A graph written before the table was added gains it on its next
    /// writable open, but a read-only open of such a file has no table to
    /// read: the shard lookups below then answer as an empty shard set
    /// instead of failing on a missing table.
    #[cfg(test)]
    fn shard_generations_present(&self) -> bool {
        let present: Option<i64> = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'shard_generations'",
                [],
                |row| row.get(0),
            )
            .ok();
        present.unwrap_or(0) > 0
    }

    /// Record that `generation`'s shard was published at `created_ms`.
    ///
    /// `created_ms` is the publish time, set by the caller at publish rather
    /// than captured when a walk starts. Rows are kept per (shard,
    /// generation), so publishing a newer generation does not erase the
    /// older row; re-recording the same shard and generation replaces its
    /// root and publish time.
    #[cfg(test)]
    pub fn record_shard_generation(
        &self,
        generation: &ShardGeneration,
        created_ms: i64,
    ) -> Result<()> {
        let root = generation.root.to_string_lossy().into_owned();
        let generation_number = i64::try_from(generation.generation).unwrap_or(i64::MAX);
        self.conn.execute(
            "INSERT INTO shard_generations (shard_id, generation, root, created_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(shard_id, generation) DO UPDATE SET
                 root       = excluded.root,
                 created_ms = excluded.created_ms",
            params![
                generation.shard.as_str(),
                generation_number,
                root,
                created_ms
            ],
        )?;
        Ok(())
    }

    /// The current generation of every recorded shard, sorted by shard id.
    ///
    /// "Current" is the highest generation recorded for a shard, so a reader
    /// pinning a generation never sees a shard move backwards when an older
    /// publish is recorded late.
    #[cfg(test)]
    pub fn current_shard_generations(&self) -> Result<Vec<ShardGeneration>> {
        if !self.shard_generations_present() {
            return Ok(Vec::new());
        }
        let mut statement = self.conn.prepare(
            "SELECT s.shard_id, s.generation, s.root
             FROM shard_generations s
             JOIN (
                 SELECT shard_id, MAX(generation) AS generation
                 FROM shard_generations GROUP BY shard_id
             ) latest
               ON latest.shard_id = s.shard_id
              AND latest.generation = s.generation
             ORDER BY s.shard_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut generations = Vec::new();
        for row in rows {
            let (shard_id, generation, root) = row?;
            // A shard id is non-blank by construction, so a blank stored id
            // is a row this build cannot name; skip it rather than guess.
            if let Some(shard) = ShardId::new(shard_id) {
                generations.push(ShardGeneration::new(shard, generation.max(0) as u64, root));
            }
        }
        Ok(generations)
    }

    /// The coverage envelope over this store's current shard generations,
    /// against the caller's `expected_shards`.
    ///
    /// Present shards are the current generation of each recorded shard;
    /// expected shards with no current generation are listed as missing, so
    /// the envelope's own completeness — and
    /// `completeness_for(expected_shards)` on it — is `Partial` whenever an
    /// expected shard is absent. Precision is stamped `lexical`: the rows in
    /// this store are name mentions, so no stronger tier may be claimed for
    /// them however complete the shard set is.
    #[cfg(test)]
    pub fn coverage_envelope(&self, expected_shards: &[ShardId]) -> Result<CoverageEnvelope> {
        let present = self.current_shard_generations()?;
        let present_ids: std::collections::BTreeSet<&ShardId> =
            present.iter().map(|generation| &generation.shard).collect();
        let missing: Vec<ShardId> = expected_shards
            .iter()
            .filter(|id| !present_ids.contains(id))
            .cloned()
            .collect();
        Ok(CoverageEnvelope::new(
            present,
            missing,
            PrecisionTier::Lexical,
        ))
    }

    /// Definitions for any of `names`.
    pub fn definitions_for(&self, names: &[String]) -> Result<Vec<SymbolRow>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT name, kind, path, line, end_line, COALESCE(container, ''), exported
             FROM symbols WHERE name IN ({}) ORDER BY path, line",
            placeholders(names.len())
        );
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(names.iter()), |row| {
            Ok(SymbolRow {
                name: row.get(0)?,
                kind: row.get(1)?,
                path: row.get(2)?,
                line: row.get::<_, i64>(3)?.max(0) as usize,
                end_line: row.get::<_, i64>(4)?.max(0) as usize,
                container: empty_to_none(row.get(5)?),
                exported: row.get::<_, i64>(6).unwrap_or(0) != 0,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Every declaration in the graph, ordered by file then line.
    ///
    /// `definitions_for(&[])` deliberately answers nothing — an empty name set
    /// is not a wildcard — so the whole-graph reports (`dead-code`,
    /// `unused-exports`, `query kind:`) ask for this instead of passing an
    /// empty list and silently getting zero rows back.
    pub fn all_symbols(&self) -> Result<Vec<SymbolRow>> {
        self.symbols_where("1 = 1", params![])
    }

    /// Declarations in the given files.
    ///
    /// File paths are workspace-relative with forward slashes, the same form
    /// `files.path` stores. A lookup by *name* cannot answer an outline, which
    /// is why this exists next to [`Self::definitions_for`].
    pub fn symbols_in_paths(&self, paths: &[String]) -> Result<Vec<SymbolRow>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        self.symbols_where(
            &format!("path IN ({})", placeholders(paths.len())),
            params_from_iter(paths.iter()),
        )
    }

    /// Declarations under a directory prefix (or in one exact file).
    ///
    /// `prefix` may be empty for the whole graph. The directory boundary is
    /// matched with a `/` so `src/app` cannot also match `src/apple`.
    pub fn symbols_under(&self, prefix: &str) -> Result<Vec<SymbolRow>> {
        let prefix = prefix.trim_matches('/');
        if prefix.is_empty() {
            return self.all_symbols();
        }
        self.symbols_where("(path = ?1 OR instr(path, ?1 || '/') = 1)", [prefix])
    }

    /// Shared SELECT behind the path-shaped lookups above.
    fn symbols_where(
        &self,
        clause: &str,
        parameters: impl rusqlite::Params,
    ) -> Result<Vec<SymbolRow>> {
        let sql = format!(
            "SELECT name, kind, path, line, end_line, COALESCE(container, ''), exported
             FROM symbols WHERE {clause} ORDER BY path, line"
        );
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(parameters, |row| {
            Ok(SymbolRow {
                name: row.get(0)?,
                kind: row.get(1)?,
                path: row.get(2)?,
                line: row.get::<_, i64>(3)?.max(0) as usize,
                end_line: row.get::<_, i64>(4)?.max(0) as usize,
                container: empty_to_none(row.get(5)?),
                exported: row.get::<_, i64>(6).unwrap_or(0) != 0,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Mentions of any of `names`, capped at `limit`.
    pub fn refs_for(&self, names: &[String], limit: usize) -> Result<Vec<RefRow>> {
        if names.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        // One row per place, not per mention: `add(add(a, b), b)` mentions
        // `add` twice on the same line, and the report listed the same line
        // twice. DISTINCT collapses those without hiding a second call site.
        let sql = format!(
            "SELECT DISTINCT name, path, line, COALESCE(container, '')
             FROM refs WHERE name IN ({})
             ORDER BY path, line LIMIT {}",
            placeholders(names.len()),
            limit
        );
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(names.iter()), |row| {
            Ok(RefRow {
                name: row.get(0)?,
                path: row.get(1)?,
                line: row.get::<_, i64>(2)?.max(0) as usize,
                container: empty_to_none(row.get(3)?),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Mentions inside the given files, capped at `limit`.
    ///
    /// The path-shaped counterpart to [`Self::refs_for`]: a file argument is a
    /// path, so asking for its mentions by name answers nothing.
    pub fn refs_in_paths(&self, paths: &[String], limit: usize) -> Result<Vec<RefRow>> {
        if paths.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT DISTINCT name, path, line, COALESCE(container, '')
             FROM refs WHERE path IN ({})
             ORDER BY path, line LIMIT {}",
            placeholders(paths.len()),
            limit
        );
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(paths.iter()), |row| {
            Ok(RefRow {
                name: row.get(0)?,
                path: row.get(1)?,
                line: row.get::<_, i64>(2)?.max(0) as usize,
                container: empty_to_none(row.get(3)?),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Every resolved call edge in the graph, bounded by `limit`.
    pub fn all_call_edges(&self, limit: usize) -> Result<Vec<CallRow>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT caller_name, caller_path, caller_line, callee_name, callee_path, callee_line, line \
             FROM calls ORDER BY line, caller_path, caller_name, callee_path, callee_name LIMIT {limit}"
        );
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map([], |row| {
            Ok(CallRow {
                caller_name: row.get(0)?,
                caller_path: row.get(1)?,
                caller_line: row.get::<_, i64>(2)?.max(0) as usize,
                callee_name: row.get(3)?,
                callee_path: row.get(4)?,
                callee_line: row.get::<_, i64>(5)?.max(0) as usize,
                line: row.get::<_, i64>(6)?.max(0) as usize,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Call edges whose caller or callee lives in one of `paths`.
    pub fn call_edges_in_paths(&self, paths: &[String], limit: usize) -> Result<Vec<CallRow>> {
        if paths.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let clause = format!(
            "caller_path IN ({0}) OR callee_path IN ({0})",
            placeholders(paths.len())
        );
        let sql = format!(
            "SELECT caller_name, caller_path, caller_line, callee_name, callee_path, callee_line, line
             FROM calls WHERE {clause}
             ORDER BY line, caller_path, caller_name, callee_path, callee_name LIMIT {}",
            limit
        );
        let mut values: Vec<&String> = Vec::with_capacity(paths.len() * 2);
        values.extend(paths.iter());
        values.extend(paths.iter());
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(values), |row| {
            Ok(CallRow {
                caller_name: row.get(0)?,
                caller_path: row.get(1)?,
                caller_line: row.get::<_, i64>(2)?.max(0) as usize,
                callee_name: row.get(3)?,
                callee_path: row.get(4)?,
                callee_line: row.get::<_, i64>(5)?.max(0) as usize,
                line: row.get::<_, i64>(6)?.max(0) as usize,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Keep up to `limit` matching sites inside one declaration. Only the
    /// caller can check the source line, so apply the cap after filtering.
    ///
    /// This is the callee half of the graph: `refs.container` is the innermost
    /// declaration a mention sits in, so filtering on it is what keeps a call
    /// made in `caller()` from being reported as a call made by `callee()` just
    /// because both names appear in the same file.
    pub fn refs_in_container<T>(
        &self,
        names: &[String],
        container: &str,
        limit: usize,
        mut classify: impl FnMut(RefRow) -> Option<T>,
    ) -> Result<Vec<T>> {
        if names.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT DISTINCT name, path, line, COALESCE(container, '')
             FROM refs WHERE name IN ({}) AND COALESCE(container, '') = ?
             ORDER BY path, line, name",
            placeholders(names.len())
        );
        let container = container.to_string();
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(
            rusqlite::params_from_iter(names.iter().chain(std::iter::once(&container))),
            |row| {
                Ok(RefRow {
                    name: row.get(0)?,
                    path: row.get(1)?,
                    line: row.get::<_, i64>(2)?.max(0) as usize,
                    container: empty_to_none(row.get(3)?),
                })
            },
        )?;
        let mut out = Vec::new();
        for row in rows {
            if let Some(hit) = classify(row?) {
                out.push(hit);
                if out.len() == limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// A bounded, deterministic slice of reference rows for the local graph viewer.
    pub fn visualization_refs(&self, limit: usize) -> Result<Vec<RefRow>> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT name, path, line, COALESCE(container, '')
             FROM refs ORDER BY path, line LIMIT ?1",
        )?;
        let rows = statement.query_map(params![limit as i64], |row| {
            Ok(RefRow {
                name: row.get(0)?,
                path: row.get(1)?,
                line: row.get::<_, i64>(2)?.max(0) as usize,
                container: empty_to_none(row.get(3)?),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Names declared in the given files (kept for callers outside the impact
    /// walk; the hop walk now follows declaration containers).
    #[allow(dead_code)]
    pub fn names_in_files(&self, paths: &[String]) -> Result<Vec<String>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT DISTINCT name FROM symbols WHERE path IN ({})",
            placeholders(paths.len())
        );
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(paths.iter()), |row| {
            row.get::<_, String>(0)
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// What one declaration's body mentions that is itself declared: the
    /// caller → callee edges of the textual graph.
    ///
    /// `refs.container` is the innermost declaration around a mention, so this
    /// answers "what does this function call" without a resolved call graph.
    /// A mention that happens to sit inside a comment counts the same as code;
    /// the reports that use this say so.
    pub fn callees_of(&self, container: &str) -> Result<Vec<String>> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT r.name
             FROM refs r JOIN symbols s ON s.name = r.name
             WHERE r.container = ?1
             ORDER BY r.name",
        )?;
        let rows = statement.query_map([container], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Names ending in `::segment` or `.segment` — how a qualified lookup
    /// (`store::MemoryEngine`) reaches a declaration without guessing.
    pub fn names_end_with(&self, segment: &str) -> Result<Vec<String>> {
        let mut statement = self.conn.prepare("SELECT DISTINCT name FROM symbols")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        let colon = format!("::{segment}");
        let dot = format!(".{segment}");
        let mut out: Vec<String> = Vec::new();
        for row in rows {
            let name = row?;
            if (name.ends_with(&colon) || name.ends_with(&dot)) && !out.contains(&name) {
                out.push(name);
            }
        }
        Ok(out)
    }

    /// Rank before limiting so an exact name cannot be crowded out by
    /// alphabetically earlier substring matches.
    pub fn like_name(&self, query: &str, scan_limit: usize) -> Result<Vec<SearchRow>> {
        let mut statement = self.conn.prepare(
            "SELECT name, kind, path, line, COALESCE(container, '')
             FROM symbols
             WHERE instr(lower(name), lower(?1)) > 0
             ORDER BY CASE
                 WHEN name = ?1 COLLATE NOCASE THEN 0
                 WHEN instr(lower(name), lower(?1)) = 1 THEN 1
                 ELSE 2
             END, name COLLATE NOCASE, path, line
             LIMIT ?2",
        )?;
        let rows = statement.query_map(params![query, scan_limit as i64], |row| {
            Ok(SearchRow {
                name: row.get(0)?,
                kind: row.get(1)?,
                path: row.get(2)?,
                line: row.get::<_, i64>(3)?.max(0) as usize,
                container: empty_to_none(row.get(4)?),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Distinct paths that contain any mention of `names` (for the test list).
    pub fn ref_paths_for(&self, names: &[String], limit: usize) -> Result<Vec<String>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT DISTINCT path FROM refs WHERE name IN ({}) ORDER BY path LIMIT {}",
            placeholders(names.len()),
            limit
        );
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(names.iter()), |row| {
            row.get::<_, String>(0)
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

fn placeholders(count: usize) -> String {
    vec!["?"; count].join(",")
}

fn empty_to_none(value: String) -> Option<String> {
    if value.is_empty() { None } else { Some(value) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_graph_reports_its_schema_and_empty_counts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let graph = Graph::open(&path).unwrap();
        assert!(graph.schema_present());
        let counts = graph.counts().unwrap();
        assert_eq!(counts.files, 0);
        assert_eq!(counts.symbols, 0);
        assert_eq!(counts.references, 0);
        drop(graph);

        let readonly = Graph::open_readonly(&path).unwrap();
        assert!(readonly.schema_present());
    }

    #[test]
    fn names_are_matched_only_against_the_asked_set() {
        let dir = tempfile::tempdir().unwrap();
        let graph = Graph::open(&dir.path().join("graph.db")).unwrap();
        let symbols = vec![
            super::super::extract::ExtractedSymbol {
                name: "alpha".into(),
                kind: "fn",
                line: 1,
                end_line: 1,
                container: None,
                exported: true,
            },
            super::super::extract::ExtractedSymbol {
                name: "beta".into(),
                kind: "fn",
                line: 2,
                end_line: 2,
                container: None,
                exported: false,
            },
        ];
        graph.insert_symbols("a.rs", &symbols).unwrap();
        let found = graph.definitions_for(&["alpha".to_string()]).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "alpha");
        // `exported` survives the round trip: reports depend on it.
        assert!(found[0].exported);
        let beta = graph.definitions_for(&["beta".to_string()]).unwrap();
        assert!(!beta[0].exported);
        assert!(graph.definitions_for(&[]).unwrap().is_empty());
    }

    #[test]
    fn an_older_table_shape_is_dropped_rather_than_written_into() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        // A graph as an earlier build wrote it: no `exported` column.
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE files (path TEXT PRIMARY KEY, language TEXT NOT NULL,
                                     bytes INTEGER NOT NULL, mtime_ms INTEGER NOT NULL,
                                     symbols INTEGER NOT NULL DEFAULT 0);
                 CREATE TABLE symbols (id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT NOT NULL,
                                       name TEXT NOT NULL, kind TEXT NOT NULL, line INTEGER NOT NULL,
                                       end_line INTEGER NOT NULL, container TEXT);
                 CREATE TABLE refs (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL,
                                    path TEXT NOT NULL, line INTEGER NOT NULL, container TEXT);
                 INSERT INTO meta VALUES ('schema', '2');",
            )
            .unwrap();
        }

        let graph = Graph::open(&path).unwrap();
        assert_eq!(
            graph.get_meta("schema").unwrap(),
            Some(SCHEMA_VERSION.to_string())
        );
        // The write names `exported`, so it only succeeds if the table was rebuilt.
        graph
            .insert_symbols(
                "a.ts",
                &[super::super::extract::ExtractedSymbol {
                    name: "Hero".into(),
                    kind: "function",
                    line: 1,
                    end_line: 4,
                    container: None,
                    exported: true,
                }],
            )
            .unwrap();
        assert_eq!(graph.counts().unwrap().symbols, 1);
    }

    #[test]
    fn whole_graph_and_path_lookups_answer_where_name_lookup_cannot() {
        let dir = tempfile::tempdir().unwrap();
        let graph = Graph::open(&dir.path().join("graph.db")).unwrap();
        let symbol = |name: &str, line: usize| super::super::extract::ExtractedSymbol {
            name: name.into(),
            kind: "fn",
            line,
            end_line: line,
            container: None,
            exported: true,
        };
        graph
            .insert_symbols("src/app.ts", &[symbol("a", 1), symbol("b", 2)])
            .unwrap();
        graph
            .insert_symbols("src/apple.ts", &[symbol("c", 1)])
            .unwrap();

        assert_eq!(graph.all_symbols().unwrap().len(), 3);
        assert_eq!(
            graph
                .symbols_in_paths(&["src/app.ts".to_string()])
                .unwrap()
                .len(),
            2
        );
        // A directory prefix stops at the separator: `src/app` is not `src/apple`.
        assert_eq!(graph.symbols_under("src/app.ts").unwrap().len(), 2);
        assert_eq!(graph.symbols_under("src").unwrap().len(), 3);
        assert_eq!(graph.symbols_under("").unwrap().len(), 3);
    }

    #[test]
    fn refs_are_looked_up_by_path_as_well_as_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let graph = Graph::open(&dir.path().join("graph.db")).unwrap();
        graph
            .insert_refs(
                "src/app.ts",
                &[
                    ("alpha".to_string(), 1, None),
                    ("beta".to_string(), 2, None),
                ],
            )
            .unwrap();
        graph
            .insert_refs("src/other.ts", &[("alpha".to_string(), 3, None)])
            .unwrap();

        let in_app = graph
            .refs_in_paths(&["src/app.ts".to_string()], 10)
            .unwrap();
        let names: Vec<&str> = in_app.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["alpha", "beta"]);
        assert!(in_app.iter().all(|row| row.path == "src/app.ts"));
        assert!(graph.refs_in_paths(&[], 10).unwrap().is_empty());
        assert!(
            graph
                .refs_in_paths(&["src/app.ts".to_string()], 0)
                .unwrap()
                .is_empty()
        );
    }

    fn shard(id: &str) -> super::super::shards::ShardId {
        super::super::shards::ShardId::new(id).expect("non-blank fixture id")
    }

    fn shard_generation(
        id: &str,
        generation: u64,
        root: &str,
    ) -> super::super::shards::ShardGeneration {
        super::super::shards::ShardGeneration::new(shard(id), generation, root)
    }

    #[test]
    fn shard_generations_round_trip_through_a_temp_db() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        {
            let graph = Graph::open(&path).unwrap();
            assert!(graph.current_shard_generations().unwrap().is_empty());

            graph
                .record_shard_generation(
                    &shard_generation("api", 42, "crates/api"),
                    1_790_000_000_000,
                )
                .unwrap();
            graph
                .record_shard_generation(
                    &shard_generation("auth", 42, "crates/auth"),
                    1_790_000_000_000,
                )
                .unwrap();
            // A newer publish of the same shard supersedes the older one.
            graph
                .record_shard_generation(
                    &shard_generation("api", 43, "crates/api-v2"),
                    1_790_000_001_000,
                )
                .unwrap();
            // Re-recording one shard and generation replaces its root.
            graph
                .record_shard_generation(
                    &shard_generation("auth", 42, "crates/auth-renamed"),
                    1_790_000_002_000,
                )
                .unwrap();

            assert_eq!(
                graph.current_shard_generations().unwrap(),
                vec![
                    shard_generation("api", 43, "crates/api-v2"),
                    shard_generation("auth", 42, "crates/auth-renamed"),
                ]
            );
            // The publish time is stored alongside the generation.
            let created_ms: i64 = graph
                .conn
                .query_row(
                    "SELECT created_ms FROM shard_generations
                     WHERE shard_id = 'api' AND generation = 43",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(created_ms, 1_790_000_001_000);
        }

        // The rows survive a reopen, read-only included.
        let readonly = Graph::open_readonly(&path).unwrap();
        assert_eq!(
            readonly.current_shard_generations().unwrap(),
            vec![
                shard_generation("api", 43, "crates/api-v2"),
                shard_generation("auth", 42, "crates/auth-renamed"),
            ]
        );
    }

    #[test]
    fn an_existing_graph_gains_the_shard_table_without_losing_its_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        // A graph as a build before `shard_generations` wrote it: current
        // schema, no shard table.
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE files (path TEXT PRIMARY KEY, language TEXT NOT NULL,
                                     bytes INTEGER NOT NULL, mtime_ms INTEGER NOT NULL,
                                     symbols INTEGER NOT NULL DEFAULT 0);
                 CREATE TABLE symbols (id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT NOT NULL,
                                       name TEXT NOT NULL, kind TEXT NOT NULL, line INTEGER NOT NULL,
                                       end_line INTEGER NOT NULL, container TEXT,
                                       exported INTEGER NOT NULL DEFAULT 0);
                 CREATE TABLE refs (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL,
                                    path TEXT NOT NULL, line INTEGER NOT NULL, container TEXT);
                 INSERT INTO meta VALUES ('schema', '3');
                 INSERT INTO symbols (path, name, kind, line, end_line, container, exported)
                 VALUES ('a.rs', 'hero', 'fn', 1, 1, NULL, 1);",
            )
            .unwrap();
        }

        let graph = Graph::open(&path).unwrap();
        // The additive table arrives in place; the graph rows stay.
        assert_eq!(graph.counts().unwrap().symbols, 1);
        graph
            .record_shard_generation(&shard_generation("api", 1, "crates/api"), 7)
            .unwrap();
        assert_eq!(
            graph.current_shard_generations().unwrap(),
            vec![shard_generation("api", 1, "crates/api")]
        );
    }

    #[test]
    fn coverage_envelope_is_partial_when_an_expected_shard_is_missing() {
        use super::super::shards::{Completeness, PrecisionTier};

        let dir = tempfile::tempdir().unwrap();
        let graph = Graph::open(&dir.path().join("graph.db")).unwrap();
        graph
            .record_shard_generation(&shard_generation("api", 42, "crates/api"), 1)
            .unwrap();
        graph
            .record_shard_generation(&shard_generation("auth", 42, "crates/auth"), 1)
            .unwrap();

        let expected = vec![shard("api"), shard("auth"), shard("billing")];
        let envelope = graph.coverage_envelope(&expected).unwrap();
        assert_eq!(
            envelope.shards,
            vec![
                shard_generation("api", 42, "crates/api"),
                shard_generation("auth", 42, "crates/auth"),
            ]
        );
        assert_eq!(envelope.missing_shards, vec![shard("billing")]);
        assert_eq!(envelope.precision, PrecisionTier::Lexical);
        assert_eq!(envelope.completeness(), Completeness::Partial);
        assert_eq!(envelope.completeness_for(&expected), Completeness::Partial);
        assert!(!envelope.is_complete());

        // The same store against an expectation it fully covers is complete:
        // only the missing shard above stands between the two answers.
        let covered = vec![shard("api"), shard("auth")];
        let envelope = graph.coverage_envelope(&covered).unwrap();
        assert!(envelope.missing_shards.is_empty());
        assert_eq!(envelope.completeness_for(&covered), Completeness::Complete);
    }
}
