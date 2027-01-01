//! memnoth-codegraph — code graph indexing and querying.
//!
//! Minimal viable implementation to unblock memnoth-mcp compilation.

use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub mod bench;
pub mod impact;
pub mod lsp;
pub mod precision;
pub mod repomap;
pub mod tree_sitter;

pub use precision::{
    Capabilities, GraphAnswer, Precision, best_available, capabilities, lsp_available,
    tree_sitter_available,
};

/// Index scope for selective indexing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IndexScope {
    /// Index all codebases.
    All,
    /// Index specific directories.
    Dirs(Vec<PathBuf>),
}

impl IndexScope {
    /// Create an "all" scope.
    pub fn all() -> Self {
        IndexScope::All
    }

    /// Create a scope from directories.
    pub fn from_dirs(dirs: Vec<PathBuf>) -> Self {
        IndexScope::Dirs(dirs)
    }

    /// Check if this scope includes all codebases.
    pub fn is_all(&self) -> bool {
        matches!(self, IndexScope::All)
    }

    /// Get directories for this scope.
    pub fn dirs(&self) -> Option<&[PathBuf]> {
        match self {
            IndexScope::All => None,
            IndexScope::Dirs(dirs) => Some(dirs),
        }
    }
}

/// Report from a full indexing run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexReport {
    /// Number of files indexed.
    pub files_indexed: usize,
    /// Files the walk found, even when the budget stopped the run early.
    pub files_total: usize,
    /// Files actually read before the run ended.
    pub files_processed: usize,
    /// Number of symbols extracted.
    pub symbols_extracted: usize,
    /// Number of relations created.
    pub relations_created: usize,
    /// Whether the index was truncated due to budget or skipped files.
    ///
    /// True means `files_processed < files_total`: the graph is a prefix of
    /// the tree, and the answer says so rather than reporting a short tree.
    pub truncated: bool,
    /// Source files the walker excluded because they exceed the size cap.
    pub skipped_oversized_files: usize,
    /// Total bytes of the excluded oversized files.
    pub skipped_oversized_bytes: u64,
    /// Workspace-relative paths of the excluded oversized files.
    pub skipped_oversized: Vec<String>,
}

/// Progress information during indexing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexProgress {
    /// Current phase.
    pub phase: IndexPhase,
    /// Files seen so far.
    pub files_seen: usize,
    /// Current file being processed.
    pub current_file: Option<String>,
    /// Symbols embedded.
    pub symbols_embedded: usize,
    /// Symbols to embed.
    pub symbols_to_embed: usize,
    /// Files processed.
    pub files_processed: usize,
    /// Total files.
    pub files_total: usize,
    /// Symbols extracted.
    pub symbols_extracted: usize,
    /// Elapsed milliseconds.
    pub elapsed_ms: u64,
}

impl Default for IndexProgress {
    fn default() -> Self {
        IndexProgress {
            phase: IndexPhase::Discovering,
            files_seen: 0,
            current_file: None,
            symbols_embedded: 0,
            symbols_to_embed: 0,
            files_processed: 0,
            files_total: 0,
            symbols_extracted: 0,
            elapsed_ms: 0,
        }
    }
}

/// Indexing phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexPhase {
    /// Discovering files.
    Discovering,
    /// Parsing files.
    Parsing,
    /// Extracting symbols.
    Extracting,
    /// Building relations.
    Relations,
    /// Publishing results.
    Publishing,
    /// Resolving references.
    Resolving,
    /// Embedding symbols.
    Embedding,
    /// Complete.
    Complete,
}

/// Staleness report for the index.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StalenessReport {
    /// The store generation the report was read from.
    pub generation: u64,
    /// Number of indexed files whose bytes changed or that vanished.
    pub stale_files: u64,
    /// Source files on disk that the ledger has never seen.
    pub added_files: u64,
    /// Indexed files that no longer exist on disk.
    pub deleted_files: u64,
    /// Files actually compared; less than the ledger when `max_checks` applied.
    pub checked: u64,
    /// Whether the index is current.
    pub is_current: bool,
    /// Number of parse failures.
    pub parse_failures: u64,
    /// Number of oversized files.
    pub oversized_files: u64,
    /// Watcher pending changes.
    pub watcher_pending: u64,
}

/// Default budget for blast radius queries.
pub const DEFAULT_BUDGET: usize = 10000;

/// Default max communities for community detection.
pub const DEFAULT_MAX_COMMUNITIES: usize = 100;

/// Default path depth for path queries.
pub const DEFAULT_PATH_DEPTH: usize = 5;

/// Default path budget for path queries.
pub const DEFAULT_PATH_BUDGET: usize = 1000;

/// Default risk depth for reachability analysis.
pub const RISK_DEFAULT_DEPTH: usize = 3;

/// Whether semantic search is compiled in.
pub const SEMANTIC_COMPILED: bool = false;

/// Local model ID for embedding.
pub const LOCAL_MODEL_ID: &str = "memnoth-local";

/// Direction for graph traversal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    /// Outgoing edges only.
    Out,
    /// Incoming edges only.
    In,
    /// Both directions.
    Both,
}

impl Direction {
    /// Parse a direction from a string.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "out" | "outgoing" => Some(Direction::Out),
            "in" | "incoming" => Some(Direction::In),
            "both" | "undirected" => Some(Direction::Both),
            _ => None,
        }
    }
}

/// A scored search hit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoredHit {
    pub id: i64,
    pub qname: String,
    pub score: f64,
    pub hit: SymbolInfo,
    pub symbol_id: i64,
    pub start_line: usize,
    pub end_line: usize,
    pub name: String,
    pub kind: String,
    pub signature: Option<String>,
    pub source: String,
    pub rel_path: String,
    pub declared: Vec<String>,
    pub undeclared: Vec<String>,
}

/// One community of the code graph: a group of symbols that label propagation
/// placed together, with how internally connected the group is and the symbols
/// that best represent it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Community {
    /// Number of symbols in the community.
    pub size: usize,
    /// Fraction of possible internal edges that exist, in `0.0..=1.0`.
    pub cohesion: f64,
    /// The community's most connected symbols, best first.
    pub top_symbols: Vec<String>,
}

/// A map report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapReport {
    /// Communities, largest first, clipped to the requested width.
    pub communities: Vec<Community>,
    /// Symbols with no live edge, which belong to no community.
    pub outside: usize,
    /// Whether communities were withheld to honour the requested width.
    pub truncated: bool,
    /// The store generation the map was computed from.
    pub generation: u64,
    /// How the edges behind the communities were produced.
    pub precision: Precision,
}

/// A blast radius result with extended info.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlastRadius {
    /// Direct callers.
    pub direct: Vec<Caller>,
    /// Transitive symbols.
    pub transitive_symbols: Vec<String>,
    /// Files touched.
    pub files_touched: Vec<String>,
    /// Hub symbols.
    pub hubs: Vec<String>,
    /// Generation.
    pub generation: u64,
    /// Precision of the graph answer: how the edges were derived.
    pub precision: String,
}

/// A caller in blast radius.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Caller {
    /// Qualified name.
    pub qname: String,
    /// File path.
    pub file: String,
    /// Line number.
    pub line: usize,
    /// Relative path.
    pub rel_path: String,
    /// Symbol kind.
    pub kind: String,
}

impl GraphAnswer for BlastRadius {
    fn precision(&self) -> Precision {
        Precision::parse(&self.precision).unwrap_or(Precision::Lexical)
    }
}

impl GraphAnswer for ExploreResult {
    fn precision(&self) -> Precision {
        self.precision
    }
}

impl GraphAnswer for MapReport {
    fn precision(&self) -> Precision {
        self.precision
    }
}

impl GraphAnswer for HybridSearchReport {
    fn precision(&self) -> Precision {
        self.precision
    }
}

/// Hybrid search report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridSearchReport {
    pub hits: Vec<ScoredHit>,
    pub vectors_scored: usize,
    pub added_by_proximity: usize,
    pub truncated: bool,
    /// How the hits were found; the scanner answers `lexical`.
    pub precision: Precision,
}

/// Resolution health.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolutionHealth {
    pub missed: u64,
    pub ambiguous: u64,
    pub unresolved_total: u64,
}

/// Service info.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub name: String,
    pub rel_path: String,
    pub images: Vec<String>,
    pub depends_on: Vec<String>,
}

