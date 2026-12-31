use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::cli::{
    PrivacyArgs, PrivacyCommand, SyncArgs, SyncLocalConflictsArgs, SyncResolveArgs,
    SyncResolveStrategy, SyncTopArgs, SyncTopCommand,
};
use crate::context::AppContext;
use crate::output::Outcome;
use crate::session::{pending_renames, write_pending_renames};
use memnoth_cloud_client::{
    CloudClient, CloudError, CloudResult, HeartbeatRequest, OkResponse, SessionReport, SyncScope,
};
use memnoth_session::{Header, Message, Role, TurnReceipt, WriteReceipt};

/// Sync queue file name
const SYNC_QUEUE_FILE: &str = "queue.jsonl";
/// Maximum queue size in MB (bounded disk)
const MAX_QUEUE_SIZE_MB: u64 = 100;
/// Maximum queue entries
const MAX_QUEUE_ENTRIES: usize = 10000;
/// Base retry delay in seconds
const BASE_RETRY_DELAY_SECS: u64 = 2;
/// Maximum retry delay in seconds
const MAX_RETRY_DELAY_SECS: u64 = 300;
/// Retries after the initial upload attempt before a failed session is left
/// queued for the next `mn cloud sync` (2s, 4s, 8s: ~14s worst case).
const MAX_SYNC_RETRIES: u32 = 3;
/// A single inline wait never exceeds this; a `Retry-After` above it leaves
/// the session queued instead of keeping the terminal blocked.
const MAX_INLINE_RETRY_DELAY_SECS: u64 = 30;
/// Heartbeat interval in seconds
const HEARTBEAT_INTERVAL_SECS: u64 = 30;

/// A queued sync item
///
/// `item` is the session row the dashboard reads, not an event: the console's
/// Sessions page and its usage charts are both built from `POST /api/v1/sessions`,
/// and an event log the plane stores but no page renders is not a sync.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueuedSyncItem {
    pub id: String,
    pub item: SessionReport,
    pub attempts: u32,
    pub created_at: u64,
    pub last_attempt: Option<u64>,
    pub last_error: Option<String>,
}

/// Sync queue persisted to disk
///
/// Used by both the dashboard session sync (`run_sync`) and the encrypted
/// vault sync (`sync_engine::push`) for retry-with-backoff of failed uploads.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncQueue {
    pub items: VecDeque<QueuedSyncItem>,
    pub total_size_bytes: u64,
    pub created_at: u64,
}

impl Default for SyncQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl SyncQueue {
    pub fn new() -> Self {
        Self {
            items: VecDeque::new(),
            total_size_bytes: 0,
            created_at: now_secs(),
        }
    }

    /// Load queue from disk
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::new());
        }

        let content = fs::read_to_string(path)
            .with_context(|| format!("Failed to read sync queue from {}", path.display()))?;

        if content.trim().is_empty() {
            return Ok(Self::new());
        }

        let mut queue = Self::new();
        for line in content.lines() {
            if let Ok(item) = serde_json::from_str::<QueuedSyncItem>(line) {
                let size = serde_json::to_vec(&item)
                    .map(|v| v.len() as u64)
                    .unwrap_or(0);
                if queue.total_size_bytes + size <= MAX_QUEUE_SIZE_MB * 1024 * 1024
                    && queue.items.len() < MAX_QUEUE_ENTRIES
                {
                    queue.total_size_bytes += size;
                    queue.items.push_back(item);
                }
            }
        }
        Ok(queue)
    }

    /// Save queue to disk
    pub fn save(&self, path: &Path) -> Result<()> {
        let parent = path.parent().context("Queue file has no parent")?;
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create queue directory {}", parent.display()))?;

        let mut content = String::new();
        for item in &self.items {
            content.push_str(&serde_json::to_string(item)?);
            content.push('\n');
        }

        fs::write(path, content)
            .with_context(|| format!("Failed to write sync queue to {}", path.display()))?;
        Ok(())
    }

    /// Add an item to the queue
    pub fn push(&mut self, item: QueuedSyncItem) -> Result<()> {
        let size = serde_json::to_vec(&item)
            .map(|v| v.len() as u64)
            .unwrap_or(0);

        // Evict oldest items if we exceed bounds
        while (self.total_size_bytes + size > MAX_QUEUE_SIZE_MB * 1024 * 1024
            || self.items.len() >= MAX_QUEUE_ENTRIES)
            && !self.items.is_empty()
        {
            if let Some(old) = self.items.pop_front() {
                let old_size = serde_json::to_vec(&old)
                    .map(|v| v.len() as u64)
                    .unwrap_or(0);
                self.total_size_bytes = self.total_size_bytes.saturating_sub(old_size);
            }
        }

        self.total_size_bytes += size;
        self.items.push_back(item);
        Ok(())
    }

    /// Keep at most one pending upload per local session. A failed upload is
    /// already queued for retry; enqueueing the same session on the next sync
    /// should refresh its report instead of creating another retry row.
    fn enqueue_session(&mut self, item: SessionReport) -> Result<()> {
        if let Some(queued) = self
            .items
            .iter_mut()
            .find(|queued| queued.item.id == item.id)
        {
            queued.item = item;
            return Ok(());
        }

        self.push(QueuedSyncItem {
            id: uuid::Uuid::new_v4().to_string(),
            item,
            attempts: 0,
            created_at: now_secs(),
            last_attempt: None,
            last_error: None,
        })
    }

    /// Pop the next item for processing
    pub fn pop(&mut self) -> Option<QueuedSyncItem> {
        self.items.pop_front().inspect(|item| {
            let size = serde_json::to_vec(item)
                .map(|v| v.len() as u64)
                .unwrap_or(0);
            self.total_size_bytes = self.total_size_bytes.saturating_sub(size);
        })
    }

    /// Re-queue an item with incremented attempt count
    pub fn requeue(&mut self, mut item: QueuedSyncItem, error: String) -> Result<()> {
        item.attempts += 1;
        item.last_attempt = Some(now_secs());
        item.last_error = Some(error);
        self.push(item)
    }

    /// Get queue stats
    pub fn stats(&self) -> Value {
        json!({
            "pending_items": self.items.len(),
            "total_size_mb": self.total_size_bytes as f64 / (1024.0 * 1024.0),
            "max_size_mb": MAX_QUEUE_SIZE_MB,
            "max_entries": MAX_QUEUE_ENTRIES,
            "oldest_item_age_secs": self.items.front().map(|i| now_secs().saturating_sub(i.created_at)),
        })
    }
}

/// Get current time in seconds since epoch
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Calculate exponential backoff delay
/// Calculate exponential backoff delay for a given attempt number.
///
/// Public so [`crate::sync_engine`] can use the same backoff schedule as the
/// dashboard session sync queue.
/// Calculate exponential backoff delay for a given attempt number.
///
/// Public so [`crate::sync_engine`] can use the same backoff schedule as the
/// dashboard session sync queue.
pub fn backoff_delay(attempt: u32) -> Duration {
    let delay = BASE_RETRY_DELAY_SECS * (2u64.pow(attempt.min(10)));
    Duration::from_secs(delay.min(MAX_RETRY_DELAY_SECS))
}

/// Render the compact, single-line sync status.
///
/// Pure: the returned text depends only on the two inputs, so every branch can
/// be unit tested without an `AppContext`, a config file or a cloud client.
/// The boolean is lowercased (`true`/`false`) and a missing timestamp reads
/// `never`.
pub fn render_sync_status_text(enabled: bool, last_ms: Option<i64>) -> String {
    format!(
        "sync enabled={enabled} last_ms={}",
        last_ms.map_or_else(|| "never".to_string(), |ms| ms.to_string())
    )
}

/// Get the sync queue directory path
fn sync_queue_dir(ctx: &AppContext) -> PathBuf {
    ctx.home.join("sync_queue")
}

/// Get the sync queue file path
fn sync_queue_path(ctx: &AppContext) -> PathBuf {
    sync_queue_dir(ctx).join(SYNC_QUEUE_FILE)
}

/// Check if privacy gate allows sync
fn check_privacy_gate(ctx: &AppContext) -> Result<bool> {
    let config = ctx.config();
    let sync_config = config.sync.as_ref();
    let privacy_config = config.privacy.as_ref();

    // If privacy mode is strict, require explicit opt-in
    if privacy_config
        .and_then(|p| p.mode.as_deref())
        .map(|m| m == "strict")
        .unwrap_or(false)
    {
        // Check if user has explicitly enabled sync
        let sync_enabled = sync_config.and_then(|s| s.enabled).unwrap_or(false);
        if !sync_enabled {
            return Ok(false);
        }
    }

    // If metadata-only mode, we can still sync but only metadata
    Ok(true)
}

/// Get privacy mode for sync (what data to include)
pub(crate) fn get_sync_privacy_mode(ctx: &AppContext) -> SyncPrivacyMode {
    let config = ctx.config();
    let privacy_config = config.privacy.as_ref();

    match privacy_config.and_then(|p| p.mode.as_deref()) {
        Some("strict") => SyncPrivacyMode::MetadataOnly,
        Some("balanced") => SyncPrivacyMode::Balanced,
        Some("open") => SyncPrivacyMode::Full,
        _ => SyncPrivacyMode::MetadataOnly, // default to metadata-only
    }
}

/// What data to include in sync based on privacy mode
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncPrivacyMode {
    /// Only session metadata (id, name, timestamps, model, token/file counts,
    /// cost, project id, redacted workspace label). No conversation text.
    MetadataOnly,
    /// The metadata plus a bounded transcript summary: the first user line and
    /// the last assistant message, each capped, and message counts. No file
    /// paths touched, no diffs.
    Balanced,
    /// The most permissive setting: the conversation itself, bounded to 200
    /// messages and 200,000 characters. No file contents or diffs.
    Full,
}

