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
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The client that opened this server, learned from `initialize.clientInfo` on
/// stdio. Set once; a second handshake cannot rewrite the first one's identity.
static CLIENT: OnceLock<(String, String)> = OnceLock::new();
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Remember the handshake's client identity before any tool is callable.
pub fn set_client(name: &str, version: &str) {
    let _ = CLIENT.set((name.to_string(), version.to_string()));
}

/// What this process knows about the caller, for diagnostics only.
pub fn client() -> Option<(String, String)> {
    CLIENT.get().cloned()
}

/// Render a numbered activity summary for `/stats`: a count header followed by
/// one line per event in the order supplied. Pure — no I/O, no global state.
pub fn render_activity(events: &[String]) -> String {
    let mut out = format!("activity={}", events.len());
    for event in events {
        out.push('\n');
        out.push_str(event);
    }
    out
}

/// One completed call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Call {
    /// Schema version: 2 added client, workspace and call identity.
    #[serde(default)]
    pub schema: u32,
    /// Stable per-process id, for dedupe and correlating a start with a result.
    #[serde(default)]
    pub call_id: String,
    /// Host name from `clientInfo`, or `MEMNOTH_MCP_CLIENT_ID`, or `unknown`.
    #[serde(default)]
    pub client: String,
    /// Client-reported version, when the handshake supplied one.
    #[serde(default)]
    pub client_version: Option<String>,
    /// Short hash of the workspace the CLI pinned, never the path itself.
    #[serde(default)]
    pub workspace: Option<String>,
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

/// Short, stable key for the workspace this server was pinned to. The path
/// itself never leaves the machine; a hash is enough to group calls by project.
fn workspace_key() -> Option<String> {
    let path = std::env::var("MEMNOTH_MCP_WORKSPACE")
        .or_else(|_| std::env::var("MEMNOTH_MCP_DB"))
        .ok()?;
    if path.trim().is_empty() {
        return None;
    }
    let digest = Sha256::digest(path.as_bytes());
    let mut key = String::with_capacity(8);
    for byte in digest.iter().take(4) {
        key.push_str(&format!("{byte:02x}"));
    }
    Some(key)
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
    let at_ms = now_ms();
    // Keep the file bounded without a timer. At 2 MiB the next call rewrites
    // the log to the last seven days, capped at 5,000 calls — a busy week is
    // no longer erased just because the bytes crossed an arbitrary threshold.
    if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 2 * 1024 * 1024 {
        compact(&path, at_ms);
    }
    let (client, client_version) = match CLIENT.get() {
        Some((name, version)) => (name.clone(), Some(version.clone())),
        None => ("unknown".to_string(), None),
    };
    let client = std::env::var("MEMNOTH_MCP_CLIENT_ID").unwrap_or(client);
    let line = serde_json::json!({
        "schema": 2,
        "call_id": format!("mcp-{}-{}", std::process::id(), SEQUENCE.fetch_add(1, Ordering::Relaxed)),
        "client": client,
        "client_version": client_version,
        "workspace": workspace_key(),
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

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Keep a week of calls, capped at 5,000 lines. Called only when the log is
/// over 2 MiB, so the read is paid once per several thousand calls. Old rows
/// without `at_ms` are kept: dropping them would hide the very history a
/// person upgraded to understand.
fn compact(path: &std::path::Path, now: i64) {
    const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
    const MAX_LINES: usize = 5_000;
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let mut lines: Vec<&str> = text
        .lines()
        .filter(|line| {
            serde_json::from_str::<serde_json::Value>(line)
                .ok()
                .and_then(|value| value.get("at_ms").and_then(|v| v.as_i64()))
                .is_none_or(|at| now.saturating_sub(at) <= WEEK_MS)
        })
        .collect();
    if lines.len() > MAX_LINES {
        lines.drain(..lines.len() - MAX_LINES);
    }
    let tmp = path.with_extension("jsonl.tmp");
    if std::fs::write(&tmp, format!("{}\n", lines.join("\n"))).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compaction_keeps_a_week_not_an_arbitrary_line_count() {
        let dir = std::env::temp_dir().join(format!(
            "memnoth-activity-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("ledger.jsonl");
        let now = 2_000_000_000_000i64;
        let week = 7 * 24 * 60 * 60 * 1000;
        let lines = (0..10)
            .map(|i| {
                let age = if i < 5 { week * 2 } else { 1000 };
                format!("{{\"at_ms\":{},\"tool\":\"t{i}\"}}", now - age)
            })
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&path, format!("{lines}\n")).unwrap();
        compact(&path, now);
        let kept = std::fs::read_to_string(&path).unwrap();
        assert_eq!(kept.lines().count(), 5, "{kept}");
        assert!(kept.contains("t5"));
        assert!(!kept.contains("t0"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn render_activity_empty() {
        assert_eq!(render_activity(&[]), "activity=0");
    }

    #[test]
    fn render_activity_mixed_events_in_order() {
        let events = vec![
            "kg_search".to_string(),
            "vault_read".to_string(),
            "kg_search".to_string(),
        ];
        assert_eq!(
            render_activity(&events),
            "activity=3\nkg_search\nvault_read\nkg_search"
        );
    }

    #[test]
    fn a_call_is_one_json_line() {
        let call = Call {
            schema: 2,
            call_id: "mcp-1-0".into(),
            client: "claude-code".into(),
            client_version: Some("2.1.0".into()),
            workspace: Some("deadbeef".into()),
            at_ms: 1,
            tool: "kg_search".into(),
            ok: true,
            ms: 3,
        };
        let line = serde_json::to_string(&call).unwrap();
        assert!(line.contains("\"client\":\"claude-code\""));
        assert!(line.contains("\"workspace\":\"deadbeef\""));
        assert!(line.contains("\"tool\":\"kg_search\""));
    }
}
