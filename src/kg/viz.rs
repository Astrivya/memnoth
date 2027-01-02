//! Offline, local code-graph visualization.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Serialize;

use super::store::{Graph, RefRow, SymbolRow};
use crate::context::AppContext;

const MAX_REFERENCE_ROWS: usize = 60_000;

#[derive(Debug, Clone, Serialize)]
pub struct GraphVizReport {
    pub html: String,
    pub symbols: usize,
    pub edges: usize,
    pub omitted_symbols: usize,
    pub reference_rows_considered: usize,
    pub index_update: Option<IndexUpdate>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndexUpdate {
    /// Why `kg viz` refreshed the graph.
    pub reason: String,
    /// Whether refresh required a full rebuild.
    pub full_rebuild: bool,
    /// Updated graph totals.
    pub files: usize,
    pub symbols: usize,
    pub references: usize,
    /// Time spent indexing, in milliseconds.
    pub elapsed_ms: u64,
}

#[derive(Serialize)]
struct VizNode {
    name: String,
    kind: String,
    path: String,
    line: usize,
    exported: bool,
    degree: usize,
}

#[derive(Serialize)]
struct VizEdge {
    source: usize,
    target: usize,
    kind: &'static str,
}

#[derive(Serialize)]
struct VizData {
    workspace: String,
    built_at: String,
    total_symbols: usize,
    total_references: usize,
    nodes: Vec<VizNode>,
    edges: Vec<VizEdge>,
}

/// Refresh the graph when needed, generate the viewer, and open it in the browser.
pub fn viz(ctx: &AppContext, limit: usize) -> Result<GraphVizReport> {
    let status = super::status(ctx)?;
    let root_mismatch = status.indexed && status.root != super::root_label(&ctx.root);
    let refresh_reason = if !status.indexed {
        Some(if ctx.graph_path.is_file() {
            "the existing index is missing or incompatible".to_string()
        } else {
            "no index exists yet".to_string()
        })
    } else if root_mismatch {
        Some("the index belongs to a different workspace".to_string())
    } else if status.stale_files > 0 {
        Some(format!("{} workspace files changed", status.stale_files))
    } else {
        None
    };

    let index_update = if let Some(reason) = refresh_reason {
        // Through the host's channel, never straight to stderr: this runs inside
        // the session screen, where an `eprintln!` lands in the middle of a
        // frame and leaves the prompt carrying the tail of a progress line.
        ctx.progress(format!("kg viz: {reason}; indexing this workspace locally"));
        let mut progress = |line: &str| ctx.progress(format!("kg viz: {line}"));
        let report = super::index(ctx, false, true, &mut progress)?;
        Some(IndexUpdate {
            reason,
            full_rebuild: report.full,
            files: report.files,
            symbols: report.symbols,
            references: report.references,
            elapsed_ms: report.elapsed_ms,
        })
    } else {
        None
    };

    let graph = Graph::open_readonly(&ctx.graph_path)?;
    if !graph.schema_present() {
        bail!("The code graph index is still incompatible after automatic refresh.");
    }

    let all_symbols = graph.all_symbols()?;
    if all_symbols.is_empty() {
        bail!("The index found no declarations in this workspace.");
    }
    let all_refs = graph.visualization_refs(MAX_REFERENCE_ROWS)?;
    let all_calls = graph.all_call_edges(MAX_REFERENCE_ROWS)?;
    let data = make_data(ctx, &graph, all_symbols, all_refs, all_calls, limit)?;
    let symbols = data.nodes.len();
    let edges = data.edges.len();
    let omitted_symbols = data.total_symbols.saturating_sub(symbols);
    let reference_rows_considered = data.total_references;
    let html = render_html(&data)?;
    let output = ctx.root.join(".memnoth").join("graph.html");
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    std::fs::write(&output, html.as_bytes())
        .with_context(|| format!("cannot write {}", output.display()))?;

    if !ctx.json {
        let url = file_url(&output)?;
        crate::auth::open_browser(&url).context("could not open the graph in your browser")?;
    }

    Ok(GraphVizReport {
        html: output.display().to_string(),
        symbols,
        edges,
        omitted_symbols,
        reference_rows_considered,
        index_update,
    })
}

fn make_data(
    ctx: &AppContext,
    graph: &Graph,
    symbols: Vec<SymbolRow>,
    refs: Vec<RefRow>,
    calls: Vec<super::store::CallRow>,
    limit: usize,
) -> Result<VizData> {
    let requested_limit = limit.clamp(100, 6000);
    let total_symbols = symbols.len();
    let total_references = refs.len();

    let mut by_file_name: HashMap<(String, String), Vec<usize>> = HashMap::new();
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (id, symbol) in symbols.iter().enumerate() {
        by_file_name
            .entry((symbol.path.clone(), symbol.name.clone()))
            .or_default()
            .push(id);
        by_name.entry(symbol.name.clone()).or_default().push(id);
    }

    let mut mentions = HashSet::new();
    for reference in &refs {
        let Some(container) = reference.container.as_deref() else {
            continue;
        };
        let source_id = by_file_name
            .get(&(reference.path.clone(), container.to_string()))
            .and_then(|candidates| {
                candidates
                    .iter()
                    .copied()
                    .filter(|id| symbols[*id].line <= reference.line)
                    .max_by_key(|id| symbols[*id].line)
            });
        let Some(source_id) = source_id else { continue };
        let Some(targets) = by_name.get(&reference.name) else {
            continue;
        };
        // Prefer a declaration in the same file. Otherwise only draw a link
        // when the name resolves to one declaration; duplicate names stay
        // unconnected instead of implying a certainty the index does not have.
        let target_id = by_file_name
            .get(&(reference.path.clone(), reference.name.clone()))
            .and_then(|same_file| same_file.first().copied())
            .or_else(|| (targets.len() == 1).then_some(targets[0]));
        let Some(target_id) = target_id else { continue };
        if source_id != target_id {
            mentions.insert((source_id, target_id));
        }
    }
    let mut resolved = HashSet::new();
    for call in &calls {
        let source_id = by_file_name
            .get(&(call.caller_path.clone(), call.caller_name.clone()))
            .and_then(|candidates| {
                candidates
                    .iter()
                    .copied()
                    .filter(|id| symbols[*id].line <= call.caller_line.max(call.line))
                    .max_by_key(|id| symbols[*id].line)
            });
        let Some(source_id) = source_id else { continue };
        let target_id = by_file_name
            .get(&(call.callee_path.clone(), call.callee_name.clone()))
            .and_then(|candidates| {
                candidates
                    .iter()
                    .copied()
                    .find(|id| symbols[*id].line <= call.callee_line)
                    .or_else(|| candidates.first().copied())
            });
        let Some(target_id) = target_id else { continue };
        if source_id != target_id {
            resolved.insert((source_id, target_id));
        }
    }
    let mut edges_seen = mentions;
    edges_seen.extend(resolved.iter().copied());
    let mut degrees = vec![0usize; symbols.len()];
    for &(source, target) in &edges_seen {
        degrees[source] += 1;
        degrees[target] += 1;
    }

    let mut selected: Vec<usize> = (0..symbols.len()).collect();
    selected.sort_by(|a, b| {
        degrees[*b]
            .cmp(&degrees[*a])
            .then_with(|| symbols[*a].path.cmp(&symbols[*b].path))
            .then_with(|| symbols[*a].line.cmp(&symbols[*b].line))
    });
    selected.truncate(requested_limit);
    let selected_set: HashSet<usize> = selected.iter().copied().collect();
    selected.sort_unstable();

    let viz_nodes: Vec<VizNode> = selected
        .iter()
        .map(|id| {
            let symbol = &symbols[*id];
            VizNode {
                name: symbol.name.clone(),
                kind: symbol.kind.clone(),
                path: symbol.path.clone(),
                line: symbol.line,
                exported: symbol.exported,
                degree: degrees[*id],
            }
        })
        .collect();
    let position_by_id: HashMap<usize, usize> = selected
        .iter()
        .enumerate()
        .map(|(i, old)| (*old, i))
        .collect();

    let mut viz_edges = Vec::new();
    for (source, target) in edges_seen {
        if selected_set.contains(&source) && selected_set.contains(&target) {
            viz_edges.push(VizEdge {
                source: position_by_id[&source],
                target: position_by_id[&target],
                kind: if resolved.contains(&(source, target)) {
                    "call"
                } else {
                    "mention"
                },
            });
        }
    }
    viz_edges.sort_by_key(|edge| (edge.source, edge.target, edge.kind));

    let counts = graph.counts()?;
    let built_at = graph
        .get_meta("built_at_ms")?
        .and_then(|value| value.parse::<i64>().ok())
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|at| at.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "unknown time".to_string());
    Ok(VizData {
        workspace: ctx.root.display().to_string(),
        built_at,
        total_symbols: total_symbols.min(counts.symbols),
        total_references,
        nodes: viz_nodes,
        edges: viz_edges,
    })
}