/// Cross service call info.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrossServiceCall {
    pub caller: String,
    pub endpoint: String,
    pub served_here: bool,
    pub rel_path: String,
    pub line: usize,
}

/// Env declared item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvDeclared {
    pub name: String,
    pub defined_in: Vec<String>,
    pub read_by: Vec<String>,
}

impl EnvDeclared {
    pub fn unread(&self) -> bool {
        self.read_by.is_empty()
    }
}

/// Env report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvReport {
    pub declared: Vec<EnvDeclared>,
    pub undeclared: Vec<EnvDeclared>,
}

/// Explore result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExploreResult {
    pub symbol: SymbolInfo,
    pub callers: Vec<Caller>,
    pub callees: Vec<Callee>,
    pub stale_files: u64,
    /// How the caller and callee edges were produced.
    pub precision: Precision,
}

/// Symbol information.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SymbolInfo {
    pub qname: String,
    pub kind: String,
    pub file: String,
    pub rel_path: String,
    pub line: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub signature: Option<String>,
    pub doc_comment: Option<String>,
    pub source: String,
}

/// A callee in explore.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Callee {
    pub qname: String,
    pub file: String,
    pub line: usize,
}

/// A code graph store.
pub struct Store {
    conn: Connection,
}

impl Store {
    /// Open a store at the given path.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("opening code graph store at {}", path.display()))?;
        // The CLI's `mn kg index` currently owns a separate, legacy schema in
        // the same graph.db path. Detect it before CREATE INDEX can partially
        // mutate that database, and leave the user's existing graph untouched.
        let symbols_exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'symbols')",
            [],
            |row| row.get(0),
        )?;
        if symbols_exists {
            let mut columns = conn.prepare("PRAGMA table_info(symbols)")?;
            let names = columns
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
            if names.contains("name") && !names.contains("qname") {
                anyhow::bail!(
                    "graph database at {} uses the CLI index schema; it was left unchanged. Run `mn kg index --full` only after preserving a backup to rebuild it for this graph engine",
                    path.display()
                );
            }
        }
        // Initialize schema
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS symbols (
                id INTEGER PRIMARY KEY,
                qname TEXT NOT NULL,
                kind TEXT NOT NULL,
                file_path TEXT NOT NULL,
                span_start INTEGER NOT NULL,
                span_end INTEGER NOT NULL,
                signature TEXT,
                doc_comment TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_symbols_qname ON symbols(qname);
            CREATE INDEX IF NOT EXISTS idx_symbols_file ON symbols(file_path);

            CREATE TABLE IF NOT EXISTS relations (
                id INTEGER PRIMARY KEY,
                source_id INTEGER NOT NULL,
                target_id INTEGER NOT NULL,
                kind TEXT NOT NULL,
                FOREIGN KEY(source_id) REFERENCES symbols(id),
                FOREIGN KEY(target_id) REFERENCES symbols(id)
            );
            CREATE INDEX IF NOT EXISTS idx_relations_source ON relations(source_id);
            CREATE INDEX IF NOT EXISTS idx_relations_target ON relations(target_id);

            CREATE TABLE IF NOT EXISTS files (
                path TEXT PRIMARY KEY,
                language TEXT,
                hash TEXT,
                last_indexed INTEGER
            );
            "#,
        )?;
        Ok(Self { conn })
    }

    /// Get the underlying connection.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Begin one transaction for a file's symbols, relations and ledger row.
    ///
    /// A single file update removes the old rows and writes the new ones
    /// atomically: a crash between the two used to leave a symbol that no
    /// longer existed answering queries, or no symbol at all for a file the
    /// ledger said was indexed.
    pub fn transaction(&mut self) -> Result<rusqlite::Transaction<'_>> {
        self.conn
            .transaction()
            .map_err(|error| anyhow::anyhow!("beginning a graph transaction: {error}"))
    }

    /// Remove every row a full rebuild is about to replace.
    ///
    /// Only a full (`IndexScope::All`) run calls this: a scoped index must not
    /// delete the declarations of codebases it did not touch.
    pub fn clear_index(&mut self) -> Result<()> {
        let tx = self.transaction()?;
        tx.execute_batch("DELETE FROM relations; DELETE FROM symbols; DELETE FROM files;")?;
        tx.commit()?;
        Ok(())
    }

    /// Get a mutable reference to the connection.
    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// Generation counter for the store.
    pub fn generation(&self) -> Result<u64> {
        let row: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))?;
        Ok(row as u64)
    }

    /// Live edge count.
    pub fn live_edge_count(&self) -> Result<u64> {
        let row: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM relations", [], |r| r.get(0))?;
        Ok(row as u64)
    }

    /// Symbol count.
    pub fn symbol_count(&self) -> Result<u64> {
        let row: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))?;
        Ok(row as u64)
    }
}

/// Open a store at the given path.
pub fn open_store(path: &Path) -> Result<Store> {
    Store::open(path)
}

/// Discover codebases under a root directory.
pub fn codebases_under(root: &Path) -> Vec<String> {
    let mut codebases = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            if entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
                let path = entry.path();
                if has_source_files(&path)
                    && let Some(name) = path.file_name().and_then(|n| n.to_str())
                {
                    codebases.push(name.to_string());
                }
            }
        }
    }
    codebases
}

fn has_source_files(dir: &Path) -> bool {
    const EXTENSIONS: &[&str] = &[
        "rs", "py", "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "go", "java", "cpp",
        "cc", "c", "h", "hpp", "astro", "rb", "kt", "swift", "cs", "php",
    ];
    for entry in WalkDir::new(dir).max_depth(3).into_iter().flatten() {
        if entry.file_type().is_file()
            && let Some(ext) = entry.path().extension().and_then(|e| e.to_str())
            && EXTENSIONS.contains(&ext)
        {
            return true;
        }
    }
    false
}

/// Resolve codebase names to directories.
pub fn resolve_codebases(root: &Path, wanted: &[String]) -> Result<Vec<PathBuf>> {
    let mut resolved = Vec::new();
    for name in wanted {
        let path = root.join(name);
        if path.exists() && path.is_dir() {
            resolved.push(path);
        } else {
            anyhow::bail!("codebase '{}' not found at {}", name, path.display());
        }
    }
    Ok(resolved)
}

/// Update a single file in the index.
pub fn update_file(store: &mut Store, root: &Path, file: &str) -> Result<IndexReport> {
    // Stored paths are workspace-relative with forward slashes, so a Windows
    // tree does not end up with two spellings of one file (`src\a.ts` and
    // `src/a.ts`) that neither tool can join.
    let file = &file.replace('\\', "/");
    let file_path = root.join(file);
    let content = std::fs::read_to_string(&file_path)
        .with_context(|| format!("reading file {}", file_path.display()))?;

    let mut report = IndexReport {
        files_indexed: 1,
        files_total: 1,
        files_processed: 1,
        symbols_extracted: 0,
        relations_created: 0,
        truncated: false,
        skipped_oversized_files: 0,
        skipped_oversized_bytes: 0,
        skipped_oversized: Vec::new(),
    };

    let symbols = extract_symbols(&content, file);
    // One transaction: an edit that removes a function used to leave the old
    // declaration (and its call edges) in the graph, because the updater only
    // ever inserted rows. The ledger row and the symbols now move together.
    let tx = store.transaction()?;
    tx.execute(
        "DELETE FROM relations WHERE source_id IN (SELECT id FROM symbols WHERE file_path = ?1)
            OR target_id IN (SELECT id FROM symbols WHERE file_path = ?1)",
        params![file],
    )?;
    tx.execute("DELETE FROM symbols WHERE file_path = ?1", params![file])?;
    for (qname, kind, span_start, span_end, signature) in symbols {
        tx.execute(
            "INSERT INTO symbols (qname, kind, file_path, span_start, span_end, signature) VALUES (?, ?, ?, ?, ?, ?)",
            params![qname, kind, file, span_start as i64, span_end as i64, signature],
        )?;
        report.symbols_extracted += 1;
    }

    let hash = blake3::hash(content.as_bytes()).to_hex().to_string();
    tx.execute(
        "INSERT OR REPLACE INTO files (path, language, hash, last_indexed) VALUES (?, ?, ?, ?)",
        params![file, detect_language(&file_path), hash, 0],
    )?;
    tx.commit()?;

    // Editing one file replaced its symbol ids; rebuild call relations so
    // incoming edges from unchanged files do not disappear after incremental
    // updates.
    report.relations_created = build_relations(store, root)?;

    Ok(report)
}

