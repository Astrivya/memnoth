//! A small append-only ledger of MCP tool calls, for `/stats`.
//!
//! The server is a separate process from the CLI, so an in-memory counter would
//! vanish before the person could see it. One JSON object per line under
//! `$MEMNOTH_HOME/mcp-activity.jsonl` is the smallest thing that survives the
//! process and can be read by both `mn stats` and a running TUI.
//!
//! What is recorded is deliberately thin: when, which tool, whether it failed,
//! and how long it took. No arguments, no results, no workspace path. A tool
//! name is already in `tools/list`; the rest is the caller's content.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// One completed call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Call {
    /// When the call finished, milliseconds since the Unix epoch.
    pub at_ms: i64,
    /// The MCP tool name, exactly as `tools/call` named it.
    pub tool: String,
    /// False when the result carried `isError`.
    pub ok: bool,
    /// Wall-clock duration of the dispatch.
    pub ms: u64,
}

/// `$MEMNOTH_HOME`, else `$HOME/.memnoth` (or `%USERPROFILE%` on Windows).
fn home() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("MEMNOTH_HOME") {
        return Some(PathBuf::from(explicit));
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|home| PathBuf::from(home).join(".memnoth"))
}

/// The ledger path, or `None` when this process has no home directory.
pub fn path() -> Option<PathBuf> {
    home().map(|home| home.join("mcp-activity.jsonl"))
}

/// Record one finished call. Failure to write is silent: observability must
/// never be the reason a tool call fails.
pub fn record(tool: &str, started: Instant, ok: bool) {
    let Some(path) = path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // Keep the file bounded without a timer. At 2 MiB the next call rewrites
    // the newest 500 lines, which is several thousand calls of headroom.
    if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 2 * 1024 * 1024 {
        compact(&path);
    }
    let at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let line = serde_json::json!({
        "at_ms": at_ms,
        "tool": tool,
        "ok": ok,
        "ms": started.elapsed().as_millis() as u64,
    });
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(file, "{line}");
    }
}

/// Rewrite the log with its newest 500 lines. Called only when the log is over
/// the cap, so the read is paid once per several thousand calls.
fn compact(path: &std::path::Path) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let mut lines: Vec<&str> = text.lines().collect();
    if lines.len() <= 500 {
        return;
    }
    lines.drain(..lines.len() - 500);
    let tmp = path.with_extension("jsonl.tmp");
    if std::fs::write(&tmp, format!("{}\n", lines.join("\n"))).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_is_one_json_line() {
        let call = Call {
            at_ms: 1,
            tool: "kg_search".into(),
            ok: true,
            ms: 3,
        };
        let line = serde_json::to_string(&call).unwrap();
        assert!(line.starts_with("{\"at_ms\":1"));
        assert!(line.contains("\"tool\":\"kg_search\""));
    }
}
