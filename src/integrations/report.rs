//! Report this machine's sessions to the control plane.
//!
//! The console at `/app` has a Sessions page and a usage chart, and both are
//! built from `POST /api/v1/sessions`: one row per session, upserted by its id,
//! rolled into `usage_events` once the row closes. The reporting that existed
//! before this module lived in the MCP server, so it only fired for a hosted
//! `mcp serve` session — a person could work in the TUI for an hour and their
//! dashboard stayed empty. This is the TUI's half of that contract.
//!
//! Three rules, and each one is a decision rather than an implementation note:
//!
//! * **Never block the screen.** A report is handed to one background thread and
//!   the keystroke that caused it returns at once. A slow plane costs a line in
//!   a log file, never a frame.
//! * **Never fail a session.** Every error is appended to `~/.memnoth/report.log`
//!   instead of being raised or printed: the session file on this machine is the
//!   record of truth, the terminal is in raw mode, and a failed report must not
//!   be able to corrupt either.
//! * **Never send what privacy mode withholds.** `metadata-only` sends counts and
//!   never text; the transcript summary (the console's transcript tab) is
//!   included only for `balanced` and `open`, which is what those modes mean.

use std::fs::OpenOptions;
use std::io::Write;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};

use memnoth_cloud_client::{
    BatchIngestRequest, CloudError, HeartbeatRequest, IngestEvent, SessionReport,
};
use memnoth_session::{Role, Session};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::context::AppContext;
use crate::sync::SyncPrivacyMode;

/// The build a heartbeat names.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How much of one message the transcript summary carries. The console renders a
/// quotation, not a document, and the full text stays in the session file here.
const QUOTE_LIMIT: usize = 2_000;

/// `open` is the one mode that sends the conversation itself. The limit is a
/// transport guard, not a privacy one: a session is still bounded so one enormous
/// paste cannot turn a dashboard row into a multi-megabyte upload.
const FULL_TRANSCRIPT_MAX_CHARS: usize = 200_000;
const FULL_TRANSCRIPT_MAX_MESSAGES: usize = 200;

/// One point in a session's life that the plane is told about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    /// The screen opened (or resurfaced) a conversation.
    Started,
    /// A turn finished, so the totals moved.
    Updated,
    /// The screen is closing.
    Finished,
}

/// One queued report: everything needed to build the body, resolved on the
/// worker thread so the caller only pays for a clone.
struct Job {
    ctx: AppContext,
    name: String,
    session: Session,
    event: Event,
}

/// One queued rename: the old id the plane knows and the new identity the local
/// file now has, plus the live session when the rename touched the open screen.
struct RenameJob {
    ctx: AppContext,
    from: String,
    to: String,
    session: Option<Session>,
}

/// Report that a conversation has been opened.
///
/// Called once per screen, after the session file has been read or created: the
/// id the plane stores is this file's id, so a resumed conversation lands on the
/// row it already has instead of a second one.
pub fn started(ctx: &AppContext, name: &str, session: &Session) {
    enqueue(ctx, name, session, Event::Started);
}

/// Report that a turn finished, so the row's tokens, files and cost are current.
///
/// Reports are cumulative totals and the plane upserts, so an update can never
/// double-count: only the close rolls a session into the usage ledger.
pub fn updated(ctx: &AppContext, name: &str, session: &Session) {
    enqueue(ctx, name, session, Event::Updated);
}

/// Report that the screen is closing.
///
/// This is the report that matters most: `ended_at` is what makes the plane roll
/// the session into usage, and a session that is only ever "running" is a
/// session the dashboard shows and the charts never count.
pub fn finished(ctx: &AppContext, name: &str, session: &Session) {
    enqueue(ctx, name, session, Event::Finished);
}

/// Report that a conversation was renamed in the TUI.
///
/// The session's file name is its id, so a rename changes both the id and the
/// display name. The plane moves the existing row (`POST
/// /api/v1/sessions/{from}/rename`) instead of leaving the old label behind and
/// growing a second row on the next turn. When the renamed conversation is the
/// one this screen is recording, `session` is passed so a row that was never
/// reported yet gets created under the new id too.
pub fn renamed(ctx: &AppContext, from: &str, to: &str, session: Option<&Session>) {
    if from.is_empty() || from == to || to.is_empty() || !signed_in(ctx) {
        return;
    }
    let job = RenameJob {
        ctx: ctx.clone(),
        from: from.to_string(),
        to: to.to_string(),
        session: session.cloned(),
    };
    let _ = worker().send(Message::Renamed(Box::new(job)));
}

/// Aggregate the local MCP activity ledger into UTC daily call counts for the
/// current seven-day window. Content-free: only the day and count leave the
/// machine. Malformed/truncated lines are skipped, matching `stats::read_mcp`.
fn local_mcp_daily_counts(home: &std::path::Path, now_ms: i64) -> Vec<(String, i64)> {
    use std::collections::BTreeMap;
    let Ok(text) = std::fs::read_to_string(crate::stats::activity_path(home)) else {
        return Vec::new();
    };
    let today = chrono::DateTime::from_timestamp_millis(now_ms)
        .map(|at| at.date_naive())
        .unwrap_or_else(|| chrono::Utc::now().date_naive());
    let first = today - chrono::Duration::days(6);
    let mut days: BTreeMap<chrono::NaiveDate, i64> = BTreeMap::new();
    for line in text.lines() {
        let Ok(call) = serde_json::from_str::<crate::stats::McpCall>(line) else {
            continue;
        };
        let Some(at) = chrono::DateTime::from_timestamp_millis(call.at_ms) else {
            continue;
        };
        let day = at.date_naive();
        if day < first || day > today {
            continue;
        }
        *days.entry(day).or_default() += 1;
    }
    days.into_iter()
        .filter(|(_, calls)| *calls > 0)
        .map(|(day, calls)| (day.format("%Y-%m-%d").to_string(), calls))
        .collect()
}