/// Run a full index with progress reporting.
pub fn index_full_scoped_with_progress<F>(
    store: &mut Store,
    root: &Path,
    scope: &IndexScope,
    mut progress: F,
) -> Result<IndexReport>
where
    F: FnMut(&IndexProgress),
{
    let start = std::time::Instant::now();

    progress(&IndexProgress {
        phase: IndexPhase::Discovering,
        files_seen: 0,
        current_file: None,
        symbols_embedded: 0,
        symbols_to_embed: 0,
        files_processed: 0,
        files_total: 0,
        symbols_extracted: 0,
        elapsed_ms: start.elapsed().as_millis() as u64,
    });

    // A full rebuild removes rows for files that have been deleted since the
    // last run. A scoped run must keep the other codebases' rows, so it never
    // clears.
    if scope.is_all() {
        store.clear_index()?;
    }
    let (files, skipped) = collect_source_files(root, scope);
    let total = files.len();

    progress(&IndexProgress {
        phase: IndexPhase::Parsing,
        files_seen: 0,
        current_file: None,
        symbols_embedded: 0,
        symbols_to_embed: 0,
        files_processed: 0,
        files_total: total,
        symbols_extracted: 0,
        elapsed_ms: start.elapsed().as_millis() as u64,
    });

    let mut report = IndexReport {
        files_indexed: 0,
        files_total: total,
        files_processed: 0,
        symbols_extracted: 0,
        relations_created: 0,
        truncated: !skipped.is_empty(),
        skipped_oversized_files: skipped.len(),
        skipped_oversized_bytes: skipped.iter().map(|file| file.bytes).sum(),
        skipped_oversized: skipped.iter().map(|file| file.path.clone()).collect(),
    };

    for file in &files {
        // Stop before reading a file over the budget, and say that the run
        // stopped. The old code broke after the over-budget file had been
        // written while reporting `files_seen: total` to progress listeners.
        if report.symbols_extracted >= DEFAULT_BUDGET {
            report.truncated = true;
            break;
        }
        let done = report.files_processed + 1;
        progress(&IndexProgress {
            phase: IndexPhase::Extracting,
            files_seen: done,
            current_file: Some(
                file.strip_prefix(root)
                    .unwrap_or(file)
                    .to_string_lossy()
                    .to_string(),
            ),
            symbols_embedded: 0,
            symbols_to_embed: 0,
            files_processed: done,
            files_total: total,
            symbols_extracted: report.symbols_extracted,
            elapsed_ms: start.elapsed().as_millis() as u64,
        });

        let rel = file
            .strip_prefix(root)
            .unwrap_or(file)
            .to_string_lossy()
            .replace('\\', "/");
        if let Ok(file_report) = update_file(store, root, &rel) {
            report.files_indexed += file_report.files_indexed;
            report.symbols_extracted += file_report.symbols_extracted;
        }
        report.files_processed = done;
    }

    progress(&IndexProgress {
        phase: IndexPhase::Relations,
        files_seen: report.files_processed,
        current_file: None,
        symbols_embedded: 0,
        symbols_to_embed: 0,
        files_processed: report.files_processed,
        files_total: total,
        symbols_extracted: report.symbols_extracted,
        elapsed_ms: start.elapsed().as_millis() as u64,
    });

    report.relations_created = build_relations(store, root)?;

    progress(&IndexProgress {
        phase: IndexPhase::Complete,
        files_seen: report.files_processed,
        current_file: None,
        symbols_embedded: 0,
        symbols_to_embed: 0,
        files_processed: report.files_processed,
        files_total: total,
        symbols_extracted: report.symbols_extracted,
        elapsed_ms: start.elapsed().as_millis() as u64,
    });

    Ok(report)
}

/// Run a full index (legacy, no progress).
pub fn index_full(store: &mut Store, root: &Path) -> Result<IndexReport> {
    index_full_scoped_with_progress(store, root, &IndexScope::all(), |_| {})
}

/// Run index with embedding support.
pub fn with_embedding<F, R>(_embed: bool, f: F) -> Result<R>
where
    F: FnOnce() -> Result<R>,
{
    f()
}

/// Directories neither the CLI indexer nor this one ever reads.
///
/// The walker used to descend into everything, so a single `kg_index` call on a
/// frontend workspace read 978 files from `node_modules` and 48 of the project's
/// own — the graph the agent then queried was almost entirely third-party code.
/// This list, the hidden-file rule and `.gitignore` are the one collector's
/// rules now: `kg index`, `kg status` and `CliGraph::staleness` all call
/// [`indexable_files`] rather than keeping three walking configurations.
pub const SKIP_DIRS: [&str; 12] = [
    "node_modules",
    ".git",
    "target",
    ".memnoth",
    "dist",
    "build",
    ".next",
    ".output",
    ".venv",
    "vendor",
    "__pycache__",
    "coverage",
];

/// Largest file either indexer reads, in bytes. A bigger file is machine
/// output, not something whose declarations a person would search for.
pub const MAX_INDEX_FILE_BYTES: u64 = 1024 * 1024;

/// Whether a workspace-relative path sits in a directory the graph skips.
pub fn skipped_path(relative: &str) -> bool {
    let normalized = relative.replace('\\', "/");
    let wrapped = format!("/{}/", normalized.trim_matches('/'));
    SKIP_DIRS
        .iter()
        .any(|segment| wrapped.contains(&format!("/{segment}/")))
}

/// The one tree walk behind every graph consumer.
///
/// Hidden files are skipped, `.gitignore` is honoured, generated/vendor trees
/// are pruned, and only readable files under the size cap are returned. Paths
/// are relative to `root` with `/` separators — exactly the spelling stored in
/// the graph's `files.path` — so a status check and an index cannot disagree
/// about what exists.
/// A source file the walker refused for size, named so a report can say so.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkippedFile {
    /// Workspace-relative path with `/` separators.
    pub path: String,
    /// Size on disk, in bytes.
    pub bytes: u64,
    /// Why the file was excluded.
    pub reason: &'static str,
}