/// Collect one session row per local session file, shaped for the dashboard.
///
/// One row per file, keyed by the session's own id: the plane upserts on that
/// id, so syncing the same machine twice updates the rows it already has instead
/// of growing a second copy of every session.
fn collect_session_data(ctx: &AppContext, mode: SyncPrivacyMode) -> Result<Vec<SessionReport>> {
    let sessions_dir = &ctx.sessions_dir;
    let mut items = Vec::new();

    if !sessions_dir.exists() {
        return Ok(items);
    }

    for entry in fs::read_dir(sessions_dir)
        .with_context(|| format!("Failed to read sessions dir {}", sessions_dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();

        if path.extension().and_then(|s| s.to_str()) != Some("jsonl") {
            continue;
        }

        // One damaged session file must not block syncing the healthy ones,
        // and the warning names the file so it can be found and removed.
        let content = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) => {
                eprintln!(
                    "mn cloud sync: skipping unreadable session {}: {error}",
                    path.display()
                );
                continue;
            }
        };
        let mut lines = content.lines();

        // First line is header
        let header: Option<Header> = lines.next().and_then(|l| serde_json::from_str(l).ok());

        let Some(header) = header else {
            continue;
        };

        // Parse the rest as turn receipts, write receipts and messages: tokens
        // and cost come from the first, the count of distinct edited files from
        // the second, and the transcript summary from the third. None of them
        // carries the session identity — that is the header.
        let mut total_tokens = 0u64;
        let mut cost_micros = 0i64;
        let mut files: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut messages: Vec<(Role, String)> = Vec::new();
        let mut last_ms = header.created_ms;

        for line in lines {
            if let Ok(receipt) = serde_json::from_str::<TurnReceipt>(line) {
                total_tokens = total_tokens
                    .saturating_add(receipt.input_tokens)
                    .saturating_add(receipt.output_tokens);
                if let Some(cost) = receipt.cost_micros {
                    cost_micros = cost_micros.saturating_add(cost as i64);
                }
                last_ms = last_ms.max(receipt.at_ms);
            } else if let Ok(write) = serde_json::from_str::<WriteReceipt>(line) {
                files.insert(write.path);
                last_ms = last_ms.max(write.at_ms);
            } else if let Ok(message) = serde_json::from_str::<Message>(line) {
                messages.push((message.role, message.content));
                last_ms = last_ms.max(message.at_ms);
            }
        }

        // The privacy filter is one decision, in one place: the transcript is
        // what a mode withholds, and `metadata-only` withholds all of it.
        let events = crate::report::transcript(mode, &messages);

        items.push(SessionReport {
            id: header.id,
            source: Some("cli".to_string()),
            name: path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default()
                .to_string(),
            repo: String::new(),
            branch: String::new(),
            model: header.model,
            // A file on disk is a conversation that has stopped writing, which
            // is what the plane needs to roll it into usage.
            status: "finished".to_string(),
            tokens: total_tokens as i64,
            files: files.len() as i64,
            cost_micros,
            workspace: crate::report::workspace_label(&ctx.root),
            // Keep the project that was bound when the session started. The
            // active project may have changed since this file was written.
            project_id: header.project_id,
            control_url: None,
            events,
            started_at: Some(crate::report::rfc3339(header.created_ms)),
            ended_at: Some(crate::report::rfc3339(last_ms)),
        });
    }

    Ok(items)
}

/// Keep only the session reports that differ from the last watch pass, keyed
/// by session id. After the server accepts a report, an unchanged session is
/// not uploaded again until its report changes.
fn changed_sessions(
    known: &mut std::collections::HashMap<String, String>,
    items: Vec<SessionReport>,
) -> Vec<SessionReport> {
    items
        .into_iter()
        .filter(|item| {
            let fingerprint = serde_json::to_string(item).unwrap_or_default();
            let previous = known.insert(item.id.clone(), fingerprint.clone());
            previous.as_deref() != Some(fingerprint.as_str())
        })
        .collect()
}

/// Whether an upload error is worth retrying inline. Network failures are
/// treated like 5xx: a fresh connection on the next attempt may succeed.
fn is_retryable_sync_error(error: &CloudError) -> bool {
    error.is_retryable() || matches!(error, CloudError::NetworkError(_))
}

/// Delay before the next inline retry. Uses the queue's exponential schedule
/// (2s, 4s, 8s) and honors `Retry-After` when present. `None` means the server
/// asked for a wait too long to hold the terminal; the item stays queued.
fn retry_delay(local_retry: u32, error: &CloudError) -> Option<Duration> {
    if let Some(secs) = error.retry_after_secs()
        && secs > MAX_INLINE_RETRY_DELAY_SECS
    {
        return None;
    }
    let backoff = backoff_delay(local_retry);
    let delay = match error.retry_after_secs() {
        Some(secs) => backoff.max(Duration::from_secs(secs)),
        None => backoff,
    };
    Some(delay.min(Duration::from_secs(MAX_INLINE_RETRY_DELAY_SECS)))
}

/// Process the sync queue once, with bounded exponential-backoff retries for
/// retryable upload errors.
///
/// A failed item is never popped-and-requeued in a tight loop: each retryable
/// failure waits via [`retry_delay`], and after [`MAX_SYNC_RETRIES`] (or a
/// non-retryable error) the item is left queued with its updated attempt
/// history and the invocation stops so the command returns.
fn process_queue(ctx: &AppContext, client: &CloudClient, dry_run: bool) -> Result<SyncResult> {
    let queue_path = sync_queue_path(ctx);
    let mut queue = SyncQueue::load(&queue_path)?;
    let mut record = |request: &SessionReport| client.record_session(request);
    let mut sleep_fn = |delay: Duration| sleep(delay);
    let mut log = |line: &str| eprintln!("{line}");
    process_queue_with(
        &mut queue,
        &queue_path,
        dry_run,
        MAX_SYNC_RETRIES,
        &mut record,
        &mut sleep_fn,
        &mut log,
    )
}

/// Replay local session renames on the control plane before uploading the
/// session rows they produced.
///
/// The CLI's local session id is the file name, so a rename changes the row id
/// on the dashboard. The TUI reporter moves it immediately; this drains the
/// local journal left by a rename that happened offline, before sign-in, or
/// while the reporter was unavailable. A row that is already gone (`404`) needs
/// no move — the follow-up report opens the new id — while a transport or server
/// failure keeps the entry for the next sync.
fn flush_pending_renames_with(
    sessions_dir: &Path,
    dry_run: bool,
    rename: &mut dyn FnMut(&str, &str) -> CloudResult<OkResponse>,
    log: &mut dyn FnMut(&str),
) -> usize {
    let pending = pending_renames(sessions_dir);
    if pending.is_empty() {
        return 0;
    }
    if dry_run {
        return pending.len();
    }
    let mut remaining = Vec::new();
    let mut applied = 0usize;
    for (from, to) in pending {
        match rename(&from, &to) {
            Ok(response) if response.ok => applied += 1,
            Ok(_) => {
                log(&format!(
                    "session rename {from} -> {to} was not confirmed; keeping it for retry"
                ));
                remaining.push((from, to));
            }
            Err(CloudError::NotFound(_)) => applied += 1,
            Err(error) => {
                log(&format!(
                    "session rename {from} -> {to} failed: {error}; keeping it for retry"
                ));
                remaining.push((from, to));
            }
        }
    }
    if let Err(error) = write_pending_renames(sessions_dir, &remaining) {
        log(&format!(
            "cannot update the pending session-rename journal: {error}"
        ));
    }
    applied
}

fn flush_pending_renames(ctx: &AppContext, client: &CloudClient) -> usize {
    let mut rename = |from: &str, to: &str| client.rename_session(from, to, to);
    let mut log = |line: &str| eprintln!("mn cloud sync: {line}");
    flush_pending_renames_with(&ctx.sessions_dir, false, &mut rename, &mut log)
}

fn process_queue_with(
    queue: &mut SyncQueue,
    queue_path: &Path,
    dry_run: bool,
    max_retries: u32,
    record: &mut dyn FnMut(&SessionReport) -> CloudResult<OkResponse>,
    sleep_fn: &mut dyn FnMut(Duration),
    log: &mut dyn FnMut(&str),
) -> Result<SyncResult> {
    let mut result = SyncResult::default();
    let mut stop = false;

    while !stop {
        let Some(mut item) = queue.pop() else {
            break;
        };

        if dry_run {
            result.processed += 1;
            result.succeeded += 1;
            continue;
        }

        let mut local_retry = 0u32;
        loop {
            match record(&item.item) {
                Ok(response) if response.ok => {
                    result.processed += 1;
                    result.succeeded += 1;
                    queue.save(queue_path)?;
                    break;
                }
                Ok(_) => {
                    let message = "the plane did not confirm the session".to_string();
                    item.attempts = item.attempts.saturating_add(1);
                    item.last_attempt = Some(now_secs());
                    item.last_error = Some(message.clone());
                    result.processed += 1;
                    result.failed += 1;
                    result
                        .errors
                        .push(format!("session {}: {message}", item.item.id));
                    queue.push(item)?;
                    queue.save(queue_path)?;
                    // Stop this invocation: re-popping the same queued item
                    // would recreate the old tight retry loop.
                    stop = true;
                    break;
                }
                Err(error) => {
                    let retryable = is_retryable_sync_error(&error);
                    item.attempts = item.attempts.saturating_add(1);
                    item.last_attempt = Some(now_secs());
                    item.last_error = Some(error.to_string());

                    if retryable
                        && local_retry < max_retries
                        && let Some(delay) = retry_delay(local_retry, &error)
                    {
                        log(&format!(
                            "mn cloud sync: session {} upload failed ({}); retrying in {}s (attempt {}/{})",
                            item.item.id,
                            error,
                            delay.as_secs(),
                            local_retry + 1,
                            max_retries
                        ));
                        result.retries += 1;
                        sleep_fn(delay);
                        local_retry += 1;
                        continue;
                    }

                    result.processed += 1;
                    result.failed += 1;
                    result
                        .errors
                        .push(format!("session {}: sync failed: {error}", item.item.id));
                    queue.push(item)?;
                    queue.save(queue_path)?;
                    // Leave the remaining items queued for a later invocation
                    // rather than re-popping this item or repeating the waits
                    // per item.
                    stop = true;
                    break;
                }
            }
        }
    }

    Ok(result)
}

/// Result of a sync operation
#[derive(Debug, Default)]
struct SyncResult {
    processed: usize,
    succeeded: usize,
    failed: usize,
    retries: u32,
    errors: Vec<String>,
}

/// Tell the plane this machine is alive.
///
/// This used to `GET /api/v1/me` and call it a heartbeat, which told the plane
/// nothing it did not already know from the credential: `/api/v1/status` counts
/// *instances*, and an instance exists because `POST /api/v1/instances/heartbeat`
/// upserted one. A machine that only signed in therefore never appeared.
fn send_heartbeat(ctx: &AppContext, client: &CloudClient) -> Result<()> {
    client
        .heartbeat(&HeartbeatRequest {
            instance_id: crate::report::instance_id(ctx),
            surface: "cli".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            sessions_live: 0,
        })
        .map(|_| ())
        .map_err(|error| anyhow::anyhow!("{error}"))
}

/// Run the encrypted-sync surface. The dashboard session sync stays in
/// [`run_sync`], which `mn cloud sync` still uses.
pub fn run_sync_top(ctx: &AppContext, args: &SyncTopArgs) -> Result<Outcome> {
    match &args.action {
        SyncTopCommand::Status(args) => {
            let scope = resolve_sync_scope(&args.scope)?;
            sync_status(ctx, &scope, args.deep)
        }
        SyncTopCommand::Doctor(args) => {
            let scope = resolve_sync_scope(&args.scope)?;
            sync_doctor(ctx, &scope)
        }
        SyncTopCommand::Now(args) => {
            let scope = resolve_sync_scope(&args.scope)?;
            sync_now(ctx, args.phrase.as_deref(), &scope)
        }
        SyncTopCommand::Pause(_) => sync_pause(ctx),
        SyncTopCommand::Restore(args) => {
            let scope = resolve_sync_scope(&args.scope)?;
            sync_restore(ctx, args.phrase.as_deref(), args.force, &scope)
        }
        SyncTopCommand::Conflicts(args) => {
            let scope = resolve_sync_scope(&args.scope)?;
            sync_local_conflicts(ctx, &scope, args)
        }
        SyncTopCommand::Resolve(args) => {
            let scope = resolve_sync_scope(&args.scope)?;
            sync_resolve(ctx, &scope, args)
        }
    }
}

