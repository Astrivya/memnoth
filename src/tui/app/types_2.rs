/// A cheap snapshot of one job, taken under the shared registry lock so the
/// UI never renders while holding it.
struct JobSnapshot {
    id: String,
    command: String,
    status: crate::tui::jobs::JobStatus,
    started_at: String,
    exit: Option<i32>,
    tail: Vec<String>,
}

/// The structured payload behind a finished tool row, when the provider's
/// call carried enough to draw a case-file card: what was claimed, where,
/// and what it replaced. Built from the call's own arguments at input
/// time and completed at finish; never reconstructed from the row's label
/// afterwards, and `None` on every entry that is not a finished tool call
/// of a carded kind.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolCard {
    /// `edit_file` with a non-empty `old`: a claim superseding text that
    /// was there. `at_ms` is the entry's own stamp (when the call row
    /// opened), so the provenance row and the layer headers read one
    /// clock. The schema carries no reason field, so neither does the
    /// card: marginalia would be invented, not reported.
    Edit {
        path: String,
        old: String,
        new: String,
        at_ms: i64,
    },
    /// A whole-file write: `write_file`, or `edit_file` with an empty `old`.
    /// `replaced` starts false and is refined at finish when the result says
    /// the file already existed, so the card can name create vs replace
    /// without guessing.
    Write {
        path: String,
        new: String,
        replaced: bool,
    },
    /// `read_file`: an exhibit. One entry per call; consecutive reads are
    /// grouped into one exhibits block at render time. The range is the
    /// 1-based inclusive range the call asked for, when it asked for both
    /// ends.
    Read {
        items: Vec<(String, Option<(u32, u32)>)>,
    },
    /// A shell call (`run_command`, or a `!` line): the command, the last
    /// lines it printed, and how it ended.
    Shell {
        cmd: String,
        tail: String,
        ok: bool,
        secs: Option<f64>,
    },
}
impl ToolCard {
    /// The spine glyph for the card kind: a claim is a diamond, an exhibit
    /// a round marker, a run a pointer. Outcome rides in words beside it.
    pub fn glyph(&self) -> &'static str {
        match self {
            ToolCard::Edit { .. } | ToolCard::Write { .. } => "◆",
            ToolCard::Read { .. } => "●",
            ToolCard::Shell { .. } => "▸",
        }
    }

    /// The file the card is about, when it is about exactly one file.
    pub fn path(&self) -> Option<&str> {
        match self {
            ToolCard::Edit { path, .. } | ToolCard::Write { path, .. } => Some(path),
            ToolCard::Read { items } => items.first().map(|(path, _)| path.as_str()),
            ToolCard::Shell { .. } => None,
        }
    }

    /// Whether the card starts ready to read. Code changes are the point of
    /// the turn, so edits and writes open the whole change; reads stay an
    /// exhibit line, a passing shell run stays folded, and a failed run opens
    /// so its error tail is on screen.
    pub fn default_expanded(&self, failed: bool) -> bool {
        match self {
            ToolCard::Edit { .. } | ToolCard::Write { .. } => true,
            ToolCard::Read { .. } => false,
            ToolCard::Shell { .. } => failed,
        }
    }
}
/// One entry in the transcript. Wrapped lines still belong to one entry.
#[derive(Debug, Clone)]
pub struct Entry {
    /// Who it is from.
    pub role: EntryRole,
    /// The text, possibly multi-line.
    pub text: String,
    /// When the line was produced, in milliseconds since the Unix epoch.
    ///
    /// Recorded at the moment it happened — the turn's own `at_ms` when a
    /// session is resumed, the clock when the line is written. It is never
    /// stamped while drawing: a render-time clock would make every row read as
    /// the moment the screen last repainted, which is a fact about the terminal
    /// rather than about the conversation.
    pub at_ms: i64,
    /// Still streaming: the last visual line carries the caret glyph.
    pub live: bool,
    /// Expanded state for reasoning and correlated tool details.
    pub expanded: bool,
    /// Whether a finished run of tool calls has been unfolded. Kept apart from
    /// `expanded`: the summary opens the individual rows, and only a second
    /// click on a row opens that row's evidence.
    pub group_expanded: bool,
    /// Whether the person explicitly toggled this entry's group. An edit
    /// opens its Work group by default, but that default must not undo a
    /// manual collapse later in the same turn.
    pub group_touched: bool,
    /// Whether a delegated child settled as failed (agent rows only).
    pub agent_failed: bool,
    /// Provider run id of the delegated child this row tracks, so Started,
    /// Progress and Returned resolve the same chat row in place.
    pub agent_run_id: Option<String>,
    /// How long reasoning took, once it settled. `None` for every other role
    /// and for reasoning that is still streaming; the header reads it as
    /// `Thought for 4.2s` instead of inventing a duration.
    pub duration_ms: Option<i64>,
    /// The turn's pace, stamped when the answer settles: `17s · 5.5 tps ·
    /// ↑24k ↓8`. Rendered as one dim line under the answer; never persisted,
    /// because the receipt already carries the same numbers in the file.
    pub stats: Option<String>,
    /// Full per-turn metrics moved out of the footer into the Evidence
    /// overlay: elapsed time, throughput, tool count, token total and belief
    /// writes. Never rendered inline and never persisted.
    pub turn_detail: Option<String>,
    /// Provider call identity, present for event-correlated live tool rows.
    pub tool_call_id: Option<String>,
    /// Sanitized, bounded result detail; hidden until the call row is expanded.
    pub tool_detail: Option<String>,
    /// The provider's tool name, kept after `text` becomes a human label so a
    /// later input delta can re-render the row instead of appending JSON to it.
    pub tool_name: Option<String>,
    /// The case-file card payload, begun when the call's arguments arrive
    /// and completed when its outcome lands. Rendered only on a finished
    /// tool row (`ToolDone`/`ToolFailed`) with `[ui] tool_cards` on;
    /// `None` keeps today's plain-text row.
    pub card: Option<ToolCard>,
    /// Concrete follow-up prompts for a finished answer, rendered directly
    /// under it. Empty for every other role and for streaming/live answers.
    /// Never persisted: they belong to this screen, not to the session file.
    pub follow_ups: Vec<FollowUp>,
}
/// How close in time two presses on one cell must be to count as a double
/// click: 500 ms, the default most desktops use.
const DOUBLE_CLICK_MS: i64 = 500;
/// Something the header says needs a person, and the line that fixes it.
///
/// The pair travels together so no key has to guess: the header renders
/// `label · fix`, and `ctrl-g` runs `fix` through the prompt exactly as if it had
/// been typed. A label with no command would be a riddle, and a command with no
/// label would be a key that does something unexplained.
#[derive(Debug, Clone)]
pub struct Attention {
    /// What is wrong, e.g. `graph not indexed`.
    pub label: String,
    /// The command that resolves it, e.g. `/kg index`.
    pub fix: String,
}
/// A session the person asked to open, waiting for the loop that owns the file.
///
/// The screen may ask — `/new`, or a row in the sessions picker — but it cannot
/// perform: the `Session` and its single writer live in the run loop, and two
/// writers on one conversation is how a transcript forks. So the request parks
/// here and the loop takes it before drawing the next frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionSwitch {
    /// A conversation that does not exist yet, under the name given.
    New(String),
    /// An existing conversation, by the name `--resume` would take.
    Open(String),
    /// Rename a conversation. The file name is the identity, so this can only be
    /// done by whoever holds the session it names.
    Rename { from: String, to: String },
}
/// A sent message picked in `/rewind`: the one an edit replaces, or the one a
/// fork starts from.
///
/// The screen and the session file are separate lists (slash commands are on
/// screen but not in the file), so the message is found again by its text and
/// by how many identical `you` lines came before it, and `entry` is checked to
/// still hold that text before anything is cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingEdit {
    /// Index into `App::entries` of the original `you` line.
    pub entry: usize,
    /// The original text, as sent.
    pub text: String,
    /// How many earlier `you` lines had exactly this text.
    pub occurrence: usize,
}
/// An untrusted `/cd` destination awaiting an explicit decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCd {
    /// The path exactly as typed, so spaces survive.
    pub raw: String,
}
/// The folders bare `/cd` offers, with the row the arrow keys are on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdPicker {
    /// The folder whose immediate subdirectories are listed.
    pub root: PathBuf,
    /// Sorted subdirectories, already capped by the folder lister.
    pub entries: Vec<PathBuf>,
    /// Index into `entries`.
    pub selected: usize,
}
/// The session screen's state.
#[derive(Debug)]
pub struct App {
    /// Session name (`--resume`, or `session`).
    pub name: String,
    /// Whether the file already existed when the session opened.
    pub resumed: bool,
    /// This launch was explicitly asked to resume a named session.
    pub resume_requested: bool,
    /// `/config set provider.*` saved the provider to disk in this session, so
    /// the persisted provider must survive the next settings refresh (a
    /// `/models` pick is session-only and must not).
    pub provider_persisted: bool,
    /// A session to open as soon as the loop can swap the file it records.
    pub pending_session: Option<SessionSwitch>,
    /// A sent message that `/rewind`'s `e` put back in the composer. The next
    /// submit cuts the session back to just before it, so the model does not
    /// read the old answer beside the edited question.
    pub pending_edit: Option<PendingEdit>,
    /// A sent message `/rewind`'s `f` picked to start a new conversation from.
    /// The run loop writes the fork and opens it, because only it holds the
    /// session file.
    pub pending_fork: Option<PendingEdit>,
    /// A line typed on the brief, waiting for the fresh conversation the loop
    /// opens for it. The brief can stand over a resumed file, and a question
    /// typed at it must not be filed into that file.
    pub pending_prompt: Option<String>,
    /// What the startup screen shows, or `None` for a plain empty transcript.
    pub home: Option<Home>,
    /// Which row of `next` the selection is on.
    pub home_cursor: usize,
    /// The brief is in front. Set at launch (so a session file is history to
    /// continue, not a screen to be dropped into), by `/home`, and cleared by
    /// the first thing that adds to the transcript.
    pub home_visible: bool,
    /// Transcript, oldest first.
    pub entries: Vec<Entry>,
    /// The line being edited.
    pub input: String,
    /// Cursor position, in characters (not bytes).
    pub cursor: usize,
    /// Anchor for the composer's keyboard or mouse selection, in character
    /// indices. `None` when no range is selected; `cursor` is the moving end.
    pub composer_anchor: Option<usize>,
    /// Composer snapshots for Ctrl+Z / redo, oldest first.
    pub input_undo: Vec<(String, usize)>,
    pub input_redo: Vec<(String, usize)>,
    /// Composer text origin, wrap width, scroll offset and visible row count,
    /// cached by the footer drawer so pointer drags map to character indices.
    pub composer_origin: (u16, u16),
    pub composer_usable: usize,
    pub composer_first_row: usize,
    pub composer_visible_rows: usize,
    /// Cell and time of the last press in the composer, so a second press on
    /// the same cell inside [`DOUBLE_CLICK_MS`] selects the word under it.
    pub composer_last_click: Option<(u16, u16, i64)>,
    /// A double click chose a whole word. The release that follows must keep
    /// that range instead of collapsing it to the pressed cell, and a drag
    /// clears the flag so the drag can still extend the selection.
    pub composer_word_selected: bool,
    /// Files read for the next turn. Taken when the turn is sent, so a chip
    /// can never describe something a previous turn already carried.
    pub attachments: Vec<crate::provider::Attachment>,
    /// Previously submitted lines, oldest first.
    pub history: Vec<String>,
    /// Where `history` navigation currently is.
    pub history_pos: Option<usize>,
    /// What was being typed before history navigation started.
    draft: String,
    /// First visible visual line.
    pub scroll: usize,
    /// Whether the view follows new output.
    pub follow: bool,
    /// Screen row the pointer last sat on, absolute. Feeds the one hover
    /// transcript has: the `ctrl-r` hint on the latest expandable header
    /// appears only while the pointer rests on it.
    pub mouse_row: Option<u16>,
    /// Follow-up buttons currently on screen, paired with the entry they hang
    /// under. Ephemeral: cleared when a new turn starts or the context changes,
    /// so a late result can never offer an action on a newer answer.
    pub follow_ups: Vec<(usize, Vec<FollowUp>)>,
    /// Which follow-up button has keyboard focus, when the transcript owns it.
    pub follow_up_focus: Option<usize>,
    /// Screen row each visible follow-up button was drawn on, absolute. Filled
    /// by the drawer so a click can be mapped back to a concrete prompt.
    pub follow_up_rows: Vec<(u16, usize)>,
    /// Screen row of every visible detail header, paired with its entry index.
    /// Filled by the drawer so a click can open a historical reasoning or tool
    /// block, not only the newest one `ctrl-r` can reach.
    pub detail_rows: Vec<(u16, DetailTarget)>,
    /// Visual-line indices (into the last `visual_lines` result) that are
    /// follow-up buttons, paired with their flat button index. Refreshed on
    /// every `visual_lines` call so the drawer and the hit-test agree.
    pub follow_up_line_indices: Vec<(usize, usize)>,
    /// Short-lived footer status, such as a clipboard confirmation.
    pub notification: Option<(String, std::time::Instant)>,
    /// Visual transcript lines being selected by a mouse drag. These are the
    /// current screen coordinates, refreshed from the keys below on every draw.
    pub selection_anchor: Option<usize>,
    pub selection: Option<(usize, usize)>,
    /// Stable identity of the drag endpoints: `(entry index, wrapped row within
    /// that entry)`. Visual indices change when text re-wraps on a resize or a
    /// new turn lands; these do not, so a selection never drifts to a different
    /// passage when the viewport changes.
    selection_anchor_key: Option<(usize, usize)>,
    selection_key: Option<((usize, usize), (usize, usize))>,
    /// Rendered home rows and their selection state, indexed from the top row.
    pub home_selection_anchor: Option<usize>,
    pub home_selection: Option<(usize, usize)>,
    pub home_selection_lines: Vec<String>,
    pub home_selection_origin: (u16, u16),
    pub home_selection_width: u16,
    /// Rendered rows in the right context rail for mouse selection/copy.
    pub rail_selection_anchor: Option<usize>,
    pub rail_selection: Option<(usize, usize)>,
    pub rail_selection_lines: Vec<String>,
    pub rail_selection_origin: (u16, u16),
    pub rail_selection_width: u16,
    /// An untrusted `/cd` destination awaiting an explicit decision. The
    /// chosen mode is applied by the run loop, which has the context and the
    /// session store; the pure state only holds what the person typed.
    pub pending_cd: Option<PendingCd>,
    /// Bare `/cd` opened a list of the current folder's subdirectories. The
    /// run loop owns the keys and applies the selected folder through the same
    /// resolution and trust path as a typed `/cd <path>`.
    pub cd_picker: Option<CdPicker>,
    /// Set when Enter was pressed; the run loop performs the dispatch so the
    /// pure state never needs an `AppContext`.
    pub pending_submit: bool,
    /// Set while a model turn is running on the worker thread.
    pub busy: bool,
    /// The live answer entry the stream is writing, if any. One entry per
    /// turn: deltas append to it, and the finished turn replaces its text
    /// with the authoritative answer before persisting.
    pub stream_answer: Option<usize>,
    /// The first answer entry of the turn in flight. A turn with tool calls
    /// grows several answer segments; the finished turn folds them back
    /// into this one, so the transcript keeps the whole answer in one block
    /// even though the text arrived in pieces around the tools.
    pub stream_answer_first: Option<usize>,
    /// The live thinking entry the stream is writing, if any.
    pub stream_think: Option<usize>,
    /// First transcript index after the latest tool. Reasoning resumed after a
    /// tool belongs in that later phase, before its answer.
    pub stream_reasoning_boundary: Option<usize>,
    /// When the turn in flight started, for the busy line's elapsed time.
    pub turn_started_ms: i64,
    /// Characters that arrived in each of the last eight half-seconds, oldest
    /// first: the live output waveform. Fixed width, so a long turn cannot
    /// grow it; the newest bucket is always the last one.
    pub stream_wave: [u32; crate::motion::WAVE_BUCKETS],
    /// When the newest waveform bucket opened.
    pub stream_wave_at: i64,
    /// When the last delta landed, for the stall read. Zero when the turn has
    /// produced nothing yet.
    pub stream_last_ms: i64,
    /// A write waiting for the person's yes, rendered as a modal.
    pub approval: Option<String>,
    /// The rendered context pane (legacy string).
    pub context: String,
    /// The model the next turn would use, shown beside the prompt. Read from
    /// the config on refresh, not on every frame: a file read per keystroke is
    /// the wrong price for a label.
    pub model: String,
    /// Last provider-reported prompt size and known model window.
    pub context_window_used: Option<u64>,
    /// Post-compaction occupancy for the live session until the next turn
    /// reports its own reading. Scoped by session id so `/new` cannot inherit it.
    pub context_compaction_used: Option<(String, u64)>,
    pub context_window_size: Option<u64>,
    /// Where the active model's context limit came from, if known.
    pub context_window_source: Option<String>,
    pub context_model: String,
    pub context_provider: String,
    pub context_window_override_active: bool,
    pub context_discovery_key: Option<String>,
    pub context_window_cache: std::collections::HashMap<String, u64>,
    /// Reasoning budget currently configured for the selected model.
    pub reasoning_effort: Option<String>,
    /// Plan mode asks for a read-only plan and refuses every proposed write.
    /// What the next turn is for. Five modes, each refusing something.
    pub mode: crate::mode::Mode,
    /// The mode the in-flight turn actually started with. A mode switch while
    /// busy applies to the next prompt, so the border must keep naming this
    /// mode until the turn settles.
    pub turn_mode: Option<crate::mode::Mode>,
    /// How much of it runs unasked.
    pub autonomy: crate::mode::Autonomy,
    /// The graph's state when it needs a person, with the verb that fixes it.
    ///
    /// `None` when the graph is indexed and current — the header shows nothing
    /// rather than repeating counters `/home` already prints.
    pub graph_attention: Option<Attention>,
    /// The background graph index, when launch started one. The home row reads
    /// its stage every frame; see [`crate::tui::graph_index`].
    pub(crate) graph_index: crate::tui::graph_index::GraphIndex,
    /// A graph-status read running off the UI thread (after `/cd`), landed
    /// on the next pass of the loop. The status walk compares every file in
    /// the new root against the index; doing it inline froze the frame
    /// after a move for as long as the new tree took to walk.
    pub(crate) graph_status_rx: Option<std::sync::mpsc::Receiver<crate::tui::GraphStatus>>,
    /// Deferred-launch compute (vault prepare, brief facts, settings,
    /// account) running off the UI thread; landed by the loop drain in
    /// `run_inner`. Launch used to run all of it inline after the first
    /// frame — on a slow or large machine the brief froze with every key
    /// queued unread, Ctrl-C included.
    pub(crate) launch_rx: Option<std::sync::mpsc::Receiver<crate::tui::LaunchCompute>>,
    /// Last graph status actually read. `refresh` reuses it instead of
    /// re-walking the workspace per submit; a fresh read lands off-thread
    /// through `graph_status_rx` and replaces this.
    pub(crate) graph_status: Option<crate::tui::GraphStatus>,
    /// Last resolved provider settings, keyed by a hash of the config they
    /// were resolved from. Resolution walks the credential store; the brief
    /// rebuild after every command paid that walk every time.
    pub(crate) settings_cache: Option<(u64, Result<crate::provider::Settings, String>)>,
    /// The row a running verb is working on, when that verb has one.
    pub(crate) verb_row: Option<crate::tui::graph_index::VerbRow>,
    /// Workspace root, shortened for the header.
    pub root: String,
    /// The folder the session was launched from (`--root`, or the process
    /// working directory). `/cd` moves `root`; this never moves, so the bare
    /// `/cd` list always has one `r reset` row that returns there. Empty until
    /// the run loop records it, which is also what a screen built in a test
    /// sees.
    pub launch_root: PathBuf,
    /// Vault path, shortened for the header.
    pub vault: String,
    /// Last transcript viewport, in characters/lines, for scrolling.
    view_width: usize,
    view_height: usize,
    /// First screen row of the transcript. The composer and header move it; a
    /// mouse drag has to map a terminal row through it, not assume row zero.
    transcript_origin_y: u16,
    /// Bumped whenever the rendered transcript changes. Paired with the width
    /// this is the cache key for the wrapped rows, so an idle frame reuses them.
    visual_revision: u64,
    /// The last wrapped transcript. `Rc` keeps a cache hit O(1): the drawer gets
    /// a cheap handle instead of re-wrapping the whole history every frame.
    visual_cache: VisualCache,
    /// Set by the run loop; quitting is read after the draw.
    pub quit: bool,
    /// First ctrl-c while a turn is running cancels; the second quits. Reset by
    /// any other key, so the two presses must be deliberate.
    pub ctrl_c_armed: bool,
    /// Asked the run loop to drop the in-flight turn and discard its answer.
    pub cancel_turn: bool,
    /// Fuzzy path completion state for @file references.
    pub completion: CompletionState,
    /// The unified `@` picker: skills, agents and file paths in one list.
    pub mentions: MentionState,
    /// The next submitted line should interrupt the running turn and start
    /// immediately instead of waiting behind the answer. Plain Enter steers too;
    /// this only remembers an explicit request until the run loop sees it.
    pub steer_next: bool,
    /// Pending shell command (`!cmd`) awaiting sandbox policy confirmation.
    pub pending_shell: Option<PendingShell>,
    /// `install`/`uninstall` parked for a yes/no answer.
    pub pending_consent: Option<PendingConsent>,
    /// Whether the "not confined" line has been printed this session. Said
    /// once, because it is true of every command and repeating it under each
    /// one would train the reader to skip the line that matters.
    pub sandbox_notice_shown: bool,
    /// UI theme variant
    pub theme: Theme,
    /// Screen reader mode
    pub screen_reader: ScreenReaderMode,
    /// How much reasoning the transcript shows: the `[ui] thinking` key.
    pub thinking_view: ThinkingView,
    /// Whether finished tool rows draw as case-file cards: the
    /// `[ui] tool_cards` key, default on. Off, a tool row renders as the
    /// plain text it always was.
    pub tool_cards: bool,
    /// How much turn structure the default screen carries: calm, focus or
    /// verbose. Persisted under `[ui] detail`.
    pub detail_mode: DetailMode,
    /// Whether the optional Case File rail is toggled on for this session.
    pub dossier: bool,
    /// Terminal width measured on the last frame, used to choose the rail
    /// versus its narrow overlay fallback before a frame is drawn.
    pub screen_width: u16,
    /// Screen row and horizontal span of the context meter when drawn outside
    /// the rail, so a click can open the context surface.
    pub context_hit: Option<(u16, u16, u16)>,
    /// Entry indices whose tool card is currently opened. Membership is
    /// the card's expanded state; a card is inserted at finish when its
    /// kind starts opened (claims and creations do, failed runs do,
    /// exhibits and passing runs do not).
    pub expanded_tools: std::collections::HashSet<usize>,
    /// Per-entry Time-Fold scrub position for edit cards: 0.0 is the
    /// superseded belief made solid, 1.0 (the default) is the current
    /// claim at full emphasis.
    pub fold_pos: std::collections::HashMap<usize, f32>,
    /// Motion policy for live rows. Resolved from the terminal and the stored
    /// accessibility preferences, then read by every draw; no spinner is
    /// advanced by a timer of its own.
    pub motion: crate::motion::MotionPolicy,
    /// Transcript pane
    pub transcript_pane: TranscriptPane,
    /// Tasks pane
    pub tasks_pane: TasksPane,
    /// Real child processes behind the rail and the Work deck. Shared with the
    /// agent worker so `start_run` jobs appear here live.
    pub jobs: crate::tui::jobs::JobsHandle,
    /// Diff pane
    pub diff_pane: DiffPane,
    /// Active pane focus: 0 = transcript, 1 = context, 2 = tasks, 3 = diff
    pub active_pane: u8,
    /// Which pane layout the frame uses (0 = transcript-only, 1 = split).
    pub pane_layout: u8,
    /// Overlay stack for modal UIs
    pub overlay_stack: crate::tui::overlays::OverlayStack,
    /// The `/` dropdown: which commands match the line being typed.
    pub slash: crate::tui::slash::SlashMenu,
    /// The signed-in cloud account, when this machine has one.
    pub account: Option<String>,
    /// The org's recent activity from the last cloud fetch, newest first.
    /// Merged with the local board rows when the brief is rebuilt.
    pub remote_team: Vec<TeamUpdate>,
    /// When the last fetch started, so a rebuild every command cannot become
    /// a poll of the control plane.
    pub team_fetch_at: Option<std::time::Instant>,
    /// The background fetch's answer, drained by the tick loop.
    pub team_remote_tx: mpsc::Sender<Vec<TeamUpdate>>,
    pub team_remote_rx: mpsc::Receiver<Vec<TeamUpdate>>,
    /// The project this machine files sessions under, as `mn projects use`
    /// stored it, resolved to a name once at launch. `None` means the console's
    /// unassigned queue, which is a state worth showing rather than hiding.
    pub project: Option<String>,
    /// Sign-in events from the device-flow thread, and the sender kept beside
    /// the receiver so one attempt does not outlive the channel it reports on.
    pub login_tx: mpsc::Sender<crate::tui::login::LoginEvent>,
    pub login_rx: mpsc::Receiver<crate::tui::login::LoginEvent>,
    /// Set while a device flow is waiting for approval in the browser.
    pub login_busy: bool,
    /// When the current attempt started, so the footer can count the wait. A
    /// sign-in that says nothing for ten minutes reads as a hang.
    pub login_started: Option<std::time::Instant>,
    /// The code and the link of the attempt in flight, drawn above the prompt
    /// until it ends: the transcript's copy can be cleared or scrolled away.
    pub login_prompt: Option<crate::tui::login::LoginPrompt>,
    /// Asked of the waiting thread: set to stop the next poll. Each attempt owns
    /// its own flag, so a cancel cannot reach an attempt that already ended.
    pub login_cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Configuration
    pub config: crate::Config,
    /// Config file path
    pub config_path: std::path::PathBuf,
    /// The invocation's paths and credentials, for an overlay that talks to the
    /// cloud. `None` in a unit test, which must never open the keyring; the run
    /// loop fills it in before the first frame.
    pub ctx: Option<crate::context::AppContext>,
    /// The spawn tree behind the Deck and the Trace. `None` until the run loop
    /// has a workspace context to root the child logs in.
    pub delegator: Option<memnoth_agent::Delegator>,
    /// Children the main agent's `delegate` tool started. They live in the
    /// provider's own delegator, so this is the session's mirror of them for
    /// the Deck and for the transcript rows.
    pub subagents: Vec<crate::tui::agents::ChildInfo>,
    /// The run that represents this session at the root of the tree.
    pub delegation_root: Option<String>,
    /// The child the Focus overlay is showing, chosen in the Deck or Trace.
    pub focus_agent: Option<String>,
    /// Attention request being answered in Focus; it stays in the inbox until
    /// the user successfully sends a response to that child.
    pub focus_attention: Option<String>,
    /// Channel for provider test results from background threads
    pub provider_test_tx: mpsc::Sender<ProviderTestResult>,
    pub provider_test_rx: mpsc::Receiver<ProviderTestResult>,
    /// Channel for hosted MCP token mints finishing on a worker thread. The
    /// mint is one cloud call, so it shares the provider-test shape: the
    /// overlay asks, the run loop drains, and no frame waits on the network.
    pub mcp_token_tx: mpsc::Sender<McpTokenMinted>,
    pub mcp_token_rx: mpsc::Receiver<McpTokenMinted>,
    /// A mint already in flight, so a second press cannot spawn a second one.
    pub mcp_token_inflight: bool,
    /// A mint that finished while no `/mcps` overlay was open. The next open
    /// applies it, so the answer is not lost with the screen that asked.
    pub pending_mcp_token: Option<McpTokenMinted>,
    /// Set by `/mcps` when a token was asked for while signed out. The login
    /// success site consumes it and starts the mint it was waiting for.
    pub mint_token_after_login: bool,
    /// Channel for provider model lists, fetched off the UI thread. A
    /// synchronous fetch here blocks the frame, which is how `/model` used to
    /// freeze for the length of an eight-second timeout.
    pub models_tx: mpsc::Sender<ModelsLoaded>,
    pub models_rx: mpsc::Receiver<ModelsLoaded>,
    /// The last list each provider published, shared by every surface that
    /// needs it. The overlay used to own the only copy, so opening it again
    /// threw the list away and asked the network a second time.
    pub model_cache: BTreeMap<String, CachedModels>,
    /// Providers with a list request in flight, so a keypress cannot spawn a
    /// second request for the same list.
    pub models_inflight: BTreeSet<String>,
    /// Monotonic request id, and the newest id issued per provider. A response
    /// older than the newest request is stale: invalidating a cache on a key
    /// change must not let the pre-key 401 overwrite the post-key list.
    model_request_seq: u64,
    model_latest: BTreeMap<String, u64>,
    /// Verbs run off the UI thread, and their answers come back here.
    ///
    /// `/stats` makes two cloud calls with a 30-second timeout each. On the UI
    /// thread that froze the screen for up to a minute, which reads as a hang
    /// rather than as a slow network.
    pub verb_tx: mpsc::Sender<VerbDone>,
    pub verb_rx: mpsc::Receiver<VerbDone>,
    /// Progress from an in-process verb (e.g. `kg index`). The host owns the
    /// terminal, so these never go to stderr: they arrive here and are drawn
    /// as a bounded overlay instead of corrupting the transcript.
    pub progress_tx: mpsc::Sender<String>,
    pub progress_rx: mpsc::Receiver<String>,
    pub progress_lines: VecDeque<String>,
    pub progress_hidden: bool,
    /// The line whose verb is still running, so a second one is refused by name
    /// instead of interleaving its answer with the first. A cancellable worker
    /// (`/compact`, `/recap`) carries a token here so Esc can stop it.
    pub running_verb: Option<String>,
    pub verb_cancel: Option<crate::provider::CancelToken>,
    /// Surface back stack: surfaces visited since the last root return.
    pub back_stack: Vec<String>,
    /// Current focus owner: which surface owns the composer and input.
    pub focus_owner: String,
    /// Surface shell: eight surfaces, focus owner, back stack.
    pub surface: crate::tui::surface::Surface,
    /// Focus owner for the surface shell.
    pub surface_focus: crate::tui::surface::FocusOwner,
    /// Surface back stack as structured entries.
    pub surface_back: Vec<crate::tui::surface::BackEntry>,
    /// Keymap table for the surface shell.
    pub surface_keymap: crate::tui::keymap::Keymap,
    /// Keymap overrides: key chord → command name, persisted per machine.
    pub keymap: Option<std::collections::HashMap<String, String>>,
}
/// Result of a provider connection test
#[derive(Debug, Clone)]
pub struct ProviderTestResult {
    pub index: usize,
    /// Preset the test ran against. The row is found by this, not by `index`:
    /// the list is re-sorted on reload, so a position recorded when the thread
    /// started can point at a different provider when the answer lands.
    pub provider: String,
    pub success: bool,
    pub message: String,
    pub model_count: usize,
    pub timestamp: String,
}
/// One hosted MCP token mint, finished on its own thread. The result is the
/// cloud client's own, carried whole so the overlay can tell a zero balance
/// (402) from any other refusal without re-reading an error string.
#[derive(Debug, Clone)]
pub struct McpTokenMinted {
    pub result: Result<memnoth_cloud_client::McpTokenResponse, memnoth_cloud_client::CloudError>,
}
/// How long a fetched model list stays authoritative before the next open
/// refreshes it. Long enough that browsing does not hit the network each time,
/// short enough that a changed catalogue is seen the same day.
pub const MODEL_LIST_TTL: std::time::Duration = std::time::Duration::from_secs(300);
/// One provider's last model list, including the failure that replaced it.
#[derive(Debug, Clone)]
pub struct CachedModels {
    pub models: Vec<crate::provider::ProviderModel>,
    /// `Some` when the last request failed; `models` is then the previous
    /// successful answer, not an empty list that reads as "no models".
    pub error: Option<String>,
    pub fetched_at: std::time::Instant,
}
/// One provider's own `GET /models`, as it came back.
#[derive(Debug, Clone)]
pub struct ModelsLoaded {
    /// Request that produced this answer, so a superseded request cannot write
    /// over a newer one.
    pub request_id: u64,
    /// Preset name the list belongs to (`kilo`, `anthropic`, …).
    pub provider: String,
    pub models: Vec<crate::provider::ProviderModel>,
    /// `Some` when the fetch failed; `models` is then empty and must not be read
    /// as "this provider has no models".
    pub error: Option<String>,
}
/// A verb's answer, arriving from the thread that ran it.
///
/// The prompt travels with it: the answer is written against the line that asked
/// for it, and the line was cleared the moment Enter was pressed.
#[derive(Debug)]
pub struct VerbDone {
    pub prompt: String,
    pub result: Result<crate::output::Outcome, String>,
    /// The directory tab this verb opens on success, carried so a failed list
    /// can still open the same page instead of only reporting an error.
    /// `None` for every verb that is not a directory list.
    pub(crate) directory: Option<crate::tui::overlays::DirectoryTab>,
    /// A live `/compact` answer: the summary, replacement messages and loss
    /// record applied by `finish_verb` on the UI thread. `None` for all other
    /// verbs.
    pub(crate) compacted: Option<Box<crate::tui::commands::compact::TuiCompaction>>,
}
/// What a call was for, read from the provider's tool name.
///
/// The fold counts by this instead of by the words at the front of a row: the
/// label producer once changed vocabulary and silently zeroed a counter, and a
/// grammar that can drift from its own count is not a grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallKind {
    Read,
    Edit,
    Search,
    Graph,
    Memory,
    Shell,
    Delegate,
    Other,
}
impl CallKind {
    pub(crate) fn of(entry: &Entry) -> Self {
        if let Some(name) = entry.tool_name.as_deref().filter(|name| !name.is_empty()) {
            return Self::from_name(name);
        }
        // A row recorded before the provider name was kept still starts with
        // the verb the reader was given.
        let text = entry.text.as_str();
        if text.starts_with("Read ") || text.starts_with("read file ") {
            Self::Read
        } else if text.starts_with("Edit ") {
            Self::Edit
        } else if text.starts_with("Search ") || text.contains(" search") {
            // `kg search`, `vault search`, `mem search`: a search is a search
            // whichever store it reads.
            Self::Search
        } else if text.starts_with("Run ") || text.starts_with("bash ") {
            Self::Shell
        } else if text.starts_with("kg ") {
            Self::Graph
        } else if text.starts_with("vault ") || text.starts_with("mem ") {
            Self::Memory
        } else {
            Self::Other
        }
    }