fn walk_indexable_report(base: &Path, root: &Path) -> (Vec<String>, Vec<SkippedFile>) {
    let mut files = Vec::new();
    let mut skipped = Vec::new();
    let mut builder = ignore::WalkBuilder::new(base);
    // A scratch checkout (or a worktree without `.git`) still has its ignore
    // rules; a status answer must not change with the presence of git metadata.
    builder.require_git(false);
    for entry in builder.build().flatten() {
        let path = entry.path();
        let is_file = match entry.file_type() {
            Some(kind) => kind.is_file(),
            None => path.is_file(),
        };
        if !is_file {
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        if skipped_path(&relative) {
            continue;
        }
        let Ok(metadata) = std::fs::metadata(path) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        if metadata.len() > MAX_INDEX_FILE_BYTES {
            if path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(is_source_extension)
            {
                skipped.push(SkippedFile {
                    path: relative,
                    bytes: metadata.len(),
                    reason: "over_size_limit",
                });
            }
            continue;
        }
        // A binary file has no declarations. Skipping it here means a new
        // lockfile or image never counts as an unindexed source file.
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        if bytes.contains(&0) {
            continue;
        }
        files.push(relative);
    }
    files.sort();
    files.dedup();
    skipped.sort_by(|a, b| a.path.cmp(&b.path));
    (files, skipped)
}

fn walk_indexable(base: &Path, root: &Path) -> Vec<String> {
    walk_indexable_report(base, root).0
}

/// Every file this build would index under `root`, as workspace-relative `/`
/// paths. `kg index`, stale-file checks and both MCP readers share this answer.
pub fn indexable_files(root: &Path) -> Vec<String> {
    walk_indexable(root, root)
}

/// The indexed files plus the oversized files the walker refused, so a caller
/// can report what was left out instead of claiming a complete index.
pub fn indexable_files_report(root: &Path) -> (Vec<String>, Vec<SkippedFile>) {
    walk_indexable_report(root, root)
}

/// Whether a file's extension is one the indexer extracts declarations from.
///
/// `tsx`/`jsx` were missing, which is why a React app indexed as zero symbols
/// per component file. `astro` was missing the same way: an Astro site's
/// component files indexed as zero symbols while its `.ts` files worked.
pub fn is_source_extension(ext: &str) -> bool {
    matches!(
        ext,
        "rs" | "py"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "ts"
            | "tsx"
            | "mts"
            | "cts"
            | "go"
            | "rb"
            | "java"
            | "kt"
            | "swift"
            | "cs"
            | "php"
            | "cpp"
            | "cc"
            | "c"
            | "h"
            | "hpp"
            | "astro"
    )
}

fn collect_source_files(root: &Path, scope: &IndexScope) -> (Vec<PathBuf>, Vec<SkippedFile>) {
    let dirs = match scope {
        IndexScope::All => vec![root.to_path_buf()],
        IndexScope::Dirs(dirs) => dirs.clone(),
    };
    let mut files = Vec::new();
    let mut skipped = Vec::new();
    for dir in dirs {
        let (found, refused) = walk_indexable_report(&dir, root);
        for relative in found {
            let path = root.join(&relative);
            if path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(is_source_extension)
            {
                files.push(path);
            }
        }
        for file in refused {
            if Path::new(&file.path)
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(is_source_extension)
            {
                skipped.push(file);
            }
        }
    }
    files.sort();
    files.dedup();
    skipped.sort_by(|a, b| a.path.cmp(&b.path));
    skipped.dedup_by(|a, b| a.path == b.path);
    (files, skipped)
}

/// Source files a full scan would include, as workspace-relative `/` paths.
///
/// A projection of [`indexable_files`], not a second walker: readers that need
/// to name new source files cannot drift from the files an index run reads.
pub fn source_files(root: &Path) -> Vec<String> {
    indexable_files(root)
        .into_iter()
        .filter(|relative| {
            Path::new(relative)
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(is_source_extension)
        })
        .collect()
}

/// Whether a source line mentions `name` in a call position.
///
/// The graph stores where a name appears, not what it binds to, so this is a
/// lexical reading of one line: `name(` and `name::<T>(` are call sites, while
/// `fn name(` and a comment are not. The CLI's `kg` verbs and the MCP `kg_*`
/// tools both use this rule so the same checkout answers the same way on each
/// surface. It does not try to resolve shadowing.
pub fn is_call_shaped(source: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let bytes = source.as_bytes();
    let mut from = 0usize;
    while let Some(found) = source[from..].find(name) {
        let start = from + found;
        let end = start + name.len();
        from = end;

        let before = source[..start].chars().last();
        if before.is_some_and(|ch| ch.is_alphanumeric() || ch == '_') {
            continue;
        }
        let prefix = source[..start].trim_end();
        if prefix.ends_with("fn") || prefix.ends_with("def") || prefix.ends_with("function") {
            continue;
        }

        let mut cursor = end;
        while bytes
            .get(cursor)
            .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b':')
        {
            cursor += 1;
        }
        if bytes.get(cursor) == Some(&b'<') {
            let mut depth = 0usize;
            while let Some(&byte) = bytes.get(cursor) {
                match byte {
                    b'<' => depth += 1,
                    b'>' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            cursor += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                cursor += 1;
            }
            while bytes
                .get(cursor)
                .is_some_and(|byte| byte.is_ascii_whitespace())
            {
                cursor += 1;
            }
        }
        if bytes.get(cursor) == Some(&b'(') {
            return true;
        }
    }
    false
}

/// Map a tree-sitter declaration node kind to the graph's kind label.
fn graph_kind(tree_kind: &str) -> String {
    match tree_kind {
        "function_item"
        | "function_declaration"
        | "generator_function_declaration"
        | "method_definition"
        | "method_declaration"
        | "function_definition"
        | "constructor_declaration" => "function",
        "class_declaration" | "class_specifier" | "class_definition" | "class" => "class",
        "struct_item" | "struct_specifier" => "struct",
        "interface_declaration" => "interface",
        "trait_item" => "trait",
        "enum_item" | "enum_declaration" => "enum",
        "variable_declarator" | "const_item" | "variable_declaration" => "variable",
        "type_alias_declaration" | "type_item" | "type_spec" => "type",
        "mod_item" | "module" => "module",
        "impl_item" => "impl",
        "macro_definition" => "macro",
        other => other,
    }
    .to_string()
}

/// Extract symbols through the shared tree-sitter queries, with a lexical
/// fallback for languages that have no grammar wired here.
fn extract_symbols(
    content: &str,
    file: &str,
) -> Vec<(String, String, usize, usize, Option<String>)> {
    let mut symbols = Vec::new();
    let lines: Vec<&str> = content.lines().collect();

    // Every supported language goes through the same tree-sitter extractor the
    // CLI uses. This is what keeps `.tsx`/`.jsx` components from indexing as
    // zero symbols; lexical scanning remains only as a fallback for a parse
    // failure or a grammar this crate does not compile.
    if let Some(language) = detect_language(Path::new(file))
        && language != "unknown"
        && let Ok(parser) = tree_sitter::TreeSitter::new()
        && let Ok(found) = parser.symbols(&language, content.as_bytes())
        && !found.is_empty()
    {
        let mut seen = std::collections::HashSet::new();
        for symbol in found {
            let kind = graph_kind(&symbol.kind);
            let qname = format!("{}::{}", file, symbol.name);
            if !seen.insert(qname.clone()) {
                continue;
            }
            let (start, end) = symbol.row_range;
            // graph spans are line ranges a snippet can slice, so a name
            // on one row occupies that row: `start..start + 1`.
            let span_end = (end + 1).max(start + 1);
            let signature = lines.get(start).map(|line| line.trim().to_string());
            symbols.push((qname, kind, start, span_end, signature));
        }
        return symbols;
    }

    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();

        if let Some(name) = extract_rust_fn(trimmed) {
            symbols.push((
                format!("{}::{}", file, name),
                "function".to_string(),
                i,
                i + 1,
                Some(trimmed.to_string()),
            ));
        }
        if let Some(name) = extract_rust_struct(trimmed) {
            symbols.push((
                format!("{}::{}", file, name),
                "struct".to_string(),
                i,
                i + 1,
                Some(trimmed.to_string()),
            ));
        }
        if let Some(name) = extract_python_def(trimmed) {
            symbols.push((
                format!("{}::{}", file, name),
                "function".to_string(),
                i,
                i + 1,
                Some(trimmed.to_string()),
            ));
        }
        if let Some(name) = extract_python_class(trimmed) {
            symbols.push((
                format!("{}::{}", file, name),
                "class".to_string(),
                i,
                i + 1,
                Some(trimmed.to_string()),
            ));
        }
    }

    symbols
}

fn extract_rust_fn(line: &str) -> Option<String> {
    if line.starts_with("pub fn ") || line.starts_with("fn ") || line.starts_with("async fn ") {
        let after_fn = line.split("fn ").nth(1)?;
        let name = after_fn.split('(').next()?.trim();
        if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return Some(name.to_string());
        }
    }
    None
}

fn extract_rust_struct(line: &str) -> Option<String> {
    if line.starts_with("pub struct ") || line.starts_with("struct ") {
        let after_struct = line.split("struct ").nth(1)?;
        let name = after_struct.split(['{', ' ', '(']).next()?.trim();
        if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return Some(name.to_string());
        }
    }
    None
}