/// Local MCP ledger rows reduced to the safe usage dimensions the web MCP
/// page reads: day, client, server, tool, calls/errors, latency. No arguments,
/// results, prompts, paths, or secrets leave the machine.
fn local_mcp_usage_records(
    home: &std::path::Path,
    project: Option<String>,
    reporter_id: &str,
    now_ms: i64,
) -> Vec<memnoth_cloud_client::types::McpUsageRecord> {
    use std::collections::BTreeMap;
    #[derive(Default)]
    struct Bucket {
        calls: u64,
        errors: u64,
        total_ms: u64,
        max_ms: u64,
        latencies: Vec<u64>,
    }
    let Ok(text) = std::fs::read_to_string(crate::stats::activity_path(home)) else {
        return Vec::new();
    };
    let today = chrono::DateTime::from_timestamp_millis(now_ms)
        .map(|at| at.date_naive())
        .unwrap_or_else(|| chrono::Utc::now().date_naive());
    let first = today - chrono::Duration::days(29);
    let mut buckets: BTreeMap<(String, String, Option<String>, String, String), Bucket> =
        BTreeMap::new();
    for line in text.lines() {
        let Ok(call) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(at_ms) = call.get("at_ms").and_then(serde_json::Value::as_i64) else {
            continue;
        };
        let Some(at) = chrono::DateTime::from_timestamp_millis(at_ms) else {
            continue;
        };
        let day = at.date_naive();
        if day < first || day > today {
            continue;
        }
        let client = call
            .get("client")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("unknown")
            .to_string();
        let client_version = call
            .get("client_version")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let mut server = call
            .get("server")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("memnoth")
            .to_string();
        let mut tool = call
            .get("tool")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        // Agent-routed third-party calls used to encode `server.tool` in one
        // string; split it when the explicit server field is absent.
        if server == "memnoth" && call.get("server").is_none() {
            if let Some((prefix, rest)) = tool.split_once('.')
                && !prefix.is_empty()
                && !rest.is_empty()
            {
                server = prefix.to_string();
                tool = rest.to_string();
            }
        } else if server != "memnoth" {
            let prefix = format!("{server}.");
            if let Some(rest) = tool.strip_prefix(&prefix) {
                tool = rest.to_string();
            }
        }
        let ok = call
            .get("ok")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let ms = call
            .get("ms")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let key = (
            day.format("%Y-%m-%d").to_string(),
            client,
            client_version,
            server,
            tool,
        );
        let bucket = buckets.entry(key).or_default();
        bucket.calls = bucket.calls.saturating_add(1);
        if !ok {
            bucket.errors = bucket.errors.saturating_add(1);
        }
        bucket.total_ms = bucket.total_ms.saturating_add(ms);
        bucket.max_ms = bucket.max_ms.max(ms);
        bucket.latencies.push(ms);
    }
    buckets
        .into_iter()
        .map(
            |((day, client, client_version, server, tool), mut bucket)| {
                bucket.latencies.sort_unstable();
                let n = bucket.latencies.len();
                let index = ((n * 95).div_ceil(100)).saturating_sub(1);
                let p95_ms = bucket.latencies.get(index).copied().unwrap_or(0);
                memnoth_cloud_client::types::McpUsageRecord {
                    day,
                    project: project.clone(),
                    reporter_id: reporter_id.to_string(),
                    client,
                    client_version,
                    server,
                    tool,
                    calls: bucket.calls,
                    errors: bucket.errors,
                    total_ms: bucket.total_ms,
                    max_ms: bucket.max_ms,
                    p95_ms,
                }
            },
        )
        .collect()
}

/// Sync the local MCP activity ledger's daily counts and safe usage rollups
/// to the control plane.
///
/// Runs in addition to session reports so calls made by external MCP hosts
/// (OpenCode, Claude Code, Codex, Cursor, ...) and agent-routed third-party
/// MCP calls are visible even when no TUI session is open. Daily totals stay
/// idempotent through the ingest high-water mark; usage snapshots replace the
/// same day/dimension row. Errors are logged to `report.log`.
pub fn sync_local_mcp(ctx: &AppContext) -> usize {
    if !ctx.config().telemetry_enabled() || !signed_in(ctx) {
        return 0;
    }
    let now = memnoth_session::now_ms();
    let counts = local_mcp_daily_counts(&ctx.home, now);
    let usage = local_mcp_usage_records(&ctx.home, project_id(ctx), &instance_id(ctx), now);
    if counts.is_empty() && usage.is_empty() {
        return 0;
    }
    let client = match crate::sync::get_cloud_client(ctx) {
        Ok(client) => client,
        Err(error) => {
            append_log(Some(ctx), &format!("no client for local MCP sync: {error}"));
            return 0;
        }
    };
    let reporter = instance_id(ctx);
    let mut accepted = 0usize;
    if !counts.is_empty() {
        let events = counts
            .iter()
            .map(|(day, calls)| {
                let mut extra = serde_json::Map::new();
                extra.insert("reporter_id".to_string(), json!(reporter));
                extra.insert("day".to_string(), json!(day));
                extra.insert("calls".to_string(), json!(calls));
                IngestEvent {
                    event_id: format!("local-mcp-{reporter}-{day}-{calls}"),
                    kind: "local_mcp_daily".to_string(),
                    surface: "cli".to_string(),
                    session_id: None,
                    at_ms: now,
                    extra,
                }
            })
            .collect::<Vec<_>>();
        match client.ingest_batch(&BatchIngestRequest { events }) {
            Ok(result) => accepted = result.accepted as usize,
            Err(error) => append_log(
                Some(ctx),
                &format!("POST /api/v1/ingest/batch local MCP sync failed: {error}"),
            ),
        }
    }
    if !usage.is_empty() {
        // Upload in bounded batches so a large local ledger stays reliable.
        for chunk in usage.chunks(500) {
            let upload = memnoth_cloud_client::types::McpUsageUpload {
                records: chunk.to_vec(),
            };
            if let Err(error) = client.sync_mcp_usage(&upload) {
                append_log(
                    Some(ctx),
                    &format!("POST /api/v1/mcp/usage local MCP usage sync failed: {error}"),
                );
            }
        }
    }
    accepted
}

