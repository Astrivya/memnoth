//! Turn log and persistence — the session file format, with no runtime in it.
//!
//! A session is an append-only list of messages written as one JSON object per line under
//! `.memnoth/sessions/<id>.jsonl`. JSONL rather than a database on purpose: a crashed
//! session loses at most the last line, `tail -1` is a debugging tool, and `/resume` needs
//! no migration story.
//!
//! `save` rewrites the whole file. At session sizes (thousands of lines, not millions) that
//! is simpler and safer than seeking, and it makes a torn write detectable on load.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Who produced a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    System,
    Tool,
}

/// One message in the turn log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
    /// Milliseconds since the epoch, so a resumed session can show when each turn happened
    /// without a second file.
    pub at_ms: i64,
}

impl Message {
    pub fn new(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            at_ms: now_ms(),
        }
    }
}

/// The on-disk header. A separate line from the messages so a reader can identify a file
/// before parsing anything that could fail.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Header {
    pub version: u32,
    pub id: String,
    pub model: String,
    pub created_ms: i64,
    /// The control-plane project this session was reported under, when there
    /// was one. Additive and defaulted: sessions written before per-project
    /// attribution load with `None` rather than being refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Whether this session is incognito. Additive and defaulted: files
    /// written before the field existed load as `false`. A live incognito
    /// session is never saved (see [`Session::save`]), so `true` reaches a
    /// file only through an explicit export, where it keeps that transcript
    /// self-describing. `false` is omitted so normal files stay unchanged.
    #[serde(default, skip_serializing_if = "is_false")]
    pub incognito: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One turn's context receipt, as written to the session log.
///
/// This is a *record*, not the assembler's live receipt: that type borrows a `&'static str`
/// slot per piece and would need its whole shape serialised to be useful on disk. What a user asks
/// later is narrower — how many tokens, did the prefix change, what did the cache serve, what did
/// it cost — so that is what is stored, with the hash rendered as hex so `grep` works on it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TurnReceipt {
    pub at_ms: i64,
    pub total_tokens: usize,
    pub prefix_hash: String,
    /// Per-layer token accounting (Global, Project, Session, Turn). Sums to `total_tokens`.
    pub layer_tokens: [usize; 4],
    pub pieces: usize,
    pub input_tokens: u64,
    /// Provider-reported input tokens for the last request, for context-window
    /// occupancy. `input_tokens` remains the total billed across tool rounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_used: Option<u64>,
    /// Model/provider identity for this request usage. Older receipts omit
    /// these fields and cannot be matched safely to the current provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_provider: Option<String>,
    /// Stable provider kind used for the request (as opposed to a local preset alias).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    /// Reasoning effort actually selected for this completed turn, when configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    /// End-to-end elapsed time from turn submission through settlement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Number of provider HTTP request attempts completed for this turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_requests: Option<u32>,
    /// Number of tool calls issued by the model during this turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<u32>,
    /// Provider-reported output reasoning tokens, when the usage payload reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_reasoning_tokens: Option<u64>,
    /// Provider-reported cached input tokens, when the usage payload reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_cache_read_tokens: Option<u64>,
    /// Provider-reported cache creation/write tokens, when the usage payload reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_cache_write_tokens: Option<u64>,
    /// Whether the provider returned input/output token counts for this turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_usage_reported: Option<bool>,
    /// Whether input tokens were explicitly present in provider usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_input_reported: Option<bool>,
    /// Whether output tokens were explicitly present in provider usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_output_reported: Option<bool>,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    /// The full prompt text sent to the provider this turn, so replay can
    /// reproduce the same prompt bytes byte-for-byte.
    #[serde(default)]
    pub prompt: String,
    /// `None` when the model has no configured price. Never zero-by-default: zero would claim
    /// the turn was free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
    /// The turn index this receipt belongs to (for correlation with writes and checkpoints).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<usize>,
}

impl TurnReceipt {
    /// The prompt bytes this turn sent, or `None` when none were recorded.
    ///
    /// A receipt from before the field existed has `prompt: ""`, which means
    /// "not recorded", not "the empty prompt was sent".
    pub fn prompt_bytes(&self) -> Option<&str> {
        (!self.prompt.is_empty()).then_some(self.prompt.as_str())
    }
}

/// A checkpoint in the session, marking a point for /rewind and /revert.
/// Checkpoints are created at turn boundaries and allow the session to be
/// rewound to a specific turn, or forked from that point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Checkpoint {
    pub at_ms: i64,
    /// The turn index this checkpoint corresponds to.
    pub turn_id: usize,
    /// A human-readable label for the checkpoint.
    pub label: String,
}

/// One file edit, with both sides kept.
///
/// A hash of the change is enough to *show* that something happened, and useless the moment a
/// person wants to accept or undo part of it: a diff needs both texts, and a revert needs the old
/// one byte for byte. So the receipt keeps them.
///
/// Two things follow, and both are deliberate:
///
/// * **Both sides are verbatim.** `edit_file` reads a file as text and writes text back, so
///   restoring `before` is exact — including line endings and a missing final newline, which the
///   renderer normalises away and therefore cannot be rebuilt from.
/// * **The body is bounded already.** An edit can only touch a file `edit_file` agreed to read
///   (`read_limit`, 256 KB), so a receipt cannot be arbitrarily large and the log gets no new cap
///   of its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WriteReceipt {
    pub at_ms: i64,
    /// The file the edit was made to, resolved against the workspace when it happened.
    ///
    /// Resolved rather than as typed: a revert has to be able to open the file without being
    /// handed the workspace the turn ran in, and a relative path would need exactly that.
    pub path: String,
    /// The file before the edit.
    pub before: String,
    /// The file after it. `revert` refuses unless the file still holds exactly this, so a Receipt
    /// can never overwrite an edit somebody made later.
    pub after: String,
    /// The turn index this edit belongs to (for correlation with receipts and checkpoints).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<usize>,
}
/// Who approved a change, and under what rule.
///
/// An approval that lives only in a screen is unanswerable later: a reviewer
/// asking "who approved this write" has no artifact to open. This row is that
/// artifact, written beside the write it authorised. `approved_by` is the
/// person at the keyboard, not the agent that asked — that distinction is the
/// whole point of recording it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRecord {
    /// Discriminator, so `load` can tell this row from the other shapes without
    /// guessing at field names.
    pub record: String,
    pub at_ms: i64,
    /// The tool that asked (`edit_file`, `vault_remember`).
    pub tool: String,
    /// One line naming what changed.
    pub subject: String,
    /// `true` when the person allowed it, `false` when they refused.
    pub approved: bool,
    /// The person at the keyboard. Never the agent.
    pub approved_by: String,
    /// The policy or prompt that decided it; `"user"` for a screen approval.
    pub rule: String,
    /// The mode the turn was in when it asked (`ask`, `plan`, `build`, `debug`,
    /// `review`). An approval that does not say what the turn was for cannot
    /// answer the first audit question: was this a change somebody meant to
    /// authorise, or one they waved through in the wrong mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The autonomy level in force when it was decided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autonomy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<usize>,
}

/// One delegated child, as the Deck needs it after a restart.
///
/// This is deliberately the display record, not a replay of the child's log:
/// the log already lives in the agent directory, and a session that resumed
/// without its fleet would make the Deck look empty after every restart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubagentRecord {
    /// Discriminator for the session-file classifier.
    #[serde(default = "subagent_kind")]
    pub record: String,
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub role: String,
    pub task: String,
    pub status: String,
    pub spawn_seq: u64,
    #[serde(default)]
    pub depth: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    #[serde(default)]
    pub unread: bool,
    #[serde(default)]
    pub remote: bool,
    #[serde(default)]
    pub activity: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<SubagentUsageRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
}

fn subagent_kind() -> String {
    SubagentRecord::KIND.to_string()
}

impl SubagentRecord {
    /// The discriminator value written on every subagent row.
    pub const KIND: &'static str = "subagent";
}

/// Spend recorded for one delegated child.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubagentUsageRecord {
    pub tokens: u64,
    pub usd: f64,
    pub turns: u32,
    pub tool_calls: u32,
    pub estimated: bool,
}

impl ApprovalRecord {
    /// The discriminator value written on every approval row.
    pub const KIND: &'static str = "approval";

    /// A decision by the person at the keyboard.
    pub fn user(tool: &str, subject: &str, approved: bool, approved_by: &str) -> Self {
        Self {
            record: Self::KIND.to_string(),
            at_ms: now_ms(),
            tool: tool.to_string(),
            subject: subject.to_string(),
            approved,
            approved_by: approved_by.to_string(),
            rule: "user".to_string(),
            mode: None,
            autonomy: None,
            turn_id: None,
        }
    }

    /// Attach the turn this decision belongs to.
    pub fn at_turn(mut self, turn_id: usize) -> Self {
        self.turn_id = Some(turn_id);
        self
    }
}

