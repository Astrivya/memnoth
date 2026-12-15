//! Live MCP traffic: a pure reader over the server's activity journal.
//!
//! The MCP server appends one `v: 1` JSON line per finished tool call to
//! `<memnoth home>/mcp/activity.jsonl` (-rotated siblings `activity.1.jsonl`
//! and `activity.2.jsonl` sit beside it). This module owns everything about
//! that file except writing it: parsing, tailing with rotation, window
//! statistics, and the follow/selection state machine the Live tab drives.
//! Nothing here touches an `App` or a terminal, and every time-based
//! statistic takes `now_ms` from its caller, so the tests run on fixture
//! timestamps with no wall clock.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// How many parsed events the reader keeps; older ones drop off the front.
pub const MAX_RETAINED: usize = 1000;

/// The current journal file name inside the journal directory.
pub const JOURNAL_FILE: &str = "activity.jsonl";
/// The previous journal generation, kept beside the current file.
pub const ROTATED_FILE_1: &str = "activity.1.jsonl";
/// The oldest kept journal generation.
pub const ROTATED_FILE_2: &str = "activity.2.jsonl";

/// The outcome of one journalled call: `"ok"` or `"error"` on disk. Any
/// other status word makes the line malformed for this reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveStatus {
    /// The call finished without an error.
    Ok,
    /// The call failed; the event may carry an `error` text.
    Error,
}

impl LiveStatus {
    /// The word the journal writes.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
        }
    }

    /// Whether the call succeeded.
    pub fn is_ok(self) -> bool {
        matches!(self, Self::Ok)
    }
}

/// One parsed journal line.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveEvent {
    /// When the call finished, milliseconds since the Unix epoch.
    pub ts_ms: i64,
    /// Process id of the server that journalled the call.
    pub pid: u32,
    /// Host name from the handshake, or `None` before one named a client.
    pub client: Option<String>,
    /// Client-reported version, when the handshake supplied one.
    pub client_version: Option<String>,
    /// The MCP tool name, exactly as `tools/call` named it.
    pub tool: String,
    /// Sorted top-level argument keys; values never ride along by default.
    pub args_keys: Vec<String>,
    /// Serialized length of the arguments, in bytes.
    pub args_bytes: u64,
    /// Clipped argument values, only when the server opted into values.
    pub args_preview: Option<String>,
    /// Whether the call succeeded.
    pub status: LiveStatus,
    /// Wall-clock duration of the handler, in milliseconds.
    pub latency_ms: u64,
    /// Call-receipt hash or minted id, when the dispatch produced one.
    pub receipt: Option<String>,
    /// First line of the error text on failure, when one was recorded.
    pub error: Option<String>,
}

/// The client as drawn on screen: the recorded name, or `—` when the call
/// predates a handshake. No client name is invented for an anonymous call.
pub fn client_label(event: &LiveEvent) -> &str {
    event.client.as_deref().unwrap_or("—")
}

