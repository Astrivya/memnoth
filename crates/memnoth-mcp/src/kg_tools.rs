//! The code-graph tool handlers: every `kg_*` call body, one module.
//!
//! Split out of `lib.rs` because that file is a tracked oversized one — the
//! ratchet forbids it growing, and this group is a whole subject rather than an
//! arbitrary N lines, which is the same reason `kg_index.rs` already holds the
//! indexing half. `lib.rs` keeps the *catalogue* (names, schemas, profiles, and
//! the arm that gets here); the bodies and the engine calls they make live here.
//!
//! Nothing in this module knows about the transport, the profile gate or the
//! task machinery — a name that arrives here has already been authorised.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result};
use memnoth_codegraph::{DEFAULT_BUDGET, blast_radius, blast_radius_page, explore, open_store};
use serde_json::{Value, json};

static TRUSTED_WORKSPACE_ROOT: OnceLock<PathBuf> = OnceLock::new();

/// Freeze the one workspace this server process may expose to graph tools.
/// An explicit setting wins, then a workspace-local vault, then startup cwd.
pub(crate) fn configure_trusted_workspace(vault: Option<&Path>) -> Result<()> {
    let configured = std::env::var("MEMNOTH_MCP_WORKSPACE")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let root = match configured {
        Some(path) => PathBuf::from(path),
        None => crate::workspace_root_for_vault(vault).unwrap_or(std::env::current_dir()?),
    }
    .canonicalize()
    .context("resolving the trusted MCP workspace")?;
    if !root.is_dir() {
        anyhow::bail!("the trusted MCP workspace is not a directory");
    }
    // Idempotent for the same root: a second configure (serve stacking, an
    // embedder re-entry) with the identical workspace is a no-op, while a
    // *different* root is a real conflict and still refused.
    match TRUSTED_WORKSPACE_ROOT.set(root.clone()) {
        Ok(()) => Ok(()),
        Err(_) => match TRUSTED_WORKSPACE_ROOT.get() {
            Some(existing) if *existing == root => Ok(()),
            _ => anyhow::bail!(
                "the MCP trusted workspace was already configured to a different root"
            ),
        },
    }
}

/// The trusted workspace root frozen at startup, when one was configured.
pub(crate) fn trusted_workspace_root() -> Option<PathBuf> {
    TRUSTED_WORKSPACE_ROOT.get().cloned()
}

/// Display form of a canonicalized path: Windows `\\?\` verbatim prefixes
/// (and `\\?\UNC\`) are stripped so tool output names paths hosts can use.
pub(crate) fn display_path(path: &Path) -> String {
    let text = path.display().to_string();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        text
    }
}

/// Inject the process workspace for graph calls and refuse caller-supplied
/// paths outside it. Canonicalization also catches symlink escapes.
pub(crate) fn bind_trusted_workspace(args: &Value, vault: Option<&Path>) -> Result<Value> {
    let root = TRUSTED_WORKSPACE_ROOT.get().cloned().or_else(|| {
        crate::workspace_root_for_vault(vault).and_then(|path| path.canonicalize().ok())
    });
    let Some(root) = root else {
        // Fail closed: with no trusted root, a caller-supplied workspace is
        // exactly the escape this pin exists to prevent. Graph tools refuse
        // rather than indexing whatever directory the caller names.
        anyhow::bail!(
            "graph tools require a trusted MCP workspace (set MEMNOTH_MCP_WORKSPACE or serve a workspace-local vault); refusing to use a caller-supplied workspace"
        );
    };
    let requested = args
        .get("workspace")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| root.clone());
    let requested = requested
        .canonicalize()
        .context("resolving the requested MCP workspace")?;
    if !requested.starts_with(&root) {
        anyhow::bail!("graph tools may only use the MCP server's trusted workspace");
    }
    if !requested.is_dir() {
        anyhow::bail!("the requested MCP workspace is not a directory");
    }
    let mut bound = args.clone();
    bound["workspace"] = json!(display_path(&requested));
    Ok(bound)
}

/// The server-owned workspace root the filesystem and git tools are confined
/// to. Resolution order matches [`crate::served_workspace_root`]: the frozen
/// trusted root, a workspace-local vault, `MEMNOTH_MCP_WORKSPACE`, then the
/// process cwd. The result is canonicalized and must be a directory; a caller
/// never chooses this root.
pub(crate) fn confined_workspace_root(vault: Option<&Path>) -> Result<PathBuf> {
    let root = TRUSTED_WORKSPACE_ROOT
        .get()
        .cloned()
        .or_else(|| crate::workspace_root_for_vault(vault))
        .or_else(|| {
            std::env::var("MEMNOTH_MCP_WORKSPACE")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| std::env::current_dir().ok())
        .ok_or_else(|| anyhow::anyhow!("no trusted MCP workspace root is available"))?;
    let root = root
        .canonicalize()
        .with_context(|| format!("resolving the trusted MCP workspace {}", root.display()))?;
    if !root.is_dir() {
        anyhow::bail!(
            "the trusted MCP workspace is not a directory: {}",
            root.display()
        );
    }
    Ok(root)
}

/// Resolve a caller-supplied filesystem path inside `root`. Relative paths are
/// rooted at the trusted workspace; absolute paths are accepted only when they
/// resolve inside it. Canonicalization resolves `..` and symlinks, so neither
/// can escape the workspace.
pub(crate) fn resolve_workspace_path(root: &Path, raw: &str) -> Result<PathBuf> {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let candidate = Path::new(raw);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        root.join(candidate)
    };
    let resolved = joined
        .canonicalize()
        .with_context(|| format!("resolving workspace path `{raw}`"))?;
    if !resolved.starts_with(&root) {
        anyhow::bail!("path `{raw}` escapes the MCP server's trusted workspace");
    }
    Ok(resolved)
}

use crate::{
    arg_str, arg_usize, cross_encoder, freshness_of, load_communities, referenced_staleness_notice,
    rerank_cross_encoder_symbols, stamped, workspace_root_for_vault,
};

/// Resolve a graph call's workspace argument. Dispatch binds this to one trusted
/// server root before execution; the argument may select a directory within that
/// root. It is optional because the server supplies its root.
pub(crate) fn workspace_arg(args: &Value) -> Result<String> {
    if let Some(workspace) = args
        .get("workspace")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|workspace| !workspace.is_empty())
    {
        return Ok(workspace.to_string());
    }
    if let Ok(workspace) = std::env::var("MEMNOTH_MCP_WORKSPACE") {
        let workspace = workspace.trim();
        if !workspace.is_empty() {
            return Ok(workspace.to_string());
        }
    }
    match std::env::current_dir() {
        Ok(dir) => Ok(dir.display().to_string()),
        Err(error) => anyhow::bail!(
            "no workspace argument, no MEMNOTH_MCP_WORKSPACE, and no working directory ({error})"
        ),
    }
}

/// Fill in `workspace` for a `kg_*` call from the vault's own location.
///
/// `memnoth mcp call --root` names the checkout in the CLI rather than in the tool arguments, and
/// the vault it opens is `<root>/.memnoth/vault.db` — the same fact [`workspace_root_for_vault`]
/// reads for resources. Any argument the caller did pass is left exactly as it was.
pub(crate) fn with_default_workspace(
    name: &str,
    args: &Value,
    vault: Option<&std::path::Path>,
) -> Value {
    if !name.starts_with("kg_") || args.get("workspace").is_some() {
        return args.clone();
    }
    let Some(root) = workspace_root_for_vault(vault) else {
        return args.clone();
    };
    let mut filled = args.clone();
    filled["workspace"] = json!(root.display().to_string());
    filled
}

/// An answer for a question this graph has no data to support.
///
/// The alternative — an empty list — reads as "there are none", and a model
/// will act on that. The two fields that matter are `supported: false` and the
/// reason, because a caller can then stop asking instead of concluding.
fn unsupported(tool: &str, reason: &str, instead: Option<&str>) -> Value {
    let mut answer = json!({
        "tool": tool,
        "supported": false,
        "reason": reason,
    });
    if let Some(instead) = instead {
        answer["instead"] = json!(instead);
    }
    answer
}

/// An unindexed workspace cannot answer a graph question.
///
/// Returning an empty list with `supported: true` reads as "there are none",
/// and a model acts on that. The typed fields stay present so a host validating
/// `outputSchema` still sees the shape it declared; the boolean and the reason
/// say why the zeros are not a finding. `with_support` never overwrites `false`.
fn unindexed(tool: &str, mut answer: Value) -> Value {
    answer["tool"] = json!(tool);
    answer["supported"] = json!(false);
    answer["reason"] =
        json!("this workspace has no code graph — call kg_index first, then ask again");
    answer["instead"] = json!("kg_index");
    answer
}

/// Whether a path looks like a test, for `include_tests: false`.
///
/// Same conventions as the CLI's `kg` reports, so an agent asking both
/// surfaces the same question sees the same rows.
fn looks_like_test(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.starts_with("tests/")
        || path.contains("/tests/")
        || path.contains("/test/")
        || path.contains("__tests__")
        || name.starts_with("test_")
        || name.ends_with("_test.rs")
        || name.ends_with(".test.ts")
        || name.ends_with(".test.tsx")
        || name.ends_with(".spec.ts")
        || name.ends_with(".spec.tsx")
}

/// The server's own graph, opened only when this workspace actually has one.
///
/// `Store::open` creates the file it is given, so opening it unconditionally
/// turned "this workspace was never indexed" into an empty graph that answers
/// every question with "nothing" — the most misleading answer a tool can give.
/// How many immediate child directories one `kg_status` scan may consider.
/// Bounds the stat/open cost at a multi-repo root; `scan_capped` says when
/// the bound was hit instead of silently reporting a partial inventory.
const MULTI_REPO_SCAN_CAP: usize = 32;

/// Child directory names the multi-repo scan never descends into: build and
/// dependency trees that cannot hold a workspace graph of their own here.
const MULTI_REPO_SKIP: &[&str] = &["target", "node_modules", "sandbox"];