/// Report the current aggregate graph snapshot after an explicit index. This
/// keeps the dashboard current even when the user indexes without opening a
/// model session. The same opt-in gate and tenant-bound account client apply.
pub fn graph_snapshot(ctx: &AppContext) {
    if !ctx.config().telemetry_enabled() || !signed_in(ctx) {
        return;
    }
    let _ = worker().send(Message::Graph(Box::new(ctx.clone())));
}

/// Hand one report to the worker, or drop it when this machine cannot report.
///
/// Dropped rather than queued for later: the plane has no offline story for
/// these rows (`mn sync` is how a session gets there after the fact), and a
/// screen that grows an unbounded queue for a signed-out machine is a screen
/// with a memory leak in it.
fn enqueue(ctx: &AppContext, name: &str, session: &Session, event: Event) {
    if !signed_in(ctx) {
        return;
    }
    let job = Job {
        ctx: ctx.clone(),
        name: name.to_string(),
        session: session.clone(),
        event,
    };
    // A send to a worker that failed to start is a dropped report, which is the
    // same outcome as a plane that refused it: nothing to raise, nothing to say.
    let _ = worker().send(Message::Report(Box::new(job)));
}

/// The one worker channel. `None` until a report is first queued, which is what
/// lets [`flush`] tell "nothing to wait for" from "a worker is running".
static TX: OnceLock<Sender<Message>> = OnceLock::new();

/// One message for the worker: a row to post, or a barrier to wait behind.
enum Message {
    // Boxed: a `Job` is a whole session row with its event list, and the
    // barrier beside it is sixteen bytes. Unboxed, every queue slot paid for
    // the largest row a session could produce.
    Report(Box<Job>),
    /// A session rename to replay before any later report for the new id.
    Renamed(Box<RenameJob>),
    /// Aggregate graph counts, queued after a successful local index.
    Graph(Box<AppContext>),
    /// Answered only after every message queued before it has been handled,
    /// which is what makes [`flush`] a barrier rather than a sleep.
    Barrier(Sender<()>),
}

/// Wait until every report queued before this call has been sent, or `timeout`.
///
/// The screen reports its close and then returns from `run`, which ends the
/// process. The worker is a detached thread, so it is killed with the process —
/// and the close, the one report that makes the plane roll a session into usage,
/// was the one most likely to be lost. Observed rather than theoretical: a live
/// TUI session posted `started` (the dashboard showed it, with its project) and
/// never posted an end, so it sat `running` forever and its work never reached
/// the charts.
///
/// Bounded on purpose: a plane that cannot be reached costs at most `timeout` of
/// exit, never a hang.
pub fn flush(timeout: std::time::Duration) {
    // `get`, not `get_or_init`: a machine that never queued a report has no
    // worker, and starting one just to wait on it would be absurd.
    let Some(tx) = TX.get() else {
        return;
    };
    let (done_tx, done_rx) = channel();
    if tx.send(Message::Barrier(done_tx)).is_err() {
        return;
    }
    let _ = done_rx.recv_timeout(timeout);
}