fn optional_string(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<String> {
    match object.get(key) {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => value.as_str().map(str::to_string),
    }
}

/// Parse one journal line. Malformed lines, non-objects, a future schema
/// version, and unknown status words all become `None` so the caller can
/// skip them silently; fields this reader does not know are ignored.
pub fn parse_line(line: &str) -> Option<LiveEvent> {
    let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let object = value.as_object()?;
    if object.get("v").and_then(serde_json::Value::as_i64) != Some(1) {
        return None;
    }
    let ts_ms = object.get("ts_ms")?.as_i64()?;
    let tool = object.get("tool")?.as_str()?;
    if tool.is_empty() {
        return None;
    }
    let status = match object.get("status")?.as_str()? {
        "ok" => LiveStatus::Ok,
        "error" => LiveStatus::Error,
        _ => return None,
    };
    let args_keys = match object.get("args_keys") {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    Some(LiveEvent {
        ts_ms,
        pid: object
            .get("pid")
            .and_then(serde_json::Value::as_u64)
            .and_then(|pid| u32::try_from(pid).ok())
            .unwrap_or(0),
        client: optional_string(object, "client"),
        client_version: optional_string(object, "client_version"),
        tool: tool.to_string(),
        args_keys,
        args_bytes: object
            .get("args_bytes")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        args_preview: optional_string(object, "args_preview"),
        status,
        latency_ms: object
            .get("latency_ms")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        receipt: optional_string(object, "receipt"),
        error: optional_string(object, "error"),
    })
}

/// The three journal paths inside `dir`, oldest first: `activity.2.jsonl`,
/// `activity.1.jsonl`, then the current `activity.jsonl`.
pub fn journal_paths(dir: &Path) -> [PathBuf; 3] {
    [
        dir.join(ROTATED_FILE_2),
        dir.join(ROTATED_FILE_1),
        dir.join(JOURNAL_FILE),
    ]
}

/// Tails the journal directory, keeping the newest [`MAX_RETAINED`] events.
///
/// Offsets are tracked per file. The first poll ingests the rotated siblings
/// oldest-first and then the current file; later polls append only what the
/// current file gained. When the current file shrinks the writer has rotated
/// (renamed current to `.1`, `.1` to `.2`), so the reader resets the current
/// offset and fast-forwards past the siblings — their bytes were already
/// ingested from the current file before the rename. Only complete lines
/// (those ending in `\n`) are consumed, so a line still being written waits
/// for the next poll instead of parsing as malformed.
#[derive(Debug, Default)]
pub struct JournalReader {
    dir: Option<PathBuf>,
    events: Vec<LiveEvent>,
    /// Byte offset consumed per slot, oldest sibling first, current last.
    offsets: [u64; 3],
    /// Whether the rotated siblings have had their one ingest at open.
    seeded: bool,
}

impl JournalReader {
    /// A reader over `dir` (the `<memnoth home>/mcp` directory).
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir: Some(dir),
            ..Self::default()
        }
    }

    /// Point the reader at a different directory, forgetting offsets and
    /// retained events. A no-op when the directory is already current.
    pub fn set_dir(&mut self, dir: PathBuf) {
        if self.dir.as_deref() == Some(dir.as_path()) {
            return;
        }
        self.dir = Some(dir);
        self.events.clear();
        self.offsets = [0; 3];
        self.seeded = false;
    }

    /// The retained events, oldest first.
    pub fn events(&self) -> &[LiveEvent] {
        &self.events
    }

    /// Ingest whatever the journal gained since the last poll and return how
    /// many events were appended. A missing directory or file appends
    /// nothing; the next poll retries.
    pub fn poll(&mut self) -> usize {
        let Some(dir) = self.dir.clone() else {
            return 0;
        };
        let paths = journal_paths(&dir);
        let mut added = 0;
        if !self.seeded {
            for (slot, path) in paths.iter().enumerate() {
                added += self.read_slot(path, slot);
            }
            self.seeded = true;
            return added;
        }
        let current_len = file_len(&paths[2]);
        if current_len < self.offsets[2] {
            // Rotation or truncation. The siblings now hold bytes already
            // ingested from the current file, so skip to their ends rather
            // than reading the same calls a second time.
            self.offsets[2] = 0;
            self.offsets[0] = file_len(&paths[0]);
            self.offsets[1] = file_len(&paths[1]);
        }
        added += self.read_slot(&paths[2], 2);
        added
    }

    /// Append the complete lines of one file past its consumed offset.
    fn read_slot(&mut self, path: &Path, slot: usize) -> usize {
        let len = match std::fs::metadata(path) {
            Ok(meta) => meta.len(),
            Err(_) => return 0,
        };
        if len < self.offsets[slot] {
            self.offsets[slot] = 0;
        }
        if len == self.offsets[slot] {
            return 0;
        }
        let mut file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(_) => return 0,
        };
        if file.seek(SeekFrom::Start(self.offsets[slot])).is_err() {
            return 0;
        }
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() {
            return 0;
        }
        // Only lines the writer finished (newline-terminated) are consumed;
        // a trailing partial line stays for the next poll.
        let complete = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        if complete == 0 {
            return 0;
        }
        self.offsets[slot] += complete as u64;
        let text = String::from_utf8_lossy(&bytes[..complete]);
        let mut added = 0;
        for line in text.lines() {
            if let Some(event) = parse_line(line) {
                self.events.push(event);
                added += 1;
            }
        }
        if self.events.len() > MAX_RETAINED {
            let excess = self.events.len() - MAX_RETAINED;
            self.events.drain(..excess);
        }
        added
    }
}

fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |meta| meta.len())
}

/// Failed calls in the retained window.
pub fn error_count(events: &[LiveEvent]) -> usize {
    events
        .iter()
        .filter(|event| event.status == LiveStatus::Error)
        .count()
}

/// Mean handler latency over the window, in milliseconds; `0.0` when empty.
pub fn avg_latency_ms(events: &[LiveEvent]) -> f64 {
    if events.is_empty() {
        return 0.0;
    }
    let total: u64 = events.iter().map(|event| event.latency_ms).sum();
    total as f64 / events.len() as f64
}