/// Resolve mutually exclusive `--project` / `--team` encrypted-sync scope.
/// Both omitted keeps the legacy org-wide snapshot.
fn resolve_sync_scope(scope: &crate::cli::SyncScopeArgs) -> Result<SyncScope> {
    SyncScope::from_parts(scope.project.as_deref(), scope.team.as_deref())
        .map_err(|error| anyhow::anyhow!("{error}"))
}

fn sync_phrase(flag: Option<&str>) -> Result<String> {
    flag.map(str::to_string)
        .or_else(|| std::env::var("MEMNOTH_SYNC_PHRASE").ok())
        .filter(|phrase| !phrase.trim().is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "a recovery phrase is required: pass --phrase or set MEMNOTH_SYNC_PHRASE"
            )
        })
}

fn sync_identity(ctx: &AppContext) -> Result<(CloudClient, String)> {
    let client = get_cloud_client(ctx)?;
    let org = client.org().context("failed to read the organization")?;
    if org.slug.trim().is_empty() {
        anyhow::bail!("this credential is not bound to an organization");
    }
    Ok((client, org.slug))
}

fn sync_manifest_inputs(ctx: &AppContext) -> crate::sync::sync_manifest::ScanInputs {
    crate::sync::sync_manifest::ScanInputs {
        home: ctx.home.clone(),
        workspace: Some(ctx.root.clone()),
        vault: Some(ctx.vault_path.clone()),
        graph: Some(ctx.graph_path.clone()),
    }
}

fn offline_store_path(paths: &crate::sync_engine::SyncPaths) -> std::path::PathBuf {
    paths.dir.join("v2")
}

fn open_offline_store(
    ctx: &AppContext,
    scope: &SyncScope,
) -> Result<crate::sync::sync_manifest::Store> {
    let paths = crate::sync_engine::SyncPaths::from_context_scoped(ctx, scope)?;
    let device = crate::report::instance_id(ctx);
    crate::sync::sync_manifest::Store::open(offline_store_path(&paths), device)
}