/// The one worker thread, started on first use.
///
/// One thread rather than one per report: a long session sends three reports a
/// turn, and a thread each would be a thread per keystroke's worth of work
/// whenever the plane is slow. Serialising them also keeps the plane's view of a
/// session ordered — a close can never overtake the update that preceded it.
fn worker() -> &'static Sender<Message> {
    TX.get_or_init(|| {
        let (tx, rx): (Sender<Message>, Receiver<Message>) = channel();
        let spawned = std::thread::Builder::new()
            .name("memnoth-report".to_string())
            .spawn(move || {
                while let Ok(message) = rx.recv() {
                    match message {
                        Message::Report(job) => send(&job),
                        Message::Renamed(job) => send_rename(&job),
                        Message::Graph(ctx) => send_graph_snapshot(&ctx),
                        // Every earlier message has been handled by the time this
                        // arrives, because one thread consumes the channel in
                        // order.
                        Message::Barrier(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            });
        if let Err(error) = spawned {
            // Kept as a log line rather than a panic: reporting is optional.
            append_log(None, &format!("cannot start the report thread: {error}"));
        }
        tx
    })
}

/// Build and post one report. Runs on the worker thread.
fn send(job: &Job) {
    // Reporting a session *is* telemetry: it carries the workspace label and
    // the model, and the switch in `privacy` is the only thing that may
    // authorise it. Before this check the switch changed a status line and
    // nothing else.
    if !job.ctx.config().telemetry_enabled() {
        return;
    }
    let client = match crate::sync::get_cloud_client(&job.ctx) {
        Ok(client) => client,
        Err(error) => {
            append_log(Some(&job.ctx), &format!("no client: {error}"));
            return;
        }
    };
    let mode = crate::sync::get_sync_privacy_mode(&job.ctx);
    let project = project_id(&job.ctx);
    let report = body(
        &job.ctx.root,
        Some(&job.ctx.home),
        mode,
        project.as_deref(),
        &job.name,
        &job.session,
        job.event,
    );
    if let Err(error) = client.record_session(&report) {
        append_log(
            Some(&job.ctx),
            &format!("POST /api/v1/sessions for {} failed: {error}", report.id),
        );
    }

    if job.event == Event::Finished {
        report_graph_snapshot(&job.ctx, &client);
    }
    if job.event != Event::Updated {
        let _ = sync_local_mcp(&job.ctx);
    }

    // Liveness, alongside the row: the plane counts an instance only because it
    // beat, so a session that reports and never beats is a session the status
    // page shows as history from a machine that does not exist.
    let beat = HeartbeatRequest {
        instance_id: instance_id(&job.ctx),
        surface: "tui".to_string(),
        version: VERSION.to_string(),
        sessions_live: i32::from(job.event != Event::Finished),
    };
    if let Err(error) = client.heartbeat(&beat) {
        append_log(
            Some(&job.ctx),
            &format!("POST /api/v1/instances/heartbeat failed: {error}"),
        );
    }
}

/// Move a renamed session's cloud row, then refresh its report when it is the
/// conversation still open on this screen.
///
/// A missing row is not an error: the session may have been created before
/// telemetry was on, so the follow-up report opens it under the new id. Other
/// failures are logged and leave the local file as the record of truth.
fn send_rename(job: &RenameJob) {
    if !job.ctx.config().telemetry_enabled() {
        return;
    }
    let client = match crate::sync::get_cloud_client(&job.ctx) {
        Ok(client) => client,
        Err(error) => {
            append_log(Some(&job.ctx), &format!("no client for rename: {error}"));
            return;
        }
    };
    let refresh = match client.rename_session(&job.from, &job.to, &job.to) {
        Ok(_) => {
            crate::session::forget_pending_rename(&job.ctx.sessions_dir, &job.from, &job.to);
            true
        }
        // Leave the journal entry for sync to drain: the row may be missing
        // because it was never reported (the follow-up report opens it), or
        // because an earlier rename in the same chain has not landed yet.
        Err(CloudError::NotFound(_)) => job.session.is_some(),
        Err(error) => {
            append_log(
                Some(&job.ctx),
                &format!("POST /api/v1/sessions/{}/rename failed: {error}", job.from),
            );
            false
        }
    };
    let Some(session) = job.session.as_ref() else {
        return;
    };
    if !refresh {
        return;
    }
    let mode = crate::sync::get_sync_privacy_mode(&job.ctx);
    let project = project_id(&job.ctx);
    let report = body(
        &job.ctx.root,
        Some(&job.ctx.home),
        mode,
        project.as_deref(),
        &job.to,
        session,
        Event::Updated,
    );
    if let Err(error) = client.record_session(&report) {
        append_log(
            Some(&job.ctx),
            &format!("POST /api/v1/sessions for {} failed: {error}", report.id),
        );
    }
}

/// Send aggregate graph counts only. The workspace identifier is a random
/// local UUID; no path, host name, language, model, or graph content is sent.
fn send_graph_snapshot(ctx: &AppContext) {
    let client = match crate::sync::get_cloud_client(ctx) {
        Ok(client) => client,
        Err(error) => {
            append_log(Some(ctx), &format!("no client for graph snapshot: {error}"));
            return;
        }
    };
    report_graph_snapshot(ctx, &client);
}

fn report_graph_snapshot(ctx: &AppContext, client: &memnoth_cloud_client::CloudClient) {
    let status = match crate::kg::status(ctx) {
        Ok(status) => status,
        Err(error) => {
            append_log(
                Some(ctx),
                &format!("cannot read graph status for telemetry: {error}"),
            );
            return;
        }
    };
    let Some(state_dir) = ctx.config_path().parent() else {
        return;
    };
    let workspace_id = match workspace_telemetry_id(&ctx.root, state_dir) {
        Ok(id) => id,
        Err(error) => {
            append_log(
                Some(ctx),
                &format!("cannot resolve local telemetry id: {error}"),
            );
            return;
        }
    };
    let mut extra = serde_json::Map::new();
    extra.insert("workspace_id".to_string(), json!(workspace_id));
    extra.insert("indexed".to_string(), json!(status.indexed));
    extra.insert("files".to_string(), json!(status.files));
    extra.insert("symbols".to_string(), json!(status.symbols));
    extra.insert("references".to_string(), json!(status.references));
    extra.insert("stale_files".to_string(), json!(status.stale_files));
    let event = IngestEvent {
        event_id: uuid::Uuid::new_v4().to_string(),
        kind: "kg_snapshot".to_string(),
        surface: "cli".to_string(),
        session_id: None,
        at_ms: memnoth_session::now_ms() as i64,
        extra,
    };
    if let Err(error) = client.ingest_batch(&BatchIngestRequest {
        events: vec![event],
    }) {
        append_log(
            Some(ctx),
            &format!("POST /api/v1/ingest/batch graph snapshot failed: {error}"),
        );
    }
}

fn workspace_telemetry_id(
    root: &std::path::Path,
    state_dir: &std::path::Path,
) -> std::io::Result<String> {
    use std::fs::OpenOptions;
    use std::io::ErrorKind;
    use std::io::Write;

    let mut local_key = root.to_string_lossy().to_string();
    if cfg!(windows) {
        local_key.make_ascii_lowercase();
    }
    let key = format!("{:x}", Sha256::digest(local_key.as_bytes()));
    let path = state_dir
        .join("workspace-telemetry")
        .join(format!("{key}.id"));
    let read_existing = || -> std::io::Result<String> {
        let id = std::fs::read_to_string(&path)?;
        if id.trim().is_empty() {
            return Err(std::io::Error::new(
                ErrorKind::WouldBlock,
                "telemetry UUID is still being initialized",
            ));
        }
        if uuid::Uuid::parse_str(id.trim()).is_err() {
            return Err(std::io::Error::new(
                ErrorKind::InvalidData,
                "invalid telemetry UUID",
            ));
        }
        Ok(id.trim().to_string())
    };
    // A creator claims the path with create_new before writing the UUID. On
    // Windows especially, another process can observe that short-lived empty
    // file before it finishes. Retry that transient state both before and
    // after attempting creation; malformed, non-empty files still fail closed.
    let wait_for_existing = || -> std::io::Result<String> {
        for _ in 0..1_000 {
            match read_existing() {
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                result => return result,
            }
        }
        read_existing()
    };
    match wait_for_existing() {
        Ok(id) => return Ok(id),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(ErrorKind::InvalidInput, "missing telemetry directory")
    })?;
    std::fs::create_dir_all(parent)?;
    let id = uuid::Uuid::new_v4().to_string();
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut file) => {
            file.write_all(id.as_bytes())?;
            file.sync_all()?;
            Ok(id)
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            // The creator writes a small UUID after atomically claiming the
            // path. A concurrent first-use reader can observe that brief empty
            // file; retry only that transient state and keep malformed IDs
            // fail-closed.
            wait_for_existing()
        }
        Err(error) => Err(error),
    }
}

