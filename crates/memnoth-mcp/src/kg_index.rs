//! The `kg_index` tool body, split out of `lib.rs` (which is over the size
//! ratchet) and cohesive: everything that decides *what* an index run reads.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use anyhow::{Context, Result};
use memnoth_codegraph::{
    IndexScope, codebases_under, index_full_scoped_with_progress, open_store, resolve_codebases,
    update_file, with_embedding,
};
use serde_json::Value;

use crate::kg_tools::workspace_arg;
use crate::report_kg_index_progress;
use crate::tasks;

/// `kg_index` body, shared by the synchronous path and the task worker.
///
/// It needs nothing but a workspace path — it opens its own code-graph store —
/// so moving it off the request thread crosses no borrow at all: not of
/// `MemoryEngine` (which is `Send` but not `Sync`) and not of `Coord`.
/// `mem_ingest` *does* need the vault, which is why its worker opens a second
/// connection to the same file instead of borrowing the server's.
///
/// `cancel` is `Some` on the task worker and `None` on the synchronous path. It
/// is checked at the last point where this run has written nothing yet: before
/// the CLI indexer is launched, and before `.memnoth/kg.db` is created and
/// cleared. There is no checkpoint inside the index run itself — the bundled
/// indexer clears the graph, writes file by file and rebuilds relations at the
/// end, so stopping halfway would publish a half-built graph.
pub(crate) fn run_kg_index(args: &Value, cancel: Option<&tasks::CancelToken>) -> Result<Value> {
    // The registry dispatches this tool directly rather than through
    // `kg_tools::call`, so the shared `supported` envelope is stamped here too.
    run_kg_index_inner(args, cancel).map(|mut answer| {
        if let Some(object) = answer.as_object_mut() {
            object.entry("supported").or_insert(serde_json::json!(true));
        }
        answer
    })
}

fn run_kg_index_inner(args: &Value, cancel: Option<&tasks::CancelToken>) -> Result<Value> {
    let workspace = workspace_arg(args)?;
    // `kg_index` used to build a second graph (`kg.db`) beside the one
    // `memnoth kg index` writes (`graph.db`), so indexing from an agent left the
    // person's own `memnoth kg search` unchanged and vice versa. The CLI owns the
    // index; when it is findable, this runs it. The richer arguments below
    // (a codebase scope, a single-file update) are this server's own and keep
    // using the bundled indexer.
    // A client that opted into progress gets the bundled indexer, whose per-file
    // snapshots are real; delegating would leave it with only a start/finish
    // pair, and inventing counts to fill the gap is the one thing that stream
    // must never do.
    let plain_run = args.get("codebases").is_none()
        && args.get("incremental").is_none()
        && !crate::kg_index_progress_armed();
    // A cancelled task must not start a second process that would index anyway.
    if let Some(cancel) = cancel {
        cancel.checkpoint()?;
    }
    if plain_run
        && let Some(binary) = cli_binary()
        && let Some(value) = run_cli_index(&binary, std::path::Path::new(&workspace))?
    {
        return Ok(value);
    }
    let incremental = args
        .get("incremental")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    // `embed` defaults to true: the server's own embedding runtime decides
    // whether that means anything, and an explicit `false` is the caller
    // buying speed for a structural query. Thread-scoped so one client's
    // choice cannot silence vectors for the others this server is serving.
    let embed = args.get("embed").and_then(|v| v.as_bool()).unwrap_or(true);
    let root = std::path::Path::new(&workspace);
    let db_path = root.join(".memnoth/kg.db");
    // Last checkpoint before the first write. Past this line the graph is
    // created, cleared and rebuilt, so a stop here would leave it half-built.
    if let Some(cancel) = cancel {
        cancel.checkpoint()?;
    }
    // A workspace that has never been indexed has no `.memnoth` directory yet;
    // creating it here is what makes the first `kg_index` call succeed instead of
    // failing with SQLite's "unable to open database file".
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let mut store = open_store(&db_path)?;
    if let Some(file) = incremental {
        let upd = update_file(&mut store, root, &file)?;
        Ok(serde_json::to_value(upd)?)
    } else {
        // Narrated when the client opted into progress and silent otherwise —
        // `report_kg_index_progress` is a no-op with no sink armed, and the
        // payload is identical either way, because the callback only observes.
        let detected = codebases_under(root);
        let scope = kg_index_scope(root, args)?;
        let report = with_embedding(embed, || {
            index_full_scoped_with_progress(&mut store, root, &scope, report_kg_index_progress)
        })?;
        let mut payload = serde_json::to_value(report)?;
        // The inventory is reported on every run, scoped or not. A client that
        // asked for one codebase needs to see the others to change its mind, and
        // a client that indexed all of them needs to know there *was* a choice —
        // that is the only way `codebases` is discoverable from here.
        if let Some(object) = payload.as_object_mut() {
            object.insert("codebases".to_string(), serde_json::to_value(detected)?);
        }
        Ok(payload)
    }
}

