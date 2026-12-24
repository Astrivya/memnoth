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
