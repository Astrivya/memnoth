//! One snapshot behind `/stats`: what the vault knows, what the graph holds,
//! and what the local MCP server has actually been asked to do.
//!
//! Everything here is read from a file that already exists. A missing vault,
//! graph or activity log is an empty *section*, not a zero dressed as a
//! measurement, and the page says which one is missing.
//!
//! History is the one place this module sums numbers: messages, edits,
//! checkpoints, turns, tokens and MCP calls are counted once each, in the
//! machine's own timezone, and a day with no evidence stays an empty day. Cost
//! is only ever the sum of receipts that carried a price, so a partly priced
//! month says how many turns it covers rather than pretending to be a bill.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::{Datelike, Local, NaiveDate, TimeDelta};
use memnoth_session::Session;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::context::AppContext;

/// Days kept for the activity heatmap: 53 full weeks, ending today.
pub const HEATMAP_DAYS: usize = 371;

/// How many session files are opened to build the page. Newest first; the
/// count of sessions is taken from the listing, so a large archive is reported
/// as truncated rather than silently summarised from its first page.
const MAX_HISTORY_SESSIONS: usize = 250;

/// Rows kept for the session list on the final tab.
const RECENT_SESSIONS: usize = 8;

/// MCP calls kept for the "recent calls" panel.
const RECENT_CALLS: usize = 6;

/// One line in `$MEMNOTH_HOME/mcp-activity.jsonl`, written by `memnoth-mcp`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpCall {
    /// 1 was the original four-field record; 2 added client and workspace.
    #[serde(default)]
    pub schema: u32,
    #[serde(default)]
    pub call_id: String,
    /// Host from `initialize.clientInfo`, or `MEMNOTH_MCP_CLIENT_ID`.
    #[serde(default)]
    pub client: String,
    #[serde(default)]
    pub client_version: Option<String>,
    /// Short workspace hash, never an absolute path.
    #[serde(default)]
    pub workspace: Option<String>,
    pub at_ms: i64,
    pub tool: String,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub ms: u64,
}

/// Calls and errors for one local day.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DayMcp {
    pub calls: u64,
    pub errors: u64,
}

/// The local MCP server's record, summarised. `calls == 0` is a measured zero
/// only when `present`; otherwise the log has never been written.
#[derive(Debug, Clone, Default, Serialize)]
pub struct McpStats {
    pub present: bool,
    pub calls: u64,
    pub errors: u64,
    pub avg_ms: u64,
    /// 95th percentile latency, over the calls in this view.
    pub p95_ms: u64,
    pub last_ms: Option<i64>,
    pub top_tools: Vec<(String, u64)>,
    /// Calls per calling agent, ranked. `unknown` is not a guess at a name.
    pub top_clients: Vec<(String, u64)>,
    /// Calls in each of the last twelve hours, oldest first.
    pub hourly: [u64; 12],
    /// Calls in each of the last twenty-four hours, oldest first.
    pub hourly24: [u64; 24],
    /// Per-day totals, for the heatmap.
    pub daily: BTreeMap<i64, DayMcp>,
    /// The newest calls in this view, newest first.
    pub recent: Vec<McpCall>,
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

/// One local day's measured activity. Counts are never estimated and never
/// converted into a single score; the UI chooses what to draw.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DayActivity {
    /// Local civil day, as days since 1970-01-01.
    pub day: i64,
    pub sessions: u64,
    pub messages: u64,
    pub edits: u64,
    pub checkpoints: u64,
    pub turns: u64,
    pub tokens: u64,
    pub cost_micros: u64,
    pub mcp_calls: u64,
    pub mcp_errors: u64,
}

impl DayActivity {
    /// A day counts as active when something was recorded on it. Opening a
    /// session and writing nothing is not activity; it leaves no row.
    pub fn active(&self) -> bool {
        self.sessions > 0
            || self.messages > 0
            || self.edits > 0
            || self.checkpoints > 0
            || self.tokens > 0
            || self.mcp_calls > 0
    }

    /// The heatmap's unit: messages plus MCP calls. Both are counts of a
    /// recorded event, so their sum is a count too, not a score.
    pub fn weight(&self) -> u64 {
        self.messages.saturating_add(self.mcp_calls)
    }
}

/// One model's share of the recorded work.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelRow {
    pub label: String,
    pub turns: u64,
    pub tokens: u64,
    pub cost_micros: u64,
}

