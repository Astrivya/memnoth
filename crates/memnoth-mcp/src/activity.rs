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
//!
//! Alongside that ledger, [`record_journal`] appends one `v: 1` JSON line per
//! tool call to `$MEMNOTH_HOME/mcp/activity.jsonl` for a live tail (the TUI).
//! The journal carries argument keys and byte counts, never values, unless
//! `MEMNOTH_MCP_JOURNAL_VALUES=1` opts into a clipped preview. Journal I/O is
//! best-effort: it must never fail, panic, or materially delay a tool call.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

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
pub(crate) fn home() -> Option<PathBuf> {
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

/// Normalize a workspace path before hashing so the same checkout reached as
/// `E:\repo`, `\\?\E:\repo` or `e:\repo` produces one key. Hash the value; never
/// persist the path itself.
fn normalized_workspace(path: &str) -> String {
    let mut normalized = path.replace('\\', "/");
    if let Some(rest) = normalized.strip_prefix("//?/") {
        normalized = rest.to_string();
    }
    if normalized.len() >= 2 && normalized.as_bytes()[1] == b':' {
        normalized.make_ascii_lowercase();
    }
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    normalized
}

/// Short, stable key for the workspace this server was pinned to. The path
/// itself never leaves the machine; a hash is enough to group calls by project.
fn workspace_key() -> Option<String> {
    let path = std::env::var("MEMNOTH_MCP_WORKSPACE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|dir| dir.display().to_string())
                .filter(|value| !value.trim().is_empty())
        })?;
    let digest = Sha256::digest(normalized_workspace(&path).as_bytes());
    let mut key = String::with_capacity(8);
    for byte in digest.iter().take(4) {
        key.push_str(&format!("{byte:02x}"));
    }
    Some(key)
}

/// Record one finished call. Failure to write is silent: observability must
/// never be the reason a tool call fails.
pub fn record(tool: &str, started: Instant, ok: bool) {
    // Unit tests exercise dispatch without a real user home; never let them
    // append fixture calls to the developer's real activity ledger.
    if cfg!(test) && std::env::var_os("MEMNOTH_MCP_ALLOW_TEST_LEDGER").is_none() {
        return;
    }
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

/// Rotate the journal once the active file grows past this size.
pub const JOURNAL_MAX_BYTES: u64 = 10 * 1024 * 1024;
/// Environment variable gating argument values in the journal preview.
pub const JOURNAL_VALUES_ENV: &str = "MEMNOTH_MCP_JOURNAL_VALUES";
const JOURNAL_PREVIEW_MAX_CHARS: usize = 300;
const JOURNAL_ERROR_MAX_CHARS: usize = 200;
static JOURNAL_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// One `v: 1` journal line: one finished tool call, for the live tail.
///
/// Field order is the on-disk order. `args_preview` stays `None` unless the
/// caller asked for values; `client`/`client_version` stay `None` until an
/// `initialize` (or `server/discover`) handshake names the client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JournalEntry {
    /// Journal schema version; always 1.
    pub v: u32,
    /// When the call finished, milliseconds since the Unix epoch.
    pub ts_ms: i64,
    /// Process id of this server.
    pub pid: u32,
    /// Host name from the handshake, or `None` before one.
    pub client: Option<String>,
    /// Client-reported version, or `None` before a handshake supplied one.
    pub client_version: Option<String>,
    /// The MCP tool name, exactly as `tools/call` named it.
    pub tool: String,
    /// Sorted top-level argument keys; empty for non-object or missing args.
    pub args_keys: Vec<String>,
    /// Serialized length of the arguments; 0 when there were none.
    pub args_bytes: u64,
    /// Whitespace-collapsed arguments JSON clipped to 300 chars, only when
    /// values were explicitly enabled; otherwise `None`.
    pub args_preview: Option<String>,
    /// `"ok"` or `"error"`.
    pub status: String,
    /// Wall-clock duration of the handler, in milliseconds.
    pub latency_ms: u64,
    /// Call-receipt hash when the dispatch minted one, else a minted
    /// `rc_…` id; `None` only in hand-built entries.
    pub receipt: Option<String>,
    /// First line of the error text clipped to 200 chars on failure.
    pub error: Option<String>,
}

/// The journal path: `<memnoth home>/mcp/activity.jsonl`, using the same
/// home resolution as the ledger above.
pub fn journal_path() -> Option<PathBuf> {
    home().map(|home| home.join("mcp").join("activity.jsonl"))
}