/// Environment switch for first-connect auto-indexing: `MEMNOTH_MCP_AUTOINDEX=0`
/// (or `false`/`off`/`no`) disables it; unset or any other value keeps it on.
pub(crate) const AUTOINDEX_ENV: &str = "MEMNOTH_MCP_AUTOINDEX";

/// The auto-index switch as a pure predicate over an explicit env value, so
/// tests never mutate the process environment (the journal's pattern).
pub(crate) fn autoindex_enabled_value(value: Option<&str>) -> bool {
    !matches!(
        value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "false" | "off" | "no")
    )
}

fn autoindex_enabled() -> bool {
    autoindex_enabled_value(std::env::var(AUTOINDEX_ENV).ok().as_deref())
}

fn has_graph(root: &Path) -> bool {
    root.join(".memnoth/graph.db").is_file() || root.join(".memnoth/kg.db").is_file()
}

/// A repo root for auto-index purposes: a `.git` entry (directory or worktree
/// file), or an existing graph marking a previously indexed workspace. The
/// code-graph crate exposes no repo detection of its own, so this is the
/// check `initialize` can afford: three stats, never a tree walk.
fn is_repo_root(root: &Path) -> bool {
    root.join(".git").exists() || has_graph(root)
}

/// Whether a first connect should background-build this workspace's graph:
/// enabled, a repo root, and no graph yet (the CLI graph or the legacy store
/// both count as having one, matching what `kg_status` can answer from).
pub(crate) fn should_autoindex(root: &Path, enabled: bool) -> bool {
    enabled && is_repo_root(root) && !has_graph(root)
}

static AUTOINDEX_ATTEMPTED: LazyLock<Mutex<HashSet<PathBuf>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Spawn the one background index build for `root`, if [`should_autoindex`]
/// allows it and this process has not already attempted this workspace.
/// Runs the same [`run_kg_index`] the tool uses, with the tool's own
/// defaults (no `codebases`/`incremental`, so the CLI graph when a CLI is
/// beside this binary, else the bundled indexer; `embed` unset, as a caller
/// who passed nothing would get). Failures are swallowed: `kg_status` shows
/// a still-missing graph, and an explicit `kg_index` remains the retry.
pub(crate) fn spawn_autoindex(root: &Path, enabled: bool) -> bool {
    if !should_autoindex(root, enabled) {
        return false;
    }
    let key = root.to_path_buf();
    let mut attempted = AUTOINDEX_ATTEMPTED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !attempted.insert(key) {
        return false;
    }
    drop(attempted);
    let workspace = crate::kg_tools::display_path(root);
    std::thread::spawn(move || {
        let _ = run_kg_index(&serde_json::json!({ "workspace": workspace }), None);
    });
    true
}

/// The workspace a server process speaks for, for auto-index: the vault's own
/// workspace when the vault is workspace-local, else the trusted root frozen
/// at startup, else the `kg_*` resolution (explicit env, then cwd). A
/// multi-repo root resolves to itself here and simply fails `is_repo_root`;
/// `kg_status` covers that case instead.
fn autoindex_workspace(vault: Option<&Path>) -> Option<PathBuf> {
    crate::workspace_root_for_vault(vault)
        .or_else(crate::kg_tools::trusted_workspace_root)
        .or_else(|| {
            crate::kg_tools::workspace_arg(&serde_json::json!({}))
                .ok()
                .map(PathBuf::from)
        })
}

/// After a handshake completes, background-build the server workspace's graph
/// when it has none. Spawning a thread is the whole cost on the handshake
/// path, so this never delays the response it follows.
pub(crate) fn maybe_autoindex(vault: Option<&Path>) -> bool {
    let Some(root) = autoindex_workspace(vault) else {
        return false;
    };
    spawn_autoindex(&root, autoindex_enabled())
}