/// Per-child-repo counts for a workspace root that has no graph of its own:
/// immediate child directories (depth 1 only, hidden and skipped names
/// excluded, sorted for a stable answer) holding a CLI graph, capped at
/// [`MULTI_REPO_SCAN_CAP`] candidates. Returns the rows and whether the cap
/// cut the candidate list. Counts only — no per-child staleness sweep.
fn child_repo_statuses(root: &Path) -> (Vec<Value>, bool) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return (Vec::new(), false);
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter(|path| {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            !name.starts_with('.') && !MULTI_REPO_SKIP.contains(&name)
        })
        .collect();
    dirs.sort();
    let capped = dirs.len() > MULTI_REPO_SCAN_CAP;
    dirs.truncate(MULTI_REPO_SCAN_CAP);
    let repos = dirs
        .iter()
        .filter_map(|child| {
            let graph = crate::cli_graph::CliGraph::open(child)?;
            let (files, symbols, references) = graph.counts();
            Some(json!({
                "name": child.file_name().and_then(|n| n.to_str()).unwrap_or_default(),
                "workspace": display_path(child),
                "files_indexed": files,
                "symbols": symbols,
                "references": references,
            }))
        })
        .collect();
    (repos, capped)
}

fn legacy_store(root: &Path) -> Result<memnoth_codegraph::Store> {
    let path = root.join(".memnoth/kg.db");
    if !path.is_file() {
        anyhow::bail!(
            "this workspace has no code graph — run `memnoth kg index` (or call kg_index), then ask again"
        );
    }
    open_store(&path)
}

/// What a symbol mentions inside its own body, from the CLI's graph.
///
/// This is the one question on this surface that needs `refs.container` — the
/// innermost declaration a mention sits in — so it is a query rather than a
/// projection of another tool's answer. Duplicated from `kg callees` on
/// purpose, with the same rule, because an agent and a person asking the same
/// checkout must get the same rows; `CliGraph::dead` argues the same case.
///
/// Mention-shaped, not resolved: a mention in a comment inside the body is
/// counted, and a same-named local in another body is not. The answer says so
/// rather than leaving the model to assume call edges.
fn callees_from_cli_graph(
    root: &Path,
    symbol: &str,
    limit: usize,
    indexed: Value,
) -> Result<Value> {
    use rusqlite::{Connection, OpenFlags, params_from_iter};

    let path = root.join(".memnoth").join("graph.db");
    let conn = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;

    let has_container = conn
        .prepare("PRAGMA table_info(refs)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .flatten()
        .any(|column| column == "container");
    if !has_container {
        return Ok(unsupported(
            "kg_callees",
            "this graph was built before refs recorded the declaration around a mention, so it cannot say what a symbol calls",
            Some("run kg_index to rebuild it, or use kg_impact for who mentions the symbol"),
        ));
    }

    // Exact name first, then a qualified spelling's last segment — the same
    // fallback every other lookup makes, so all of them resolve to one subject.
    let mut names: Vec<String> = Vec::new();
    {
        let mut statement = conn.prepare("SELECT DISTINCT name FROM symbols WHERE name = ?1")?;
        names.extend(
            statement
                .query_map([symbol], |row| row.get::<_, String>(0))?
                .flatten(),
        );
    }
    if names.is_empty() {
        let segment = symbol
            .rsplit("::")
            .next()
            .unwrap_or(symbol)
            .rsplit('.')
            .next()
            .unwrap_or(symbol);
        let mut statement = conn.prepare(
            "SELECT DISTINCT name FROM symbols
              WHERE name = ?1 OR name LIKE '%::' || ?1 OR name LIKE '%.' || ?1",
        )?;
        names.extend(
            statement
                .query_map([segment], |row| row.get::<_, String>(0))?
                .flatten(),
        );
    }
    // The extractor records the innermost declaration's own name as the
    // container, so `Type::method` lives under `method`. Ask for both spellings
    // or a qualified name would report "this calls nothing".
    let mut segments: Vec<String> = Vec::new();
    for name in &names {
        let segment = name
            .rsplit("::")
            .next()
            .unwrap_or(name)
            .rsplit('.')
            .next()
            .unwrap_or(name)
            .to_string();
        if !names.contains(&segment) && !segments.contains(&segment) {
            segments.push(segment);
        }
    }
    names.extend(segments);

    if names.is_empty() {
        return Ok(json!({
            "graph": "memnoth kg",
            "symbol": symbol,
            "resolved": false,
            "callees": [],
            "truncated": false,
            "note": "no declaration by that name; `kg_search` finds the spelling",
            "indexed": indexed,
        }));
    }

    let limit = limit.max(1);
    let placeholders = vec!["?"; names.len()].join(",");
    // The same declaration scoping `kg callees` uses: a mention counts only
    // when it sits inside this declaration and the name it mentions is itself
    // declared. A file-level co-occurrence list would answer a different
    // question under this tool's name.
    let sql = format!(
        "SELECT r.name, r.path, r.line FROM refs r
          WHERE r.container IN ({placeholders})
            AND EXISTS (SELECT 1 FROM symbols s WHERE s.name = r.name)
          ORDER BY r.path, r.line LIMIT {}",
        limit.saturating_add(1).saturating_mul(4)
    );
    let rows: Vec<(String, String, i64)> = {
        let mut statement = conn.prepare(&sql)?;
        statement
            .query_map(params_from_iter(names.iter()), |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .flatten()
            .collect()
    };
    let mut truncated = rows.len() >= limit.saturating_mul(4);

    // One read per file, as every other row-carrying tool does: the context
    // line is what makes a list of names judgeable without opening an editor.
    // A mention in a comment is not a call, so the same `is_call_shaped` rule
    // the CLI uses decides which rows are listed here.
    let mut cache: HashMap<String, Vec<String>> = HashMap::new();
    let mut callees: Vec<Value> = Vec::new();
    for (name, path, line) in rows {
        let lines = cache.entry(path.clone()).or_insert_with(|| {
            std::fs::read_to_string(root.join(&path))
                .map(|text| text.lines().map(|line| line.trim().to_string()).collect())
                .unwrap_or_default()
        });
        let context = lines
            .get(line.saturating_sub(1) as usize)
            .cloned()
            .unwrap_or_default();
        if !memnoth_codegraph::is_call_shaped(&context, &name) {
            continue;
        }
        if callees.len() >= limit {
            truncated = true;
            break;
        }
        callees.push(json!({
            "name": name,
            "path": path,
            "line": line,
            "context": context,
            "kind": "callee",
            "call_shaped": true,
        }));
    }

    Ok(json!({
        "graph": "memnoth kg",
        "symbol": symbol,
        "resolved": true,
        "callees": callees,
        "truncated": truncated,
        "note": "names mentioned inside this symbol's body; `call_shaped` is the line's shape, not a resolved call edge",
        "indexed": indexed,
    }))
}

/// Answer one `kg_*` tool call.
///
/// The match is exhaustive over the names `tools_call` routes here and bails on
/// anything else, so a name that is added to the catalogue without a body fails
/// loudly at the first call rather than silently falling through.
/// Every KG answer carries `supported`.
///
/// `kg_tools` answers in three shapes — the cli-graph object, the legacy store's
/// object, and [`unsupported`] — and a host could not tell "this graph cannot
/// answer" from "the answer is empty" without reading prose. One field at the one
/// place every answer passes makes that a boolean, and lets all eleven primary
/// tools declare the same envelope in their `outputSchema`.
pub(crate) fn call(name: &str, args: &Value) -> Result<Value> {
    dispatch(name, args).map(|value| with_support(with_workspace_echo(name, args, value)))
}

/// Strip Windows verbatim prefixes from every `path`/`workspace`/`file`
/// string field in a graph answer, recursively: a canonicalized root must
/// never surface as `\\?\C:\...` or `\\?\UNC\...` in tool output.
fn normalize_path_fields(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                if matches!(key.as_str(), "path" | "workspace" | "file")
                    && let Some(text) = child.as_str()
                {
                    *child = json!(normalize_path_str(text));
                }
                normalize_path_fields(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                normalize_path_fields(item);
            }
        }
        _ => {}
    }
}

fn normalize_path_str(text: &str) -> String {
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        text.to_string()
    }
}

/// Echo the normalized workspace on the three answers agents orient by
/// (`kg_explore` / `kg_search` / `kg_status`). `kg_status` already carried
/// one — raw, with verbatim prefixes intact; the other two carried none, so
/// a miss never said which tree it missed in.
fn with_workspace_echo(name: &str, args: &Value, mut value: Value) -> Value {
    if !matches!(name, "kg_explore" | "kg_search" | "kg_status") {
        return value;
    }
    if let Ok(workspace) = workspace_arg(args)
        && let Some(object) = value.as_object_mut()
    {
        object.insert(
            "workspace".to_string(),
            json!(display_path(Path::new(&workspace))),
        );
    }
    normalize_path_fields(&mut value);
    value
}

/// The evidence behind every answer in this module.
///
/// The CLI graph stores textual mentions from the line scanner in
/// `src/kg/extract.rs`; the bundled fallback uses its own line extractor.
/// Neither asks tree-sitter or a language server for an edge, so the wire
/// stamp is `lexical` even when a stronger backend is compiled into this
/// build. `best_available()` describes the build, not the edges, and using it
/// here was the bug `tests/kg_precision_truth.rs` now catches.
fn graph_precision() -> &'static str {
    memnoth_codegraph::Precision::Lexical.label()
}

/// Stamp `supported: true` on a successful answer. `unsupported` already answers
/// with `false`, and `or_insert` is what keeps it from being overwritten here.
fn with_support(mut answer: Value) -> Value {
    if let Some(object) = answer.as_object_mut() {
        object.entry("supported").or_insert(json!(true));
    }
    answer
}