/// One compaction loss record, as written to the session log (format v7).
///
/// Compaction throws part of a history away; this row is the record of what
/// it threw, kept beside the conversation it acted on so a dropped decision
/// can be diffed against later instead of reconstructed from memory.
///
/// The payload is the serialised compaction-loss record
/// (`mn-compaction-loss/1`), carried as JSON and never interpreted here: the
/// record's shape is owned by the crate that compacts, and this crate's job
/// is only to carry the row verbatim — chain fields included — across a
/// save, so the hash chain the writer stamped survives a reload unchanged.
/// Re-stamping is the writer's job before the row is appended (see
/// [`Session::append_loss_record`]); a row this crate rewrote would hash
/// differently from the id it carries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompactionLossRow {
    /// Discriminator, so `load` can tell this row from the other shapes
    /// without guessing at field names.
    #[serde(default = "compaction_loss_kind")]
    pub record: String,
    /// The compaction-loss record itself, as a JSON object.
    pub loss: Value,
}

fn compaction_loss_kind() -> String {
    CompactionLossRow::KIND.to_string()
}

impl CompactionLossRow {
    /// The discriminator value written on every compaction loss row.
    pub const KIND: &'static str = "compaction_loss";

    /// Wrap one serialised compaction-loss record.
    pub fn new(loss: Value) -> Self {
        Self {
            record: Self::KIND.to_string(),
            loss,
        }
    }

    /// The record's content hash, when the payload carries one.
    pub fn record_id(&self) -> Option<&str> {
        self.loss.get("record_id").and_then(Value::as_str)
    }

    /// The record's position in the session's chain, when stamped.
    pub fn seq_in_session(&self) -> Option<usize> {
        self.loss
            .get("seq_in_session")
            .and_then(Value::as_u64)
            .and_then(|seq| usize::try_from(seq).ok())
    }

    /// The previous record's id in the chain, when stamped.
    pub fn prev_hash(&self) -> Option<&str> {
        self.loss.get("prev_hash").and_then(Value::as_str)
    }
}

/// The version this build writes, and the newest it can read.
///
/// 1 → messages only, 2 → `TurnReceipt` rows, 3 → `WriteReceipt` rows,
/// 4 → checkpoints, 5 → `ApprovalRecord` rows, 6 → `SubagentRecord` rows,
/// 7 → `CompactionLossRow` rows. Reading is additive: an older file has fewer
/// row kinds and needs no migration. A *newer* file is refused by name rather
/// than by a parse error halfway through, which is the difference between
/// "upgrade" and "corrupt". Every row-kind addition bumps the version for
/// exactly that reason: without the bump an older build would meet the new
/// row, classify it by shape, and fail with a parse error. A merely additive
/// *field* with a serde default does not bump it.
pub const FORMAT_VERSION: u32 = 7;

/// A conversation with the model, plus the two counters the status bar shows.
#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub model: String,
    pub created_ms: i64,
    pub messages: Vec<Message>,
    /// One entry per completed turn, in order. Older files have none.
    pub receipts: Vec<TurnReceipt>,
    /// One entry per file edit, in the order they happened. Files older than version 3 have none.
    pub writes: Vec<WriteReceipt>,
    /// Checkpoints for /rewind and /revert — one per turn boundary.
    pub checkpoints: Vec<Checkpoint>,
    /// One row per approval decision, so `mn receipt` can answer "who allowed
    /// this" from the session file rather than from a screenshot.
    pub approvals: Vec<ApprovalRecord>,
    /// The delegated fleet this conversation spawned. A resumed session gets
    /// its Deck back from this row set, not from a process-local mirror.
    pub subagents: Vec<SubagentRecord>,
    /// One row per compaction that discarded part of this history, in the
    /// order they were appended. Files older than version 7 have none.
    pub compaction_losses: Vec<CompactionLossRow>,
    /// Totals reported by the provider; zero until a transport is wired.
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// The project this session's spend belongs to, as reported to the plane.
    /// `None` is "unassigned", not "unknown": it is the state the console's
    /// unassigned queue shows, and the reason `mn stats` prints a project row
    /// only when it has one.
    pub project_id: Option<String>,
    /// Whether this session is incognito: held in memory only, never written
    /// by [`Session::save`]. `false` for every session created through
    /// [`Session::new`]; see [`Session::new_incognito`].
    pub incognito: bool,
}

/// What a tolerant load recovered, and what it left behind.
///
/// Produced by [`Session::load_tolerant`]. The two counts use different units
/// on purpose: turns are conversation turns in the recovered prefix, the
/// dropped tail is counted in file lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadReport {
    /// User turns in the recovered prefix — the same count as
    /// [`Session::turns`] on the returned session. A turn whose prompt row
    /// survived counts even when its answer row is the damaged one.
    pub recovered_turns: usize,
    /// Non-empty lines from the first damaged line to end of file,
    /// inclusive. Lines after the first bad one are dropped even when they
    /// would parse on their own: what is missing between them and the good
    /// prefix cannot be known, so the prefix is the only safe recovery.
    /// Blank lines are never counted here.
    pub dropped_tail_lines: usize,
    /// 1-based physical line number of the first damaged body line, or
    /// `None` when the whole file parsed. Blank lines count toward the
    /// numbering (a line number should locate the line in the file as
    /// written) even though they are otherwise ignored.
    pub first_error_line: Option<usize>,
}

impl LoadReport {
    /// Whether the file parsed cleanly — nothing was dropped.
    pub fn is_clean(&self) -> bool {
        self.first_error_line.is_none() && self.dropped_tail_lines == 0
    }
}

/// One parsed body row, before it joins the session's per-kind lists.
enum BodyRow {
    Message(Message),
    Receipt(TurnReceipt),
    Write(WriteReceipt),
    Checkpoint(Checkpoint),
    Approval(ApprovalRecord),
    Subagent(SubagentRecord),
    CompactionLoss(CompactionLossRow),
}

/// The per-kind lists a body is parsed into, shared by the strict and
/// tolerant loaders so the two cannot drift apart on row classification.
#[derive(Default)]
struct BodyRows {
    messages: Vec<Message>,
    receipts: Vec<TurnReceipt>,
    writes: Vec<WriteReceipt>,
    checkpoints: Vec<Checkpoint>,
    approvals: Vec<ApprovalRecord>,
    subagents: Vec<SubagentRecord>,
    compaction_losses: Vec<CompactionLossRow>,
}

impl BodyRows {
    fn push(&mut self, row: BodyRow) {
        match row {
            BodyRow::Message(message) => self.messages.push(message),
            BodyRow::Receipt(receipt) => self.receipts.push(receipt),
            BodyRow::Write(write) => self.writes.push(write),
            BodyRow::Checkpoint(checkpoint) => self.checkpoints.push(checkpoint),
            BodyRow::Approval(approval) => self.approvals.push(approval),
            BodyRow::Subagent(subagent) => self.subagents.push(subagent),
            BodyRow::CompactionLoss(loss) => self.compaction_losses.push(loss),
        }
    }

    fn into_session(self, header: Header) -> Session {
        // The totals are the receipts' own numbers, not extra state: a resumed
        // session has to show the same spend it showed before it was closed,
        // and a file from before receipts existed simply has none. In a
        // tolerant load they cover the recovered receipts only.
        let input_tokens = self
            .receipts
            .iter()
            .map(|receipt| receipt.input_tokens)
            .sum();
        let output_tokens = self
            .receipts
            .iter()
            .map(|receipt| receipt.output_tokens)
            .sum();
        Session {
            id: header.id,
            model: header.model,
            created_ms: header.created_ms,
            project_id: header.project_id,
            incognito: header.incognito,
            messages: self.messages,
            receipts: self.receipts,
            writes: self.writes,
            checkpoints: self.checkpoints,
            approvals: self.approvals,
            subagents: self.subagents,
            compaction_losses: self.compaction_losses,
            input_tokens,
            output_tokens,
        }
    }
}

/// Parse and classify one body line.
///
/// Rows are told apart by shape (and by the `record` marker for the two that
/// share fields): a message has a `role`, a turn receipt has a `prefix_hash`,
/// a write receipt has both sides, a checkpoint has `turn_id` and `label`.
/// That keeps older files readable without a migration.
fn parse_body_line(line: &str, path: &Path) -> Result<BodyRow> {
    let value: Value = serde_json::from_str(line)
        .with_context(|| format!("malformed line in {}", path.display()))?;
    if value.get("record").and_then(Value::as_str) == Some(ApprovalRecord::KIND) {
        Ok(BodyRow::Approval(
            serde_json::from_value(value)
                .with_context(|| format!("malformed approval line in {}", path.display()))?,
        ))
    } else if value.get("record").and_then(Value::as_str) == Some(SubagentRecord::KIND) {
        Ok(BodyRow::Subagent(
            serde_json::from_value(value)
                .with_context(|| format!("malformed subagent line in {}", path.display()))?,
        ))
    } else if value.get("record").and_then(Value::as_str) == Some(CompactionLossRow::KIND) {
        let row: CompactionLossRow = serde_json::from_value(value)
            .with_context(|| format!("malformed compaction loss line in {}", path.display()))?;
        // The payload is opaque here, but it is a record object or it is
        // nothing this crate can carry honestly: a bare string under `loss`
        // would load as a row no reader could ever interpret.
        if !row.loss.is_object() {
            anyhow::bail!(
                "malformed compaction loss line in {}: `loss` is not a JSON object",
                path.display()
            );
        }
        Ok(BodyRow::CompactionLoss(row))
    } else if value.get("before").is_some() && value.get("after").is_some() {
        Ok(BodyRow::Write(serde_json::from_value(value).with_context(
            || format!("malformed write receipt line in {}", path.display()),
        )?))
    } else if value.get("prefix_hash").is_some() && value.get("role").is_none() {
        Ok(BodyRow::Receipt(
            serde_json::from_value(value)
                .with_context(|| format!("malformed receipt line in {}", path.display()))?,
        ))
    } else if value.get("turn_id").is_some() && value.get("label").is_some() {
        Ok(BodyRow::Checkpoint(
            serde_json::from_value(value)
                .with_context(|| format!("malformed checkpoint line in {}", path.display()))?,
        ))
    } else {
        Ok(BodyRow::Message(
            serde_json::from_value(value)
                .with_context(|| format!("malformed message line in {}", path.display()))?,
        ))
    }
}