fn extract_python_def(line: &str) -> Option<String> {
    if line.starts_with("def ") || line.starts_with("async def ") {
        let after_def = line.split("def ").nth(1)?;
        let name = after_def.split('(').next()?.trim();
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    None
}

fn extract_python_class(line: &str) -> Option<String> {
    if line.starts_with("class ") {
        let after_class = line.split("class ").nth(1)?;
        // `{` is in the separator set because a JavaScript/TypeScript class
        // spells its body brace on the same line: splitting on `(`/`:` alone
        // stored `CacheConfigurator {` as the symbol's name.
        let name = after_class.split(['(', ':', '{', ' ']).next()?.trim();
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    None
}

fn detect_language(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| match ext {
            "rs" => "rust",
            "py" => "python",
            "js" | "mjs" | "cjs" => "javascript",
            "jsx" => "jsx",
            "ts" | "mts" | "cts" => "typescript",
            "tsx" => "tsx",
            "go" => "go",
            "java" => "java",
            "cpp" | "cc" | "cxx" => "cpp",
            "c" => "c",
            "h" | "hpp" => "cpp",
            "rb" => "ruby",
            "astro" => "astro",
            _ => "unknown",
        })
        .map(String::from)
}

/// Build `calls` edges from the call expressions the shared tree-sitter
/// extractor found, resolved to declarations in this graph. Files whose
/// language has no tree-sitter reference query fall back to a lexical scan of
/// each declaration body. The old placeholder connected adjacent declarations
/// by file order; this only emits edges for source call sites.
fn build_relations(store: &mut Store, root: &Path) -> Result<usize> {
    use std::collections::{BTreeMap, HashMap, HashSet};

    #[derive(Clone)]
    struct Sym {
        id: i64,
        name: String,
        file: String,
        start: usize,
        end: usize,
    }

    let mut stmt = store
        .conn
        .prepare("SELECT id, qname, file_path, span_start, span_end FROM symbols ORDER BY id")?;
    let rows: Vec<Sym> = stmt
        .query_map([], |row| {
            let qname: String = row.get(1)?;
            Ok(Sym {
                id: row.get(0)?,
                name: qname.rsplit("::").next().unwrap_or(&qname).to_string(),
                file: row.get(2)?,
                start: row.get::<_, i64>(3)?.max(0) as usize,
                end: row.get::<_, i64>(4)?.max(0) as usize,
            })
        })?
        .filter_map(Result::ok)
        .collect();
    drop(stmt);

    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_file: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (idx, sym) in rows.iter().enumerate() {
        by_name.entry(sym.name.clone()).or_default().push(idx);
        by_file.entry(sym.file.clone()).or_default().push(idx);
    }
    let resolve = |name: &str, file: &str, source_id: i64| -> Option<i64> {
        let candidates = by_name.get(name)?;
        let same_file = candidates.iter().copied().find(|&idx| {
            let sym = &rows[idx];
            sym.file == file && sym.id != source_id
        });
        if let Some(idx) = same_file {
            return Some(rows[idx].id);
        }
        if candidates.len() == 1 {
            let sym = &rows[candidates[0]];
            if sym.id != source_id {
                return Some(sym.id);
            }
        }
        None
    };

    let mut edges: HashSet<(i64, i64)> = HashSet::new();
    let parser = tree_sitter::TreeSitter::new().ok();

    for (file, indices) in &by_file {
        let content = std::fs::read_to_string(root.join(file)).unwrap_or_default();
        if content.is_empty() {
            continue;
        }
        let lines: Vec<&str> = content.lines().collect();
        let language = detect_language(Path::new(file)).unwrap_or_default();
        let mut resolved = false;
        if let Some(parser) = &parser
            && language != "unknown"
            && let Ok(refs) = parser.references(&language, content.as_bytes())
        {
            for reference in refs {
                let line = reference.row_range.0;
                let source = indices
                    .iter()
                    .copied()
                    .filter(|&idx| {
                        let sym = &rows[idx];
                        sym.start <= line && line < sym.end
                    })
                    .min_by_key(|&idx| rows[idx].end.saturating_sub(rows[idx].start));
                let Some(source_idx) = source else {
                    continue;
                };
                let source = &rows[source_idx];
                if let Some(target) = resolve(&reference.name, file, source.id) {
                    edges.insert((source.id, target));
                    resolved = true;
                }
            }
        }
        if !resolved {
            for &source_idx in indices {
                let source = &rows[source_idx];
                let start = source.start.min(lines.len());
                let end = source.end.min(lines.len());
                for line in &lines[start..end] {
                    for token in line.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
                        if token.is_empty() || !line.contains(token) {
                            continue;
                        }
                        if is_call_shaped(line, token)
                            && let Some(target) = resolve(token, file, source.id)
                        {
                            edges.insert((source.id, target));
                        }
                    }
                }
            }
        }
    }

    store.conn.execute("DELETE FROM relations", [])?;
    let mut count = 0usize;
    for (source, target) in edges {
        let changed = store.conn.execute(
            "INSERT OR IGNORE INTO relations (source_id, target_id, kind) VALUES (?1, ?2, 'calls')",
            params![source, target],
        )?;
        count += changed;
    }
    Ok(count)
}

/// Get a symbol snippet.
pub fn snippet(store: &Store, root: &Path, qname: &str) -> Result<Option<SymbolInfo>> {
    let mut stmt = store
        .conn
        .prepare("SELECT file_path, span_start, span_end FROM symbols WHERE qname = ? LIMIT 1")?;
    let mut cursor = stmt.query(params![qname])?;

    if let Some(row) = cursor.next()? {
        let file_path: String = row.get(0)?;
        let span_start: usize = row.get::<_, i64>(1)? as usize;
        let span_end: usize = row.get::<_, i64>(2)? as usize;

        let full_path = root.join(&file_path);
        let content = std::fs::read_to_string(&full_path)
            .with_context(|| format!("reading file {}", full_path.display()))?;

        let lines: Vec<&str> = content.lines().collect();
        let start = span_start.min(lines.len());
        let end = span_end.min(lines.len()).max(start);
        let snippet_text = lines[start..end].join("\n");

        return Ok(Some(SymbolInfo {
            qname: qname.to_string(),
            kind: "symbol".to_string(),
            file: file_path.clone(),
            rel_path: file_path,
            line: start,
            start_line: start,
            end_line: end,
            signature: Some(snippet_text.clone()),
            doc_comment: None,
            source: snippet_text,
        }));
    }

    Ok(None)
}

/// All incoming edges, including calls. A missing symbol returns `None`,
/// distinct from a symbol with no references.
pub fn references(store: &Store, qname: &str) -> Result<Option<Vec<Caller>>> {
    // SQLite treats a negative LIMIT as unbounded.
    Ok(direct_references(store, qname, -1)?.map(|(_, refs)| refs))
}

fn direct_references(store: &Store, qname: &str, limit: i64) -> Result<Option<(i64, Vec<Caller>)>> {
    let mut stmt = store
        .conn
        .prepare("SELECT id FROM symbols WHERE qname = ? LIMIT 1")?;
    let mut cursor = stmt.query(params![qname])?;
    let target_id: Option<i64> = cursor.next()?.map(|row| row.get(0)).transpose()?;

    let Some(target_id) = target_id else {
        return Ok(None);
    };

    let mut stmt = store.conn.prepare(
        "SELECT s.qname, s.file_path, s.span_start FROM relations r JOIN symbols s ON r.source_id = s.id WHERE r.target_id = ? LIMIT ?"
    )?;
    let mut cursor = stmt.query(params![target_id, limit])?;

    let mut direct = Vec::new();
    while let Some(row) = cursor.next()? {
        direct.push(Caller {
            qname: row.get(0)?,
            file: row.get(1)?,
            line: row.get::<_, i64>(2)? as usize,
            rel_path: row.get(1)?,
            kind: "symbol".to_string(),
        });
    }

    Ok(Some((target_id, direct)))
}

/// Blast radius analysis.
pub fn blast_radius(
    store: &Store,
    qname: &str,
    depth: usize,
    limit: usize,
    _include_external: bool,
) -> Result<BlastRadius> {
    let Some((target_id, direct)) = direct_references(store, qname, limit as i64)? else {
        return Ok(BlastRadius {
            direct: Vec::new(),
            transitive_symbols: Vec::new(),
            files_touched: Vec::new(),
            hubs: Vec::new(),
            generation: 0,
            precision: "lexical".to_string(),
        });
    };

    let _transitive_count = count_transitive(&store.conn, target_id, depth)?;

    let generation = store.generation().unwrap_or(0);

    Ok(BlastRadius {
        direct,
        transitive_symbols: Vec::new(),
        files_touched: Vec::new(),
        hubs: Vec::new(),
        generation,
        precision: "lexical".to_string(),
    })
}

/// Paginated blast radius.
pub fn blast_radius_page(
    store: &Store,
    qname: &str,
    depth: usize,
    _limit: usize,
    _include_external: bool,
    page_size: usize,
    cursor: Option<&str>,
) -> Result<BlastRadius> {
    let page = cursor.unwrap_or("0").parse::<usize>().unwrap_or(0);
    let mut result = blast_radius(store, qname, depth, page_size * (page + 1), false)?;
    let start = page * page_size;
    let end = (start + page_size).min(result.direct.len());
    result.direct = result.direct[start..end].to_vec();
    Ok(result)
}