/// One row of the recent-conversations list.
#[derive(Debug, Clone, Default)]
pub struct RecentSession {
    pub name: String,
    pub title: String,
    pub model: String,
    pub modified_ms: i64,
    pub messages: u64,
    pub tokens: u64,
}

/// Everything the history tabs draw, read once when `/stats` opens.
#[derive(Debug, Clone, Default)]
pub struct HistoryStats {
    /// The sessions directory exists. `false` means nothing has ever been
    /// saved, which is different from a saved week with nothing in it.
    pub present: bool,
    pub sessions: u64,
    pub messages: u64,
    pub edits: u64,
    pub checkpoints: u64,
    pub turns: u64,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost_micros: u64,
    pub priced_turns: u64,
    pub active_days: u64,
    pub current_streak: u64,
    pub best_streak: u64,
    pub first_ms: i64,
    /// Exactly [`HEATMAP_DAYS`] entries, oldest first, ending today.
    pub days: Vec<DayActivity>,
    pub models: Vec<ModelRow>,
    pub recent: Vec<RecentSession>,
    /// Session files present on disk, and how many were opened.
    pub found: usize,
    pub scanned: usize,
    pub truncated: bool,
    pub unreadable: u64,
}

impl HistoryStats {
    fn with_days(present: bool, days: Vec<DayActivity>) -> Self {
        Self {
            present,
            days,
            ..Self::default()
        }
    }

    /// Total provider-reported tokens, input plus output.
    pub fn tokens(&self) -> u64 {
        self.tokens_in.saturating_add(self.tokens_out)
    }

    /// One day's row, when it falls inside the heatmap window.
    pub fn day(&self, day: i64) -> Option<&DayActivity> {
        self.days.iter().find(|entry| entry.day == day)
    }

    /// Merge the MCP ledger's days into the same calendar, then recompute the
    /// streaks: an MCP-only day is still a day the machine worked.
    pub fn merge_mcp(&mut self, daily: &BTreeMap<i64, DayMcp>, today: i64) {
        for (day, mcp) in daily {
            if let Some(entry) = self.days.iter_mut().find(|entry| entry.day == *day) {
                entry.mcp_calls = entry.mcp_calls.saturating_add(mcp.calls);
                entry.mcp_errors = entry.mcp_errors.saturating_add(mcp.errors);
            }
        }
        self.finalize(today);
    }

    /// Active days and streaks over the heatmap window. A streak survives a
    /// day that has not ended yet: if nothing is recorded today, counting
    /// starts at yesterday instead of showing a broken streak at 09:00.
    pub fn finalize(&mut self, today: i64) {
        self.active_days = self.days.iter().filter(|day| day.active()).count() as u64;
        let Some(last) = self.days.len().checked_sub(1) else {
            self.current_streak = 0;
            self.best_streak = 0;
            return;
        };
        let mut cursor = last;
        if self.days[last].day != today || !self.days[last].active() {
            cursor = last.saturating_sub(1);
        }
        let mut current = 0u64;
        while self.days[cursor].active() {
            current += 1;
            if cursor == 0 {
                break;
            }
            cursor -= 1;
        }
        self.current_streak = current;

        let mut best = 0u64;
        let mut run = 0u64;
        for day in &self.days {
            if day.active() {
                run += 1;
                best = best.max(run);
            } else {
                run = 0;
            }
        }
        self.best_streak = best;
    }
}

/// The whole page's data, collected once when `/stats` opens.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub vault: VaultStats,
    pub graph: GraphStats,
    pub mcp: McpStats,
    pub history: HistoryStats,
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
    read_mcp_since_in(home, now_ms, since_ms, None)
}

/// Same key the MCP server writes into each activity row: a short hash of the
/// workspace, never the absolute path. Lets a session report count only the
/// calls made against its own project.
pub fn workspace_key(path: &Path) -> String {
    let mut normalized = path.to_string_lossy().replace('\\', "/");
    if let Some(rest) = normalized.strip_prefix("//?/") {
        normalized = rest.to_string();
    }
    if normalized.len() >= 2 && normalized.as_bytes()[1] == b':' {
        normalized.make_ascii_lowercase();
    }
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    let digest = Sha256::digest(normalized.as_bytes());
    let mut key = String::with_capacity(8);
    for byte in digest.iter().take(4) {
        key.push_str(&format!("{byte:02x}"));
    }
    key
}