fn refresh_offline_profile(
    ctx: &AppContext,
    paths: &crate::sync_engine::SyncPaths,
    now: u64,
) -> Option<crate::sync::sync_manifest::ScanSummary> {
    let device = crate::report::instance_id(ctx);
    let mut store =
        crate::sync::sync_manifest::Store::open(offline_store_path(paths), device).ok()?;
    let summary = store.refresh_from_scan(&sync_manifest_inputs(ctx), now);
    let _ = store.write_profile(now);
    Some(summary)
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn sync_doctor(ctx: &AppContext, scope: &SyncScope) -> Result<Outcome> {
    let status = sync_status(ctx, scope, true)?;
    let text = format!("sync doctor\n{}", status.text);
    Ok(Outcome::new("sync.doctor", text, status.data))
}

fn sync_local_conflicts(
    ctx: &AppContext,
    scope: &SyncScope,
    args: &SyncLocalConflictsArgs,
) -> Result<Outcome> {
    let store = open_offline_store(ctx, scope)?;
    let mut conflicts: Vec<&crate::sync::sync_manifest::ConflictRecord> = store
        .conflicts()
        .iter()
        .filter(|conflict| {
            args.all || conflict.status == crate::sync::sync_manifest::ConflictStatus::Pending
        })
        .collect();
    conflicts.sort_by(|left, right| left.id.cmp(&right.id));
    let pending = store.pending_conflicts();
    let rows: Vec<serde_json::Value> = conflicts
        .iter()
        .map(|conflict| {
            json!({
                "id": conflict.id,
                "kind": conflict.kind.as_str(),
                "status": conflict.status,
                "base_revision": conflict.base_revision,
                "local_revision": conflict.local.revision,
                "remote_revision": conflict.remote.revision,
                "local_version": conflict.local.version,
                "remote_version": conflict.remote.version,
                "detected_at": conflict.detected_at,
                "resolution": conflict.resolution,
            })
        })
        .collect();
    let mut lines = Vec::new();
    lines.push(format!(
        "conflicts pending={} shown={} scope={}",
        pending,
        rows.len(),
        scope.label()
    ));
    for conflict in &conflicts {
        lines.push(format!(
            "  {} kind={} status={:?} local={} remote={} run `mn sync resolve --id {} --strategy local|remote|keep-both`",
            conflict.id,
            conflict.kind.as_str(),
            conflict.status,
            &conflict.local.revision[..conflict.local.revision.len().min(12)],
            &conflict.remote.revision[..conflict.remote.revision.len().min(12)],
            conflict.id,
        ));
    }
    let text = lines.join("\n");
    Ok(Outcome::new(
        "sync.conflicts",
        text,
        json!({
            "scope": scope.kind(),
            "scope_id": scope.id(),
            "scope_label": scope.label(),
            "pending": pending,
            "resolved": store
                .conflicts()
                .iter()
                .filter(|conflict| conflict.status == crate::sync::sync_manifest::ConflictStatus::Resolved)
                .count(),
            "conflicts": rows,
        }),
    ))
}

fn sync_resolve(ctx: &AppContext, scope: &SyncScope, args: &SyncResolveArgs) -> Result<Outcome> {
    let mut store = open_offline_store(ctx, scope)?;
    let strategy = match args.strategy {
        SyncResolveStrategy::Local => crate::sync::sync_manifest::ResolutionStrategy::Local,
        SyncResolveStrategy::Remote => crate::sync::sync_manifest::ResolutionStrategy::Remote,
        SyncResolveStrategy::KeepBoth => crate::sync::sync_manifest::ResolutionStrategy::KeepBoth,
    };
    let now = now_unix_secs();
    let outcomes = if args.all {
        store.resolve_all(strategy, now)?
    } else {
        let id = args
            .id
            .as_deref()
            .context("pass --id <artifact-id> or --all to resolve conflicts")?;
        match store.resolve_conflict(id, strategy, now)? {
            Some(outcome) => vec![outcome],
            None => anyhow::bail!("no pending sync conflict for `{id}`"),
        }
    };
    let pending = store.pending_conflicts();
    let text = if outcomes.is_empty() {
        "no pending conflicts to resolve".to_string()
    } else {
        format!(
            "resolved {} conflict(s) with strategy {} ({} pending)",
            outcomes.len(),
            strategy.as_str(),
            pending
        )
    };
    Ok(Outcome::new(
        "sync.resolve",
        text,
        json!({
            "scope": scope.kind(),
            "scope_id": scope.id(),
            "scope_label": scope.label(),
            "strategy": strategy.as_str(),
            "resolved": outcomes.len(),
            "conflicts_pending": pending,
            "outcomes": outcomes,
        }),
    ))
}

fn sync_status(ctx: &AppContext, scope: &SyncScope, deep: bool) -> Result<Outcome> {
    let paths = crate::sync_engine::SyncPaths::from_context_scoped(ctx, scope)?;
    let state = crate::sync_engine::SyncState::load(&paths)?;
    let offline_store = open_offline_store(ctx, scope)?;
    let offline_summary = offline_store.summary();
    let live_scan = if deep {
        Some(crate::sync::sync_manifest::scan_sources(
            &sync_manifest_inputs(ctx),
        ))
    } else {
        None
    };
    let mut skipped = offline_summary.skipped.clone();
    if let Some(scan) = &live_scan {
        skipped = scan.skipped.clone();
        skipped.sort();
        skipped.dedup();
    }
    skipped.extend(offline_store.load_warnings().iter().cloned());
    let coverage = live_scan
        .as_ref()
        .map(|scan| scan.coverage.clone())
        .or_else(|| offline_summary.coverage.clone());
    let enabled = ctx
        .config()
        .sync
        .as_ref()
        .and_then(|sync| sync.enabled)
        .unwrap_or(false);
    // Project graph sync is a separate project-scoped route, not part of the
    // org/project/team encrypted vault snapshot namespace. Keep its local
    // status only for the legacy org-scoped sync surface.
    let project_graph = if scope.is_org() {
        crate::report::project_id(ctx)
            .map(|project| crate::project_graph_sync::local_status(ctx, &project))
            .transpose()?
    } else {
        None
    };
    let graph_line = match &project_graph {
        Some(graph) => {
            let last_sync = graph
                .last_synced_at_unix_secs
                .and_then(|seconds| {
                    chrono::DateTime::<chrono::Utc>::from_timestamp(seconds as i64, 0)
                })
                .map(|time| time.to_rfc3339())
                .unwrap_or_else(|| "unknown".into());
            format!(
                "\n  graph       project {} · v{} · symbols {} · stale {} · local {} B · encrypted {} B · last {} · pending {} (local cursor; run `mn sync now` to check Cloud)",
                graph.project_id,
                graph.last_synced_version,
                graph
                    .graph_symbols
                    .map_or_else(|| "unknown".into(), |value| value.to_string()),
                graph
                    .stale_files
                    .map_or_else(|| "unknown".into(), |value| value.to_string()),
                graph
                    .local_graph_bytes
                    .map_or_else(|| "unknown".into(), |value| value.to_string()),
                graph
                    .last_synced_ciphertext_bytes
                    .map_or_else(|| "unknown".into(), |value| value.to_string()),
                last_sync,
                if graph.encrypted_upload_pending {
                    "yes"
                } else {
                    "no"
                },
            )
        }
        None if scope.is_org() => "\n  graph       no cloud project selected".to_string(),
        None => String::new(),
    };
    let scope_line = if scope.is_org() && !deep {
        String::new()
    } else {
        format!("\n  scope       {}", scope.label())
    };
    let last_sync = offline_summary
        .last_sync_at
        .and_then(|seconds| chrono::DateTime::<chrono::Utc>::from_timestamp(seconds as i64, 0))
        .map(|time| time.to_rfc3339())
        .unwrap_or_else(|| "never".to_string());
    let coverage_text = coverage.as_ref().map_or_else(
        || "none".to_string(),
        |coverage| {
            format!(
                "total={} vault={} graph={} plan={} goal={} session={} checkpoint={}",
                coverage.total,
                coverage.vault,
                coverage.graph,
                coverage.plan,
                coverage.goal,
                coverage.session,
                coverage.checkpoint,
            )
        },
    );
    let skipped_lines = if skipped.is_empty() {
        String::new()
    } else {
        let mut rendered = String::new();
        for file in skipped.iter().take(10) {
            rendered.push_str(&format!(
                "\n    {} {}: {}",
                file.kind, file.path, file.reason
            ));
        }
        rendered
    };
    let pending_ids: Vec<String> = offline_store
        .conflicts()
        .iter()
        .filter(|conflict| conflict.status == crate::sync::sync_manifest::ConflictStatus::Pending)
        .map(|conflict| conflict.id.clone())
        .collect();
    let conflict_detail = if deep && !pending_ids.is_empty() {
        format!("\n    pending ids: {}", pending_ids.join(", "))
    } else {
        String::new()
    };
    let offline_lines = format!(
        "\n  last sync   {}\n  tombstones  {}\n  conflicts   {} pending / {} resolved{}\n  skipped     {} malformed file(s){}\n  coverage    {}",
        last_sync,
        offline_summary.tombstones,
        offline_summary.conflicts_pending,
        offline_summary.conflicts_resolved,
        conflict_detail,
        skipped.len(),
        skipped_lines,
        coverage_text,
    );
    let deep_line = if deep {
        format!(
            "\n  artifacts   {} · unified profile generation {} · manifest {}",
            offline_summary.artifacts,
            offline_summary.generation,
            offline_summary
                .last_manifest_hash
                .as_deref()
                .unwrap_or("none"),
        )
    } else {
        String::new()
    };
    let text = format!(
        "sync {}\n  generation  {}\n  manifest    {}\n  vault hash  {}\n  pending     {}{}{}{}{}",
        if enabled { "enabled" } else { "paused" },
        state.generation,
        state.manifest_hash.as_deref().unwrap_or("none"),
        state.vault_hash.as_deref().unwrap_or("none"),
        if state.pending.is_some() { "yes" } else { "no" },
        scope_line,
        offline_lines,
        deep_line,
        graph_line,
    );
    Ok(Outcome::new(
        "sync.status",
        text,
        json!({
            "enabled": enabled,
            "org": state.org,
            "device": state.device,
            "scope": scope.kind(),
            "scope_id": scope.id(),
            "scope_label": scope.label(),
            "generation": state.generation,
            "manifest_hash": state.manifest_hash,
            "vault_hash": state.vault_hash,
            "object_hash": state.object_hash,
            "pending": state.pending.is_some(),
            "last_sync_at": offline_summary.last_sync_at,
            "tombstones": offline_summary.tombstones,
            "conflicts_pending": offline_summary.conflicts_pending,
            "conflicts_resolved": offline_summary.conflicts_resolved,
            "pending_conflict_ids": pending_ids,
            "offline_artifacts": offline_summary.artifacts,
            "malformed_skipped": skipped.len(),
            "skipped_files": skipped,
            "deep": deep,
            "coverage": coverage,
            "project_graph": project_graph,
        }),
    ))
}

fn sync_pause(ctx: &AppContext) -> Result<Outcome> {
    let mut config = ctx.config_mut();
    let mut sync = config.sync.take().unwrap_or_default();
    sync.enabled = Some(false);
    config.sync = Some(sync);
    config.save(&ctx.config_path)?;
    Ok(Outcome::new(
        "sync.pause",
        "sync paused; `mn sync now` still runs when asked".to_string(),
        json!({ "enabled": false }),
    ))
}

fn sync_now(ctx: &AppContext, phrase: Option<&str>, scope: &SyncScope) -> Result<Outcome> {
    let paths = crate::sync_engine::SyncPaths::from_context_scoped(ctx, scope)?;
    let phrase = phrase
        .map(str::to_string)
        .or_else(|| std::env::var("MEMNOTH_SYNC_PHRASE").ok())
        .filter(|value| !value.trim().is_empty());
    let (client, org) = sync_identity(ctx)?;
    let device = crate::report::instance_id(ctx);
    let bound_project_id = crate::report::project_id(ctx);
    // Refresh the unified local profile first (local-only; no network) so the
    // manifest/pending/tombstone state reflects local deletions before pull/push.
    let offline_profile = refresh_offline_profile(ctx, &paths, now_unix_secs());

    // The console-visible plaintext belief projection sync is explicit and does
    // not need the encrypted-sync recovery phrase. Run it on every `sync now`,
    // including on a machine that has not set up the encrypted vault snapshot.
    // This is distinct from the encrypted project/team snapshot below
    // (`mn vault sync --project/--team` is the explicit plaintext route).
    let vault_sync =
        crate::vault::sync_cloud_with_client(ctx, &client, bound_project_id.as_deref()).map_err(
            |error| {
                let fix = error
                    .fix
                    .as_deref()
                    .map(|fix| format!(" ({fix})"))
                    .unwrap_or_default();
                anyhow::anyhow!("vault console sync failed: {}{fix}", error.message)
            },
        )?;
    let vault_org_slug = vault_sync.data["org_slug"].clone();
    let vault_org_name = vault_sync.data["org_name"].clone();
    let vault_scope = vault_sync.data["scope"].clone();
    let vault_hint = vault_sync.data["hint"].clone();

    let encrypted = if let Some(phrase) = phrase.as_deref() {
        // Pull first: on a second machine the remote manifest is newer than the
        // local cursor, and pushing first would offer an empty or stale vault. A
        // local edit is merged additively, never overwritten without `restore --force`.
        let pulled = crate::sync_engine::pull(&paths, &client, phrase, &org, false)?;
        let pushed = crate::sync_engine::push(&paths, &client, phrase, &org, &device)?;
        // Project graph sync keeps its own project-scoped route and local
        // cursor; it remains part of the legacy org-wide `sync now` only.
        let project_graph = if scope.is_org() {
            bound_project_id
                .as_deref()
                .map(|project| {
                    crate::project_graph_sync::sync_project(ctx, &client, phrase, &org, project)
                })
                .transpose()?
        } else {
            None
        };
        Some((pulled, pushed, project_graph))
    } else {
        None
    };

    let scope_fields = || {
        json!({
            "scope": scope.kind(),
            "scope_id": scope.id(),
            "scope_label": scope.label(),
        })
    };
    let (text, data) = if let Some((pulled, pushed, project_graph)) = encrypted {
        let header = if scope.is_org() {
            "sync complete".to_string()
        } else {
            format!("sync complete (scope: {})", scope.label())
        };
        let graph_note = if !scope.is_org() {
            String::new()
        } else {
            project_graph
                .as_ref()
                .map(|graph| {
                    format!(
                        "; graph for project {} {} v{}",
                        bound_project_id.as_deref().unwrap_or("?"),
                        graph.note,
                        graph.version
                    )
                })
                .unwrap_or_else(|| {
                    if bound_project_id.is_some() {
                        String::new()
                    } else {
                        "; no project bound (mn projects use <id>), graph sync skipped".to_string()
                    }
                })
        };
        let mut data = json!({
            "project_id": bound_project_id,
            "org_slug": vault_org_slug,
            "org_name": vault_org_name,
            "vault_scope": vault_scope,
            "vault_hint": vault_hint,
            "pulled": pulled.changed,
            "merged_events": pulled.merged_events,
            "conflicts": pulled.conflicts,
            "pushed": pushed.changed,
            "generation": pushed.generation,
            "manifest_hash": pushed.manifest_hash,
            "object_hash": pushed.object_hash,
            "bytes_uploaded": pushed.bytes_uploaded,
            "project_graph": project_graph.as_ref().map(|graph| json!({
                "changed": graph.changed,
                "version": graph.version,
                "bytes": graph.bytes,
                "note": graph.note,
            })),
            "vault_sync": vault_sync.data,
            "offline_profile": offline_profile,
        });
        if let Some(object) = data.as_object_mut()
            && let Some(fields) = scope_fields().as_object()
        {
            object.extend(fields.clone());
        }
        (
            format!(
                "{header}: pulled generation {} ({} merged, {} conflicts), pushed generation {}{}; {}",
                pulled.generation,
                pulled.merged_events,
                pulled.conflicts,
                pushed.generation,
                graph_note,
                vault_sync_text(&vault_sync.data)
            ),
            data,
        )
    } else {
        let header = if scope.is_org() {
            "sync complete".to_string()
        } else {
            format!("sync complete (scope: {})", scope.label())
        };
        let mut data = json!({
            "project_id": bound_project_id,
            "org_slug": vault_org_slug,
            "org_name": vault_org_name,
            "vault_scope": vault_scope,
            "vault_hint": vault_hint,
            "pulled": false,
            "merged_events": 0,
            "conflicts": 0,
            "pushed": false,
            "generation": 0,
            "manifest_hash": null,
            "object_hash": null,
            "bytes_uploaded": 0,
            "project_graph": null,
            "encrypted_sync": "skipped: no recovery phrase or MEMNOTH_SYNC_PHRASE",
            "vault_sync": vault_sync.data,
            "offline_profile": offline_profile,
        });
        if let Some(object) = data.as_object_mut()
            && let Some(fields) = scope_fields().as_object()
        {
            object.extend(fields.clone());
        }
        (
            format!(
                "{header}: encrypted vault sync skipped (no recovery phrase); {}",
                vault_sync_text(&vault_sync.data)
            ),
            data,
        )
    };
    Ok(Outcome::new("sync.now", text, data))
}

fn vault_sync_text(data: &serde_json::Value) -> String {
    let org = match (
        data["org_slug"].as_str(),
        data["org_name"]
            .as_str()
            .filter(|name| !name.trim().is_empty()),
    ) {
        (Some(slug), Some(name)) if name != slug => format!("{name} ({slug})"),
        (Some(slug), _) => slug.to_string(),
        _ => "unknown".to_string(),
    };
    let scope = match (
        data["scope"].as_str().unwrap_or("org"),
        data["project_id"].as_str(),
        data["team_id"].as_str(),
    ) {
        ("team", _, Some(team)) => format!("team {team}"),
        ("project", Some(project), _) => format!("project {project}"),
        _ => "org-wide".to_string(),
    };
    let mut text = format!(
        "vault beliefs pushed={} already_present={} pulled={} org={} scope={}",
        data["pushed"].as_u64().unwrap_or(0),
        data["duplicates"].as_u64().unwrap_or(0),
        data["pull_applied"].as_u64().unwrap_or(0),
        org,
        scope,
    );
    if let Some(hint) = data["hint"].as_str() {
        text.push_str(&format!("; hint: {hint}"));
    }
    text
}

fn sync_restore(
    ctx: &AppContext,
    phrase: Option<&str>,
    force: bool,
    scope: &SyncScope,
) -> Result<Outcome> {
    let phrase = sync_phrase(phrase)?;
    let paths = crate::sync_engine::SyncPaths::from_context_scoped(ctx, scope)?;
    let (client, org) = sync_identity(ctx)?;
    let pulled = crate::sync_engine::pull(&paths, &client, &phrase, &org, force)?;
    let offline_profile = refresh_offline_profile(ctx, &paths, now_unix_secs());
    let bound_project_id = crate::report::project_id(ctx);
    let project_graph = if scope.is_org() {
        bound_project_id
            .as_deref()
            .map(|project| {
                crate::project_graph_sync::restore_project(ctx, &client, &phrase, &org, project)
            })
            .transpose()?
    } else {
        None
    };
    let text = if scope.is_org() {
        if pulled.changed {
            format!("restored generation {} into the vault", pulled.generation)
        } else {
            "already at the newest generation".to_string()
        }
    } else if pulled.changed {
        format!(
            "restored generation {} into the vault (scope: {})",
            pulled.generation,
            scope.label()
        )
    } else {
        format!(
            "already at the newest generation (scope: {})",
            scope.label()
        )
    };
    Ok(Outcome::new(
        "sync.restore",
        text,
        json!({
            "project_id": bound_project_id,
            "scope": scope.kind(),
            "scope_id": scope.id(),
            "scope_label": scope.label(),
            "changed": pulled.changed,
            "generation": pulled.generation,
            "bytes_written": pulled.bytes_written,
            "merged_events": pulled.merged_events,
            "conflicts": pulled.conflicts,
            "offline_profile": offline_profile,
            "project_graph": project_graph.as_ref().map(|graph| json!({
                "changed": graph.changed,
                "version": graph.version,
                "bytes": graph.bytes,
                "note": graph.note,
            })),
        }),
    ))
}

/// Run sync command (enhanced)
pub fn run_sync(ctx: &AppContext, args: &SyncArgs) -> Result<Outcome> {
    // Check privacy gate
    let can_sync = check_privacy_gate(ctx)?;
    if !can_sync {
        return Ok(Outcome::new(
            "sync.blocked",
            "Sync is blocked by privacy settings. Run `mn privacy` to configure.",
            json!({ "blocked": true, "reason": "privacy_gate" }),
        ));
    }

    let client = get_cloud_client(ctx)?;
    let mode = get_sync_privacy_mode(ctx);
    let queue_path = sync_queue_path(ctx);

    if args.watch {
        return run_watch_mode(ctx, client, mode, &queue_path, args.dry_run);
    }

    if args.dry_run {
        // A dry run reports what it *would* send and sends nothing: the old one
        // posted the batch with a `dry_run` flag the plane's ingest route has
        // never had, so "dry" meant "real write that answered 400".
        let items = collect_session_data(ctx, mode)?;

        return Ok(Outcome::new(
            "sync.dry_run",
            format!("Dry run: {} sessions would be synced", items.len()),
            json!({
                "items_count": items.len(),
                "sessions": items
                    .iter()
                    .map(|item| json!({
                        "id": item.id,
                        "model": item.model,
                        "tokens": item.tokens,
                        "files": item.files,
                        "cost_micros": item.cost_micros,
                    }))
                    .collect::<Vec<_>>(),
                "privacy_mode": format!("{:?}", mode),
            }),
        ));
    }

    // Move any cloud rows a rename moved locally before the new ids are sent.
    flush_pending_renames(ctx, &client);

    // Collect new session data and add to queue
    let new_items = collect_session_data(ctx, mode)?;
    let mut queue = SyncQueue::load(&queue_path)?;

    for item in new_items {
        queue.enqueue_session(item)?;
    }

    queue.save(&queue_path)?;

    // Process queue
    let result = process_queue(ctx, &client, false)?;
    let local_mcp_days = crate::report::sync_local_mcp(ctx);
    // Reloaded rather than reported from the snapshot taken before processing:
    // that snapshot says one item is pending after the run that queued and sent
    // it, which reads as a sync that did nothing.
    let queue_stats = SyncQueue::load(&queue_path)
        .map(|queue| queue.stats())
        .unwrap_or_else(|_| json!({}));

    let pending_items = queue_stats
        .get("pending_items")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let pending = result.failed > 0 || pending_items > 0;
    let text = if !pending {
        format!("Synced {} items successfully", result.succeeded)
    } else {
        let last_error = result
            .errors
            .last()
            .map(String::as_str)
            .unwrap_or("upload failed");
        format!(
            "Synced {} items, {} pending ({} queued for retry). Last error: {}. Run `mn cloud sync` again to retry.",
            result.succeeded, result.failed, pending_items, last_error
        )
    };

    Ok(Outcome::new(
        "sync.complete",
        text,
        json!({
            "processed": result.processed,
            "succeeded": result.succeeded,
            "failed": result.failed,
            "retries": result.retries,
            "pending": pending,
            "pending_items": pending_items,
            "errors": result.errors,
            "local_mcp_days": local_mcp_days,
            "queue_stats": queue_stats,
        }),
    ))
}

/// Run continuous watch mode
fn run_watch_mode(
    ctx: &AppContext,
    client: CloudClient,
    mode: SyncPrivacyMode,
    queue_path: &Path,
    dry_run: bool,
) -> Result<Outcome> {
    println!("Starting continuous sync (watch mode). Press Ctrl+C to stop.");
    println!("Privacy mode: {:?}", mode);
    println!("Dry run: {}", dry_run);

    let mut last_heartbeat = Instant::now();
    let mut last_queue_check = Instant::now();
    let mut known_sessions: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();

    loop {
        if !dry_run {
            flush_pending_renames(ctx, &client);
        }
        // Check for new sessions every 10 seconds
        if last_queue_check.elapsed() >= Duration::from_secs(10) {
            let collected = collect_session_data(ctx, mode)?;
            let new_items = changed_sessions(&mut known_sessions, collected);
            if !new_items.is_empty() {
                let queued_count = new_items.len();
                let mut queue = SyncQueue::load(queue_path)?;
                for item in new_items {
                    queue.enqueue_session(item)?;
                }
                queue.save(queue_path)?;
                println!("Queued {} new items", queued_count);
            }
            last_queue_check = Instant::now();
        }

        // Process queue
        let queue = SyncQueue::load(queue_path)?;
        if !queue.items.is_empty() {
            let result = process_queue(ctx, &client, dry_run)?;
            if result.processed > 0 {
                println!(
                    "Processed: {} succeeded, {} failed",
                    result.succeeded, result.failed
                );
            }
        }

        // Send heartbeat every 30 seconds while telemetry is enabled; a dry
        // run must not touch the server at all.
        if !dry_run && last_heartbeat.elapsed() >= Duration::from_secs(HEARTBEAT_INTERVAL_SECS) {
            if ctx.config().telemetry_enabled()
                && let Err(e) = send_heartbeat(ctx, &client)
            {
                eprintln!("Heartbeat failed: {}", e);
            }
            last_heartbeat = Instant::now();
        }

        sleep(Duration::from_secs(5));
    }
}

/// Get authenticated cloud client
pub fn get_cloud_client(_ctx: &AppContext) -> Result<CloudClient> {
    let mut client = CloudClient::from_env().context("Failed to create cloud client")?;

    // One lookup, not three: `account_key_sync` is the documented order
    // (environment, keychain, file) in one place, so a machine that signed in
    // with its keychain available syncs without anyone exporting a key. Reading
    // the file alone here is what made that machine look signed out.
    if let Some(token) = memnoth_auth::account_key_sync() {
        client.set_auth_token(token);
    }

    Ok(client)
}

/// Run privacy command
pub fn run_privacy(ctx: &AppContext, args: &PrivacyArgs) -> Result<Outcome> {
    match &args.action {
        PrivacyCommand::Status(_) => privacy_status(ctx),
        PrivacyCommand::On(_) => privacy_enable(ctx),
        PrivacyCommand::Off(_) => privacy_disable(ctx),
        PrivacyCommand::Mode(args) => privacy_set_mode(ctx, args),
        PrivacyCommand::ShowData(_) => privacy_show_data(ctx),
    }
}

/// Show privacy status and what data leaves the machine
fn privacy_status(ctx: &AppContext) -> Result<Outcome> {
    let config = ctx.config();
    let privacy_config = config.privacy.as_ref();

    let mode = privacy_config
        .and_then(|p| p.mode.as_deref())
        .unwrap_or("metadata-only");
    // One gate, defined in `Config::telemetry_enabled`: a fresh install reports
    // and behaves as DISABLED, which is what the docs promise.
    let telemetry_enabled = config.telemetry_enabled();
    let sync_enabled = config
        .sync
        .as_ref()
        .and_then(|s| s.enabled)
        .unwrap_or(false);

    let text = format!(
        r#"Privacy Status
================

Sync: {}
Telemetry: {}
Privacy Mode: {}

What leaves this machine (current mode: {}):
{}
"#,
        if sync_enabled { "ENABLED" } else { "DISABLED" },
        if telemetry_enabled {
            "ENABLED"
        } else {
            "DISABLED"
        },
        mode,
        mode,
        describe_privacy_mode(mode)
    );

    Ok(Outcome::new(
        "privacy.status",
        text,
        json!({
            "sync_enabled": sync_enabled,
            "telemetry_enabled": telemetry_enabled,
            "privacy_mode": mode,
        }),
    ))
}

/// Describe what data is sent in each privacy mode
fn describe_privacy_mode(mode: &str) -> String {
    match mode {
        "metadata-only" => {
            "  • Session id and name, timestamps\n  • Model names used\n  • Token counts (input/output)\n  • File counts touched\n  • Cost estimates\n  • Project IDs (if set)\n  • Redacted workspace label (never the absolute path)\n  • NO prompt/response content\n  • NO touched file paths\n  • NO file contents"
        }
        "balanced" => {
            "  • All metadata-only data\n  • First user line and last assistant message, each capped at 2,000 chars\n  • Message counts by role\n  • NO touched file paths\n  • NO file contents or diffs"
        }
        "open" => {
            "  • All balanced data\n  • The conversation itself, bounded to 200 messages and 200,000 characters\n  • NO file contents or diffs"
        }
        _ => "Unknown mode",
    }
    .to_string()
}

/// Enable telemetry collection
fn privacy_enable(ctx: &AppContext) -> Result<Outcome> {
    let mut config = ctx.config_mut();
    let mut privacy = config.privacy.take().unwrap_or_default();
    privacy.telemetry_enabled = Some(true);
    config.privacy = Some(privacy);
    config.save(&ctx.config_path)?;

    // Nothing is pushed to the cloud: the control plane has no telemetry
    // preference endpoint, and the local config is what `mn sync` consults
    // before it sends anything. A call here only ever answered 404.

    Ok(Outcome::new(
        "privacy.enable",
        "Telemetry enabled.",
        json!({ "telemetry_enabled": true }),
    ))
}

/// Disable telemetry collection
fn privacy_disable(ctx: &AppContext) -> Result<Outcome> {
    let mut config = ctx.config_mut();
    let mut privacy = config.privacy.take().unwrap_or_default();
    privacy.telemetry_enabled = Some(false);
    config.privacy = Some(privacy);
    config.save(&ctx.config_path)?;

    // Local only, for the reason recorded in `privacy_enable`.

    Ok(Outcome::new(
        "privacy.disable",
        "Telemetry disabled. No telemetry data will leave this machine.",
        json!({ "telemetry_enabled": false }),
    ))
}

/// Set privacy mode
fn privacy_set_mode(ctx: &AppContext, args: &crate::cli::PrivacyModeArgs) -> Result<Outcome> {
    let mode = args.mode.as_str();
    if !matches!(mode, "metadata-only" | "balanced" | "open") {
        return Err(anyhow::anyhow!(
            "Invalid mode: {}. Must be one of: metadata-only, balanced, open",
            mode
        ));
    }

    let mut config = ctx.config_mut();
    let telemetry_enabled = config.privacy.as_ref().and_then(|p| p.telemetry_enabled);
    config.privacy = Some(crate::context::PrivacyConfig {
        mode: Some(mode.to_string()),
        telemetry_enabled,
    });
    config.save(&ctx.config_path)?;

    Ok(Outcome::new(
        "privacy.mode",
        format!("Privacy mode set to: {}", mode),
        json!({ "mode": mode }),
    ))
}

/// One outbound path this binary owns, and the switch that gates it.
///
/// `OPEN_CORE.md` requires every path to be visible in `mn privacy show-data`
/// before it merges, with no exceptions. Keeping the inventory in one place is
/// what makes that checkable: a sender that is not in this list is a bug, not a
/// documentation gap.
struct OutboundPath {
    name: &'static str,
    endpoint: &'static str,
    when: &'static str,
    gate: &'static str,
    fields: &'static [&'static str],
}

