//! The code graph — v1, structural, and honest about what it is not.
//!
//! `memnoth-codegraph` (the production graph: tree-sitter parsing, resolved
//! call edges, communities, semantic search) is not published in this repository.
//! This module is the substitute the CLI can actually build today: a
//! deterministic line scanner over the working tree, stored in SQLite beside the
//! workspace (`.memnoth/graph.db`), answering the two questions that need no
//! resolution — *where is this declared* and *who mentions it*.
//!
//! What that buys:
//!
//! * `kg index` is incremental by file (size + mtime), so a re-run after a pull
//!   re-reads only what changed, and a re-run with nothing changed does nothing.
//! * `kg impact` answers `definition` and `reference` rows, with a second hop
//!   available. References are textual: a name that is shadowed by a local
//!   variable is still counted. It is a blast-radius *hint*, not a resolved call
//!   graph, and the output says so.
//! * `kg search` is lexical by construction. There is no embedder in this build,
//!   so a query matches names, never meaning — reported rather than hidden.
//!
//! The storage contract is `store.rs`, extraction is `extract.rs`, and every
//! rendering is `render.rs`. `commands.rs` calls the four public verbs; the TUI
//! and `doctor` call `status`.

pub mod causal;
mod design;
pub mod drift;
mod extract;
pub mod oracle;
pub mod ownership;
pub mod parcel;
pub mod query_ir;
mod render;
pub mod resurrection;
pub mod semdiff;
pub mod shards;
mod store;
pub mod test_impact;
pub mod time_machine;
mod viz;

pub use query_ir::{QueryIrError, QueryOp, SymbolKind, SymbolQuery, SymbolSubject};
pub use semdiff::{
    ChangedField, ChangedSymbol, GraphSnapshot, ImpactDelta, ImpactRef, RefSnapshot,
    SemanticDiffCounts, SemanticDiffReceipt, SkipReason, SkippedSymbol, SymbolIdentity,
    SymbolSnapshot, semantic_diff,
};
pub use viz::{GraphVizReport, IndexUpdate, viz};