    fn from_name(name: &str) -> Self {
        match name {
            "read_file" | "read" => Self::Read,
            "edit_file" | "write_file" | "apply_patch" | "edit" | "write" | "create_dir"
            | "mkdir" => Self::Edit,
            "delegate" => Self::Delegate,
            "bash" | "shell" | "run_command" | "exec" => Self::Shell,
            other if other.contains("search") || other.contains("grep") => Self::Search,
            other if other.starts_with("kg_") => Self::Graph,
            other if other.starts_with("vault_") || other.starts_with("mem_") => Self::Memory,
            _ => Self::Other,
        }
    }
}
/// Preview lines a settled compaction card shows before it folds to a hint.
pub const COMPACTION_PREVIEW_LINES: usize = 10;
/// How long a live turn may be silent before the status row says it is
/// waiting on the model instead of implying progress.
pub const STALL_AFTER_MS: i64 = 6_000;
/// Break text into lines of at most `width` characters.
///
/// Greedy on spaces, because a transcript that breaks mid-word reads worse than
/// one that leaves a ragged edge; a single word longer than the pane is split
/// hard so it can never overflow and hide the rest of the line.
/// Columns a transcript row spends on its glyph, before any text.
pub const GUTTER: usize = 2;
/// `/import <source> <action>` — the external import verb from inside the
/// session. Options before the action sit at the source level, options after
/// it at the action level; the nearer level wins when the verb resolves them,
/// exactly as it does on the command line.
const IMPORT_USAGE: &str = "usage: /import <source> <probe|dry-run|apply> [--from-file FILE] \
     [--api-base URL] [--external-namespace NAME]";