/// Parse compose files and route declarations under `root` into a service map.
pub(crate) fn service_map_report(root: &Path) -> Value {
    let mut compose_files = Vec::new();
    collect_compose(root, 0, &mut compose_files);
    let mut services: Vec<Value> = Vec::new();
    for path in compose_files {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let mut in_services = false;
        let mut current: Option<serde_json::Map<String, Value>> = None;
        let flush = |current: &mut Option<serde_json::Map<String, Value>>,
                     services: &mut Vec<Value>| {
            if let Some(service) = current.take() {
                services.push(Value::Object(service));
            }
        };
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let indent = line.chars().take_while(|ch| *ch == ' ').count();
            if !in_services {
                if trimmed == "services:" {
                    in_services = true;
                }
                continue;
            }
            if indent == 0 {
                flush(&mut current, &mut services);
                in_services = false;
                continue;
            }
            if indent <= 2 && trimmed.ends_with(':') && !trimmed.starts_with('-') {
                flush(&mut current, &mut services);
                let name = trimmed
                    .trim_end_matches(':')
                    .trim()
                    .trim_matches(['"', '\''])
                    .to_string();
                let mut map = serde_json::Map::new();
                map.insert("name".into(), json!(name));
                map.insert("source".into(), json!(relative));
                map.insert("ports".into(), json!([]));
                map.insert("depends_on".into(), json!([]));
                current = Some(map);
                continue;
            }
            let Some(service) = current.as_mut() else {
                continue;
            };
            if let Some((key, value)) = trimmed.split_once(':') {
                let key = key.trim();
                let value = value.trim().trim_matches(['"', '\'']);
                match key {
                    "image" if !value.is_empty() => {
                        service.insert("image".into(), json!(value));
                    }
                    "build" => {
                        service.insert("build".into(), json!(value));
                    }
                    "container_name" if !value.is_empty() => {
                        service.insert("container_name".into(), json!(value));
                    }
                    _ => {}
                }
            } else if let Some(port) = trimmed.strip_prefix("- ") {
                if port
                    .trim()
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == ':' || c == '-')
                {
                    if let Some(ports) = service.get_mut("ports").and_then(Value::as_array_mut) {
                        ports.push(json!(port.trim()));
                    }
                } else if service.contains_key("depends_on")
                    && !port.contains('/')
                    && let Some(deps) = service.get_mut("depends_on").and_then(Value::as_array_mut)
                {
                    deps.push(json!(port.trim()));
                }
            }
        }
        flush(&mut current, &mut services);
    }
    let routes = route_declarations(root, &mut 0);
    json!({
        "supported": true,
        "services": services,
        "count": services.len(),
        "routes": routes,
        "note": if services.is_empty() && routes.is_empty() {
            "no compose services or route declarations were found under the workspace"
        } else {
            "services come from compose files; routes come from common route declarations"
        },
    })
}

fn collect_compose(dir: &Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
    if depth > 3 || out.len() >= 20 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if path.is_dir() {
            if matches!(
                name.as_str(),
                ".git" | "node_modules" | "target" | ".memnoth" | "dist" | "build"
            ) {
                continue;
            }
            collect_compose(&path, depth + 1, out);
            continue;
        }
        if (name.starts_with("docker-compose") || name.starts_with("compose"))
            && (name.ends_with(".yml") || name.ends_with(".yaml"))
        {
            out.push(path);
        }
    }
}

fn route_declarations(root: &Path, seen: &mut usize) -> Vec<Value> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        if *seen >= 200 || out.len() >= 100 {
            break;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if path.is_dir() {
            if matches!(
                name.as_str(),
                ".git" | "node_modules" | "target" | ".memnoth" | "dist" | "build"
            ) {
                continue;
            }
            out.extend(route_declarations(&path, seen));
            continue;
        }
        if !matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("ts" | "tsx" | "js" | "jsx" | "py" | "rs" | "go")
        ) {
            continue;
        }
        *seen += 1;
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        for (index, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            let route = if let Some(rest) = trimmed
                .strip_prefix("app.get(")
                .or_else(|| trimmed.strip_prefix("app.post("))
                .or_else(|| trimmed.strip_prefix("router.get("))
                .or_else(|| trimmed.strip_prefix("router.post("))
            {
                let method = if trimmed.contains(".get(") {
                    "GET"
                } else {
                    "POST"
                };
                rest.split([',', ')']).next().map(|path| {
                    (
                        method,
                        path.trim().trim_matches(['"', '\'', '`']).to_string(),
                    )
                })
            } else if let Some(rest) = trimmed.strip_prefix("@app.route(") {
                rest.split([',', ')']).next().map(|path| {
                    (
                        "ROUTE",
                        path.trim().trim_matches(['"', '\'', '`']).to_string(),
                    )
                })
            } else {
                None
            };
            if let Some((method, route)) = route
                && !route.is_empty()
            {
                out.push(json!({
                    "method": method,
                    "path": route,
                    "file": relative,
                    "line": index + 1,
                }));
            }
        }
    }
    out
}

/// Bridge `kg_semdiff` to the CLI's canonical structural-diff receipt when a
/// sibling `memnoth` binary is available.
fn semdiff_via_cli(root: &Path, base: &str, head: &str) -> Option<Value> {
    let mut candidates = Vec::new();
    if let Ok(explicit) = std::env::var("MEMNOTH_CLI_BIN") {
        candidates.push(std::path::PathBuf::from(explicit));
    }
    if let Ok(current) = std::env::current_exe()
        && let Some(dir) = current.parent()
    {
        for name in ["mn.exe", "mn", "memnoth.exe", "memnoth"] {
            candidates.push(dir.join(name));
        }
    }
    let binary = candidates.into_iter().find(|path| path.is_file())?;
    let output = std::process::Command::new(binary)
        .arg("--root")
        .arg(root)
        .args(["kg", "semdiff", base, head, "--json"])
        .current_dir(root)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let mut value: Value = serde_json::from_slice(&output.stdout).ok()?;
    if let Some(data) = value.get("data").cloned() {
        value = data;
    }
    if let Some(object) = value.as_object_mut() {
        object.insert("supported".into(), json!(true));
        object.insert("engine".into(), json!("memnoth kg semdiff"));
    }
    Some(value)
}

#[derive(Debug, Default)]
struct KgHunks {
    added: Vec<(usize, usize)>,
    removed: Vec<(usize, usize)>,
}

fn kg_span_overlaps(ranges: &[(usize, usize)], start: usize, end: usize) -> bool {
    let end = end.max(start);
    ranges.iter().any(|(range_start, count)| {
        if *count == 0 {
            return false;
        }
        let range_end = range_start.saturating_add(*count).saturating_sub(1);
        start <= range_end && *range_start <= end
    })
}

/// Parse a `--unified=0` diff into per-file changed ranges and deleted paths.
fn parse_kg_diff(diff: &str) -> (HashMap<String, KgHunks>, HashSet<String>) {
    let mut hunks: HashMap<String, KgHunks> = HashMap::new();
    let mut deleted: HashSet<String> = HashSet::new();
    let mut current: Option<String> = None;
    let mut old_path: Option<String> = None;
    let clean = |raw: &str| -> Option<String> {
        let raw = raw.trim().trim_matches('"');
        if raw == "/dev/null" {
            return None;
        }
        let raw = raw
            .strip_prefix("a/")
            .or_else(|| raw.strip_prefix("b/"))
            .unwrap_or(raw);
        Some(raw.to_string())
    };
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            current = None;
            old_path = None;
            continue;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            old_path = clean(rest);
            continue;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            let raw = rest.trim();
            if raw == "/dev/null" {
                if let Some(old) = old_path.take() {
                    deleted.insert(old);
                }
                current = None;
            } else {
                current = clean(raw);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("@@ ") {
            let Some(path) = &current else { continue };
            let mut parts = rest.split_whitespace();
            let (Some(old), Some(new)) = (parts.next(), parts.next()) else {
                continue;
            };
            let parse_range = |token: &str| -> Option<(usize, usize)> {
                let (start, count) = token.split_once(',').unwrap_or((token, "1"));
                Some((start.parse().ok()?, count.parse().ok()?))
            };
            let (Some((old_start, old_count)), Some((new_start, new_count))) = (
                parse_range(old.trim_start_matches('-')),
                parse_range(new.trim_start_matches('+')),
            ) else {
                continue;
            };
            let entry = hunks.entry(path.clone()).or_default();
            if old_count > 0 {
                entry.removed.push((old_start, old_count));
            }
            if new_count > 0 {
                entry.added.push((new_start, new_count));
            }
        }
    }
    (hunks, deleted)
}