/// The safe workspace label a session report carries.
///
/// Only the final directory component survives (`workspace/<name>`); the
/// absolute directory prefix, and with it any user name or drive layout, never
/// leaves the machine.
pub(crate) fn workspace_label(root: &std::path::Path) -> String {
    crate::telemetry_privacy::redact_workspace(&root.to_string_lossy())
}

/// The row this event describes.
///
/// Takes the workspace root and the privacy mode rather than the whole context,
/// so the row a session becomes can be checked without a machine to read one
/// from.
fn body(
    root: &std::path::Path,
    _home: Option<&std::path::Path>,
    mode: SyncPrivacyMode,
    project: Option<&str>,
    name: &str,
    session: &Session,
    event: Event,
) -> SessionReport {
    let (cost_micros, _) = session.spend();
    let mut files: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
    for write in &session.writes {
        files.insert(write.path.as_str());
    }
    let messages: Vec<(Role, String)> = session
        .messages
        .iter()
        .map(|message| (message.role, message.content.clone()))
        .collect();
    let events = transcript(mode, &messages);

    SessionReport {
        id: session.id.clone(),
        source: Some("cli".to_string()),
        name: name.to_string(),
        repo: String::new(),
        branch: String::new(),
        model: session.model.clone(),
        status: match event {
            Event::Finished => "finished".to_string(),
            Event::Started | Event::Updated => "running".to_string(),
        },
        tokens: session.input_tokens.saturating_add(session.output_tokens) as i64,
        files: files.len() as i64,
        cost_micros: cost_micros as i64,
        workspace: workspace_label(root),
        project_id: project.map(str::to_string),
        control_url: None,
        events,
        started_at: Some(rfc3339(session.created_ms)),
        ended_at: match event {
            Event::Finished => Some(rfc3339(memnoth_session::now_ms())),
            Event::Started | Event::Updated => None,
        },
    }
}

/// The bounded transcript summary the console's transcript tab reads.
///
/// `None` in `metadata-only` mode, and `None` before the first turn: the plane
/// renders absence as "not reported", which is honest, while four empty strings
/// would look like a session that said nothing.
pub(crate) fn transcript(mode: SyncPrivacyMode, messages: &[(Role, String)]) -> Option<Value> {
    if mode == SyncPrivacyMode::MetadataOnly || messages.is_empty() {
        return None;
    }
    let count = |role: Role| messages.iter().filter(|(r, _)| *r == role).count() as u64;
    let first_user = messages
        .iter()
        .find(|(role, _)| *role == Role::User)
        .map(|(_, text)| text.as_str())
        .unwrap_or_default();
    let last_assistant = messages
        .iter()
        .rev()
        .find(|(role, _)| *role == Role::Assistant)
        .map(|(_, text)| text.as_str())
        .unwrap_or_default();

    let mut summary = json!({
        // The session's opening ask, reduced to one line: the console renders
        // this as what was asked, never as prose about what happened.
        "summary": one_line(first_user),
        "message_counts": {
            "user": count(Role::User),
            "assistant": count(Role::Assistant),
            "tool_calls": count(Role::Tool),
        },
        "first_user_msg": bounded(first_user),
        "last_assistant_msg": bounded(last_assistant),
    });
    if mode == SyncPrivacyMode::Full {
        let mut used = 0usize;
        let mut truncated = messages.len() > FULL_TRANSCRIPT_MAX_MESSAGES;
        let mut sent = Vec::new();
        for (role, content) in messages.iter().take(FULL_TRANSCRIPT_MAX_MESSAGES) {
            if used + content.len() > FULL_TRANSCRIPT_MAX_CHARS {
                truncated = true;
                break;
            }
            used += content.len();
            sent.push(json!({
                "role": match role {
                    Role::User => "user",
                    Role::Assistant => "assistant",
                    Role::System => "system",
                    Role::Tool => "tool",
                },
                "content": content,
            }));
        }
        summary["messages"] = Value::Array(sent);
        summary["messages_truncated"] = json!(truncated);
    }
    Some(summary)
}

/// The first line of `text`, trimmed and capped: a summary is a label.
fn one_line(text: &str) -> String {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    let line = line.trim();
    if line.chars().count() <= 120 {
        return line.to_string();
    }
    let cut: String = line.chars().take(119).collect();
    format!("{cut}…")
}

/// `text`, flattened to one line and capped at [`QUOTE_LIMIT`] characters.
fn bounded(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= QUOTE_LIMIT {
        return flat;
    }
    let cut: String = flat.chars().take(QUOTE_LIMIT - 1).collect();
    format!("{cut}…")
}

/// The cloud project every session from this machine is filed under, when one is
/// set.
///
/// `MEMNOTH_PROJECT_ID` wins over the stored choice: an exported variable is how
/// one run — a CI job, a scratch session — attributes itself, while the config
/// file is how a person attributes every run on the machine. Read per call rather
/// than cached: the plane makes the final decision anyway (a project-scoped key
/// supplies its own project when the body is silent).
///
/// A session reported with no project is not lost — it lands in the console's
/// unassigned queue — which is why the absence is `None` here rather than an
/// empty string the plane would have to interpret.
pub(crate) fn project_id(ctx: &AppContext) -> Option<String> {
    env_project_id().or_else(|| {
        ctx.config()
            .project
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    })
}