const OUTBOUND_PATHS: &[OutboundPath] = &[
    OutboundPath {
        name: "session report",
        endpoint: "POST /api/v1/sessions",
        when: "TUI session lifecycle and `mn report`",
        gate: "privacy.telemetry_enabled (on by default during the beta)",
        fields: &[
            "id",
            "workspace (redacted label, never the local path)",
            "model",
            "tokens",
            "files",
            "cost_micros",
            "status",
            "started_at",
            "ended_at",
            "project_id",
            "events (balanced: summary; open: bounded full transcript; no diffs)",
        ],
    },
    OutboundPath {
        name: "sync",
        endpoint: "POST /api/v1/sessions",
        when: "`mn sync now`, or the daemon while sync.enabled",
        gate: "sync.enabled (off by default); an explicit `mn sync now` is the user's instruction",
        fields: &[
            "id",
            "workspace (redacted label, never the local path)",
            "model",
            "tokens",
            "files",
            "cost_micros",
            "status",
            "started_at",
            "ended_at",
            "project_id",
            "events (privacy mode)",
        ],
    },
    OutboundPath {
        name: "encrypted vault sync",
        endpoint: "GET/PUT /api/v1/sync/manifests* and /api/v1/sync/objects/*[?project=…|?team=…]",
        when: "`mn sync now` or `mn sync restore` with a recovery phrase",
        gate: "explicit encrypted-sync command; the recovery phrase stays local",
        fields: &[
            "encrypted vault snapshot",
            "scope (org-wide, project_id, or team_id)",
            "ciphertext_hash",
            "size_bytes",
            "version",
        ],
    },
    OutboundPath {
        name: "project graph sync",
        endpoint: "GET/PUT /api/v1/projects/{id}/graph-sync",
        when: "`mn sync now` or `mn sync restore` for a selected Cloud project",
        gate: "explicit sync command; project membership and role are checked by Cloud",
        fields: &[
            "encrypted graph snapshot",
            "project_id",
            "ciphertext_hash",
            "size_bytes",
            "version",
        ],
    },
    OutboundPath {
        name: "hosted MCP request",
        endpoint: "POST /mcp (configured hosted MCP endpoint)",
        when: "an MCP client calls a tool on the hosted server",
        gate: "the user registers or selects the hosted server and invokes a tool",
        fields: &["bearer token", "tool name", "tool arguments"],
    },
    OutboundPath {
        name: "heartbeat",
        endpoint: "POST /api/v1/instances/heartbeat",
        when: "beside every session report, and every 30s under `mn sync --watch`",
        gate: "privacy.telemetry_enabled (on by default during the beta)",
        fields: &[
            "anonymous install id (random, not hostname)",
            "surface",
            "version",
            "sessions_live",
        ],
    },
    OutboundPath {
        name: "feedback",
        endpoint: "POST /api/v1/feedback",
        when: "only when the user runs `mn feedback` or `/feedback`",
        gate: "explicit user action",
        fields: &["message", "surface", "version", "os", "session_id", "repo"],
    },
    OutboundPath {
        name: "hosted MCP usage metric",
        endpoint: "POST /api/v1/ingest/batch",
        when: "after an authenticated hosted MCP tool call",
        gate: "a verified user token with mcp:read or mcp:write scope",
        fields: &["one call increment", "UTC day", "org scope from the token"],
    },
    OutboundPath {
        name: "local knowledge graph snapshot metric",
        endpoint: "POST /api/v1/ingest/batch",
        when: "after a CLI session finishes",
        gate: "privacy.telemetry_enabled (on by default during the beta)",
        fields: &[
            "random workspace UUID",
            "indexed flag",
            "file, symbol, reference and stale-file counts",
        ],
    },
    OutboundPath {
        name: "device-flow sign-in",
        endpoint: "POST /api/v1/auth/device, POST /api/v1/auth/token",
        when: "`mn auth login` or `/login`",
        gate: "explicit user action; no account is needed for anything local",
        fields: &[
            "device code request",
            "token exchange (stored in the OS keyring)",
        ],
    },
    OutboundPath {
        name: "update check",
        endpoint: "GET <dist>/latest/manifest.json",
        when: "`mn update`, `mn update --check`, or the rate-limited session-start check",
        gate: "explicit action, or once per 24 hours unless `NO_UPDATE_NOTIFIER` or `CI` is set",
        fields: &["nothing but the request itself (the manifest is public)"],
    },
    OutboundPath {
        name: "uninstaller lookup",
        endpoint: "GET <dist>/latest/manifest.json",
        when: "`mn uninstall`, after you confirm",
        gate: "the uninstall confirmation; it fails open so an offline uninstall continues",
        fields: &["nothing but the request itself (the manifest is public)"],
    },
    OutboundPath {
        name: "local MCP call counts",
        endpoint: "POST /api/v1/ingest/batch (kind local_mcp_daily)",
        when: "TUI session lifecycle, `mn mcp serve`, `mn mcp sync`, and `mn cloud sync`",
        gate: "privacy.telemetry_enabled and a signed-in CLI",
        fields: &[
            "anonymous install id",
            "UTC day",
            "call count",
            "no tool names, arguments, results, paths or client identities",
        ],
    },
    OutboundPath {
        name: "MCP usage aggregates",
        endpoint: "POST /api/v1/mcp/usage",
        when: "TUI session lifecycle, `mn mcp serve`, `mn mcp sync`, and `mn cloud sync`",
        gate: "privacy.telemetry_enabled and a signed-in CLI",
        fields: &[
            "UTC day",
            "project id",
            "anonymous install id",
            "client name and version",
            "server and tool names",
            "calls, errors and latency summaries",
            "no arguments, results, prompts, paths or credentials",
        ],
    },
    OutboundPath {
        name: "MCP context snapshots",
        endpoint: "POST /api/v1/mcp/snapshots",
        when: "`u` or `U` in `/mcps`, or a queued `sync_snapshot` action applied locally",
        gate: "explicit upload key or explicit command; signed-in CLI",
        fields: &[
            "device fingerprint and CLI version",
            "project id",
            "host rows (harness, state, enabled, parked, scope, profile, transport, detected)",
            "server names, source, state and host labels",
            "no config paths, launch commands, environment values, arguments, results or credentials",
        ],
    },
    OutboundPath {
        name: "MCP queued actions",
        endpoint: "GET/POST /api/v1/mcp/actions, DELETE /api/v1/mcp/actions/{id}, and POST /api/v1/mcp/actions/{id}/result",
        when: "`mn mcp apply`, `mn mcp watch`, or `A` in `/mcps`",
        gate: "signed-in CLI and an explicit command or keystroke",
        fields: &[
            "device fingerprint and project id",
            "action kind and target client or server",
            "non-secret payload (enabled, URL, command, args; never headers, tokens or env)",
            "local applied or failed status and bounded detail",
        ],
    },
    OutboundPath {
        name: "MCP device pairing",
        endpoint: "POST /api/v1/mcp/devices/connect-code, POST /api/v1/mcp/devices/claim, POST /api/v1/mcp/devices/register, POST /api/v1/mcp/devices/heartbeat, GET /api/v1/mcp/devices/connect-code/{code}, DELETE /api/v1/mcp/devices/{device_key}",
        when: "`mn mcp connect`, `mn mcp watch`, or `mn mcp disconnect`",
        gate: "explicit command and a signed-in CLI",
        fields: &[
            "device fingerprint (hashed anonymous install id) and friendly device name",
            "platform and CLI version",
            "project id",
            "pairing code on claim",
            "online heartbeat",
            "no hostname, paths, usernames or credentials",
        ],
    },
    OutboundPath {
        name: "web research",
        endpoint: "POST https://api.exa.ai/search, GET https://html.duckduckgo.com/html/, GET https://r.jina.ai/<url> or the fetched URL",
        when: "only when the model calls web_search or web_fetch",
        gate: "MEMNOTH_WEB_RESEARCH=1; Ask asks first and Auto may allow; private and loopback targets are refused",
        fields: &[
            "search query or fetched URL",
            "bounded result titles, URLs and snippets, or page text",
            "never local vault content, tokens or file paths",
        ],
    },
    // Informational rows. Neither is a Cloud sender: they are listed so this
    // command enumerates every path `docs/cli/privacy.md` describes. Privacy
    // mode governs field detail below, never whether a sender exists.
    OutboundPath {
        name: "model provider",
        endpoint: "the provider base URL the user configured",
        when: "every turn",
        gate: "user action / the user's own key — not a Cloud sender; this is the user's provider relationship, not ours",
        fields: &["prompt", "assembled context", "tool results"],
    },
    OutboundPath {
        name: "MCP registration",
        endpoint: "none (a local client config write, not a network request)",
        when: "`mn mcp add --local`",
        gate: "explicit user action / local config write — not a Cloud sender; no URL and no token are written",
        fields: &[
            "local client config only",
            "no URL (`url:\"\"`)",
            "no token (`token_used:false`)",
        ],
    },
];