fn journal_values_enabled() -> bool {
    std::env::var(JOURNAL_VALUES_ENV).is_ok_and(|value| value.trim() == "1")
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn first_line_clipped(text: &str, max_chars: usize) -> String {
    clip_chars(text.lines().next().unwrap_or_default(), max_chars)
}

/// The error text of a failed result: the JSON-RPC `error.message`, else a
/// string `error`, else the first text content block, else `text`/`message`.
/// First line only, clipped to 200 chars. `fallback` is used when the result
/// carries none of those (for example a bare `anyhow` error at the call site).
pub fn journal_error_text(result: Option<&Value>, fallback: Option<&str>) -> Option<String> {
    let text = result
        .and_then(|value| {
            value
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .or_else(|| value.get("error").and_then(Value::as_str))
                .or_else(|| {
                    value
                        .get("content")
                        .and_then(Value::as_array)
                        .and_then(|items| {
                            items
                                .iter()
                                .find_map(|item| item.get("text").and_then(Value::as_str))
                        })
                })
                .or_else(|| value.get("text").and_then(Value::as_str))
                .or_else(|| value.get("message").and_then(Value::as_str))
                .or_else(|| {
                    value
                        .pointer("/structuredContent/error/message")
                        .and_then(Value::as_str)
                })
                .or_else(|| {
                    value
                        .pointer("/structuredContent/error")
                        .and_then(Value::as_str)
                })
        })
        .or(fallback);
    text.map(|text| first_line_clipped(text, JOURNAL_ERROR_MAX_CHARS))
}

/// A unique receipt id for dispatch paths that mint no call receipt:
/// `rc_<pid36>_<counter36>_<nanos36>`, std only.
pub fn mint_journal_receipt() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    format!(
        "rc_{}_{}_{}",
        to_base36(u64::from(std::process::id())),
        to_base36(JOURNAL_SEQUENCE.fetch_add(1, Ordering::Relaxed)),
        to_base36(nanos)
    )
}

fn to_base36(mut value: u64) -> String {
    if value == 0 {
        return "0".to_string();
    }
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut reversed = Vec::new();
    while value > 0 {
        reversed.push(DIGITS[(value % 36) as usize]);
        value /= 36;
    }
    reversed.reverse();
    String::from_utf8(reversed).unwrap_or_default()
}

/// Build one journal entry. Pure apart from the clock and pid: the client
/// identity and the values gate arrive as explicit parameters, so tests
/// never mutate process-global state or the environment.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_journal_entry(
    tool: &str,
    args: Option<&Value>,
    ok: bool,
    latency_ms: u64,
    receipt: Option<String>,
    error_text: Option<&str>,
    client: Option<&(String, String)>,
    show_values: bool,
) -> JournalEntry {
    let serialized = args.and_then(|value| serde_json::to_string(value).ok());
    let mut args_keys: Vec<String> = args
        .and_then(Value::as_object)
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default();
    args_keys.sort();
    let args_preview = if show_values {
        serialized.as_deref().map(|text| {
            let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
            clip_chars(&collapsed, JOURNAL_PREVIEW_MAX_CHARS)
        })
    } else {
        None
    };
    let (client, client_version) = match client {
        Some((name, version)) => (Some(name.clone()), Some(version.clone())),
        None => (None, None),
    };
    JournalEntry {
        v: 1,
        ts_ms: now_ms(),
        pid: std::process::id(),
        client,
        client_version,
        tool: tool.to_string(),
        args_keys,
        args_bytes: serialized.as_ref().map_or(0, |text| text.len() as u64),
        args_preview,
        status: if ok { "ok" } else { "error" }.to_string(),
        latency_ms,
        receipt,
        error: if ok {
            None
        } else {
            Some(
                error_text
                    .map(|text| first_line_clipped(text, JOURNAL_ERROR_MAX_CHARS))
                    .unwrap_or_default(),
            )
        },
    }
}

/// Append one finished call to the journal at the resolved path.
///
/// Best-effort by contract: every failure is swallowed, a missing receipt
/// is minted, and argument values are previewed only when
/// `MEMNOTH_MCP_JOURNAL_VALUES=1`.
pub fn record_journal(
    tool: &str,
    args: Option<&Value>,
    ok: bool,
    latency_ms: u64,
    receipt: Option<String>,
    error_text: Option<&str>,
) {
    let Some(path) = journal_path() else {
        return;
    };
    let entry = build_journal_entry(
        tool,
        args,
        ok,
        latency_ms,
        receipt.or_else(|| Some(mint_journal_receipt())),
        error_text,
        CLIENT.get(),
        journal_values_enabled(),
    );
    record_journal_at(&path, &entry, JOURNAL_MAX_BYTES);
}