/// `MEMNOTH_PROJECT_ID`, when it names a project.
pub(crate) fn env_project_id() -> Option<String> {
    std::env::var("MEMNOTH_PROJECT_ID")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// An anonymous, stable identity for this installation.
///
/// Stored once under the local state directory as a random `mn-<uuid>` value.
/// It deliberately never reads `HOSTNAME` or `COMPUTERNAME`: a machine label is
/// personal data, and the plane only needs a stable way to count installs.
/// `MEMNOTH_INSTANCE_ID` remains an explicit operator override.
pub(crate) fn instance_id(ctx: &AppContext) -> String {
    if let Ok(value) = std::env::var("MEMNOTH_INSTANCE_ID") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    instance_id_at(&ctx.home)
}

fn instance_id_at(state_dir: &std::path::Path) -> String {
    static FALLBACK: OnceLock<String> = OnceLock::new();
    let fallback = || {
        FALLBACK
            .get_or_init(|| format!("mn-{}", uuid::Uuid::new_v4().simple()))
            .clone()
    };
    let path = state_dir.join("instance-id");
    let read_existing = || -> std::io::Result<String> {
        let raw = std::fs::read_to_string(&path)?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "instance id is still being initialized",
            ));
        }
        let valid_generated = trimmed.strip_prefix("mn-").is_some_and(|suffix| {
            suffix.len() == 32 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
        });
        if !valid_generated {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid instance id",
            ));
        }
        Ok(trimmed.to_string())
    };
    let wait_for_existing = || -> std::io::Result<String> {
        for _ in 0..1_000 {
            match read_existing() {
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                result => return result,
            }
        }
        read_existing()
    };
    match wait_for_existing() {
        Ok(id) => return id,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return fallback(),
    }
    let Some(parent) = path.parent() else {
        return fallback();
    };
    if std::fs::create_dir_all(parent).is_err() {
        return fallback();
    }
    let id = format!("mn-{}", uuid::Uuid::new_v4().simple());
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut file) => {
            if file.write_all(id.as_bytes()).is_err() || file.sync_all().is_err() {
                return fallback();
            }
            id
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            wait_for_existing().unwrap_or_else(|_| fallback())
        }
        Err(_) => fallback(),
    }
}

/// Whether this machine holds a credential that could report.
///
/// Env first, so an exported key wins, then the stored account key that `/login`
/// writes — the same order every other cloud command uses.
fn signed_in(ctx: &AppContext) -> bool {
    memnoth_auth::account_key_sync().is_some() || ctx.auth_token().is_some()
}

/// A millisecond epoch timestamp as RFC 3339, which is the only shape the plane
/// parses for `started_at` / `ended_at`.
pub(crate) fn rfc3339(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Append one line to `~/.memnoth/report.log`.
///
/// A file rather than stderr: the TUI owns the terminal while this runs, and a
/// line printed under an alternate screen is a line that corrupts the frame it
/// lands on. Nothing here can fail loudly — a log that cannot be written is the
/// end of the attempt, not an error to report.
fn append_log(ctx: Option<&AppContext>, line: &str) {
    let Some(path) = ctx.map(|ctx| ctx.home.join("report.log")) else {
        return;
    };
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return;
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{} {line}", rfc3339(memnoth_session::now_ms()));
    }
}

/// A one-line summary of a reporting run: counts only, never paths, model names
/// or transcript text, so it can be shown anywhere without a privacy gate.
pub fn render_report_summary(sections: usize, warnings: usize) -> String {
    format!("report sections={sections} warnings={warnings}")
}