/// The `memnoth` CLI, when it can be found.
///
/// The server is normally started by that CLI (or shipped beside it), so a
/// sibling binary is the common case; `MEMNOTH_CLI_BIN` is the escape hatch for
/// a deployment that separates the two.
fn cli_binary() -> Option<std::path::PathBuf> {
    if let Ok(explicit) = std::env::var("MEMNOTH_CLI_BIN") {
        let path = std::path::PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    let directory = std::env::current_exe().ok()?.parent()?.to_path_buf();
    ["mn.exe", "mn", "memnoth.exe", "memnoth"]
        .iter()
        .map(|name| directory.join(name))
        .find(|candidate| candidate.is_file())
}

/// Build the workspace's one graph with the CLI, and answer with its counts.
///
/// `None` means "fall back to the bundled indexer": a CLI that is missing,
/// fails, or cannot answer is not an error the caller should see instead of a
/// graph.
fn run_cli_index(binary: &Path, root: &Path) -> Result<Option<Value>> {
    let output = std::process::Command::new(binary)
        .arg("--root")
        .arg(root)
        .args(["kg", "index", "--json"])
        .current_dir(root)
        .output();
    let Ok(output) = output else {
        return Ok(None);
    };
    if !output.status.success() {
        return Ok(None);
    }
    Ok(Some(match crate::cli_graph::CliGraph::open(root) {
        Some(graph) => {
            let mut status = graph.status();
            status["indexed"] = serde_json::json!(true);
            status["engine"] = serde_json::json!("memnoth kg index");
            status
        }
        None => serde_json::json!({
            "indexed": true,
            "engine": "memnoth kg index",
        }),
    }))
}

/// Which codebases a `kg_index` call asked for, as an index scope.
///
/// Absent, empty or `["all"]` means the whole workspace; anything else is
/// resolved by name, directory or path segment, and an unknown name fails the
/// call with the candidates listed. It is never quietly ignored — a run that
/// indexed everything because it did not understand the request is the failure
/// mode this exists to prevent.
pub(crate) fn kg_index_scope(root: &Path, args: &Value) -> Result<IndexScope> {
    let mut wanted: Vec<String> = Vec::new();
    if let Some(list) = args.get("codebases").and_then(|value| value.as_array()) {
        for value in list {
            if let Some(name) = value.as_str() {
                wanted.push(name.to_string());
            }
        }
    }
    if wanted.is_empty() {
        return Ok(IndexScope::all());
    }
    let dirs = resolve_codebases(root, &wanted)
        .with_context(|| format!("resolving codebases for {}", root.display()))?;
    Ok(IndexScope::from_dirs(dirs))
}

/// Render the indexed-codebase paths as a status block.
///
/// The first line is `kg indexes=<n>`; each path then gets its own line, in
/// input order. An empty slice renders as the single line `kg indexes=0`.
pub fn render_kg_index_status(paths: &[String]) -> String {
    let mut text = format!("kg indexes={}", paths.len());
    for path in paths {
        text.push('\n');
        text.push_str(path);
    }
    text
}

/// The count [`render_kg_index_status`] puts on its first line, derived from
/// the same slice.
///
/// Pure composition over `paths`: no I/O, no clock, no inspection of the
/// strings themselves. A blank path is still one row — this counts the rows a
/// caller supplied, once per occurrence, not the ones that resolved or existed
/// on disk. Callers that want only real paths filter the slice first.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn kg_index_count(paths: &[String]) -> usize {
    paths.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_kg_index_status_empty_is_zero() {
        assert_eq!(render_kg_index_status(&[]), "kg indexes=0");
    }

    #[test]
    fn render_kg_index_status_lists_paths_in_input_order() {
        let paths = vec![
            "crates/memnoth-mcp".to_string(),
            "CLI".to_string(),
            "web".to_string(),
        ];
        assert_eq!(
            render_kg_index_status(&paths),
            "kg indexes=3\ncrates/memnoth-mcp\nCLI\nweb"
        );
    }

    #[test]
    fn kg_index_count_matches_len_for_every_shape() {
        // (label, input, expected) — the four shapes a count seam must get right:
        // nothing, one, several distinct, and blanks (counted, not ignored).
        let cases: &[(&str, Vec<String>, usize)] = &[
            ("empty literal", vec![], 0),
            ("empty owned", Vec::new(), 0),
            ("single", vec!["crates/memnoth-mcp".into()], 1),
            (
                "mixed",
                vec!["crates/memnoth-mcp".into(), "CLI".into(), "web".into()],
                3,
            ),
            ("blank", vec!["".into(), "   ".into(), "".into()], 3),
        ];
        for (label, paths, expected) in cases {
            assert_eq!(kg_index_count(paths), *expected, "{label}");
            // Composition invariant: the count is exactly len(), and it agrees
            // with the number rendered on the first line of the block helper.
            assert_eq!(kg_index_count(paths), paths.len(), "{label}");
            assert_eq!(
                kg_index_count(paths),
                render_kg_index_status(paths)
                    .lines()
                    .next()
                    .and_then(|line| line.strip_prefix("kg indexes="))
                    .and_then(|n| n.parse::<usize>().ok())
                    .unwrap(),
                "{label}: count parity"
            );
        }
    }

    fn autoindex_tmp(tag: &str, git_marker: bool) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "memnoth-autoindex-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        if git_marker {
            std::fs::create_dir_all(dir.join(".git")).unwrap();
        }
        std::fs::write(dir.join("src/a.rs"), "fn alpha_probe() {}\n").unwrap();
        std::fs::write(dir.join("src/b.rs"), "fn beta_probe() { alpha_probe(); }\n").unwrap();
        dir
    }

    fn graph_symbols(root: &Path) -> i64 {
        // Tolerant while the background indexer still holds the file: a
        // locked or half-written graph reads as 0 and the poll retries.
        if root.join(".memnoth/graph.db").is_file() {
            crate::cli_graph::CliGraph::open(root)
                .map(|graph| graph.status()["symbols"].as_i64().unwrap_or(0))
                .unwrap_or(0)
        } else if root.join(".memnoth/kg.db").is_file() {
            memnoth_codegraph::open_store(&root.join(".memnoth/kg.db"))
                .ok()
                .and_then(|store| store.symbol_count().ok())
                .unwrap_or(0) as i64
        } else {
            0
        }
    }

    fn wait_for_graph(root: &Path) -> bool {
        // The file appears before its rows commit (the bundled indexer opens
        // the store first), so poll for symbols, not mere existence.
        for _ in 0..400 {
            if graph_symbols(root) > 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        false
    }

    #[test]
    fn autoindex_switch_is_a_pure_predicate_over_the_env_value() {
        assert!(autoindex_enabled_value(None));
        assert!(autoindex_enabled_value(Some("1")));
        assert!(autoindex_enabled_value(Some("true")));
        assert!(!autoindex_enabled_value(Some("0")));
        assert!(!autoindex_enabled_value(Some("false")));
        assert!(!autoindex_enabled_value(Some(" off ")));
        assert!(!autoindex_enabled_value(Some("NO")));
    }

    #[test]
    fn autoindex_spawns_once_and_builds_a_fresh_repo_graph() {
        let root = autoindex_tmp("spawn", true);
        assert!(should_autoindex(&root, true), "a fresh repo must qualify");
        assert!(spawn_autoindex(&root, true), "the first attempt must spawn");
        assert!(
            !spawn_autoindex(&root, true),
            "the once-per-process guard must refuse a second spawn"
        );
        assert!(
            wait_for_graph(&root),
            "the background build must produce a graph within 10s"
        );
        assert!(
            graph_symbols(&root) > 0,
            "the auto-built graph must hold symbols"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn autoindex_disabled_and_non_repo_spawn_nothing() {
        let disabled = autoindex_tmp("disabled", true);
        assert!(!spawn_autoindex(&disabled, false));
        let non_repo = autoindex_tmp("nonrepo", false);
        assert!(!should_autoindex(&non_repo, true));
        assert!(!spawn_autoindex(&non_repo, true));
        std::thread::sleep(std::time::Duration::from_millis(200));
        for root in [&disabled, &non_repo] {
            assert!(
                !root.join(".memnoth/graph.db").exists() && !root.join(".memnoth/kg.db").exists(),
                "nothing may be indexed here: {}",
                root.display()
            );
            let _ = std::fs::remove_dir_all(root);
        }
    }

    /// The modern handshake wiring: a `server/discover` against a fresh repo
    /// (vault inside its `.memnoth`) leaves the response untouched and builds
    /// the graph behind it.
    #[test]
    fn autoindex_fires_after_discover_for_a_fresh_repo() {
        let root = autoindex_tmp("discover", true);
        std::fs::create_dir_all(root.join(".memnoth")).unwrap();
        let vault = root.join(".memnoth/vault.db");
        let engine = memnoth_engine::open_in_memory().unwrap();
        let coord = memnoth_coord::Coord::open(&vault).unwrap();
        let resp = crate::handle_message_for_profile(
            &engine,
            &coord,
            crate::Profile::Full,
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "server/discover",
                "params": {"clientInfo": {"name": "autoindex-test", "version": "1"}},
            }),
            None,
            Some(&vault),
        )
        .expect("discover must answer");
        assert!(resp.get("result").is_some(), "discover answered: {resp}");
        assert!(
            wait_for_graph(&root),
            "discover must have kicked off the background build"
        );
        assert!(graph_symbols(&root) > 0, "the graph must hold symbols");
        drop(coord);
        drop(engine);
        let _ = std::fs::remove_dir_all(&root);
    }
}