pub use render::{
    render_callees, render_callers, render_callpath, render_cycles, render_dead_code, render_def,
    render_deps, render_diff_impact, render_explore, render_hotspots, render_impact, render_index,
    render_outline, render_owners, render_query, render_refs, render_review, render_search,
    render_semdiff, render_status, render_tests_for, render_tree, render_unused_exports,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::Serialize;

use crate::context::AppContext;
use extract::{ExtractedSymbol, KEYWORDS};
use memnoth_codegraph::impact::{RiskInputs, RiskScore};
use memnoth_codegraph::precision::{Precision, capabilities};
use memnoth_search::workspace::read_text_file;
use store::{FileRow, Graph, SymbolRow};

/// The precision an answer from this module may honestly claim.
///
/// `capabilities()` reports what the `memnoth-codegraph` crate compiled in —
/// today tree-sitter is present and an LSP is not, so `best_available()` says
/// `TreeSitter`. None of the verbs here call that parser or a language server:
/// they read the SQLite graph produced by `extract::extract`, a regex/lexical
/// scanner (see the module docs). No real parse resolved those edges, so the
/// truthful tier is `lexical` even when a stronger backend is compiled in.
///
/// Taking the weakest of the scanner's tier and the build's capability keeps the
/// invariant in one place: a stamp can never outrun the probe, and a lexical
/// answer can never be presented as `tree-sitter` or `lsp`.
fn kg_precision() -> Precision {
    Precision::Lexical.weakest(capabilities().best())
}

/// Files larger than this are counted but not parsed.
///
/// A megabyte of source is a generated file (a lockfile-shaped module, a bundled
/// bundle); scanning it costs more than the symbols it would contribute, and its
/// "references" would be to names the project does not own.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Hard cap on stored mentions. Reached only on very large trees; the index says
/// so rather than silently truncating.
pub(crate) const MAX_REFS: usize = 500_000;

/// Names shorter than this are declarations but not indexed as references.
///
/// `id`, `db`, `io` and `to` appear in every file; storing each mention would
/// bury the interesting rows and make `impact` useless for anything whose name
/// is short.
const MIN_REF_NAME_LEN: usize = 3;

/// Indexed rows one `status` call compares before reporting a bounded count.
const MAX_STALENESS_STATS: usize = 4000;

/// References returned by one `explore` call before it truncates.
const MAX_EXPLORE_REFS: usize = 50;

/// References returned by one `impact` call before it truncates.
const MAX_IMPACT_REFS: usize = 500;

/// References added by each additional hop.
const MAX_IMPACT_DEPTH_REFS: usize = 400;

/// Maximum hop count accepted by `kg impact`.
const MAX_IMPACT_DEPTH: u32 = 8;

/// Total extra rows the hop walk may add before it stops.
const MAX_IMPACT_TRANSITIVE: usize = 2_000;

/// Maximum ranked name matches returned from storage.
const MAX_SEARCH_SCAN: usize = 5_000;

/// Mention paths inspected for the test list.
const MAX_TEST_REFS: usize = 2_000;

// Build and cache directories are owned by the one walker in
// `memnoth-codegraph`; the CLI used to keep a second list here, and the two
// could disagree about whether a file existed. See `should_skip`.

/// Files and symbols per language.
#[derive(Debug, Clone, Serialize)]
pub struct LanguageCount {
    /// Language label (`rust`, `typescript`, …).
    pub language: String,
    /// Files of that language.
    pub files: usize,
    /// Declarations found in them.
    pub symbols: usize,
}

/// What one index run did.
#[derive(Debug, Clone, Serialize)]
pub struct IndexReport {
    /// Workspace that was indexed.
    pub root: String,
    /// Files in the graph after the run.
    pub files: usize,
    /// Declarations in the graph after the run.
    pub symbols: usize,
    /// Stored mentions after the run.
    pub references: usize,
    /// Per-language totals.
    pub languages: Vec<LanguageCount>,
    /// Wall-clock time for this run.
    pub elapsed_ms: u64,
    /// Whether the graph was rebuilt from scratch.
    pub full: bool,
    /// Whether embeddings were built. Always false in this build.
    pub embedded: bool,
    /// When the graph was written (ms since epoch).
    pub built_at_ms: i64,
    /// Source files excluded because they exceed the size cap.
    pub skipped_oversized_files: usize,
    /// Paths of the excluded oversized files.
    pub skipped_oversized: Vec<String>,
    /// Whether the index is incomplete (reference cap reached or files skipped).
    pub truncated: bool,
}

/// The graph as it stands, without changing it.
#[derive(Debug, Clone, Serialize)]
pub struct IndexStatus {
    /// Whether a graph this build understands exists.
    pub indexed: bool,
    /// Workspace this status was asked about.
    pub workspace: String,
    /// Workspace the graph was built from.
    pub root: String,
    /// Graph file.
    pub path: String,
    /// Files in the graph.
    pub files: usize,
    /// Declarations in the graph.
    pub symbols: usize,
    /// Stored mentions.
    pub references: usize,
    /// When it was written (ms since epoch).
    pub built_at_ms: i64,
    /// Files that changed, appeared or disappeared since the index.
    pub stale_files: usize,
    /// Whether the staleness sweep stopped at its cap, the reference pass hit
    /// its limit, or source files were skipped for size. A partial graph must
    /// say it is partial.
    pub truncated: bool,
    /// Source files excluded because they exceed the size cap.
    pub skipped_oversized_files: usize,
    /// Paths of the excluded oversized files.
    pub skipped_oversized: Vec<String>,
    /// Whether the graph was built from a different root than this workspace.
    /// Its relative paths then describe another tree, so a miss says nothing.
    pub wrong_root: bool,
    /// Per-language totals.
    pub languages: Vec<LanguageCount>,
    /// Embedding model, when one was used. `None` in this build.
    pub embed_model: Option<String>,
}

/// One place a symbol is defined or mentioned.
#[derive(Debug, Clone, Serialize)]
pub struct ImpactHit {
    /// Workspace-relative path.
    pub path: String,
    /// 1-based line.
    pub line: usize,
    /// `definition`, `call`, `reference` or `caller`.
    ///
    /// `call` and `reference` are the same relationship seen at different
    /// confidence: a mention whose source line reads as `name(…)` is what a
    /// person means by "this calls that", and everything else (a type position,
    /// a re-export, prose in a doc comment) is an incidental mention. The test
    /// is lexical — see [`is_call_shaped`] — so `call` is evidence of a call
    /// site, not proof of a resolved edge.
    pub kind: String,
    /// The source line, trimmed, or a description when it could not be read.
    pub context: String,
    /// Whether this row's source line is call-shaped.
    ///
    /// Kept beside `kind` because a caller wants to *filter* on it without
    /// string-matching a label: `kind` is presentation, this is the fact.
    pub call_shaped: bool,
}

/// What depends on a symbol.
#[derive(Debug, Clone, Serialize)]
pub struct ImpactReport {
    /// The name that was asked for.
    pub symbol: String,
    /// Whether any declaration matched it.
    pub resolved: bool,
    /// How the edges behind this answer were produced.
    pub precision: Precision,
    /// Declarations for the resolved name(s).
    pub definitions: Vec<ImpactHit>,
    /// Mentions outside the declaration line.
    pub references: Vec<ImpactHit>,
    /// Of `references`, the ones that name this symbol directly. The rest are
    /// the optional second hop, which is a much weaker claim and is counted
    /// apart so a 2-reference symbol cannot read as 380.
    pub references_direct: usize,
    /// Of `references`, the ones reached through a symbol declared in a file
    /// that mentions this one (`0` at `--depth 1`).
    pub references_transitive: usize,
    /// Distinct files involved (definitions + references).
    pub files: usize,
    /// Referencing files that look like tests.
    pub tests: Vec<String>,
    /// Whether the reference list hit its cap.
    pub truncated: bool,
    /// `fan_in × churn(90d) × (1 − coverage)`, with every input beside it.
    ///
    /// `None` when git cannot count the churn (no repository, no git): a score
    /// with a guessed input would be a number nobody could check.
    pub risk: Option<RiskScore>,
}

/// One symbol match.
#[derive(Debug, Clone, Serialize)]
pub struct SymbolHit {
    /// Declared name.
    pub name: String,
    /// Declaration kind.
    pub kind: String,
    /// Defining file.
    pub path: String,
    /// Declaration line.
    pub line: usize,
    /// Enclosing declaration, when known.
    pub container: Option<String>,
}

/// Explore result: definition, snippet, refs, callers, callees.
#[derive(Debug, Clone, Serialize)]
pub struct ExploreReport {
    /// The symbol name.
    pub symbol: String,
    /// Whether a declaration was found.
    pub resolved: bool,
    /// Definition with snippet.
    pub definition: Option<ExploreDefinition>,
    /// Every definition of the name, in path/line order.
    pub definitions: Vec<ExploreDefinition>,
    /// References to the symbol.
    pub references: Vec<ImpactHit>,
    /// Callers (functions that call this symbol).
    pub callers: Vec<ImpactHit>,
    /// Callees (functions this symbol calls).
    pub callees: Vec<ImpactHit>,
    /// Whether any list was truncated.
    pub truncated: bool,
}

/// A definition with surrounding context.
#[derive(Debug, Clone, Serialize)]
pub struct ExploreDefinition {
    /// Workspace-relative path.
    pub path: String,
    /// 1-based line.
    pub line: usize,
    /// Declaration kind.
    pub kind: String,
    /// Surrounding lines (snippet).
    pub snippet: Vec<String>,
    /// Enclosing declaration.
    pub container: Option<String>,
}

/// Refs report.
#[derive(Debug, Clone, Serialize)]
pub struct RefsReport {
    /// The symbol name.
    pub symbol: String,
    /// Whether any declaration matched.
    pub resolved: bool,
    /// References.
    pub references: Vec<ImpactHit>,
    /// Whether truncated.
    pub truncated: bool,
}

/// Callers report.
#[derive(Debug, Clone, Serialize)]
pub struct CallersReport {
    /// The symbol name.
    pub symbol: String,
    /// Whether any declaration matched.
    pub resolved: bool,
    /// Callers.
    pub callers: Vec<ImpactHit>,
    /// Whether truncated.
    pub truncated: bool,
}

/// Callees report.
#[derive(Debug, Clone, Serialize)]
pub struct CalleesReport {
    /// The symbol name.
    pub symbol: String,
    /// Whether any declaration matched.
    pub resolved: bool,
    /// Callees.
    pub callees: Vec<ImpactHit>,
    /// Whether truncated.
    pub truncated: bool,
}

/// Def report.
#[derive(Debug, Clone, Serialize)]
pub struct DefReport {
    /// The symbol name.
    pub symbol: String,
    /// Whether a declaration was found.
    pub resolved: bool,
    /// Definition with snippet (the first of `definitions`).
    pub definition: Option<ExploreDefinition>,
    /// Every definition of the name, in path/line order.
    pub definitions: Vec<ExploreDefinition>,
}

/// Diff-impact report.
#[derive(Debug, Clone, Serialize)]
pub struct DiffImpactReport {
    /// Whether staged changes.
    pub staged: bool,
    /// Changed symbols with impact.
    pub changes: Vec<DiffImpactChange>,
    /// Total references to changed symbols.
    pub total_references: usize,
}

/// One changed symbol's impact.
#[derive(Debug, Clone, Serialize)]
pub struct DiffImpactChange {
    /// Symbol name.
    pub symbol: String,
    /// Change type: added, modified, removed.
    pub change_type: String,
    /// File path.
    pub path: String,
    /// Line number.
    pub line: usize,
    /// References to this symbol.
    pub references: Vec<ImpactHit>,
}
/// Shortest call path between two symbols.
#[derive(Debug, Clone, Serialize)]
pub struct CallpathReport {
    /// The symbol the path starts at.
    pub from: String,
    /// The symbol the path should reach.
    pub to: String,
    /// Whether a path was found. False when either name does not resolve.
    pub resolved: bool,
    /// The symbols along the path, in order.
    pub path: Vec<CallpathNode>,
    /// Edges between the first and last node.
    pub hops: usize,
}

/// One node in the call path.
#[derive(Debug, Clone, Serialize)]
pub struct CallpathNode {
    /// Symbol name at this hop.
    pub symbol: String,
    /// Declaration kind, or empty when the name was only mentioned.
    pub kind: String,
    /// File declaring it.
    pub file: String,
    /// Line of the declaration.
    pub line: usize,
}

/// Structural outline of a file.
#[derive(Debug, Clone, Serialize)]
pub struct OutlineReport {
    pub file: String,
    pub language: String,
    pub symbols: Vec<OutlineSymbol>,
}

/// One symbol in an outline.
#[derive(Debug, Clone, Serialize)]
pub struct OutlineSymbol {
    pub name: String,
    pub kind: String,
    pub line: usize,
    pub end_line: usize,
    pub container: Option<String>,
    pub children: Vec<OutlineSymbol>,
}

/// Symbol tree for a directory.
#[derive(Debug, Clone, Serialize)]
pub struct TreeReport {
    pub dir: String,
    pub entries: Vec<TreeEntry>,
}

/// One entry in the symbol tree.
#[derive(Debug, Clone, Serialize)]
pub struct TreeEntry {
    pub path: String,
    pub language: String,
    pub symbols: Vec<TreeSymbol>,
}

/// One symbol in the tree view.
#[derive(Debug, Clone, Serialize)]
pub struct TreeSymbol {
    pub name: String,
    pub kind: String,
    pub line: usize,
    pub container: Option<String>,
}

/// Graph-aware diff review.
#[derive(Debug, Clone, Serialize)]
pub struct ReviewReport {
    pub staged: bool,
    /// The revision the review was taken against, when one was named.
    ///
    /// Carried because the numbers below it only mean something next to the
    /// question that produced them: "12 files" is a different claim under
    /// `--base main` than it is for the working tree. `null` when no revision
    /// was named, like every other optional field in this report.
    pub base: Option<String>,
    pub changes: Vec<ReviewChange>,
    pub summary: ReviewSummary,
}

/// Summary of review.
#[derive(Debug, Clone, Serialize)]
pub struct ReviewSummary {
    pub files_changed: usize,
    pub symbols_changed: usize,
    pub references_affected: usize,
    pub test_coverage_delta: i32,
}

/// One change in the review.
#[derive(Debug, Clone, Serialize)]
pub struct ReviewChange {
    pub file: String,
    pub change_type: String,
    pub symbols: Vec<ReviewSymbol>,
    pub impacted_tests: Vec<String>,
}

/// Symbol change in review.
#[derive(Debug, Clone, Serialize)]
pub struct ReviewSymbol {
    pub name: String,
    pub kind: String,
    pub line: usize,
    /// Mentions of this symbol outside its declaration line.
    pub references: usize,
}

/// Tests that cover a symbol.
#[derive(Debug, Clone, Serialize)]
pub struct TestsForReport {
    /// The name that was asked for.
    pub symbol: String,
    /// Whether any declaration matched it.
    pub resolved: bool,
    /// How the edges behind this answer were produced.
    pub precision: Precision,
    /// Tests that mention the symbol.
    pub tests: Vec<TestCoverage>,
    /// How many test files were found.
    pub total_coverage: usize,
    /// Whether the reference index was truncated, so the list is a lower bound.
    pub truncated: bool,
}

/// One test covering the symbol.
#[derive(Debug, Clone, Serialize)]
pub struct TestCoverage {
    pub path: String,
    pub line: usize,
    pub test_name: String,
    pub coverage_type: String,
}

/// CODEOWNERS + git blame for a path.
#[derive(Debug, Clone, Serialize)]
pub struct OwnersReport {
    pub path: String,
    pub codeowners: Vec<CodeownerEntry>,
    pub blame: Vec<BlameEntry>,
}

/// One CODEOWNERS entry.
#[derive(Debug, Clone, Serialize)]
pub struct CodeownerEntry {
    pub pattern: String,
    pub owners: Vec<String>,
}

/// One git blame entry.
#[derive(Debug, Clone, Serialize)]
pub struct BlameEntry {
    pub line: usize,
    pub author: String,
    pub commit: String,
    pub date: String,
    pub content: String,
}

/// Unreferenced exports (dead code).
#[derive(Debug, Clone, Serialize)]
pub struct DeadCodeReport {
    pub exports: Vec<DeadExport>,
    pub total: usize,
    /// Whether the reference index was truncated, so "dead" cannot be decided.
    pub truncated: bool,
}

/// One unreferenced export.
#[derive(Debug, Clone, Serialize)]
pub struct DeadExport {
    pub name: String,
    pub kind: String,
    pub file: String,
    pub line: usize,
    pub is_public: bool,
}

/// Import cycles.
#[derive(Debug, Clone, Serialize)]
pub struct CyclesReport {
    pub cycles: Vec<ImportCycle>,
    pub total: usize,
}

/// One import cycle.
#[derive(Debug, Clone, Serialize)]
pub struct ImportCycle {
    pub files: Vec<String>,
    pub length: usize,
}

/// Churn × complexity hotspots.
#[derive(Debug, Clone, Serialize)]
pub struct HotspotsReport {
    pub hotspots: Vec<Hotspot>,
    pub total: usize,
}

/// One hotspot.
#[derive(Debug, Clone, Serialize)]
pub struct Hotspot {
    pub file: String,
    pub churn: usize,
    pub complexity: usize,
    pub score: f64,
    pub symbols: Vec<String>,
}

/// Unused public exports (API hygiene).
#[derive(Debug, Clone, Serialize)]
pub struct UnusedExportsReport {
    pub exports: Vec<UnusedExport>,
    pub total: usize,
}

/// One unused export.
#[derive(Debug, Clone, Serialize)]
pub struct UnusedExport {
    pub name: String,
    pub kind: String,
    pub file: String,
    pub line: usize,
    pub visibility: String,
}

/// Import graph for a file.
#[derive(Debug, Clone, Serialize)]
pub struct DepsReport {
    pub file: String,
    pub imports: Vec<ImportEdge>,
    pub imported_by: Vec<ImportEdge>,
}

/// One import edge.
#[derive(Debug, Clone, Serialize)]
pub struct ImportEdge {
    pub from: String,
    pub to: String,
    pub kind: String,
    pub line: usize,
}

/// Graph DSL query result.
#[derive(Debug, Clone, Serialize)]
pub struct QueryReport {
    pub expr: String,
    pub results: Vec<QueryResult>,
    pub count: usize,
}

/// One query result.
#[derive(Debug, Clone, Serialize)]
pub struct QueryResult {
    pub symbol: String,
    pub kind: String,
    pub file: String,
    pub line: usize,
    pub metadata: serde_json::Value,
}

/// A file the walker kept, with its text already read.
struct SourceFile {
    relative: String,
    language: &'static str,
    bytes: i64,
    mtime_ms: i64,
    /// Where to read it from, when a decision says the text is needed.
    path: PathBuf,
}

/// `memnoth kg index`.
pub fn index(
    ctx: &AppContext,
    full: bool,
    no_embed: bool,
    progress: &mut dyn FnMut(&str),
) -> Result<IndexReport> {
    index_at(&ctx.root, &ctx.graph_path, full, no_embed, progress)
}

/// Index `root` into the graph at `graph_path`.
///
/// The workspace verb and the semdiff snapshots share this body: a snapshot
/// is the same walk, extraction and store writes over a different root, so
/// there is no second indexer for a revision's tree to drift from.
fn index_at(
    root: &Path,
    graph_path: &Path,
    full: bool,
    no_embed: bool,
    progress: &mut dyn FnMut(&str),
) -> Result<IndexReport> {
    let started = Instant::now();
    let root_label = root_label(root);
    let now = memnoth_engine::now_ms();

    progress(&format!("walking {}", root.display()));
    let (files, skipped_oversized) = walk(root);
    progress(&format!(
        "walked {} file(s) in {:.2}s",
        files.len(),
        started.elapsed().as_secs_f64()
    ));
    if !skipped_oversized.is_empty() {
        progress(&format!(
            "skipped {} source file(s) over {} bytes: {}",
            skipped_oversized.len(),
            MAX_FILE_BYTES,
            skipped_oversized.join(", ")
        ));
    }
    let mut phase = Instant::now();

    // Detect an unusable existing graph *before* opening it for writing: opening
    // initialises the schema, which would otherwise erase the evidence that the
    // file was written by a different shape.
    let rebuild = full
        || preflight(graph_path).is_none_or(|(version, root)| {
            version != store::SCHEMA_VERSION || root.as_deref() != Some(root_label.as_str())
        });

    if graph_path.starts_with(crate::context::project_state_dir(root)) {
        crate::context::ensure_graph_ignored(root);
    }
    let mut graph = Graph::open(graph_path)?;
    if rebuild {
        graph.clear()?;
    }

    let existing: HashMap<String, FileRow> = graph
        .existing_files()?
        .into_iter()
        .map(|row| (row.path.clone(), row))
        .collect();
    let current: BTreeSet<String> = files.iter().map(|file| file.relative.clone()).collect();
    let deleted: Vec<String> = existing
        .keys()
        .filter(|path| !current.contains(*path))
        .cloned()
        .collect();
    let changed: Vec<&SourceFile> = files
        .iter()
        .filter(|file| match existing.get(&file.relative) {
            Some(row) => row.bytes != file.bytes || row.mtime_ms != file.mtime_ms,
            None => true,
        })
        .collect();

    // Nothing changed and nothing is missing: a re-run is not a rebuild. The
    // build time still moves, because "when was this last verified" is a
    // different fact from "when did the content last change".
    if !rebuild && changed.is_empty() && deleted.is_empty() && existing.len() == files.len() {
        graph.set_meta("built_at_ms", &now.to_string())?;
        design::upsert(&graph, root)?;
        graph.rebuild_calls()?;
        progress("no changes: the graph is already current");
        let counts = graph.counts()?;
        let refs_truncated = graph.refs_truncated()?;
        return Ok(IndexReport {
            root: root_label,
            files: counts.files,
            symbols: counts.symbols,
            references: counts.references,
            languages: graph.language_counts()?,
            elapsed_ms: started.elapsed().as_millis() as u64,
            full: false,
            embedded: false,
            built_at_ms: now,
            skipped_oversized_files: skipped_oversized.len(),
            truncated: refs_truncated || !skipped_oversized.is_empty(),
            skipped_oversized,
        });
    }

    if !no_embed {
        progress("embeddings are not built by this build; search stays lexical");
    }
    progress(&format!(
        "extracting symbols from {} changed file(s)",
        changed.len()
    ));
    let mut extracted: HashMap<String, Vec<ExtractedSymbol>> = HashMap::new();
    let mut texts: HashMap<String, String> = HashMap::new();
    for (index, file) in changed.iter().enumerate() {
        // One honest count per file, throttled so a monorepo does not flood a
        // live host's channel with a line per file.
        if index % 8 == 0 || index + 1 == changed.len() {
            progress(&format!("extracting {}/{}", index + 1, changed.len()));
        }
        // A file that is not valid UTF-8 is skipped exactly as the old eager
        // read skipped it: it simply never becomes a row.
        let Some(text) = read_text_file(&file.path) else {
            continue;
        };
        extracted.insert(
            file.relative.clone(),
            extract::extract(file.language, &text),
        );
        texts.insert(file.relative.clone(), text);
    }

    progress(&format!(
        "parsed {} file(s) in {:.2}s",
        extracted.len(),
        phase.elapsed().as_secs_f64()
    ));
    phase = Instant::now();

    // A symbol that did not exist before may be mentioned by a file whose bytes
    // did not change, so the reference scan has to run over everything in that
    // case. A removal cannot create a new mention — a stale row for a name that
    // no longer resolves is harmless and disappears on the next full run.
    let existing_names = graph.symbol_names()?;
    let introduced: BTreeSet<String> = extracted
        .values()
        .flatten()
        .map(|symbol| symbol.name.clone())
        .collect();
    let added_names: Vec<String> = introduced.difference(&existing_names).cloned().collect();
    if !rebuild && !added_names.is_empty() {
        for file in &files {
            if extracted.contains_key(&file.relative) {
                continue;
            }
            let Some(text) = read_text_file(&file.path) else {
                continue;
            };
            // An unchanged file can only carry a mention of a name this run
            // introduced if it already spelled that word. Skipping the rest is
            // what keeps a one-symbol edit from re-parsing a monorepo.
            if !added_names.iter().any(|name| text.contains(name.as_str())) {
                continue;
            }
            extracted.insert(
                file.relative.clone(),
                extract::extract(file.language, &text),
            );
            texts.insert(file.relative.clone(), text);
        }
    }

    let mut names: HashSet<String> = existing_names.into_iter().collect();
    names.extend(
        extracted
            .values()
            .flatten()
            .map(|symbol| symbol.name.clone()),
    );

    progress("finding references");
    graph.transaction(|graph| {
        for path in &deleted {
            graph.delete_file(path)?;
        }

        for file in &files {
            let Some(symbols) = extracted.get(&file.relative) else {
                continue;
            };
            // Replacing a file means replacing everything derived from it, so the
            // three tables cannot disagree about a path.
            graph.delete_file(&file.relative)?;
            graph.upsert_file(
                &file.relative,
                file.language,
                file.bytes,
                file.mtime_ms,
                symbols.len() as i64,
            )?;
            graph.insert_symbols(&file.relative, symbols)?;
        }

        // Files outside the rescan keep their references. Count those rows
        // against the same graph-wide budget as the replacement rows.
        let mut references_written = graph.counts()?.references;
        let mut truncated = false;
        for (index, file) in files.iter().enumerate() {
            // The mention scan is the longest phase on a large tree, so it
            // reports a count too. Throttled for the same reason.
            if index % 64 == 0 || index + 1 == files.len() {
                progress(&format!("indexing mentions {}/{}", index + 1, files.len()));
            }
            // Mentions are evidence only from files whose declarations this build
            // can read. Markdown prose, CSS selectors, JSON schemas and lockfiles
            // were producing a third of the reference table on a normal frontend
            // repo, and every one of them surfaced as an `impact` row for a word
            // that merely appeared in a document.
            if !extract::has_scanner(file.language) || is_generated(&file.relative) {
                continue;
            }
            // Only the files replaced above need new rows. An unchanged file
            // that mentions no new names has no replacement text or symbols.
            let Some(symbols) = extracted.get(&file.relative) else {
                continue;
            };
            if references_written >= MAX_REFS {
                truncated = true;
                break;
            }
            let text = &texts[&file.relative];
            let budget = MAX_REFS - references_written;
            let refs = scan_refs(text, symbols, &names, budget);
            if refs.len() >= budget {
                truncated = true;
            }
            references_written += refs.len();
            graph.insert_refs(&file.relative, &refs)?;
        }

        design::upsert(graph, root)?;
        graph.rebuild_calls()?;
        graph.set_meta("root", &root_label)?;
        graph.set_meta("built_at_ms", &now.to_string())?;
        graph.set_meta("refs_truncated", if truncated { "1" } else { "0" })?;
        graph.set_meta(
            "skipped_oversized",
            &serde_json::to_string(&skipped_oversized).unwrap_or_else(|_| "[]".to_string()),
        )?;
        Ok(())
    })?;

    progress(&format!(
        "wrote the graph in {:.2}s",
        phase.elapsed().as_secs_f64()
    ));
    let counts = graph.counts()?;
    Ok(IndexReport {
        root: root_label,
        files: counts.files,
        symbols: counts.symbols,
        references: counts.references,
        languages: graph.language_counts()?,
        elapsed_ms: started.elapsed().as_millis() as u64,
        full: rebuild,
        embedded: false,
        built_at_ms: now,
        skipped_oversized_files: skipped_oversized.len(),
        truncated: graph.refs_truncated()? || !skipped_oversized.is_empty(),
        skipped_oversized,
    })
}

/// `memnoth kg semdiff <base> <head>` — structural diff of two git revisions.
///
/// Each revision is snapped the way `kg index` snaps the working tree:
/// checked out into a temporary detached worktree, indexed fresh into a
/// scratch graph, then removed. The two scratch graphs are read through
/// [`semdiff::semantic_diff_graphs`], so the receipt is the slice-1 core's
/// answer over two real indexes — never over the workspace graph, which
/// describes the working tree at whatever revision is checked out. A
/// revision that does not resolve is an error naming it, not an empty side.
/// Compact excerpt of graph records touching a set of changed paths.
///
/// Used by `mn context diff`: symbols declared in the changed files, call
/// edges with either end there, and references recorded in those files. Read
/// only; returns `graph_available: false` (with a reason) when no usable graph
/// exists instead of failing the whole diff.
#[derive(Debug, Clone, Serialize)]
pub struct ChangeSymbol {
    pub name: String,
    pub kind: String,
    pub path: String,
    pub line: usize,
    pub end_line: usize,
    pub container: Option<String>,
    pub exported: bool,
    pub citation: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChangeCallEdge {
    pub caller: String,
    pub caller_path: String,
    pub caller_line: usize,
    pub callee: String,
    pub callee_path: String,
    pub callee_line: usize,
    pub line: usize,
    pub citation: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChangeReference {
    pub name: String,
    pub path: String,
    pub line: usize,
    pub container: Option<String>,
    pub citation: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChangeExcerpt {
    pub graph_available: bool,
    pub reason: Option<String>,
    pub symbols: Vec<ChangeSymbol>,
    pub call_edges: Vec<ChangeCallEdge>,
    pub references: Vec<ChangeReference>,
    pub truncated: bool,
}

/// Graph excerpt for `mn context diff` over `paths` (workspace-relative).
pub fn change_excerpt(ctx: &AppContext, paths: &[String], limit: usize) -> ChangeExcerpt {
    let limit = limit.clamp(1, 1000);
    let empty = |reason: Option<String>| ChangeExcerpt {
        graph_available: false,
        reason,
        symbols: Vec::new(),
        call_edges: Vec::new(),
        references: Vec::new(),
        truncated: false,
    };
    if !ctx.graph_path.is_file() {
        return empty(Some(format!(
            "no code graph at {}; run `memnoth kg index` first",
            ctx.graph_path.display()
        )));
    }
    let graph = match Graph::open_readonly(&ctx.graph_path) {
        Ok(graph) if graph.schema_present() => graph,
        Ok(_) => {
            return empty(Some(
                "the graph was written by a different version; run `memnoth kg index --full`"
                    .to_string(),
            ));
        }
        Err(error) => return empty(Some(error.to_string())),
    };
    if paths.is_empty() {
        return ChangeExcerpt {
            graph_available: true,
            reason: None,
            symbols: Vec::new(),
            call_edges: Vec::new(),
            references: Vec::new(),
            truncated: false,
        };
    }
    let symbols = graph.symbols_in_paths(paths).unwrap_or_default();
    let refs = graph.refs_in_paths(paths, limit).unwrap_or_default();
    let calls = graph.call_edges_in_paths(paths, limit).unwrap_or_default();
    let mut truncated = symbols.len() > limit || refs.len() >= limit || calls.len() >= limit;
    let symbols: Vec<ChangeSymbol> = symbols
        .into_iter()
        .take(limit)
        .map(|row| ChangeSymbol {
            citation: format!("code://{}#L{}", row.path, row.line),
            name: row.name,
            kind: row.kind,
            path: row.path,
            line: row.line,
            end_line: row.end_line,
            container: row.container,
            exported: row.exported,
        })
        .collect();
    if symbols.len() < limit && (refs.len() >= limit || calls.len() >= limit) {
        truncated = true;
    }
    let call_edges = calls
        .into_iter()
        .map(|row| ChangeCallEdge {
            citation: format!("code://{}#L{}", row.caller_path, row.line),
            caller: row.caller_name,
            caller_path: row.caller_path,
            caller_line: row.caller_line,
            callee: row.callee_name,
            callee_path: row.callee_path,
            callee_line: row.callee_line,
            line: row.line,
        })
        .collect();
    let references = refs
        .into_iter()
        .map(|row| ChangeReference {
            citation: format!("code://{}#L{}", row.path, row.line),
            name: row.name,
            path: row.path,
            line: row.line,
            container: row.container,
        })
        .collect();
    ChangeExcerpt {
        graph_available: true,
        reason: None,
        symbols,
        call_edges,
        references,
        truncated,
    }
}

pub fn semantic_diff_refs(ctx: &AppContext, base: &str, head: &str) -> Result<SemanticDiffReceipt> {
    let repo_root = git_toplevel(&ctx.root)?;
    let base_oid = resolve_revision(&repo_root, base)?;
    let head_oid = resolve_revision(&repo_root, head)?;

    let base_scratch = ScratchDir::new("base")?;
    let base_graph_path =
        snapshot_graph_at_revision(&repo_root, base, &base_oid, &base_scratch.path)?;
    let head_scratch = ScratchDir::new("head")?;
    let head_graph_path =
        snapshot_graph_at_revision(&repo_root, head, &head_oid, &head_scratch.path)?;

    let base_graph = Graph::open_readonly(&base_graph_path)?;
    let head_graph = Graph::open_readonly(&head_graph_path)?;
    semdiff::semantic_diff_graphs(&base_graph, &head_graph, base.trim(), head.trim())
}

/// The repository root containing `root`, or an error naming the fix.
///
/// Semdiff snapshots revisions, so the tree it indexes is the whole
/// repository at that revision: paths in the receipt are
/// repository-relative even when the verb runs from a subdirectory.
fn git_toplevel(root: &Path) -> Result<PathBuf> {
    let output = git_output(root, &["rev-parse", "--show-toplevel"])?;
    let top = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.status.success() || top.is_empty() {
        bail!(
            "not a git repository: {} — `kg semdiff` snapshots two git revisions",
            root.display()
        );
    }
    Ok(PathBuf::from(top))
}

/// Resolve a revision spelling to the commit it names.
///
/// Accepted spellings are whatever git resolves to one commit (a branch, a
/// tag, a sha, `main~2`, …). A spelling that resolves to nothing — or that
/// cannot be one revision — is refused by name.
fn resolve_revision(repo_root: &Path, revision: &str) -> Result<String> {
    let rev = revision.trim();
    if rev.is_empty()
        || rev.starts_with('-')
        || rev.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        bail!(
            "invalid revision {revision:?}: pass one git revision, such as a branch, a tag, or a sha"
        );
    }
    let spec = format!("{rev}^{{commit}}");
    let output = git_output(repo_root, &["rev-parse", "--verify", "--quiet", &spec])?;
    let oid = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.status.success() || oid.is_empty() {
        bail!(
            "unknown revision {rev:?} in {}: semdiff needs revisions that resolve to commits (a branch, a tag, or a sha)",
            repo_root.display()
        );
    }
    Ok(oid)
}

/// Index one commit into a scratch graph: detached worktree, fresh index, removal.
///
/// The worktree detaches at the resolved oid rather than the name as typed,
/// so a branch already checked out somewhere still snapshots; the typed
/// name survives only as the receipt's label.
fn snapshot_graph_at_revision(
    repo_root: &Path,
    revision: &str,
    oid: &str,
    scratch: &Path,
) -> Result<PathBuf> {
    let tree = scratch.join("tree");
    let graph_path = scratch.join("graph.db");
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .arg("worktree")
        .arg("add")
        .arg("--detach")
        .arg(&tree)
        .arg(oid)
        .output()
        .context("running git worktree add")?;
    if !output.status.success() {
        bail!(
            "cannot snapshot revision {revision:?} ({oid}): {}",
            git_stderr_first_line(&output)
        );
    }
    // The guard's drop removes the temporary checkout, on the error path too.
    let worktree = RefWorktree {
        repo_root: repo_root.to_path_buf(),
        tree: tree.clone(),
    };
    let mut silent = |_line: &str| {};
    let indexed = index_at(&worktree.tree, &graph_path, true, true, &mut silent);
    drop(worktree);
    indexed?;
    Ok(graph_path)
}

fn git_output(root: &Path, args: &[&str]) -> Result<std::process::Output> {
    std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .with_context(|| format!("running git in {}", root.display()))
}

/// The first meaningful line of a failed git command's stderr.
fn git_stderr_first_line(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("git failed")
        .to_string()
}

/// A temporary worktree checkout, removed from the repository on drop.
struct RefWorktree {
    repo_root: PathBuf,
    tree: PathBuf,
}

impl Drop for RefWorktree {
    fn drop(&mut self) {
        let _ = std::process::Command::new("git")
            .arg("-C")
            .arg(&self.repo_root)
            .args(["worktree", "remove", "--force"])
            .arg(&self.tree)
            .output();
        let _ = std::fs::remove_dir_all(&self.tree);
    }
}

/// A scratch directory under the OS temp dir, removed on drop.
struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(tag: &str) -> Result<Self> {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        for _ in 0..32 {
            let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "memnoth-semdiff-{tag}-{}-{nanos}-{n}",
                std::process::id()
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(error).with_context(|| format!("cannot create {}", path.display()));
                }
            }
        }
        bail!("cannot create a scratch directory for the semdiff snapshots");
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// `memnoth kg status`.
///
/// Reads; never creates. A status command that initialises the graph would make
/// the next `kg status` report an empty index as a healthy one.
pub fn status(ctx: &AppContext) -> Result<IndexStatus> {
    let path = ctx.graph_path.display().to_string();

    if !ctx.graph_path.is_file() {
        return Ok(no_graph_status(ctx, &path));
    }
    let graph = match Graph::open_readonly(&ctx.graph_path) {
        Ok(graph) => graph,
        Err(_) => return Ok(no_graph_status(ctx, &path)),
    };
    if !graph.schema_present() {
        return Ok(no_graph_status(ctx, &path));
    }

    let counts = graph.counts()?;
    let built_at_ms = graph
        .get_meta("built_at_ms")?
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0);
    let root = graph
        .get_meta("root")?
        .unwrap_or_else(|| ctx.root.display().to_string());
    let recorded_root = PathBuf::from(&root);
    let current_root = ctx.root.canonicalize().unwrap_or_else(|_| ctx.root.clone());
    let recorded_root = recorded_root.canonicalize().unwrap_or(recorded_root);
    let (stale_files, stale_truncated) = stale_files(ctx, &graph)?;
    let refs_truncated = graph.refs_truncated()?;
    let skipped_oversized: Vec<String> = graph
        .get_meta("skipped_oversized")?
        .and_then(|value| serde_json::from_str(&value).ok())
        .unwrap_or_default();
    let truncated = stale_truncated || refs_truncated || !skipped_oversized.is_empty();
    Ok(IndexStatus {
        indexed: true,
        workspace: root_label(&ctx.root),
        root,
        path,
        files: counts.files,
        symbols: counts.symbols,
        references: counts.references,
        built_at_ms,
        stale_files,
        truncated,
        skipped_oversized_files: skipped_oversized.len(),
        skipped_oversized,
        // A graph of the parent directory is not a graph of this workspace:
        // every path in it is relative to the wrong root.
        wrong_root: recorded_root != current_root,
        languages: graph.language_counts()?,
        embed_model: None,
    })
}

/// The "nothing to report yet" shape `status` returns for a missing or
/// incompatible graph.
fn no_graph_status(ctx: &AppContext, path: &str) -> IndexStatus {
    IndexStatus {
        indexed: false,
        workspace: root_label(&ctx.root),
        root: root_label(&ctx.root),
        path: path.to_string(),
        files: 0,
        symbols: 0,
        references: 0,
        built_at_ms: 0,
        stale_files: 0,
        truncated: false,
        skipped_oversized_files: 0,
        skipped_oversized: Vec::new(),
        wrong_root: false,
        languages: Vec::new(),
        embed_model: None,
    }
}

/// `memnoth kg impact`.
pub fn impact(ctx: &AppContext, symbol: &str, depth: u32) -> Result<ImpactReport> {
    let symbol = symbol.trim();
    if symbol.is_empty() {
        bail!("the symbol name is empty");
    }
    if depth == 0 {
        bail!("--depth must be at least 1: 1 shows direct references; 0 would show none");
    }
    let graph = open_for_read(ctx)?;
    let refs_incomplete = graph.refs_truncated()?;
    let requested_depth = depth.min(MAX_IMPACT_DEPTH);
    let depth_capped = depth > MAX_IMPACT_DEPTH;

    let mut names = exact_names(&graph, symbol)?;
    if names.is_empty()
        && let Some(segment) = last_segment(symbol)
        && segment != symbol
    {
        // A qualified name prefers qualified declarations: `Type::run` must
        // not resolve to an unrelated free function called `run`.
        names = graph.names_end_with(segment)?;
        if names.is_empty() {
            names = exact_names(&graph, segment)?;
        }
    }
    if names.is_empty() {
        return Ok(ImpactReport {
            symbol: symbol.to_string(),
            resolved: false,
            precision: kg_precision(),
            definitions: Vec::new(),
            references: Vec::new(),
            references_direct: 0,
            references_transitive: 0,
            files: 0,
            tests: Vec::new(),
            truncated: false,
            risk: None,
        });
    }

    let mut definitions = graph.definitions_for(&names)?;
    // `Type::method` should prefer the declaration inside `Type`, but only when
    // such a container exists: a wrong preference would hide the real answer.
    if let Some((prefix, _)) = symbol.rsplit_once("::") {
        let qualified: Vec<&store::SymbolRow> = definitions
            .iter()
            .filter(|row| {
                row.container.as_deref().is_some_and(|container| {
                    container == prefix || container.ends_with(&format!("::{prefix}"))
                })
            })
            .collect();
        if !qualified.is_empty() {
            definitions = qualified.into_iter().cloned().collect();
        }
    }

    let mut lines = LineCache::new(&ctx.root);
    let definitions: Vec<ImpactHit> = definitions
        .into_iter()
        .map(|row| ImpactHit {
            context: lines
                .get(&row.path, row.line)
                .unwrap_or_else(|| format!("{} {}", row.kind, row.name)),
            path: row.path,
            line: row.line,
            kind: "definition".to_string(),
            // A declaration names the symbol; it never calls it.
            call_shaped: false,
        })
        .collect();

    let direct_rows = graph.refs_for(&names, MAX_IMPACT_REFS)?;
    let mut frontier: BTreeSet<String> = BTreeSet::new();
    for row in &direct_rows {
        if let Some(container) = &row.container
            && !names.contains(container)
            && container.len() >= MIN_REF_NAME_LEN
            && !KEYWORDS.contains(&container.as_str())
        {
            frontier.insert(container.clone());
        }
    }
    let mut references: Vec<ImpactHit> = direct_rows
        .into_iter()
        .map(|row| {
            let context =
                lines
                    .get(&row.path, row.line)
                    .unwrap_or_else(|| match row.container.as_deref() {
                        Some(container) => format!("{} mentioned in {container}", row.name),
                        None => format!("{} mentioned", row.name),
                    });
            let call = lines
                .raw(&row.path, row.line)
                .is_some_and(|source| is_call_shaped(&source, &row.name));
            ImpactHit {
                context,
                path: row.path,
                line: row.line,
                kind: if call { "call" } else { "reference" }.to_string(),
                call_shaped: call,
            }
        })
        .collect();
    let mut truncated = references.len() >= MAX_IMPACT_REFS || refs_incomplete || depth_capped;
    // Everything built so far names the symbol itself; the hops below do not.
    let direct = references.len();

    // Walk the requested number of reverse hops: the first hop is direct
    // mentions; each further hop follows the declaration (`container`) that
    // mentioned the previous frontier. This is a true step-by-step walk, not a
    // file-level co-occurrence expansion, and each row carries its own depth.
    let mut seen: HashSet<(String, usize)> = references
        .iter()
        .map(|hit| (hit.path.clone(), hit.line))
        .collect();
    let mut expanded: HashSet<String> = names.iter().cloned().collect();
    let mut frontier_names: Vec<String> = frontier.into_iter().collect();
    for hop in 2..=requested_depth {
        frontier_names.retain(|name| expanded.insert(name.clone()));
        if frontier_names.is_empty() {
            break;
        }
        if references.len() >= MAX_IMPACT_REFS + MAX_IMPACT_TRANSITIVE {
            truncated = true;
            break;
        }
        let rows = graph.refs_for(&frontier_names, MAX_IMPACT_DEPTH_REFS)?;
        if rows.len() >= MAX_IMPACT_DEPTH_REFS {
            truncated = true;
        }
        let mut next_frontier: BTreeSet<String> = BTreeSet::new();
        for row in rows {
            if let Some(container) = &row.container
                && !expanded.contains(container)
                && container.len() >= MIN_REF_NAME_LEN
                && !KEYWORDS.contains(&container.as_str())
            {
                next_frontier.insert(container.clone());
            }
            if !seen.insert((row.path.clone(), row.line)) {
                continue;
            }
            let call = lines
                .raw(&row.path, row.line)
                .is_some_and(|source| is_call_shaped(&source, &row.name));
            references.push(ImpactHit {
                context: lines
                    .get(&row.path, row.line)
                    .map(|source| format!("depth {hop} · {source}"))
                    .unwrap_or_else(|| format!("depth {hop} · {} mentioned", row.name)),
                path: row.path,
                line: row.line,
                // A later-hop row is a mention of some *other* declaration, so
                // it stays `reference`; `call_shaped` still describes the line,
                // and the first `references_direct` rows are this symbol's own.
                kind: "reference".to_string(),
                call_shaped: call,
            });
            if references.len() >= MAX_IMPACT_REFS + MAX_IMPACT_TRANSITIVE {
                truncated = true;
                break;
            }
        }
        frontier_names = next_frontier.into_iter().collect();
    }

    let mut files: BTreeSet<String> = BTreeSet::new();
    for hit in definitions.iter().chain(references.iter()) {
        files.insert(hit.path.clone());
    }
    let tests: Vec<String> = graph
        .ref_paths_for(&names, MAX_TEST_REFS)?
        .into_iter()
        .filter(|path| is_test_path(path))
        .collect();

    let definition_paths: Vec<String> = definitions.iter().map(|hit| hit.path.clone()).collect();
    let risk = risk_for(&ctx.root, &definition_paths, direct);

    Ok(ImpactReport {
        symbol: symbol.to_string(),
        resolved: true,
        precision: kg_precision(),
        definitions,
        references_direct: direct,
        references_transitive: references.len().saturating_sub(direct),
        references,
        files: files.len(),
        tests,
        truncated,
        risk,
    })
}

/// Commits touching `paths` in the last 90 days.
///
/// `None` when git cannot answer: a workspace outside a repository, or a
/// machine without git. An unmeasurable input is left out rather than counted
/// as zero, which would report a busy file as stable.
fn churn_90d(root: &Path, paths: &[String]) -> Option<u32> {
    if paths.is_empty() {
        return Some(0);
    }
    let mut command = std::process::Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(["log", "--since=90.days", "--format=%H", "--"]);
    for path in paths {
        command.arg(path);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    Some(text.lines().filter(|line| !line.trim().is_empty()).count() as u32)
}

/// Coverage per file from `.memnoth/coverage.json`.
///
/// The document is `{"files": {"src/a.rs": 0.83}}`, the shape coverage tools
/// already emit after a path rewrite. A file missing from it counts as zero, so
/// the score errs toward caution rather than silence.
fn coverage_for(root: &Path, paths: &[String]) -> f64 {
    let path = root.join(".memnoth").join("coverage.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return 0.0;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return 0.0;
    };
    let Some(files) = value.get("files").and_then(|files| files.as_object()) else {
        return 0.0;
    };
    let mut worst = 1.0_f64;
    for file in paths {
        let fraction = files
            .get(file)
            .and_then(|value| value.as_f64())
            .unwrap_or(0.0);
        worst = worst.min(fraction.clamp(0.0, 1.0));
    }
    worst
}

fn risk_for(root: &Path, definitions: &[String], fan_in: usize) -> Option<RiskScore> {
    let churn_90d = churn_90d(root, definitions)?;
    Some(RiskScore::compute(RiskInputs {
        fan_in,
        churn_90d,
        test_coverage: coverage_for(root, definitions),
    }))
}

/// `memnoth kg search`.
pub fn search(ctx: &AppContext, query: &[String], limit: usize) -> Result<Vec<SymbolHit>> {
    let query = query.join(" ");
    let trimmed = query.trim();
    if trimmed.is_empty() {
        bail!("the search query is empty");
    }
    if limit == 0 {
        return Ok(Vec::new());
    }
    let graph = open_for_read(ctx)?;
    let mut seen: HashSet<(String, String, usize)> = HashSet::new();
    let mut hits = Vec::new();
    let mut push = |row: store::SearchRow, hits: &mut Vec<SymbolHit>| {
        if !seen.insert((row.name.clone(), row.path.clone(), row.line)) {
            return;
        }
        hits.push(SymbolHit {
            name: row.name,
            kind: row.kind,
            path: row.path,
            line: row.line,
            container: row.container,
        });
    };
    for row in graph.like_name(trimmed, MAX_SEARCH_SCAN)? {
        push(row, &mut hits);
        if hits.len() >= limit {
            break;
        }
    }
    // Multi-word queries such as "brand colors" should also find a token named
    // `brand_colors` or `brand colors #22c55e`: require every word to appear in
    // the name when the literal phrase did not.
    let words: Vec<String> = trimmed
        .split_whitespace()
        .map(|word| word.to_ascii_lowercase())
        .filter(|word| !word.is_empty())
        .collect();
    if hits.is_empty() && words.len() > 1 {
        let first = trimmed.split_whitespace().next().unwrap_or(trimmed);
        for row in graph.like_name(first, MAX_SEARCH_SCAN)? {
            let lower = row.name.to_ascii_lowercase().replace(['_', '-'], " ");
            if words.iter().all(|word| lower.contains(word.as_str())) {
                push(row, &mut hits);
                if hits.len() >= limit {
                    break;
                }
            }
        }
    }
    Ok(hits)
}

/// `memnoth kg explore`.
pub fn explore(ctx: &AppContext, symbol: &str) -> Result<ExploreReport> {
    let symbol = symbol.trim();
    if symbol.is_empty() {
        bail!("the symbol name is empty");
    }
    let graph = open_for_read(ctx)?;

    let mut names = exact_names(&graph, symbol)?;
    if names.is_empty()
        && let Some(segment) = last_segment(symbol)
        && segment != symbol
    {
        names = graph.names_end_with(segment)?;
        if names.is_empty() {
            names = exact_names(&graph, segment)?;
        }
    }
    if names.is_empty() {
        return Ok(ExploreReport {
            symbol: symbol.to_string(),
            resolved: false,
            definition: None,
            definitions: Vec::new(),
            references: Vec::new(),
            callers: Vec::new(),
            callees: Vec::new(),
            truncated: false,
        });
    }

    let mut lines = LineCache::new(&ctx.root);

    // Get definitions
    let mut definitions = graph.definitions_for(&names)?;
    if let Some((prefix, _)) = symbol.rsplit_once("::") {
        let qualified: Vec<&store::SymbolRow> = definitions
            .iter()
            .filter(|row| {
                row.container.as_deref().is_some_and(|container| {
                    container == prefix || container.ends_with(&format!("::{prefix}"))
                })
            })
            .collect();
        if !qualified.is_empty() {
            definitions = qualified.into_iter().cloned().collect();
        }
    }

    // Build every definition with its snippet
    let all_definitions: Vec<ExploreDefinition> = definitions
        .iter()
        .map(|def| {
            let snippet = get_snippet(&ctx.root, &def.path, def.line, def.end_line)?;
            Ok(ExploreDefinition {
                path: def.path.clone(),
                line: def.line,
                kind: def.kind.clone(),
                snippet,
                container: def.container.clone(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let definition = all_definitions.first().cloned();

    // `explore` is one tool result: cap every list well inside
    // `TOOL_RESULT_CHARS` and say when a cap applied. `impact` keeps its wider
    // budget for a report whose whole purpose is enumeration.
    let refs_incomplete = graph.refs_truncated()?;
    let all_references = graph.refs_for(&names, MAX_IMPACT_REFS)?;
    let mut truncated = all_references.len() > MAX_EXPLORE_REFS || refs_incomplete;
    let references: Vec<ImpactHit> = all_references
        .into_iter()
        .take(MAX_EXPLORE_REFS)
        .map(|row| {
            let context =
                lines
                    .get(&row.path, row.line)
                    .unwrap_or_else(|| match row.container.as_deref() {
                        Some(container) => format!("{} mentioned in {container}", row.name),
                        None => format!("{} mentioned", row.name),
                    });
            let call = lines
                .raw(&row.path, row.line)
                .is_some_and(|source| is_call_shaped(&source, &row.name));
            ImpactHit {
                context,
                path: row.path,
                line: row.line,
                kind: if call { "call" } else { "reference" }.to_string(),
                call_shaped: call,
            }
        })
        .collect();

    // Get callers and callees, asking for one extra row so a full page is
    // reported as truncated rather than as "there are exactly 50".
    let mut callers = find_callers(&graph, &names, &mut lines, MAX_EXPLORE_REFS + 1)?;
    if callers.len() > MAX_EXPLORE_REFS {
        callers.truncate(MAX_EXPLORE_REFS);
        truncated = true;
    }
    let mut callees = find_callees(&graph, &names, &mut lines, MAX_EXPLORE_REFS + 1)?;
    if callees.len() > MAX_EXPLORE_REFS {
        callees.truncate(MAX_EXPLORE_REFS);
        truncated = true;
    }

    Ok(ExploreReport {
        symbol: symbol.to_string(),
        resolved: true,
        definition,
        definitions: all_definitions,
        references,
        callers,
        callees,
        truncated,
    })
}

/// `memnoth kg refs`.
pub fn refs(ctx: &AppContext, symbol: &str, limit: usize) -> Result<RefsReport> {
    let symbol = symbol.trim();
    if symbol.is_empty() {
        bail!("the symbol name is empty");
    }
    let graph = open_for_read(ctx)?;

    let mut names = exact_names(&graph, symbol)?;
    if names.is_empty()
        && let Some(segment) = last_segment(symbol)
        && segment != symbol
    {
        names = graph.names_end_with(segment)?;
        if names.is_empty() {
            names = exact_names(&graph, segment)?;
        }
    }
    if names.is_empty() {
        return Ok(RefsReport {
            symbol: symbol.to_string(),
            resolved: false,
            references: Vec::new(),
            truncated: false,
        });
    }

    let mut lines = LineCache::new(&ctx.root);
    let rows = graph.refs_for(&names, limit.saturating_add(1))?;
    let truncated = rows.len() > limit || graph.refs_truncated()?;
    let references: Vec<ImpactHit> =
        rows.into_iter()
            .take(limit)
            .map(|row| {
                let context = lines.get(&row.path, row.line).unwrap_or_else(|| {
                    match row.container.as_deref() {
                        Some(container) => format!("{} mentioned in {container}", row.name),
                        None => format!("{} mentioned", row.name),
                    }
                });
                let call = lines
                    .raw(&row.path, row.line)
                    .is_some_and(|source| is_call_shaped(&source, &row.name));
                ImpactHit {
                    context,
                    path: row.path,
                    line: row.line,
                    kind: if call { "call" } else { "reference" }.to_string(),
                    call_shaped: call,
                }
            })
            .collect();

    Ok(RefsReport {
        symbol: symbol.to_string(),
        resolved: true,
        references,
        truncated,
    })
}

/// `memnoth kg callers`.
pub fn callers(ctx: &AppContext, symbol: &str, limit: usize) -> Result<CallersReport> {
    let symbol = symbol.trim();
    if symbol.is_empty() {
        bail!("the symbol name is empty");
    }
    let graph = open_for_read(ctx)?;

    let mut names = exact_names(&graph, symbol)?;
    if names.is_empty()
        && let Some(segment) = last_segment(symbol)
        && segment != symbol
    {
        names = graph.names_end_with(segment)?;
        if names.is_empty() {
            names = exact_names(&graph, segment)?;
        }
    }
    if names.is_empty() {
        return Ok(CallersReport {
            symbol: symbol.to_string(),
            resolved: false,
            callers: Vec::new(),
            truncated: false,
        });
    }

    let mut lines = LineCache::new(&ctx.root);
    let mut callers = find_callers(&graph, &names, &mut lines, limit.saturating_add(1))?;
    let truncated = callers.len() > limit || graph.refs_truncated()?;
    callers.truncate(limit);

    Ok(CallersReport {
        symbol: symbol.to_string(),
        resolved: true,
        callers,
        truncated,
    })
}

/// `memnoth kg callees`.
pub fn callees(ctx: &AppContext, symbol: &str, limit: usize) -> Result<CalleesReport> {
    let symbol = symbol.trim();
    if symbol.is_empty() {
        bail!("the symbol name is empty");
    }
    let graph = open_for_read(ctx)?;

    let mut names = exact_names(&graph, symbol)?;
    if names.is_empty()
        && let Some(segment) = last_segment(symbol)
        && segment != symbol
    {
        names = graph.names_end_with(segment)?;
        if names.is_empty() {
            names = exact_names(&graph, segment)?;
        }
    }
    if names.is_empty() {
        return Ok(CalleesReport {
            symbol: symbol.to_string(),
            resolved: false,
            callees: Vec::new(),
            truncated: false,
        });
    }

    let mut lines = LineCache::new(&ctx.root);
    let mut callees = find_callees(&graph, &names, &mut lines, limit.saturating_add(1))?;
    let truncated = callees.len() > limit || graph.refs_truncated()?;
    callees.truncate(limit);

    Ok(CalleesReport {
        symbol: symbol.to_string(),
        resolved: true,
        callees,
        truncated,
    })
}

/// `memnoth kg def`.
pub fn def(ctx: &AppContext, symbol: &str) -> Result<DefReport> {
    let symbol = symbol.trim();
    if symbol.is_empty() {
        bail!("the symbol name is empty");
    }
    let graph = open_for_read(ctx)?;

    let mut names = exact_names(&graph, symbol)?;
    if names.is_empty()
        && let Some(segment) = last_segment(symbol)
        && segment != symbol
    {
        names = graph.names_end_with(segment)?;
        if names.is_empty() {
            names = exact_names(&graph, segment)?;
        }
    }
    if names.is_empty() {
        return Ok(DefReport {
            symbol: symbol.to_string(),
            resolved: false,
            definition: None,
            definitions: Vec::new(),
        });
    }

    let definitions = graph.definitions_for(&names)?;
    let all_definitions: Vec<ExploreDefinition> = definitions
        .iter()
        .map(|def| {
            let snippet = get_snippet(&ctx.root, &def.path, def.line, def.end_line)?;
            Ok(ExploreDefinition {
                path: def.path.clone(),
                line: def.line,
                kind: def.kind.clone(),
                snippet,
                container: def.container.clone(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let definition = all_definitions.first().cloned();

    Ok(DefReport {
        symbol: symbol.to_string(),
        resolved: true,
        definition,
        definitions: all_definitions,
    })
}

/// The error a failed `git diff` becomes.
///
/// Outside a work tree git writes its entire usage text to stderr; pasting that
/// into the answer buries the one fact that matters.
fn git_diff_error(root: &Path, stderr: &[u8]) -> anyhow::Error {
    let stderr = String::from_utf8_lossy(stderr);
    let first = stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("git diff failed");
    if first.to_lowercase().contains("not a git repository") {
        anyhow::anyhow!(
            "not a git repository: {} — this verb reads `git diff`",
            root.display()
        )
    } else {
        anyhow::anyhow!("git diff failed: {first}")
    }
}

/// Line ranges a unified diff touched, split by which side they describe.
#[derive(Debug, Default, Clone)]
struct DiffHunks {
    /// `(start, count)` in the new file for added/replaced lines.
    added_new: Vec<(usize, usize)>,
    /// `(start, count)` in the old file for removed/replaced lines.
    removed_old: Vec<(usize, usize)>,
}

/// A parsed unified diff: hunks per new path plus deleted paths.
#[derive(Debug, Default)]
struct UnifiedDiff {
    hunks: HashMap<String, DiffHunks>,
    deleted: HashSet<String>,
}

fn patch_git_args(staged: bool, base: Option<&str>) -> Result<Vec<String>> {
    if staged && base.is_some() {
        bail!("--staged and --base ask different questions");
    }
    match base.map(str::trim) {
        Some("") => bail!("--base needs a revision, e.g. `memnoth kg review --base main`"),
        Some(rev) => Ok(vec![
            "diff".to_string(),
            "--unified=0".to_string(),
            "--no-color".to_string(),
            "--no-ext-diff".to_string(),
            format!("{rev}...HEAD"),
        ]),
        None if staged => Ok(vec![
            "diff".to_string(),
            "--cached".to_string(),
            "--unified=0".to_string(),
            "--no-color".to_string(),
            "--no-ext-diff".to_string(),
        ]),
        None => Ok(vec![
            "diff".to_string(),
            "--unified=0".to_string(),
            "--no-color".to_string(),
            "--no-ext-diff".to_string(),
        ]),
    }
}

fn clean_diff_path(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw == "/dev/null" {
        return None;
    }
    let raw = raw.trim_matches('"');
    let raw = raw
        .strip_prefix("a/")
        .or_else(|| raw.strip_prefix("b/"))
        .unwrap_or(raw);
    Some(raw.to_string())
}

fn parse_diff_range(token: &str) -> Option<(usize, usize)> {
    let (start, count) = token.split_once(',').unwrap_or((token, "1"));
    Some((start.parse().ok()?, count.parse().ok()?))
}

fn parse_unified_diff(diff: &str) -> UnifiedDiff {
    let mut parsed = UnifiedDiff::default();
    let mut current: Option<String> = None;
    let mut old_path: Option<String> = None;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            current = None;
            old_path = None;
            continue;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            old_path = clean_diff_path(rest);
            continue;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            let raw = rest.trim();
            if raw == "/dev/null" {
                if let Some(old) = old_path.take() {
                    parsed.deleted.insert(old);
                }
                current = None;
            } else {
                current = clean_diff_path(raw);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("@@ ") {
            let Some(path) = &current else { continue };
            let mut parts = rest.split_whitespace();
            let Some(old) = parts.next() else { continue };
            let Some(new) = parts.next() else { continue };
            let Some((old_start, old_count)) = parse_diff_range(old.trim_start_matches('-')) else {
                continue;
            };
            let Some((new_start, new_count)) = parse_diff_range(new.trim_start_matches('+')) else {
                continue;
            };
            let entry = parsed.hunks.entry(path.clone()).or_default();
            if old_count > 0 {
                entry.removed_old.push((old_start, old_count));
            }
            if new_count > 0 {
                entry.added_new.push((new_start, new_count));
            }
        }
    }
    parsed
}

fn range_overlaps_span(ranges: &[(usize, usize)], span_start: usize, span_end: usize) -> bool {
    let span_end = span_end.max(span_start);
    ranges.iter().any(|(start, count)| {
        if *count == 0 {
            return false;
        }
        let range_end = start.saturating_add(*count).saturating_sub(1);
        span_start <= range_end && *start <= span_end
    })
}

fn symbol_key(name: &str, kind: &str, container: Option<&str>) -> String {
    format!("{name}\u{1f}{kind}\u{1f}{}", container.unwrap_or(""))
}

fn run_patch_diff(root: &Path, staged: bool, base: Option<&str>) -> Result<UnifiedDiff> {
    use std::process::Command;
    let args = patch_git_args(staged, base)?;
    let output = Command::new("git")
        .current_dir(root)
        .args(["-c", "core.quotepath=false"])
        .args(&args)
        .output()
        .context("running git diff")?;
    if !output.status.success() {
        return Err(git_diff_error(root, &output.stderr));
    }
    Ok(parse_unified_diff(&String::from_utf8_lossy(&output.stdout)))
}

/// `memnoth kg diff-impact`.
pub fn diff_impact(ctx: &AppContext, staged: bool) -> Result<DiffImpactReport> {
    use std::process::Command;

    let git_args = if staged {
        vec!["diff", "--cached", "--name-status"]
    } else {
        vec!["diff", "--name-status"]
    };

    let output = Command::new("git")
        .current_dir(&ctx.root)
        .args(["-c", "core.quotepath=false"])
        .args(&git_args)
        .output()
        .context("running git diff")?;

    if !output.status.success() {
        return Err(git_diff_error(&ctx.root, &output.stderr));
    }

    let changed: Vec<(String, String)> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(parse_name_status)
        .collect();

    if changed.is_empty() {
        return Ok(DiffImpactReport {
            staged,
            changes: Vec::new(),
            total_references: 0,
        });
    }

    let unified = run_patch_diff(&ctx.root, staged, None)?;
    let graph = open_for_read(ctx)?;
    let mut lines = LineCache::new(&ctx.root);
    let mut changes = Vec::new();
    let mut total_refs = 0;

    for (status, file) in &changed {
        let status_ch = status.chars().next().unwrap_or('M');
        let old_symbols = graph
            .symbols_in_paths(std::slice::from_ref(file))
            .unwrap_or_default();
        let new_text = if status_ch == 'D' {
            None
        } else {
            std::fs::read_to_string(ctx.root.join(file)).ok()
        };
        let new_symbols: Vec<ExtractedSymbol> = new_text
            .as_deref()
            .map(|text| extract::extract(extract::language_for(file), text))
            .unwrap_or_default();
        let hunks = unified.hunks.get(file).cloned().unwrap_or_default();
        let mut affected: Vec<(String, String, usize)> = Vec::new();

        if status_ch == 'D' || unified.deleted.contains(file) {
            for symbol in &old_symbols {
                affected.push((symbol.name.clone(), "removed".to_string(), symbol.line));
            }
        } else if status_ch == 'A' {
            for symbol in &new_symbols {
                affected.push((symbol.name.clone(), "added".to_string(), symbol.line));
            }
        } else {
            let new_keys: HashSet<String> = new_symbols
                .iter()
                .map(|s| symbol_key(&s.name, s.kind, s.container.as_deref()))
                .collect();
            let old_keys: HashSet<String> = old_symbols
                .iter()
                .map(|r| symbol_key(&r.name, &r.kind, r.container.as_deref()))
                .collect();
            let mut seen_changes: HashSet<String> = HashSet::new();
            for symbol in &new_symbols {
                if !range_overlaps_span(
                    &hunks.added_new,
                    symbol.line,
                    symbol.end_line.max(symbol.line),
                ) {
                    continue;
                }
                let key = symbol_key(&symbol.name, symbol.kind, symbol.container.as_deref());
                if !seen_changes.insert(key.clone()) {
                    continue;
                }
                let change_type = if old_keys.contains(&key) {
                    "modified"
                } else {
                    "added"
                };
                affected.push((symbol.name.clone(), change_type.to_string(), symbol.line));
            }
            for row in &old_symbols {
                if !range_overlaps_span(&hunks.removed_old, row.line, row.end_line.max(row.line)) {
                    continue;
                }
                let key = symbol_key(&row.name, &row.kind, row.container.as_deref());
                if !seen_changes.insert(key.clone()) {
                    continue;
                }
                let change_type = if new_keys.contains(&key) {
                    "modified"
                } else {
                    "removed"
                };
                affected.push((row.name.clone(), change_type.to_string(), row.line));
            }
        }

        for (name, change_type, line) in affected {
            let resolved = exact_names(&graph, &name)?;
            let names = if resolved.is_empty() {
                vec![name.clone()]
            } else {
                resolved
            };
            let refs = graph.refs_for(&names, MAX_IMPACT_REFS)?;
            let references: Vec<ImpactHit> = refs
                .into_iter()
                .map(|row| {
                    let context = lines.get(&row.path, row.line).unwrap_or_else(|| {
                        match row.container.as_deref() {
                            Some(container) => format!("{} mentioned in {container}", row.name),
                            None => format!("{} mentioned", row.name),
                        }
                    });
                    let call = lines
                        .raw(&row.path, row.line)
                        .is_some_and(|source| is_call_shaped(&source, &row.name));
                    ImpactHit {
                        context,
                        path: row.path,
                        line: row.line,
                        kind: if call { "call" } else { "reference" }.to_string(),
                        call_shaped: call,
                    }
                })
                .collect();
            total_refs += references.len();
            changes.push(DiffImpactChange {
                symbol: name,
                change_type,
                path: file.clone(),
                line,
                references,
            });
        }
    }

    Ok(DiffImpactReport {
        staged,
        changes,
        total_references: total_refs,
    })
}

/// How much source one definition may quote.
///
/// `kg explore` is a finding, not a file view. A long function used to ship
/// its entire body inside the tool result, which pushed the useful rows past
/// `TOOL_RESULT_CHARS`; the same cap is used by the MCP reader.
const SNIPPET_LINES: usize = 12;

/// Get a bounded snippet of lines around a definition.
fn get_snippet(root: &Path, path: &str, start_line: usize, end_line: usize) -> Result<Vec<String>> {
    let full_path = root.join(path);
    let text = std::fs::read_to_string(&full_path)
        .with_context(|| format!("reading {}", full_path.display()))?;
    let lines: Vec<String> = text.lines().map(str::to_string).collect();

    let start = start_line.saturating_sub(3).min(lines.len());
    let end = (end_line + 2).min(lines.len());

    Ok(lines[start..end]
        .iter()
        .take(SNIPPET_LINES)
        .cloned()
        .collect())
}

/// Find callers: functions that reference the given symbol names.
fn is_import_line(source: &str) -> bool {
    let trimmed = source.trim_start();
    trimmed.starts_with("import ")
        || trimmed.starts_with("from ")
        || trimmed.starts_with("use ")
        || trimmed.starts_with("pub use ")
        || trimmed.starts_with("#include")
        || trimmed.starts_with("include ")
        || trimmed.starts_with("require ")
        || trimmed.starts_with("require(")
        || trimmed.starts_with("using ")
        || trimmed.starts_with("package ")
        || (trimmed.starts_with("export ") && trimmed.contains(" from "))
        || (trimmed.starts_with("const ") && trimmed.contains("require("))
}

fn find_callers(
    graph: &Graph,
    names: &[String],
    lines: &mut LineCache<'_>,
    limit: usize,
) -> Result<Vec<ImpactHit>> {
    let refs = graph.refs_for(names, limit.saturating_add(64))?;
    let mut out = Vec::new();
    for row in refs {
        if lines
            .raw(&row.path, row.line)
            .is_some_and(|source| is_import_line(&source))
        {
            continue;
        }
        let context =
            lines
                .get(&row.path, row.line)
                .unwrap_or_else(|| match row.container.as_deref() {
                    Some(container) => format!("{} called in {container}", row.name),
                    None => format!("{} called", row.name),
                });
        let call = lines
            .raw(&row.path, row.line)
            .is_some_and(|source| is_call_shaped(&source, &row.name));
        out.push(ImpactHit {
            context,
            path: row.path,
            line: row.line,
            kind: "caller".to_string(),
            call_shaped: call,
        });
        if out.len() > limit {
            break;
        }
    }
    Ok(out)
}

/// Find callees: declarations mentioned in *this declaration's* body.
///
/// The old version took every name declared in the same file as the subject
/// and then looked for those names anywhere in the workspace. In a file with
/// two functions that reports each function's calls against the other — it is
/// a file-level co-occurrence list wearing a call-graph label. `refs.container`
/// is the innermost declaration around a mention, so `Graph::callees_of`
/// followed by a container-scoped reference query is the answer the name
/// actually asks for. Only call-shaped lines count, with the same lexical test
/// the MCP `kg_callees` answer uses.
fn find_callees(
    graph: &Graph,
    names: &[String],
    lines: &mut LineCache<'_>,
    limit: usize,
) -> Result<Vec<ImpactHit>> {
    let defs = graph.definitions_for(names)?;
    if defs.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }

    let original: HashSet<&String> = names.iter().collect();
    let mut out: Vec<ImpactHit> = Vec::new();
    let mut seen: HashSet<(String, usize, String)> = HashSet::new();
    for def in &defs {
        if out.len() >= limit {
            break;
        }
        // For a top-level function the extractor records the function itself
        // as the container of a mention in its body; for a method it records
        // the method. Either way it is the declaration's own name.
        let container = def.name.as_str();
        let callee_names: Vec<String> = graph
            .callees_of(container)?
            .into_iter()
            .filter(|name| !original.contains(name))
            .filter(|name| name.len() >= MIN_REF_NAME_LEN)
            .filter(|name| !KEYWORDS.contains(&name.as_str()))
            .collect();
        if callee_names.is_empty() {
            continue;
        }
        let hits = graph.refs_in_container(&callee_names, container, limit - out.len(), |row| {
            let source = lines.raw(&row.path, row.line)?;
            if !is_call_shaped(&source, &row.name)
                || !seen.insert((row.path.clone(), row.line, row.name))
            {
                return None;
            }
            Some(ImpactHit {
                context: lines.get(&row.path, row.line).unwrap_or(source),
                path: row.path,
                line: row.line,
                kind: "callee".to_string(),
                call_shaped: true,
            })
        })?;
        out.extend(hits);
    }
    Ok(out)
}

/// Open the graph for a question, naming the fix when there is none.
fn open_for_read(ctx: &AppContext) -> Result<Graph> {
    if !ctx.graph_path.is_file() {
        bail!(
            "no code graph at {}; run `memnoth kg index` first",
            ctx.graph_path.display()
        );
    }
    let graph = Graph::open_readonly(&ctx.graph_path)?;
    if !graph.schema_present() {
        bail!(
            "the graph at {} was written by a different version; run `memnoth kg index --full`",
            ctx.graph_path.display()
        );
    }
    Ok(graph)
}

fn exact_names(graph: &Graph, name: &str) -> Result<Vec<String>> {
    let rows = graph.definitions_for(&[name.to_string()])?;
    let mut names: BTreeSet<String> = BTreeSet::new();
    for row in rows {
        names.insert(row.name);
    }
    Ok(names.into_iter().collect())
}

/// `memnoth kg callpath` — shortest call path between two symbols.
pub fn callpath(ctx: &AppContext, from: &str, to: &str) -> Result<CallpathReport> {
    let graph = open_for_read(ctx)?;
    let from_names = exact_names(&graph, from)?;
    let to_names = exact_names(&graph, to)?;

    if from_names.is_empty() {
        return Ok(CallpathReport {
            from: from.to_string(),
            to: to.to_string(),
            resolved: false,
            path: Vec::new(),
            hops: 0,
        });
    }
    if to_names.is_empty() {
        return Ok(CallpathReport {
            from: from.to_string(),
            to: to.to_string(),
            resolved: false,
            path: Vec::new(),
            hops: 0,
        });
    }

    // BFS from all `from` names to find a path to any `to` name
    let mut queue: VecDeque<(String, Vec<String>)> = VecDeque::new();
    let mut visited: HashSet<String> = HashSet::new();

    for name in &from_names {
        queue.push_back((name.clone(), vec![name.clone()]));
        visited.insert(name.clone());
    }

    let mut path = Vec::new();
    let to_set: HashSet<_> = to_names.iter().cloned().collect();

    while let Some((current, current_path)) = queue.pop_front() {
        if to_set.contains(&current) {
            path = current_path;
            break;
        }

        // Callees are the declarations this symbol's own body mentions. Asking
        // for every symbol in the defining *file* — what this did — missed every
        // call that crossed a file and reported sibling declarations as calls.
        let callees = graph.callees_of(&current)?;

        for callee in callees {
            if visited.insert(callee.clone()) {
                let mut new_path = current_path.clone();
                new_path.push(callee.clone());
                queue.push_back((callee, new_path));
            }
        }

        if queue.len() > 1000 {
            break;
        }
    }

    let nodes = path
        .iter()
        .map(|name| {
            let defs = graph
                .definitions_for(std::slice::from_ref(name))
                .unwrap_or_default();
            let (file, line) = defs
                .first()
                .map(|d| (d.path.clone(), d.line))
                .unwrap_or_default();
            CallpathNode {
                symbol: name.clone(),
                kind: defs.first().map(|d| d.kind.clone()).unwrap_or_default(),
                file,
                line,
            }
        })
        .collect();

    Ok(CallpathReport {
        from: from.to_string(),
        to: to.to_string(),
        resolved: !path.is_empty(),
        hops: path.len().saturating_sub(1),
        path: nodes,
    })
}

/// `memnoth kg outline` — structural outline of a file.
///
/// Symbols are looked up by *path*. They used to be looked up by name, which is
/// the wrong column: the argument is a file, so every call answered "no symbols"
/// for a file the graph had 30 rows for. A suffix (`landing/sections.tsx`) is
/// accepted when it matches at least one stored file, because that is how someone
/// refers to a file they are looking at rather than typing out.
pub fn outline(ctx: &AppContext, file: &str) -> Result<OutlineReport> {
    let graph = open_for_read(ctx)?;
    let wanted = workspace_relative(&ctx.root, file);
    let paths = match_paths(&graph, &wanted);

    let rows = graph.symbols_in_paths(&paths).unwrap_or_default();
    let symbols = nest_outline(&rows);

    Ok(OutlineReport {
        file: if paths.len() == 1 {
            paths[0].clone()
        } else {
            wanted
        },
        language: extract::language_for(&graph_path_label(&paths, file)).to_string(),
        symbols,
    })
}

/// The stored paths a user-supplied file argument means.
///
/// Exact match first; then suffix, which is how `landing/sections.tsx` finds
/// `src/components/memnoth/landing/sections.tsx`. An ambiguous suffix returns
/// every match rather than picking one arbitrarily.
fn match_paths(graph: &Graph, wanted: &str) -> Vec<String> {
    let exact = wanted
        .trim_start_matches("./")
        .trim_end_matches('/')
        .to_string();
    let Ok(files) = graph.existing_files() else {
        return vec![exact];
    };
    if files.iter().any(|row| row.path == exact) {
        return vec![exact];
    }
    let suffix = format!("/{}", exact.trim_start_matches('/'));
    let matched: Vec<String> = files
        .into_iter()
        .map(|row| row.path)
        .filter(|path| path.ends_with(&suffix))
        .collect();
    if matched.is_empty() {
        vec![exact]
    } else {
        matched
    }
}

fn graph_path_label(paths: &[String], fallback: &str) -> String {
    paths
        .first()
        .cloned()
        .unwrap_or_else(|| fallback.to_string())
}

/// Build the outline tree: a declaration becomes a child of the declaration
/// that owns its container.
///
/// Bracketed languages give every declaration a `line..=end_line` range, so the
/// owner is the *innermost* declaration with the container's name whose range
/// contains the child. Two nested modules that share a name (`left::shared` and
/// `right::shared`) no longer pool their children under the first one. When no
/// range encloses the child (Ruby's scanner stops at the declaration line, and
/// a mis-paired brace can cut a range short), the first declaration with the
/// container's name wins, which is the old name-only match.
fn nest_outline(rows: &[SymbolRow]) -> Vec<OutlineSymbol> {
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); rows.len()];
    let mut roots: Vec<usize> = Vec::new();
    for index in 0..rows.len() {
        if rows[index].container.is_none() {
            roots.push(index);
        } else if let Some(owner) = container_owner(rows, index) {
            children[owner].push(index);
        }
    }
    roots
        .iter()
        .map(|&index| build_outline(rows, &children, index, 0))
        .collect()
}

/// The row that owns the container of `rows[index]`.
///
/// The innermost declaration whose name is the container and whose range
/// encloses the row's line wins. A tie on equal ranges keeps the earlier row,
/// which is the order the rows are read in.
fn container_owner(rows: &[SymbolRow], index: usize) -> Option<usize> {
    let container = rows[index].container.as_deref()?;
    let line = rows[index].line;
    let named = || {
        rows.iter()
            .enumerate()
            .filter(move |(candidate_index, candidate)| {
                *candidate_index != index && candidate.name == container
            })
    };
    let enclosing = named()
        .filter(|(_, candidate)| candidate.line <= line && line <= candidate.end_line)
        .min_by_key(|(_, candidate)| candidate.end_line.saturating_sub(candidate.line))
        .map(|(candidate_index, _)| candidate_index);
    enclosing.or_else(|| named().next().map(|(candidate_index, _)| candidate_index))
}

/// One outline node and its descendants.
///
/// `depth` is bounded because deep nesting is not worth a stack overflow. Each
/// row has at most one owner, so a cycle from a mis-paired brace is never
/// reached from a root and cannot repeat a row.
fn build_outline(
    rows: &[SymbolRow],
    children: &[Vec<usize>],
    index: usize,
    depth: usize,
) -> OutlineSymbol {
    const MAX_DEPTH: usize = 8;
    let row = &rows[index];
    let nested = if depth >= MAX_DEPTH {
        Vec::new()
    } else {
        children[index]
            .iter()
            .map(|&child| build_outline(rows, children, child, depth + 1))
            .collect()
    };
    OutlineSymbol {
        name: row.name.clone(),
        kind: row.kind.clone(),
        line: row.line,
        end_line: row.end_line,
        container: row.container.clone(),
        children: nested,
    }
}

/// `memnoth kg tree` — symbol tree for a directory.
pub fn tree(ctx: &AppContext, dir: &str) -> Result<TreeReport> {
    let graph = open_for_read(ctx)?;
    let prefix = workspace_relative(&ctx.root, dir);

    // One query for the whole subtree, grouped by file. Asking per file with a
    // *name* lookup (what this did before) returned nothing for every file.
    let mut by_path: BTreeMap<String, Vec<TreeSymbol>> = BTreeMap::new();
    for row in graph.symbols_under(&prefix)? {
        by_path
            .entry(row.path.clone())
            .or_default()
            .push(TreeSymbol {
                name: row.name,
                kind: row.kind,
                line: row.line,
                container: row.container,
            });
    }
    // A file with no declarations is still part of the tree: it is how the
    // reader learns the graph scanned it and found nothing.
    for file in graph.existing_files()? {
        let under = prefix.is_empty()
            || file.path == prefix
            || file.path.starts_with(&format!("{prefix}/"));
        if under {
            by_path.entry(file.path).or_default();
        }
    }

    let entries = by_path
        .into_iter()
        .map(|(path, symbols)| TreeEntry {
            language: extract::language_for(&path).to_string(),
            path,
            symbols,
        })
        .collect();

    Ok(TreeReport {
        dir: dir.to_string(),
        entries,
    })
}

/// The `git diff` line a review runs, from the flags that ask for one.
///
/// `--staged` and `--base` are different questions — "what have I staged" versus
/// "what has this branch added since it diverged" — so asking both is refused
/// rather than silently answering whichever the code happens to check first.
///
/// The revision is three-dot (`rev...HEAD`): a review wants what this branch
/// added, not every change on the base branch since the fork point, which is
/// what a two-dot diff would mix in.
fn review_git_args(staged: bool, base: Option<&str>) -> Result<Vec<String>> {
    if staged && base.is_some() {
        bail!(
            "--staged and --base ask different questions: review what is staged, or what this \
             branch adds on top of a revision, not both"
        );
    }

    match base.map(str::trim) {
        Some("") => bail!("--base needs a revision, e.g. `memnoth kg review --base main`"),
        Some(rev) => Ok(vec![
            "diff".to_string(),
            "--name-status".to_string(),
            format!("{rev}...HEAD"),
        ]),
        None if staged => Ok(vec![
            "diff".to_string(),
            "--cached".to_string(),
            "--name-status".to_string(),
        ]),
        None => Ok(vec!["diff".to_string(), "--name-status".to_string()]),
    }
}

/// One `git diff --name-status` line as `(status letter, path)`.
///
/// A rename is two paths; the new one is the file a reviewer opens, so that is
/// the one returned.
fn parse_name_status(line: &str) -> Option<(String, String)> {
    let mut parts = line.split('\t');
    let status = parts.next()?.trim();
    let first = parts.next()?.trim();
    if status.is_empty() || first.is_empty() {
        return None;
    }
    let path = if status.starts_with('R') {
        parts.next().unwrap_or(first).trim()
    } else {
        first
    };
    (!path.is_empty()).then(|| (status.to_string(), path.to_string()))
}

/// The word a review report uses for a `--name-status` letter.
fn change_type(status: &str) -> &'static str {
    match status.chars().next() {
        Some('A') => "added",
        Some('D') => "deleted",
        Some('R') => "renamed",
        Some('C') => "copied",
        _ => "modified",
    }
}

/// `memnoth kg review` — graph-aware diff review.
pub fn review(ctx: &AppContext, staged: bool, base: Option<&str>) -> Result<ReviewReport> {
    use std::process::Command;

    let git_args = review_git_args(staged, base)?;
    let base = base
        .map(str::trim)
        .filter(|rev| !rev.is_empty())
        .map(str::to_string);

    let output = Command::new("git")
        .current_dir(&ctx.root)
        .args(&git_args)
        .output()
        .context("running git diff")?;

    if !output.status.success() {
        return Err(git_diff_error(&ctx.root, &output.stderr));
    }

    // `--name-status`, not `--name-only`: a deleted file is still a change a
    // reviewer must see, and the status is the only place it is recorded.
    let changed: Vec<(String, String)> = String::from_utf8(output.stdout)
        .unwrap_or_default()
        .lines()
        .filter_map(parse_name_status)
        .collect();

    if changed.is_empty() {
        return Ok(ReviewReport {
            staged,
            base,
            changes: Vec::new(),
            summary: ReviewSummary {
                files_changed: 0,
                symbols_changed: 0,
                references_affected: 0,
                test_coverage_delta: 0,
            },
        });
    }

    let unified = run_patch_diff(&ctx.root, staged, base.as_deref())?;
    let graph = open_for_read(ctx)?;
    let mut changes = Vec::new();
    let mut total_symbols = 0;
    let mut total_refs = 0;

    for (status, file) in &changed {
        let status_ch = status.chars().next().unwrap_or('M');
        // By path: `file` is a path, and `definitions_for` looks names up, so
        // this answered "0 symbols" for every file that had any.
        let old_symbols = graph
            .symbols_in_paths(std::slice::from_ref(file))
            .unwrap_or_default();
        let new_text = if status_ch == 'D' || unified.deleted.contains(file) {
            None
        } else {
            std::fs::read_to_string(ctx.root.join(file)).ok()
        };
        let new_symbols: Vec<ExtractedSymbol> = new_text
            .as_deref()
            .map(|text| extract::extract(extract::language_for(file), text))
            .unwrap_or_default();
        let hunks = unified.hunks.get(file).cloned().unwrap_or_default();
        // (name, kind, line) for declarations whose span touches a changed line.
        let mut affected: Vec<(String, String, usize)> = Vec::new();
        if status_ch == 'D' || unified.deleted.contains(file) {
            for symbol in &old_symbols {
                affected.push((symbol.name.clone(), symbol.kind.clone(), symbol.line));
            }
        } else if status_ch == 'A' {
            if new_symbols.is_empty() {
                for symbol in &old_symbols {
                    affected.push((symbol.name.clone(), symbol.kind.clone(), symbol.line));
                }
            } else {
                for symbol in &new_symbols {
                    affected.push((symbol.name.clone(), symbol.kind.to_string(), symbol.line));
                }
            }
        } else {
            let old_keys: HashSet<String> = old_symbols
                .iter()
                .map(|r| symbol_key(&r.name, &r.kind, r.container.as_deref()))
                .collect();
            let new_keys: HashSet<String> = new_symbols
                .iter()
                .map(|s| symbol_key(&s.name, s.kind, s.container.as_deref()))
                .collect();
            let mut seen_changes: HashSet<String> = HashSet::new();
            for symbol in &new_symbols {
                if !range_overlaps_span(
                    &hunks.added_new,
                    symbol.line,
                    symbol.end_line.max(symbol.line),
                ) {
                    continue;
                }
                let key = symbol_key(&symbol.name, symbol.kind, symbol.container.as_deref());
                if seen_changes.insert(key) {
                    affected.push((symbol.name.clone(), symbol.kind.to_string(), symbol.line));
                }
            }
            for row in &old_symbols {
                if !range_overlaps_span(&hunks.removed_old, row.line, row.end_line.max(row.line)) {
                    continue;
                }
                let key = symbol_key(&row.name, &row.kind, row.container.as_deref());
                if seen_changes.insert(key) {
                    affected.push((row.name.clone(), row.kind.clone(), row.line));
                }
            }
            // A symbol present in the old graph but gone from the new file is
            // deleted even when its old span only partly overlaps the hunk.
            for row in &old_symbols {
                let key = symbol_key(&row.name, &row.kind, row.container.as_deref());
                if !new_keys.contains(&key) && old_keys.contains(&key) && seen_changes.insert(key) {
                    if range_overlaps_span(&hunks.removed_old, row.line, row.end_line.max(row.line))
                    {
                        affected.push((row.name.clone(), row.kind.clone(), row.line));
                    }
                }
            }
        }
        affected.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
        affected.dedup_by(|a, b| a.0 == b.0 && a.2 == b.2);

        let mut symbol_changes = Vec::new();
        for (name, kind, line) in &affected {
            let refs = graph.refs_for(std::slice::from_ref(name), MAX_IMPACT_REFS)?;
            total_refs += refs.len();
            symbol_changes.push(ReviewSymbol {
                name: name.clone(),
                kind: kind.clone(),
                line: *line,
                references: refs.len(),
            });
        }

        total_symbols += symbol_changes.len();

        // Reuse the `tests-for` path: the graph already knows which test files
        // mention these names. An empty list used to be written unconditionally,
        // which reads as "no tests affected" rather than "not computed" — a
        // false negative in the reassuring direction.
        let names: Vec<String> = symbol_changes
            .iter()
            .map(|symbol| symbol.name.clone())
            .collect();
        let mut impacted_tests = Vec::new();
        if !names.is_empty() {
            let mut seen = HashSet::new();
            for path in graph
                .ref_paths_for(&names, MAX_TEST_REFS)
                .unwrap_or_default()
            {
                if is_test_path(&path) && seen.insert(path.clone()) {
                    impacted_tests.push(path);
                }
            }
        }

        changes.push(ReviewChange {
            file: file.clone(),
            change_type: change_type(status).to_string(),
            symbols: symbol_changes,
            impacted_tests,
        });
    }

    Ok(ReviewReport {
        staged,
        base,
        changes,
        summary: ReviewSummary {
            files_changed: changed.len(),
            symbols_changed: total_symbols,
            references_affected: total_refs,
            // The graph knows which tests mention a symbol, not whether they
            // still pass; coverage movement needs a test run.
            test_coverage_delta: 0,
        },
    })
}

/// `memnoth kg tests-for` — tests that cover a symbol.
pub fn tests_for(ctx: &AppContext, symbol: &str) -> Result<TestsForReport> {
    let symbol = symbol.trim();
    if symbol.is_empty() {
        bail!("the symbol name is empty");
    }

    let graph = open_for_read(ctx)?;
    let names = exact_names(&graph, symbol)?;

    if names.is_empty() {
        return Ok(TestsForReport {
            symbol: symbol.to_string(),
            resolved: false,
            precision: kg_precision(),
            total_coverage: 0,
            tests: Vec::new(),
            truncated: false,
        });
    }

    let test_paths = graph.ref_paths_for(&names, MAX_TEST_REFS)?;
    let test_paths_capped = test_paths.len() >= MAX_TEST_REFS;
    let mut tests = Vec::new();
    let mut seen: HashSet<(String, usize)> = HashSet::new();

    for path in test_paths {
        if is_test_path(&path) {
            // By path, not by name: a path is never a symbol name.
            let symbols = graph
                .symbols_in_paths(std::slice::from_ref(&path))
                .unwrap_or_default();
            let name = symbols
                .first()
                .map(|s| s.name.clone())
                .unwrap_or(path.clone());
            let line = symbols.first().map(|s| s.line).unwrap_or(0);
            if seen.insert((path.clone(), line)) {
                tests.push(TestCoverage {
                    line,
                    path,
                    test_name: name,
                    coverage_type: "direct".to_string(),
                });
            }
        }
    }

    // Inline tests live in the file that declares the symbol, so no separate
    // test path mentions it: `#[cfg(test)] mod tests { … }` is the only place
    // they appear. The index records declarations, not cfg attributes, so the
    // declaring file is read and the block found textually. A hit is only
    // reported when a function inside that block actually names the symbol —
    // a `mod tests` that never mentions it is not coverage of it.
    let declaring: BTreeSet<String> = graph
        .definitions_for(&names)?
        .into_iter()
        .map(|row| row.path)
        .collect();
    for path in declaring {
        if is_test_path(&path) {
            continue;
        }
        for hit in inline_tests_in(&ctx.root, &path, &names) {
            if seen.insert((hit.path.clone(), hit.line)) {
                tests.push(hit);
            }
        }
    }

    Ok(TestsForReport {
        symbol: symbol.to_string(),
        resolved: true,
        precision: kg_precision(),
        total_coverage: tests.len(),
        tests,
        truncated: test_paths_capped || graph.refs_truncated()?,
    })
}

/// `memnoth kg owners` — CODEOWNERS + git blame for a path.
pub fn owners(ctx: &AppContext, path: &str) -> Result<OwnersReport> {
    use std::process::Command;

    // Read CODEOWNERS
    let codeowners_path = ctx.root.join("CODEOWNERS");
    let mut codeowners = Vec::new();

    if codeowners_path.is_file() {
        let content = std::fs::read_to_string(&codeowners_path)
            .with_context(|| format!("reading {}", codeowners_path.display()))?;
        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                let pattern = parts[0].to_string();
                let owners_list = parts[1..].iter().map(|s| s.to_string()).collect();
                codeowners.push(CodeownerEntry {
                    pattern,
                    owners: owners_list,
                });
            }
        }
    }

    // Run git blame in porcelain mode: every field is on its own line, so an
    // author with spaces or code with brackets cannot shift the parse.
    let output = Command::new("git")
        .current_dir(&ctx.root)
        .args([
            "-c",
            "core.quotepath=false",
            "blame",
            "--line-porcelain",
            "-L",
            "1,1000",
            "--",
            path,
        ])
        .output()
        .context("running git blame")?;

    let mut blame = Vec::new();
    if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout);
        let mut commit = String::new();
        let mut author = String::new();
        let mut author_time: i64 = 0;
        let mut author_tz = String::from("+0000");
        let mut final_line: usize = 0;
        for line in text.lines() {
            let header: Vec<&str> = line.split_whitespace().collect();
            let is_header = header.len() >= 3
                && header[0].len() >= 7
                && header[0]
                    .chars()
                    .all(|ch| ch.is_ascii_hexdigit() || ch == '^')
                && header[1].chars().all(|ch| ch.is_ascii_digit())
                && header[2].chars().all(|ch| ch.is_ascii_digit());
            if is_header {
                commit = header[0].trim_start_matches('^').to_string();
                final_line = header[2].parse().unwrap_or(0);
                author.clear();
                author_time = 0;
                author_tz = String::from("+0000");
            } else if let Some(rest) = line.strip_prefix("author ") {
                author = rest.to_string();
            } else if let Some(rest) = line.strip_prefix("author-time ") {
                author_time = rest.trim().parse::<i64>().unwrap_or(0);
            } else if let Some(rest) = line.strip_prefix("author-tz ") {
                author_tz = rest.trim().to_string();
            } else if let Some(content) = line.strip_prefix('\t') {
                blame.push(BlameEntry {
                    commit: commit.clone(),
                    author: author.clone(),
                    date: format_blame_date(author_time, &author_tz),
                    line: final_line,
                    content: content.to_string(),
                });
            }
        }
    }

    Ok(OwnersReport {
        path: path.to_string(),
        codeowners,
        blame,
    })
}

/// Format an epoch timestamp in the blame timezone the way `git blame` does.
fn format_blame_date(seconds: i64, tz: &str) -> String {
    let Some(utc) = chrono::DateTime::from_timestamp(seconds, 0) else {
        return String::new();
    };
    let sign = if tz.starts_with('-') { -1 } else { 1 };
    let digits: String = tz.chars().filter(|ch| ch.is_ascii_digit()).collect();
    let (hours, minutes) = if digits.len() >= 4 {
        (
            digits[..2].parse::<i32>().unwrap_or(0),
            digits[2..4].parse::<i32>().unwrap_or(0),
        )
    } else {
        (0, 0)
    };
    let offset_seconds = sign * (hours * 3600 + minutes * 60);
    match chrono::FixedOffset::east_opt(offset_seconds) {
        Some(offset) => utc
            .with_timezone(&offset)
            .format("%Y-%m-%d %H:%M:%S %z")
            .to_string(),
        None => utc.format("%Y-%m-%d %H:%M:%S +0000").to_string(),
    }
}

/// `memnoth kg dead-code` — unreferenced exports (dead code).
pub fn dead_code(ctx: &AppContext) -> Result<DeadCodeReport> {
    let graph = open_for_read(ctx)?;
    if graph.refs_truncated()? {
        // The reference pass hit its cap and left files out. A name with no
        // stored mention may still be used in one of those files, so listing
        // it as dead would be a false claim.
        return Ok(DeadCodeReport {
            exports: Vec::new(),
            total: 0,
            truncated: true,
        });
    }

    // Every declaration. `definitions_for(&[])` answers nothing by contract (an
    // empty name set is not a wildcard), so asking a whole-graph question that
    // way made this report say "no dead code" for every repository.
    let all_symbols = graph.all_symbols()?;
    let all_names: Vec<String> = all_symbols.iter().map(|s| s.name.clone()).collect();

    // A mention only counts as a use when it happens somewhere that does not
    // declare the name. An export referenced from its own file is still dead:
    // nothing outside can reach it.
    let declaring: HashMap<String, HashSet<String>> =
        all_symbols.iter().fold(HashMap::new(), |mut map, row| {
            map.entry(row.name.clone())
                .or_default()
                .insert(row.path.clone());
            map
        });
    let referenced: HashSet<String> = graph
        .refs_for(&all_names, MAX_REFS)?
        .into_iter()
        .filter(|row| {
            declaring
                .get(&row.name)
                .is_none_or(|files| !files.contains(&row.path))
        })
        .map(|row| row.name)
        .collect();

    // A module is the one kind the rule above gets wrong. `pub mod store;` is
    // reached through the crate's own module tree, and the only line that can
    // mention it by name is inside the file that declares it (`store::open` in
    // that same module). Discarding that mention made every self-contained
    // module read as "an export nothing outside reaches" — which is not even
    // the right question for a module, whose parent is the reachability edge.
    // The exception is scoped to `mod` so functions, types and constants keep
    // the stricter rule.
    let mut module_names: Vec<String> = all_symbols
        .iter()
        .filter(|row| row.kind == "mod")
        .map(|row| row.name.clone())
        .collect();
    module_names.sort();
    module_names.dedup();
    let module_used: HashSet<String> = if module_names.is_empty() {
        HashSet::new()
    } else {
        graph
            .refs_for(&module_names, MAX_REFS)?
            .into_iter()
            .filter(|row| {
                declaring
                    .get(&row.name)
                    .is_some_and(|files| files.contains(&row.path))
            })
            .map(|row| row.name)
            .collect()
    };

    // Find unreferenced public exports (functions, structs, enums, traits, etc.)
    let mut dead = Vec::new();
    for symbol in &all_symbols {
        // `exported` is what makes this a report instead of a list of every
        // local constant in the repository. Before it was stored, a frontend
        // repo produced 787 "unreferenced exports" that were function-locals.
        if symbol.exported
            // A method is reached through its type, not by its bare name: it is
            // not a module export, and counting `new` as dead in every crate
            // that defines one turned this report into noise (737 rows on this
            // repository).
            && symbol.container.is_none()
            && (extract::is_function_kind(symbol.kind.as_str())
                || matches!(
                    symbol.kind.as_str(),
                    "class" | "interface"
                        | "struct"
                        | "enum"
                        | "trait"
                        | "type"
                        | "const"
                        | "static"
                        | "mod"
                ))
            && !referenced.contains(&symbol.name)
            && !module_used.contains(&symbol.name)
            && symbol.name.len() >= MIN_REF_NAME_LEN
            && !symbol.name.starts_with('_')
        {
            dead.push(DeadExport {
                name: symbol.name.clone(),
                kind: symbol.kind.clone(),
                file: symbol.path.clone(),
                is_public: true,
                line: symbol.line,
            });
        }
    }

    dead.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));

    let total = dead.len();
    Ok(DeadCodeReport {
        exports: dead,
        total,
        truncated: false,
    })
}

/// `memnoth kg cycles` — import cycles.
pub fn cycles(ctx: &AppContext) -> Result<CyclesReport> {
    let graph = open_for_read(ctx)?;

    // A name declared in more than one file is not an edge. References are
    // textual, so `new` in one crate would otherwise "import" every other
    // crate's `new`, and the report opened with 2,156 one-symbol cycles.
    let all_symbols = graph.all_symbols()?;
    let mut declaring: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut by_path: HashMap<&str, Vec<&SymbolRow>> = HashMap::new();
    for symbol in &all_symbols {
        declaring
            .entry(symbol.name.as_str())
            .or_default()
            .insert(symbol.path.as_str());
        by_path
            .entry(symbol.path.as_str())
            .or_default()
            .push(symbol);
    }
    let unique = |name: &str| declaring.get(name).is_some_and(|files| files.len() == 1);

    // The edge is caller -> callee. Asking "who mentions this name" gives the
    // reverse direction, which turned every dependency into a backwards arrow.
    let container_of = |path: &str, line: usize| -> Option<&str> {
        by_path
            .get(path)?
            .iter()
            .filter(|symbol| symbol.line <= line && line <= symbol.end_line.max(symbol.line))
            .min_by_key(|symbol| symbol.end_line.saturating_sub(symbol.line))
            .map(|symbol| symbol.name.as_str())
    };

    let mut imports: HashMap<String, Vec<String>> = HashMap::new();
    for symbol in &all_symbols {
        if !unique(&symbol.name) {
            continue;
        }
        for row in graph.refs_for(std::slice::from_ref(&symbol.name), 1000)? {
            let Some(caller) = container_of(&row.path, row.line) else {
                continue;
            };
            if caller == row.name || !unique(caller) || !unique(&row.name) {
                continue;
            }
            imports
                .entry(caller.to_string())
                .or_default()
                .push(row.name);
        }
    }

    // Find cycles using DFS
    let mut cycles = Vec::new();
    let mut visited: HashSet<String> = HashSet::new();
    let mut rec_stack: HashSet<String> = HashSet::new();
    let mut path: Vec<String> = Vec::new();

    fn dfs(
        node: &str,
        imports: &HashMap<String, Vec<String>>,
        visited: &mut HashSet<String>,
        rec_stack: &mut HashSet<String>,
        path: &mut Vec<String>,
        cycles: &mut Vec<ImportCycle>,
    ) {
        visited.insert(node.to_string());
        rec_stack.insert(node.to_string());
        path.push(node.to_string());

        if let Some(neighbors) = imports.get(node) {
            for neighbor in neighbors {
                if !visited.contains(neighbor) {
                    dfs(neighbor, imports, visited, rec_stack, path, cycles);
                } else if rec_stack.contains(neighbor) {
                    // Found a cycle
                    if let Some(idx) = path.iter().position(|n| n == neighbor) {
                        let cycle = path[idx..].to_vec();
                        // A one-symbol "cycle" is a name mentioning itself, not
                        // an import loop a person can break.
                        if cycle.len() < 2 {
                            continue;
                        }
                        cycles.push(ImportCycle {
                            length: cycle.len(),
                            files: cycle.clone(),
                        });
                    }
                }
            }
        }

        rec_stack.remove(node);
        path.pop();
    }

    for node in imports.keys() {
        if !visited.contains(node) {
            dfs(
                node,
                &imports,
                &mut visited,
                &mut rec_stack,
                &mut path,
                &mut cycles,
            );
        }
    }

    // Deduplicate cycles
    cycles.sort_by_key(|a| a.length);
    cycles.dedup_by(|a, b| a.files == b.files);

    let total = cycles.len();
    Ok(CyclesReport { cycles, total })
}

/// `memnoth kg hotspots` — churn × complexity hotspots.
pub fn hotspots(ctx: &AppContext) -> Result<HotspotsReport> {
    use std::process::Command;

    let graph = open_for_read(ctx)?;

    // Get all files
    let files = graph.existing_files()?;

    // Get git log for churn (number of commits touching each file)
    let output = Command::new("git")
        .current_dir(&ctx.root)
        .args(["log", "--pretty=format:", "--name-only", "--", "."])
        .output()
        .context("running git log")?;

    let mut churn: HashMap<String, usize> = HashMap::new();
    if output.status.success() {
        for line in String::from_utf8(output.stdout).unwrap_or_default().lines() {
            let path = line.trim();
            if !path.is_empty() {
                *churn.entry(path.to_string()).or_insert(0) += 1;
            }
        }
    }

    let mut hotspots = Vec::new();
    for file in &files {
        let file_churn = churn.get(&file.path).copied().unwrap_or(0);
        if file_churn == 0 {
            continue;
        }

        // Complexity = number of symbols in file. By path: `file.path` is a
        // path, and `definitions_for` looks names up, so keying it by path
        // answered zero for every file and skipped them all.
        let symbols = graph
            .symbols_in_paths(std::slice::from_ref(&file.path))
            .unwrap_or_default();
        let complexity = symbols.len();

        if complexity == 0 {
            continue;
        }

        let score = (file_churn as f64 * complexity as f64).sqrt();

        hotspots.push(Hotspot {
            file: file.path.clone(),
            churn: file_churn,
            complexity,
            score,
            symbols: symbols.iter().map(|s| s.name.clone()).collect(),
        });
    }

    // Sort by score descending
    hotspots.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let total = hotspots.len();
    Ok(HotspotsReport { hotspots, total })
}

/// `memnoth kg unused-exports` — unused public exports (API hygiene).
pub fn unused_exports(ctx: &AppContext) -> Result<UnusedExportsReport> {
    let graph = open_for_read(ctx)?;

    // Same whole-graph read as `dead-code`: no empty name set, and a mention in
    // the declaring file is not a use by someone else.
    let all_symbols = graph.all_symbols()?;
    let all_names: Vec<String> = all_symbols.iter().map(|s| s.name.clone()).collect();
    let declaring: HashMap<String, HashSet<String>> =
        all_symbols.iter().fold(HashMap::new(), |mut map, row| {
            map.entry(row.name.clone())
                .or_default()
                .insert(row.path.clone());
            map
        });
    let referenced: HashSet<String> = graph
        .refs_for(&all_names, MAX_REFS)?
        .into_iter()
        .filter(|row| {
            declaring
                .get(&row.name)
                .is_none_or(|files| !files.contains(&row.path))
        })
        .map(|row| row.name)
        .collect();

    // Find unused public exports. Export status comes from the extractor, so a
    // TypeScript local is not mistaken for API surface.
    let mut unused = Vec::new();
    for symbol in &all_symbols {
        if symbol.exported
            && symbol.container.is_none()
            && !referenced.contains(&symbol.name)
            && symbol.name.len() >= MIN_REF_NAME_LEN
            && !symbol.name.starts_with('_')
        {
            unused.push(UnusedExport {
                name: symbol.name.clone(),
                kind: symbol.kind.clone(),
                file: symbol.path.clone(),
                line: symbol.line,
                visibility: "exported".to_string(),
            });
        }
    }

    unused.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));

    let total = unused.len();
    Ok(UnusedExportsReport {
        exports: unused,
        total,
    })
}