/// Explore a symbol.
pub fn explore(store: &Store, _root: &Path, qname: &str) -> Result<ExploreResult> {
    let mut stmt = store.conn.prepare(
        "SELECT id, qname, kind, file_path, span_start, signature, doc_comment FROM symbols WHERE qname = ? LIMIT 1"
    )?;
    let mut cursor = stmt.query(params![qname])?;

    if let Some(row) = cursor.next()? {
        let id: i64 = row.get(0)?;
        let symbol = SymbolInfo {
            qname: row.get(1)?,
            kind: row.get(2)?,
            file: row.get(3)?,
            rel_path: row.get(3)?,
            line: row.get::<_, i64>(4)? as usize,
            start_line: row.get::<_, i64>(4)? as usize,
            end_line: row.get::<_, i64>(4)? as usize,
            signature: row.get(5)?,
            doc_comment: row.get(6)?,
            source: String::new(),
        };

        // The indexer writes `calls`. Older graphs can use `call`.
        let call_params = params![id, "calls", "call"];
        let mut stmt = store.conn.prepare(
            "SELECT s.qname, s.file_path, s.span_start
             FROM relations r JOIN symbols s ON r.source_id = s.id
             WHERE r.target_id = ?1 AND r.kind IN (?2, ?3)",
        )?;
        let mut cursor = stmt.query(call_params)?;
        let mut callers = Vec::new();
        while let Some(row) = cursor.next()? {
            callers.push(Caller {
                qname: row.get(0)?,
                file: row.get(1)?,
                line: row.get::<_, i64>(2)? as usize,
                rel_path: row.get(1)?,
                kind: "symbol".to_string(),
            });
        }

        let mut stmt = store.conn.prepare(
            "SELECT s.qname, s.file_path, s.span_start
             FROM relations r JOIN symbols s ON r.target_id = s.id
             WHERE r.source_id = ?1 AND r.kind IN (?2, ?3)",
        )?;
        let mut cursor = stmt.query(call_params)?;
        let mut callees = Vec::new();
        while let Some(row) = cursor.next()? {
            callees.push(Callee {
                qname: row.get(0)?,
                file: row.get(1)?,
                line: row.get::<_, i64>(2)? as usize,
            });
        }

        return Ok(ExploreResult {
            symbol,
            callers,
            callees,
            stale_files: 0,
            precision: best_available(),
        });
    }

    Ok(ExploreResult {
        symbol: SymbolInfo {
            qname: qname.to_string(),
            kind: "unknown".to_string(),
            file: String::new(),
            rel_path: String::new(),
            line: 0,
            start_line: 0,
            end_line: 0,
            signature: None,
            doc_comment: None,
            source: String::new(),
        },
        callers: Vec::new(),
        callees: Vec::new(),
        stale_files: 0,
        precision: best_available(),
    })
}