fn dispatch(name: &str, args: &Value) -> Result<Value> {
    match name {
        "kg_index" => crate::kg_index::run_kg_index(args, None),
        "kg_impact" => {
            let workspace = workspace_arg(args)?;
            let symbol = arg_str(args, "symbol")?;
            let depth = arg_usize(args, "depth", 1) as u32;
            let include_tests = args
                .get("include_tests")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let root = std::path::Path::new(&workspace);
            // One graph per workspace: `memnoth kg index` writes
            // `.memnoth/graph.db`, and this is where the agent reads the same
            // rows the person sees.
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                let impact = graph.impact(&symbol, depth)?;
                let mut impacted = impact["references"].as_array().cloned().unwrap_or_default();
                // `include_tests` is not decorative: a caller asking for
                // production call sites does not want a test file listed
                // because the CLI graph happens to mention the name there.
                if !include_tests {
                    impacted
                        .retain(|row| !looks_like_test(row["path"].as_str().unwrap_or_default()));
                }
                let direct = impacted.len();
                return Ok(json!({
                    "target": symbol,
                    "precision": graph_precision(),
                    "counts": {"exact": 0, "likely": 0, "direct": direct, "transitive": 0},
                    "impacted": impacted,
                    "truncated": impact["truncated"].clone(),
                    "include_tests": include_tests,
                }));
            }
            match legacy_store(root) {
                Ok(store) => {
                    let imp = blast_radius(
                        &store,
                        &symbol,
                        depth as usize,
                        DEFAULT_BUDGET,
                        include_tests,
                    )?;
                    let impacted: Vec<Value> = imp
                        .direct
                        .iter()
                        .map(|caller| {
                            json!({
                                "name": caller.qname,
                                "file": caller.file,
                                "line": caller.line,
                                "kind": caller.kind,
                            })
                        })
                        .collect();
                    let direct = impacted.len();
                    let transitive = imp.transitive_symbols.len();
                    Ok(json!({
                        "target": symbol,
                        "precision": memnoth_codegraph::Precision::parse(&imp.precision)
                            .unwrap_or(memnoth_codegraph::Precision::Lexical)
                            .label(),
                        "counts": {"exact": 0, "likely": 0, "direct": direct, "transitive": transitive},
                        "impacted": impacted,
                    }))
                }
                // No graph, no blast radius — but this tool declares a typed
                // outputSchema, and an error envelope is not an answer a host
                // validating against that schema can read. The empty report is
                // the honest one: nothing is indexed, so nothing is impacted.
                Err(_) => Ok(unindexed(
                    "kg_impact",
                    json!({
                        "target": symbol,
                        "precision": "lexical",
                        "counts": {"exact": 0, "likely": 0, "direct": 0, "transitive": 0},
                        "impacted": [],
                    }),
                )),
            }
        }
        "kg_trace" => {
            let workspace = workspace_arg(args)?;
            let symbol = arg_str(args, "symbol")?;
            let page_size = arg_usize(args, "page_size", 20);
            let cursor = args
                .get("cursor")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let root = std::path::Path::new(&workspace);
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                return graph.trace_page(&symbol, page_size, cursor.as_deref());
            }
            let store = legacy_store(root)?;
            let page = blast_radius_page(
                &store,
                &symbol,
                2,
                DEFAULT_BUDGET,
                false,
                page_size,
                cursor.as_deref(),
            )?;
            stamped(&page, &store, root)
        }
        "kg_callees" => {
            let workspace = workspace_arg(args)?;
            let symbol = arg_str(args, "symbol")?;
            let limit = arg_usize(args, "limit", 50);
            let root = std::path::Path::new(&workspace);
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                // The same resolution `kg_impact` performs, so an unknown name is
                // reported unresolved instead of as "this function calls nothing".
                let subject = graph.impact(&symbol, 1)?;
                if subject["resolved"] != json!(true) {
                    return Ok(json!({
                        "graph": "memnoth kg",
                        "symbol": symbol,
                        "resolved": false,
                        "callees": [],
                        "truncated": false,
                        "note": "no declaration by that name; `kg_search` finds the spelling",
                        "indexed": subject["indexed"].clone(),
                    }));
                }
                return callees_from_cli_graph(root, &symbol, limit, subject["indexed"].clone());
            }
            // With no graph at all, the answer is not "this graph cannot say
            // what it calls" — there is no graph. Name the missing index.
            if !root.join(".memnoth").join("kg.db").is_file() {
                return Ok(unindexed("kg_callees", json!({"symbol": symbol})));
            }
            // The bundled graph records mentions, not the declaration a mention
            // sits in, so it cannot answer this one at all.
            Ok(unsupported(
                "kg_callees",
                "the bundled graph does not record which declaration a mention sits in, so it cannot say what a symbol calls",
                Some(
                    "kg_impact on the symbol lists the places it is mentioned; kg_explore names its definition",
                ),
            ))
        }
        "kg_def" => {
            let workspace = workspace_arg(args)?;
            let symbol = arg_str(args, "symbol")?;
            let root = std::path::Path::new(&workspace);
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                let explored = graph.explore(&symbol)?;
                let definitions: Vec<Value> = explored["definitions"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let resolved = !definitions.is_empty();
                return Ok(json!({
                    "symbol": symbol,
                    "resolved": resolved,
                    "precision": graph_precision(),
                    "definitions": definitions,
                }));
            }
            match legacy_store(root) {
                Ok(store) => {
                    let explored = explore(&store, root, &symbol)?;
                    let info = &explored.symbol;
                    let resolved = !info.file.is_empty();
                    let definitions = if resolved {
                        vec![json!({
                            "name": info.qname,
                            "kind": info.kind,
                            "file": info.file,
                            "line": info.line,
                            "signature": info.signature,
                            "doc_comment": info.doc_comment,
                        })]
                    } else {
                        Vec::new()
                    };
                    Ok(json!({
                        "symbol": symbol,
                        "resolved": resolved,
                        "precision": explored.precision.label(),
                        "definitions": definitions,
                    }))
                }
                // Unindexed workspace: the typed answer, empty. See `kg_impact`.
                Err(_) => Ok(unindexed(
                    "kg_def",
                    json!({
                        "symbol": symbol,
                        "resolved": false,
                        "precision": "lexical",
                        "definitions": [],
                    }),
                )),
            }
        }
        "kg_refs" => {
            let workspace = workspace_arg(args)?;
            let symbol = arg_str(args, "symbol")?;
            let limit = arg_usize(args, "limit", 100).max(1);
            let root = std::path::Path::new(&workspace);
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                let impact = graph.impact(&symbol, 1)?;
                let mut references = impact["references"].as_array().cloned().unwrap_or_default();
                let listed = references.len();
                references.truncate(limit);
                return Ok(json!({
                    "symbol": symbol,
                    "resolved": impact["resolved"].clone(),
                    "precision": graph_precision(),
                    "references": references,
                    "references_direct": listed,
                }));
            }
            match legacy_store(root) {
                Ok(store) => {
                    let mut stmt = store
                        .conn()
                        .prepare("SELECT 1 FROM symbols WHERE qname = ? LIMIT 1")?;
                    let mut cursor = stmt.query(rusqlite::params![symbol])?;
                    let resolved = cursor.next()?.is_some();
                    drop(cursor);
                    drop(stmt);
                    let imp = blast_radius(&store, &symbol, 1, DEFAULT_BUDGET, false)?;
                    let references: Vec<Value> = imp
                        .direct
                        .iter()
                        .map(|caller| {
                            json!({
                                "name": caller.qname,
                                "file": caller.file,
                                "line": caller.line,
                                "kind": caller.kind,
                            })
                        })
                        .collect();
                    let references_direct = references.len();
                    Ok(json!({
                        "symbol": symbol,
                        "resolved": resolved,
                        "precision": memnoth_codegraph::Precision::parse(&imp.precision)
                            .unwrap_or(memnoth_codegraph::Precision::Lexical)
                            .label(),
                        "references": references,
                        "references_direct": references_direct,
                    }))
                }
                // Unindexed workspace: see `kg_impact`.
                Err(_) => Ok(unindexed(
                    "kg_refs",
                    json!({
                        "symbol": symbol,
                        "resolved": false,
                        "precision": "lexical",
                        "references": [],
                        "references_direct": 0,
                    }),
                )),
            }
        }
        "kg_status" => {
            let workspace = workspace_arg(args)?;
            // Status answers "is this graph fresh?", so the default sweep must
            // cover the workspace; a small default silently reported zero stale
            // files whenever the changed path sorted past the cap. An explicit
            // max_checks still caps the sweep (0 also means every row).
            let max_checks = arg_usize(args, "max_checks", 0);
            let root = std::path::Path::new(&workspace);
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                let status = graph.status_with_checks(max_checks);
                let stale = &status["stale"];
                // `stale` is a report, not a list: changed, deleted and added
                // are three subcounts. Reading its array length always yielded
                // zero, so a changed workspace looked freshly indexed.
                let stale_files = ["changed", "deleted", "added"]
                    .iter()
                    .map(|key| stale[key].as_u64().unwrap_or(0))
                    .sum::<u64>();
                let truncated = status["truncated"].as_bool().unwrap_or(false)
                    || stale["truncated"].as_bool().unwrap_or(false);
                return Ok(json!({
                    "workspace": workspace,
                    "files_indexed": status["files"].clone(),
                    "symbols": status["symbols"].clone(),
                    "references": status["references"].clone(),
                    "stale_files": stale_files,
                    "truncated": truncated,
                    "refs_truncated": status["refs_truncated"].clone(),
                    "skipped_oversized_files": status["skipped_oversized_files"].clone(),
                    "skipped_oversized": status["skipped_oversized"].clone(),
                    "wrong_root": stale["wrong_root"].clone(),
                    "precision": graph_precision(),
                }));
            }
            match legacy_store(root) {
                Ok(store) => {
                    // The same accessor the `mem://index/status` resource uses,
                    // so the tool and the resource cannot disagree about stale
                    // files. The tool keeps its own `max_checks` because a
                    // caller asking for a full verdict is entitled to a wider
                    // sweep than a cache-hint question.
                    let freshness = freshness_of(&store, root, max_checks).ok_or_else(|| {
                        anyhow::anyhow!(
                            "no code graph at {} — run kg_index for this workspace first",
                            root.join(".memnoth/kg.db").display()
                        )
                    })?;
                    fn table_count(store: &memnoth_codegraph::Store, table: &str) -> i64 {
                        let sql = format!("SELECT COUNT(*) FROM {table}");
                        store
                            .conn()
                            .query_row(&sql, [], |row| row.get::<_, i64>(0))
                            .unwrap_or(0)
                    }
                    Ok(json!({
                        "workspace": workspace,
                        "files_indexed": table_count(&store, "files"),
                        "symbols": table_count(&store, "symbols"),
                        "references": table_count(&store, "relations"),
                        "stale_files": freshness.report.stale_files
                            + freshness.report.added_files,
                        "truncated": freshness.report.checked as usize >= max_checks && max_checks > 0,
                        "wrong_root": false,
                        "precision": graph_precision(),
                    }))
                }
                // Unindexed workspace: zeros are true (nothing is indexed),
                // but "stale_files: 0" alone reads as a fresh graph. Say why
                // the answer has no edges and what would produce them.
                // At a multi-repo root the zeros would hide indexed child
                // repos entirely, so that case aggregates them instead: the
                // top-level counts are the per-repo sums and `repos` carries
                // each child's own counts. Root-only answers are unchanged.
                Err(_) => {
                    let (repos, capped) = child_repo_statuses(root);
                    if repos.is_empty() {
                        return Ok(unindexed(
                            "kg_status",
                            json!({
                                "workspace": workspace,
                                "files_indexed": 0,
                                "symbols": 0,
                                "references": 0,
                                "stale_files": 0,
                                "precision": "lexical",
                            }),
                        ));
                    }
                    let sum = |key: &str| {
                        repos
                            .iter()
                            .map(|repo| repo[key].as_i64().unwrap_or(0))
                            .sum::<i64>()
                    };
                    let repo_count = repos.len();
                    let mut answer = unindexed(
                        "kg_status",
                        json!({
                            "workspace": workspace,
                            "files_indexed": sum("files_indexed"),
                            "symbols": sum("symbols"),
                            "references": sum("references"),
                            "stale_files": 0,
                            "precision": "lexical",
                        }),
                    );
                    answer["reason"] = json!(format!(
                        "this workspace has no code graph at {} — {repo_count} child repo(s) under it are indexed (listed in `repos`, counts summed above); per-repo staleness was not checked here, and other kg_* tools need `workspace` set to the child repo",
                        root.join(".memnoth/graph.db").display()
                    ));
                    answer["repos"] = json!(repos);
                    answer["repo_count"] = json!(repo_count);
                    if capped {
                        answer["scan_capped"] = json!(true);
                    }
                    Ok(answer)
                }
            }
        }
        "kg_explore" => {
            let workspace = workspace_arg(args)?;
            let query = arg_str(args, "query")?;
            let root = std::path::Path::new(&workspace);
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                return graph.explore(&query);
            }
            // Unindexed workspace: the typed unresolved answer, not an error
            // envelope — the dispatcher wrapper attaches fallback candidates
            // and a next step to exactly this shape.
            let store = match legacy_store(root) {
                Ok(store) => store,
                Err(_) => {
                    return Ok(unindexed(
                        "kg_explore",
                        json!({
                            "symbol": query,
                            "resolved": false,
                            "definitions": [],
                            "references": [],
                            "callers": [],
                            "precision": "lexical",
                        }),
                    ));
                }
            };
            let resp = explore(&store, root, &query)?;
            let mut value = serde_json::to_value(&resp)?;
            // One spelling of `symbol` across both graphs: the name that was
            // asked about. The legacy response put the whole record there, so it
            // moves beside it rather than being dropped.
            if let Some(record) = value.get("symbol").cloned()
                && record.is_object()
            {
                value["symbol"] = json!(query);
                value["symbol_info"] = record;
            }
            // In-band staleness transparency: the agent sees which files are
            // pending re-index in the same response it uses, without a
            // separate kg_status round-trip. This count is `explore`'s own —
            // scoped to the files it returned, which is the useful question
            // here — and only the wording is shared.
            if resp.stale_files > 0 {
                value["staleness_notice"] = json!(referenced_staleness_notice(resp.stale_files));
            }
            Ok(value)
        }
        "kg_search" => {
            let workspace = workspace_arg(args)?;
            let query = arg_str(args, "query")?;
            let limit = arg_usize(args, "limit", 20);
            let hybrid = args.get("hybrid").and_then(|v| v.as_bool()).unwrap_or(true);
            let rerank_mode: &str = args.get("rerank").and_then(|v| v.as_str()).unwrap_or("off");
            let root = std::path::Path::new(&workspace);
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                let found = graph.search(&query, limit)?;
                // The CLI graph is name matching: it has no vectors, so a
                // `hybrid: true` request cannot be honoured here. Say that
                // instead of quietly returning lexical hits under a hybrid
                // request and letting a caller assume RRF ran.
                let mut answer = json!({
                    "query": query,
                    "hits": found["hits"].clone(),
                    "precision": graph_precision(),
                    "ranking": "lexical (this graph has no vectors)",
                    "hybrid": hybrid,
                    "hybrid_available": false,
                });
                if hybrid {
                    answer["note"] =
                        json!("hybrid ranking is unavailable on this graph; hits are name matches");
                }
                return Ok(answer);
            }
            let store = match legacy_store(root) {
                Ok(store) => store,
                // Unindexed workspace: see `kg_impact`.
                Err(_) => {
                    return Ok(unindexed(
                        "kg_search",
                        json!({
                            "query": query,
                            "hits": [],
                            "precision": "lexical",
                        }),
                    ));
                }
            };

            let vectors_available = memnoth_codegraph::vec_count(&store)?;
            let mut value = if hybrid && vectors_available > 0 {
                // Over-fetch deliberately: reranking a set of exactly `limit`
                // candidates can only permute the results the fused order
                // already chose, which is the one thing a reranker is for.
                let over = limit.saturating_mul(4).clamp(limit, 100);
                let report = memnoth_codegraph::hybrid_search_with_report(&store, &query, over)?;
                let pool = report.hits.len();
                let (hits, ranking) = if rerank_mode == "cross_encoder" && pool > 1 {
                    match rerank_cross_encoder_symbols(&query, &report.hits, limit) {
                        Some((ranked, method)) => (ranked, method.to_string()),
                        None => (
                            report.hits.iter().take(limit).cloned().collect(),
                            "rrf (cross-encoder unavailable)".to_string(),
                        ),
                    }
                } else {
                    (
                        report.hits.iter().take(limit).cloned().collect(),
                        "rrf".to_string(),
                    )
                };
                json!({
                    "hits": hits.iter().map(|scored| &scored.hit).collect::<Vec<_>>(),
                    // Both counts, because they answer different questions: how
                    // much of the index could answer this query, and how much of
                    // it this query actually read.
                    "vectors_available": vectors_available,
                    "vectors_scored": report.vectors_scored,
                    // Results no single retriever returned — reached through the
                    // graph. Surfaced so a caller can tell when structure, and
                    // not text, produced an answer.
                    "added_by_proximity": report.added_by_proximity,
                    "truncated": report.truncated,
                    "rerank_pool": pool,
                    "ranking": ranking,
                })
            } else {
                json!({
                    "hits": memnoth_codegraph::search_symbols(&store, &query, limit)?,
                    "vectors_available": vectors_available,
                    "ranking": if hybrid {
                        "lexical (no vectors for this model)"
                    } else {
                        "lexical"
                    },
                })
            };
            // Say when a reranker is sitting there unused, rather than letting
            // the fused order look like the best this tool can do.
            if rerank_mode != "cross_encoder" && cross_encoder().is_some() {
                value["rerank_available"] = json!("cross_encoder");
            }
            // `kg_search` declares a typed outputSchema; the ranked hits are
            // the answer, and the extra diagnostics above would make a strict
            // host reject it. Project to exactly {query, hits, precision}.
            let _ = (store, root);
            Ok(json!({
                "query": query,
                "hits": value["hits"].clone(),
                "precision": graph_precision(),
            }))
        }
        "kg_coverage" => {
            let workspace = workspace_arg(args)?;
            // Same default as kg_status: the two surfaces must not disagree
            // about whether the same graph is fresh.
            let max_checks = arg_usize(args, "max_checks", 0);
            let root = std::path::Path::new(&workspace);
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                return Ok(graph.coverage_with_checks(max_checks));
            }
            let store = legacy_store(root)?;
            let ledger_rows = memnoth_codegraph::ledger(&store)?;
            let freshness = freshness_of(&store, root, max_checks).ok_or_else(|| {
                anyhow::anyhow!(
                    "no code graph at {} — run kg_index for this workspace first",
                    root.join(".memnoth/kg.db").display()
                )
            })?;
            let mut value = serde_json::to_value(json!({
                "ledger": ledger_rows,
                "generation": store.generation()?,
                "stale_files": freshness.report.stale_files,
            }))?;
            // The ledger view and the `kg_*` notices now speak with one voice:
            // the previous here-only sentence ("pending re-index; run kg_index")
            // was a third wording for the same fact.
            if let Some(notice) = freshness.notice() {
                value["staleness_notice"] = json!(notice);
            }
            Ok(value)
        }
        "kg_communities" => {
            let workspace = workspace_arg(args)?;
            let limit = arg_usize(args, "limit", memnoth_codegraph::DEFAULT_MAX_COMMUNITIES);
            let root = std::path::Path::new(&workspace);
            // Communities are components of live CALLS edges. The CLI graph has
            // no edges — it records where a name appears, not who calls whom —
            // so a partition of it would be a partition of something else
            // wearing this report's name. `kg_index` builds the CLI graph
            // whenever it can, which makes this the common path, so the refusal
            // has to be useful rather than an error a caller has to decode.
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                if graph.has_calls() {
                    return graph.communities(limit);
                }
                return Ok(unsupported(
                    "kg_communities",
                    "communities are clusters of call edges; this graph records name mentions, so any partition it produced would be a different metric under this report's name",
                    Some(
                        "kg_hotspots ranks files by churn and declaration count, and kg_coverage reports what the graph actually holds",
                    ),
                ));
            }
            let store = legacy_store(root)?;
            let report = load_communities(&store, limit)?;
            stamped(report, &store, root)
        }
        "kg_dead" => {
            let workspace = workspace_arg(args)?;
            let min_depth = arg_usize(args, "min_loop_depth", 0) as i64;
            let root = std::path::Path::new(&workspace);
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                return graph.dead(arg_usize(args, "limit", 200));
            }
            let store = legacy_store(root)?;
            // Public API excluded, as the CLI's default is: a `pub` function may
            // be called from a crate this graph never read.
            let dead = memnoth_codegraph::dead_symbols(&store, min_depth as usize, true)?;
            stamped(json!({ "dead_symbols": dead }), &store, root)
        }
        "kg_unresolved" => {
            let workspace = workspace_arg(args)?;
            let status = args.get("status").and_then(|v| v.as_str());
            let root = std::path::Path::new(&workspace);
            if crate::cli_graph::CliGraph::open(root).is_some() {
                return Ok(unsupported(
                    "kg_unresolved",
                    "the graph records where a name appears, not what it binds to, so a name it never resolved is indistinguishable from one it never saw",
                    Some(
                        "kg_impact lists every mention with its source line, which is what a resolution answer was standing in for",
                    ),
                ));
            }
            let store = legacy_store(root)?;
            let refs = memnoth_codegraph::unresolved_refs(&store, status.unwrap_or("missed"))?;
            // `refs` is a bounded listing; the count is a separate query. An
            // agent that reads `count: 300` as the size of the problem will
            // draw the wrong conclusion about the index.
            let by_status = memnoth_codegraph::unresolved_counts(&store)?;
            let total: u64 = by_status.iter().map(|(_, n)| *n as u64).sum();
            Ok(serde_json::to_value(json!({
                "unresolved": refs,
                "listed": refs.len(),
                "count": total,
                "by_status": by_status,
                "guidance": "`missed` is the only status that means the index is incomplete; external, macro and method sites were never resolvable. Re-run kg_index after fixing imports.",
            }))?)
        }
        "kg_complexity" => {
            let workspace = workspace_arg(args)?;
            let limit = arg_usize(args, "limit", 50);
            let root = std::path::Path::new(&workspace);
            // The CLI answers this question as `kg hotspots`: churn times size.
            // Ranking the same checkout differently here would make the tool
            // and the command disagree about which file is riskiest.
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                return graph.hotspots(limit);
            }
            let store = legacy_store(root)?;
            let rows = memnoth_codegraph::complexity_report(&store, limit)?;
            stamped(json!({ "complexity": rows }), &store, root)
        }
        "kg_changes" => {
            let workspace = workspace_arg(args)?;
            let base = args.get("base").and_then(|v| v.as_str()).unwrap_or("HEAD");
            let depth = arg_usize(args, "depth", 1) as u32;
            let root = std::path::Path::new(&workspace);

            // changed files and the exact lines the diff touched
            let out = std::process::Command::new("git")
                .args([
                    "-c",
                    "core.quotepath=false",
                    "diff",
                    "--unified=0",
                    "--no-color",
                    "--no-ext-diff",
                    base,
                ])
                .current_dir(root)
                .output()
                .map_err(|e| anyhow::anyhow!("git diff failed: {e}"))?;
            if !out.status.success() {
                anyhow::bail!("git diff failed: {}", String::from_utf8_lossy(&out.stderr));
            }
            let (hunks, deleted) = parse_kg_diff(&String::from_utf8_lossy(&out.stdout));
            let mut files: Vec<String> = hunks
                .keys()
                .cloned()
                .chain(deleted.iter().cloned())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            files.sort();

            let paths: Vec<String> = files.clone();
            // One graph: the declarations in the files git just named come from
            // the same rows `memnoth kg diff-impact` reads.
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                let all_symbols = graph.symbols_in(&paths)?;
                let symbols: Vec<Value> = all_symbols
                    .into_iter()
                    .filter(|symbol| {
                        let path = symbol["path"].as_str().unwrap_or_default();
                        if deleted.contains(path) {
                            return true;
                        }
                        let Some(file_hunks) = hunks.get(path) else {
                            return false;
                        };
                        let start = symbol["line"].as_u64().unwrap_or(0) as usize;
                        let end = symbol["end_line"].as_u64().unwrap_or(start as u64) as usize;
                        kg_span_overlaps(&file_hunks.added, start, end)
                            || kg_span_overlaps(&file_hunks.removed, start, end)
                    })
                    .collect();
                let mut impacts = Vec::new();
                for symbol in symbols.iter().take(30) {
                    let name = symbol["name"].as_str().unwrap_or_default();
                    if let Ok(impact) = graph.impact(name, depth) {
                        impacts.push(json!({
                            "symbol": name,
                            "file": symbol["path"],
                            "direct_callers": impact["references_direct"],
                            "references": impact["references"].as_array().map_or(0, Vec::len),
                            "files_touched": impact["files"],
                        }));
                    }
                }
                return Ok(json!({
                    "graph": "memnoth kg",
                    "changed_files": files.len(),
                    "affected_symbols": symbols.len(),
                    "impact": impacts,
                    "guidance": "each impact row is how many files mention that declaration — the reachable surface of your uncommitted work",
                    "indexed": graph.status()["indexed"],
                }));
            }

            let store = legacy_store(root)?;
            let symbols = memnoth_codegraph::symbols_in_files(&store, &paths)?;
            let mut impacts = Vec::new();
            for s in symbols.iter().take(30) {
                if let Ok(imp) =
                    blast_radius(&store, &s.qname, depth as usize, DEFAULT_BUDGET, false)
                {
                    impacts.push(json!({
                        "symbol": s.qname,
                        "file": s.rel_path,
                        "direct_callers": imp.direct.len(),
                        "transitive_symbols": imp.transitive_symbols,
                        "files_touched": imp.files_touched,
                        "hubs": imp.hubs,
                    }));
                }
            }
            Ok(serde_json::to_value(json!({
                "changed_files": files.len(),
                "affected_symbols": symbols.len(),
                "impact": impacts,
                "guidance": "each impact row lists how many callers/files the changed symbol would touch — the risk surface of your uncommitted work.",
            }))?)
        }
        "kg_services" => {
            let workspace = workspace_arg(args)?;
            Ok(service_map_report(std::path::Path::new(&workspace)))
        }
        "kg_risk" => {
            let workspace = workspace_arg(args)?;
            let depth = arg_usize(args, "depth", 6) as u32;
            let root = std::path::Path::new(&workspace);
            if let Some(graph) = crate::cli_graph::CliGraph::open(root)
                && graph.has_calls()
            {
                return graph.risk(depth);
            }
            Ok(unsupported(
                "kg_risk",
                "taint reach needs resolved call edges; this index holds textual mentions, which would over-count every same-named symbol",
                Some("kg_impact with depth=2 follows mentions two hops out"),
            ))
        }
        "kg_semdiff" => {
            let workspace = workspace_arg(args)?;
            let base = arg_str(args, "base")?;
            let head = arg_str(args, "head")?;
            let root = std::path::Path::new(&workspace);
            if let Some(receipt) = semdiff_via_cli(root, &base, &head) {
                return Ok(receipt);
            }
            Ok(unsupported(
                "kg_semdiff",
                "structural diff needs the memnoth CLI beside this server; set MEMNOTH_CLI_BIN or run `memnoth kg semdiff <base> <head>`",
                Some("memnoth kg semdiff <base> <head>"),
            ))
        }
        "kg_why" => {
            let workspace = workspace_arg(args)?;
            let from = arg_str(args, "from")?;
            let to = arg_str(args, "to")?;
            let root = std::path::Path::new(&workspace);
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                return graph.callpath(&from, &to);
            }
            let direction_arg = args
                .get("direction")
                .and_then(|v| v.as_str())
                .unwrap_or("down");
            let direction =
                memnoth_codegraph::Direction::parse(direction_arg).ok_or_else(|| {
                    anyhow::anyhow!("unknown direction {direction_arg:?} — use down, up or both")
                })?;
            let depth = arg_usize(args, "depth", memnoth_codegraph::DEFAULT_PATH_DEPTH) as u32;
            let store = legacy_store(root)?;
            let result = memnoth_codegraph::path_between(
                &store,
                &from,
                &to,
                direction,
                depth,
                memnoth_codegraph::DEFAULT_PATH_BUDGET,
            )?;
            stamped(result, &store, root)
        }
        "kg_doctor" => {
            let workspace = workspace_arg(args)?;
            let root = std::path::Path::new(&workspace);
            // The health check follows the graph the other tools answer from.
            // Reporting on `.memnoth/kg.db` while `kg_search` reads
            // `.memnoth/graph.db` would diagnose a file the caller never
            // touched.
            if let Some(graph) = crate::cli_graph::CliGraph::open(root) {
                return Ok(graph.doctor());
            }
            let store = legacy_store(root)?;
            let ledger_rows = memnoth_codegraph::ledger(&store)?;
            // `0` = sweep every indexed file. A health check that samples is not
            // a health check, so this is deliberately the one place that pays
            // for a full staleness pass.
            let staleness = memnoth_codegraph::staleness_report(&store, root, 0)?;
            let resolution = memnoth_codegraph::resolution_health(&store)?;
            let symbols = store.symbol_count()?;
            let usable = memnoth_codegraph::vec_count(&store)?;
            let foreign = memnoth_codegraph::foreign_vec_models(&store)?;
            let foreign_total: i64 = foreign.iter().map(|(_, n)| n).sum();
            let rate = if symbols > 0 {
                resolution.missed as f64 * 100.0 / symbols as f64
            } else {
                0.0
            };
            let mut findings: Vec<String> = Vec::new();
            if staleness.stale_files > 0 {
                findings.push(format!(
                    "{} file(s) changed since the last index — run kg_index with incremental semantics (a full kg_index call heals them)",
                    staleness.stale_files
                ));
            }
            if staleness.parse_failures > 0 {
                findings.push(format!(
                    "{} file(s) failed to parse — their symbols are missing from the graph",
                    staleness.parse_failures
                ));
            }
            if resolution.missed > 0 {
                findings.push(format!(
                    "{} genuinely unresolved call site(s) ({rate:.1} per 100 symbols) — use kg_unresolved with status=missed",
                    resolution.missed
                ));
            }
            if resolution.ambiguous > 0 {
                findings.push(format!(
                    "{} call site(s) have multiple candidates — usually a missing or wrong import",
                    resolution.ambiguous
                ));
            }
            if foreign_total > 0 {
                findings.push(format!(
                    "{foreign_total} vector(s) were written by another model and cannot be scored by this build"
                ));
            }
            if !memnoth_codegraph::SEMANTIC_COMPILED {
                findings.push(
                    "this build has no embedding runtime, so semantic search is unavailable (lexical only)"
                        .to_string(),
                );
            } else if usable == 0 && symbols > 0 {
                findings.push(
                    "no vectors are stored — semantic search is off until kg_index runs"
                        .to_string(),
                );
            }
            if staleness.oversized_files > 0 {
                findings.push(format!(
                    "{} file(s) are over the size cap and were never read",
                    staleness.oversized_files
                ));
            }
            if findings.is_empty() {
                findings.push("no problems found — the graph is complete and current".to_string());
            }
            let payload = json!({
                "generation": store.generation()?,
                "symbols": symbols,
                "live_edges": store.live_edge_count()?,
                "ledger": ledger_rows,
                "staleness": staleness,
                "resolution": resolution,
                "unresolved_count": resolution.unresolved_total,
                "missed_count": resolution.missed,
                "unresolved_per_100_symbols": rate,
                "semantic": {
                    "compiled": memnoth_codegraph::SEMANTIC_COMPILED,
                    "model": memnoth_codegraph::LOCAL_MODEL_ID,
                    "usable_vectors": usable,
                    "foreign_vectors": foreign_total,
                },
                "findings": findings,
            });
            stamped(payload, &store, root)
        }
        other => anyhow::bail!("unknown tool: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn an_explicit_workspace_wins() {
        let args = json!({"workspace": " /repo "});
        assert_eq!(
            workspace_arg(&args).unwrap(),
            Path::new("/repo").display().to_string()
        );
    }

    #[test]
    fn the_vaults_own_location_fills_in_a_missing_workspace() {
        let filled = with_default_workspace(
            "kg_impact",
            &json!({"symbol": "parse"}),
            Some(Path::new("/repo/.memnoth/vault.db")),
        );
        assert_eq!(
            filled["workspace"],
            Path::new("/repo").display().to_string(),
            "the vault names the checkout it belongs to"
        );
        assert_eq!(filled["symbol"], "parse", "other arguments are untouched");
    }

    #[test]
    fn a_caller_that_named_a_workspace_is_left_alone() {
        let filled = with_default_workspace(
            "kg_status",
            &json!({"workspace": "/other"}),
            Some(Path::new("/repo/.memnoth/vault.db")),
        );
        assert_eq!(filled["workspace"], "/other");
    }

    #[test]
    fn workspace_paths_cannot_escape_the_trusted_root() {
        let temp = std::env::temp_dir().join(format!(
            "memnoth-mcp-path-bound-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root = temp.join("workspace");
        let outside = temp.join("outside");
        let sibling = temp.join("workspace-sibling");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub fn inside() {}\n").unwrap();
        std::fs::write(outside.join("secret.txt"), "outside\n").unwrap();

        let inside = resolve_workspace_path(&root, "src/lib.rs").unwrap();
        assert!(inside.starts_with(root.canonicalize().unwrap()));
        assert_eq!(
            resolve_workspace_path(&root, &inside.display().to_string()).unwrap(),
            inside,
            "an absolute path inside the root is accepted"
        );
        assert!(
            resolve_workspace_path(&root, "../outside/secret.txt").is_err(),
            "a relative traversal must be refused"
        );
        assert!(
            resolve_workspace_path(&root, &outside.join("secret.txt").display().to_string())
                .is_err(),
            "an absolute path outside the root must be refused"
        );
        assert!(
            resolve_workspace_path(&root, &sibling.display().to_string()).is_err(),
            "a sibling prefix collision must not pass the boundary check"
        );
        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn graph_calls_are_bound_to_the_vaults_workspace_and_reject_siblings() {
        let temp = std::env::temp_dir().join(format!(
            "memnoth-mcp-workspace-bound-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root = temp.join("repo");
        std::fs::create_dir_all(root.join("src")).unwrap();
        let vault_dir = root.join(".memnoth");
        std::fs::create_dir_all(&vault_dir).unwrap();
        let vault = vault_dir.join("vault.db");
        let args = bind_trusted_workspace(&json!({}), Some(&vault)).unwrap();
        assert_eq!(
            args["workspace"],
            display_path(&root.canonicalize().unwrap())
        );

        let inside = bind_trusted_workspace(
            &json!({"workspace": root.join("src").display().to_string()}),
            Some(&vault),
        )
        .unwrap();
        assert_eq!(
            inside["workspace"],
            display_path(&root.join("src").canonicalize().unwrap())
        );

        let sibling = temp.join("other");
        std::fs::create_dir(&sibling).unwrap();
        assert!(
            bind_trusted_workspace(
                &json!({"workspace": sibling.display().to_string()}),
                Some(&vault),
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn bind_refuses_when_no_trusted_root_resolves() {
        // No configured root (nextest runs this test in its own process) and
        // no workspace-local vault: a caller-supplied workspace must not be
        // honoured, and even an empty call fails closed.
        assert!(
            bind_trusted_workspace(&json!({"workspace": "/tmp"}), None).is_err(),
            "caller-supplied workspace with no trusted root must refuse"
        );
        assert!(
            bind_trusted_workspace(&json!({}), Some(Path::new("/tmp/vault.db"))).is_err(),
            "a vault outside a .memnoth directory derives no root"
        );
        assert!(
            display_path(Path::new(r"\\?\C:\repo")) == r"C:\repo",
            "verbatim prefix must be stripped from displayed paths"
        );
    }

    #[test]
    fn a_tool_with_no_data_behind_it_says_so_instead_of_returning_empties() {
        // "no services found" and "this build never looks for services" are
        // different answers, and only one of them is true.
        let tool = "kg_risk";
        let answer = call(tool, &json!({})).expect("an unsupported tool still answers");
        assert_eq!(answer["supported"], false, "{tool}: {answer}");
        assert_eq!(answer["tool"], tool);
        assert!(
            answer["reason"].as_str().is_some_and(|r| !r.is_empty()),
            "{tool} must say why: {answer}"
        );
        assert!(
            answer["instead"].as_str().is_some(),
            "{tool} must name what does work instead: {answer}"
        );
    }

    #[test]
    fn a_workspace_that_was_never_indexed_is_an_error_not_an_empty_graph() {
        let root =
            std::env::temp_dir().join(format!("memnoth-mcp-no-graph-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let error = call(
            "kg_communities",
            &json!({"workspace": root.display().to_string()}),
        )
        .expect_err("an unindexed workspace must not answer with an empty graph");
        assert!(
            error.to_string().contains("no code graph"),
            "the error says what is missing and what to run: {error}"
        );
    }

    /// A scratch workspace with a graph the CLI wrote and nothing else in it.
    fn workspace_with_a_cli_graph(name: &str) -> std::path::PathBuf {
        let root =
            std::env::temp_dir().join(format!("memnoth-mcp-kg-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        crate::cli_graph::write_test_graph(&root);
        root
    }

    #[test]
    fn a_cli_graph_changes_which_questions_can_be_answered_not_just_where_from() {
        let root = workspace_with_a_cli_graph("communities");
        let args = json!({"workspace": root.display().to_string()});

        // There is a graph here. Saying "no code graph" would be false, and
        // computing a partition of mentions and calling it communities would be
        // an answer to a different question.
        let answer = call("kg_communities", &args).expect("a graph exists, so this must answer");
        assert_eq!(answer["supported"], false, "{answer}");
        assert_eq!(answer["tool"], "kg_communities");
        assert!(
            answer["reason"].as_str().unwrap().contains("call edges"),
            "the refusal names what the report would have needed: {answer}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_doctor_checks_the_graph_the_other_tools_read() {
        let root = workspace_with_a_cli_graph("doctor");
        let answer = call(
            "kg_doctor",
            &json!({"workspace": root.display().to_string()}),
        )
        .expect("a graph exists, so the health check must run");

        assert_eq!(answer["graph"], "memnoth kg", "{answer}");
        assert!(
            answer["findings"].as_array().is_some_and(|f| !f.is_empty()),
            "a health check always says something: {answer}"
        );
        assert!(
            answer["not_checked"]
                .as_array()
                .is_some_and(|f| !f.is_empty()),
            "the verdict states what it could not check: {answer}"
        );
        assert_eq!(
            answer["path"],
            root.join(".memnoth").join("graph.db").display().to_string(),
            "it reports on the file the kg_* tools answer from"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tools_that_do_not_read_the_graph_get_no_workspace() {
        let filled = with_default_workspace(
            "mem_search",
            &json!({"query": "x"}),
            Some(Path::new("/repo/.memnoth/vault.db")),
        );
        assert!(filled.get("workspace").is_none(), "{filled}");
    }

    /// Every graph answer on this surface is scanner-produced.
    #[test]
    fn cli_graph_answers_are_stamped_lexical_not_the_builds_best_tier() {
        let root = workspace_with_a_cli_graph("precision");
        let workspace = root.display().to_string();
        assert_ne!(
            memnoth_codegraph::best_available(),
            memnoth_codegraph::Precision::Lexical,
            "the fixture is only meaningful when a stronger tier is compiled in"
        );
        for (tool, args) in [
            ("kg_impact", json!({"symbol": "probe"})),
            ("kg_def", json!({"symbol": "probe"})),
            ("kg_refs", json!({"symbol": "probe"})),
            ("kg_status", json!({})),
            ("kg_search", json!({"query": "probe"})),
        ] {
            let mut request = args;
            request["workspace"] = json!(workspace.clone());
            let answer = call(tool, &request).unwrap_or_else(|e| panic!("{tool}: {e}"));
            assert_eq!(
                answer["precision"], "lexical",
                "{tool} overstated its edges: {answer}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The stale report has subcounts, not an array of rows.
    #[test]
    fn kg_status_sums_stale_subcounts_and_honours_max_checks() {
        use rusqlite::{Connection, params};

        let root =
            std::env::temp_dir().join(format!("memnoth-mcp-kg-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        crate::cli_graph::write_test_graph(&root);
        std::fs::write(root.join("src/a.rs"), "fn alpha() {}\n").unwrap();
        std::fs::write(root.join("src/b.rs"), "fn beta() {}\n").unwrap();

        let meta = |path: &str| {
            let m = std::fs::metadata(root.join(path)).unwrap();
            (
                m.len() as i64,
                m.modified()
                    .unwrap()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as i64,
            )
        };
        let (a_bytes, a_ms) = meta("src/a.rs");
        let (b_bytes, b_ms) = meta("src/b.rs");
        let conn = Connection::open(root.join(".memnoth/graph.db")).unwrap();
        conn.execute(
            "INSERT INTO files (path, language, bytes, mtime_ms, symbols) VALUES (?1, 'rust', ?2, ?3, 1)",
            params!["src/a.rs", a_bytes, a_ms],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO files (path, language, bytes, mtime_ms, symbols) VALUES (?1, 'rust', ?2, ?3, 1)",
            params!["src/b.rs", b_bytes, b_ms],
        )
        .unwrap();
        drop(conn);
        std::fs::remove_file(root.join("src/b.rs")).unwrap();
        std::fs::write(root.join("src/c.rs"), "fn gamma() {}\n").unwrap();

        let workspace = root.display().to_string();
        let full = call("kg_status", &json!({"workspace": workspace.clone()})).unwrap();
        // one deleted indexed file + one new source file
        assert_eq!(full["stale_files"], 2, "{full}");
        assert_eq!(full["truncated"], false, "{full}");

        let capped = call(
            "kg_status",
            &json!({"workspace": workspace, "max_checks": 1}),
        )
        .unwrap();
        assert_eq!(
            capped["truncated"], true,
            "max_checks was ignored: {capped}"
        );
        assert_eq!(
            capped["stale_files"], 1,
            "only the added file was seen: {capped}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The default status sweep must inspect the whole workspace, not only the
    /// first alphabetical slice: otherwise a repo with more than 64 files reports
    /// `stale_files: 0` while its edited source files sit past the cap.
    #[test]
    fn kg_status_default_checks_every_indexed_file_not_just_first_cap() {
        use rusqlite::{Connection, params};

        let root =
            std::env::temp_dir().join(format!("memnoth-mcp-kg-status-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        crate::cli_graph::write_test_graph(&root);
        let conn = Connection::open(root.join(".memnoth/graph.db")).unwrap();
        for index in 0..80 {
            let relative = format!("src/f{index:03}.rs");
            let full = root.join(&relative);
            std::fs::write(&full, format!("fn f{index}() {{}}\n")).unwrap();
            let meta = std::fs::metadata(&full).unwrap();
            let mtime = meta
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64;
            conn.execute(
                "INSERT INTO files (path, language, bytes, mtime_ms, symbols) VALUES (?1, 'rust', ?2, ?3, 1)",
                params![relative, meta.len() as i64, mtime],
            )
            .unwrap();
        }
        drop(conn);
        // Edit the last-sorted file after the index snapshot was taken.
        std::fs::write(root.join("src/f079.rs"), "fn f79() { /* edited */ }\n").unwrap();

        let workspace = root.display().to_string();
        let status = call("kg_status", &json!({"workspace": workspace})).unwrap();
        assert_eq!(
            status["stale_files"], 1,
            "the default sweep missed a change past the first 64 rows: {status}"
        );
        assert_eq!(status["truncated"], false, "{status}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Seed a CLI graph at `root` holding exactly the given row counts.
    fn seed_cli_graph_counts(root: &Path, files: usize, symbols: usize, references: usize) {
        use rusqlite::{Connection, params};

        crate::cli_graph::write_test_graph(root);
        let conn = Connection::open(root.join(".memnoth/graph.db")).unwrap();
        for i in 0..files {
            conn.execute(
                "INSERT INTO files (path, language, bytes, mtime_ms, symbols)
                 VALUES (?1, 'rust', 1, 0, 0)",
                params![format!("src/f{i}.rs")],
            )
            .unwrap();
        }
        for i in 0..symbols {
            conn.execute(
                "INSERT INTO symbols (path, name, kind, line, end_line)
                 VALUES ('src/f0.rs', ?1, 'fn', 1, 1)",
                params![format!("sym{i}")],
            )
            .unwrap();
        }
        for i in 0..references {
            conn.execute(
                "INSERT INTO refs (name, path, line) VALUES (?1, 'src/f0.rs', 1)",
                params![format!("sym{i}")],
            )
            .unwrap();
        }
    }

    /// A multi-repo root has no graph of its own, but its indexed children
    /// must be visible: summed top-level counts plus a per-repo section,
    /// with skipped trees (target, node_modules, sandbox, hidden) absent.
    #[test]
    fn kg_status_aggregates_indexed_child_repos_at_an_unindexed_root() {
        let root =
            std::env::temp_dir().join(format!("memnoth-mcp-kg-multi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        seed_cli_graph_counts(&root.join("alpha-repo"), 2, 3, 4);
        seed_cli_graph_counts(&root.join("beta-repo"), 1, 5, 6);
        for skipped in ["target", "node_modules", "sandbox", ".hidden"] {
            seed_cli_graph_counts(&root.join(skipped), 9, 9, 9);
        }

        let answer = call(
            "kg_status",
            &json!({"workspace": root.display().to_string()}),
        )
        .unwrap();
        assert_eq!(answer["files_indexed"], 3, "{answer}");
        assert_eq!(answer["symbols"], 8, "{answer}");
        assert_eq!(answer["references"], 10, "{answer}");
        assert_eq!(answer["repo_count"], 2, "{answer}");
        let repos = answer["repos"].as_array().expect("a per-repo section");
        let names: Vec<&str> = repos
            .iter()
            .map(|repo| repo["name"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(names, ["alpha-repo", "beta-repo"], "{answer}");
        assert_eq!(repos[0]["symbols"], 3, "{answer}");
        assert_eq!(repos[1]["files_indexed"], 1, "{answer}");
        assert!(
            answer["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("child repo")),
            "{answer}"
        );
        let text = answer.to_string();
        assert!(
            text.contains("alpha-repo") && text.contains("beta-repo"),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The aggregation is a fallback only: a root with its own graph, and a
    /// root with no indexed children at all, keep today's exact shape.
    #[test]
    fn kg_status_root_only_answers_carry_no_repos_section() {
        let indexed = workspace_with_a_cli_graph("rootonly");
        let answer = call(
            "kg_status",
            &json!({"workspace": indexed.display().to_string()}),
        )
        .unwrap();
        assert!(answer.get("repos").is_none(), "single-repo shape: {answer}");
        assert!(answer.get("repo_count").is_none(), "{answer}");
        let _ = std::fs::remove_dir_all(&indexed);

        let bare = std::env::temp_dir().join(format!("memnoth-mcp-kg-bare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&bare);
        std::fs::create_dir_all(&bare).unwrap();
        let answer = call(
            "kg_status",
            &json!({"workspace": bare.display().to_string()}),
        )
        .unwrap();
        assert_eq!(answer["supported"], false, "{answer}");
        assert_eq!(answer["files_indexed"], 0, "{answer}");
        assert!(
            answer.get("repos").is_none(),
            "no children, no section: {answer}"
        );
        let _ = std::fs::remove_dir_all(&bare);
    }

    #[test]
    fn an_unindexed_workspace_says_to_call_kg_instead_of_claiming_no_matches() {
        let root =
            std::env::temp_dir().join(format!("memnoth-mcp-kg-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let workspace = root.display().to_string();
        for (tool, args) in [
            ("kg_impact", json!({"symbol": "x"})),
            ("kg_def", json!({"symbol": "x"})),
            ("kg_refs", json!({"symbol": "x"})),
            ("kg_search", json!({"query": "x"})),
            ("kg_status", json!({})),
        ] {
            let mut request = args;
            request["workspace"] = json!(workspace.clone());
            let answer = call(tool, &request).unwrap_or_else(|e| panic!("{tool}: {e}"));
            assert_eq!(
                answer["supported"], false,
                "{tool} looked authoritative: {answer}"
            );
            assert_eq!(answer["instead"], "kg_index", "{tool}: {answer}");
            assert!(
                answer["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("kg_index")),
                "{tool}: {answer}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_hybrid_request_on_a_lexical_graph_says_so() {
        let root = workspace_with_a_cli_graph("hybrid");
        let answer = call(
            "kg_search",
            &json!({"workspace": root.display().to_string(), "query": "probe", "hybrid": true}),
        )
        .unwrap();
        assert_eq!(answer["hybrid_available"], false, "{answer}");
        assert_eq!(answer["ranking"], "lexical (this graph has no vectors)");
        assert!(answer["note"].as_str().is_some(), "{answer}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// One-line, deterministic summary of a set of tool definitions.
    ///
    /// Built only from each definition's `name` and its `readOnlyHint` /
    /// `destructiveHint` annotations — pure: no I/O, no clock, no global state.
    /// Names are sorted, so the same set in any order renders the same line; a
    /// definition with no name is skipped, and a hint that is omitted (or not a
    /// boolean) contributes to neither count, which is the protocol default.
    /// Kept test-only so a helper no production path calls is never dead code.
    fn summarize_tool_set(definitions: &[Value]) -> String {
        let mut names: Vec<&str> = Vec::with_capacity(definitions.len());
        let mut read_only = 0usize;
        let mut destructive = 0usize;
        for definition in definitions {
            let Some(name) = definition.get("name").and_then(Value::as_str) else {
                continue;
            };
            names.push(name);
            let hints = definition.get("annotations");
            if hints
                .and_then(|h| h.get("readOnlyHint"))
                .and_then(Value::as_bool)
                == Some(true)
            {
                read_only += 1;
            }
            if hints
                .and_then(|h| h.get("destructiveHint"))
                .and_then(Value::as_bool)
                == Some(true)
            {
                destructive += 1;
            }
        }
        names.sort_unstable();
        format!(
            "{} tools [{}]: {read_only} read-only, {destructive} destructive",
            names.len(),
            names.join(",")
        )
    }

    /// Exact lines for the full catalogue, an empty set, a filtered set, and
    /// single read-only/destructive tools. Every name is sourced from the real
    /// catalogue — none is invented — so the expected lines also catch any
    /// change to the tool set or its annotation vocabulary.
    #[test]
    fn tool_set_summary_is_exact_for_full_empty_and_filtered_sets() {
        let all = crate::catalog::tool_definitions();
        let named = |name: &str| -> Vec<Value> {
            all.iter()
                .filter(|def| def["name"].as_str() == Some(name))
                .cloned()
                .collect()
        };
        let kg: Vec<Value> = all
            .iter()
            .filter(|def| {
                def["name"]
                    .as_str()
                    .is_some_and(|name| name.starts_with("kg_"))
            })
            .cloned()
            .collect();
        let kg_expected = "20 tools [kg_callees,kg_changes,kg_communities,kg_complexity,kg_coverage,kg_dead,kg_def,kg_doctor,kg_explore,kg_impact,kg_index,kg_refs,kg_risk,kg_search,kg_semdiff,kg_services,kg_status,kg_trace,kg_unresolved,kg_why]: 19 read-only, 0 destructive";

        let cases = [
            (
                "empty set",
                Vec::<Value>::new(),
                "0 tools []: 0 read-only, 0 destructive".to_string(),
            ),
            (
                "one read-only tool",
                named("kg_impact"),
                "1 tools [kg_impact]: 1 read-only, 0 destructive".to_string(),
            ),
            (
                "one destructive tool",
                named("mem_forget"),
                "1 tools [mem_forget]: 0 read-only, 1 destructive".to_string(),
            ),
            (
                "kg tools only",
                kg.clone(),
                kg_expected.to_string(),
            ),
            (
                "full catalogue",
                all.clone(),
                "56 tools [context_correct,context_explain,context_forget,context_handoff,context_pack,context_remember,context_search,context_stale,context_supersede,coord_claim,coord_heartbeat,coord_inbox,coord_join,coord_leave,coord_release,coord_send,coord_status,coord_task_claim,coord_task_complete,coord_task_create,coord_task_list,coord_task_release,kg_callees,kg_changes,kg_communities,kg_complexity,kg_coverage,kg_dead,kg_def,kg_doctor,kg_explore,kg_impact,kg_index,kg_refs,kg_risk,kg_search,kg_semdiff,kg_services,kg_status,kg_trace,kg_unresolved,kg_why,mem_add_fact,mem_duplicates,mem_find_facts,mem_forget,mem_ingest,mem_merge,mem_related,mem_search,mem_stats,mem_supersede,memnoth_status,search_all,web_fetch,web_search]: 34 read-only, 9 destructive".to_string(),
            ),
        ];
        for (label, definitions, expected) in cases {
            assert_eq!(summarize_tool_set(&definitions), expected, "{label}");
        }

        // Determinism: arrival order cannot change the sorted line.
        let mut reversed = kg;
        reversed.reverse();
        assert_eq!(
            summarize_tool_set(&reversed),
            kg_expected,
            "sorted output must be order-independent"
        );
    }

    /// Omitted or non-boolean hints count as neither, and unnamed definitions
    /// are skipped — so a malformed definition cannot inflate the tool count.
    #[test]
    fn tool_set_summary_counts_only_explicit_true_hints() {
        let all = crate::catalog::tool_definitions();
        let mut hintless = all
            .into_iter()
            .find(|def| def["name"].as_str() == Some("kg_impact"))
            .expect("kg_impact is a real catalogue tool");
        let hints = hintless["annotations"].as_object_mut().unwrap();
        hints.remove("readOnlyHint");
        hints.insert("destructiveHint".to_string(), Value::Null);

        let defs = vec![json!({}), hintless];
        assert_eq!(
            summarize_tool_set(&defs),
            "1 tools [kg_impact]: 0 read-only, 0 destructive",
            "only an explicit boolean true is counted"
        );
    }
}