/// A session id: the creation millisecond, then 128 bits of operating-system
/// randomness as lowercase hex.
///
/// The timestamp prefix keeps ids sortable by creation and filename-safe,
/// which is what the session picker needs. The suffix replaces the pid that
/// used to follow the timestamp: a pid is knowable and repeats at the same
/// millisecond in one process, so ids built from it were predictable and
/// could collide. Sixteen random bytes make a same-millisecond id distinct
/// and not guessable from the creation time.
///
/// Randomness comes from `getrandom`, already a workspace dependency for
/// nonce and key material, so no new crate enters the lockfile. If the
/// operating-system source is unavailable this panics rather than falling
/// back to a predictable id; that matches the failure mode of the other id
/// generators in the workspace and is preferable to minting a guessable one.
fn new_session_id(created_ms: i64) -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .expect("operating system random source unavailable for a session id");
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut suffix = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        suffix.push(HEX[(byte >> 4) as usize] as char);
        suffix.push(HEX[(byte & 0x0f) as usize] as char);
    }
    format!("{created_ms}-{suffix}")
}

impl Session {
    /// A new session. Its id keeps the creation millisecond as a sortable,
    /// filename-safe prefix and adds 128 bits of operating-system randomness,
    /// so ids created in the same millisecond are distinct and unguessable.
    pub fn new(model: impl Into<String>) -> Self {
        let created_ms = now_ms();
        Self {
            id: new_session_id(created_ms),
            model: model.into(),
            created_ms,
            messages: Vec::new(),
            receipts: Vec::new(),
            writes: Vec::new(),
            checkpoints: Vec::new(),
            approvals: Vec::new(),
            subagents: Vec::new(),
            compaction_losses: Vec::new(),
            input_tokens: 0,
            output_tokens: 0,
            project_id: None,
            incognito: false,
        }
    }

    /// A new incognito session: identical to [`Session::new`] except that
    /// [`Session::is_incognito`] is `true` and [`Session::save`] refuses to
    /// persist it. The session lives only in memory; losing the process
    /// loses it, by design.
    pub fn new_incognito(model: impl Into<String>) -> Self {
        Self::new(model).with_incognito(true)
    }

    /// Set the incognito flag on a session being built, builder-style, so a
    /// constructor that cannot take the flag (such as [`Session::from_rows`])
    /// can still produce an incognito session:
    /// `Session::from_rows(...).with_incognito(true)`.
    pub fn with_incognito(mut self, incognito: bool) -> Self {
        self.incognito = incognito;
        self
    }

    /// Whether this session is incognito: kept only in memory, and refused
    /// by [`Session::save`] rather than written to disk.
    pub fn is_incognito(&self) -> bool {
        self.incognito
    }

    /// Record one completed file edit.
    pub fn record_write(&mut self, write: WriteReceipt) {
        self.writes.push(write);
    }

    /// Record one approval decision.
    pub fn record_approval(&mut self, approval: ApprovalRecord) {
        self.approvals.push(approval);
    }

    /// Append one compaction loss record, carried verbatim.
    ///
    /// The payload must already carry its chain fields (`seq_in_session`,
    /// `prev_hash`, and the `record_id` hashed over them): stamping is the
    /// compacting writer's job, because only it can recompute the id. This
    /// crate appends the row as given, so what was stamped is what a reload
    /// reads back.
    pub fn append_loss_record(&mut self, row: CompactionLossRow) {
        self.compaction_losses.push(row);
    }

    /// Every compaction loss record this session carries, in append order.
    ///
    /// Termination is the caller's to interpret: this returns the rows, each
    /// payload still owned by whichever crate compacted.
    pub fn compaction_losses(&self) -> &[CompactionLossRow] {
        &self.compaction_losses
    }

    /// Decisions recorded for one turn.
    pub fn approvals_for_turn(&self, turn_id: usize) -> Vec<&ApprovalRecord> {
        self.approvals
            .iter()
            .filter(|approval| approval.turn_id == Some(turn_id))
            .collect()
    }

    /// Record one turn's receipt.
    pub fn record_receipt(&mut self, receipt: TurnReceipt) {
        self.receipts.push(receipt);
    }

    /// The most recent receipt, which is what `/context` shows.
    pub fn last_receipt(&self) -> Option<&TurnReceipt> {
        self.receipts.last()
    }

    /// The prompt bytes one recorded turn sent, by turn order (0-based).
    ///
    /// A receipt written before `prompt` existed — or one whose turn failed
    /// before a prompt was assembled — has no bytes to reproduce, and that is
    /// `None` rather than an empty string: "nothing was sent" and "an empty
    /// prompt was sent" are different answers.
    pub fn replay_prompt(&self, turn: usize) -> Option<&str> {
        self.receipts
            .get(turn)
            .map(|receipt| receipt.prompt.as_str())
            .filter(|prompt| !prompt.is_empty())
    }

    /// Every turn that recorded prompt bytes, oldest first, with its index.
    ///
    /// The index is the receipt's own position, so a caller can pair a replayed
    /// prompt with the turn number the writes and approvals were stamped with.
    pub fn prompts(&self) -> impl Iterator<Item = (usize, &TurnReceipt, &str)> {
        self.receipts
            .iter()
            .enumerate()
            .filter(|(_, receipt)| !receipt.prompt.is_empty())
            .map(|(index, receipt)| (index, receipt, receipt.prompt.as_str()))
    }

    /// Total known spend, and how many turns it covers. A turn with no price is excluded rather
    /// than counted as free, so `(micros, priced_turns)` cannot silently understate a bill.
    pub fn spend(&self) -> (u64, usize) {
        let mut total = 0;
        let mut priced = 0;
        for receipt in &self.receipts {
            if let Some(micros) = receipt.cost_micros {
                total += micros;
                priced += 1;
            }
        }
        (total, priced)
    }

    /// Append a message. Returns `()` on purpose: an earlier version returned
    /// `&Message` and reached for it with `expect("just pushed")`, which is a
    /// panic path in a recorder whose entire job is to not lose the transcript.
    /// No caller wanted the reference.
    pub fn push(&mut self, role: Role, content: impl Into<String>) {
        self.messages.push(Message::new(role, content));
    }

    pub fn user(&mut self, content: impl Into<String>) {
        self.push(Role::User, content);
    }

    pub fn assistant(&mut self, content: impl Into<String>) {
        self.push(Role::Assistant, content);
    }

    /// Record provider accounting for one turn.
    pub fn account(&mut self, input: u64, output: u64) {
        self.input_tokens += input;
        self.output_tokens += output;
    }

    /// Build a session from `(role, text)` rows, for persistence.
    ///
    /// Two vocabularies exist because they answer different questions: [`Message`] is what is
    /// written to disk (one row per line, tolerant of a truncated tail), the wire's chat message
    /// is what the provider sees (tool ids and call lists included). This crate deliberately
    /// knows only the first; the adapter in `memnoth-runtime` owns the conversion, so the format
    /// does not depend on any one provider's wire shape.
    pub fn from_rows<I>(id: impl Into<String>, model: impl Into<String>, rows: I) -> Self
    where
        I: IntoIterator<Item = (Role, String)>,
    {
        let created_ms = now_ms();
        Self {
            id: id.into(),
            model: model.into(),
            created_ms,
            messages: rows
                .into_iter()
                .map(|(role, content)| Message {
                    role,
                    content,
                    at_ms: created_ms,
                })
                .collect(),
            receipts: Vec::new(),
            writes: Vec::new(),
            checkpoints: Vec::new(),
            approvals: Vec::new(),
            subagents: Vec::new(),
            compaction_losses: Vec::new(),
            input_tokens: 0,
            output_tokens: 0,
            project_id: None,
            incognito: false,
        }
    }

    /// The conversation as `(role, text)` rows, tool rows dropped.
    ///
    /// A file written before the "no tool rows" rule existed can still contain them, and a
    /// resumed session must not put an orphan `tool_result` in front of the model — so they are
    /// filtered on the way out as well as on the way in.
    pub fn rows(&self) -> impl Iterator<Item = (Role, &str)> {
        self.messages
            .iter()
            .filter(|message| message.role != Role::Tool)
            .map(|message| (message.role, message.content.as_str()))
    }