/// `memnoth kg deps` — import graph for a file.
///
/// Both directions are file questions, answered by path first: the argument
/// is resolved to stored paths (`workspace_relative` + `match_paths`, as
/// `outline` does), declarations are read with `symbols_in_paths`, and only
/// then are names used to walk mentions. Passing the path itself to a name
/// lookup found no declarations, so both lists were always empty.
pub fn deps(ctx: &AppContext, file: &str) -> Result<DepsReport> {
    let graph = open_for_read(ctx)?;
    let wanted = workspace_relative(&ctx.root, file);
    let paths = match_paths(&graph, &wanted);
    let path_set: HashSet<&str> = paths.iter().map(String::as_str).collect();

    let symbols = graph.symbols_in_paths(&paths).unwrap_or_default();
    let mut own_names: Vec<String> = Vec::new();
    let mut declaring: HashMap<String, Vec<String>> = HashMap::new();
    for symbol in &symbols {
        if !own_names.contains(&symbol.name) {
            own_names.push(symbol.name.clone());
        }
        let targets = declaring.entry(symbol.name.clone()).or_default();
        if !targets.contains(&symbol.path) {
            targets.push(symbol.path.clone());
        }
    }

    // `imported_by`: another file mentions a name this file declares. The
    // edge points from the mentioning file into this one, at the mention line.
    let mut imported_by = Vec::new();
    if !own_names.is_empty() {
        for ref_row in graph.refs_for(&own_names, MAX_REFS)? {
            if path_set.contains(ref_row.path.as_str()) {
                continue;
            }
            if let Some(targets) = declaring.get(&ref_row.name) {
                for target in targets {
                    imported_by.push(ImportEdge {
                        from: ref_row.path.clone(),
                        to: target.clone(),
                        kind: "reference".to_string(),
                        line: ref_row.line,
                    });
                }
            }
        }
    }
    imported_by.sort_by(|a, b| {
        a.from
            .cmp(&b.from)
            .then(a.to.cmp(&b.to))
            .then(a.line.cmp(&b.line))
    });
    imported_by.dedup_by(|a, b| a.from == b.from && a.to == b.to && a.line == b.line);

    // `imports`: this file mentions a name declared in another file. The
    // edge points from this file to the declaring file, at the mention line.
    // A name declared in several files yields one edge per declaring file:
    // the graph records mentions, not resolution, so it cannot pick one.
    let mut imports = Vec::new();
    let mentions = graph.refs_in_paths(&paths, MAX_REFS)?;
    let mut mentioned: Vec<String> = Vec::new();
    for row in &mentions {
        if !mentioned.contains(&row.name) {
            mentioned.push(row.name.clone());
        }
    }
    if !mentioned.is_empty() {
        let mut targets: HashMap<String, Vec<String>> = HashMap::new();
        for definition in graph.definitions_for(&mentioned)? {
            let files = targets.entry(definition.name).or_default();
            if !files.contains(&definition.path) {
                files.push(definition.path);
            }
        }
        let mut seen: HashSet<(String, String, usize)> = HashSet::new();
        for row in &mentions {
            let Some(target_paths) = targets.get(&row.name) else {
                continue;
            };
            for target in target_paths {
                if path_set.contains(target.as_str()) {
                    continue;
                }
                if seen.insert((row.path.clone(), target.clone(), row.line)) {
                    imports.push(ImportEdge {
                        from: row.path.clone(),
                        to: target.clone(),
                        kind: "reference".to_string(),
                        line: row.line,
                    });
                }
            }
        }
    }
    imports.sort_by(|a, b| {
        a.to.cmp(&b.to)
            .then(a.from.cmp(&b.from))
            .then(a.line.cmp(&b.line))
    });

    Ok(DepsReport {
        file: if paths.len() == 1 {
            paths[0].clone()
        } else {
            wanted
        },
        imports,
        imported_by,
    })
}