/// The ledger, restricted to one session window and optionally one workspace.
pub fn read_mcp_since_in(
    home: &Path,
    now_ms: i64,
    since_ms: Option<i64>,
    workspace: Option<&str>,
) -> McpStats {
    let path = activity_path(home);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return McpStats::default();
    };
    let mut stats = McpStats {
        present: true,
        ..McpStats::default()
    };
    let mut tools: BTreeMap<String, u64> = BTreeMap::new();
    let mut clients: BTreeMap<String, u64> = BTreeMap::new();
    let mut latencies: Vec<u64> = Vec::new();
    let mut total_ms = 0u64;
    let hour_ms = 60 * 60 * 1000;
    for line in text.lines() {
        let Ok(call) = serde_json::from_str::<McpCall>(line) else {
            continue;
        };
        if since_ms.is_some_and(|since| call.at_ms < since) {
            continue;
        }
        if workspace.is_some_and(|key| call.workspace.as_deref() != Some(key)) {
            continue;
        }
        stats.calls += 1;
        total_ms = total_ms.saturating_add(call.ms);
        latencies.push(call.ms);
        if !call.ok {
            stats.errors += 1;
        }
        if stats.last_ms.is_none_or(|last| call.at_ms > last) {
            stats.last_ms = Some(call.at_ms);
        }
        *tools.entry(call.tool.clone()).or_default() += 1;
        let client = if call.client.trim().is_empty() {
            "unknown"
        } else {
            call.client.as_str()
        };
        *clients.entry(client.to_string()).or_default() += 1;
        let day = local_day(call.at_ms);
        let entry = stats.daily.entry(day).or_default();
        entry.calls += 1;
        if !call.ok {
            entry.errors += 1;
        }
        let age = now_ms.saturating_sub(call.at_ms);
        if (0..12 * hour_ms).contains(&age) {
            let bucket = 11 - (age / hour_ms) as usize;
            stats.hourly[bucket] += 1;
        }
        if (0..24 * hour_ms).contains(&age) {
            let bucket = 23 - (age / hour_ms) as usize;
            stats.hourly24[bucket] += 1;
        }
        stats.recent.push(call);
    }
    stats.avg_ms = total_ms.checked_div(stats.calls).unwrap_or(0);
    latencies.sort_unstable();
    stats.p95_ms = percentile(&latencies, 0.95);
    let mut ranked: Vec<(String, u64)> = tools.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(6);
    stats.top_tools = ranked;
    let mut by_client: Vec<(String, u64)> = clients.into_iter().collect();
    by_client.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    by_client.truncate(6);
    stats.top_clients = by_client;
    stats.recent.sort_by_key(|call| call.at_ms);
    if stats.recent.len() > RECENT_CALLS {
        let keep = stats.recent.len() - RECENT_CALLS;
        stats.recent.drain(..keep);
    }
    stats.recent.reverse();
    stats
}

/// Nearest-rank percentile. An empty sample is zero because every caller draws
/// it beside a call count that already says "no calls".
fn percentile(sorted: &[u64], fraction: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let index = (((sorted.len() - 1) as f64) * fraction).ceil() as usize;
    sorted.get(index).copied().unwrap_or(0)
}