    /// Give each turn the instant it was actually asked.
    ///
    /// [`Session::from_chat`] cannot know when a turn happened — a `ChatMessage` carries no
    /// timestamp — so every row it builds is stamped with the moment of the save. A caller that
    /// *does* know (the UI records the instant at submit) hands the values over here, which is
    /// what lets a rewind anchor a fork to a real point in the vault's history instead of to
    /// "whenever the file was written".
    ///
    /// Missing entries are left alone and extra ones ignored: a resumed session has fewer
    /// known times than the branch it came from, and neither case is an error.
    pub fn stamp_turns(&mut self, at_ms: &[i64]) {
        let mut times = at_ms.iter();
        for message in self.messages.iter_mut() {
            if message.role != Role::User {
                continue;
            }
            match times.next() {
                Some(at) => message.at_ms = *at,
                None => break,
            }
        }
    }

    /// Indices of the messages that started a turn. What `/rewind` lists.
    pub fn turns(&self) -> Vec<usize> {
        self.messages
            .iter()
            .enumerate()
            .filter(|(_, message)| message.role == Role::User)
            .map(|(index, _)| index)
            .collect()
    }

    /// Cut the conversation back to just before turn `turn` (0-based), keeping the user's
    /// prompt at that index. Returns whether anything was cut.
    ///
    /// Rewinding to a turn and keeping the prompt is the useful shape: you re-ask the question
    /// differently, you do not delete it and retype it.
    pub fn rewind_to_turn(&mut self, turn: usize) -> bool {
        let Some(start) = self.turns().get(turn).copied() else {
            return false;
        };
        if start + 1 >= self.messages.len() {
            return false;
        }
        self.messages.truncate(start + 1);
        // The ledger follows the conversation: a fork keeps only the turns it keeps, or its
        // spend would bill answers that are no longer in it.
        self.receipts.truncate(turn);
        // Truncate writes and checkpoints that occurred after the rewind point.
        // We keep writes from turns <= turn, and remove writes from turns > turn.
        let write_cutoff = self
            .writes
            .iter()
            .position(|w| w.turn_id.is_some_and(|id| id > turn))
            .unwrap_or(self.writes.len());
        self.writes.truncate(write_cutoff);
        // Checkpoints are one per turn boundary, so we keep checkpoints for turns < turn
        self.checkpoints.retain(|cp| cp.turn_id < turn);
        true
    }

    /// Cut the conversation back to just before turn `turn` (0-based), dropping that turn's
    /// prompt too. Returns whether anything was cut.
    ///
    /// This is the shape an edited message needs: the edited text is sent as a new turn in
    /// the old one's place, so keeping the old prompt would leave the model reading both.
    /// The ledger follows the messages, like [`Session::rewind_to_turn`]: receipts, writes,
    /// approvals and checkpoints stamped at `turn` or later go with the turns they describe.
    /// Callers that must keep the original should [`Session::fork`] and save it first.
    pub fn cut_before_turn(&mut self, turn: usize) -> bool {
        let Some(start) = self.turns().get(turn).copied() else {
            return false;
        };
        self.messages.truncate(start);
        self.receipts.truncate(turn);
        let write_cutoff = self
            .writes
            .iter()
            .position(|w| w.turn_id.is_some_and(|id| id >= turn))
            .unwrap_or(self.writes.len());
        self.writes.truncate(write_cutoff);
        let approval_cutoff = self
            .approvals
            .iter()
            .position(|a| a.turn_id.is_some_and(|id| id >= turn))
            .unwrap_or(self.approvals.len());
        self.approvals.truncate(approval_cutoff);
        self.checkpoints.retain(|cp| cp.turn_id < turn);
        true
    }

    /// Add a checkpoint at the current turn boundary.
    pub fn add_checkpoint(&mut self, turn_id: usize, label: String) {
        self.checkpoints.push(Checkpoint {
            at_ms: now_ms(),
            turn_id,
            label,
        });
    }

    /// A copy under a new id, so a rewind can branch instead of destroying the original.
    pub fn fork(&self, tag: &str) -> Self {
        Self {
            id: format!("{}-fork-{tag}", self.id),
            created_ms: now_ms(),
            ..self.clone()
        }
    }

    /// Where this session lives under a workspace.
    pub fn path(&self, sessions_dir: &Path) -> PathBuf {
        sessions_dir.join(format!("{}.jsonl", self.id))
    }

    /// Write the session, creating the directory if needed. Returns the path written.
    ///
    /// An incognito session ([`Session::is_incognito`]) is refused with an
    /// error before anything touches the filesystem — no directory is
    /// created and no file is written — so a caller that forgets to check
    /// cannot persist one by accident. The refusal is an error rather than
    /// a silent no-op so the caller notices: silently "succeeding" at not
    /// saving is how a session the user expected to resume vanishes.
    pub fn save(&self, sessions_dir: &Path) -> Result<PathBuf> {
        if self.incognito {
            anyhow::bail!(
                "incognito session {} is not saved: incognito sessions stay in memory and are never written to disk",
                self.id
            );
        }
        fs::create_dir_all(sessions_dir)
            .with_context(|| format!("cannot create {}", sessions_dir.display()))?;
        let path = self.path(sessions_dir);
        let mut out = String::new();
        out.push_str(&serde_json::to_string(&Header {
            // Each row kind past messages bumped the version (see
            // `FORMAT_VERSION`): `load` classifies each line by shape, so an
            // older file keeps loading — and a *newer* one is refused by
            // version instead of being mistaken for a corrupt one.
            version: FORMAT_VERSION,
            id: self.id.clone(),
            model: self.model.clone(),
            created_ms: self.created_ms,
            project_id: self.project_id.clone(),
            incognito: self.incognito,
        })?);
        out.push('\n');
        for message in &self.messages {
            out.push_str(&serde_json::to_string(message)?);
            out.push('\n');
        }
        for receipt in &self.receipts {
            out.push_str(&serde_json::to_string(receipt)?);
            out.push('\n');
        }
        for write in &self.writes {
            out.push_str(&serde_json::to_string(write)?);
            out.push('\n');
        }
        for checkpoint in &self.checkpoints {
            out.push_str(&serde_json::to_string(checkpoint)?);
            out.push('\n');
        }
        for approval in &self.approvals {
            out.push_str(&serde_json::to_string(approval)?);
            out.push('\n');
        }
        for subagent in &self.subagents {
            out.push_str(&serde_json::to_string(subagent)?);
            out.push('\n');
        }
        for loss in &self.compaction_losses {
            out.push_str(&serde_json::to_string(loss)?);
            out.push('\n');
        }
        // Write-then-rename: a crash mid-save leaves the previous session intact rather
        // than a half-written file that reads as a short conversation.
        let tmp = path.with_extension("jsonl.tmp");
        {
            let mut file = fs::File::create(&tmp)
                .with_context(|| format!("cannot write {}", tmp.display()))?;
            file.write_all(out.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp, &path)?;
        Ok(path)
    }

    /// Read a session back. A file whose header line is missing is an error, not an empty
    /// session: silently returning nothing is how a corrupted log looks like a new one.
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        let mut lines = text.lines().filter(|l| !l.trim().is_empty());
        let header: Header = serde_json::from_str(lines.next().context("session file is empty")?)
            .context("session header is not valid JSON")?;
        // A file this build cannot know the shape of is refused here, before any line is parsed:
        // "upgrade memnoth" is actionable, "malformed message line" is not.
        if header.version > FORMAT_VERSION {
            anyhow::bail!(
                "{} was written by a newer memnoth (format {}); this build reads up to {}",
                path.display(),
                header.version,
                FORMAT_VERSION
            );
        }
        let mut rows = BodyRows::default();
        for line in lines {
            rows.push(parse_body_line(line, path)?);
        }
        Ok(rows.into_session(header))
    }