/// The project verbs, as `/projects --help` would write them.
const PROJECTS_USAGE: &str = "usage: /projects <list | create <name> [--visibility org|restricted] | rename <id> <name> | \
     delete <id> --yes | use <id> | use --clear | unassigned | file <session> [--project ID] | \
     access <list <id> | grant <id> --user ID|--team ID --level LEVEL | revoke <id> --user ID|--team ID> | \
     set-visibility <id> org|restricted>";
const PROJECTS_ACCESS_USAGE: &str = "usage: /projects access <list <id> | grant <id> --user ID|--team ID \
     --level viewer|developer|admin | revoke <id> --user ID|--team ID>";
/// The key verbs, as `/keys --help` would write them.
const KEYS_USAGE: &str = "usage: /keys <list | create [--name N] [--scope read|write|admin] \
                       [--project ID] [--expires-in-days N | --never-expires] | revoke <id> | revoke-all --yes>";
/// The org verbs, as `/org --help` would write them.
const ORG_USAGE: &str = "usage: /org <show | rename <name> | members | add-member <email> \
                       [--role owner|admin|member] | set-role <user-id> <role> | \
                       remove-member <user-id> [--yes|--dry-run] | invites | invite [<email>] [--role ROLE] | \
                       withdraw <id> | sso | seats | ip-clause | dpa-clause | \
                       extension-install <spec> | extension-uninstall <name> | \
                       audit [--limit N] [--action ACTION] | orgs | switch-org <slug> | \
                       namespace [show | set <name>]>";
/// The team verbs, including the invite that joins an organization.
const TEAMS_USAGE: &str = "usage: /teams <list | create <name> | members [<id>] | join <code> | \
     claim <task> | release <task> | tasks [--pending] [--in-progress] [--done] | \
     inbox [--broadcast] [--ack] | presence [--stale] [--sync] | lock <path> [--ttl N] | \
     handoff <task> <target> [message] | review <task> <reviewer> [message] | \
     audit [--range 7d] [--session ID] | namespace [name] | provenance [--limit N] | \
     disputed | enforce | import-export --from-claude <path> | --export <path>>";
const VAULT_USAGE: &str = "usage: /vault init|status|sync [--project ID | --team ID]|asof|history|contradictions|remember|recall|forget|correct|link|unlink|search|export|import|gc|prune|reindex|stats|backup|restore|audit|merge|duplicates|top|timeline|explain|graph";
const SKILL_USAGE: &str = "usage: /skill add|list|remove|run|edit";
const KG_USAGE: &str = "usage: /kg index|status|viz|impact|search|explore|refs|callers|callees|def|diff-impact|semdiff|callpath|outline|tree|review|tests-for|owners|dead-code|cycles|hotspots|unused-exports|deps|query|watch|serve";