/// Collect the three sections. The vault is opened read-only-ish through the
/// existing engine path; a missing file is never created just to draw a page.
pub fn collect(ctx: &AppContext) -> Snapshot {
    let now_ms = memnoth_session::now_ms();
    let mcp = read_mcp(&ctx.home, now_ms);
    let mut history = collect_history(&ctx.sessions_dir, now_ms);
    history.merge_mcp(&mcp.daily, local_day(now_ms));
    let mut snapshot = Snapshot {
        at_ms: now_ms,
        mcp,
        history,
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

/// Read the newest session files into the page's history. A file that cannot
/// be parsed is counted as unreadable rather than as an empty conversation.
pub fn collect_history(sessions_dir: &Path, now_ms: i64) -> HistoryStats {
    let today = local_day(now_ms);
    let first = today - (HEATMAP_DAYS as i64 - 1);
    let days: Vec<DayActivity> = (first..=today)
        .map(|day| DayActivity {
            day,
            ..DayActivity::default()
        })
        .collect();
    let mut history = HistoryStats::with_days(sessions_dir.is_dir(), days);

    let Ok(entries) = std::fs::read_dir(sessions_dir) else {
        history.finalize(today);
        return history;
    };
    let mut files: Vec<(i64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        let modified_ms = entry
            .metadata()
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|when| when.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|since| since.as_millis().min(i64::MAX as u128) as i64)
            .unwrap_or(0);
        files.push((modified_ms, path));
    }
    history.found = files.len();
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    files.truncate(MAX_HISTORY_SESSIONS);
    history.truncated = history.found > files.len();

    let mut by_day: BTreeMap<i64, DayActivity> = BTreeMap::new();
    let mut models: BTreeMap<(String, String), ModelRow> = BTreeMap::new();
    let mut recent: Vec<(i64, RecentSession)> = Vec::new();

    for (modified_ms, path) in &files {
        let Ok(session) = Session::load(path) else {
            history.unreadable += 1;
            continue;
        };
        history.scanned += 1;
        history.sessions += 1;
        history.messages += session.messages.len() as u64;
        history.edits += session.writes.len() as u64;
        history.checkpoints += session.checkpoints.len() as u64;
        history.turns += session.receipts.len() as u64;
        if session.created_ms > 0
            && (history.first_ms == 0 || session.created_ms < history.first_ms)
        {
            history.first_ms = session.created_ms;
        }

        let mut session_days: BTreeSet<i64> = BTreeSet::new();
        for message in &session.messages {
            if message.at_ms > 0 && (history.first_ms == 0 || message.at_ms < history.first_ms) {
                history.first_ms = message.at_ms;
            }
            let day = local_day(message.at_ms);
            session_days.insert(day);
            let entry = day_entry(&mut by_day, day);
            entry.messages += 1;
        }
        for write in &session.writes {
            let day = local_day(write.at_ms);
            session_days.insert(day);
            day_entry(&mut by_day, day).edits += 1;
        }
        for checkpoint in &session.checkpoints {
            let day = local_day(checkpoint.at_ms);
            session_days.insert(day);
            day_entry(&mut by_day, day).checkpoints += 1;
        }

        let mut session_tokens = 0u64;
        for receipt in &session.receipts {
            let day = local_day(receipt.at_ms);
            session_days.insert(day);
            let tokens = receipt.input_tokens.saturating_add(receipt.output_tokens);
            session_tokens = session_tokens.saturating_add(tokens);
            history.tokens_in = history.tokens_in.saturating_add(receipt.input_tokens);
            history.tokens_out = history.tokens_out.saturating_add(receipt.output_tokens);
            if let Some(cost) = receipt.cost_micros {
                history.cost_micros = history.cost_micros.saturating_add(cost);
                history.priced_turns += 1;
            }
            let entry = day_entry(&mut by_day, day);
            entry.turns += 1;
            entry.tokens = entry.tokens.saturating_add(tokens);
            if let Some(cost) = receipt.cost_micros {
                entry.cost_micros = entry.cost_micros.saturating_add(cost);
            }

            let provider = receipt
                .provider_id
                .clone()
                .or_else(|| receipt.context_window_provider.clone())
                .unwrap_or_default();
            let model = receipt
                .context_window_model
                .clone()
                .unwrap_or_else(|| session.model.clone());
            let label = if provider.is_empty() {
                model.clone()
            } else {
                format!("{provider}/{model}")
            };
            let row = models.entry((provider, model)).or_insert_with(|| ModelRow {
                label,
                ..ModelRow::default()
            });
            row.turns += 1;
            row.tokens = row.tokens.saturating_add(tokens);
            if let Some(cost) = receipt.cost_micros {
                row.cost_micros = row.cost_micros.saturating_add(cost);
            }
        }

        for day in session_days {
            day_entry(&mut by_day, day).sessions += 1;
        }

        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("session")
            .to_string();
        recent.push((
            *modified_ms,
            RecentSession {
                name,
                title: crate::session::title_of(&session),
                model: session.model,
                modified_ms: *modified_ms,
                messages: session.messages.len() as u64,
                tokens: session_tokens,
            },
        ));
    }

    for (day, activity) in by_day {
        if let Some(entry) = history.days.iter_mut().find(|entry| entry.day == day) {
            *entry = activity;
        }
    }
    let mut models: Vec<ModelRow> = models.into_values().collect();
    models.sort_by(|a, b| {
        b.tokens
            .cmp(&a.tokens)
            .then_with(|| b.turns.cmp(&a.turns))
            .then_with(|| a.label.cmp(&b.label))
    });
    models.truncate(5);
    history.models = models;

    recent.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    history.recent = recent
        .into_iter()
        .take(RECENT_SESSIONS)
        .map(|(_, row)| row)
        .collect();

    history.finalize(today);
    history
}

fn day_entry(map: &mut BTreeMap<i64, DayActivity>, day: i64) -> &mut DayActivity {
    map.entry(day).or_insert_with(|| DayActivity {
        day,
        ..DayActivity::default()
    })
}

// ── Calendar helpers ──────────────────────────────────────────────────────
// A day is a local civil date, not a UTC instant: the person reading the page
// worked in their own timezone. These helpers are shared with the renderer so
// the labels and the buckets cannot disagree.

fn epoch() -> NaiveDate {
    NaiveDate::from_ymd_opt(1970, 1, 1).expect("1970-01-01 is a valid date")
}

/// The local civil day for a timestamp, as days since 1970-01-01.
pub fn local_day(ms: i64) -> i64 {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|utc| utc.with_timezone(&Local).date_naive())
        .map(|date| date.signed_duration_since(epoch()).num_days())
        .unwrap_or(0)
}