fn render_html(data: &VizData) -> Result<String> {
    let mut json = serde_json::to_string(data)?;
    json = json
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    Ok(HTML.replace("{graph_data}", &json))
}

fn file_url(path: &Path) -> Result<String> {
    let absolute = std::fs::canonicalize(path)
        .with_context(|| format!("cannot resolve {}", path.display()))?;
    // Windows canonicalises to a verbatim path — `\\?\E:\…`, or
    // `\\?\UNC\server\share` for a network share. Encoding that `?` produced
    // `file:///%3F/E:/…`, which names a file called `%3F` in a directory `?`: the
    // browser was handed a URL that could not exist, and `cmd` printed "cannot
    // find the file" over the session screen.
    let resolved = absolute.to_string_lossy();
    let stripped = match resolved.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!("//{rest}"),
        None => resolved
            .strip_prefix(r"\\?\")
            .map(str::to_string)
            .unwrap_or_else(|| resolved.to_string()),
    };
    let path = stripped.replace('\\', "/");
    let mut encoded = String::with_capacity(path.len());
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    let prefix = if encoded.starts_with('/') {
        "file://"
    } else {
        "file:///"
    };
    Ok(format!("{prefix}{encoded}"))
}

const HTML: &str = include_str!("viz.html");

#[cfg(test)]
mod tests {
    use super::*;

    /// The URL has to name the file that was just written. Windows canonicalises
    /// to a verbatim path beginning `\\?\`, and encoding that `?` produced
    /// `file:///%3F/E:/…`, which the browser reported as a missing file — over
    /// the session screen, because `cmd` inherited the terminal.
    #[test]
    fn the_graph_url_has_no_encoded_verbatim_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("graph.html");
        std::fs::write(&file, b"<!doctype html>").unwrap();

        let url = file_url(&file).expect("a URL for a file that exists");

        assert!(url.starts_with("file:///"), "{url}");
        assert!(
            !url.contains("%3F"),
            "the verbatim prefix leaked into the URL: {url}"
        );
        assert!(!url.contains('\\'), "a backslash survived: {url}");
        assert!(url.ends_with("/graph.html"), "{url}");
    }
}