/// `memnoth kg query` — Graph DSL query.
pub fn query(ctx: &AppContext, expr: &str) -> Result<QueryReport> {
    let graph = open_for_read(ctx)?;

    let expr = expr.trim();
    let mut results = Vec::new();

    // Simple DSL: "kind:function", "file:path", "name:pattern", "refs:name", "callers:name"
    for part in expr.split_whitespace() {
        if let Some((prefix, value)) = part.split_once(':') {
            match prefix {
                "kind" => {
                    // `definitions_for(&[])` means "no names", not "all names":
                    // asking it for a kind filter returned an empty list for
                    // every kind the graph had. `all_symbols` is the wildcard.
                    let all_symbols = graph.all_symbols()?;
                    for symbol in all_symbols {
                        if symbol.kind == value {
                            results.push(QueryResult {
                                symbol: symbol.name,
                                kind: symbol.kind,
                                file: symbol.path,
                                line: symbol.line,
                                metadata: serde_json::json!({ "context": format!("kind:{}", value) }),
                            });
                        }
                    }
                }
                "file" => {
                    // A path is not a name. `match_paths` accepts an exact
                    // stored path or an unambiguous suffix of one.
                    let paths = match_paths(&graph, &workspace_relative(&ctx.root, value));
                    let symbols = graph.symbols_in_paths(&paths)?;
                    for symbol in symbols {
                        results.push(QueryResult {
                            symbol: symbol.name,
                            kind: symbol.kind,
                            file: symbol.path,
                            line: symbol.line,
                            metadata: serde_json::json!({ "context": format!("file:{}", value) }),
                        });
                    }
                }
                "name" => {
                    let symbols = graph.like_name(value, MAX_SEARCH_SCAN)?;
                    for symbol in symbols {
                        results.push(QueryResult {
                            symbol: symbol.name,
                            kind: symbol.kind,
                            file: symbol.path,
                            line: symbol.line,
                            metadata: serde_json::json!({ "context": format!("name:{}", value) }),
                        });
                    }
                }
                "refs" => {
                    let refs = graph.refs_for(&[value.to_string()], MAX_IMPACT_REFS)?;
                    for ref_row in refs {
                        results.push(QueryResult {
                            symbol: ref_row.name,
                            kind: "reference".to_string(),
                            file: ref_row.path,
                            line: ref_row.line,
                            metadata: serde_json::json!({ "context": format!("refs:{}", value) }),
                        });
                    }
                }
                "callers" => {
                    let mut line_cache = LineCache::new(&ctx.root);
                    let callers = find_callers(
                        &graph,
                        &[value.to_string()],
                        &mut line_cache,
                        MAX_IMPACT_REFS,
                    )?;
                    for hit in callers {
                        results.push(QueryResult {
                            symbol: hit.context.clone(),
                            kind: "caller".to_string(),
                            file: hit.path,
                            line: hit.line,
                            metadata: serde_json::json!({ "context": format!("callers:{}", value) }),
                        });
                    }
                }
                _ => {}
            }
        }
    }

    // A bare word is the question people actually type (`kg query Globe`). Before
    // this, only `prefix:value` parts were read, so a plain name matched nothing
    // and looked like a broken index rather than unparsed input.
    let known = ["kind", "file", "name", "refs", "callers"];
    let interpreted = expr.split_whitespace().any(|part| {
        part.split_once(':')
            .is_some_and(|(prefix, _)| known.contains(&prefix))
    });
    if !interpreted && !expr.is_empty() {
        for symbol in graph.like_name(expr, MAX_SEARCH_SCAN)? {
            results.push(QueryResult {
                symbol: symbol.name,
                kind: symbol.kind,
                file: symbol.path,
                line: symbol.line,
                metadata: serde_json::json!({ "context": "name-search" }),
            });
        }
    }

    Ok(QueryReport {
        expr: expr.to_string(),
        count: results.len(),
        results,
    })
}