/// The date a day index names.
pub fn date_for_day(day: i64) -> NaiveDate {
    epoch() + TimeDelta::days(day)
}

/// Monday = 0, matching the heatmap's row order.
pub fn weekday_index(date: NaiveDate) -> usize {
    date.weekday().num_days_from_monday() as usize
}

pub fn month_abbr(month: u32) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "???",
    }
}

pub fn weekday_name(day: i64) -> &'static str {
    match weekday_index(date_for_day(day)) {
        0 => "Monday",
        1 => "Tuesday",
        2 => "Wednesday",
        3 => "Thursday",
        4 => "Friday",
        5 => "Saturday",
        _ => "Sunday",
    }
}

/// `Dec 4`, with no leading zero: a caption, not a sortable timestamp.
pub fn day_label(day: i64) -> String {
    let date = date_for_day(day);
    format!("{} {}", month_abbr(date.month()), date.day())
}

/// `Dec 4, 2026`.
pub fn full_day_label(day: i64) -> String {
    let date = date_for_day(day);
    format!(
        "{} {}, {}",
        month_abbr(date.month()),
        date.day(),
        date.year()
    )
}

/// A single-line summary for the compact stats view: `stats sessions=<s>
/// turns=<t>`. Pure — no clock, no files, no formatting state — so the same two
/// counts always render the same string.
pub fn render_stats_summary(sessions: usize, turns: usize) -> String {
    format!("stats sessions={sessions} turns={turns}")
}

/// Sum `(sessions, turns)` rows column by column. Pure — no clock, no files,
/// no formatting state — with saturating addition so one oversized count
/// cannot wrap the total. An empty slice is `(0, 0)`.
pub fn stats_totals(rows: &[(u64, u64)]) -> (u64, u64) {
    let mut sessions = 0u64;
    let mut turns = 0u64;
    for &(row_sessions, row_turns) in rows {
        sessions = sessions.saturating_add(row_sessions);
        turns = turns.saturating_add(row_turns);
    }
    (sessions, turns)
}

#[cfg(test)]
mod tests {
    use super::*;
    use memnoth_session::{Message, Role, TurnReceipt};

    const DAY_MS: i64 = 24 * 60 * 60 * 1000;

    fn receipt(at_ms: i64, input: u64, output: u64) -> TurnReceipt {
        let value = serde_json::json!({
            "at_ms": at_ms,
            "total_tokens": 10,
            "prefix_hash": "fixture",
            "layer_tokens": [1, 2, 3, 4],
            "pieces": 4,
            "input_tokens": input,
            "output_tokens": output,
            "cache_read_tokens": 0,
            "cache_write_tokens": 0,
            "cost_micros": 500
        });
        serde_json::from_value(value).expect("receipt fixture")
    }