    /// Read a session back, keeping the complete prefix when a body line is
    /// damaged.
    ///
    /// Lines are parsed in order and the first line that cannot be parsed —
    /// torn JSON, or well-formed JSON of the wrong shape — stops the load:
    /// the session built from every complete line before it is returned with
    /// a [`LoadReport`] naming the damage, instead of losing the whole file
    /// to one bad line. Lines after the first bad one are dropped even when
    /// they would parse, because what is missing between them and the good
    /// prefix cannot be known.
    ///
    /// Tolerance covers body lines only. An unreadable file, an empty one,
    /// an invalid header, and a header written by a newer format still fail
    /// exactly as in [`Session::load`]: without a trustworthy header there
    /// is no session identity to recover into. Blank lines are ignored, as
    /// in `load`.
    ///
    /// Saving the returned session rewrites the file without the dropped
    /// tail, so a caller that saves should surface the report first. That is
    /// why there is deliberately no tolerant variant that discards the
    /// report: the caller decides what the loss means before it becomes
    /// permanent.
    pub fn load_tolerant(path: &Path) -> Result<(Self, LoadReport)> {
        let text =
            fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        let lines: Vec<&str> = text.lines().collect();
        let mut index = 0;
        while index < lines.len() && lines[index].trim().is_empty() {
            index += 1;
        }
        let Some(header_line) = lines.get(index) else {
            anyhow::bail!("session file is empty");
        };
        let header: Header =
            serde_json::from_str(header_line).context("session header is not valid JSON")?;
        if header.version > FORMAT_VERSION {
            anyhow::bail!(
                "{} was written by a newer memnoth (format {}); this build reads up to {}",
                path.display(),
                header.version,
                FORMAT_VERSION
            );
        }
        index += 1;

        let mut rows = BodyRows::default();
        let mut first_error_line = None;
        let mut dropped_tail_lines = 0;
        while index < lines.len() {
            let line = lines[index];
            if line.trim().is_empty() {
                index += 1;
                continue;
            }
            match parse_body_line(line, path) {
                Ok(row) => {
                    rows.push(row);
                    index += 1;
                }
                Err(_) => {
                    first_error_line = Some(index + 1);
                    dropped_tail_lines = lines[index..]
                        .iter()
                        .filter(|damaged| !damaged.trim().is_empty())
                        .count();
                    break;
                }
            }
        }

        let session = rows.into_session(header);
        let report = LoadReport {
            recovered_turns: session.turns().len(),
            dropped_tail_lines,
            first_error_line,
        };
        Ok((session, report))
    }
}

/// Load only the compaction loss rows from the session file at `path`, in
/// append order.
///
/// For a caller that wants the loss chain without taking the whole session:
/// the file is read exactly as [`Session::load`] reads it, so a missing,
/// malformed or newer-than-supported file fails the same way here. A file
/// written before `CompactionLossRow` rows existed (format v7) yields an
/// empty vec, not an error.
pub fn load_loss_records(path: &Path) -> Result<Vec<CompactionLossRow>> {
    Ok(Session::load(path)?.compaction_losses().to_vec())
}