/// Calls per named client. Anonymous calls (`client: null`) are counted
/// under no chip: the screen shows them in the unfiltered stream without
/// inventing a client name for them.
pub fn per_client_counts(events: &[LiveEvent]) -> BTreeMap<String, usize> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for event in events {
        if let Some(client) = &event.client {
            *counts.entry(client.clone()).or_default() += 1;
        }
    }
    counts
}

/// Distinct named clients in the window.
pub fn host_count(events: &[LiveEvent]) -> usize {
    per_client_counts(events).len()
}

/// Calls in the last 60 seconds before `now_ms`. A future-dated event
/// (clock skew) counts as happening now rather than vanishing.
pub fn requests_per_minute(events: &[LiveEvent], now_ms: i64) -> usize {
    events
        .iter()
        .filter(|event| age_ms(event.ts_ms, now_ms) < 60_000)
        .count()
}

fn age_ms(ts_ms: i64, now_ms: i64) -> i64 {
    now_ms.saturating_sub(ts_ms).max(0)
}

/// Twenty sparkline glyphs for the last 60 seconds: one bucket per 3
/// seconds, oldest first, scaled to the busiest bucket. An empty window is
/// twenty baseline glyphs.
pub fn sparkline(events: &[LiveEvent], now_ms: i64) -> String {
    const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let mut buckets = [0usize; 20];
    for event in events {
        let age = age_ms(event.ts_ms, now_ms);
        if age < 60_000 {
            // Bucket 0 counts the newest 3 seconds; drawn oldest-first it
            // lands at the right-hand end.
            buckets[19 - (age / 3_000) as usize] += 1;
        }
    }
    let max = buckets.iter().copied().max().unwrap_or(0);
    buckets
        .iter()
        .map(|count| {
            if *count == 0 || max == 0 {
                LEVELS[0]
            } else {
                let scaled = (*count as f64 / max as f64 * 7.0).ceil() as usize;
                LEVELS[scaled.clamp(1, 7)]
            }
        })
        .collect()
}

/// `HH:MM:SS` for an epoch-millisecond stamp at a fixed UTC offset, in
/// seconds. Pure arithmetic, so a test can pin the offset instead of
/// depending on the machine's time zone.
pub fn format_hms(ts_ms: i64, offset_secs: i32) -> String {
    let secs = ts_ms.div_euclid(1_000) + i64::from(offset_secs);
    let day = secs.rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", day / 3_600, day % 3_600 / 60, day % 60)
}

/// One stream row: `HH:MM:SS ●/✗ client tool latency ✓/✗`. The leading
/// glyph and the trailing mark both state the outcome; the word form is
/// one keypress of expansion away in the detail block.
pub fn row_text(event: &LiveEvent, offset_secs: i32) -> String {
    let (leading, trailing) = match event.status {
        LiveStatus::Ok => ('●', '✓'),
        LiveStatus::Error => ('✗', '✗'),
    };
    format!(
        "{} {leading} {} {} {}ms {trailing}",
        format_hms(event.ts_ms, offset_secs),
        client_label(event),
        event.tool,
        event.latency_ms
    )
}

/// The detail fields for one event, in display order. Argument values appear
/// only when the person asked to see them (`values_visible`): the preview
/// text when the server recorded one, and `values hidden by server` when it
/// recorded none — those are different facts and must not share a line.
pub fn detail_fields(event: &LiveEvent, values_visible: bool) -> Vec<(&'static str, String)> {
    let mut fields = vec![
        (
            "Receipt",
            event.receipt.clone().unwrap_or_else(|| "—".to_string()),
        ),
        (
            "Client version",
            event
                .client_version
                .clone()
                .unwrap_or_else(|| "—".to_string()),
        ),
        (
            "Args",
            if event.args_keys.is_empty() {
                "—".to_string()
            } else {
                event.args_keys.join(", ")
            },
        ),
        ("Args bytes", event.args_bytes.to_string()),
    ];
    if values_visible {
        let value = match &event.args_preview {
            Some(preview) => preview.clone(),
            None => "values hidden by server".to_string(),
        };
        fields.push(("Values", value));
    }
    if event.status == LiveStatus::Error {
        fields.push((
            "Error",
            event.error.clone().unwrap_or_else(|| "—".to_string()),
        ));
    }
    fields
}