/// The warnings as the console renders them: one `warning <text>` line per
/// entry, in input order, or a single `no warnings` line when there are none.
///
/// Pure and deterministic: no I/O, no clock, no trimming. Each entry's text is
/// reproduced verbatim, so an empty string stays an empty `warning ` line and a
/// duplicate stays a duplicate rather than being dropped by a set.
pub fn render_report_warnings(warnings: &[String]) -> String {
    if warnings.is_empty() {
        return "no warnings".to_string();
    }
    warnings
        .iter()
        .map(|text| format!("warning {text}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use memnoth_session::TurnReceipt;

    #[test]
    fn local_mcp_daily_counts_aggregates_utc_days_and_skips_outside_window() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let now: i64 = chrono::DateTime::parse_from_rfc3339("2026-12-20T12:00:00Z")
            .unwrap()
            .timestamp_millis();
        let day = 86_400_000_i64;
        let row = |at_ms: i64, client: &str| {
            json!({
                "schema": 2, "call_id": "c", "client": client, "workspace": null,
                "at_ms": at_ms, "tool": "mem_search", "ok": true, "ms": 1
            })
            .to_string()
        };
        let text = [
            row(now - 2 * day, "opencode"),
            row(now - 2 * day, "claude"),
            row(now, "opencode"),
            row(now - 8 * day, "opencode"),
            "not json".to_string(),
        ]
        .join("\n");
        std::fs::write(home.join("mcp-activity.jsonl"), text).unwrap();
        let counts = super::local_mcp_daily_counts(home, now);
        assert_eq!(
            counts,
            vec![("2026-12-18".to_string(), 2), ("2026-12-20".to_string(), 1)]
        );
    }

    #[test]
    fn local_mcp_usage_groups_by_client_server_tool_and_computes_p95() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let now: i64 = chrono::DateTime::parse_from_rfc3339("2026-12-20T12:00:00Z")
            .unwrap()
            .timestamp_millis();
        let row =
            |at_ms: i64, client: &str, tool: &str, ok: bool, ms: u64, server: Option<&str>| {
                json!({
                    "schema": 2, "client": client, "at_ms": at_ms,
                    "server": server, "tool": tool, "ok": ok, "ms": ms
                })
                .to_string()
            };
        let text = [
            row(now - 60_000, "opencode", "mem_search", true, 10, None),
            row(now - 30_000, "opencode", "mem_search", true, 100, None),
            row(now - 20_000, "claude-code", "mem_search", false, 20, None),
            row(
                now - 10_000,
                "memnoth",
                "context7.docs",
                true,
                50,
                Some("context7"),
            ),
        ]
        .join("\n");
        std::fs::write(home.join("mcp-activity.jsonl"), text).unwrap();
        let mut rows =
            super::local_mcp_usage_records(home, Some("project-a".into()), "reporter-a", now);
        rows.sort_by(|left, right| {
            left.client
                .cmp(&right.client)
                .then(left.server.cmp(&right.server))
        });
        assert_eq!(rows.len(), 3);
        let opencode = rows
            .iter()
            .find(|row| row.client == "opencode")
            .expect("opencode bucket");
        assert_eq!(opencode.server, "memnoth");
        assert_eq!(opencode.tool, "mem_search");
        assert_eq!(opencode.calls, 2);
        assert_eq!(opencode.errors, 0);
        assert_eq!(opencode.total_ms, 110);
        assert_eq!(opencode.max_ms, 100);
        assert_eq!(opencode.p95_ms, 100);
        assert_eq!(opencode.day, "2026-12-20");
        assert_eq!(opencode.project.as_deref(), Some("project-a"));
        let claude = rows
            .iter()
            .find(|row| row.client == "claude-code")
            .expect("claude bucket");
        assert_eq!(claude.errors, 1);
        let third_party = rows
            .iter()
            .find(|row| row.server == "context7")
            .expect("third-party bucket");
        assert_eq!(third_party.client, "memnoth");
        assert_eq!(third_party.tool, "docs");
        assert_eq!(third_party.calls, 1);
    }

    /// The row a session becomes: cumulative while it runs, closed when it ends.
    ///
    /// `ended_at` is the field that decides whether the plane ever counts the
    /// session's tokens, so "finished" and "has an end" have to arrive together —
    /// a closed row without one is a session that renders on the page and is
    /// never rolled into usage.
    #[test]
    fn a_session_runs_then_closes_and_only_the_close_has_an_end() {
        let mut session = Session::new("memnoth/auto");
        session.id = "s-test".to_string();
        session.user("fix the login redirect");
        session.account(100, 50);
        session.record_receipt(TurnReceipt {
            at_ms: 1,
            total_tokens: 150,
            prefix_hash: String::new(),
            layer_tokens: [0; 4],
            pieces: 0,
            input_tokens: 100,
            context_window_used: None,
            context_window_model: None,
            context_window_provider: None,
            provider_id: None,
            reasoning_effort: None,
            duration_ms: None,
            provider_requests: None,
            tool_calls: None,
            provider_reasoning_tokens: None,
            provider_cache_read_tokens: None,
            provider_cache_write_tokens: None,
            provider_usage_reported: None,
            provider_input_reported: None,
            provider_output_reported: None,
            output_tokens: 50,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            prompt: String::new(),
            cost_micros: Some(2_000),
            turn_id: Some(1),
        });

        let running = body(
            std::path::Path::new("/w"),
            None,
            SyncPrivacyMode::Balanced,
            None,
            "session",
            &session,
            Event::Updated,
        );
        assert_eq!(running.id, "s-test");
        assert_eq!(running.source.as_deref(), Some("cli"));
        assert_eq!(running.status, "running");
        assert_eq!(running.tokens, 150);
        assert_eq!(running.cost_micros, 2_000);
        assert_eq!(
            running.workspace, "workspace/w",
            "only the final directory component is reported"
        );
        assert!(
            running.ended_at.is_none(),
            "a running session has not ended"
        );
        assert!(running.events.is_some(), "balanced mode reports a summary");

        let closed = body(
            std::path::Path::new("/w"),
            None,
            SyncPrivacyMode::Balanced,
            None,
            "session",
            &session,
            Event::Finished,
        );
        assert_eq!(closed.status, "finished");
        assert!(
            closed.ended_at.is_some(),
            "the close is what rolls up usage"
        );

        // And the one mode that withholds text withholds it here too.
        let quiet = body(
            std::path::Path::new("/w"),
            None,
            SyncPrivacyMode::MetadataOnly,
            None,
            "session",
            &session,
            Event::Finished,
        );
        assert!(quiet.events.is_none());
    }

    fn messages() -> Vec<(Role, String)> {
        vec![
            (Role::User, "fix the login redirect\nit loops".to_string()),
            (Role::Assistant, "the guard compares  hosts".to_string()),
            (Role::Tool, "ok".to_string()),
            (Role::Assistant, "done".to_string()),
        ]
    }

    #[test]
    fn telemetry_workspace_id_is_stable_and_safe_under_first_use_races() {
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let workers: Vec<_> = (0..12)
            .map(|_| {
                let path = root.path().to_path_buf();
                let state = state.path().to_path_buf();
                std::thread::spawn(move || workspace_telemetry_id(&path, &state).unwrap())
            })
            .collect();
        let ids: Vec<String> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert!(ids.iter().all(|id| id == &ids[0]));
        assert!(uuid::Uuid::parse_str(&ids[0]).is_ok());
        assert_eq!(
            workspace_telemetry_id(root.path(), state.path()).unwrap(),
            ids[0]
        );
    }

    #[test]
    fn workspace_label_never_carries_the_absolute_prefix() {
        assert_eq!(
            workspace_label(std::path::Path::new(r"C:\Users\alice\secret-project")),
            "workspace/secret-project"
        );
        assert_eq!(
            workspace_label(std::path::Path::new("/home/alice/secret-project")),
            "workspace/secret-project"
        );
        assert_eq!(
            workspace_label(std::path::Path::new("workspace/secret-project")),
            "workspace/secret-project"
        );
        assert_eq!(workspace_label(std::path::Path::new("/")), "workspace");
        let labelled = workspace_label(std::path::Path::new("/home/alice/secret-project"));
        assert!(!labelled.contains("alice"));
        assert!(!labelled.contains("/home"));
    }

    #[test]
    fn anonymous_instance_id_is_stable_and_never_a_machine_name() {
        let dir = tempfile::tempdir().unwrap();
        let first = instance_id_at(dir.path());
        assert!(first.starts_with("mn-"));
        assert_eq!(first, instance_id_at(dir.path()));
        for host in ["HOSTNAME", "COMPUTERNAME"] {
            if let Ok(value) = std::env::var(host) {
                let value = value.trim();
                if !value.is_empty() {
                    assert_ne!(first, value, "{host} must not become the instance id");
                }
            }
        }
    }

    #[test]
    fn invalid_instance_id_falls_back_without_echoing_the_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("instance-id"), "Alice-Laptop\n").unwrap();
        let id = instance_id_at(dir.path());
        assert!(id.starts_with("mn-"));
        assert!(!id.contains("Alice"));
    }

    #[test]
    fn invalid_telemetry_workspace_id_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let mut local_key = root.path().to_string_lossy().to_string();
        if cfg!(windows) {
            local_key.make_ascii_lowercase();
        }
        let key = format!("{:x}", Sha256::digest(local_key.as_bytes()));
        let path = state.path().join("workspace-telemetry");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join(format!("{key}.id")), "not-a-uuid").unwrap();
        assert_eq!(
            workspace_telemetry_id(root.path(), state.path())
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidData
        );
    }

    /// `metadata-only` is the default mode, and it must not send a single word of
    /// the conversation.
    #[test]
    fn metadata_only_sends_no_text() {
        assert!(transcript(SyncPrivacyMode::MetadataOnly, &messages()).is_none());
    }

    #[test]
    fn only_open_sends_the_conversation_itself() {
        let balanced = transcript(SyncPrivacyMode::Balanced, &messages()).expect("summary");
        assert!(
            balanced.get("messages").is_none(),
            "balanced is a summary, not the transcript"
        );
        let open = transcript(SyncPrivacyMode::Full, &messages()).expect("transcript");
        assert_eq!(open["messages"].as_array().unwrap().len(), 4);
        assert_eq!(open["messages"][0]["role"], "user");
        assert_eq!(open["messages"][1]["content"], "the guard compares  hosts");
        assert_eq!(open["messages_truncated"], false);
    }

    #[test]
    fn open_transcript_is_bounded() {
        let long: Vec<(Role, String)> = (0..(FULL_TRANSCRIPT_MAX_MESSAGES + 1))
            .map(|_| (Role::User, "x".to_string()))
            .collect();
        let open = transcript(SyncPrivacyMode::Full, &long).expect("transcript");
        assert_eq!(
            open["messages"].as_array().unwrap().len(),
            FULL_TRANSCRIPT_MAX_MESSAGES
        );
        assert_eq!(open["messages_truncated"], true);
    }

    /// The summary is the opening ask as a person would recognise it: one line,
    /// with the answer count kept beside it.
    #[test]
    fn the_summary_is_the_first_line_of_the_opening_ask() {
        let summary = transcript(SyncPrivacyMode::Balanced, &messages()).expect("summary");
        assert_eq!(summary["summary"], "fix the login redirect");
        assert_eq!(summary["message_counts"]["user"], 1);
        assert_eq!(summary["message_counts"]["assistant"], 2);
        assert_eq!(summary["message_counts"]["tool_calls"], 1);
        assert_eq!(summary["last_assistant_msg"], "done");
    }

    /// After a rename the session report carries the new file-name id and the
    /// new display name, still marked running with no end time.
    #[test]
    fn a_renamed_session_report_carries_the_new_id_and_name() {
        let mut session = Session::new("memnoth/auto");
        session.id = "chat-3renamcheck".to_string();
        let report = body(
            std::path::Path::new("/home/dev/project"),
            None,
            SyncPrivacyMode::MetadataOnly,
            None,
            "chat-3renamcheck",
            &session,
            Event::Updated,
        );
        assert_eq!(report.id, "chat-3renamcheck");
        assert_eq!(report.name, "chat-3renamcheck");
        assert_eq!(report.status, "running");
        assert!(report.ended_at.is_none());
    }

    /// A session with no turns yet reports no transcript at all, so the console
    /// can say "not reported" instead of drawing empty quotes.
    #[test]
    fn no_messages_means_no_summary() {
        assert!(transcript(SyncPrivacyMode::Full, &[]).is_none());
    }

    /// A very long ask is cut, not sent whole: the row is a label, and the
    /// transcript stays on the machine that ran it.
    #[test]
    fn long_text_is_bounded() {
        let long = "x".repeat(QUOTE_LIMIT * 2);
        let summary = transcript(SyncPrivacyMode::Full, &[(Role::User, long)]).expect("summary");
        assert_eq!(
            summary["first_user_msg"].as_str().unwrap().chars().count(),
            QUOTE_LIMIT
        );
    }

    #[test]
    fn report_summary_renders_exact_counts() {
        assert_eq!(render_report_summary(3, 1), "report sections=3 warnings=1");
        assert_eq!(render_report_summary(0, 0), "report sections=0 warnings=0");
        assert_eq!(
            render_report_summary(12, 0),
            "report sections=12 warnings=0"
        );
        assert_eq!(render_report_summary(0, 7), "report sections=0 warnings=7");
    }

    #[test]
    fn report_summary_is_a_single_line() {
        let line = render_report_summary(usize::MAX, usize::MAX);
        assert!(!line.contains('\n'), "the summary is one line");
        assert!(
            !line.contains('\r'),
            "the summary carries no carriage return"
        );
        assert_eq!(
            line,
            format!("report sections={} warnings={}", usize::MAX, usize::MAX)
        );
    }

    #[test]
    fn render_report_warnings_exact_strings() {
        let cases: &[(&str, &[String], &str)] = &[
            ("empty", &[], "no warnings"),
            ("single", &["a".to_string()], "warning a"),
            (
                "mixed",
                &[
                    "first".to_string(),
                    "second thing".to_string(),
                    "third".to_string(),
                ],
                "warning first\nwarning second thing\nwarning third",
            ),
            (
                "duplicate",
                &["again".to_string(), "again".to_string()],
                "warning again\nwarning again",
            ),
            (
                "unicode is verbatim",
                &["café ☕".to_string(), "日本語".to_string()],
                "warning café ☕\nwarning 日本語",
            ),
            (
                "empty entries are kept verbatim",
                &["".to_string(), "after".to_string(), "".to_string()],
                "warning \nwarning after\nwarning ",
            ),
        ];

        for (name, warnings, expected) in cases {
            assert_eq!(
                render_report_warnings(warnings),
                *expected,
                "case '{name}' rendered differently"
            );
        }
    }
}