/// Serialize and append `entry` at `path`. Best-effort, but failures are
/// logged instead of silently dropping the entry.
pub(crate) fn record_journal_at(path: &Path, entry: &JournalEntry, max_bytes: u64) {
    let Ok(line) = serde_json::to_string(entry) else {
        return;
    };
    if let Err(error) = append_journal_at(path, &line, max_bytes) {
        eprintln!(
            "memnoth-mcp: activity journal not recorded at {}: {error}",
            path.display()
        );
    }
}

fn rotated_journal_path(path: &Path, slot: u32) -> PathBuf {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("activity");
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("jsonl");
    path.with_file_name(format!("{stem}.{slot}.{extension}"))
}

/// `activity.2.jsonl` ← `activity.1.jsonl` ← current, leaving the current
/// name free for the next append. At most three files are ever kept.
fn rotate_journal(path: &Path) -> std::io::Result<()> {
    let first = rotated_journal_path(path, 1);
    let second = rotated_journal_path(path, 2);
    let _ = std::fs::remove_file(&second);
    if first.exists() {
        std::fs::rename(&first, &second)?;
    }
    if path.exists() {
        std::fs::rename(path, &first)?;
    }
    Ok(())
}

/// Append one line, rotating first when the file exceeds `max_bytes`.
///
/// The size check, rotation and append run under an OS file lock beside the
/// journal, so multiple MCP processes sharing a home cannot race the
/// check-then-rename rotation and lose entries.
fn append_journal_at(path: &Path, line: &str, max_bytes: u64) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let lock_path = path.with_extension("lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)?;
    lock.lock()?;
    if std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0) > max_bytes {
        rotate_journal(path)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{line}")?;
    file.flush()?;
    lock.unlock()?;
    Ok(())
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
mod workspace_tests {
    use super::normalized_workspace;

    #[test]
    fn workspace_normalization_equates_windows_spellings() {
        assert_eq!(
            normalized_workspace(r"\\?\E:\Repo\"),
            normalized_workspace("e:/repo")
        );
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

    fn journal_tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "memnoth-journal-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn journal_line_hides_arg_values_and_keeps_keys() {
        let secret = "SECRET-SENTINEL-7f3a9d-never-journal";
        let args = serde_json::json!({"query": secret, "limit": 3});
        let entry = build_journal_entry(
            "kg_search",
            Some(&args),
            true,
            7,
            Some("rc_test".to_string()),
            None,
            None,
            false,
        );
        let line = serde_json::to_string(&entry).unwrap();
        assert!(
            !line.contains(secret),
            "arg value reached the journal: {line}"
        );
        assert!(
            line.contains("\"args_keys\":[\"limit\",\"query\"]"),
            "{line}"
        );
        let parsed: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(parsed["v"], 1);
        assert_eq!(parsed["tool"], "kg_search");
        assert_eq!(parsed["status"], "ok");
        assert_eq!(parsed["error"], Value::Null);
        assert_eq!(parsed["args_preview"], Value::Null);
        assert_eq!(
            parsed["args_bytes"],
            serde_json::to_string(&args).unwrap().len() as u64
        );
    }

    #[test]
    fn journal_preview_is_gated_by_the_explicit_flag_and_clipped() {
        let args = serde_json::json!({
            "query": format!("word1   word2    word3 {}", "z".repeat(400))
        });
        let on = build_journal_entry(
            "kg_search",
            Some(&args),
            true,
            1,
            Some("rc_on".to_string()),
            None,
            None,
            true,
        );
        let preview = on.args_preview.expect("values on means a preview");
        assert_eq!(preview.chars().count(), 300, "{preview}");
        assert!(preview.contains("word1 word2 word3"), "{preview}");
        assert!(!preview.contains("  "), "{preview}");
        assert!(!preview.contains('\n'), "{preview}");

        let off = build_journal_entry(
            "kg_search",
            Some(&args),
            true,
            1,
            Some("rc_off".to_string()),
            None,
            None,
            false,
        );
        assert_eq!(off.args_preview, None);
        let line = serde_json::to_string(&off).unwrap();
        assert!(!line.contains("word1"), "{line}");
    }

    #[test]
    fn journal_client_is_null_before_initialize() {
        let entry = build_journal_entry("now", None, true, 0, None, None, None, false);
        let line = serde_json::to_string(&entry).unwrap();
        let parsed: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(parsed["client"], Value::Null, "{line}");
        assert_eq!(parsed["client_version"], Value::Null, "{line}");
        assert_eq!(parsed["args_keys"], serde_json::json!([]));
        assert_eq!(parsed["args_bytes"], 0);
        assert_eq!(parsed["args_preview"], Value::Null);
        assert_eq!(parsed["receipt"], Value::Null);
        assert!(parsed["ts_ms"].as_i64().is_some(), "{line}");
        assert_eq!(parsed["pid"], std::process::id());

        let named = build_journal_entry(
            "now",
            None,
            true,
            0,
            None,
            None,
            Some(&("cursor".to_string(), "2.1.0".to_string())),
            false,
        );
        assert_eq!(named.client.as_deref(), Some("cursor"));
        assert_eq!(named.client_version.as_deref(), Some("2.1.0"));
    }

    #[test]
    fn journal_error_is_first_line_clipped_and_ok_has_none() {
        let error_text = format!("boom {} went wrong\nsecond line", "x".repeat(300));
        let failed =
            build_journal_entry("now", None, false, 2, None, Some(&error_text), None, false);
        let error = failed.error.expect("a failure carries its error text");
        assert_eq!(error.chars().count(), 200, "{error}");
        assert!(!error.contains('\n'), "{error}");
        assert_eq!(failed.status, "error");

        let ok = build_journal_entry("now", None, true, 2, None, Some(&error_text), None, false);
        assert_eq!(ok.error, None);

        let extracted = journal_error_text(
            Some(&serde_json::json!({
                "error": {"message": format!("tool {} broke\nsecond line", "y".repeat(300))}
            })),
            None,
        )
        .expect("error message extracted");
        assert_eq!(extracted.chars().count(), 200);
        assert!(!extracted.contains('\n'));
    }

    #[test]
    fn journal_rotation_keeps_newest_lines_in_at_most_three_files() {
        let dir = journal_tmp_dir("rotate");
        let path = dir.join("mcp").join("activity.jsonl");
        for index in 0..6 {
            append_journal_at(&path, &format!("line-{index:02}-................"), 16)
                .expect("append succeeds");
        }
        let current = std::fs::read_to_string(&path).unwrap();
        assert!(current.contains("line-05"), "{current}");
        assert!(!current.contains("line-04"), "{current}");
        let first = std::fs::read_to_string(rotated_journal_path(&path, 1)).unwrap();
        assert!(first.contains("line-04"), "{first}");
        let second = std::fs::read_to_string(rotated_journal_path(&path, 2)).unwrap();
        assert!(second.contains("line-03"), "{second}");
        assert!(!rotated_journal_path(&path, 3).exists());
        let files: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
            .collect();
        assert_eq!(files.len(), 3, "at most three journal files are kept");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn concurrent_journal_appends_keep_every_entry() {
        let dir = journal_tmp_dir("concurrent");
        let path = dir.join("activity.jsonl");
        let mut workers = Vec::new();
        for worker in 0..4 {
            let path = path.clone();
            workers.push(std::thread::spawn(move || {
                for entry in 0..25 {
                    append_journal_at(
                        &path,
                        &format!("{{\"worker\":{worker},\"entry\":{entry}}}"),
                        1_000_000,
                    )
                    .unwrap();
                }
            }));
        }
        for worker in workers {
            worker.join().unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let mut lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 100, "every concurrent append must survive");
        lines.sort_unstable();
        lines.dedup();
        assert_eq!(lines.len(), 100, "no entry may overwrite another");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn journal_unwritable_path_is_tolerated() {
        let dir = journal_tmp_dir("blocked");
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, "not a directory").unwrap();
        let path = blocker.join("activity.jsonl");
        assert!(append_journal_at(&path, "line", 1024).is_err());
        let entry = build_journal_entry("now", None, true, 0, None, None, None, false);
        // The record fn swallows the same error instead of panicking.
        record_journal_at(&path, &entry, 1024);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn minted_journal_receipts_are_prefixed_and_unique() {
        let first = mint_journal_receipt();
        let second = mint_journal_receipt();
        assert!(first.starts_with("rc_"), "{first}");
        assert_ne!(first, second);
    }
}