/// The empty-stream sentence for the current filter, or `None` when the
/// filtered view has rows. No journal at all and "this client has not called
/// yet" are different facts, so they never share a sentence.
pub fn empty_message(total: usize, filter: Option<&str>) -> Option<String> {
    if total == 0 {
        return Some("No MCP traffic yet — connect a host in the Connect host tab.".to_string());
    }
    filter.map(|client| format!("No traffic from {client} yet."))
}

/// Selection and follow state for the Live tab, over a [`JournalReader`].
///
/// `follow` means the selection rides the newest event as polls append.
/// Scrolling above the newest event pauses it; `End` (or toggling pause back
/// on) resumes. The selection indexes the filtered view, never the raw
/// retained window, so a filter change re-clamps it here.
#[derive(Debug, Default)]
pub struct LiveState {
    reader: JournalReader,
    filter: Option<String>,
    follow: bool,
    selected: usize,
    detail_open: bool,
    values_visible: bool,
}

impl LiveState {
    /// A live state over the journal directory `dir`, following the newest
    /// event once the first poll lands.
    pub fn new(dir: PathBuf) -> Self {
        Self {
            reader: JournalReader::new(dir),
            follow: true,
            ..Self::default()
        }
    }

    /// A state over pre-parsed events with no directory behind it, for tests
    /// that drive the follow machine without a journal file.
    #[cfg(test)]
    pub fn from_events(events: Vec<LiveEvent>) -> Self {
        let selected = events.len().saturating_sub(1);
        Self {
            reader: JournalReader {
                events,
                seeded: true,
                ..JournalReader::default()
            },
            follow: true,
            selected,
            ..Self::default()
        }
    }

    /// Point the underlying reader at `dir` (see [`JournalReader::set_dir`]).
    pub fn set_dir(&mut self, dir: PathBuf) {
        self.reader.set_dir(dir);
        self.clamp_selection();
    }

    /// Ingest new journal lines, then keep the selection where the follow
    /// state says it belongs. Returns how many events were appended.
    pub fn poll(&mut self) -> usize {
        let added = self.reader.poll();
        self.clamp_selection();
        added
    }

    /// The retained window, oldest first, before any client filter.
    pub fn events(&self) -> &[LiveEvent] {
        self.reader.events()
    }

    /// The retained events the current filter shows, oldest first.
    pub fn filtered(&self) -> Vec<&LiveEvent> {
        self.reader
            .events()
            .iter()
            .filter(|event| match &self.filter {
                None => true,
                Some(client) => event.client.as_deref() == Some(client.as_str()),
            })
            .collect()
    }

    /// How many events the current filter shows.
    pub fn filtered_len(&self) -> usize {
        self.filtered().len()
    }

    /// Index of the selected event within the filtered view.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The selected event, when the filtered view is non-empty.
    pub fn selected_event(&self) -> Option<&LiveEvent> {
        self.filtered().get(self.selected).copied()
    }

    /// Whether the selection is riding the newest event.
    pub fn is_following(&self) -> bool {
        self.follow
    }

    /// The active client filter; `None` shows every client.
    pub fn filter(&self) -> Option<&str> {
        self.filter.as_deref()
    }

    /// Filter chips derived from the retained window: `All` first with the
    /// retained total, then one chip per named client in name order.
    pub fn chips(&self) -> Vec<(Option<String>, usize)> {
        let mut chips = vec![(None, self.reader.events().len())];
        chips.extend(
            per_client_counts(self.reader.events())
                .into_iter()
                .map(|(client, count)| (Some(client), count)),
        );
        chips
    }

    /// The sentence an empty stream earns, or `None` when rows are showing.
    pub fn empty_message(&self) -> Option<String> {
        if self.filtered_len() > 0 {
            return None;
        }
        empty_message(self.reader.events().len(), self.filter.as_deref()).or_else(|| {
            Some("No MCP traffic yet — connect a host in the Connect host tab.".to_string())
        })
    }