    fn fixture_session(now: i64) -> Session {
        let mut session = Session::new("claude-sonnet-4-5");
        session.id = "fixture".into();
        session.created_ms = now - 3 * DAY_MS;
        session.messages.push(Message {
            role: Role::User,
            content: "what changed?".into(),
            at_ms: now - 3 * DAY_MS,
        });
        session.messages.push(Message {
            role: Role::Assistant,
            content: "a fact".into(),
            at_ms: now - 2 * DAY_MS,
        });
        session.receipts.push(receipt(now - 2 * DAY_MS, 120, 30));
        session
    }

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
        assert_eq!(stats.hourly24[23], 3);
        assert_eq!(stats.p95_ms, 10);
        assert_eq!(stats.recent.len(), 3);
        assert_eq!(stats.recent[0].tool, "mem_search");
        assert_eq!(stats.daily.len(), 1);
    }

    #[test]
    fn calls_are_ranked_by_calling_agent() {
        let dir = tempfile::tempdir().unwrap();
        let now = 12 * 60 * 60 * 1000i64;
        let lines = [
            format!(
                r#"{{"schema":2,"call_id":"a","client":"claude-code","at_ms":{},"tool":"kg_search","ok":true,"ms":4}}"#,
                now - 1
            ),
            format!(
                r#"{{"schema":2,"call_id":"b","client":"claude-code","at_ms":{},"tool":"mem_search","ok":true,"ms":6}}"#,
                now - 2
            ),
            format!(r#"{{"at_ms":{},"tool":"kg_status","ok":true,"ms":1}}"#, now),
        ];
        std::fs::write(activity_path(dir.path()), lines.join("\n")).unwrap();
        let stats = read_mcp(dir.path(), now);
        assert_eq!(stats.top_clients[0], ("claude-code".to_string(), 2));
        assert_eq!(stats.top_clients[1], ("unknown".to_string(), 1));
    }

    #[test]
    fn a_session_counts_only_calls_against_its_own_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let now = 12 * 60 * 60 * 1000i64;
        let mine = super::workspace_key(dir.path());
        let lines = [
            format!(
                r#"{{"schema":2,"workspace":"{mine}","at_ms":{now},"tool":"kg_search","ok":true,"ms":4}}"#
            ),
            format!(
                r#"{{"schema":2,"workspace":"other","at_ms":{now},"tool":"mem_search","ok":true,"ms":6}}"#
            ),
        ];
        std::fs::write(activity_path(&home), lines.join("\n")).unwrap();
        let stats = read_mcp_since_in(&home, now, None, Some(&mine));
        assert_eq!(stats.calls, 1);
        assert_eq!(stats.top_tools[0].0, "kg_search");
    }

    #[test]
    fn a_published_zero_is_not_the_same_as_a_missing_day() {
        let dir = tempfile::tempdir().unwrap();
        let now = 10 * DAY_MS;
        std::fs::write(
            activity_path(dir.path()),
            format!(r#"{{"at_ms":{now},"tool":"kg_search","ok":true,"ms":1}}"#),
        )
        .unwrap();
        let stats = read_mcp(dir.path(), now);
        assert_eq!(stats.daily.values().map(|d| d.calls).sum::<u64>(), 1);
        assert!(!stats.daily.contains_key(&0));
    }

    #[test]
    fn history_counts_each_recorded_thing_once() {
        let dir = tempfile::tempdir().unwrap();
        let now = 1_700_000_000_000i64;
        fixture_session(now).save(dir.path()).unwrap();
        let history = collect_history(dir.path(), now);
        assert!(history.present);
        assert_eq!(history.sessions, 1);
        assert_eq!(history.messages, 2);
        assert_eq!(history.turns, 1);
        assert_eq!(history.tokens_in, 120);
        assert_eq!(history.tokens_out, 30);
        assert_eq!(history.tokens(), 150);
        assert_eq!(history.cost_micros, 500);
        assert_eq!(history.priced_turns, 1);
        assert_eq!(history.recent.len(), 1);
        assert_eq!(history.recent[0].name, "fixture");
        assert_eq!(history.recent[0].title, "what changed?");
        assert_eq!(history.recent[0].tokens, 150);
        assert!(
            history
                .models
                .iter()
                .any(|row| row.label == "claude-sonnet-4-5"),
            "model mix: {:?}",
            history.models
        );
        let days_messages: u64 = history.days.iter().map(|day| day.messages).sum();
        assert_eq!(days_messages, 2);
        assert!(history.active_days >= 2);
    }

    #[test]
    fn the_window_is_exactly_the_heatmap_and_ends_today() {
        let dir = tempfile::tempdir().unwrap();
        let now = 1_700_000_000_000i64;
        let history = collect_history(&dir.path().join("sessions"), now);
        assert!(!history.present);
        assert_eq!(history.days.len(), HEATMAP_DAYS);
        assert_eq!(history.days.last().map(|day| day.day), Some(local_day(now)));
        let expected_first = local_day(now) - (HEATMAP_DAYS as i64 - 1);
        assert_eq!(history.days[0].day, expected_first);
        assert!(
            history
                .days
                .windows(2)
                .all(|pair| pair[1].day == pair[0].day + 1)
        );
    }

    #[test]
    fn a_streak_survives_a_day_that_has_not_happened_yet() {
        let today = 10;
        let mut days: Vec<DayActivity> = (5..=10)
            .map(|day| DayActivity {
                day,
                ..DayActivity::default()
            })
            .collect();
        for day in [7, 8, 9] {
            days[(day - 5) as usize].messages = 1;
        }
        let mut history = HistoryStats::with_days(true, days);
        history.finalize(today);
        assert_eq!(history.current_streak, 3, "yesterday still counts");
        assert_eq!(history.best_streak, 3);

        history.days[5].messages = 1; // today
        history.finalize(today);
        assert_eq!(history.current_streak, 4);
    }

    #[test]
    fn a_gap_breaks_the_run_and_the_best_run_is_kept() {
        let today = 4;
        let mut days: Vec<DayActivity> = (0..=4)
            .map(|day| DayActivity {
                day,
                ..DayActivity::default()
            })
            .collect();
        for day in [0, 1, 2] {
            days[day as usize].edits = 1;
        }
        days[4].mcp_calls = 1;
        let mut history = HistoryStats::with_days(true, days);
        history.finalize(today);
        assert_eq!(history.current_streak, 1);
        assert_eq!(history.best_streak, 3);
        assert_eq!(history.active_days, 4);
    }

    #[test]
    fn an_mcp_only_day_still_counts_as_active() {
        let today = 2;
        let days: Vec<DayActivity> = (0..=today)
            .map(|day| DayActivity {
                day,
                ..DayActivity::default()
            })
            .collect();
        let mut history = HistoryStats::with_days(true, days);
        history.merge_mcp(
            &BTreeMap::from([(
                today,
                DayMcp {
                    calls: 3,
                    errors: 1,
                },
            )]),
            today,
        );
        assert_eq!(history.current_streak, 1);
        assert_eq!(history.day(today).unwrap().mcp_errors, 1);
    }

    #[test]
    fn percentiles_are_nearest_rank_and_never_panic_on_empty() {
        assert_eq!(percentile(&[], 0.95), 0);
        assert_eq!(percentile(&[5], 0.95), 5);
        assert_eq!(percentile(&[1, 2, 3, 4, 5], 0.95), 5);
        assert_eq!(percentile(&[10, 20, 30], 0.95), 30);
    }

    #[test]
    fn date_labels_use_the_reader_s_weekday() {
        // 1970-01-01 was a Thursday.
        assert_eq!(weekday_name(0), "Thursday");
        assert_eq!(day_label(0), "Jan 1");
        assert_eq!(full_day_label(0), "Jan 1, 1970");
        assert_eq!(weekday_index(date_for_day(0)), 3);
    }

    #[test]
    fn render_stats_summary_formats_exact_single_lines() {
        assert_eq!(render_stats_summary(0, 0), "stats sessions=0 turns=0");
        assert_eq!(render_stats_summary(1, 2), "stats sessions=1 turns=2");
        assert_eq!(render_stats_summary(12, 340), "stats sessions=12 turns=340");
        let line = render_stats_summary(7, 9);
        assert_eq!(line.lines().count(), 1);
        assert!(!line.contains('\n'));
    }

    #[test]
    fn stats_totals_sums_each_column_with_saturating_addition() {
        type TotalsCase = (&'static [(u64, u64)], (u64, u64));
        let cases: &[TotalsCase] = &[
            (&[], (0, 0)),
            (&[(3, 5)], (3, 5)),
            (&[(1, 2), (10, 20), (100, 200)], (111, 222)),
            (&[(u64::MAX, u64::MAX), (1, 1)], (u64::MAX, u64::MAX)),
            (&[(u64::MAX - 1, 0), (1, u64::MAX)], (u64::MAX, u64::MAX)),
        ];
        for &(rows, expected) in cases {
            assert_eq!(stats_totals(rows), expected, "rows: {rows:?}");
        }
    }
}