fn count_transitive(conn: &Connection, start_id: i64, max_depth: usize) -> Result<usize> {
    if max_depth == 0 {
        return Ok(0);
    }

    let mut count = 0;
    let mut current = vec![start_id];
    let mut visited = std::collections::HashSet::new();
    visited.insert(start_id);

    for _ in 0..max_depth {
        let mut next = Vec::new();
        for id in current {
            let mut stmt = conn.prepare("SELECT source_id FROM relations WHERE target_id = ?")?;
            let mut cursor = stmt.query(params![id])?;
            while let Some(row) = cursor.next()? {
                let src: i64 = row.get(0)?;
                if visited.insert(src) {
                    count += 1;
                    next.push(src);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        current = next;
    }

    Ok(count)
}

/// Count vectors in the store.
pub fn vec_count(store: &Store) -> Result<usize> {
    Ok(store.symbol_count()? as usize)
}

/// Hybrid search with report.
pub fn hybrid_search_with_report(
    store: &Store,
    query: &str,
    limit: usize,
) -> Result<HybridSearchReport> {
    let hits = search_symbols(store, query, limit)?;
    Ok(HybridSearchReport {
        hits,
        vectors_scored: 0,
        added_by_proximity: 0,
        truncated: false,
        precision: best_available(),
    })
}

/// Search symbols.
pub fn search_symbols(store: &Store, query: &str, limit: usize) -> Result<Vec<ScoredHit>> {
    let mut hits = Vec::new();
    let mut stmt = store
        .conn
        .prepare("SELECT id, qname FROM symbols WHERE qname LIKE ? LIMIT ?")?;
    let mut cursor = stmt.query(params![format!("%{}%", query), limit as i64])?;
    while let Some(row) = cursor.next()? {
        let id: i64 = row.get(0)?;
        let qname: String = row.get(1)?;
        hits.push(ScoredHit {
            id,
            qname: qname.clone(),
            score: 1.0,
            hit: SymbolInfo {
                qname: qname.clone(),
                kind: "symbol".to_string(),
                file: String::new(),
                rel_path: String::new(),
                line: 0,
                start_line: 0,
                end_line: 0,
                signature: None,
                doc_comment: None,
                source: String::new(),
            },
            symbol_id: id,
            start_line: 0,
            end_line: 0,
            name: qname.clone(),
            kind: "symbol".to_string(),
            signature: None,
            source: String::new(),
            rel_path: String::new(),
            declared: Vec::new(),
            undeclared: Vec::new(),
        });
    }
    Ok(hits)
}

/// Ledger entries.
pub fn ledger(store: &Store) -> Result<Vec<String>> {
    let mut rows = Vec::new();
    let mut stmt = store.conn.prepare("SELECT path FROM files")?;
    let mut cursor = stmt.query(params![])?;
    while let Some(row) = cursor.next()? {
        rows.push(row.get(0)?);
    }
    Ok(rows)
}

/// Dead symbols.
pub fn dead_symbols(
    _store: &Store,
    _min_depth: usize,
    _include_external: bool,
) -> Result<Vec<String>> {
    Ok(Vec::new())
}

/// Unresolved refs.
pub fn unresolved_refs(_store: &Store, _status: &str) -> Result<Vec<String>> {
    Ok(Vec::new())
}

/// Unresolved counts.
pub fn unresolved_counts(_store: &Store) -> Result<Vec<(String, usize)>> {
    Ok(Vec::new())
}

/// Complexity report.
pub fn complexity_report(_store: &Store, _limit: usize) -> Result<Vec<String>> {
    Ok(Vec::new())
}

/// Symbols in files.
pub fn symbols_in_files(_store: &Store, _files: &[String]) -> Result<Vec<ScoredHit>> {
    Ok(Vec::new())
}

/// Service map.
pub fn service_map(_store: &Store) -> Result<Vec<ServiceInfo>> {
    Ok(Vec::new())
}

/// Cross service calls.
pub fn cross_service_calls(_store: &Store) -> Result<Vec<CrossServiceCall>> {
    Ok(Vec::new())
}

/// Environment report.
pub fn env_report(_store: &Store) -> Result<EnvReport> {
    Ok(EnvReport {
        declared: Vec::new(),
        undeclared: Vec::new(),
    })
}

/// Untrusted reach.
pub fn untrusted_reach(store: &Store, _depth: usize) -> Result<MapReport> {
    Ok(MapReport {
        communities: Vec::new(),
        outside: 0,
        truncated: false,
        generation: store.generation()?,
        precision: best_available(),
    })
}

/// Path between two symbols.
pub fn path_between(
    _store: &Store,
    _from: &str,
    _to: &str,
    _direction: Direction,
    _depth: u32,
    _budget: usize,
) -> Result<Option<Vec<String>>> {
    Ok(None)
}

/// Staleness report.
///
/// Compares each file the ledger recorded against the bytes on disk, using the
/// same content hash the indexer stored. A file that was edited, or removed,
/// since the last sync is stale: absence of a notice must mean "verified fresh",
/// never "nobody looked".
pub fn staleness_report(store: &Store, root: &Path, max_checks: usize) -> Result<StalenessReport> {
    let mut stmt = store
        .conn
        .prepare("SELECT path, hash FROM files ORDER BY path")?;
    let ledger: Vec<(String, Option<String>)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);

    let mut stale_files: u64 = 0;
    let mut deleted_files: u64 = 0;
    let mut checked = 0u64;
    for (path, recorded) in &ledger {
        if max_checks > 0 && checked >= max_checks as u64 {
            break;
        }
        checked += 1;
        match std::fs::read(root.join(path)) {
            Ok(bytes) if recorded.as_deref() == Some(blake3::hash(&bytes).to_hex().as_str()) => {}
            Ok(_) => stale_files += 1,
            // A deleted indexed file is stale, but it is a different problem
            // from an edited one: its rows still answer for a file that is gone.
            Err(_) => {
                stale_files += 1;
                deleted_files += 1;
            }
        }
    }

    // A source file that was never indexed is just as much a reason to doubt a
    // miss as a changed one. This uses the same walker as the indexer, so an
    // ignored or hidden file cannot make the count permanently non-zero.
    let indexed: std::collections::HashSet<&str> =
        ledger.iter().map(|(path, _)| path.as_str()).collect();
    let added_files = source_files(root)
        .into_iter()
        .filter(|path| !indexed.contains(path.as_str()))
        .count() as u64;

    Ok(StalenessReport {
        generation: store.generation()?,
        stale_files,
        added_files,
        deleted_files,
        checked,
        is_current: stale_files == 0 && added_files == 0,
        parse_failures: 0,
        oversized_files: 0,
        watcher_pending: 0,
    })
}

/// Resolution health.
pub fn resolution_health(_store: &Store) -> Result<ResolutionHealth> {
    Ok(ResolutionHealth {
        missed: 0,
        ambiguous: 0,
        unresolved_total: 0,
    })
}

/// Foreign vec models.
pub fn foreign_vec_models(_store: &Store) -> Result<Vec<(String, i64)>> {
    Ok(Vec::new())
}

/// Compute clusters with deterministic label propagation over live edges.
///
/// Every symbol starts in its own community and repeatedly adopts the label most
/// common among its neighbours, ties going to the lowest label. Nodes are visited
/// in id order and neighbour labels are counted in a `BTreeMap`, so the same index
/// always produces the same communities — a map an agent can rely on across calls.
/// Symbols with no edge belong to no community and are counted in `outside`.
pub fn compute_clusters(store: &Store, limit: usize) -> Result<MapReport> {
    let limit = limit.clamp(1, 200);

    let mut symbols: Vec<(i64, String)> = Vec::new();
    let mut stmt = store
        .conn
        .prepare("SELECT id, qname FROM symbols ORDER BY id")?;
    let mut cursor = stmt.query(params![])?;
    while let Some(row) = cursor.next()? {
        symbols.push((row.get(0)?, row.get(1)?));
    }
    drop(cursor);
    drop(stmt);

    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); symbols.len()];
    let mut by_id: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    for (position, (id, _)) in symbols.iter().enumerate() {
        by_id.insert(*id, position);
    }

    let mut stmt = store
        .conn
        .prepare("SELECT source_id, target_id FROM relations ORDER BY source_id, target_id")?;
    let mut cursor = stmt.query(params![])?;
    while let Some(row) = cursor.next()? {
        let source: i64 = row.get(0)?;
        let target: i64 = row.get(1)?;
        let (Some(&from), Some(&to)) = (by_id.get(&source), by_id.get(&target)) else {
            continue;
        };
        if from == to {
            continue;
        }
        adjacency[from].push(to);
        adjacency[to].push(from);
    }
    drop(cursor);
    drop(stmt);

    let mut labels: Vec<usize> = (0..symbols.len()).collect();
    for _ in 0..32 {
        let mut changed = false;
        for node in 0..symbols.len() {
            if adjacency[node].is_empty() {
                continue;
            }
            let mut counts: std::collections::BTreeMap<usize, usize> =
                std::collections::BTreeMap::new();
            for neighbour in &adjacency[node] {
                *counts.entry(labels[*neighbour]).or_insert(0) += 1;
            }
            let best = counts
                .into_iter()
                .max_by_key(|(label, count)| (*count, std::cmp::Reverse(*label)))
                .map(|(label, _)| label)
                .unwrap_or(labels[node]);
            if best != labels[node] {
                labels[node] = best;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut by_label: std::collections::BTreeMap<usize, Vec<usize>> =
        std::collections::BTreeMap::new();
    let mut outside = 0usize;
    for (node, label) in labels.iter().enumerate() {
        if adjacency[node].is_empty() {
            outside += 1;
            continue;
        }
        by_label.entry(*label).or_default().push(node);
    }

    let mut communities: Vec<Community> = by_label
        .into_values()
        .map(|members| {
            let members: std::collections::BTreeSet<usize> = members.into_iter().collect();
            let mut internal = 0usize;
            for node in &members {
                for neighbour in &adjacency[*node] {
                    if members.contains(neighbour) {
                        internal += 1;
                    }
                }
            }
            // `internal` counted both directions, so halve it back.
            let internal = internal / 2;
            let size = members.len();
            let possible = size.saturating_mul(size.saturating_sub(1)) / 2;
            let cohesion = if possible == 0 {
                1.0
            } else {
                (internal as f64 / possible as f64).min(1.0)
            };
            let mut ranked: Vec<usize> = members.iter().copied().collect();
            ranked.sort_by_key(|node| (std::cmp::Reverse(adjacency[*node].len()), *node));
            let top_symbols = ranked
                .into_iter()
                .take(5)
                .map(|node| symbols[node].1.clone())
                .collect();
            Community {
                size,
                cohesion,
                top_symbols,
            }
        })
        .collect();

    communities.sort_by(|a, b| {
        b.size
            .cmp(&a.size)
            .then_with(|| a.top_symbols.first().cmp(&b.top_symbols.first()))
    });

    let truncated = communities.len() > limit;
    communities.truncate(limit);

    Ok(MapReport {
        communities,
        outside,
        truncated,
        generation: store.generation()?,
        precision: best_available(),
    })
}

/// Freshness of the index.
pub fn freshness_of(store: &Store, root: &Path, max_checks: usize) -> Option<Freshness> {
    // A cache hint built from a constant zero was a lie: every read looked
    // fresh, including the ones after an edit. Ask the ledger instead.
    staleness_report(store, root, max_checks)
        .ok()
        .map(|report| Freshness {
            report,
            _root: root.to_path_buf(),
            _max_checks: max_checks,
        })
}

/// Freshness result.
pub struct Freshness {
    pub report: StalenessReport,
    _root: PathBuf,
    _max_checks: usize,
}

impl Freshness {
    pub fn notice(&self) -> Option<String> {
        if self.report.stale_files == 0 && self.report.added_files == 0 {
            return None;
        }
        Some(format!(
            "{} indexed file(s) changed and {} source file(s) were added since the last index — run kg_index",
            self.report.stale_files, self.report.added_files
        ))
    }
}

#[cfg(test)]
mod relationship_tests {
    use super::*;

    #[test]
    fn references_and_blast_radius_keep_non_call_edges() {
        let store = open_store(Path::new(":memory:")).unwrap();
        store
            .conn()
            .execute_batch(
                "INSERT INTO symbols (id, qname, kind, file_path, span_start, span_end) VALUES
                    (1, 'charge',   'function', 'shop.rs', 10, 11),
                    (2, 'checkout', 'function', 'shop.rs', 20, 21),
                    (3, 'preview',  'function', 'shop.rs', 30, 31);
                 INSERT INTO relations (source_id, target_id, kind) VALUES
                    (2, 1, 'call'), (3, 1, 'references');",
            )
            .unwrap();

        assert!(references(&store, "missing").unwrap().is_none());
        assert!(references(&store, "preview").unwrap().unwrap().is_empty());
        let refs = references(&store, "charge").unwrap().unwrap();
        let mut names: Vec<_> = refs.iter().map(|r| r.qname.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["checkout", "preview"]);
        let radius = blast_radius(&store, "charge", 1, 10, false).unwrap();
        assert_eq!(radius.direct.len(), 2);
        let limited = blast_radius(&store, "charge", 1, 1, false).unwrap();
        assert_eq!(limited.direct.len(), 1);

        let answer = explore(&store, Path::new(""), "charge").unwrap();
        assert_eq!(answer.callers.len(), 1);
        assert_eq!(answer.callers[0].qname, "checkout");
        assert!(serde_json::to_value(answer).unwrap().get("refs").is_none());
        let preview = explore(&store, Path::new(""), "preview").unwrap();
        assert!(preview.callees.is_empty());
    }
}

#[cfg(test)]
mod unified_collector_tests {
    use super::*;

    #[test]
    fn one_walker_honours_gitignore_hidden_and_skip_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(root.join(".gitignore"), "ignored.rs\n").unwrap();
        std::fs::write(root.join("src/kept.rs"), "fn kept() {}\n").unwrap();
        std::fs::write(root.join("ignored.rs"), "fn ignored() {}\n").unwrap();
        std::fs::write(root.join(".hidden/secret.rs"), "fn secret() {}\n").unwrap();
        std::fs::write(root.join(".dot.rs"), "fn dot() {}\n").unwrap();
        std::fs::write(root.join("node_modules/pkg/lib.rs"), "fn vendored() {}\n").unwrap();
        std::fs::write(root.join("notes.md"), "not source\n").unwrap();

        let files = indexable_files(root);
        assert!(
            files.contains(&"src/kept.rs".to_string()),
            "the real source is present: {files:?}"
        );
        assert!(!files.iter().any(|path| path.contains("ignored.rs")));
        assert!(!files.iter().any(|path| path.contains(".hidden/")));
        assert!(!files.iter().any(|path| path.contains(".dot.rs")));
        assert!(!files.iter().any(|path| path.contains("node_modules/")));
        assert!(
            files.contains(&"notes.md".to_string()),
            "the index reads text of every kind, not just source extensions: {files:?}"
        );
        assert!(
            !source_files(root).iter().any(|path| path == "notes.md"),
            "source_files is only a projection: it still filters by extension"
        );
    }

    #[test]
    fn a_file_update_removes_symbols_and_edges_it_no_longer_has() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let db = root.join("graph.db");
        let mut store = open_store(&db).unwrap();
        let file = "src/a.rs";
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join(file), "fn alpha() {}\nfn beta() { alpha(); }\n").unwrap();
        update_file(&mut store, root, file).unwrap();
        build_relations(&mut store, root).unwrap();
        let before: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM symbols", [], |row| row.get(0))
            .unwrap();
        assert_eq!(before, 2);

        // Same size, changed content: only the declaration that remains may
        // still be in the graph, and its old call edge must be gone.
        std::fs::write(root.join(file), "fn alpha() {}\nfn gamma() { alpha(); }\n").unwrap();
        update_file(&mut store, root, file).unwrap();
        let names: Vec<String> = store
            .conn
            .prepare("SELECT qname FROM symbols ORDER BY qname")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .flatten()
            .collect();
        assert!(
            !names.iter().any(|name| name.contains("beta")),
            "a removed declaration must not keep answering: {names:?}"
        );
        assert!(names.iter().any(|name| name.contains("gamma")));
        let beta_edges: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM relations WHERE source_id IN
                 (SELECT id FROM symbols WHERE qname LIKE '%beta%')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(beta_edges, 0, "edges of a deleted symbol are deleted too");
    }

    #[test]
    fn staleness_report_names_added_and_deleted_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.rs"), "fn alpha() {}\n").unwrap();
        let mut store = open_store(&root.join("graph.db")).unwrap();
        index_full(&mut store, root).unwrap();

        let fresh = staleness_report(&store, root, 0).unwrap();
        assert_eq!(fresh.stale_files, 0);
        assert_eq!(fresh.added_files, 0, "the walker sees its own index");

        std::fs::write(root.join("src/b.rs"), "fn beta() {}\n").unwrap();
        let added = staleness_report(&store, root, 0).unwrap();
        assert_eq!(
            added.added_files, 1,
            "a new source file is not a fresh graph"
        );
        assert!(!added.is_current);

        std::fs::remove_file(root.join("src/a.rs")).unwrap();
        let deleted = staleness_report(&store, root, 0).unwrap();
        assert_eq!(deleted.deleted_files, 1);
        assert!(deleted.stale_files >= 1);
    }

    #[test]
    fn a_full_index_clears_rows_for_files_that_disappeared() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.rs"), "fn alpha() {}\n").unwrap();
        std::fs::write(root.join("src/b.rs"), "fn beta() {}\n").unwrap();
        let mut store = open_store(&root.join("graph.db")).unwrap();
        index_full(&mut store, root).unwrap();
        std::fs::remove_file(root.join("src/b.rs")).unwrap();
        let report = index_full(&mut store, root).unwrap();
        assert!(!report.truncated);
        let files: Vec<String> = store
            .conn
            .prepare("SELECT path FROM files ORDER BY path")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(files, vec!["src/a.rs".to_string()], "{files:?}");
    }

    #[test]
    fn an_astro_file_indexes_its_frontmatter_declarations() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/pages")).unwrap();
        std::fs::write(
            root.join("src/pages/index.astro"),
            "---\nexport interface Props {\n  title?: string;\n}\nexport const pageSize = 24;\nexport async function fetchTitle(): Promise<string> {\n  return \"hi\";\n}\n---\n<h1>{fetchTitle}</h1>\n",
        )
        .unwrap();
        // Unclosed frontmatter: the file is still counted, not a failure.
        std::fs::write(
            root.join("src/pages/broken.astro"),
            "---\nconst broken = 1;\n<div>never closed\n",
        )
        .unwrap();

        assert!(is_source_extension("astro"));
        assert_eq!(
            detect_language(Path::new("index.astro")).as_deref(),
            Some("astro")
        );
        assert!(
            source_files(root)
                .iter()
                .any(|path| path == "src/pages/index.astro"),
            "an .astro component is a source file now, not counted as other"
        );

        let mut store = open_store(&root.join("graph.db")).unwrap();
        let report = index_full(&mut store, root).unwrap();
        assert_eq!(report.files_processed, 2, "both .astro files are read");
        assert!(report.symbols_extracted >= 3);
        let names: Vec<String> = store
            .conn
            .prepare("SELECT qname FROM symbols ORDER BY qname")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .flatten()
            .collect();
        for expected in ["Props", "pageSize", "fetchTitle"] {
            assert!(
                names
                    .iter()
                    .any(|qname| qname.ends_with(&format!("::{expected}"))),
                "frontmatter declaration `{expected}` is indexed: {names:?}"
            );
        }
    }

    #[test]
    fn tsx_and_jsx_files_index_their_declarations() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src/Hero.tsx"),
            "export interface Props { title: string }\nexport function Hero({ title }: Props) { return <h1>{title}</h1>; }\nexport const Badge = () => <span>ok</span>;\nexport enum Tone { Warm, Cool }\n",
        )
        .unwrap();
        std::fs::write(
            root.join("src/Card.jsx"),
            "export default function App() { return <main />; }\nexport const Panel = () => <section />;\n",
        )
        .unwrap();
        std::fs::write(
            root.join("src/util.ts"),
            "export function helper(): number { return 1; }\n",
        )
        .unwrap();

        assert_eq!(
            detect_language(Path::new("Hero.tsx")).as_deref(),
            Some("tsx")
        );
        assert_eq!(
            detect_language(Path::new("Card.jsx")).as_deref(),
            Some("jsx")
        );

        let mut store = open_store(&root.join("graph.db")).unwrap();
        let report = index_full(&mut store, root).unwrap();
        assert_eq!(report.files_processed, 3, "tsx/jsx files are indexed");
        assert!(report.symbols_extracted >= 7);
        let names: Vec<String> = store
            .conn
            .prepare("SELECT qname FROM symbols ORDER BY qname")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .flatten()
            .collect();
        for expected in ["Props", "Hero", "Badge", "Tone", "App", "Panel", "helper"] {
            assert!(
                names
                    .iter()
                    .any(|qname| qname.ends_with(&format!("::{expected}"))),
                "declaration `{expected}` is indexed: {names:?}"
            );
        }
        let languages: Vec<(String, String)> = store
            .conn
            .prepare("SELECT path, language FROM files ORDER BY path")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .flatten()
            .collect();
        assert!(
            languages
                .iter()
                .any(|(path, lang)| path.ends_with("Hero.tsx") && lang == "tsx"),
            "tsx files are labelled tsx: {languages:?}"
        );
    }

    #[test]
    fn call_shape_is_the_shared_lexical_rule() {
        assert!(is_call_shaped("truth_probe(1)", "truth_probe"));
        assert!(is_call_shaped("store::open::<u32>(1)", "open"));
        assert!(!is_call_shaped("fn truth_probe(x: u32)", "truth_probe"));
        assert!(!is_call_shaped(
            "let x = truth_probe, y = 1;",
            "truth_probe"
        ));
    }
}