    /// Move the selection by `delta` rows within the filtered view, clamped
    /// (the stream does not wrap: past the newest is the newest). Landing
    /// above the newest event pauses following.
    pub fn move_by(&mut self, delta: isize) {
        let len = self.filtered_len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, len as isize - 1) as usize;
        if self.selected + 1 < len {
            self.follow = false;
        }
    }

    /// Select the oldest shown event and pause following.
    pub fn jump_home(&mut self) {
        let len = self.filtered_len();
        self.selected = 0;
        if len > 1 {
            self.follow = false;
        }
    }

    /// Select the newest shown event and resume following.
    pub fn jump_end(&mut self) {
        self.follow = true;
        self.selected = self.filtered_len().saturating_sub(1);
    }

    /// Toggle following. Resuming jumps to the newest event; pausing leaves
    /// the selection where it stands.
    pub fn toggle_pause(&mut self) {
        self.follow = !self.follow;
        if self.follow {
            self.selected = self.filtered_len().saturating_sub(1);
        }
    }

    /// Select the filtered row at `index` (a click). Selecting above the
    /// newest row pauses following, exactly like scrolling up.
    pub fn select(&mut self, index: usize) {
        let len = self.filtered_len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = index.min(len - 1);
        if self.selected + 1 < len {
            self.follow = false;
        }
    }

    /// Show only `filter`'s calls (`None` shows every client), keeping the
    /// selection inside the new view.
    pub fn set_filter(&mut self, filter: Option<String>) {
        self.filter = filter;
        self.clamp_selection();
    }

    /// Advance the filter through the chips: `All`, then each named client
    /// in name order, then back to `All`.
    pub fn cycle_filter(&mut self) {
        let options: Vec<Option<String>> =
            self.chips().into_iter().map(|(filter, _)| filter).collect();
        let next = options
            .iter()
            .position(|option| option == &self.filter)
            .map(|index| options[(index + 1) % options.len()].clone())
            .unwrap_or(None);
        self.set_filter(next);
    }

    /// Whether the detail block under the stream is open.
    pub fn detail_open(&self) -> bool {
        self.detail_open
    }

    /// Open or close the detail block for the selected event.
    pub fn toggle_detail(&mut self) {
        self.detail_open = !self.detail_open;
    }

    /// Close the detail block without touching the selection.
    pub fn close_detail(&mut self) {
        self.detail_open = false;
    }

    /// Whether the person asked to see argument values in the detail block.
    pub fn values_visible(&self) -> bool {
        self.values_visible
    }

    /// Toggle argument-value visibility in the detail block.
    pub fn toggle_values(&mut self) {
        self.values_visible = !self.values_visible;
    }

    /// Back to the opening posture: following, detail closed, values hidden.
    /// The retained window and its reader offsets survive — reopening the
    /// tab must not re-read the journal from byte zero.
    pub fn reset_view(&mut self) {
        self.follow = true;
        self.detail_open = false;
        self.values_visible = false;
        self.clamp_selection();
    }

    fn clamp_selection(&mut self) {
        let len = self.filtered_len();
        if len == 0 {
            self.selected = 0;
        } else if self.follow {
            self.selected = len - 1;
        } else {
            self.selected = self.selected.min(len - 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn event(
        ts_ms: i64,
        client: Option<&str>,
        tool: &str,
        status: LiveStatus,
        latency_ms: u64,
    ) -> LiveEvent {
        LiveEvent {
            ts_ms,
            pid: 42,
            client: client.map(str::to_string),
            client_version: None,
            tool: tool.to_string(),
            args_keys: Vec::new(),
            args_bytes: 0,
            args_preview: None,
            status,
            latency_ms,
            receipt: None,
            error: None,
        }
    }

    fn journal_line(ts_ms: i64, client: Option<&str>, tool: &str) -> String {
        let client = match client {
            Some(name) => format!("\"{name}\""),
            None => "null".to_string(),
        };
        format!(
            "{{\"v\":1,\"ts_ms\":{ts_ms},\"pid\":7,\"client\":{client},\"client_version\":null,\
             \"tool\":\"{tool}\",\"args_keys\":[\"q\"],\"args_bytes\":9,\"args_preview\":null,\
             \"status\":\"ok\",\"latency_ms\":3,\"receipt\":\"rc_1\",\"error\":null}}"
        )
    }

    #[test]
    fn a_valid_line_parses_every_field() {
        let line = "{\"v\":1,\"ts_ms\":1700000000000,\"pid\":99,\"client\":\"Claude\",\"client_version\":\"1.2.3\",\"tool\":\"mem_search\",\"args_keys\":[\"query\",\"limit\"],\"args_bytes\":42,\"args_preview\":null,\"status\":\"error\",\"latency_ms\":17,\"receipt\":\"rc_abc\",\"error\":\"boom\",\"future_field\":true}";
        let parsed = parse_line(line).expect("a schema line must parse");
        assert_eq!(parsed.ts_ms, 1_700_000_000_000);
        assert_eq!(parsed.pid, 99);
        assert_eq!(parsed.client.as_deref(), Some("Claude"));
        assert_eq!(parsed.client_version.as_deref(), Some("1.2.3"));
        assert_eq!(parsed.tool, "mem_search");
        assert_eq!(parsed.args_keys, ["query", "limit"]);
        assert_eq!(parsed.args_bytes, 42);
        assert_eq!(parsed.args_preview, None);
        assert_eq!(parsed.status, LiveStatus::Error);
        assert_eq!(parsed.latency_ms, 17);
        assert_eq!(parsed.receipt.as_deref(), Some("rc_abc"));
        assert_eq!(parsed.error.as_deref(), Some("boom"));
    }

    #[test]
    fn malformed_future_and_mistyped_lines_are_skipped() {
        for line in [
            "not json at all",
            "",
            "[]",
            "{\"v\":2,\"ts_ms\":1,\"tool\":\"x\",\"status\":\"ok\"}",
            "{\"ts_ms\":1,\"tool\":\"x\",\"status\":\"ok\"}",
            "{\"v\":1,\"tool\":\"x\",\"status\":\"ok\"}",
            "{\"v\":1,\"ts_ms\":1,\"status\":\"ok\"}",
            "{\"v\":1,\"ts_ms\":1,\"tool\":\"x\",\"status\":\"pending\"}",
            "{\"v\":1,\"ts_ms\":\"soon\",\"tool\":\"x\",\"status\":\"ok\"}",
        ] {
            assert!(parse_line(line).is_none(), "must skip: {line}");
        }
        // Nullables may be absent entirely without losing the line.
        let sparse = parse_line("{\"v\":1,\"ts_ms\":5,\"tool\":\"now\",\"status\":\"ok\"}")
            .expect("required fields suffice");
        assert_eq!(sparse.client, None);
        assert_eq!(sparse.args_keys, Vec::<String>::new());
        assert_eq!(sparse.latency_ms, 0);
    }

    #[test]
    fn statistics_count_the_window_and_age_against_the_given_now() {
        let events = vec![
            event(NOW - 1_000, Some("claude"), "a", LiveStatus::Ok, 10),
            event(NOW - 59_999, Some("cursor"), "b", LiveStatus::Error, 20),
            event(NOW - 60_000, Some("claude"), "c", LiveStatus::Ok, 30),
            event(NOW + 5_000, None, "d", LiveStatus::Error, 40),
        ];
        assert_eq!(events.len(), 4);
        assert_eq!(error_count(&events), 2);
        assert_eq!(avg_latency_ms(&events), 25.0);
        assert_eq!(avg_latency_ms(&[]), 0.0);
        assert_eq!(
            per_client_counts(&events),
            BTreeMap::from([("claude".to_string(), 2), ("cursor".to_string(), 1)])
        );
        assert_eq!(host_count(&events), 2);
        // 59_999ms old is inside the minute, 60_000ms old is not, and the
        // future-dated call counts as now.
        assert_eq!(requests_per_minute(&events, NOW), 3);
    }

    #[test]
    fn the_sparkline_scales_twenty_three_second_buckets() {
        assert_eq!(sparkline(&[], NOW), "▁".repeat(20));
        let events = vec![
            event(NOW, Some("claude"), "a", LiveStatus::Ok, 1),
            event(NOW - 3_000, Some("claude"), "b", LiveStatus::Ok, 1),
            event(NOW - 3_000, Some("claude"), "c", LiveStatus::Ok, 1),
            event(NOW - 60_000, Some("claude"), "old", LiveStatus::Ok, 1),
        ];
        let line = sparkline(&events, NOW);
        assert_eq!(line.chars().count(), 20, "{line}");
        // Newest bucket holds 1 of a max of 2: ceil(1/2 * 7) = 4 -> '▅'.
        // The bucket 3s back holds the max -> '█'. The 60s-old call is out.
        assert!(line.ends_with("█▅"), "{line}");
        assert_eq!(line.matches('█').count(), 1, "{line}");
    }

    #[test]
    fn clock_formatting_applies_the_given_offset() {
        assert_eq!(format_hms(0, 0), "00:00:00");
        assert_eq!(format_hms(86_399_000, 0), "23:59:59");
        assert_eq!(format_hms(0, 19_800), "05:30:00");
        assert_eq!(format_hms(-1_000, 0), "23:59:59");
        let row = row_text(
            &event(0, Some("claude"), "mem_search", LiveStatus::Error, 12),
            0,
        );
        assert_eq!(row, "00:00:00 ✗ claude mem_search 12ms ✗");
        let ok = row_text(&event(0, None, "now", LiveStatus::Ok, 0), 0);
        assert_eq!(ok, "00:00:00 ● — now 0ms ✓");
    }

    #[test]
    fn detail_fields_gate_values_and_name_the_error() {
        let mut with_preview = event(0, Some("claude"), "t", LiveStatus::Error, 1);
        with_preview.args_preview = Some("{\"q\":\"hi\"}".to_string());
        with_preview.error = Some("nope".to_string());
        with_preview.receipt = Some("rc_1".to_string());

        let hidden = detail_fields(&with_preview, false);
        assert!(
            !hidden.iter().any(|(label, _)| *label == "Values"),
            "values stay out until v asks: {hidden:?}"
        );
        let shown = detail_fields(&with_preview, true);
        assert!(
            shown
                .iter()
                .any(|(label, value)| *label == "Values" && value == "{\"q\":\"hi\"}"),
            "{shown:?}"
        );
        assert!(
            shown
                .iter()
                .any(|(label, value)| *label == "Error" && value == "nope"),
            "{shown:?}"
        );

        let mut no_preview = event(0, Some("claude"), "t", LiveStatus::Ok, 1);
        no_preview.args_preview = None;
        let asked = detail_fields(&no_preview, true);
        assert!(
            asked
                .iter()
                .any(|(_, value)| value == "values hidden by server"),
            "a null preview after v must say the server hid it: {asked:?}"
        );
        assert!(
            !asked.iter().any(|(label, _)| *label == "Error"),
            "ok calls carry no error field: {asked:?}"
        );
    }

    #[test]
    fn empty_messages_distinguish_no_journal_from_no_match() {
        assert_eq!(
            empty_message(0, None).as_deref(),
            Some("No MCP traffic yet — connect a host in the Connect host tab.")
        );
        assert_eq!(
            empty_message(3, Some("cursor")).as_deref(),
            Some("No traffic from cursor yet.")
        );
        assert_eq!(empty_message(3, None), None);
    }

    #[test]
    fn the_reader_ingests_rotated_siblings_oldest_first_then_appends() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(
            root.join(ROTATED_FILE_2),
            format!("{}\n", journal_line(NOW - 30_000, Some("claude"), "oldest")),
        )
        .unwrap();
        std::fs::write(
            root.join(ROTATED_FILE_1),
            format!("{}\n", journal_line(NOW - 20_000, Some("claude"), "older")),
        )
        .unwrap();
        std::fs::write(
            root.join(JOURNAL_FILE),
            format!("{}\n", journal_line(NOW - 10_000, Some("claude"), "newest")),
        )
        .unwrap();

        let mut reader = JournalReader::new(root.to_path_buf());
        assert_eq!(reader.poll(), 3);
        let tools: Vec<&str> = reader.events().iter().map(|e| e.tool.as_str()).collect();
        assert_eq!(tools, ["oldest", "older", "newest"]);
        assert_eq!(reader.poll(), 0, "a second poll finds nothing new");

        // A half-written line waits for its newline.
        let current = root.join(JOURNAL_FILE);
        let mut text = std::fs::read_to_string(&current).unwrap();
        text.push_str(&journal_line(NOW, Some("claude"), "tail"));
        std::fs::write(&current, text).unwrap();
        assert_eq!(reader.poll(), 0, "an unterminated line is not consumed");
        let mut text = std::fs::read_to_string(&current).unwrap();
        text.push('\n');
        std::fs::write(&current, text).unwrap();
        assert_eq!(reader.poll(), 1);
        assert_eq!(reader.events().last().expect("tail").tool, "tail");
    }

    #[test]
    fn the_reader_survives_rotation_without_replaying_the_siblings() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let first = journal_line(NOW - 2_000, Some("claude"), "first");
        let second = journal_line(NOW - 1_000, Some("claude"), "second");
        std::fs::write(root.join(JOURNAL_FILE), format!("{first}\n{second}\n")).unwrap();
        let mut reader = JournalReader::new(root.to_path_buf());
        assert_eq!(reader.poll(), 2);

        // The writer rotates by rename: current becomes .1, a fresh current
        // starts. The renamed bytes were already ingested, so the poll must
        // append only the genuinely new line.
        std::fs::rename(root.join(JOURNAL_FILE), root.join(ROTATED_FILE_1)).unwrap();
        std::fs::write(
            root.join(JOURNAL_FILE),
            format!("{}\n", journal_line(NOW, Some("claude"), "third")),
        )
        .unwrap();
        assert_eq!(reader.poll(), 1);
        let tools: Vec<&str> = reader.events().iter().map(|e| e.tool.as_str()).collect();
        assert_eq!(tools, ["first", "second", "third"]);
    }

    #[test]
    fn the_reader_caps_the_retained_window_at_a_thousand() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let mut text = String::new();
        for index in 0..1_005 {
            text.push_str(&journal_line(
                NOW + i64::try_from(index).unwrap_or(0),
                Some("claude"),
                &format!("tool-{index}"),
            ));
            text.push('\n');
        }
        std::fs::write(root.join(JOURNAL_FILE), text).unwrap();
        let mut reader = JournalReader::new(root.to_path_buf());
        assert_eq!(reader.poll(), 1_005);
        assert_eq!(reader.events().len(), MAX_RETAINED);
        assert_eq!(reader.events()[0].tool, "tool-5");
    }

    #[test]
    fn scrolling_up_pauses_following_and_end_or_space_resumes() {
        let mut state = LiveState::from_events(vec![
            event(NOW - 2_000, Some("claude"), "a", LiveStatus::Ok, 1),
            event(NOW - 1_000, Some("claude"), "b", LiveStatus::Ok, 1),
            event(NOW, Some("claude"), "c", LiveStatus::Ok, 1),
        ]);
        assert!(state.is_following());
        assert_eq!(state.selected(), 2);

        state.move_by(-1);
        assert!(!state.is_following(), "above the newest pauses");
        assert_eq!(state.selected(), 1);
        state.move_by(1);
        assert!(
            !state.is_following(),
            "stepping back down does not resume by itself"
        );
        assert_eq!(state.selected(), 2);

        state.jump_end();
        assert!(state.is_following());
        state.toggle_pause();
        assert!(!state.is_following());
        assert_eq!(state.selected(), 2, "pausing leaves the selection put");
        state.toggle_pause();
        assert!(state.is_following());
        state.jump_home();
        assert_eq!(state.selected(), 0);
        assert!(!state.is_following());
        state.select(2);
        assert!(!state.is_following());
        assert_eq!(state.selected_event().expect("row c").tool, "c");
    }

    #[test]
    fn following_rides_new_appends_only_while_unpaused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(
            root.join(JOURNAL_FILE),
            format!("{}\n", journal_line(NOW - 1_000, Some("claude"), "one")),
        )
        .unwrap();
        let mut state = LiveState::new(root.to_path_buf());
        assert_eq!(state.poll(), 1);
        assert_eq!(state.selected(), 0);

        let append = |text: &str| {
            let mut current = std::fs::read_to_string(root.join(JOURNAL_FILE)).unwrap();
            current.push_str(text);
            current.push('\n');
            std::fs::write(root.join(JOURNAL_FILE), current).unwrap();
        };
        append(&journal_line(NOW, Some("claude"), "two"));
        assert_eq!(state.poll(), 1);
        assert_eq!(state.selected(), 1, "following rides the newest append");

        state.move_by(-1);
        append(&journal_line(NOW + 1_000, Some("claude"), "three"));
        assert_eq!(state.poll(), 1);
        assert_eq!(state.selected(), 0, "paused selection does not drift");
        assert_eq!(state.selected_event().expect("row one").tool, "one");

        state.jump_end();
        assert_eq!(state.selected(), 2);
        assert!(state.is_following());
    }

    #[test]
    fn the_client_filter_reclamps_and_cycles_through_the_chips() {
        let mut state = LiveState::from_events(vec![
            event(NOW - 2_000, Some("cursor"), "a", LiveStatus::Ok, 1),
            event(NOW - 1_000, Some("claude"), "b", LiveStatus::Ok, 1),
            event(NOW, Some("claude"), "c", LiveStatus::Ok, 1),
        ]);
        assert_eq!(
            state.chips(),
            vec![
                (None, 3),
                (Some("claude".to_string()), 2),
                (Some("cursor".to_string()), 1),
            ]
        );
        state.set_filter(Some("cursor".to_string()));
        assert_eq!(state.filtered_len(), 1);
        assert_eq!(state.selected(), 0);
        assert_eq!(state.selected_event().expect("cursor row").tool, "a");

        state.cycle_filter();
        assert_eq!(state.filter(), None, "after the last chip comes All");
        state.cycle_filter();
        assert_eq!(state.filter(), Some("claude"));
        assert_eq!(state.filtered_len(), 2);
        state.cycle_filter();
        assert_eq!(state.filter(), Some("cursor"));
        state.set_filter(Some("zed".to_string()));
        assert_eq!(state.filtered_len(), 0);
        assert_eq!(
            state.empty_message().as_deref(),
            Some("No traffic from zed yet.")
        );
    }
}