/// Milliseconds since the epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receipt_round_trips_and_is_priced() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = Session::new("m");
        session.user("hi");
        session.record_receipt(TurnReceipt {
            at_ms: 1_000,
            total_tokens: 120,
            prefix_hash: "7e1ce76298c3ac7e".into(),
            layer_tokens: [10, 20, 30, 60],
            pieces: 3,
            input_tokens: 100,
            context_window_used: Some(100),
            context_window_model: Some("m".into()),
            context_window_provider: Some("provider".into()),
            provider_id: Some("openai".into()),
            reasoning_effort: Some("high".into()),
            duration_ms: Some(1_200),
            provider_requests: Some(2),
            tool_calls: Some(1),
            provider_reasoning_tokens: Some(4),
            provider_cache_read_tokens: Some(0),
            provider_cache_write_tokens: Some(3),
            provider_usage_reported: Some(true),
            provider_input_reported: Some(true),
            provider_output_reported: Some(true),
            output_tokens: 20,
            cache_read_tokens: 80,
            cache_write_tokens: 5,
            prompt: "you are a helpful assistant\n\nwhat is 2+2".into(),
            cost_micros: Some(42),
            turn_id: None,
        });
        let path = session.save(dir.path()).unwrap();
        let back = Session::load(&path).unwrap();
        assert_eq!(back.receipts, session.receipts);
        assert_eq!(
            back.last_receipt().map(|r| r.prefix_hash.as_str()),
            Some("7e1ce76298c3ac7e")
        );
        assert_eq!(back.spend(), (42, 1));
        assert_eq!(
            (back.input_tokens, back.output_tokens),
            (100, 20),
            "a resumed session keeps the token totals its receipts recorded"
        );
    }

    fn write(path: &str, before: &str, after: &str) -> WriteReceipt {
        WriteReceipt {
            at_ms: 1_000,
            path: path.into(),
            before: before.into(),
            after: after.into(),
            turn_id: None,
        }
    }

    #[test]
    fn a_write_receipt_round_trips_with_both_sides_exact() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = Session::new("m");
        session.user("edit it");
        // CRLF and no final newline: the two things a renderer normalises away, and therefore the
        // two things a revert rebuilt from rendered lines would lose.
        let receipt = write("src/a.rs", "one\r\ntwo", "one\r\n2\r\nthree");
        session.record_write(receipt.clone());
        let path = session.save(dir.path()).unwrap();
        let back = Session::load(&path).unwrap();
        assert_eq!(back.writes, vec![receipt]);
        assert_eq!(back.writes[0].before, "one\r\ntwo");
        assert_eq!(back.writes[0].after, "one\r\n2\r\nthree");
    }

    #[test]
    fn a_file_written_before_writes_existed_loads_with_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v2.jsonl");
        std::fs::write(
            &path,
            "{\"version\":2,\"id\":\"old\",\"model\":\"m\",\"created_ms\":1}\n\
             {\"role\":\"user\",\"content\":\"hi\",\"at_ms\":1}\n\
             {\"at_ms\":2,\"total_tokens\":10,\"prefix_hash\":\"0\",\"layer_tokens\":[0,0,0,10],\
             \"pieces\":1,\"input_tokens\":5,\"output_tokens\":5,\"cache_read_tokens\":0,\
             \"cache_write_tokens\":0}\n",
        )
        .unwrap();
        let session = Session::load(&path).unwrap();
        assert_eq!(session.messages.len(), 1);
        assert_eq!(session.receipts.len(), 1, "v2 rows still classify");
        assert!(session.writes.is_empty());
    }

    #[test]
    fn a_newer_format_is_refused_by_name_not_as_a_parse_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("future.jsonl");
        let future = FORMAT_VERSION + 1;
        std::fs::write(
            &path,
            format!("{{\"version\":{future},\"id\":\"f\",\"model\":\"m\",\"created_ms\":1}}\n"),
        )
        .unwrap();
        let error = format!("{:#}", Session::load(&path).unwrap_err());
        assert!(error.contains("newer memnoth"), "{error}");
        assert!(error.contains(&format!("format {future}")), "{error}");
    }

    #[test]
    fn an_unpriced_receipt_is_not_counted_as_free() {
        let mut session = Session::new("m");
        session.record_receipt(TurnReceipt {
            at_ms: 1,
            total_tokens: 10,
            prefix_hash: "0".into(),
            layer_tokens: [0, 0, 0, 10],
            pieces: 1,
            input_tokens: 5,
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
            output_tokens: 5,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            prompt: String::new(),
            cost_micros: None,
            turn_id: None,
        });
        assert_eq!(session.spend(), (0, 0));
    }

    #[test]
    fn a_file_written_before_receipts_existed_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.jsonl");
        std::fs::write(
            &path,
            "{\"version\":1,\"id\":\"old\",\"model\":\"m\",\"created_ms\":1}\n\
             {\"role\":\"user\",\"content\":\"hi\",\"at_ms\":1}\n",
        )
        .unwrap();
        let session = Session::load(&path).unwrap();
        assert_eq!(session.messages.len(), 1);
        assert!(session.receipts.is_empty());
        assert!(session.last_receipt().is_none());
    }

    #[test]
    fn a_session_round_trips_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::new("claude-sonnet-4");
        s.user("why is refresh failing");
        s.assistant("because the lease is cached");
        s.account(120, 34);
        let path = s.save(dir.path()).unwrap();
        assert!(path.exists());

        let back = Session::load(&path).unwrap();
        assert_eq!(back.id, s.id);
        assert_eq!(back.model, "claude-sonnet-4");
        assert_eq!(back.messages.len(), 2);
        assert_eq!(back.messages[0].role, Role::User);
        assert_eq!(back.messages[1].content, "because the lease is cached");
    }

    #[test]
    fn saving_twice_replaces_the_file_instead_of_appending_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::new("m");
        s.user("one");
        let path = s.save(dir.path()).unwrap();
        s.user("two");
        s.save(dir.path()).unwrap();
        let back = Session::load(&path).unwrap();
        assert_eq!(back.messages.len(), 2);
    }

    #[test]
    fn an_empty_file_is_an_error_not_an_empty_session() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.jsonl");
        fs::write(&path, "").unwrap();
        let err = Session::load(&path).unwrap_err();
        assert!(format!("{err:#}").contains("empty"), "{err:#}");
    }

    #[test]
    fn ids_sort_by_creation() {
        let a = Session::new("m");
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = Session::new("m");
        assert!(b.id > a.id, "{} should sort after {}", b.id, a.id);
    }

    #[test]
    fn generated_session_ids_are_unique_across_rapid_generations() {
        use std::collections::HashSet;
        // No sleeping between creations: rapid ids often share a millisecond
        // and always share a pid, the two inputs the old format relied on.
        let ids: HashSet<String> = (0..1_000).map(|_| Session::new("m").id).collect();
        assert_eq!(ids.len(), 1_000);
    }

    #[test]
    fn generated_session_ids_at_the_same_millisecond_are_unique() {
        use std::collections::HashSet;
        let ids: HashSet<String> = (0..1_000)
            .map(|_| new_session_id(1_700_000_000_000))
            .collect();
        assert_eq!(ids.len(), 1_000);
        assert!(
            ids.iter().all(|id| id.starts_with("1700000000000-")),
            "the timestamp prefix is kept even when the suffix carries the uniqueness"
        );
    }

    #[test]
    fn generated_session_id_keeps_the_sortable_prefix_and_filename_safe_shape() {
        let session = Session::new("m");
        let (prefix, suffix) = session
            .id
            .split_once('-')
            .unwrap_or_else(|| panic!("id has no timestamp separator: {}", session.id));
        assert_eq!(
            prefix.parse::<i64>(),
            Ok(session.created_ms),
            "the prefix is the creation millisecond, so ids still sort by creation"
        );
        assert_eq!(suffix.len(), 32, "128 bits rendered as hex");
        assert!(
            suffix
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "the suffix is lowercase hex, not a pid: {suffix}"
        );
        assert!(
            session.id.len() <= 64,
            "an id must stay inside the session-name length limit: {}",
            session.id.len()
        );
        assert!(
            session
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'),
            "an id becomes a filename and must be filename-safe: {}",
            session.id
        );
    }

    #[test]
    fn stamping_gives_each_turn_the_instant_it_was_asked() {
        let mut s = Session::new("m");
        s.user("first");
        s.assistant("one");
        s.user("second");
        s.stamp_turns(&[1_000, 2_000]);
        assert_eq!(s.messages[0].at_ms, 1_000);
        assert_eq!(s.messages[2].at_ms, 2_000);
        // Fewer times than turns leaves the rest at the save time rather than at zero.
        let mut short = Session::new("m");
        short.user("a");
        short.user("b");
        short.stamp_turns(&[7]);
        assert_eq!(short.messages[0].at_ms, 7);
        assert_ne!(short.messages[1].at_ms, 0);
    }

    #[test]
    fn turns_are_the_user_messages_and_rewind_keeps_the_prompt() {
        let mut s = Session::new("m");
        s.user("first");
        s.assistant("one");
        s.user("second");
        s.assistant("two");
        assert_eq!(s.turns(), vec![0, 2]);

        assert!(s.rewind_to_turn(1));
        assert_eq!(s.messages.len(), 3, "the second prompt survives");
        assert_eq!(s.messages[2].content, "second");
    }

    fn receipt(at_ms: i64, cost_micros: Option<u64>) -> TurnReceipt {
        TurnReceipt {
            at_ms,
            total_tokens: 10,
            prefix_hash: "0000000000000000".into(),
            layer_tokens: [0, 0, 0, 10],
            pieces: 1,
            input_tokens: 5,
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
            output_tokens: 5,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            prompt: String::new(),
            cost_micros,
            turn_id: None,
        }
    }

    #[test]
    fn a_rewind_drops_the_receipts_after_the_cut() {
        let mut s = Session::new("m");
        s.user("first");
        s.assistant("one");
        s.user("second");
        s.assistant("two");
        s.record_receipt(receipt(1, Some(10)));
        s.record_receipt(receipt(2, Some(30)));
        assert_eq!(s.spend(), (40, 2));

        assert!(s.rewind_to_turn(1));
        assert_eq!(
            s.receipts.len(),
            1,
            "the fork must not carry the spend of a turn it cut"
        );
        assert_eq!(s.spend(), (10, 1));
    }

    #[test]
    fn a_rewind_to_the_last_turn_has_nothing_to_cut() {
        let mut s = Session::new("m");
        s.user("only");
        s.assistant("answer");
        s.user("pasted again");
        assert!(!s.rewind_to_turn(1), "the prompt is the last row");
        assert!(!s.rewind_to_turn(9), "out of range is false, not a panic");
    }

    #[test]
    fn a_cut_before_a_turn_drops_its_prompt_and_everything_after() {
        let mut s = Session::new("m");
        s.user("first");
        s.assistant("one");
        s.user("second");
        s.assistant("two");
        s.user("third");
        s.assistant("three");
        s.record_receipt(receipt(1, Some(10)));
        s.record_receipt(receipt(2, Some(20)));
        s.record_receipt(receipt(3, Some(30)));
        s.add_checkpoint(0, "turn 0".into());
        s.add_checkpoint(1, "turn 1".into());
        s.add_checkpoint(2, "turn 2".into());
        s.record_approval(ApprovalRecord::user("edit_file", "a.rs", true, "me").at_turn(0));
        s.record_approval(ApprovalRecord::user("edit_file", "b.rs", true, "me").at_turn(1));

        assert!(s.cut_before_turn(1));

        let texts: Vec<&str> = s.messages.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(texts, vec!["first", "one"], "the edited prompt goes too");
        assert_eq!(s.receipts.len(), 1, "no spend for answers that are gone");
        assert_eq!(s.checkpoints.len(), 1);
        assert_eq!(s.approvals.len(), 1);
        assert_eq!(s.approvals[0].subject, "a.rs");
    }

    #[test]
    fn a_cut_before_the_first_turn_empties_the_conversation() {
        let mut s = Session::new("m");
        s.user("only");
        s.assistant("answer");
        assert!(s.cut_before_turn(0));
        assert!(s.messages.is_empty());
        assert!(!s.cut_before_turn(0), "nothing left to cut");
        assert!(!s.cut_before_turn(9), "out of range is false, not a panic");
    }

    #[test]
    fn a_fork_is_a_new_id_over_the_same_conversation() {
        let mut s = Session::new("m");
        s.user("first");
        s.assistant("one");
        let forked = s.fork("t1");
        assert_ne!(forked.id, s.id);
        assert!(forked.id.ends_with("-fork-t1"));
        assert_eq!(forked.messages, s.messages);
    }

    #[test]
    fn a_rewound_fork_saves_under_its_own_name_and_leaves_the_original_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::new("m");
        s.user("first");
        s.assistant("one");
        s.user("second");
        s.assistant("two");
        let original = s.save(dir.path()).unwrap();

        let mut forked = s.fork("t2");
        assert!(forked.rewind_to_turn(1));
        let branch = forked.save(dir.path()).unwrap();

        assert_ne!(original, branch);
        assert_eq!(Session::load(&original).unwrap().messages.len(), 4);
        assert_eq!(Session::load(&branch).unwrap().messages.len(), 3);
    }

    #[test]
    fn checkpoints_are_created_at_turn_boundaries() {
        let mut s = Session::new("m");
        s.user("first");
        s.assistant("one");

        // Add a checkpoint after turn 0
        s.add_checkpoint(0, "turn 0".to_string());
        assert_eq!(s.checkpoints.len(), 1);
        assert_eq!(s.checkpoints[0].turn_id, 0);
        assert_eq!(s.checkpoints[0].label, "turn 0");

        s.user("second");
        s.assistant("two");

        // Add a checkpoint after turn 1
        s.add_checkpoint(1, "turn 1".to_string());
        assert_eq!(s.checkpoints.len(), 2);
        assert_eq!(s.checkpoints[1].turn_id, 1);
        assert_eq!(s.checkpoints[1].label, "turn 1");
    }

    #[test]
    fn a_write_receipt_includes_turn_id() {
        let mut s = Session::new("m");
        s.user("edit it");

        let receipt = WriteReceipt {
            at_ms: 1_000,
            path: "src/a.rs".into(),
            before: "one\n".into(),
            after: "two\n".into(),
            turn_id: Some(0),
        };
        s.record_write(receipt.clone());

        assert_eq!(s.writes.len(), 1);
        assert_eq!(s.writes[0].turn_id, Some(0));
        assert_eq!(s.writes[0].path, "src/a.rs");
        assert_eq!(s.writes[0].before, "one\n");
        assert_eq!(s.writes[0].after, "two\n");
    }

    #[test]
    fn a_rewind_truncates_writes_and_checkpoints() {
        let mut s = Session::new("m");
        s.user("first");
        s.assistant("one");
        s.user("second");
        s.assistant("two");

        // Add checkpoint after turn 0
        s.add_checkpoint(0, "turn 0".to_string());

        // Add a write receipt for turn 0
        let write_0 = WriteReceipt {
            at_ms: 1_000,
            path: "src/a.rs".into(),
            before: "one\n".into(),
            after: "two\n".into(),
            turn_id: Some(0),
        };
        s.record_write(write_0);

        // Add a write receipt for turn 1
        let write_1 = WriteReceipt {
            at_ms: 2_000,
            path: "src/b.rs".into(),
            before: "three\n".into(),
            after: "four\n".into(),
            turn_id: Some(1),
        };
        s.record_write(write_1);

        assert_eq!(s.writes.len(), 2);
        assert_eq!(s.checkpoints.len(), 1);

        // Rewind to turn 0 (keep turn 0, cut turn 1)
        assert!(s.rewind_to_turn(0));

        // Should keep only writes from turn 0
        assert_eq!(s.writes.len(), 1);
        assert_eq!(s.writes[0].turn_id, Some(0));

        // Should truncate checkpoints
        assert_eq!(s.checkpoints.len(), 0);
    }

    #[test]
    fn checkpoints_round_trip_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::new("m");
        s.user("first");
        s.assistant("one");
        s.add_checkpoint(0, "turn 0".to_string());
        s.user("second");
        s.assistant("two");
        s.add_checkpoint(1, "turn 1".to_string());

        let path = s.save(dir.path()).unwrap();
        let back = Session::load(&path).unwrap();

        assert_eq!(back.checkpoints.len(), 2);
        assert_eq!(back.checkpoints[0].turn_id, 0);
        assert_eq!(back.checkpoints[0].label, "turn 0");
        assert_eq!(back.checkpoints[1].turn_id, 1);
        assert_eq!(back.checkpoints[1].label, "turn 1");
    }

    #[test]
    fn write_receipts_with_turn_id_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::new("m");
        s.user("edit it");

        let receipt = WriteReceipt {
            at_ms: 1_000,
            path: "src/a.rs".into(),
            before: "one\n".into(),
            after: "two\n".into(),
            turn_id: Some(0),
        };
        s.record_write(receipt.clone());

        let path = s.save(dir.path()).unwrap();
        let back = Session::load(&path).unwrap();

        assert_eq!(back.writes.len(), 1);
        assert_eq!(back.writes[0].turn_id, Some(0));
        assert_eq!(back.writes[0].path, "src/a.rs");
        assert_eq!(back.writes[0].before, "one\n");
        assert_eq!(back.writes[0].after, "two\n");
    }

    #[test]
    fn a_delegated_fleet_round_trips_with_its_spend() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = Session::new("m");
        session.subagents.push(SubagentRecord {
            record: SubagentRecord::KIND.to_string(),
            agent_id: "run-1".into(),
            parent_id: None,
            root_id: None,
            session_id: Some("payments".into()),
            role: "sentinel".into(),
            task: "audit auth".into(),
            status: "done".into(),
            spawn_seq: 1,
            depth: 1,
            model: Some("m".into()),
            worktree: None,
            unread: true,
            remote: true,
            activity: vec!["returned: no findings".into()],
            usage: Some(SubagentUsageRecord {
                tokens: 2_100,
                usd: 0.004,
                turns: 2,
                tool_calls: 3,
                estimated: false,
            }),
            started_ms: Some(1_000),
            finished_ms: Some(2_000),
            current: None,
        });

        let path = session.save(dir.path()).unwrap();
        let back = Session::load(&path).unwrap();

        assert_eq!(back.subagents.len(), 1);
        assert_eq!(back.subagents[0].role, "sentinel");
        assert_eq!(back.subagents[0].status, "done");
        assert_eq!(back.subagents[0].usage.unwrap().tokens, 2_100);
        assert_eq!(back.messages.len(), 0, "a subagent row is not a message");
    }

    fn loss_row(record_id: &str, seq: usize, prev_hash: Option<&str>) -> CompactionLossRow {
        CompactionLossRow::new(serde_json::json!({
            "schema": "mn-compaction-loss/1",
            "record_id": record_id,
            "seq_in_session": seq,
            "prev_hash": prev_hash,
            "session_id": "sess-1",
            "counts": { "summarised": 1, "dropped": 0 },
        }))
    }

    #[test]
    fn compaction_loss_rows_round_trip_with_their_chain_across_save_and_reload() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = Session::new("m");
        session.user("first");
        session.assistant("one");
        let first = loss_row("id-a", 0, None);
        let second = loss_row("id-b", 1, Some("id-a"));
        session.append_loss_record(first.clone());
        session.append_loss_record(second.clone());
        assert_eq!(
            session.compaction_losses(),
            &[first.clone(), second.clone()]
        );

        let path = session.save(dir.path()).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"version\":7"), "{raw}");
        assert!(
            raw.contains("\"record\":\"compaction_loss\""),
            "the rows carry their discriminator: {raw}"
        );

        let back = Session::load(&path).unwrap();
        assert_eq!(back.compaction_losses(), &[first, second]);
        assert_eq!(back.messages.len(), 2, "a loss row is not a message");
        let losses = back.compaction_losses();
        assert_eq!(losses[0].seq_in_session(), Some(0));
        assert_eq!(losses[0].prev_hash(), None);
        assert_eq!(losses[0].record_id(), Some("id-a"));
        assert_eq!(losses[1].seq_in_session(), Some(1));
        assert_eq!(
            losses[1].prev_hash(),
            Some("id-a"),
            "the chain link survives the reload"
        );
        assert_eq!(losses[1].record_id(), Some("id-b"));
        assert_eq!(
            losses[1].loss["counts"]["summarised"],
            serde_json::json!(1),
            "the payload is carried verbatim, nested fields included"
        );
    }

    #[test]
    fn a_file_written_before_compaction_loss_rows_existed_loads_with_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v6.jsonl");
        std::fs::write(
            &path,
            "{\"version\":6,\"id\":\"old\",\"model\":\"m\",\"created_ms\":1}\n\
             {\"role\":\"user\",\"content\":\"hi\",\"at_ms\":1}\n\
             {\"at_ms\":2,\"total_tokens\":10,\"prefix_hash\":\"0\",\"layer_tokens\":[0,0,0,10],\
             \"pieces\":1,\"input_tokens\":5,\"output_tokens\":5,\"cache_read_tokens\":0,\
             \"cache_write_tokens\":0}\n",
        )
        .unwrap();
        let session = Session::load(&path).unwrap();
        assert_eq!(session.messages.len(), 1);
        assert_eq!(session.receipts.len(), 1, "v6 rows still classify");
        assert!(
            session.compaction_losses().is_empty(),
            "no loss rows before v7, and none are invented"
        );
        assert!(load_loss_records(&path).unwrap().is_empty());
    }

    #[test]
    fn load_loss_records_reads_the_rows_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = Session::new("m");
        session.user("hi");
        session.append_loss_record(loss_row("id-a", 0, None));

        let path = session.save(dir.path()).unwrap();
        let rows = load_loss_records(&path).unwrap();
        assert_eq!(rows, session.compaction_losses());
        assert_eq!(rows[0].record, CompactionLossRow::KIND);
    }

    #[test]
    fn a_compaction_loss_line_without_an_object_payload_is_malformed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad-loss.jsonl");
        std::fs::write(
            &path,
            "{\"version\":7,\"id\":\"s\",\"model\":\"m\",\"created_ms\":1}\n\
             {\"record\":\"compaction_loss\",\"loss\":\"not a record\"}\n",
        )
        .unwrap();
        let error = format!("{:#}", Session::load(&path).unwrap_err());
        assert!(error.contains("compaction loss"), "{error}");
    }

    const HEADER_LINE: &str = "{\"version\":7,\"id\":\"s1\",\"model\":\"m\",\"created_ms\":1}\n";

    fn session_file(dir: &tempfile::TempDir, name: &str, contents: &str) -> PathBuf {
        let path = dir.path().join(name);
        fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn tolerant_load_recovers_the_prefix_before_a_torn_last_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = session_file(
            &dir,
            "torn-tail.jsonl",
            &format!(
                "{HEADER_LINE}\
                 {{\"role\":\"user\",\"content\":\"hello\",\"at_ms\":1}}\n\
                 {{\"role\":\"assistant\",\"content\":\"hi\",\"at_ms\":2}}\n\
                 {{\"role\":\"user\",\"content\":\"hel"
            ),
        );

        assert!(
            Session::load(&path).is_err(),
            "the strict load still refuses the whole file"
        );

        let (session, report) = Session::load_tolerant(&path).unwrap();
        assert_eq!(session.messages.len(), 2);
        assert_eq!(session.messages[1].content, "hi");
        assert_eq!(report.recovered_turns, 1);
        assert_eq!(report.dropped_tail_lines, 1);
        assert_eq!(report.first_error_line, Some(4));
        assert!(!report.is_clean());
    }

    #[test]
    fn tolerant_load_stops_at_a_torn_middle_line_and_keeps_only_the_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let path = session_file(
            &dir,
            "torn-middle.jsonl",
            &format!(
                "{HEADER_LINE}\
                 {{\"role\":\"user\",\"content\":\"first\",\"at_ms\":1}}\n\
                 {{\"role\":\"assistant\",\"content\":\"ans\n\
                 {{\"role\":\"assistant\",\"content\":\"one\",\"at_ms\":2}}\n\
                 {{\"role\":\"user\",\"content\":\"second\",\"at_ms\":3}}\n\
                 {{\"role\":\"assistant\",\"content\":\"two\",\"at_ms\":4}}\n"
            ),
        );

        let (session, report) = Session::load_tolerant(&path).unwrap();
        assert_eq!(
            session.messages.len(),
            1,
            "later lines are dropped even though they would parse: the prefix is all that is known good"
        );
        assert_eq!(session.messages[0].content, "first");
        assert_eq!(report.recovered_turns, 1);
        assert_eq!(
            report.dropped_tail_lines, 4,
            "the torn line and everything after it"
        );
        assert_eq!(report.first_error_line, Some(3));
    }

    #[test]
    fn tolerant_load_refuses_an_empty_file_like_the_strict_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = session_file(&dir, "empty.jsonl", "");

        let err = Session::load_tolerant(&path).unwrap_err();
        assert!(format!("{err:#}").contains("empty"), "{err:#}");
    }

    #[test]
    fn tolerant_load_of_an_all_valid_file_reports_no_drops() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = Session::new("m");
        session.user("first");
        session.assistant("one");
        session.user("second");
        session.assistant("two");
        session.record_receipt(receipt(1, Some(10)));
        let path = session.save(dir.path()).unwrap();

        let (loaded, report) = Session::load_tolerant(&path).unwrap();
        assert_eq!(loaded.messages, session.messages);
        assert_eq!(loaded.receipts, session.receipts);
        assert_eq!(report.recovered_turns, 2);
        assert_eq!(report.dropped_tail_lines, 0);
        assert_eq!(report.first_error_line, None);
        assert!(report.is_clean());
        assert_eq!(
            loaded.messages.len(),
            Session::load(&path).unwrap().messages.len(),
            "a clean tolerant load agrees with the strict one"
        );
    }

    #[test]
    fn tolerant_load_recovers_the_prefix_before_json_truncated_at_eof() {
        let dir = tempfile::tempdir().unwrap();
        let path = session_file(
            &dir,
            "truncated.jsonl",
            &format!(
                "{HEADER_LINE}\
                 {{\"role\":\"user\",\"content\":\"hello\",\"at_ms\":1}}\n\
                 {{\"role\":\"assistant\",\"content\":\"hi\",\"at_ms\":2}}\n\
                 {{\"role\":\"user\",\"content\":\"a question cut off mid-str"
            ),
        );

        let (session, report) = Session::load_tolerant(&path).unwrap();
        assert_eq!(session.messages.len(), 2);
        assert_eq!(report.recovered_turns, 1);
        assert_eq!(report.dropped_tail_lines, 1);
        assert_eq!(report.first_error_line, Some(4));
    }

    #[test]
    fn tolerant_load_stops_at_a_well_formed_line_with_the_wrong_shape() {
        let dir = tempfile::tempdir().unwrap();
        // Valid JSON, but a message with neither `content` nor `at_ms`: the
        // typed parse fails where the syntax parse succeeds, and stopping
        // there is the same rule as for a torn line.
        let path = session_file(
            &dir,
            "wrong-shape.jsonl",
            &format!(
                "{HEADER_LINE}\
                 {{\"role\":\"user\",\"content\":\"first\",\"at_ms\":1}}\n\
                 {{\"role\":\"user\"}}\n\
                 {{\"role\":\"assistant\",\"content\":\"one\",\"at_ms\":2}}\n"
            ),
        );

        let (session, report) = Session::load_tolerant(&path).unwrap();
        assert_eq!(session.messages.len(), 1);
        assert_eq!(report.recovered_turns, 1);
        assert_eq!(report.dropped_tail_lines, 2);
        assert_eq!(report.first_error_line, Some(3));
    }

    #[test]
    fn tolerant_load_ignores_blank_lines_but_counts_them_in_line_numbers() {
        let dir = tempfile::tempdir().unwrap();
        let path = session_file(
            &dir,
            "blanks.jsonl",
            &format!(
                "{HEADER_LINE}\
                 {{\"role\":\"user\",\"content\":\"first\",\"at_ms\":1}}\n\
                 \n\
                 not json\n\
                 {{\"role\":\"assistant\",\"content\":\"one\",\"at_ms\":2}}\n"
            ),
        );

        let (session, report) = Session::load_tolerant(&path).unwrap();
        assert_eq!(session.messages.len(), 1);
        assert_eq!(report.recovered_turns, 1);
        assert_eq!(
            report.dropped_tail_lines, 2,
            "the blank line is not a dropped line"
        );
        assert_eq!(
            report.first_error_line,
            Some(4),
            "line 3 is blank, so the bad line is physical line 4"
        );
    }

    #[test]
    fn tolerant_load_still_refuses_a_bad_header_and_a_newer_format() {
        let dir = tempfile::tempdir().unwrap();

        let bad_header = session_file(&dir, "bad-header.jsonl", "not a header\n");
        let err = Session::load_tolerant(&bad_header).unwrap_err();
        assert!(
            format!("{err:#}").contains("session header is not valid JSON"),
            "{err:#}"
        );

        let future = FORMAT_VERSION + 1;
        let newer = session_file(
            &dir,
            "newer.jsonl",
            &format!("{{\"version\":{future},\"id\":\"f\",\"model\":\"m\",\"created_ms\":1}}\n"),
        );
        let err = Session::load_tolerant(&newer).unwrap_err();
        assert!(format!("{err:#}").contains("newer memnoth"), "{err:#}");
    }

    fn header(incognito: bool) -> Header {
        Header {
            version: FORMAT_VERSION,
            id: "s1".into(),
            model: "m".into(),
            created_ms: 1,
            project_id: None,
            incognito,
        }
    }

    #[test]
    fn a_new_session_is_not_incognito_and_the_header_omits_the_default() {
        let session = Session::new("m");
        assert!(!session.incognito);
        assert!(!session.is_incognito());

        // `false` is the default, so it is not written at all: a normal
        // session file stays byte-for-byte what it was before the field
        // existed, and reading it back still yields `false`.
        let text = serde_json::to_string(&header(false)).unwrap();
        assert!(!text.contains("incognito"), "{text}");
        let back: Header = serde_json::from_str(&text).unwrap();
        assert!(!back.incognito);
    }

    #[test]
    fn an_incognito_header_round_trips_as_true() {
        let text = serde_json::to_string(&header(true)).unwrap();
        assert!(text.contains("\"incognito\":true"), "{text}");
        let back: Header = serde_json::from_str(&text).unwrap();
        assert!(back.incognito);
    }

    #[test]
    fn incognito_constructors_mark_the_session_and_a_fork_keeps_the_mark() {
        let via_new = Session::new_incognito("m");
        assert!(via_new.incognito);
        assert!(via_new.is_incognito());

        let via_builder = Session::new("m").with_incognito(true);
        assert!(via_builder.is_incognito());

        let from_rows = Session::from_rows("rows-id", "m", [(Role::User, "hi".to_string())])
            .with_incognito(true);
        assert!(from_rows.is_incognito());

        // Clearing is a construction-time choice, not a live toggle: the
        // builder takes the value it is given.
        assert!(
            !Session::new_incognito("m")
                .with_incognito(false)
                .is_incognito()
        );

        // A fork is a copy of the same conversation, so it inherits the
        // mark — and with it the save refusal.
        assert!(via_new.fork("t1").is_incognito());
    }

    #[test]
    fn saving_an_incognito_session_is_refused_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        // A sessions dir that does not exist yet: the refusal must happen
        // before the save creates anything, not after.
        let sessions_dir = dir.path().join("sessions");
        let mut session = Session::new_incognito("m");
        session.user("a secret that stays in memory");

        let err = session.save(&sessions_dir).unwrap_err();
        let message = format!("{err:#}");
        assert!(message.contains("incognito"), "{message}");

        assert!(
            !sessions_dir.join(format!("{}.jsonl", session.id)).exists(),
            "no session file may appear for an incognito session"
        );
        assert!(
            !sessions_dir.exists(),
            "the refusal precedes directory creation, so nothing is left behind"
        );
    }

    #[test]
    fn a_file_written_before_incognito_existed_loads_as_not_incognito() {
        let dir = tempfile::tempdir().unwrap();
        // No `incognito` key in the header at all — the shape every file
        // written before this field existed has.
        let path = session_file(
            &dir,
            "pre-incognito.jsonl",
            "{\"version\":6,\"id\":\"old\",\"model\":\"m\",\"created_ms\":1}\n\
             {\"role\":\"user\",\"content\":\"hi\",\"at_ms\":1}\n",
        );

        let session = Session::load(&path).unwrap();
        assert!(!session.incognito);
        assert!(!session.is_incognito());

        let (tolerant, report) = Session::load_tolerant(&path).unwrap();
        assert!(report.is_clean());
        assert!(!tolerant.is_incognito());
    }

    #[test]
    fn a_header_marked_incognito_loads_as_incognito_and_then_refuses_to_save() {
        // `save` never writes such a file, but an explicitly exported
        // transcript can carry the mark; loading it must surface the mark
        // in memory, and saving that session must refuse in turn.
        let dir = tempfile::tempdir().unwrap();
        let path = session_file(
            &dir,
            "exported-incognito.jsonl",
            "{\"version\":6,\"id\":\"exp\",\"model\":\"m\",\"created_ms\":1,\"incognito\":true}\n\
             {\"role\":\"user\",\"content\":\"hi\",\"at_ms\":1}\n",
        );

        let session = Session::load(&path).unwrap();
        assert!(session.incognito);
        assert!(session.is_incognito());
        assert_eq!(session.messages.len(), 1);

        let out = dir.path().join("elsewhere");
        let err = session.save(&out).unwrap_err();
        assert!(format!("{err:#}").contains("incognito"), "{err:#}");
        assert!(!out.exists());
    }

    #[test]
    fn a_normal_session_still_round_trips_through_disk_as_not_incognito() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = Session::new("m");
        session.user("hi");
        let path = session.save(dir.path()).unwrap();

        let back = Session::load(&path).unwrap();
        assert!(!back.is_incognito());
        assert_eq!(back.messages, session.messages);
    }
}