fn last_segment(symbol: &str) -> Option<&str> {
    symbol
        .rsplit_once("::")
        .map(|(_, last)| last)
        .or_else(|| symbol.rsplit_once('.').map(|(_, last)| last))
}

/// Whether a path looks like a test, by the conventions every ecosystem shares.
fn is_test_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    // Paths here are workspace-relative, so a top-level `tests/` has no leading
    // separator to match. Both shapes are tested: the relative one is what the
    // index stores, the containing one is what a deeper fixture looks like.
    path.starts_with("tests/")
        || path.starts_with("test/")
        || path.contains("/tests/")
        || path.contains("/test/")
        || path.contains("__tests__")
        || path.contains("/spec/")
        || name.starts_with("test_")
        || name.ends_with("_test.rs")
        || name.ends_with("_test.go")
        || name.ends_with("_test.py")
        || name.ends_with(".test.ts")
        || name.ends_with(".test.tsx")
        || name.ends_with(".test.js")
        || name.ends_with(".spec.ts")
        || name.ends_with(".spec.tsx")
        || name.ends_with(".spec.js")
}

/// Test functions inside `#[cfg(test)]` blocks of one file that name `names`.
///
/// A unit test lives beside the code it covers, so no separate test path mentions
/// the symbol and the by-path list cannot see it. The index stores declarations,
/// not cfg attributes, so the declaring file is read and the block is found by
/// braces; a function is only reported when its body names the symbol, because a
/// `mod tests` that never mentions it is not coverage of it. Reported as
/// `coverage_type: "inline"` so a caller can tell it from a file under `tests/`.
fn inline_tests_in(root: &Path, relative: &str, names: &[String]) -> Vec<TestCoverage> {
    let Ok(text) = std::fs::read_to_string(root.join(relative)) else {
        return Vec::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();

    let mut index = 0usize;
    while index < lines.len() {
        if !lines[index].contains("#[cfg(test)]") {
            index += 1;
            continue;
        }
        // The attribute owns the `mod` under it; doc comments and other
        // attributes may sit between, so a few lines are allowed.
        let mut module_line = None;
        for offset in 0..4 {
            let Some(candidate) = lines.get(index + offset) else {
                break;
            };
            let trimmed = candidate.trim_start();
            let is_module = trimmed.starts_with("mod ")
                || trimmed.starts_with("pub mod ")
                || trimmed.starts_with("pub(crate) mod ")
                || trimmed.starts_with("pub(super) mod ");
            if is_module {
                module_line = Some(index + offset);
                break;
            }
        }
        let Some(module_line) = module_line else {
            index += 1;
            continue;
        };
        if !lines[module_line].contains('{') {
            // `#[cfg(test)] mod tests;` — the tests are in another file, which
            // the by-path list already covers.
            index = module_line + 1;
            continue;
        }

        // The module's body, by braces: from its `{` to the matching `}`.
        let mut depth = 0i32;
        let mut opened = false;
        let mut end = lines.len();
        for (cursor, line) in lines.iter().enumerate().skip(module_line) {
            for ch in line.chars() {
                match ch {
                    '{' => {
                        depth += 1;
                        opened = true;
                    }
                    '}' => depth -= 1,
                    _ => {}
                }
            }
            if opened && depth <= 0 {
                end = cursor;
                break;
            }
        }

        let mut functions: Vec<(String, usize)> = Vec::new();
        for (cursor, line) in lines.iter().enumerate().take(end).skip(module_line + 1) {
            let trimmed = line.trim_start();
            let rest = trimmed
                .strip_prefix("pub(crate) ")
                .or_else(|| trimmed.strip_prefix("pub(super) "))
                .or_else(|| trimmed.strip_prefix("pub "))
                .or_else(|| trimmed.strip_prefix("async "))
                .unwrap_or(trimmed);
            let Some(rest) = rest.strip_prefix("fn ") else {
                continue;
            };
            let name: String = rest
                .chars()
                .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
                .collect();
            if !name.is_empty() {
                functions.push((name, cursor));
            }
        }

        for (position, (name, line_index)) in functions.iter().enumerate() {
            let body_end = functions
                .get(position + 1)
                .map(|(_, next)| *next)
                .unwrap_or(end);
            let mentions = lines[*line_index + 1..body_end]
                .iter()
                .any(|text| mentions_name(text, names));
            if mentions {
                out.push(TestCoverage {
                    path: relative.to_string(),
                    line: *line_index + 1,
                    test_name: name.clone(),
                    coverage_type: "inline".to_string(),
                });
            }
        }

        index = end.max(module_line + 1);
    }

    out
}

/// Whether one source line names any of `names` as a whole identifier.
fn mentions_name(text: &str, names: &[String]) -> bool {
    let boundary = |ch: Option<char>| ch.is_none_or(|c| !c.is_alphanumeric() && c != '_');
    names.iter().any(|name| {
        if name.is_empty() {
            return false;
        }
        let mut from = 0usize;
        while let Some(found) = text[from..].find(name.as_str()) {
            let start = from + found;
            let end = start + name.len();
            from = end;
            if boundary(text[..start].chars().last()) && boundary(text[end..].chars().next()) {
                return true;
            }
        }
        false
    })
}

/// One file's mention rows, bounded by the caller's remaining budget.
fn scan_refs(
    text: &str,
    symbols: &[ExtractedSymbol],
    names: &HashSet<String>,
    budget: usize,
) -> Vec<(String, usize, Option<String>)> {
    if budget == 0 {
        return Vec::new();
    }
    static IDENTIFIER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[\p{L}_][\p{L}\p{N}_]*").expect("identifier pattern is valid")
    });

    let declared: HashSet<(usize, &str)> = symbols
        .iter()
        .map(|symbol| (symbol.line, symbol.name.as_str()))
        .collect();
    let ranges: Vec<(usize, usize, &str)> = symbols
        .iter()
        .map(|symbol| {
            (
                symbol.line,
                symbol.end_line.max(symbol.line),
                symbol.name.as_str(),
            )
        })
        .collect();

    let mut out = Vec::new();
    for (offset, line) in text.lines().enumerate() {
        let line_number = offset + 1;
        let line = code_part(line);
        if line.trim().is_empty() {
            continue;
        }
        for found in IDENTIFIER.find_iter(line) {
            if out.len() >= budget {
                return out;
            }
            let name = found.as_str();
            if name.len() < MIN_REF_NAME_LEN
                || KEYWORDS.contains(&name)
                || !names.contains(name)
                || declared.contains(&(line_number, name))
            {
                continue;
            }
            out.push((
                name.to_string(),
                line_number,
                enclosing(&ranges, line_number),
            ));
        }
    }
    out
}