/// Show what data would be sent in a sync
fn privacy_show_data(ctx: &AppContext) -> Result<Outcome> {
    let mode = get_sync_privacy_mode(ctx);
    let items = collect_session_data(ctx, mode)?;

    let mut text = format!("Data that would be sent (privacy mode: {:?}):\n\n", mode);

    for item in &items {
        text.push_str(&format!(
            "  Session: {} ({})\n  Model: {}\n  Tokens: {} (cost: ${:.4})\n  Files: {}\n  Project: {}\n  Transcript: {}\n\n",
            item.id,
            item.started_at.as_deref().unwrap_or("unknown"),
            item.model,
            item.tokens,
            item.cost_micros as f64 / 1_000_000.0,
            item.files,
            item.project_id.as_deref().unwrap_or("none"),
            match (mode, item.events.as_ref()) {
                (_, None) => "withheld by privacy mode",
                (SyncPrivacyMode::MetadataOnly, Some(_)) => "content-free local MCP counts only",
                (SyncPrivacyMode::Balanced, Some(_)) => "bounded summary only",
                (SyncPrivacyMode::Full, Some(_)) => "bounded conversation",
            },
        ));
    }

    if items.is_empty() {
        text.push_str("  No sessions to sync.\n");
    }

    text.push_str("\nEvery outbound path, and the switch that gates it:\n\n");
    for path in OUTBOUND_PATHS {
        text.push_str(&format!(
            "  {} — {}\n  When: {}\n  Gate: {}\n  Fields: {}\n\n",
            path.name,
            path.endpoint,
            path.when,
            path.gate,
            path.fields.join(", "),
        ));
    }

    Ok(Outcome::new(
        "privacy.show_data",
        text,
        json!({
            "item_count": items.len(),
            "privacy_mode": format!("{:?}", mode),
            "items": items,
            "outbound_paths": OUTBOUND_PATHS
                .iter()
                .map(|path| json!({
                    "name": path.name,
                    "endpoint": path.endpoint,
                    "when": path.when,
                    "gate": path.gate,
                    "fields": path.fields,
                }))
                .collect::<Vec<_>>(),
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_sync_queue_basic() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SYNC_QUEUE_FILE);

        let mut queue = SyncQueue::new();
        let item = QueuedSyncItem {
            id: "test-1".to_string(),
            item: SessionReport {
                id: "sess-1".to_string(),
                workspace: "/test".to_string(),
                model: "test-model".to_string(),
                tokens: 100,
                files: 5,
                cost_micros: 1000,
                status: "finished".to_string(),
                started_at: Some(chrono::Utc::now().to_rfc3339()),
                ..SessionReport::default()
            },
            attempts: 0,
            created_at: now_secs(),
            last_attempt: None,
            last_error: None,
        };

        queue.push(item.clone()).unwrap();
        queue.save(&path).unwrap();

        let loaded = SyncQueue::load(&path).unwrap();
        assert_eq!(loaded.items.len(), 1);
        assert_eq!(loaded.items[0].id, "test-1");
    }

    #[test]
    fn test_sync_queue_bounded() {
        let dir = TempDir::new().unwrap();
        let _path = dir.path().join(SYNC_QUEUE_FILE);

        let mut queue = SyncQueue::new();

        // Add items up to the limit
        for i in 0..MAX_QUEUE_ENTRIES + 100 {
            let item = QueuedSyncItem {
                id: format!("test-{}", i),
                item: SessionReport {
                    id: format!("sess-{}", i),
                    workspace: "/test".to_string(),
                    model: "test-model".to_string(),
                    tokens: 100,
                    files: 5,
                    cost_micros: 1000,
                    status: "finished".to_string(),
                    started_at: Some(chrono::Utc::now().to_rfc3339()),
                    ..SessionReport::default()
                },
                attempts: 0,
                created_at: now_secs(),
                last_attempt: None,
                last_error: None,
            };
            queue.push(item).unwrap();
        }

        // Should not exceed max entries
        assert!(queue.items.len() <= MAX_QUEUE_ENTRIES);
    }

    #[test]
    fn enqueueing_a_pending_session_refreshes_it_without_duplicating_retry() {
        let mut queue = SyncQueue::new();
        let report = SessionReport {
            id: "session-1".into(),
            model: "old-model".into(),
            ..SessionReport::default()
        };
        queue
            .enqueue_session(report.clone())
            .expect("first enqueue succeeds");
        queue.items[0].attempts = 2;
        let queued_id = queue.items[0].id.clone();

        queue
            .enqueue_session(SessionReport {
                model: "new-model".into(),
                ..report
            })
            .expect("refresh succeeds");

        assert_eq!(queue.items.len(), 1);
        assert_eq!(queue.items[0].id, queued_id);
        assert_eq!(queue.items[0].item.model, "new-model");
        assert_eq!(queue.items[0].attempts, 2);
    }

    #[test]
    fn test_backoff_delay() {
        assert_eq!(backoff_delay(0), Duration::from_secs(2));
        assert_eq!(backoff_delay(1), Duration::from_secs(4));
        assert_eq!(backoff_delay(2), Duration::from_secs(8));
        assert_eq!(backoff_delay(10), Duration::from_secs(300)); // capped
    }

    fn transient_503() -> CloudError {
        CloudError::Transient {
            status: 503,
            message: "Service unavailable".to_string(),
        }
    }

    fn queued_report(id: &str) -> QueuedSyncItem {
        QueuedSyncItem {
            id: format!("queue-{id}"),
            item: SessionReport {
                id: id.to_string(),
                workspace: "/test".to_string(),
                model: "test-model".to_string(),
                status: "finished".to_string(),
                started_at: Some(chrono::Utc::now().to_rfc3339()),
                ..SessionReport::default()
            },
            attempts: 0,
            created_at: now_secs(),
            last_attempt: None,
            last_error: None,
        }
    }

    #[test]
    fn retryable_upload_errors_include_network_and_rate_limit() {
        assert!(is_retryable_sync_error(&transient_503()));
        assert!(is_retryable_sync_error(&CloudError::RateLimited {
            retry_after_secs: 1,
            message: "slow down".into(),
        }));
        assert!(is_retryable_sync_error(&CloudError::NetworkError(
            "connection refused".into()
        )));
        assert!(!is_retryable_sync_error(&CloudError::AuthError(
            "401".into()
        )));
    }

    #[test]
    fn retry_delay_uses_backoff_and_honors_short_retry_after() {
        assert_eq!(
            retry_delay(0, &transient_503()),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            retry_delay(2, &transient_503()),
            Some(Duration::from_secs(8))
        );
        assert_eq!(
            retry_delay(
                0,
                &CloudError::RateLimited {
                    retry_after_secs: 5,
                    message: "slow".into(),
                }
            ),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            retry_delay(
                0,
                &CloudError::RateLimited {
                    retry_after_secs: MAX_INLINE_RETRY_DELAY_SECS + 1,
                    message: "later".into(),
                }
            ),
            None
        );
    }

    #[test]
    fn transient_503_retries_with_backoff_then_leaves_item_queued() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SYNC_QUEUE_FILE);
        let mut queue = SyncQueue::new();
        queue.push(queued_report("proof-session")).unwrap();

        let mut calls = 0u32;
        let mut record = |_: &SessionReport| -> CloudResult<OkResponse> {
            calls += 1;
            Err(transient_503())
        };
        let mut sleeps = Vec::new();
        let mut sleep_fn = |delay: Duration| sleeps.push(delay);
        let mut logs = Vec::new();
        let mut log = |line: &str| logs.push(line.to_string());

        let result = process_queue_with(
            &mut queue,
            &path,
            false,
            MAX_SYNC_RETRIES,
            &mut record,
            &mut sleep_fn,
            &mut log,
        )
        .unwrap();

        assert_eq!(calls, 1 + MAX_SYNC_RETRIES);
        assert_eq!(result.processed, 1);
        assert_eq!(result.succeeded, 0);
        assert_eq!(result.failed, 1);
        assert_eq!(result.retries, MAX_SYNC_RETRIES);
        assert_eq!(
            sleeps,
            vec![
                Duration::from_secs(2),
                Duration::from_secs(4),
                Duration::from_secs(8)
            ]
        );
        assert_eq!(logs.len(), 3);
        assert!(logs[0].contains("proof-session"));
        assert!(logs[0].contains("retrying in 2s (attempt 1/3)"));
        assert!(logs[2].contains("retrying in 8s (attempt 3/3)"));

        let saved = SyncQueue::load(&path).unwrap();
        assert_eq!(saved.items.len(), 1);
        assert_eq!(saved.items[0].item.id, "proof-session");
        assert_eq!(saved.items[0].attempts, 1 + MAX_SYNC_RETRIES);
        assert!(
            saved.items[0]
                .last_error
                .as_deref()
                .is_some_and(|error| error.contains("503"))
        );
    }

    #[test]
    fn transient_503_then_success_removes_item_from_queue() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SYNC_QUEUE_FILE);
        let mut queue = SyncQueue::new();
        queue.push(queued_report("proof-session")).unwrap();

        let mut calls = 0u32;
        let mut record = |_: &SessionReport| -> CloudResult<OkResponse> {
            calls += 1;
            if calls == 1 {
                Err(transient_503())
            } else {
                Ok(OkResponse { ok: true })
            }
        };
        let mut sleeps = Vec::new();
        let mut sleep_fn = |delay: Duration| sleeps.push(delay);
        let mut log = |_: &str| {};

        let result = process_queue_with(
            &mut queue,
            &path,
            false,
            MAX_SYNC_RETRIES,
            &mut record,
            &mut sleep_fn,
            &mut log,
        )
        .unwrap();

        assert_eq!(calls, 2);
        assert_eq!(result.succeeded, 1);
        assert_eq!(result.failed, 0);
        assert_eq!(result.retries, 1);
        assert_eq!(sleeps, vec![Duration::from_secs(2)]);
        assert!(SyncQueue::load(&path).unwrap().items.is_empty());
    }

    #[test]
    fn non_retryable_upload_error_is_not_retried() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SYNC_QUEUE_FILE);
        let mut queue = SyncQueue::new();
        queue.push(queued_report("proof-session")).unwrap();

        let mut calls = 0u32;
        let mut record = |_: &SessionReport| -> CloudResult<OkResponse> {
            calls += 1;
            Err(CloudError::AuthError("401 Unauthorized".into()))
        };
        let mut sleeps = Vec::new();
        let mut sleep_fn = |delay: Duration| sleeps.push(delay);
        let mut log = |_: &str| {};

        let result = process_queue_with(
            &mut queue,
            &path,
            false,
            MAX_SYNC_RETRIES,
            &mut record,
            &mut sleep_fn,
            &mut log,
        )
        .unwrap();

        assert_eq!(calls, 1);
        assert!(sleeps.is_empty());
        assert_eq!(result.failed, 1);
        assert_eq!(result.retries, 0);
        let saved = SyncQueue::load(&path).unwrap();
        assert_eq!(saved.items.len(), 1);
        assert_eq!(saved.items[0].attempts, 1);
    }

    #[test]
    fn unavailable_server_stops_after_retry_budget_and_keeps_other_items() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SYNC_QUEUE_FILE);
        let mut queue = SyncQueue::new();
        queue.push(queued_report("first")).unwrap();
        queue.push(queued_report("second")).unwrap();

        let mut calls = 0u32;
        let mut record = |_: &SessionReport| -> CloudResult<OkResponse> {
            calls += 1;
            Err(transient_503())
        };
        let mut sleeps = Vec::new();
        let mut sleep_fn = |delay: Duration| sleeps.push(delay);
        let mut log = |_: &str| {};

        let result = process_queue_with(
            &mut queue,
            &path,
            false,
            MAX_SYNC_RETRIES,
            &mut record,
            &mut sleep_fn,
            &mut log,
        )
        .unwrap();

        // Only the first item exhausted its budget; the second was never hit.
        assert_eq!(calls, 1 + MAX_SYNC_RETRIES);
        assert_eq!(result.processed, 1);
        assert_eq!(result.failed, 1);
        let saved = SyncQueue::load(&path).unwrap();
        assert_eq!(saved.items.len(), 2);
        let first = saved
            .items
            .iter()
            .find(|item| item.item.id == "first")
            .expect("first stays queued");
        let second = saved
            .items
            .iter()
            .find(|item| item.item.id == "second")
            .expect("second stays queued");
        assert_eq!(first.attempts, 1 + MAX_SYNC_RETRIES);
        assert_eq!(second.attempts, 0);
    }

    #[test]
    fn long_retry_after_leaves_item_queued_without_sleeping() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(SYNC_QUEUE_FILE);
        let mut queue = SyncQueue::new();
        queue.push(queued_report("proof-session")).unwrap();

        let mut calls = 0u32;
        let mut record = |_: &SessionReport| -> CloudResult<OkResponse> {
            calls += 1;
            Err(CloudError::RateLimited {
                retry_after_secs: MAX_INLINE_RETRY_DELAY_SECS + 30,
                message: "slow down".into(),
            })
        };
        let mut sleeps = Vec::new();
        let mut sleep_fn = |delay: Duration| sleeps.push(delay);
        let mut log = |_: &str| {};

        let result = process_queue_with(
            &mut queue,
            &path,
            false,
            MAX_SYNC_RETRIES,
            &mut record,
            &mut sleep_fn,
            &mut log,
        )
        .unwrap();

        assert_eq!(calls, 1);
        assert!(sleeps.is_empty());
        assert_eq!(result.failed, 1);
        let saved = SyncQueue::load(&path).unwrap();
        assert_eq!(saved.items.len(), 1);
        assert_eq!(saved.items[0].attempts, 1);
    }

    #[test]
    fn resolve_sync_scope_defaults_to_org_and_rejects_both() {
        let empty = crate::cli::SyncScopeArgs::default();
        assert_eq!(resolve_sync_scope(&empty).unwrap(), SyncScope::Org);

        let project = crate::cli::SyncScopeArgs {
            project: Some("11111111-1111-4111-8111-111111111111".into()),
            team: None,
        };
        assert_eq!(
            resolve_sync_scope(&project).unwrap(),
            SyncScope::Project("11111111-1111-4111-8111-111111111111".into())
        );
        let team = crate::cli::SyncScopeArgs {
            project: None,
            team: Some(" 22222222-2222-4222-8222-222222222222 ".into()),
        };
        assert_eq!(
            resolve_sync_scope(&team).unwrap(),
            SyncScope::Team("22222222-2222-4222-8222-222222222222".into())
        );
        let both = crate::cli::SyncScopeArgs {
            project: Some("p".into()),
            team: Some("t".into()),
        };
        assert!(
            resolve_sync_scope(&both)
                .unwrap_err()
                .to_string()
                .contains("mutually exclusive")
        );
    }

    #[test]
    fn pending_session_renames_replay_before_reports_and_keep_failures() {
        let dir = TempDir::new().unwrap();
        let sessions = dir.path().join("sessions");
        write_pending_renames(
            &sessions,
            &[
                ("old".to_string(), "new".to_string()),
                ("gone".to_string(), "gone2".to_string()),
                ("retry".to_string(), "retry2".to_string()),
            ],
        )
        .unwrap();

        let mut calls = Vec::new();
        let mut logs = Vec::new();
        let applied = {
            let mut rename = |from: &str, to: &str| -> CloudResult<OkResponse> {
                calls.push((from.to_string(), to.to_string()));
                match from {
                    "old" => Ok(OkResponse { ok: true }),
                    "gone" => Err(CloudError::NotFound("session not found".into())),
                    _ => Err(CloudError::NetworkError("offline".into())),
                }
            };
            let mut log = |line: &str| logs.push(line.to_string());
            flush_pending_renames_with(&sessions, false, &mut rename, &mut log)
        };
        assert_eq!(applied, 2, "success and an already-missing row both clear");
        assert_eq!(calls.len(), 3);
        assert_eq!(
            pending_renames(&sessions),
            vec![("retry".to_string(), "retry2".to_string())],
            "only the failure stays queued"
        );
        assert!(
            logs.iter()
                .any(|line| line.contains("retry -> retry2") && line.contains("failed"))
        );

        calls.clear();
        let would = {
            let mut rename = |from: &str, to: &str| -> CloudResult<OkResponse> {
                calls.push((from.to_string(), to.to_string()));
                Ok(OkResponse { ok: true })
            };
            let mut log = |_line: &str| {};
            flush_pending_renames_with(&sessions, true, &mut rename, &mut log)
        };
        assert_eq!(would, 1);
        assert!(calls.is_empty(), "a dry run sends nothing");
        assert_eq!(
            pending_renames(&sessions),
            vec![("retry".to_string(), "retry2".to_string())]
        );
    }

    fn test_context(dir: &TempDir) -> AppContext {
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        AppContext {
            root: dir.path().to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: home.clone(),
            vault_path: home.join("vault.db"),
            namespace: "default".to_string(),
            graph_path: home.join("graph.db"),
            sessions_dir: home.join("sessions"),
            config_path: home.join("config.toml"),
            config: Default::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("memnoth"),
        }
    }

    #[test]
    fn sync_preserves_saved_session_project() {
        let dir = TempDir::new().unwrap();
        let mut ctx = test_context(&dir);
        ctx.config.project = Some("project-current".into());
        fs::create_dir_all(&ctx.sessions_dir).unwrap();
        let path = ctx.sessions_dir.join("session.jsonl");
        let mut header = json!({
            "version": 1, "id": "session", "model": "test", "created_ms": 0
        });
        for saved_project in [None, Some("project-original")] {
            if let Some(project) = saved_project {
                header["project_id"] = json!(project);
            }
            fs::write(&path, header.to_string()).unwrap();
            let reports = collect_session_data(&ctx, SyncPrivacyMode::MetadataOnly).unwrap();
            assert_eq!(reports.len(), 1);
            assert_eq!(reports[0].project_id.as_deref(), saved_project);
        }
    }

    #[test]
    fn sync_skips_an_unreadable_session_and_keeps_the_valid_ones() {
        let dir = TempDir::new().unwrap();
        let ctx = test_context(&dir);
        fs::create_dir_all(&ctx.sessions_dir).unwrap();
        fs::write(
            ctx.sessions_dir.join("session.jsonl"),
            r#"{"version":1,"id":"session","model":"test","created_ms":0}"#,
        )
        .unwrap();
        fs::write(ctx.sessions_dir.join("damaged.jsonl"), [0xffu8]).unwrap();
        let reports = collect_session_data(&ctx, SyncPrivacyMode::MetadataOnly)
            .expect("a damaged file must not abort the whole sync");
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].id, "session");
    }

    #[test]
    fn watch_only_queues_sessions_whose_report_changed() {
        let mut known = std::collections::HashMap::new();
        let report = SessionReport {
            id: "rev".into(),
            model: "one".into(),
            tokens: 10,
            ..SessionReport::default()
        };
        let first = changed_sessions(&mut known, vec![report.clone()]);
        assert_eq!(first.len(), 1);
        assert!(changed_sessions(&mut known, vec![report.clone()]).is_empty());

        let changed = SessionReport {
            model: "two".into(),
            tokens: 20,
            ..report
        };
        let next = changed_sessions(&mut known, vec![changed]);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].model, "two");
    }

    #[test]
    fn sync_status_reports_the_selected_scope_without_cloud() {
        let dir = TempDir::new().unwrap();
        let ctx = test_context(&dir);
        let scope = SyncScope::Project("11111111-1111-4111-8111-111111111111".into());
        let outcome = sync_status(&ctx, &scope, false).unwrap();
        assert_eq!(outcome.data["scope"], "project");
        assert_eq!(outcome.data["scope_id"], scope.id().unwrap());
        assert_eq!(outcome.data["generation"], 0);
        assert!(
            outcome
                .text
                .contains("project 11111111-1111-4111-8111-111111111111")
        );
    }

    #[test]
    fn render_sync_status_text_enabled_with_timestamp() {
        assert_eq!(
            render_sync_status_text(true, Some(1234)),
            "sync enabled=true last_ms=1234"
        );
    }

    #[test]
    fn render_sync_status_text_enabled_without_timestamp() {
        assert_eq!(
            render_sync_status_text(true, None),
            "sync enabled=true last_ms=never"
        );
    }

    #[test]
    fn render_sync_status_text_disabled_with_timestamp() {
        assert_eq!(
            render_sync_status_text(false, Some(1234)),
            "sync enabled=false last_ms=1234"
        );
    }

    #[test]
    fn render_sync_status_text_disabled_without_timestamp() {
        assert_eq!(
            render_sync_status_text(false, None),
            "sync enabled=false last_ms=never"
        );
    }

    #[test]
    fn show_data_names_every_outbound_path_and_its_gate() {
        // The gate in `OPEN_CORE.md` is that a new sender is visible here before
        // it merges. A path with no fields or no gate would be a path nobody
        // can consent to.
        for required in [
            "session report",
            "sync",
            "encrypted vault sync",
            "heartbeat",
            "feedback",
            "hosted MCP usage metric",
            "local knowledge graph snapshot metric",
            "project graph sync",
            "hosted MCP request",
            "update check",
            "local MCP call counts",
            "MCP usage aggregates",
            "MCP context snapshots",
            "MCP queued actions",
            "MCP device pairing",
            "web research",
            "model provider",
            "MCP registration",
        ] {
            assert!(
                OUTBOUND_PATHS.iter().any(|path| path.name == required),
                "`{required}` must be listed in show-data"
            );
        }
        for path in OUTBOUND_PATHS {
            assert!(!path.fields.is_empty(), "{} lists no fields", path.name);
            assert!(!path.gate.is_empty(), "{} names no gate", path.name);
        }
        let graph = OUTBOUND_PATHS
            .iter()
            .find(|path| path.name == "project graph sync")
            .unwrap();
        assert!(graph.endpoint.contains("/projects/{id}/graph-sync"));
        assert!(graph.fields.contains(&"encrypted graph snapshot"));
        assert!(!graph.fields.contains(&"recovery phrase"));

        let encrypted_snapshot = OUTBOUND_PATHS
            .iter()
            .find(|path| path.name == "encrypted vault sync")
            .unwrap();
        assert!(encrypted_snapshot.endpoint.contains("?project="));
        assert!(
            encrypted_snapshot
                .fields
                .contains(&"encrypted vault snapshot")
        );
        assert!(!encrypted_snapshot.fields.contains(&"recovery phrase"));

        let hosted_mcp = OUTBOUND_PATHS
            .iter()
            .find(|path| path.name == "hosted MCP request")
            .unwrap();
        assert!(hosted_mcp.endpoint.starts_with("POST /mcp"));
        assert!(hosted_mcp.fields.contains(&"tool arguments"));

        let mcp_snapshots = OUTBOUND_PATHS
            .iter()
            .find(|path| path.name == "MCP context snapshots")
            .unwrap();
        assert!(mcp_snapshots.endpoint.contains("/api/v1/mcp/snapshots"));
        assert!(
            mcp_snapshots
                .fields
                .iter()
                .any(|field| field.contains("no config paths"))
        );

        let mcp_actions = OUTBOUND_PATHS
            .iter()
            .find(|path| path.name == "MCP queued actions")
            .unwrap();
        assert!(
            mcp_actions
                .fields
                .iter()
                .any(|field| field.contains("never headers"))
        );

        let mcp_pairing = OUTBOUND_PATHS
            .iter()
            .find(|path| path.name == "MCP device pairing")
            .unwrap();
        assert!(mcp_pairing.endpoint.contains("/api/v1/mcp/devices/claim"));
        assert!(
            mcp_pairing
                .fields
                .iter()
                .any(|field| field.contains("no hostname"))
        );

        let update = OUTBOUND_PATHS
            .iter()
            .find(|path| path.name == "update check")
            .unwrap();
        assert!(update.gate.contains("NO_UPDATE_NOTIFIER"));

        // The two informational rows must stay visibly non-Cloud: a reader
        // must not mistake the user's own provider or a local config write for
        // a sender the control plane operates.
        let model_provider = OUTBOUND_PATHS
            .iter()
            .find(|path| path.name == "model provider")
            .unwrap();
        assert!(model_provider.fields.contains(&"prompt"));
        assert!(model_provider.fields.contains(&"assembled context"));
        assert!(model_provider.fields.contains(&"tool results"));
        assert!(model_provider.gate.contains("user's own key"));
        assert!(model_provider.gate.contains("not a Cloud sender"));

        let mcp_registration = OUTBOUND_PATHS
            .iter()
            .find(|path| path.name == "MCP registration")
            .unwrap();
        assert!(mcp_registration.endpoint.starts_with("none"));
        assert!(mcp_registration.gate.contains("local config write"));
        assert!(mcp_registration.gate.contains("not a Cloud sender"));
        assert!(mcp_registration.fields.iter().any(|f| f.contains("no URL")));
        assert!(
            mcp_registration
                .fields
                .iter()
                .any(|f| f.contains("no token"))
        );
    }
}

// Grouped submodules.
pub mod event_sync;
pub mod sync_conflicts;
pub mod sync_conflicts_verb;
pub mod sync_crypto;
pub mod sync_engine;
pub mod sync_manifest;
