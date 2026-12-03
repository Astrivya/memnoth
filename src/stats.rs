//! One snapshot behind `/stats`: what the vault knows, what the graph holds,
//! and what the local MCP server has actually been asked to do.
//!
//! Everything here is read from a file that already exists. A missing vault,
//! graph or activity log is an empty *section*, not a zero dressed as a
//! measurement, and the page says which one is missing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::context::AppContext;

/// One line in `$MEMNOTH_HOME/mcp-activity.jsonl`, written by `memnoth-mcp`.
#[derive(Debug, Clone, Deserialize)]
pub struct McpCall {
    pub at_ms: i64,
    pub tool: String,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub ms: u64,
}

/// The local MCP server's record, summarised. `calls == 0` is a measured zero
/// only when `present`; otherwise the log has never been written.
#[derive(Debug, Clone, Default)]
pub struct McpStats {
    pub present: bool,
    pub calls: u64,
    pub errors: u64,
    pub avg_ms: u64,
    pub last_ms: Option<i64>,
    pub top_tools: Vec<(String, u64)>,
    /// Calls in each of the last twelve hours, oldest first.
    pub hourly: [u64; 12],
}

/// The vault, as `/stats` names it.
#[derive(Debug, Clone, Default)]
pub struct VaultStats {
    pub present: bool,
    pub path: String,
    pub entities: i64,
    pub relations: i64,
    pub observations: i64,
    pub bytes: u64,
}

/// The code graph, as `/stats` names it.
#[derive(Debug, Clone, Default)]
pub struct GraphStats {
    pub present: bool,
    pub files: i64,
    pub symbols: i64,
    pub references: i64,
    pub stale_files: i64,
    pub built_at_ms: i64,
}

/// The whole page's data, collected once when `/stats` opens.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub vault: VaultStats,
    pub graph: GraphStats,
    pub mcp: McpStats,
    pub at_ms: i64,
}

/// Where the MCP server appends its call log. Kept in this file and in
/// `memnoth-mcp`'s `activity` module as the same literal; both resolve
/// `MEMNOTH_HOME` first so a test home and a person's home agree.
pub fn activity_path(home: &Path) -> PathBuf {
    home.join("mcp-activity.jsonl")
}

/// Read the MCP log. A malformed line is skipped, not fatal: a truncated append
/// must not hide the calls that were written completely.
pub fn read_mcp(home: &Path, now_ms: i64) -> McpStats {
    read_mcp_since(home, now_ms, None)
}

/// The same ledger, restricted to calls at or after `since_ms`. A session
/// report uses this so a long-lived machine's earlier work is not attributed to
/// the conversation that happens to be open now.
pub fn read_mcp_since(home: &Path, now_ms: i64, since_ms: Option<i64>) -> McpStats {
    let path = activity_path(home);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return McpStats::default();
    };
    let mut stats = McpStats {
        present: true,
        ..McpStats::default()
    };
    let mut tools: BTreeMap<String, u64> = BTreeMap::new();
    let mut total_ms = 0u64;
    let hour_ms = 60 * 60 * 1000;
    for line in text.lines() {
        let Ok(call) = serde_json::from_str::<McpCall>(line) else {
            continue;
        };
        if since_ms.is_some_and(|since| call.at_ms < since) {
            continue;
        }
        stats.calls += 1;
        total_ms = total_ms.saturating_add(call.ms);
        if !call.ok {
            stats.errors += 1;
        }
        if stats.last_ms.is_none_or(|last| call.at_ms > last) {
            stats.last_ms = Some(call.at_ms);
        }
        *tools.entry(call.tool).or_default() += 1;
        let age = now_ms.saturating_sub(call.at_ms);
        if (0..12 * hour_ms).contains(&age) {
            let bucket = 11 - (age / hour_ms) as usize;
            stats.hourly[bucket] += 1;
        }
    }
    stats.avg_ms = total_ms.checked_div(stats.calls).unwrap_or(0);
    let mut ranked: Vec<(String, u64)> = tools.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(6);
    stats.top_tools = ranked;
    stats
}

/// Collect the three sections. The vault is opened read-only-ish through the
/// existing engine path; a missing file is never created just to draw a page.
pub fn collect(ctx: &AppContext) -> Snapshot {
    let now_ms = memnoth_session::now_ms();
    let mut snapshot = Snapshot {
        at_ms: now_ms,
        mcp: read_mcp(&ctx.home, now_ms),
        ..Snapshot::default()
    };

    if ctx.vault_path.is_file() {
        snapshot.vault.present = true;
        snapshot.vault.path = ctx.vault_path.display().to_string();
        snapshot.vault.bytes = std::fs::metadata(&ctx.vault_path)
            .map(|m| m.len())
            .unwrap_or(0);
        if let Ok(engine) = crate::vault::open_existing(ctx)
            && let Ok(stats) = engine.stats()
        {
            snapshot.vault.entities = stats.entities_current;
            snapshot.vault.relations = stats.relations_current;
            snapshot.vault.observations = stats.observations_total;
        }
    }

    if let Ok(status) = crate::kg::status(ctx) {
        snapshot.graph.present = status.indexed;
        snapshot.graph.files = status.files as i64;
        snapshot.graph.symbols = status.symbols as i64;
        snapshot.graph.references = status.references as i64;
        snapshot.graph.stale_files = status.stale_files as i64;
        snapshot.graph.built_at_ms = status.built_at_ms;
    }

    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_log_is_absent_not_zero() {
        let dir = tempfile::tempdir().unwrap();
        let stats = read_mcp(dir.path(), 1_000);
        assert!(!stats.present);
        assert_eq!(stats.calls, 0);
    }

    #[test]
    fn calls_are_ranked_and_bucketed_by_age() {
        let dir = tempfile::tempdir().unwrap();
        let now = 12 * 60 * 60 * 1000i64;
        let lines = [
            format!(
                r#"{{"at_ms":{},"tool":"kg_search","ok":true,"ms":4}}"#,
                now - 1
            ),
            format!(
                r#"{{"at_ms":{},"tool":"kg_search","ok":true,"ms":6}}"#,
                now - 2
            ),
            format!(
                r#"{{"at_ms":{},"tool":"mem_search","ok":false,"ms":10}}"#,
                now
            ),
        ];
        std::fs::write(activity_path(dir.path()), lines.join("\n")).unwrap();
        let stats = read_mcp(dir.path(), now);
        assert!(stats.present);
        assert_eq!(stats.calls, 3);
        assert_eq!(stats.errors, 1);
        assert_eq!(stats.avg_ms, 6);
        assert_eq!(stats.top_tools[0], ("kg_search".to_string(), 2));
        assert_eq!(stats.hourly[11], 3);
    }
}