/// The code part of one line: a mention inside a comment is not a call.
///
/// Scanning whole lines made every doc comment a reference — `kg callers` listed
/// prose lines as callers and each blast radius counted them — so a comment-only
/// line is dropped and a trailing `//` comment is cut, unless the `//` sits
/// inside a double-quoted string (a URL, usually). A block comment that spans
/// lines is still scanned on the lines that do not start with `*`.
fn code_part(line: &str) -> &str {
    let trimmed = line.trim_start();
    if trimmed.starts_with('*') || (trimmed.starts_with('#') && !trimmed.starts_with("#[")) {
        return "";
    }
    let bytes = line.as_bytes();
    let mut in_string = false;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            if byte == b'\\' {
                index += 1;
            } else if byte == b'"' {
                in_string = false;
            }
        } else if byte == b'"' {
            in_string = true;
        } else if byte == b'/' && bytes.get(index + 1) == Some(&b'/') {
            return &line[..index];
        }
        index += 1;
    }
    line
}

/// The innermost declaration containing `line`, if any.
fn enclosing(ranges: &[(usize, usize, &str)], line: usize) -> Option<String> {
    ranges
        .iter()
        .filter(|(start, end, _)| *start <= line && line <= *end)
        .min_by_key(|(start, end, _)| end - start)
        .map(|(_, _, name)| (*name).to_string())
}

/// A file or directory argument as the graph stores it.
///
/// Rows are workspace-relative with forward slashes, but a shell argument is
/// whatever the user typed: `./src/a.ts`, `src\a.ts`, or an absolute path
/// inside the workspace. All three have to become one string before they can
/// join a stored row, and the absolute form also has to survive the `..` a
/// `--root` may carry.
fn workspace_relative(root: &Path, given: &str) -> String {
    let given = given.trim().replace('\\', "/");
    // One leading `./` only. `trim_start_matches("./")` also ate the start of a
    // dotfile — `.github/workflows` became `github/workflows` — and left `.`
    // alone, so `kg tree .` matched no stored path.
    let trimmed = given.strip_prefix("./").unwrap_or(&given);
    let trimmed = trimmed.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return String::new();
    }
    let trimmed = trimmed.to_string();
    if !Path::new(&trimmed).is_absolute() {
        return trimmed;
    }
    let root_absolute = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let file_absolute = Path::new(&trimmed)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(&trimmed));
    match file_absolute.strip_prefix(&root_absolute) {
        Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
        Err(_) => trimmed,
    }
}

/// Walk the workspace and read every file this build indexes.
///
/// One collector now decides what exists: `kg_index` in the MCP server,
/// `CliGraph::staleness` and this function all call `indexable_files`. The
/// walker already applies the hidden rule, `.gitignore`, the skip segments and
/// the size cap, so there is no second filter here to drift from those.
fn walk(root: &Path) -> (Vec<SourceFile>, Vec<String>) {
    let mut files = Vec::new();
    let (indexable, reported_skipped) = memnoth_codegraph::indexable_files_report(root);
    let mut skipped_oversized: Vec<String> =
        reported_skipped.into_iter().map(|file| file.path).collect();
    for relative in indexable {
        if should_skip(&relative) {
            continue;
        }
        let path = root.join(&relative);
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        if metadata.len() > MAX_FILE_BYTES {
            skipped_oversized.push(relative);
            continue;
        }
        files.push(SourceFile {
            language: extract::language_for(&relative),
            relative,
            bytes: metadata.len() as i64,
            mtime_ms: mtime_ms(&metadata),
            path,
        });
    }
    files.sort_by(|a, b| a.relative.cmp(&b.relative));
    skipped_oversized.sort();
    skipped_oversized.dedup();
    (files, skipped_oversized)
}

/// Whether a path is machine output rather than something a person wrote.
///
/// These files still contribute declarations — `api.gen.ts` is real API surface
/// worth finding — but not mentions: a generated module repeats every name it
/// imports thousands of times, and that is the bulk of a misleading `impact`.
fn is_generated(relative_path: &str) -> bool {
    let lower = relative_path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    name.contains(".gen.")
        || name.contains(".generated.")
        || name.contains(".min.")
        || name.ends_with(".map")
        || matches!(
            name,
            "package-lock.json"
                | "pnpm-lock.yaml"
                | "yarn.lock"
                | "bun.lockb"
                | "cargo.lock"
                | "composer.lock"
                | "poetry.lock"
        )
}

/// Paths the walker returns but this graph never wants.
///
/// The list, the hidden-file rule and `.gitignore` are shared with the MCP
/// readers, so an indexed file cannot be invisible to `kg_status` or a new
/// file can read as "no change" on one surface and "stale" on the other.
fn should_skip(relative_path: &str) -> bool {
    memnoth_codegraph::skipped_path(relative_path)
}

fn mtime_ms(metadata: &std::fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// The graph's schema version and recorded root, when it has a readable one.
fn preflight(path: &Path) -> Option<(i64, Option<String>)> {
    if !path.is_file() {
        return None;
    }
    let graph = Graph::open_readonly(path).ok()?;
    if !graph.schema_present() {
        return Some((0, None));
    }
    let version = graph.get_meta("schema").ok().flatten()?.parse().ok()?;
    let root = graph.get_meta("root").ok().flatten();
    Some((version, root))
}

/// How many files on disk differ from the graph's rows.
///
/// Metadata only: `status` must be cheap enough to run from `doctor`.
fn stale_files(ctx: &AppContext, graph: &Graph) -> Result<(usize, bool)> {
    // The same walk `walk()` uses for an index: the readability and size checks
    // are inside `indexable_files`, so a binary blob the indexer refuses cannot
    // make this count permanently non-zero, and a hidden or ignored file cannot
    // make one surface report a change the other does not see.
    let mut on_disk: BTreeMap<String, (i64, i64, std::path::PathBuf)> = BTreeMap::new();
    for relative in memnoth_codegraph::indexable_files(&ctx.root) {
        if should_skip(&relative) {
            continue;
        }
        let path = ctx.root.join(&relative);
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
            continue;
        }
        on_disk.insert(relative, (metadata.len() as i64, mtime_ms(&metadata), path));
    }

    let mut stale = 0usize;
    let mut truncated = false;
    let mut known: BTreeSet<String> = BTreeSet::new();
    for (checked, row) in graph.existing_files()?.into_iter().enumerate() {
        if checked >= MAX_STALENESS_STATS {
            truncated = true;
            break;
        }
        known.insert(row.path.clone());
        match on_disk.get(&row.path) {
            // A second of slack keeps a file written in the same second it was
            // indexed from reading as changed forever. A size change is still
            // a change even inside that window.
            Some((bytes, mtime, _))
                if *bytes == row.bytes && (*mtime - row.mtime_ms).abs() <= 1000 => {}
            _ => stale += 1,
        }
    }
    for (path, (_, _, full)) in &on_disk {
        if known.contains(path) {
            continue;
        }
        // Only a file the indexer would actually read counts as an addition.
        if read_text_file(full).is_some() {
            stale += 1;
        }
    }
    Ok((stale, truncated))
}

fn root_label(root: &Path) -> String {
    root.display().to_string().replace('\\', "/")
}

/// Whether a source line mentions `name` in a call position.
///
/// The graph stores where a name appears, not what it binds to, so this is a
/// lexical reading of the one line: `name(` is a call site, `name<…>(` is a call
/// site with an explicit type argument, and `fn name(`, `name,` or `: name>` are
/// not. It deliberately does not try to resolve shadowing — the reports that use
/// it already say they are blast-radius evidence, and this narrows that evidence
/// without upgrading it.
fn is_call_shaped(source: &str, name: &str) -> bool {
    // The MCP `kg_explore` and `kg_callees` answers use the same test. Keeping
    // this thin wrapper lets the existing tests exercise the shared rule from
    // the CLI side as well.
    memnoth_codegraph::is_call_shaped(source, name)
}

/// Source lines for impact context, read once per file touched.
struct LineCache<'a> {
    root: &'a Path,
    files: HashMap<String, Vec<String>>,
}

impl<'a> LineCache<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            files: HashMap::new(),
        }
    }

    /// The line exactly as written (trimmed, not shortened).
    ///
    /// Classification needs the real text: the display copy is ellipsized, and a
    /// call whose `(` falls past the cut would read as a plain mention.
    fn raw(&mut self, relative: &str, line: usize) -> Option<String> {
        let path: PathBuf = self.root.join(relative);
        let lines =
            self.files.entry(relative.to_string()).or_insert_with(
                || match std::fs::read_to_string(&path) {
                    Ok(text) => text.lines().map(str::to_string).collect(),
                    Err(_) => Vec::new(),
                },
            );
        lines
            .get(line.saturating_sub(1))
            .map(|text| text.trim().to_string())
    }

    fn get(&mut self, relative: &str, line: usize) -> Option<String> {
        let path: PathBuf = self.root.join(relative);
        let lines =
            self.files.entry(relative.to_string()).or_insert_with(
                || match std::fs::read_to_string(&path) {
                    Ok(text) => text.lines().map(str::to_string).collect(),
                    Err(_) => Vec::new(),
                },
            );
        lines
            .get(line.saturating_sub(1))
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
            .map(|text| crate::output::ellipsize(&text, 110))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One question per review, and the revision lands in the diff range.
    ///
    /// This is the part of `review` that can be wrong without git: the flags are
    /// turned into a command line here, before anything runs.
    #[test]
    fn a_review_asks_one_question_at_a_time() {
        assert!(
            review_git_args(true, Some("main")).is_err(),
            "--staged plus --base must be refused, not silently resolved"
        );

        // Three dots: what this branch adds, not the base branch's own changes.
        assert_eq!(
            review_git_args(false, Some("main")).unwrap().join(" "),
            "diff --name-status main...HEAD"
        );
        assert!(
            review_git_args(false, Some("  ")).is_err(),
            "a blank revision is not a revision"
        );
        assert_eq!(
            review_git_args(true, None).unwrap().join(" "),
            "diff --cached --name-status"
        );
        assert_eq!(
            review_git_args(false, None).unwrap().join(" "),
            "diff --name-status"
        );
    }

    #[test]
    fn name_status_keeps_deletions_and_opens_renames_at_the_new_path() {
        assert_eq!(
            parse_name_status("M\tsrc/lib.rs"),
            Some(("M".into(), "src/lib.rs".into()))
        );
        assert_eq!(
            parse_name_status("D\tsrc/gone.rs"),
            Some(("D".into(), "src/gone.rs".into()))
        );
        // A rename is two paths; the reviewer opens the destination.
        assert_eq!(
            parse_name_status("R100\tsrc/old.rs\tsrc/new.rs"),
            Some(("R100".into(), "src/new.rs".into()))
        );
        assert_eq!(parse_name_status(""), None);
        assert_eq!(change_type("D"), "deleted");
        assert_eq!(change_type("A"), "added");
        assert_eq!(change_type("R100"), "renamed");
        assert_eq!(change_type("M"), "modified");
    }

    /// Run git, failing the test with the command on a non-zero status.
    fn git(root: &std::path::Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .status()
            .expect("git is installed");
        assert!(status.success(), "git {args:?} failed");
    }

    /// The T2 gate: a deletion must not read as "nothing affected".
    ///
    /// The symbol rows live in the graph, which still has them after the file
    /// is gone — so the review can name the symbol and the test that mentions
    /// it. This is the case `--name-only` made invisible and an empty
    /// `impacted_tests` used to contradict.
    #[test]
    fn a_deleted_symbol_still_shows_the_tests_that_mention_it() {
        let (dir, ctx) = fixture();
        let root = dir.path();
        git(root, &["init", "-q"]);
        git(root, &["add", "--", "src", "tests"]);
        git(
            root,
            &[
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=T",
                "commit",
                "-qm",
                "base",
            ],
        );
        index(&ctx, false, true, &mut |_| {}).unwrap();

        std::fs::remove_file(root.join("src/lib.rs")).unwrap();
        git(root, &["add", "-A", "--", "src", "tests"]);
        git(
            root,
            &[
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=T",
                "commit",
                "-qm",
                "delete",
            ],
        );

        let report = review(&ctx, false, Some("HEAD~1")).expect("review runs");
        let change = report
            .changes
            .iter()
            .find(|change| change.file == "src/lib.rs")
            .expect("a deleted file is still a change");
        assert_eq!(change.change_type, "deleted");
        assert!(
            change.symbols.iter().any(|symbol| symbol.name == "callee"),
            "deleted symbols stay visible: {:?}",
            change.symbols
        );
        assert!(
            change.impacted_tests.contains(&"tests/it.rs".to_string()),
            "the test that mentions the symbol is named: {:?}",
            change.impacted_tests
        );
    }

    fn context(root: PathBuf) -> AppContext {
        AppContext {
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            graph_path: root.join(".memnoth").join("graph.db"),
            home: root.join("home"),
            vault_path: root.join("home").join("vault.db"),
            namespace: "default".to_string(),
            sessions_dir: root.join("home").join("sessions"),
            config_path: root.join("home").join("config.toml"),
            exe_path: PathBuf::from("memnoth"),
            config: crate::context::Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            root,
        }
    }

    fn fixture() -> (tempfile::TempDir, AppContext) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join("tests")).unwrap();
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn callee(value: u32) -> u32 {\n    value + 1\n}\n\npub fn caller() -> u32 {\n    callee(1)\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/other.rs"),
            "pub fn other() -> u32 {\n    crate::caller()\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("tests/it.rs"),
            "fn it_works() {\n    assert_eq!(crate::callee(1), 2);\n}\n",
        )
        .unwrap();
        let ctx = context(dir.path().to_path_buf());
        (dir, ctx)
    }

    #[test]
    fn an_index_finds_declarations_and_their_mentions() {
        let (_dir, ctx) = fixture();
        let report = index(&ctx, false, true, &mut |_| {}).unwrap();
        assert!(report.files >= 3, "{}", report.files);
        assert!(report.symbols >= 4, "{}", report.symbols);
        assert!(report.references >= 3, "{}", report.references);
        assert!(!report.embedded);

        let callee = impact(&ctx, "callee", 1).unwrap();
        assert!(callee.resolved);
        assert_eq!(callee.definitions.len(), 1);
        assert_eq!(callee.definitions[0].path, "src/lib.rs");
        let files: Vec<&str> = callee
            .references
            .iter()
            .map(|hit| hit.path.as_str())
            .collect();
        assert!(files.contains(&"src/lib.rs"), "{files:?}");
        assert!(files.contains(&"tests/it.rs"), "{files:?}");
        assert!(
            callee.tests.contains(&"tests/it.rs".to_string()),
            "{:?}",
            callee.tests
        );

        // `src/other.rs` mentions `caller`, not `callee` — a reference row must
        // follow the name, not the file.
        let caller = impact(&ctx, "caller", 1).unwrap();
        assert!(
            caller
                .references
                .iter()
                .any(|hit| hit.path == "src/other.rs"),
            "{:?}",
            caller.references
        );
    }

    #[test]
    fn an_unqualified_name_resolves_to_a_qualified_declaration() {
        let (dir, ctx) = fixture();
        std::fs::write(
            dir.path().join("src/other.rs"),
            "pub mod store {\n    pub fn open_vault() -> u32 {\n        1\n    }\n}\n",
        )
        .unwrap();
        index(&ctx, true, true, &mut |_| {}).unwrap();
        let qualified = impact(&ctx, "open_vault", 1).unwrap();
        assert!(qualified.resolved);
        assert_eq!(qualified.definitions.len(), 1);
    }

    #[test]
    fn an_unknown_symbol_is_reported_unresolved_not_invented() {
        let (_dir, ctx) = fixture();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let report = impact(&ctx, "no_such_symbol_anywhere", 1).unwrap();
        assert!(!report.resolved);
        assert!(report.definitions.is_empty());
        assert!(report.references.is_empty());
        assert_eq!(report.files, 0);
    }

    #[test]
    fn a_file_the_indexer_cannot_read_is_not_counted_as_new() {
        let (dir, ctx) = fixture();
        // Non-UTF-8 bytes: the walker sees the file, the indexer refuses it. If
        // `status` compared only paths, this would read as stale forever.
        std::fs::write(dir.path().join("src/blob.rs"), [0xff, 0xfe, 0x00, 0x01]).unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        assert_eq!(super::status(&ctx).unwrap().stale_files, 0);
    }

    #[test]
    fn status_reports_staleness_after_a_file_changes() {
        let (dir, ctx) = fixture();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let status = super::status(&ctx).unwrap();
        assert!(status.indexed);
        assert_eq!(status.stale_files, 0);

        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn callee(value: u32) -> u32 {\n    value + 2\n}\n",
        )
        .unwrap();
        let status = super::status(&ctx).unwrap();
        assert!(status.stale_files >= 1, "{}", status.stale_files);
    }

    #[test]
    fn callees_skip_plain_mentions_before_applying_the_limit() {
        let (dir, ctx) = fixture();
        std::fs::write(
            dir.path().join("src/calls.rs"),
            "fn target() {}\nfn launch() {\n    let _first = target;\n    let _second = target;\n    target();\n}\n",
        )
        .unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let outgoing = callees(&ctx, "launch", 1).unwrap();
        assert_eq!(outgoing.callees.len(), 1);
        assert_eq!(outgoing.callees[0].line, 5);
        assert!(!outgoing.truncated);
        assert_eq!(refs(&ctx, "target", 10).unwrap().references.len(), 3);
    }

    #[test]
    fn full_pages_are_truncated_only_when_another_hit_exists() {
        let (_dir, ctx) = fixture();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        assert!(!refs(&ctx, "callee", 2).unwrap().truncated);
        assert!(refs(&ctx, "callee", 1).unwrap().truncated);
        assert!(!callers(&ctx, "callee", 2).unwrap().truncated);
        assert!(callers(&ctx, "callee", 1).unwrap().truncated);
        assert!(!callees(&ctx, "caller", 1).unwrap().truncated);
        assert!(!callees(&ctx, "callee", 0).unwrap().truncated);
        let empty = callees(&ctx, "caller", 0).unwrap();
        assert!(empty.callees.is_empty());
        assert!(empty.truncated);
    }

    #[test]
    fn callees_are_scoped_to_the_declaration_not_to_the_file() {
        let (_dir, ctx) = fixture();
        index(&ctx, false, true, &mut |_| {}).unwrap();

        // Both declarations live in `src/lib.rs`; a file-level co-occurrence
        // list would give both of them the same answer.
        let caller = callees(&ctx, "caller", 50).unwrap();
        assert!(
            caller
                .callees
                .iter()
                .any(|hit| hit.context.contains("callee") && hit.call_shaped),
            "caller calls callee: {:?}",
            caller.callees
        );
        let callee = callees(&ctx, "callee", 50).unwrap();
        assert!(
            !callee
                .callees
                .iter()
                .any(|hit| hit.context.contains("caller")),
            "callee does not call caller just because they share a file: {:?}",
            callee.callees
        );
    }

    #[test]
    fn incremental_index_keeps_unaffected_references_and_finds_new_targets() {
        let (dir, ctx) = fixture();
        std::fs::write(
            dir.path().join("src/pending.rs"),
            "fn pending() { added(); }\n",
        )
        .unwrap();
        let first = index(&ctx, false, true, &mut |_| {}).unwrap();

        std::fs::write(dir.path().join("src/new.rs"), "pub fn added() {}\n").unwrap();
        let updated = index(&ctx, false, true, &mut |_| {}).unwrap();
        assert!(!updated.full);
        assert_eq!(refs(&ctx, "added", 10).unwrap().references.len(), 1);
        assert_eq!(refs(&ctx, "callee", 10).unwrap().references.len(), 2);
        assert_eq!(updated.references, first.references + 1);
        let rebuilt = index(&ctx, true, true, &mut |_| {}).unwrap();
        assert_eq!(updated.references, rebuilt.references);
    }

    #[test]
    fn the_second_run_with_no_changes_does_not_rebuild() {
        let (_dir, ctx) = fixture();
        let first = index(&ctx, false, true, &mut |_| {}).unwrap();
        let second = index(&ctx, false, true, &mut |_| {}).unwrap();
        assert!(!second.full);
        assert_eq!(first.symbols, second.symbols);
        assert_eq!(first.references, second.references);
        assert!(second.built_at_ms >= first.built_at_ms);
    }

    #[test]
    fn a_full_run_discards_and_rebuilds_equal_counts() {
        let (_dir, ctx) = fixture();
        let first = index(&ctx, false, true, &mut |_| {}).unwrap();
        let full = index(&ctx, true, true, &mut |_| {}).unwrap();
        assert!(full.full);
        assert_eq!(first.symbols, full.symbols);
        assert_eq!(first.files, full.files);
    }

    #[test]
    fn search_ranks_exact_and_prefix_hits_before_the_scan_cutoff() {
        let (dir, ctx) = fixture();
        let mut source: String = (0..MAX_SEARCH_SCAN)
            .map(|i| format!("fn a{i}_needle() {{}}\n"))
            .collect();
        source.push_str("fn needle_extra() {}\nfn needle() {}\n");
        std::fs::write(dir.path().join("src/many.rs"), source).unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let hits = search(&ctx, &["NEEDLE".into()], 2).unwrap();
        assert_eq!(hits[0].name, "needle");
        assert_eq!(hits[1].name, "needle_extra");
    }

    #[test]
    fn search_ranks_an_exact_name_first() {
        let (dir, ctx) = fixture();
        std::fs::write(
            dir.path().join("src/more.rs"),
            "pub fn callee_extra() {\n}\n",
        )
        .unwrap();
        index(&ctx, true, true, &mut |_| {}).unwrap();
        let hits = search(&ctx, &["callee".to_string()], 10).unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].name, "callee");
        assert!(
            hits.iter().any(|hit| hit.name == "callee_extra"),
            "{hits:?}"
        );
    }

    #[test]
    fn a_missing_graph_asks_for_an_index_instead_of_answering_empty() {
        let (dir, ctx) = fixture();
        let error = impact(&ctx, "callee", 1).unwrap_err().to_string();
        assert!(error.contains("memnoth kg index"), "{error}");
        assert!(!ctx.graph_path.exists());
        drop(dir);
    }

    #[test]
    fn status_render_says_when_the_check_was_capped_or_the_root_was_wrong() {
        let (_dir, ctx) = fixture();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let mut status = super::status(&ctx).unwrap();
        assert!(!status.wrong_root, "the fixture indexes its own root");
        status.truncated = true;
        status.wrong_root = true;
        let text = super::render_status(&status);
        assert!(text.contains("capped"), "{text}");
        assert!(text.contains("mismatch"), "{text}");
    }

    #[test]
    fn the_graph_file_is_never_indexed_as_source() {
        let (_dir, ctx) = fixture();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let status = super::status(&ctx).unwrap();
        assert_eq!(status.files, 3, "the graph itself must not be a file row");
    }

    #[test]
    fn a_mention_inside_a_comment_is_not_a_reference() {
        let (dir, ctx) = fixture();
        std::fs::write(
            dir.path().join("src/documented.rs"),
            "/// Calls `callee` on purpose.\n// callee is named here too\npub fn documented() -> u32 {\n    crate::callee(2)\n}\n",
        )
        .unwrap();
        index(&ctx, true, true, &mut |_| {}).unwrap();
        let report = impact(&ctx, "callee", 1).unwrap();
        let mentions = report
            .references
            .iter()
            .filter(|hit| hit.path == "src/documented.rs")
            .count();
        assert_eq!(
            mentions, 1,
            "the call counts, the two comments do not: {:?}",
            report.references
        );
    }

    #[test]
    fn a_call_path_follows_calls_rather_than_the_defining_file() {
        let (_dir, ctx) = fixture();
        index(&ctx, false, true, &mut |_| {}).unwrap();

        let direct = callpath(&ctx, "caller", "callee").unwrap();
        assert!(direct.resolved);
        assert_eq!(direct.hops, 1);

        // `other` (src/other.rs) calls `caller`, which calls `callee`: a hop that
        // only a real edge crosses, and one the name-per-file walk could not see.
        let indirect = callpath(&ctx, "other", "callee").unwrap();
        assert!(indirect.resolved, "other -> caller -> callee exists");
        let names: Vec<&str> = indirect
            .path
            .iter()
            .map(|node| node.symbol.as_str())
            .collect();
        assert_eq!(names, ["other", "caller", "callee"]);

        // A symbol in the same file that nothing calls is not a callee.
        let invented = callpath(&ctx, "callee", "other").unwrap();
        assert!(!invented.resolved, "callee does not call other");
    }

    #[test]
    fn tree_treats_directory_names_as_literal_paths() {
        let (dir, ctx) = fixture();
        for path in ["api_v1", "apixv1", "api%"] {
            std::fs::create_dir(dir.path().join(path)).unwrap();
            std::fs::write(dir.path().join(path).join("lib.rs"), "fn load() {}\n").unwrap();
        }
        index(&ctx, false, true, &mut |_| {}).unwrap();
        for path in ["api_v1", "api%"] {
            let report = tree(&ctx, path).unwrap();
            assert_eq!(report.entries.len(), 1, "{:?}", report.entries);
            assert_eq!(report.entries[0].path, format!("{path}/lib.rs"));
        }
    }

    #[test]
    fn name_fragments_are_literal_and_case_insensitive() {
        let (dir, ctx) = fixture();
        std::fs::write(
            dir.path().join("src/names.rs"),
            "fn load_user() {}\nfn loadXuser() {}\n",
        )
        .unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let hits = search(&ctx, &["AD_u".into()], 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "load_user");
        for expr in ["name:load_user", "load_user"] {
            let report = query(&ctx, expr).unwrap();
            assert_eq!(report.count, 1);
            assert_eq!(report.results[0].symbol, "load_user");
        }
        assert!(search(&ctx, &["%".into()], 10).unwrap().is_empty());
    }

    #[test]
    fn the_tree_of_the_workspace_root_lists_the_workspace() {
        let (_dir, ctx) = fixture();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let report = tree(&ctx, ".").unwrap();
        let paths: Vec<&str> = report
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect();
        assert!(paths.contains(&"src/lib.rs"), "{paths:?}");
    }

    #[test]
    fn an_argument_becomes_a_workspace_relative_path() {
        let (_dir, ctx) = fixture();
        assert_eq!(workspace_relative(&ctx.root, "."), "");
        assert_eq!(workspace_relative(&ctx.root, "./src/"), "src");
        // A dotfile keeps its dot: only one leading `./` is stripped.
        assert_eq!(
            workspace_relative(&ctx.root, ".github/workflows"),
            ".github/workflows"
        );
    }

    #[test]
    fn tests_for_names_the_test_that_calls_the_symbol() {
        let (_dir, ctx) = fixture();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let report = tests_for(&ctx, "callee").unwrap();
        assert!(report.resolved);
        let hit = report.tests.first().expect("tests/it.rs calls callee");
        assert_eq!(hit.path, "tests/it.rs");
        assert_eq!(hit.test_name, "it_works", "the declaration, not the path");
        assert_eq!(hit.line, 1);
    }

    /// `pub mod store` is reached through the crate tree: the file that declares
    /// it is exactly where its name is used (`store::open_vault()` in the same
    /// module), so that mention must not leave it looking like dead API surface.
    #[test]
    fn an_import_cycle_is_reported_only_between_unambiguous_names() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/a.rs"),
            "pub fn alpha() -> u32 {
    crate::beta()
}
",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/b.rs"),
            "pub fn beta() -> u32 {
    crate::alpha()
}
",
        )
        .unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();

        let report = cycles(&ctx).unwrap();
        assert!(
            report.cycles.iter().any(|cycle| cycle.length == 2),
            "alpha and beta call each other: {:?}",
            report.cycles
        );
        assert!(
            report.cycles.iter().all(|cycle| cycle.length >= 2),
            "a name mentioning itself is not a cycle: {:?}",
            report.cycles
        );
    }

    #[test]
    fn a_method_is_not_a_dead_module_export() {
        // `Cache::new` is reached through the type. Reporting it as an
        // unreferenced export made the list 737 rows long on this repository,
        // which is a report nobody reads.
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/cache.rs"),
            "pub struct Cache;\nimpl Cache {\n    pub fn new() -> Self {\n        Cache\n    }\n}\n",
        )
        .unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();

        let report = dead_code(&ctx).unwrap();
        assert!(
            !report.exports.iter().any(|export| export.name == "new"),
            "a method is not a module export: {:?}",
            report.exports
        );
    }

    #[test]
    fn a_public_function_nothing_mentions_is_reported_as_dead() {
        // The kind filter accepted `function` while the extractor stores `fn`,
        // so this report was empty for every Rust repository.
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn add(a: i32, b: i32) -> i32 { a + b }\npub fn never_called() -> u32 { 7 }\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/use.rs"),
            "pub fn caller() -> i32 { crate::add(1, 2) }\n",
        )
        .unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();

        let report = dead_code(&ctx).unwrap();
        let names: Vec<&str> = report
            .exports
            .iter()
            .map(|export| export.name.as_str())
            .collect();
        assert!(names.contains(&"never_called"), "{names:?}");
        assert!(
            !names.contains(&"add"),
            "a referenced export is not dead: {names:?}"
        );
    }

    #[test]
    fn coverage_reads_the_worst_listed_file_and_counts_a_missing_one_as_zero() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(coverage_for(dir.path(), &["src/a.rs".to_string()]), 0.0);
        std::fs::create_dir_all(dir.path().join(".memnoth")).unwrap();
        std::fs::write(
            dir.path().join(".memnoth/coverage.json"),
            r#"{"files":{"src/a.rs":0.5,"src/b.rs":0.9}}"#,
        )
        .unwrap();
        assert_eq!(
            coverage_for(
                dir.path(),
                &["src/a.rs".to_string(), "src/b.rs".to_string()]
            ),
            0.5
        );
        assert_eq!(
            coverage_for(dir.path(), &["src/missing.rs".to_string()]),
            0.0
        );
    }

    #[test]
    fn churn_is_unknown_outside_a_git_checkout_so_the_risk_score_is_not_faked() {
        let dir = tempfile::tempdir().unwrap();
        assert!(churn_90d(dir.path(), &["src/a.rs".to_string()]).is_none());
        assert!(
            risk_for(dir.path(), &["src/a.rs".to_string()], 9).is_none(),
            "a score with a guessed input is worse than no score"
        );
    }

    #[test]
    fn churn_counts_the_commits_touching_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .output()
                .unwrap()
        };
        if !git(&["--version"]).status.success() {
            return;
        }
        assert!(git(&["init", "-q"]).status.success());
        std::fs::write(dir.path().join("a.rs"), "pub fn a() {}\n").unwrap();
        assert!(git(&["add", "a.rs"]).status.success());
        let commit = std::process::Command::new("git")
            .args(["-c", "user.name=test", "-c", "user.email=test@example.com"])
            .arg("-C")
            .arg(dir.path())
            .args(["commit", "-q", "-m", "add a"])
            .output()
            .unwrap();
        assert!(commit.status.success(), "{commit:?}");
        assert_eq!(churn_90d(dir.path(), &["a.rs".to_string()]), Some(1));
    }

    #[test]
    fn a_module_used_only_inside_its_own_file_is_not_dead_code() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/other.rs"),
            "pub mod store {\n    pub fn open_vault() -> u32 {\n        1\n    }\n}\n\npub fn uses_it() -> u32 {\n    store::open_vault()\n}\n",
        )
        .unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();

        let report = dead_code(&ctx).unwrap();
        assert!(
            !report.exports.iter().any(|export| export.name == "store"),
            "a module is used by its own file: {:?}",
            report.exports
        );
    }

    /// A unit test lives in the file it covers, so the by-path list never sees
    /// it; it is coverage all the same, and is labelled as inline.
    #[test]
    fn tests_for_counts_inline_cfg_test_modules() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn covered(value: u32) -> u32 {\n    value + 1\n}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn it_covers() {\n        assert_eq!(covered(1), 2);\n    }\n}\n",
        )
        .unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();

        let report = tests_for(&ctx, "covered").unwrap();
        let hit = report
            .tests
            .iter()
            .find(|test| test.coverage_type == "inline")
            .expect("the inline module names `covered`");
        assert_eq!(hit.path, "src/lib.rs");
        assert_eq!(hit.test_name, "it_covers");
        assert_eq!(hit.line, 10, "the test function's own line");
    }

    /// The split is lexical, and it has to be honest about both sides: a call
    /// site is a call, a bare reference is not, and a declaration is neither.
    #[test]
    fn call_shape_is_lexical_and_excludes_declarations() {
        assert!(is_call_shaped("    target(1)", "target"));
        assert!(is_call_shaped("let x = store::open::<u32> (1);", "open"));
        assert!(!is_call_shaped("fn target(value: u32) -> u32 {", "target"));
        assert!(!is_call_shaped("    target", "target"));
        assert!(!is_call_shaped("let x = recallee(1);", "callee"));
    }

    #[test]
    fn a_call_site_is_a_call_and_a_mention_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn target(value: u32) -> u32 {\n    value\n}\n\npub fn by_call() -> u32 {\n    target(1)\n}\n\npub fn by_mention() -> fn(u32) -> u32 {\n    target\n}\n",
        )
        .unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();

        let report = refs(&ctx, "target", 50).unwrap();
        assert!(report.resolved);
        let call = report
            .references
            .iter()
            .find(|hit| hit.call_shaped)
            .unwrap_or_else(|| panic!("`target(1)` is a call site: {:?}", report.references));
        assert_eq!(call.kind, "call");
        assert_eq!(call.line, 6);

        let mention = report
            .references
            .iter()
            .find(|hit| hit.line == 10)
            .unwrap_or_else(|| panic!("`target` alone is a mention: {:?}", report.references));
        assert!(!mention.call_shaped);
        assert_eq!(mention.kind, "reference");
    }

    /// Hotspot complexity is the declaration count of a *file*. It used to be
    /// read through a name lookup keyed by file path, so it was always zero,
    /// every file was skipped, and the report was empty on every repository.
    #[test]
    fn hotspots_rank_a_committed_file_by_churn_and_declarations() {
        let (dir, ctx) = fixture();
        let root = dir.path();
        git(root, &["init", "-q"]);
        git(root, &["add", "--", "src", "tests"]);
        git(
            root,
            &[
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=T",
                "commit",
                "-qm",
                "base",
            ],
        );
        // A second commit touching only `src/lib.rs` gives it churn 2.
        std::fs::write(
            root.join("src/lib.rs"),
            "pub fn callee(value: u32) -> u32 {\n    value + 1\n}\n\npub fn caller() -> u32 {\n    callee(1)\n}\n\npub fn third() -> u32 {\n    callee(2)\n}\n",
        )
        .unwrap();
        git(root, &["add", "--", "src/lib.rs"]);
        git(
            root,
            &[
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=T",
                "commit",
                "-qm",
                "grow lib",
            ],
        );
        index(&ctx, false, true, &mut |_| {}).unwrap();

        let report = hotspots(&ctx).unwrap();
        assert!(
            !report.hotspots.is_empty(),
            "a committed, indexed file is a hotspot: {report:?}"
        );
        let top = &report.hotspots[0];
        assert_eq!(top.file, "src/lib.rs");
        assert_eq!(top.churn, 2, "two commits touched the file");
        assert_eq!(top.complexity, 3, "three declarations live in it");
        assert!(
            top.symbols.contains(&"callee".to_string()),
            "{:?}",
            top.symbols
        );
        assert!(
            (top.score - (6.0f64).sqrt()).abs() < 1e-9,
            "score is sqrt(churn x complexity): {}",
            top.score
        );
        assert!(
            report
                .hotspots
                .iter()
                .any(|hotspot| hotspot.file == "src/other.rs"),
            "a file with one commit and one declaration still ranks: {:?}",
            report.hotspots
        );
    }

    /// `deps` is a file question in both directions. The file argument used
    /// to be passed where a symbol name belongs, so no declaration was ever
    /// found and both edge lists came back empty.
    #[test]
    fn deps_reports_imports_and_importers_for_a_file() {
        let (_dir, ctx) = fixture();
        index(&ctx, false, true, &mut |_| {}).unwrap();

        // `src/other.rs` mentions `caller`, which `src/lib.rs` declares.
        let other = deps(&ctx, "src/other.rs").unwrap();
        assert_eq!(other.file, "src/other.rs");
        assert!(
            other
                .imports
                .iter()
                .any(|edge| edge.from == "src/other.rs" && edge.to == "src/lib.rs"),
            "other.rs imports lib.rs: {:?}",
            other.imports
        );
        assert!(
            other.imported_by.is_empty(),
            "nothing mentions `other`: {:?}",
            other.imported_by
        );

        let lib = deps(&ctx, "src/lib.rs").unwrap();
        assert_eq!(lib.file, "src/lib.rs");
        assert!(
            lib.imported_by
                .iter()
                .any(|edge| edge.from == "src/other.rs" && edge.to == "src/lib.rs"),
            "other.rs is imported by relation to lib.rs: {:?}",
            lib.imported_by
        );
        assert!(
            lib.imported_by
                .iter()
                .any(|edge| edge.from == "tests/it.rs" && edge.to == "src/lib.rs"),
            "tests/it.rs mentions a lib.rs declaration: {:?}",
            lib.imported_by
        );
        assert!(
            lib.imports.is_empty(),
            "lib.rs only mentions its own declarations: {:?}",
            lib.imports
        );
        for edge in lib.imports.iter().chain(lib.imported_by.iter()) {
            assert_ne!(edge.from, edge.to, "no self edges: {edge:?}");
        }

        // The argument forms `outline` accepts resolve to the stored path.
        for given in ["./src/other.rs", "other.rs", "src\\other.rs"] {
            let report = deps(&ctx, given).unwrap();
            assert_eq!(report.file, "src/other.rs", "{given:?}");
            assert!(
                report.imports.iter().any(|edge| edge.to == "src/lib.rs"),
                "{given:?} still finds the import: {:?}",
                report.imports
            );
        }
    }

    #[test]
    fn index_resolves_simple_call_edges_and_design_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "fn callee() {}\nfn caller() { callee(); }\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("globals.css"),
            ":root {\n  --color-primary: #22c55e;\n}\n",
        )
        .unwrap();
        let direct = design::extract(dir.path());
        assert!(!direct.is_empty(), "design extract found nothing");
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let conn = rusqlite::Connection::open(&ctx.graph_path).unwrap();
        let callers: Vec<String> = {
            let mut statement = conn
                .prepare("SELECT caller_name FROM calls WHERE callee_name = 'callee'")
                .unwrap();
            statement
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .flatten()
                .collect()
        };
        assert_eq!(callers, vec!["caller".to_string()]);
        let hits = search(&ctx, &["brand colors".to_string()], 10).unwrap();
        let names: Vec<String> = conn
            .prepare("SELECT name FROM symbols ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .flatten()
            .collect();
        assert!(
            hits.iter().any(|hit| hit.name == "brand colors"),
            "{hits:?} names={names:?}"
        );
        assert!(search(&ctx, &["SEO".to_string()], 10).is_ok());
    }

    /// Issue #55: the outline paired a child with a parent by the parent's
    /// *name*, so `left::shared` collected both functions and `right::shared`
    /// came out empty. The parent's source range tells the two apart.
    #[test]
    fn outline_separates_nested_modules_that_share_a_name() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/repro.rs"),
            "mod left {\n    mod shared {\n        fn alpha() {}\n    }\n}\nmod right {\n    mod shared {\n        fn beta() {}\n    }\n}\n",
        )
        .unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();

        let report = outline(&ctx, "src/repro.rs").unwrap();
        let mut paths = Vec::new();
        outline_paths(&report.symbols, "", &mut paths);
        assert_eq!(
            paths,
            vec![
                "left",
                "left::shared",
                "left::shared::alpha",
                "right",
                "right::shared",
                "right::shared::beta",
            ]
        );
    }

    /// A `shared` inside another `shared` keeps its own children: the nearest
    /// enclosing range owns the child, not the first range that matches.
    #[test]
    fn outline_gives_a_child_to_the_innermost_module_with_its_container_name() {
        let module =
            |name: &str, line: usize, end_line: usize, container: Option<&str>| SymbolRow {
                name: name.to_string(),
                kind: "mod".to_string(),
                path: "src/repro.rs".to_string(),
                line,
                end_line,
                container: container.map(str::to_string),
                exported: false,
            };
        let function = |name: &str, line: usize, container: &str| SymbolRow {
            name: name.to_string(),
            kind: "fn".to_string(),
            path: "src/repro.rs".to_string(),
            line,
            end_line: line,
            container: Some(container.to_string()),
            exported: false,
        };
        let rows = vec![
            module("shared", 1, 6, None),
            function("gamma", 2, "shared"),
            module("shared", 3, 5, Some("shared")),
            function("delta", 4, "shared"),
        ];

        let symbols = nest_outline(&rows);
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].name, "shared");
        let children: Vec<&str> = symbols[0]
            .children
            .iter()
            .map(|child| child.name.as_str())
            .collect();
        assert_eq!(children, vec!["gamma", "shared"]);
        assert_eq!(symbols[0].children[1].children.len(), 1);
        assert_eq!(symbols[0].children[1].children[0].name, "delta");
    }

    /// Every root-to-leaf path of an outline, written `a::b::c`.
    fn outline_paths(symbols: &[OutlineSymbol], prefix: &str, paths: &mut Vec<String>) {
        for symbol in symbols {
            let path = if prefix.is_empty() {
                symbol.name.clone()
            } else {
                format!("{prefix}::{}", symbol.name)
            };
            paths.push(path.clone());
            outline_paths(&symbol.children, &path, paths);
        }
    }

    fn commit_all(root: &std::path::Path, message: &str) {
        let output = std::process::Command::new("git")
            .current_dir(root)
            .args(["add", "-A"])
            .status()
            .expect("git is installed");
        assert!(output.success());
        let output = std::process::Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "user.name=Test User",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                message,
            ])
            .status()
            .expect("git is installed");
        assert!(output.success());
    }

    #[test]
    fn impact_walks_the_requested_hops_and_rejects_zero() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/chain.rs"),
            "pub fn leaf() -> u32 { 1 }\npub fn middle() -> u32 { leaf() }\npub fn top() -> u32 { middle() }\npub fn main() -> u32 { top() }\n",
        )
        .unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        assert!(impact(&ctx, "leaf", 0).is_err());
        let one = impact(&ctx, "leaf", 1).unwrap();
        assert!(
            one.references
                .iter()
                .all(|hit| !hit.context.contains("depth ")),
            "{:?}",
            one.references
        );
        assert!(one.references.iter().any(|hit| hit.line == 2));
        assert!(!one.references.iter().any(|hit| hit.line == 3));
        let two = impact(&ctx, "leaf", 2).unwrap();
        assert!(
            two.references
                .iter()
                .any(|hit| hit.line == 3 && hit.context.starts_with("depth 2 · ")),
            "{:?}",
            two.references
        );
        assert!(!two.references.iter().any(|hit| hit.line == 4));
        let three = impact(&ctx, "leaf", 3).unwrap();
        assert!(
            three
                .references
                .iter()
                .any(|hit| { hit.line == 4 && hit.context.starts_with("depth 3 · ") }),
            "{:?}",
            three.references
        );
        assert!(three.references.len() > two.references.len());
    }

    #[test]
    fn quote_char_does_not_assign_later_calls_to_the_wrong_function() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/a.rs"),
            "pub fn is_open(c: char) -> bool {\n    c == '\"'\n}\n\npub fn helper() -> u32 {\n    1\n}\n\npub fn total() -> u32 {\n    helper() + 2\n}\n",
        )
        .unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let report = callers(&ctx, "helper", 50).unwrap();
        assert!(
            report
                .callers
                .iter()
                .any(|hit| hit.path == "src/a.rs" && hit.line == 10),
            "{:?}",
            report.callers
        );
        assert!(
            report
                .callers
                .iter()
                .all(|hit| !hit.context.contains("is_open")),
            "{:?}",
            report.callers
        );
        let path = callpath(&ctx, "total", "helper").unwrap();
        assert!(path.resolved, "{path:?}");
    }

    #[test]
    fn c_functions_are_indexed_and_callers_found() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/cart.c"),
            "int cart_total(int x) {\n    return x;\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/main.c"),
            "int main(void) {\n    return cart_total(2);\n}\n",
        )
        .unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let outline = outline(&ctx, "src/cart.c").unwrap();
        assert!(
            outline
                .symbols
                .iter()
                .any(|symbol| symbol.name == "cart_total"),
            "{:?}",
            outline.symbols
        );
        let report = callers(&ctx, "cart_total", 50).unwrap();
        assert!(
            report
                .callers
                .iter()
                .any(|hit| hit.path == "src/main.c" && hit.line == 2),
            "{:?}",
            report.callers
        );
    }

    #[test]
    fn oversized_source_files_are_reported_and_mark_the_index_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/many.rs"), "pub fn alpha_00() {}\n").unwrap();
        let mut big = String::with_capacity(1_100_000);
        big.push_str("// padding\n");
        while big.len() < MAX_FILE_BYTES as usize + 1000 {
            big.push_str("// filler line to cross the size cap\n");
        }
        big.push_str("pub fn bigfile_symbol() {}\n");
        std::fs::write(dir.path().join("src/big.rs"), big).unwrap();

        let report = index(&ctx, false, true, &mut |_| {}).unwrap();
        assert_eq!(report.skipped_oversized_files, 1, "{report:?}");
        assert!(report.skipped_oversized.contains(&"src/big.rs".to_string()));
        assert!(report.truncated);
        let rendered = render_index(&report);
        assert!(rendered.contains("src/big.rs"), "{rendered}");
        assert!(rendered.contains("incomplete"), "{rendered}");

        let status = super::status(&ctx).unwrap();
        assert_eq!(status.skipped_oversized_files, 1);
        assert!(status.truncated);
        let rendered = render_status(&status);
        assert!(rendered.contains("src/big.rs"), "{rendered}");
        assert!(rendered.contains("incomplete"), "{rendered}");
        assert!(
            search(&ctx, &["bigfile_symbol".to_string()], 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn truncated_reference_mark_propagates_to_answers() {
        let (_dir, ctx) = fixture();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let conn = rusqlite::Connection::open(&ctx.graph_path).unwrap();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('refs_truncated', '1')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [],
        )
        .unwrap();
        drop(conn);
        assert!(super::status(&ctx).unwrap().truncated);
        assert!(refs(&ctx, "callee", 50).unwrap().truncated);
        assert!(callers(&ctx, "callee", 50).unwrap().truncated);
        assert!(impact(&ctx, "callee", 1).unwrap().truncated);
        assert!(explore(&ctx, "callee").unwrap().truncated);
        assert!(tests_for(&ctx, "callee").unwrap().truncated);
        let dead = dead_code(&ctx).unwrap();
        assert!(dead.truncated);
        assert!(dead.exports.is_empty());
    }

    #[test]
    fn python_and_ruby_callers_exclude_import_lines() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("app")).unwrap();
        std::fs::write(
            dir.path().join("app/mod.py"),
            "def used():\n    return 1\n\ndef caller():\n    return used()\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("app/user.py"),
            "from mod import used\n\ndef run():\n    return used()\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("app/ruby_mod.rb"),
            "def used\n  1\nend\n\ndef caller\n  used()\nend\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("app/ruby_user.rb"),
            "require 'ruby_mod'\n\ndef run\n  used()\nend\n",
        )
        .unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let python = callers(&ctx, "used", 50).unwrap();
        assert!(
            python
                .callers
                .iter()
                .any(|hit| hit.path == "app/user.py" && hit.line == 4),
            "{:?}",
            python.callers
        );
        assert!(
            python.callers.iter().all(|hit| hit.line != 1),
            "import line is not a caller: {:?}",
            python.callers
        );
        assert!(
            python
                .callers
                .iter()
                .any(|hit| hit.path == "app/mod.py" && hit.line == 5),
            "{:?}",
            python.callers
        );
        let ruby = callers(&ctx, "used", 50).unwrap();
        assert!(
            ruby.callers
                .iter()
                .any(|hit| hit.path == "app/ruby_user.rb" && hit.line == 4),
            "{:?}",
            ruby.callers
        );
        assert!(
            ruby.callers
                .iter()
                .all(|hit| !hit.context.contains("require")),
            "{:?}",
            ruby.callers
        );
        // The call-edge table now includes `def` kinds (Python and Ruby).
        let conn = rusqlite::Connection::open(&ctx.graph_path).unwrap();
        let edges: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM calls WHERE callee_name = 'used'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(edges >= 2, "call edges for def functions: {edges}");
    }

    #[test]
    fn diff_impact_and_review_list_only_the_changed_function() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        let root = dir.path();
        git(root, &["init", "-q"]);
        std::fs::write(
            root.join("m.py"),
            "def alpha():\n    a = 1\n\ndef beta():\n    return 2\n\ndef gamma():\n    return 3\n",
        )
        .unwrap();
        std::fs::write(
            root.join("use.py"),
            "from m import beta\n\ndef use():\n    return beta()\n",
        )
        .unwrap();
        commit_all(root, "base");
        index(&ctx, false, true, &mut |_| {}).unwrap();
        std::fs::write(
            root.join("m.py"),
            "def alpha():\n    a = 10\n\ndef beta():\n    return 2\n\ndef gamma():\n    return 3\n",
        )
        .unwrap();
        let diff = diff_impact(&ctx, false).unwrap();
        let changed: Vec<&str> = diff.changes.iter().map(|c| c.symbol.as_str()).collect();
        assert_eq!(changed, vec!["alpha"], "{diff:?}");
        let review_report = review(&ctx, false, None).unwrap();
        let names: Vec<&str> = review_report
            .changes
            .iter()
            .flat_map(|change| change.symbols.iter().map(|symbol| symbol.name.as_str()))
            .collect();
        assert_eq!(names, vec!["alpha"], "{review_report:?}");

        // A change on a blank line between functions lists neither.
        std::fs::write(
            root.join("m.py"),
            "def alpha():\n    a = 1\n\n\ndef beta():\n    return 2\n\ndef gamma():\n    return 3\n",
        )
        .unwrap();
        let review_report = review(&ctx, false, None).unwrap();
        let names: Vec<String> = review_report
            .changes
            .iter()
            .flat_map(|change| change.symbols.iter().map(|symbol| symbol.name.clone()))
            .collect();
        assert!(
            names.is_empty(),
            "a blank line changed no function: {names:?}"
        );
    }

    #[test]
    fn diff_impact_lists_deleted_file_and_deleted_function_with_callers() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        let root = dir.path();
        git(root, &["init", "-q"]);
        std::fs::create_dir_all(root.join("app")).unwrap();
        std::fs::write(
            root.join("app/mail.py"),
            "def send(value):\n    return value\n",
        )
        .unwrap();
        std::fs::write(
            root.join("app/use.py"),
            "from mail import send\n\ndef run():\n    return send(1)\n",
        )
        .unwrap();
        commit_all(root, "base");
        index(&ctx, false, true, &mut |_| {}).unwrap();

        std::fs::remove_file(root.join("app/mail.py")).unwrap();
        let diff = diff_impact(&ctx, false).unwrap();
        let send = diff
            .changes
            .iter()
            .find(|change| change.symbol == "send")
            .unwrap_or_else(|| panic!("deleted file symbol must be listed: {diff:?}"));
        assert_eq!(send.change_type, "removed");
        assert!(
            send.references.iter().any(|hit| hit.path == "app/use.py"),
            "deleted symbol keeps its callers: {:?}",
            send.references
        );

        // Restore the file with only `send` deleted.
        std::fs::write(root.join("app/mail.py"), "def render():\n    return 1\n").unwrap();
        let diff = diff_impact(&ctx, false).unwrap();
        let removed: Vec<&str> = diff
            .changes
            .iter()
            .filter(|change| change.change_type == "removed")
            .map(|change| change.symbol.as_str())
            .collect();
        assert_eq!(removed, vec!["send"], "{diff:?}");
    }

    #[test]
    fn def_and_explore_list_every_definition() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/one.py"), "def same():\n    pass\n").unwrap();
        std::fs::write(dir.path().join("src/two.py"), "def same():\n    pass\n").unwrap();
        index(&ctx, false, true, &mut |_| {}).unwrap();
        let report = def(&ctx, "same").unwrap();
        assert_eq!(report.definitions.len(), 2, "{report:?}");
        assert_eq!(report.definition.as_ref().unwrap().path, "src/one.py");
        let text = render_def(&report);
        assert!(
            text.contains("src/one.py") && text.contains("src/two.py"),
            "{text}"
        );
        let explored = explore(&ctx, "same").unwrap();
        assert_eq!(explored.definitions.len(), 2, "{explored:?}");
    }

    #[test]
    fn owners_blame_uses_porcelain_fields_for_full_author_and_bracketed_code() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path().to_path_buf());
        let root = dir.path();
        git(root, &["init", "-q"]);
        std::fs::write(root.join("a.py"), "def alpha():\n    return 1\n").unwrap();
        let status = std::process::Command::new("git")
            .current_dir(root)
            .args(["add", "a.py"])
            .status()
            .unwrap();
        assert!(status.success());
        let status = std::process::Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "user.name=Maria Lopez",
                "-c",
                "user.email=maria@example.com",
                "commit",
                "-qm",
                "add a",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        let report = owners(&ctx, "a.py").unwrap();
        assert_eq!(report.blame.len(), 2, "{report:?}");
        assert_eq!(report.blame[0].line, 1);
        assert_eq!(report.blame[0].author, "Maria Lopez");
        assert_eq!(report.blame[0].content, "def alpha():");
        assert!(!report.blame[0].date.is_empty());
        assert_eq!(report.blame[1].line, 2);
        assert_eq!(report.blame[1].content, "    return 1");
        let text = render_owners(&report);
        assert!(text.contains("Maria Lopez"), "{text}");
        assert!(text.contains("def alpha():"), "{text}");
    }
}
