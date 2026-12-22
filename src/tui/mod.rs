//! The session: one screen over the vault and the code graph.
//!
//! This is what `memnoth` opens with no verb. A plain question runs a model turn
//! when this machine is configured for one: the model gets the vault and the
//! code graph as read-only tools, and the transcript shows each lookup it made.
//! Without a key the same question is answered from the two stores locally, and
//! the screen says why — a fallback that looks like the model declining to
//! answer would be the worst of both.
//!
//! Four properties matter more than the layout:
//!
//! * **The terminal is always restored.** Raw mode and the alternate screen are
//!   entered only after the session file loads, and a guard leaves both on every
//!   exit path, including an error or a panic.
//! * **Slash commands are the CLI.** `/kg status` builds the same [`Verb`] that
//!   `memnoth kg status` parses, and dispatches through
//!   [`crate::commands::execute`] — one implementation, two doors.
//! * **A turn does not freeze the screen.** The model call runs on a thread and
//!   reports each tool call back over a channel, so the transcript fills in
//!   while the turn is in flight and ctrl-c still works. The session is written
//!   on the UI thread when the answer arrives, not by the worker.
//! * **A plain question still has an answer without a model.** The vault is
//!   searched first (facts with dates), then the graph (symbols with locations);
//!   `/search` asks for exactly that even when a model is configured.
//!
//! Nothing redraws on a timer while idle: the screen changes when a key is
//! pressed, a command finishes, or a turn reports. A TUI that re-queries SQLite
//! four times a second would be the most expensive thing in the process.
pub mod agents;
pub mod app;
pub mod commands;
pub mod graph_index;
pub mod home;
pub mod jobs;
pub mod keymap;
pub mod login;
pub mod markdown;
pub mod overlays;
pub mod panes;
pub mod perf;
pub mod rail;
pub mod slash;
pub mod surface;
pub mod syntax;
pub mod theme;
pub mod tool_card;
pub mod ui;
use anyhow::{Context, Result};
use crossterm::cursor::Show;
use crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
    KeyboardEnhancementFlags, MouseButton, MouseEventKind, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::{self, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use memnoth_engine::now_ms;
use memnoth_sandbox::profiles::{ProfileName, load_sandbox_config};
use memnoth_sandbox::rules::{RuleDecision, RuleSet, decide};
use memnoth_session::{Role, Session, TurnReceipt, WriteReceipt};

use crate::cli::{KgArgs, KgCommand, VaultArgs, VaultCommand, Verb};
use crate::context::AppContext;
use crate::output::{ellipsize, human_age, human_count};
use crate::provider::{self, Tools};
use crate::session::{SessionStore, validate_name};
use crate::tui::app::VerbDone;
use crate::tui::app::{
    App, Attention, EntryRole, Fact, Home, HomeState, Parsed, PendingConsent, PendingShell,
    SessionSwitch, Step, TasksCommand, TeamUpdate, ToolCard, combined_search_answer, display_path,
    parse_line,
};
/// How far one wheel notch moves the transcript.
///
/// Three lines is a third of a mouse notch and a comfortable touchpad flick:
/// one event never jumps a screen, and a long answer still scrolls quickly.
const WHEEL_LINES: usize = 3;

/// What a finished turn produced: the answer, the writes, and the approvals
/// that authorised them. One alias so the event and `settle` state the same
/// shape rather than repeating a three-part tuple at both ends.
type TurnOutcome = anyhow::Result<(
    provider::Answer,
    Vec<WriteReceipt>,
    Vec<memnoth_session::ApprovalRecord>,
)>;

/// What a running turn reports back to the screen.
enum TurnEvent {
    /// A write wants permission. The worker blocks until `reply` answers.
    Ask {
        /// What the change would do, and to what.
        request: provider::ApprovalRequest,
        /// `true` to do it, `false` to refuse.
        reply: mpsc::Sender<bool>,
    },
    /// The agent needs the person's answer before it can continue. The worker
    /// blocks until `reply` answers.
    Question {
        request: provider::QuestionRequest,
        reply: mpsc::Sender<provider::Answers>,
    },
    /// The turn finished, successfully or not, with what it wrote.
    Done(Box<TurnOutcome>),
    /// One lifecycle event from the turn, already in the harness API's shape.
    /// The screen does not need it today; the socket harness and the benchmark
    /// runner are the consumers, and they must see the same stream.
    Api(memnoth_harness_api::ApiEvent),
    /// A child the main agent delegated to was born, moved, or returned. This
    /// is the bridge that keeps the chat transcript and the Agent Deck on the
    /// same run instead of two private delegators.
    Subagent(provider::SubagentEvent),
}

/// A model turn that is currently in flight.
struct Busy {
    rx: Receiver<TurnEvent>,
    /// Monotonic within the persisted session; provider IDs may be reused by
    /// later turns, so UI correlation always includes this epoch.
    turn_id: usize,
    /// The line that asked, recorded when the answer lands.
    prompt: String,
    /// The model that answered; the session file records it.
    model: String,
    /// Provider preset that answered, for matching saved context usage.
    context_provider: String,
    /// Provider kind on the wire, distinct from a local named preset.
    provider_id: String,
    /// The configured effort used by this completed turn.
    reasoning_effort: Option<String>,
    /// The rates that turn is billed at, for the session's cost estimate.
    pricing: Option<provider::Pricing>,
    /// The mode this turn started with. It is the contract the worker is
    /// running under; switching modes while it runs only affects the next
    /// prompt, so the follow-ups at settle must read this, not `app.mode`.
    mode: crate::mode::Mode,
    /// Shared cancellation flag for this turn: the worker's toolbox and
    /// request loop hold clones, and `discard_turn` cancels through this
    /// handle so a discarded turn stops at its next boundary instead of
    /// merely being unheard from.
    cancel: provider::CancelToken,
}

/// A confirmation the person has not answered yet.
struct Pending {
    reply: mpsc::Sender<bool>,
    title: String,
}

/// Ask the person, from the worker thread, and wait for the answer.
struct AskOnScreen {
    tx: mpsc::Sender<TurnEvent>,
}

/// The approver the turn's mode builds.
///
/// Trust decides *which folder* memnoth may touch; the mode decides *what* this
/// turn may change there. In a build-capable mode local workspace operations
/// (commands, edits, directories, memory) run without a prompt — the person
/// already said yes to the folder — except a call the policy layer classified
/// as `Ask`, which reaches the screen in those modes whatever the autonomy.
/// In a read-only mode local operations are refused with the mode's reason
/// and no screen. External systems (MCP, cloud, team) keep their prompt in
/// every mode.
struct PolicyApprover {
    screen: AskOnScreen,
    autonomy: crate::mode::Autonomy,
    /// The mode captured when the turn started, not the live `app.mode`.
    mode: crate::mode::Mode,
    /// Whether the mode itself decided this request (auto-allow or refusal).
    mode_decided: bool,
    /// The rule-based refusal, carried back to the tool as a readable reason.
    mode_refusal: Option<String>,
}

/// The autonomy rule for operations that still reach the screen.
fn autonomy_approves(autonomy: crate::mode::Autonomy, request: &provider::ApprovalRequest) -> bool {
    match autonomy {
        crate::mode::Autonomy::Ask => false,
        crate::mode::Autonomy::AcceptEdits => {
            matches!(request.tool, "edit_file" | "write_file" | "create_dir")
        }
        crate::mode::Autonomy::Auto => matches!(
            request.tool,
            "edit_file"
                | "write_file"
                | "create_dir"
                | "vault_remember"
                | "web_search"
                | "web_fetch"
        ),
    }
}

/// The screen as a question card.
///
/// A dropped channel answers `None`, which the tool reports as "nobody to ask"
/// — the same refusal shape as a missing approver, so a headless session cannot
/// invent an answer.
struct ScreenQuestions {
    tx: mpsc::Sender<TurnEvent>,
}

impl provider::Questioner for ScreenQuestions {
    fn ask(&mut self, request: &provider::QuestionRequest) -> Option<provider::Answers> {
        let (reply, answer) = mpsc::channel();
        self.tx
            .send(TurnEvent::Question {
                request: request.clone(),
                reply,
            })
            .ok()?;
        answer.recv().ok()
    }
}

impl provider::Approver for PolicyApprover {
    fn approve(&mut self, request: &provider::ApprovalRequest) -> bool {
        self.mode_decided = false;
        self.mode_refusal = None;
        // External systems are a different consent: connecting an MCP server or
        // calling one can reach beyond this workspace, whatever the mode says.
        if matches!(request.tool, "mcp_add" | "mcp_call" | "mcp_host_control") {
            return self.screen.approve(request);
        }
        let local_write = matches!(
            request.tool,
            "run_command" | "edit_file" | "write_file" | "create_dir" | "vault_remember"
        );
        if local_write {
            // An Ask-classified decision is not waivable by mode or
            // autonomy where the mode permits local operations at all:
            // Build/Debug auto-approve only Allow-classified local writes.
            // In Ask/Plan this is false and the mode refusal below wins —
            // those modes refuse the operation itself, prompt or no prompt.
            if self
                .mode
                .must_prompt_for_local_op(request.classification.forces_prompt())
            {
                return self.screen.approve(request);
            }
            if self.mode.allows_unasked_local_ops() {
                self.mode_decided = true;
                return true;
            }
            // The tool has already checked that a Plan-mode edit is the plan
            // document, so this is that one exception. AcceptEdits/Auto receipt
            // it without a card; Ask autonomy must still show the screen —
            // returning false here would tell the model the user declined a
            // question nobody ever asked.
            if self.mode == crate::mode::Mode::Plan
                && matches!(request.tool, "edit_file" | "write_file")
            {
                return autonomy_approves(self.autonomy, request) || self.screen.approve(request);
            }
            self.mode_decided = true;
            self.mode_refusal = Some(format!(
                "{} mode is read-only for this turn, so `{}` was refused without a prompt. \
                 Nothing was written; reads are still allowed. Switch to Build for the next \
                 prompt to make changes.",
                self.mode, request.title
            ));
            return false;
        }
        // Verb-backed writes outside the local workspace (cloud, team, admin)
        // keep their screen, whatever the mode or autonomy level.
        autonomy_approves(self.autonomy, request) || self.screen.approve(request)
    }

    fn decision_rule(&self) -> Option<&'static str> {
        self.mode_decided.then_some("mode")
    }

    fn refusal_reason(&self) -> Option<String> {
        self.mode_refusal.clone()
    }
}

impl provider::Approver for AskOnScreen {
    fn approve(&mut self, request: &provider::ApprovalRequest) -> bool {
        let (reply, answer) = mpsc::channel();
        if self
            .tx
            .send(TurnEvent::Ask {
                request: request.clone(),
                reply,
            })
            .is_err()
        {
            return false;
        }
        // A dropped channel (the screen went away) reads as a refusal, never as
        // a yes: silence is not consent.
        answer.recv().unwrap_or(false)
    }
}

/// Drop the running turn so the next line can start in this pass.
///
/// Dropping the receiver detaches the worker and discards its answer. Tool
/// calls are interrupted, the live stream is closed, and an approval that was
/// waiting for a key goes with the turn — none of it may land on the new one.
/// Cancellation and steering share this one path so they cannot drift.
fn discard_turn(
    app: &mut App,
    busy: &mut Option<Busy>,
    approval: &mut Option<Pending>,
    note: &str,
) -> bool {
    let Some(discarded) = busy.take() else {
        return false;
    };
    // Tell the worker, not just the channel: dropping `rx` detaches it, but
    // the token is what stops the next tool call / streamed chunk.
    discarded.cancel.cancel();
    app.interrupt_tool_calls();
    // No answer will follow, but the thinking row must stop being live: a
    // finished stream keeps the work auditable without a ticking spinner.
    app.finish_stream();
    app.busy = false;
    app.turn_mode = None;
    app.approval = None;
    *approval = None;
    app.push(EntryRole::Info, note.to_string());
    true
}

/// The mode contract as the model receives it.
///
/// The BUILD check requirement is scoped inside `Mode::Build::directive`
/// itself (source/test/build changes only), so this boundary is a pass-through:
/// string surgery here used to append a second, contradictory check demand
/// whenever the shared wording drifted.
pub(crate) fn scoped_directive(mode: crate::mode::Mode, autonomy: crate::mode::Autonomy) -> String {
    crate::mode::directive(mode, autonomy)
}

/// Run the line the composer just submitted.
///
/// There is no command queue: a line typed while a turn is in flight steers —
/// the old turn is discarded and the new one starts in this pass, exactly like
/// an explicit alt+enter steer. One path for both, so nothing sits waiting for
/// a turn that may never settle.
fn handle_submit(
    app: &mut App,
    ctx: &mut AppContext,
    store: &SessionStore,
    session: &mut Session,
    busy: &mut Option<Busy>,
    approval: &mut Option<Pending>,
) {
    app.pending_submit = false;
    // `/cd` and `/pwd` are inline user verbs, never routed to a worker and
    // never exposed as tools. Decide before the steering branch below: a `/cd`
    // submitted during a turn must be refused, not quietly discard that turn.
    // Read the line directly so a pending parser change cannot turn `/cd` into
    // a prompt sent to the model.
    let submitted = app.input.clone();
    let inline = directory_verb(&submitted).is_some();
    // Remembered before the line is taken: `/` next time offers what was
    // actually run, at the top, without a filter. The history is written now
    // rather than on exit, so a session that is killed still keeps what it ran;
    // a failed write costs a ranking, not a turn.
    app.slash.record(&app.input);
    let _ = crate::tui::slash::save_usage(&store.usage_path(), &app.slash.usage());
    if !inline && busy.is_some() {
        app.steer_next = false;
        discard_turn(app, busy, approval, "steering — previous turn discarded");
    }
    let line = app.take_input();
    if !line.is_empty() {
        app.input = line.clone();
        if let Some((is_pwd, args)) = directory_verb(&line) {
            if is_pwd {
                app.push(EntryRole::User, line);
                app.push(EntryRole::Info, crate::cd::pwd(ctx).text);
            } else {
                inline_cd(app, ctx, store, session, &line, &args);
            }
            // The line was consumed above and restored only so the worker
            // path could echo it. A directory verb is fully answered inline
            // (or left standing as a pending decision card, which carries
            // the path itself), so the composer must go back to empty:
            // leaving `/cd ..` sitting there made a submitted move look
            // stuck, and a second Enter would have moved again.
            app.input.clear();
            app.cursor = 0;
            app.sync_slash();
            return;
        }
        *busy = submit(app, ctx, store, session);
        refresh(ctx, app, session);
    }
    // The line is gone, so the dropdown that described it goes too.
    app.sync_slash();
}

/// Recognise the two directory verbs straight from the typed line.
///
/// Paths may contain spaces, so everything after `/cd ` is the path. This is
/// not a second command registry: it is the inline door for two user-only
/// verbs that never reach the worker or a model turn.
fn directory_verb(line: &str) -> Option<(bool, crate::cli::CdArgs)> {
    let trimmed = line.trim();
    if trimmed == "/pwd" {
        return Some((true, crate::cli::CdArgs::default()));
    }
    let tail = trimmed.strip_prefix("/cd")?;
    if !tail.is_empty() && !tail.starts_with(char::is_whitespace) {
        return None;
    }
    let path = tail.trim();
    Some((
        false,
        crate::cli::CdArgs {
            path: (!path.is_empty()).then(|| path.to_string()),
        },
    ))
}

/// Answer `/cd` inline. A transition is only attempted when the session is
/// idle: a turn, a live background job or a queued line all refuse it with
/// zero state change. Cancelling therefore never leaves a half-moved session.
fn inline_cd(
    app: &mut App,
    ctx: &mut AppContext,
    store: &SessionStore,
    session: &Session,
    line: &str,
    args: &crate::cli::CdArgs,
) {
    app.push(EntryRole::User, line);
    let live_job = app.jobs.iter().any(|job| job.status.is_live());
    if busy_running(app) || live_job || app.steer_next || app.pending_submit {
        app.push(
            EntryRole::Info,
            "Cannot change directory while a task or background job is running — wait for it to finish, then run /cd again",
        );
        return;
    }
    let Some(raw) = args.path.as_deref() else {
        // Bare `/cd` lists the folders a person can move into. It never means
        // "go home": the session stays put until one row is chosen.
        let entries = crate::cd::directory_candidates(ctx, "");
        // A folder with no subfolders still gets the card when there is a
        // launch folder to reset to: the way back must not depend on the
        // folder you are stuck in having children.
        let reset_available =
            !app.launch_root.as_os_str().is_empty() && app.launch_root != ctx.root;
        if entries.is_empty() && !reset_available {
            app.push(
                EntryRole::Info,
                format!(
                    "No subdirectories in {} — use /cd <path> to move, or /cd .. for the parent",
                    crate::cd::display(&ctx.root)
                ),
            );
            return;
        }
        app.cd_picker = Some(crate::tui::app::CdPicker {
            root: ctx.root.clone(),
            entries,
            selected: 0,
        });
        return;
    };
    begin_cd(app, ctx, store, session, raw);
}

/// Preview one destination and either move there, ask about trust, or explain
/// why it cannot move. Shared by a typed `/cd <path>` and a row chosen from the
/// bare `/cd` list, so both paths take the same trust checks.
fn begin_cd(
    app: &mut App,
    ctx: &mut AppContext,
    store: &SessionStore,
    session: &Session,
    raw: &str,
) {
    let preview = match crate::cd::preview(ctx, raw) {
        Ok(preview) => preview,
        Err(error) => {
            app.push(EntryRole::Info, format!("{error:#}"));
            return;
        }
    };
    // Compared canonically: a launch root spelled through a symlink is still
    // the folder the session is in. An *untrusted* current folder does not
    // stop here — it falls through to the prompt below, so `/cd .` then `y`
    // upgrades a restricted entry to a trusted one in place.
    if preview.trusted && crate::cd::is_at_root(ctx, &preview.resolved.canonical) {
        app.push(
            EntryRole::Info,
            format!("Already in {}", crate::cd::display(&ctx.root)),
        );
        return;
    }
    if !preview.trusted {
        // An untrusted destination must not be silently accepted. Show what
        // would activate and wait for an explicit key: y = move & trust,
        // r = restricted (no project config/hooks/MCP), esc = stay put. The
        // preview itself is stashed beside the pending raw path, so the
        // answer commits the resolution already shown instead of resolving
        // the destination (again) from scratch.
        app.push(EntryRole::Info, preview.text());
        app.push(
            EntryRole::Info,
            "y move & trust · r move restricted · n/3/esc/ctrl-c cancel",
        );
        stash_pending_preview(preview);
        app.pending_cd = Some(crate::tui::app::PendingCd {
            raw: raw.to_string(),
        });
        return;
    }
    finish_cd_decided(
        app,
        ctx,
        store,
        session,
        &preview,
        crate::cd::MoveMode::Trusted,
    );
}

/// The preview behind the pending `/cd` decision.
///
/// `PendingCd` in `app` carries only the typed path (the pure state layer
/// must not depend on resolution), so until that struct gains the preview
/// itself, the loop keeps the one outstanding preview here, keyed by the raw
/// path it came from. There is at most one pending decision at a time — the
/// key handler intercepts every key until it is answered — so one slot is
/// the whole state, and a mismatch discards rather than guesses.
static PENDING_CD_PREVIEW: std::sync::OnceLock<std::sync::Mutex<Option<crate::cd::Preview>>> =
    std::sync::OnceLock::new();

fn pending_preview_slot() -> &'static std::sync::Mutex<Option<crate::cd::Preview>> {
    PENDING_CD_PREVIEW.get_or_init(|| std::sync::Mutex::new(None))
}

fn stash_pending_preview(preview: crate::cd::Preview) {
    let mut slot = pending_preview_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *slot = Some(preview);
}

/// Take the stashed preview when it is the one `raw` was previewed from.
fn take_pending_preview(raw: &str) -> Option<crate::cd::Preview> {
    let mut slot = pending_preview_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    slot.take().filter(|preview| preview_matches(preview, raw))
}

fn clear_pending_preview() {
    let mut slot = pending_preview_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *slot = None;
}

/// Whether a stashed preview belongs to the pending raw path.
fn preview_matches(preview: &crate::cd::Preview, raw: &str) -> bool {
    preview.resolved.requested == raw.trim()
}

/// Apply a confirmed `/cd` and report the result in one place, so the inline
/// path and the trust decision cannot drift.
///
/// A stashed preview for this path commits through [`crate::cd::decide`]
/// (one cheap re-check of the resolution the person already approved);
/// without one — a decision with no preview behind it — the raw path takes
/// the full resolve path.
fn finish_cd(
    app: &mut App,
    ctx: &mut AppContext,
    store: &SessionStore,
    session: &Session,
    raw: &str,
    mode: crate::cd::MoveMode,
) {
    app.pending_cd = None;
    // The workspace is retargeted: rows selected from the old tree no longer
    // describe what is on screen, and the graph facts below replace them.
    app.reset_selection();
    let result = match take_pending_preview(raw) {
        Some(preview) => crate::cd::decide(ctx, &preview, mode, ctx.trust_folder),
        None => crate::cd::change(ctx, raw, mode, ctx.trust_folder),
    };
    report_cd_change(app, ctx, store, session, result);
}

/// Apply an already-previewed `/cd` (the trusted immediate path) through the
/// same one-re-check commit, so previewing and then resolving a second time
/// never happens on either door.
fn finish_cd_decided(
    app: &mut App,
    ctx: &mut AppContext,
    store: &SessionStore,
    session: &Session,
    preview: &crate::cd::Preview,
    mode: crate::cd::MoveMode,
) {
    app.pending_cd = None;
    clear_pending_preview();
    app.reset_selection();
    let result = crate::cd::decide(ctx, preview, mode, ctx.trust_folder);
    report_cd_change(app, ctx, store, session, result);
}

/// Report a committed (or refused) move: save the new root for resume, say
/// where the session is now and how to get back, and retarget the graph.
fn report_cd_change(
    app: &mut App,
    ctx: &mut AppContext,
    store: &SessionStore,
    session: &Session,
    result: std::result::Result<crate::cd::Change, anyhow::Error>,
) {
    match result {
        Ok(change) => {
            app.set_paths(display_path(&ctx.root), display_path(&ctx.vault_path));
            // Completion (mentions and path arguments) follows the session
            // root, so a move retargets it now rather than at the next `@`.
            app.completion.workspace_root = ctx.root.clone();
            app.slash.set_workspace_root(&ctx.root);
            if let Err(error) = store.save_cwd(&app.name, &ctx.root) {
                app.push(
                    EntryRole::Info,
                    format!(
                        "directory changed, but it could not be saved for resume (the next launch returns to the launch directory): {error}"
                    ),
                );
            }
            let mut message = format!(
                "Workspace: {}{}",
                crate::cd::display(&change.to),
                if change.trusted_now {
                    " · trusted for this machine"
                } else if change.restricted {
                    " · restricted (no project config or hooks)"
                } else {
                    ""
                }
            );
            if change.changed
                && let Some(previous) = &ctx.previous_root
            {
                message.push_str(&format!(
                    "\nprevious: {} — /cd - to go back",
                    crate::cd::display(previous)
                ));
            }
            app.push(EntryRole::Info, message);
            // A directory change retargets the derived graph too, but the
            // status read walks the new root comparing files against the
            // index — seconds on a large tree, and doing it inline froze
            // the frame right after the move (the reported `/cd ..` hang).
            // Retarget the brief now with a neutral graph row, and let the
            // real status land on a later pass of the loop (see the
            // `graph_status_rx` drain), exactly like launch defers its
            // non-essential reads past the first frame.
            refresh_with_graph(ctx, app, session, &GraphStatus::default());
            spawn_graph_status(ctx, app);
        }
        Err(error) => app.push(EntryRole::Info, format!("{error:#}")),
    }
}

/// What `y`/`n`/Esc mean while a write, shell or consent decision is
/// standing: `y` approves, `n` or Esc declines, everything else — Enter
/// included — is not an answer and leaves the question standing. Enter used
/// to approve; a stray Enter (the most-pressed key on a keyboard) must never
/// be the key that agrees to a change.
fn decision_answer(key: &KeyEvent) -> Option<bool> {
    // Ctrl-C declines the pending question; it never quits the session from
    // inside a decision. Quitting takes a second Ctrl-C once nothing is
    // standing (see the ladder in `handle_key`).
    if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C'))
    {
        return Some(false);
    }
    match key.code {
        KeyCode::Char('y' | 'Y') => Some(true),
        KeyCode::Char('n' | 'N') | KeyCode::Esc => Some(false),
        _ => None,
    }
}

/// What one key means while an untrusted `/cd` decision is standing.
///
/// `y` trusts, `r` enters restricted, Esc/`n`/`3` cancels — and ctrl-c
/// cancels too, instead of being swallowed as a stray character that leaves
/// the question (and the preview behind it) standing forever. Enter is
/// deliberately not an answer here either. Everything else keeps the
/// decision standing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingCdAction {
    Trust,
    Restricted,
    Cancel,
    Keep,
}

fn pending_cd_action(key: &KeyEvent) -> PendingCdAction {
    if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C'))
    {
        return PendingCdAction::Cancel;
    }
    match key.code {
        KeyCode::Char('y' | 'Y') => PendingCdAction::Trust,
        KeyCode::Char('r' | 'R') => PendingCdAction::Restricted,
        KeyCode::Esc | KeyCode::Char('3' | 'n' | 'N') => PendingCdAction::Cancel,
        _ => PendingCdAction::Keep,
    }
}

/// What one key means while the bare `/cd` folder list is open.
///
/// Up and Down wrap, Enter opens the highlighted folder, and Esc or ctrl-c
/// closes the list without moving. Every other key leaves the list standing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CdPickerAction {
    Up,
    Down,
    Open,
    /// Back to the folder the session was launched from, whatever `/cd` did
    /// since. `r` is the reset key the card names.
    Reset,
    Cancel,
    Keep,
}

fn cd_picker_action(key: &KeyEvent) -> CdPickerAction {
    if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C'))
    {
        return CdPickerAction::Cancel;
    }
    match key.code {
        KeyCode::Up => CdPickerAction::Up,
        KeyCode::Down => CdPickerAction::Down,
        KeyCode::Enter => CdPickerAction::Open,
        KeyCode::Char('r' | 'R') => CdPickerAction::Reset,
        KeyCode::Esc => CdPickerAction::Cancel,
        _ => CdPickerAction::Keep,
    }
}

/// Whether a workspace needs a background index after a retarget or a launch.
///
/// Kept as one predicate so `/cd` and startup cannot disagree about when to
/// rebuild, and so the decision is testable without a terminal.
pub(crate) fn should_index_for(graph: &GraphStatus) -> bool {
    !graph.indexed || !graph.built || graph.stale > 0 || graph.wrong_root
}

/// Whether a model turn is still in flight. Kept as a helper so the `/cd`
/// idle rule reads next to the error it produces.
fn busy_running(app: &App) -> bool {
    app.running_verb.is_some() || app.busy
}

/// Open the session screen and run it until the user leaves.
///
/// `name` is the session file's name (`session` by default, or what `--resume`
/// named). Everything the screen shows is resolved before the terminal changes
/// state, so a failure here is an ordinary error message rather than a broken
/// terminal.
///
/// Every launch lands on the brief whatever the file holds, `--resume NAME`
/// included: starting a tool should not mean being dropped into the middle of a
/// conversation from last Tuesday. The conversation is still loaded — the next
/// word typed continues it — and it is one `esc` away instead of being the first
/// thing on screen.
fn copy_selection(app: &mut App, text: &str) {
    match crate::auth::copy_to_clipboard(text) {
        Ok(()) => app.notify("✓ Copied to clipboard", Duration::from_secs(2)),
        Err(error) => app.notify(format!("Copy failed: {error:#}"), Duration::from_secs(4)),
    }
}

/// Pointer selection in the composer: drag to highlight, release to copy.
fn handle_composer_mouse(app: &mut App, mouse: crossterm::event::MouseEvent) -> bool {
    match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            if app.click_composer_mouse(mouse.column, mouse.row, crate::session::now_ms()) {
                app.reset_selection();
                app.rail_selection_anchor = None;
                app.rail_selection = None;
                app.home_selection_anchor = None;
                app.home_selection = None;
                true
            } else {
                false
            }
        }
        MouseEventKind::Drag(MouseButton::Left) if app.composer_anchor.is_some() => {
            // A drag after a double click is a new range, not the word any more.
            app.composer_word_selected = false;
            app.extend_composer_mouse_selection(mouse.column, mouse.row);
            true
        }
        MouseEventKind::Up(MouseButton::Left) if app.composer_anchor.is_some() => {
            // A double click's word stays selected; a plain press collapses to
            // the released cell, which is already the press cell.
            if !app.composer_word_selected {
                app.extend_composer_mouse_selection(mouse.column, mouse.row);
            }
            app.composer_word_selected = false;
            if let Some(text) = app.finish_composer_mouse_selection() {
                copy_selection(app, &text);
            }
            true
        }
        _ => false,
    }
}

fn paste_clipboard_text(app: &mut App) {
    match clipboard_text() {
        Ok(Some(text)) => {
            app.insert_paste(&text);
            app.sync_slash();
        }
        Ok(None) => app.notify("Clipboard has no text", Duration::from_secs(2)),
        Err(error) => app.notify(format!("Paste failed: {error:#}"), Duration::from_secs(4)),
    }
}

pub fn run(ctx: &AppContext, name: &str) -> Result<()> {
    // The TUI owns a mutable copy: `/cd` retargets it in place. The process cwd
    // and the caller's context stay untouched.
    let mut ctx = ctx.clone();
    run_inner(&mut ctx, name, false)
}

/// `mn onboarding`: the same launch, with the tour open over the brief.
///
/// An explicit request is a replay — current state, no record written — except
/// on a machine that has never finished the tour, where the first-run tour is
/// already opening and a second copy would stack two of them.
pub fn run_tour(ctx: &AppContext, name: &str) -> Result<()> {
    let mut ctx = ctx.clone();
    run_inner(&mut ctx, name, true)
}

/// Which work may run at each point of a launch.
///
/// The plan is the single place that says what the first frame may wait for.
/// Everything marked `false` in `first_frame` is scheduled by [`finish_launch`]
/// once the screen has been drawn, so a slow vault, graph, keyring, provider
/// catalog, team plane or update host can never hold the frame open. The same
/// struct is what the startup-ordering tests assert on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LaunchPlan {
    pub first_frame_done: bool,
    pub vault: bool,
    pub graph: bool,
    pub session_usage: bool,
    pub team_updates: bool,
    pub home: bool,
    pub graph_index: bool,
    pub context: bool,
    pub provider: bool,
    pub account: bool,
    pub project: bool,
    pub report: bool,
    pub update_check: bool,
}

impl LaunchPlan {
    /// The budget for the first frame: only the session file and the theme.
    const fn first_frame() -> Self {
        Self {
            first_frame_done: false,
            vault: false,
            graph: false,
            session_usage: false,
            team_updates: false,
            home: false,
            graph_index: false,
            context: false,
            provider: false,
            account: false,
            project: false,
            report: false,
            update_check: false,
        }
    }

    /// Everything non-essential, enabled only after the first draw.
    const fn after_frame() -> Self {
        Self {
            first_frame_done: true,
            vault: true,
            graph: true,
            session_usage: true,
            team_updates: true,
            home: true,
            graph_index: true,
            context: true,
            provider: true,
            account: true,
            project: true,
            report: true,
            update_check: true,
        }
    }
}

/// Inputs the deferred launch needs that are not the app or the machine.
/// The tour presentation and the update check ride the landing drain in
/// `run_inner` (which owns `tour`/`update_tx`), so they are not here.
struct LaunchInputs<'a> {
    store: &'a SessionStore,
    first_run: bool,
    plan: LaunchPlan,
}

/// Present the first-run tour before the first frame when one is due.
///
/// Everything else in `finish_launch` can land a frame later, but an overlay
/// that appears *after* the person has already started typing steals those
/// keystrokes: a `/org` typed into a fresh session becomes "next page" on the
/// tour. The tour itself is I/O-free (`OnboardingOverlay::first_run`), so it
/// belongs before the draw, and it is presented only there.
///
/// A second presentation after the first draw would reopen a tour the person
/// has already dismissed: the `top_is` guard below only recognises a tour that
/// is still on screen, and a loaded runner can finish the launch drain seconds
/// after a quick Esc.
fn present_launch_onboarding(app: &mut App, first_run: bool, tour: bool) {
    use crate::tui::overlays::OverlayKind;
    if app.overlay_stack.top_is(OverlayKind::Onboarding) {
        return;
    }
    if first_run {
        crate::tui::overlays::present(
            app,
            Box::new(crate::tui::overlays::OnboardingOverlay::first_run()),
        );
    } else if tour {
        crate::tui::overlays::present(
            app,
            Box::new(crate::tui::overlays::OnboardingOverlay::replay()),
        );
    }
}

/// Run everything the first frame did not need. Called once, immediately after
/// the first draw; every item can fail or be slow without corrupting a frame.
/// What the deferred-launch compute produced off-thread. Every field is
/// optional by plan flag; the loop drain applies them in `run_inner`.
pub(crate) struct LaunchCompute {
    vault_error: Option<String>,
    settings: Option<Result<provider::Settings, String>>,
    home: Option<crate::tui::app::Home>,
    context: Option<String>,
    account: Option<String>,
    project: Option<String>,
    usage: Option<crate::tui::slash::Usage>,
}

fn finish_launch(ctx: &AppContext, app: &mut App, session: &Session, inputs: LaunchInputs<'_>) {
    let LaunchInputs {
        store,
        first_run,
        plan,
    } = inputs;
    // The graph read is off-thread like the post-`/cd` one: `kg status`
    // walks the workspace comparing mtimes, which on a large root takes
    // seconds. The brief starts from a neutral row and the drain in the
    // loop refreshes it when the real status lands; indexing starts from
    // the real status in that same drain.
    if plan.graph {
        spawn_graph_status(ctx, app);
    }

    // Everything else deferred launch used to do inline — vault prepare,
    // settings/keyring resolution, the brief's vault facts, account and
    // project reads — also runs off-thread now. Inline, the whole set
    // blocked the loop before its first key poll: the first frame drew,
    // then the screen froze with input (Ctrl-C included) queued unread
    // for as long as every read took together. The compute lands through
    // `launch_rx` and the loop drain applies it; the app stays fully
    // interactive meanwhile.
    let (tx, rx) = std::sync::mpsc::channel();
    app.launch_rx = Some(rx);
    let ctx = ctx.clone();
    let session = session.clone();
    let name = app.name.clone();
    let config = app.config.clone();
    let usage_path = store.usage_path();
    std::thread::spawn(move || {
        let vault_error = if plan.vault {
            // The vault is derived local state: opening it creates the file
            // when missing and applies the engine's migrations when it is
            // old. A failure must not stop a screen that is already on the
            // user's terminal, so it travels back as a notification.
            crate::vault::ensure(&ctx)
                .err()
                .map(|error| format!("{error:#}"))
        } else {
            None
        };
        // One settings resolution for both the brief's model row and the
        // composer label. Each used to call `Settings::load` (and walk the
        // credential store) on its own.
        let settings = (plan.home || plan.provider)
            .then(|| provider::Settings::load(&config).map_err(|error| error.to_string()));
        let home = if plan.home {
            Some(home(
                &ctx,
                &name,
                &GraphStatus::default(),
                &session,
                first_run,
                &[],
                settings.as_ref().expect("settings resolved with the brief"),
            ))
        } else {
            None
        };
        let compute = LaunchCompute {
            vault_error,
            settings,
            home,
            context: plan.context.then(|| context_pane(&ctx, &session)),
            account: plan.account.then(crate::auth::signed_in_account).flatten(),
            project: plan
                .project
                .then(|| crate::projects::filed_under(&ctx))
                .flatten(),
            usage: plan
                .session_usage
                .then(|| crate::tui::slash::load_usage(&usage_path)),
        };
        let _ = tx.send(compute);
    });
}

/// Draw one session frame through the terminal and count it once the draw
/// succeeds.
///
/// This is the loop's single frame-draw entry point: everything the frame
/// shows (the session screen, the rail, the colour strip) is composed here,
/// and the perf counter moves exactly when a frame was actually drawn.
fn draw_session_frame<B>(terminal: &mut Terminal<B>, app: &mut App) -> Result<()>
where
    B: ratatui::backend::Backend,
{
    terminal
        .draw(|frame| {
            let area = frame.area();
            ui::draw(frame, app);
            crate::tui::rail::Rail::default().render(frame, area);
            if crate::tui::theme::strip_armed(app.theme, crate::tui::theme::palette()) {
                crate::tui::theme::strip_colors(frame.buffer_mut());
            }
        })
        .context("cannot draw the session")?;
    perf::record_draw();
    Ok(())
}

/// Hash one drawn string for a frame signature. Same construction the
/// settings and visual caches already use: the value only has to compare
/// equal against itself later in this process.
fn hash_text(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn opt_hash_text(text: &Option<String>) -> u64 {
    text.as_deref().map_or(0, hash_text)
}

/// Whether the frame on screen right now is drawn from the clock as well as
/// from state. Such a frame can change between two polls with no state
/// change at all — a spinner glyph, an elapsed count, a toast expiring — so
/// it is never skipped, however unchanged its signature looks.
fn frame_clock_dependent(app: &App) -> bool {
    // `animating` covers the busy turn, the live graph index and the running
    // verb; the rest each rotate or count on their own clock.
    app.animating()
        || app.notification.is_some()
        || app.login_busy
        || app.overlay_stack.has_overlay()
        || app.verb_row.is_some()
        || app.stream_answer.is_some()
        || app.stream_think.is_some()
        || app.entries.iter().any(|entry| entry.live)
        || app.jobs.iter().any(|job| job.status.is_live())
}

/// Everything the drawn frame reads, cheaply. Two consecutive polls with the
/// same signature draw the same pixels, so the second draw is the work the
/// idle poll used to repeat forever.
///
/// This is a belt, not the only guard: the run loop also forces a draw after
/// any handled event and after any drain that landed something, because
/// those paths mutate state this signature deliberately does not enumerate
/// (overlay internals, pane state, drawer-filled hit rows). The signature
/// is the net for the quiet polls in between — a paste settling, a job
/// finishing under `sync_jobs`, a scroll landing — where the trigger lists
/// above cannot see a change. Fields the drawer itself fills in while
/// drawing (hit rows, the wrapped-lines cache) are outputs of a draw, not
/// inputs, and stay out: including them would force one extra draw after
/// every frame that changed them and buy nothing.
///
/// Strings enter by hash: hashing the composer and the last transcript
/// entry per poll is still far cheaper than the draw it can skip.
/// Role, text hash, stamp, live/expanded flags, settled duration, stats hash,
/// detail length and follow-up bulk of the newest transcript entry: the entry
/// a stream or a settle rewrites in place, same length and all.
type LastEntrySignature = (
    u8,
    u64,
    i64,
    bool,
    bool,
    bool,
    Option<i64>,
    u64,
    usize,
    usize,
);

#[derive(Debug, Clone, PartialEq, Eq)]
struct FrameSignature {
    size: (u16, u16),
    name: u64,
    mode: crate::mode::Mode,
    autonomy: crate::mode::Autonomy,
    theme: crate::tui::app::Theme,
    palette: crate::tui::theme::Palette,
    screen_reader: crate::tui::app::ScreenReaderMode,
    thinking_view: crate::tui::app::ThinkingView,
    input: u64,
    cursor: usize,
    attachments: usize,
    history_pos: Option<usize>,
    entries: usize,
    last_entry: Option<LastEntrySignature>,
    any_live_entry: bool,
    finish_pulsing: bool,
    scroll: usize,
    follow: bool,
    mouse_row: Option<u16>,
    selection_anchor: Option<usize>,
    selection: Option<(usize, usize)>,
    home_selection_anchor: Option<usize>,
    home_selection: Option<(usize, usize)>,
    rail_selection_anchor: Option<usize>,
    rail_selection: Option<(usize, usize)>,
    follow_up_focus: Option<usize>,
    follow_ups: usize,
    home_visible: bool,
    home_cursor: usize,
    home: u64,
    context: u64,
    model: u64,
    context_used: Option<u64>,
    context_size: Option<u64>,
    context_source: u64,
    account: u64,
    project: u64,
    root: u64,
    vault: u64,
    approval: u64,
    pending_cd: Option<u64>,
    pending_shell: Option<(u64, bool)>,
    pending_consent: Option<(u64, u64)>,
    login_prompt: u64,
    login_busy: bool,
    running_verb: u64,
    stream_answer: Option<usize>,
    stream_think: Option<usize>,
    turn_started_ms: i64,
    jobs: usize,
    live_jobs: usize,
    tasks: usize,
    tasks_selected: usize,
    active_pane: u8,
    pane_layout: u8,
    subagents: usize,
    focus_agent: u64,
    progress: (usize, usize),
    progress_hidden: bool,
    slash_open: bool,
    slash_selected: usize,
    mentions_open: bool,
    mentions_selected: usize,
    mentions_rows: usize,
    overlay: bool,
    graph_attention: u64,
    ctrl_c_armed: bool,
}

impl FrameSignature {
    fn new(app: &App, size: (u16, u16)) -> Self {
        use std::hash::{Hash, Hasher};
        let home = app.home.as_ref().map_or(0, |home| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            home.identity.hash(&mut hasher);
            home.hidden_turns.hash(&mut hasher);
            opt_hash_text(&home.invitation).hash(&mut hasher);
            opt_hash_text(&home.update_available).hash(&mut hasher);
            home.facts.len().hash(&mut hasher);
            for fact in &home.facts {
                fact.label.hash(&mut hasher);
                fact.value.hash(&mut hasher);
                (fact.state as u8).hash(&mut hasher);
            }
            home.steps.len().hash(&mut hasher);
            for step in &home.steps {
                step.command.hash(&mut hasher);
                step.description.hash(&mut hasher);
                step.runnable.hash(&mut hasher);
            }
            home.team.len().hash(&mut hasher);
            for row in &home.team {
                row.text.hash(&mut hasher);
                row.actor.hash(&mut hasher);
                row.unread.hash(&mut hasher);
            }
            hasher.finish()
        });
        Self {
            size,
            name: hash_text(&app.name),
            mode: app.mode,
            autonomy: app.autonomy,
            theme: app.theme,
            palette: crate::tui::theme::palette(),
            screen_reader: app.screen_reader,
            thinking_view: app.thinking_view,
            input: hash_text(&app.input),
            cursor: app.cursor,
            attachments: app.attachments.len(),
            history_pos: app.history_pos,
            entries: app.entries.len(),
            last_entry: app.entries.last().map(|entry| {
                (
                    entry.role as u8,
                    hash_text(&entry.text),
                    entry.at_ms,
                    entry.live,
                    entry.expanded,
                    entry.group_expanded,
                    entry.duration_ms,
                    opt_hash_text(&entry.stats),
                    entry.tool_detail.as_ref().map_or(0, String::len),
                    entry.follow_ups.iter().fold(0usize, |sum, item| {
                        sum.wrapping_add(item.label.len())
                            .wrapping_add(item.prompt.len())
                    }),
                )
            }),
            any_live_entry: app.entries.iter().any(|entry| entry.live),
            // The arrival pulse ends without any state write; flipping this
            // bit draws the final quiet glyph instead of leaving a sparkle.
            finish_pulsing: app.entries.iter().any(App::finish_pulse_active),
            scroll: app.scroll,
            follow: app.follow,
            mouse_row: app.mouse_row,
            selection_anchor: app.selection_anchor,
            selection: app.selection,
            home_selection_anchor: app.home_selection_anchor,
            home_selection: app.home_selection,
            rail_selection_anchor: app.rail_selection_anchor,
            rail_selection: app.rail_selection,
            follow_up_focus: app.follow_up_focus,
            follow_ups: app.follow_ups.len(),
            home_visible: app.home_visible,
            home_cursor: app.home_cursor,
            home,
            context: hash_text(&app.context),
            model: hash_text(&app.model),
            context_used: app.context_window_used,
            context_size: app.context_window_size,
            context_source: opt_hash_text(&app.context_window_source),
            account: opt_hash_text(&app.account),
            project: opt_hash_text(&app.project),
            root: hash_text(&app.root),
            vault: hash_text(&app.vault),
            approval: opt_hash_text(&app.approval),
            pending_cd: app
                .pending_cd
                .as_ref()
                .map(|pending| hash_text(&pending.raw)),
            pending_shell: app
                .pending_shell
                .as_ref()
                .map(|pending| (hash_text(&pending.command), pending.background)),
            pending_consent: app
                .pending_consent
                .as_ref()
                .map(|pending| (hash_text(&pending.line), hash_text(&pending.body))),
            login_prompt: app.login_prompt.as_ref().map_or(0, |prompt| {
                hash_text(&prompt.user_code).wrapping_add(hash_text(&prompt.url))
            }),
            login_busy: app.login_busy,
            running_verb: opt_hash_text(&app.running_verb),
            stream_answer: app.stream_answer,
            stream_think: app.stream_think,
            turn_started_ms: app.turn_started_ms,
            jobs: app.jobs.iter().count(),
            live_jobs: app.jobs.iter().filter(|job| job.status.is_live()).count(),
            tasks: app.tasks_pane.tasks.len(),
            tasks_selected: app.tasks_pane.selected,
            active_pane: app.active_pane,
            pane_layout: app.pane_layout,
            subagents: app.subagents.len(),
            focus_agent: opt_hash_text(&app.focus_agent),
            progress: (
                app.progress_lines.len(),
                app.progress_lines.iter().map(String::len).sum(),
            ),
            progress_hidden: app.progress_hidden,
            slash_open: app.slash.is_open(),
            slash_selected: app.slash.selected_index(),
            mentions_open: app.mentions.is_open(),
            mentions_selected: app.mentions.selected,
            mentions_rows: app.mentions.rows.len(),
            overlay: app.overlay_stack.has_overlay(),
            graph_attention: app.graph_attention.as_ref().map_or(0, |attention| {
                hash_text(&attention.label).wrapping_add(hash_text(&attention.fix))
            }),
            ctrl_c_armed: app.ctrl_c_armed,
        }
    }
}

/// Draw the session frame unless the last drawn frame already shows this
/// exact state and nothing since has asked for a redraw.
///
/// `force` is the loop's half of the contract: the first frame, every
/// handled terminal event (a resize included — the size is in the signature
/// too), every drain that landed something, and the loop's own post-event
/// handling all set it. A quiet poll timeout sets nothing, so an unchanged
/// signature on an idle tick is the one case that returns `false` here and
/// records a coalesced skip instead of drawing.
fn draw_session_frame_if_changed<B>(
    terminal: &mut Terminal<B>,
    app: &mut App,
    last_drawn: &mut Option<FrameSignature>,
    force: bool,
) -> Result<bool>
where
    B: ratatui::backend::Backend,
{
    let size = terminal
        .size()
        .map(|size| (size.width, size.height))
        .unwrap_or_default();
    let signature = FrameSignature::new(app, size);
    if !force && !frame_clock_dependent(app) && last_drawn.as_ref() == Some(&signature) {
        perf::record_coalesced_skip();
        return Ok(false);
    }
    draw_session_frame(terminal, app)?;
    *last_drawn = Some(signature);
    Ok(true)
}

fn run_inner(ctx: &mut AppContext, name: &str, tour: bool) -> Result<()> {
    let store = SessionStore::new(ctx.sessions_dir.clone());
    let (mut session, resumed) = store.load_or_create(name)?;

    // Only what the first frame actually draws is done here: the session file,
    // a fresh App, the persisted UI preferences and the theme. The vault, the
    // graph, provider discovery, session counts, the account, the report queue
    // and the update check all move to `finish_launch`, which runs immediately
    // after the first draw. Each of them can read a file, a keyring or a host;
    // none of them may decide how fast `mn` opens.
    let mut app = App::new(name, resumed);
    app.config = ctx.config.clone();
    app.config_path = ctx.config_path.clone();
    // Overlays that talk to the cloud (`/teams members`, `/keys create`,
    // `/org invite`) need the invocation's paths and credentials, and the
    // overlay trait only ever sees the app.
    app.ctx = Some(ctx.clone());
    // The keymap file is a UI preference like the ones below: a saved
    // `/keymap` table replaces the built-in one before the first keypress.
    reload_keymap(&mut app);
    // The Deck and the Trace read this tree; child logs live beside the
    // session files, under the same home.
    app.delegator = Some(memnoth_agent::Delegator::new(ctx.home.join("agents")));

    // The tour is shown once. Showing it is not leaving it: the flag and the
    // `[onboarding]` record are written by the overlay on the way out, so a
    // crash before that brings the tour back. `/onboarding` replays it without
    // writing. Presenting it is deferred with the rest of the non-essential
    // work: `on_open` reads the credential store, host configs and the graph.
    let onboarded = app
        .config
        .ui
        .as_ref()
        .and_then(|ui| ui.onboarded)
        .unwrap_or(false);
    let first_run = !onboarded;

    // A preference written by `mn set-theme` or `mn set-screen-reader` shapes
    // the next session; `/theme` still overrides it live.
    if let Some(ui) = &ctx.config.ui {
        if let Some(theme) = ui.theme.as_deref() {
            app.theme = crate::tui::app::Theme::parse(theme).unwrap_or_default();
        }
        if let Some(mode) = ui.screen_reader.as_deref() {
            app.screen_reader = crate::tui::app::ScreenReaderMode::parse(mode).unwrap_or_default();
        }
        if let Some(view) = ui.thinking.as_deref() {
            app.thinking_view = crate::tui::app::ThinkingView::parse(view).unwrap_or_default();
            app.touch_visual();
        }
        if let Some(cards) = ui.tool_cards {
            app.tool_cards = cards;
            app.touch_visual();
        }
        if let Some(detail) = ui.detail.as_deref() {
            app.detail_mode = crate::tui::app::DetailMode::parse(detail).unwrap_or_default();
            app.touch_visual();
        }
        if let Some(dossier) = ui.dossier {
            app.dossier = dossier;
        }
        if let Some(mode) = ui.mode.as_deref() {
            app.mode = crate::mode::Mode::parse(mode).unwrap_or_default();
        }
        if let Some(level) = ui.autonomy.as_deref() {
            app.autonomy = crate::mode::Autonomy::parse(level).unwrap_or_default();
        }
    }
    app.refresh_motion();
    // `NO_COLOR` and `TERM=dumb` are requests about *this* terminal, so they
    // outrank a stored preference: a theme written on a desktop machine must not
    // follow a person into a pipe or a screen reader.
    if let Some(theme) = crate::tui::theme::theme_from_env() {
        app.theme = theme;
    }
    // Resolve the semantic palette once, before any draw. The first call wins:
    // every surface then shares one audited set of tokens instead of choosing
    // colours independently. NO_COLOR / TERM=dumb are already folded into
    // app.theme above, so this cannot reintroduce colour they disabled.
    let stored_theme = ctx.config.ui.as_ref().and_then(|ui| ui.theme.as_deref());
    let palette = crate::tui::theme::startup_palette(stored_theme);
    crate::tui::theme::init_palette(palette);
    app.set_paths(display_path(&ctx.root), display_path(&ctx.vault_path));
    // Where this process opened, before any restore moves the session. The
    // bare `/cd` list keeps it as the one `r reset` row, so a person who moved
    // around can always get back to the folder the terminal opened in.
    let launch_root = ctx.root.clone();
    app.launch_root = launch_root.clone();
    // The launch folder stays part of the workspace boundary for the whole
    // session. Without it, the first `/cd` would leave it outside and the
    // `r reset` row (or `/cd ..` back to it) would ask for trust again.
    if !ctx.added_roots.contains(&launch_root) {
        ctx.added_roots.push(launch_root.clone());
    }
    app.seed(&session);
    // A resumed session remembers where it last worked. Restore that root only
    // when it is still a readable, trusted directory *within the project the
    // terminal opened in*; a folder that was moved or deleted falls back to the
    // launch root with a visible warning rather than starting in a path that no
    // longer exists, and a folder from another project is left alone so the
    // terminal's own directory is what opens.
    if resumed && let Some(saved) = store.load_cwd(name) {
        match crate::cd::saved_root(ctx, &saved) {
            // Already at the launch root (compared canonically, so a saved
            // canonical spelling of a symlinked `--root` counts): no warning,
            // and no `previous_root` invented for a move that never happened.
            crate::cd::SavedRoot::Current => {}
            // The saved folder is another project's. The terminal's directory
            // wins and nothing is said: this is the ordinary case of opening a
            // second project, not a problem to report.
            crate::cd::SavedRoot::Elsewhere(_) => {}
            crate::cd::SavedRoot::Restore(restored) => {
                ctx.retarget(restored);
                app.set_paths(display_path(&ctx.root), display_path(&ctx.vault_path));
            }
            crate::cd::SavedRoot::Unavailable(reason) => {
                app.push(
                    EntryRole::Info,
                    format!(
                        "Saved workspace {} is no longer available ({}); using {} — /cd <path> to pick another directory",
                        crate::cd::display(&saved),
                        reason,
                        display_path(&ctx.root)
                    ),
                );
            }
        }
    }
    // The brief is what a launch shows, over whatever the file held. Splitting
    // the two — history loaded, brief in front — is what makes `mn` open the
    // same way on a fresh machine and on the fortieth day of a session, while
    // still leaving `esc` with something to show.
    app.home_visible = true;
    app.home = Some(Home {
        identity: identity_line(None, name),
        // One fact, resolved from the context we already hold: the first
        // frame says where it opened. The rest arrive with `finish_launch`.
        facts: vec![Fact {
            label: "workspace",
            value: display_path(&ctx.root),
            state: HomeState::Ready,
        }],
        hidden_turns: session.turns().len(),
        ..Home::default()
    });

    // The answer to the release check arrives through a channel this loop
    // already polls. The thread that does the work is started after the first
    // frame, not here.
    let (update_tx, update_rx) = mpsc::channel::<Option<crate::update_cmd::UpdateNotice>>();
    let mut plan = LaunchPlan::first_frame();

    enable_raw_mode().context("cannot put the terminal in raw mode")?;
    let mut stdout = io::stdout();
    // Bracketed paste turns a paste into one event instead of a stream of
    // synthesized keys, which is the difference between an API key arriving
    // intact and one arriving with modifiers attached.
    // Mouse capture is what turns a wheel or a touchpad swipe into an event: a
    // scrollbar that no gesture moves is a picture of scrollability, not
    // scrollability. The trade is that the terminal stops doing its own
    // selection; most terminals still select with shift held.
    let output_code_page = enable_utf8_console_output();
    if let Err(error) = execute!(
        stdout,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableMouseCapture,
        EnableFocusChange
    ) {
        restore_console_output_code_page(output_code_page);
        let _ = disable_raw_mode();
        return Err(error).context("cannot enter the alternate screen");
    }
    // Ask the terminal to report the modifier on Enter instead of collapsing
    // Shift+Enter into Enter. Terminals that do not implement the kitty
    // protocol ignore this; Ctrl+J remains the portable fallback.
    let _ = execute!(
        stdout,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    );
    let guard = RestoreTerminal { output_code_page };

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).context("cannot open the terminal")?;
    let _ = terminal.clear();

    let mut busy: Option<Busy> = None;
    let mut approval: Option<Pending> = None;
    // Focus reporting lets a finished turn call for attention only when the
    // person is looking somewhere else. A terminal that never reports focus
    // stays "focused", so the bell never fires on a guess.
    let mut focused = true;
    let mut attention = false;
    let mut last_title = String::new();
    // Windows has no bracketed paste, so a paste is recognised by its pace.
    // One detector per session: a run of keys faster than a person types is a
    // paste, and the newline such a run carries is an edit, never a send. It
    // stays inert where the terminal reports a paste as one `Event::Paste`.
    let mut paste = PasteBurst::default();
    // The first tool row of the turn in flight. Every running tool row from
    // here on belongs to it, so the answer can resolve them without guessing
    // from text.
    let mut tools_from: Option<usize> = None;
    // A due tour is part of the first screen, not a late arrival that eats the
    // first keys. Everything else still waits for the draw below.
    present_launch_onboarding(&mut app, first_run, tour);
    // Frame skipping state (HA-09 slice 3). The first frame always draws;
    // after it, a quiet poll whose signature still matches the last drawn
    // frame skips the draw. Anything that lands or is handled sets
    // `force_next_draw`, so the skip can only ever eat a poll in which
    // nothing happened at all.
    let mut last_drawn_signature: Option<FrameSignature> = None;
    let mut force_next_draw = true;
    while !app.quit {
        // the answer is applied here, on the UI thread, so the session file has
        // exactly one writer.
        if let Some(current) = busy.take() {
            let mut running = true;
            let mut finished = false;
            loop {
                let received = current.rx.try_recv();
                if received.is_ok() {
                    // Any turn event rewrites transcript state: the next
                    // frame is drawn whatever the signature says.
                    force_next_draw = true;
                }
                match received {
                    // A tool call is a row, not a sentence: the glyph is the
                    // outcome, and it changes on the same line when the result
                    // lands. That is the whole difference between a live record
                    // and a scroll of past tense.
                    Ok(TurnEvent::Api(event)) => {
                        // The wire contract, read by the screen: streamed text
                        // appends to the live answer, streamed reasoning to the
                        // thinking block. Everything else is lifecycle for other
                        // consumers and not transcript content.
                        match event {
                            memnoth_harness_api::ApiEvent::TextDelta { text, .. } => {
                                // Tuck the reasoning away when the answer
                                // *begins*, not on every token: collapsing here
                                // each time meant a person who opened the block
                                // during the answer had it slammed shut again by
                                // the next character.
                                if app.stream_answer.is_none() {
                                    app.collapse_thinking();
                                }
                                app.append_stream_delta(&text);
                            }
                            memnoth_harness_api::ApiEvent::ReasoningDelta { delta, .. } => {
                                app.append_reasoning_delta(&delta);
                            }
                            memnoth_harness_api::ApiEvent::ReasoningDone { .. } => {
                                app.finish_reasoning();
                            }
                            memnoth_harness_api::ApiEvent::ToolStart { call_id, name, .. } => {
                                tools_from.get_or_insert(app.entries.len());
                                let scoped_id = format!("{}:{call_id}", current.turn_id);
                                app.start_tool_call(&scoped_id, &name);
                            }
                            memnoth_harness_api::ApiEvent::ToolInputDelta {
                                call_id,
                                delta,
                                ..
                            } => {
                                let scoped_id = format!("{}:{call_id}", current.turn_id);
                                app.append_tool_input(&scoped_id, &delta);
                            }
                            memnoth_harness_api::ApiEvent::ToolDone {
                                call_id,
                                output,
                                error,
                                ..
                            } => {
                                let scoped_id = format!("{}:{call_id}", current.turn_id);
                                app.finish_tool_call(&scoped_id, &output, error.as_deref());
                            }
                            _ => {}
                        }
                    }
                    Ok(TurnEvent::Subagent(event)) => {
                        app.apply_subagent(event, &session.id);
                    }
                    Ok(TurnEvent::Ask { request, reply }) => {
                        app.approval = Some(format!(
                            "{}\n\n{}\n\ny approve · n or esc reject",
                            request.title, request.body
                        ));
                        approval = Some(Pending {
                            reply,
                            title: request.title,
                        });
                    }
                    Ok(TurnEvent::Question { request, reply }) => {
                        app.overlay_stack.push(Box::new(
                            crate::tui::overlays::QuestionOverlay::new(request, reply),
                        ));
                    }
                    Ok(TurnEvent::Done(result)) => {
                        running = false;
                        finished = true;
                        app.busy = false;
                        app.turn_mode = None;
                        app.approval = None;
                        approval = None;
                        app.settle_subagents();
                        let tools = tools_from
                            .map(|from| app.entries.len().saturating_sub(from))
                            .unwrap_or(0);
                        if let Some(from) = tools_from.take() {
                            app.resolve_tools(from);
                        }
                        settle(&mut app, &store, &mut session, &current, tools, *result);
                        if !focused {
                            attention = true;
                            ring_terminal_bell();
                        }
                        // Tokens, files and cost just moved, and the plane's row
                        // is cumulative: one report per finished turn is what
                        // makes the console's numbers match this machine's.
                        crate::report::updated(ctx, &app.name, &session);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        running = false;
                        finished = true;
                        app.busy = false;
                        app.turn_mode = None;
                        app.approval = None;
                        approval = None;
                        if let Some(from) = tools_from.take() {
                            app.resolve_tools(from);
                        }
                        app.push(
                            EntryRole::Error,
                            "the model turn stopped without an answer".to_string(),
                        );
                        break;
                    }
                }
            }
            if running {
                busy = Some(current);
            }
            if finished {
                // Tokens and cost moved, so the pane is rebuilt from the
                // session that just wrote them.
                refresh(ctx, &mut app, &session);
            }
        }

        // Sign-in reports from its own thread. Drained before the draw, so a
        // code that arrives is on screen in the very next frame, and a failure
        // leaves the account as it was.
        while let Ok(event) = app.login_rx.try_recv() {
            force_next_draw = true;
            match event {
                login::LoginEvent::Code { user_code, url } => {
                    // Held for the frame as well as written to the transcript:
                    // the wait can outlive a cleared transcript or a scrolled
                    // one, and a code only in history is a code to hunt for.
                    app.login_prompt = Some(login::LoginPrompt {
                        user_code: user_code.clone(),
                        url: url.clone(),
                    });
                    // The link gets its own line: at the transcript's width a
                    // URL trailed after a sentence wraps at whatever column it
                    // runs out at, which reads as a second sentence rather than
                    // an address to open. Its own indented line keeps evident
                    // what it is, and lets the code sit under it.
                    app.push(
                        EntryRole::Info,
                        format!(
                            "sign in: open this link\n  {url}\n  enter code {user_code} — waiting for approval…"
                        ),
                    );
                }
                login::LoginEvent::Done { email, .. } => {
                    app.login_busy = false;
                    app.login_started = None;
                    app.login_prompt = None;
                    app.account = Some(email.clone());
                    // The credential is stored by the time this arrives, so the
                    // identity is stated here and nowhere else: no second line
                    // waits on the organisation to say who signed in.
                    app.push(EntryRole::Info, login::status_line(Some(&email)));
                    refresh(ctx, &mut app, &session);
                    // `/mcps` asked for a hosted token while signed out: the
                    // credential is stored by now, so the mint it waited for
                    // can start here, at the one login success site.
                    if app.mint_token_after_login {
                        app.mint_token_after_login = false;
                        app.start_mcp_token_mint();
                    }
                }
                login::LoginEvent::Enriched { org_name, .. } => {
                    app.push(EntryRole::Info, format!("organization {org_name}"));
                }
                login::LoginEvent::Cancelled => {
                    app.login_busy = false;
                    app.login_started = None;
                    app.login_prompt = None;
                    app.mint_token_after_login = false;
                    app.push(
                        EntryRole::Info,
                        "sign in cancelled — nothing was stored".to_string(),
                    );
                }
                login::LoginEvent::Failed(message) => {
                    app.login_busy = false;
                    app.login_started = None;
                    app.login_prompt = None;
                    app.mint_token_after_login = false;
                    app.push(EntryRole::Error, format!("sign in failed: {message}"));
                }
            }
        }

        // The org's activity arrives on its own thread. Applying it here keeps
        // a slow or unreachable plane from holding the first frame, and the
        // rebuild is what puts the rows beside the local board.
        while let Ok(rows) = app.team_remote_rx.try_recv() {
            force_next_draw = true;
            app.remote_team = rows;
            refresh(ctx, &mut app, &session);
        }

        // Finished children are reaped and mirrored into the rail every tick;
        // the poll is non-blocking, so this is also the only place a job's
        // output becomes visible without a keypress.
        app.sync_jobs();

        // Provider tests finish on their own thread. Applying them here keeps
        // the connect screen honest in the very next frame; nothing used to
        // drain this channel, so every test stayed "Testing…" forever.
        while let Some(result) = app.try_recv_provider_test_result() {
            force_next_draw = true;
            app.overlay_stack.deliver_provider_test(&result);
        }

        // Hosted token mints finish the same way. The answer is parked on the
        // app rather than handed to a screen by position: an open `/mcps`
        // collects it on its next tick, and a closed one finds it on open.
        while let Some(minted) = app.try_recv_mcp_token() {
            force_next_draw = true;
            app.mcp_token_inflight = false;
            app.pending_mcp_token = Some(minted);
        }

        // Model lists do the same, for the same reason: `/model` asks the
        // provider on a thread, and the answer lands here rather than inside a
        // draw that would freeze the screen until the request timed out.
        while let Some(result) = app.try_recv_models_loaded() {
            force_next_draw = true;
            app.record_models(&result);
            apply_context_metadata(&mut app, &result);
            app.overlay_stack.deliver_models(&result);
        }

        // An overlay collects its own background answer here: a team list, a
        // minted key. Rendering is not where state changes, and a keypress is
        // not guaranteed, so neither can drain a channel of its own.
        //
        // The stack is lifted out for the call: an overlay reports back by
        // writing to the app (a transcript line, the prompt it fills in), and
        // `&mut app.overlay_stack` beside `&mut app` is two borrows of one value.
        {
            let mut stack = std::mem::take(&mut app.overlay_stack);
            stack.tick(&mut app);
            app.overlay_stack = stack;
        }

        // Verbs run on their own thread so the screen stays live: `/stats`
        // makes two cloud calls with a 30-second timeout each, and run inline
        // that froze the frame in a way no one can tell from a hang.
        while let Some(done) = app.try_recv_verb() {
            force_next_draw = true;
            finish_verb(&mut app, &store, &mut session, done);
            refresh(ctx, &mut app, &session);
        }
        // Progress lines arrive off-thread; drain them into a bounded buffer so
        // the overlay can draw a stable stage list instead of raw stderr bytes.
        while let Ok(line) = app.progress_rx.try_recv() {
            force_next_draw = true;
            if app.progress_lines.len() >= 64 {
                app.progress_lines.pop_front();
            }
            app.progress_lines.push_back(line);
        }

        // The background graph index reports its stages here. The frame is
        // drawn every pass, so the row animates without a timer of its own.
        match app.graph_index.poll() {
            Some(crate::tui::graph_index::Finished::Indexed) => {
                force_next_draw = true;
                refresh(ctx, &mut app, &session)
            }
            Some(crate::tui::graph_index::Finished::Failed(error)) => {
                force_next_draw = true;
                graph_index_failed(&mut app, &error)
            }
            None => {}
        }
        // A post-`/cd` graph status computed off-thread lands here: refresh
        // the brief with the real facts and index the new root in the
        // background when its graph is missing or behind.
        if let Some(rx) = &app.graph_status_rx
            && let Ok(graph) = rx.try_recv()
        {
            force_next_draw = true;
            app.graph_status_rx = None;
            refresh_with_graph(ctx, &mut app, &session, &graph);
            if should_index_for(&graph) {
                app.graph_index.start(ctx);
            }
        }
        // Deferred-launch compute lands the same way: the brief, settings,
        // account and project facts computed off-thread are applied here,
        // and only here does the tour present — after the first frame the
        // person could already act on, never before it.
        let landed = match app.launch_rx.take() {
            None => None,
            Some(rx) => match rx.try_recv() {
                Ok(compute) => Some(compute),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    app.launch_rx = Some(rx);
                    None
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
            },
        };
        if let Some(compute) = landed {
            force_next_draw = true;
            if let Some(error) = &compute.vault_error {
                app.notify(
                    format!("Vault could not be prepared: {error}"),
                    Duration::from_secs(5),
                );
            }
            if let Some(usage) = &compute.usage {
                app.slash.adopt(usage.clone());
            }
            if plan.team_updates {
                fetch_team_updates(ctx, &mut app);
            }
            if let Some(home) = compute.home {
                app.home = Some(home);
                app.graph_attention = None;
            }
            if let Some(context) = compute.context {
                app.context = context;
            }
            if plan.provider {
                refresh_provider_status(&mut app, &session, compute.settings.as_ref());
            }
            if plan.account {
                app.account = compute.account;
            }
            if plan.project {
                app.project = compute.project;
            }
            if plan.report {
                crate::report::started(ctx, &app.name, &session);
            }
            if plan.update_check {
                let tx = update_tx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(crate::update_cmd::passive_notice(
                        memnoth_update::Channel::Stable,
                    ));
                });
            }
        }
        // The release check answers once, on the first frame after it lands.
        // One entry, filed as information: it is not an error, and it must not
        // look like the answer to anything the person asked.
        if let Ok(Some(notice)) = update_rx.try_recv() {
            force_next_draw = true;
            if let Some(home) = &mut app.home {
                home.update_available = Some(notice.latest.clone());
            }
            app.push(EntryRole::Info, notice.text());
        }

        let title = if app.busy {
            "memnoth · working".to_string()
        } else if attention {
            "memnoth · done".to_string()
        } else {
            let generated = crate::session::title_of(&session);
            if !generated.is_empty() {
                format!("memnoth · {generated}")
            } else if app.name == crate::session::DEFAULT_SESSION
                || crate::session::is_generated_chat_name(&app.name)
            {
                "memnoth".to_string()
            } else {
                format!("memnoth · {}", app.name)
            }
        };
        if title != last_title {
            set_terminal_title(&title);
            last_title = title;
        }
        draw_session_frame_if_changed(
            &mut terminal,
            &mut app,
            &mut last_drawn_signature,
            force_next_draw,
        )?;
        force_next_draw = false;

        // The screen is up. Only now may the machine be asked about its vault,
        // graph, keys, teams and releases. This is the one transition the
        // startup-ordering tests pin: none of that work is allowed before this
        // point, and all of it is visible to the very next frame.
        if !plan.first_frame_done {
            plan = LaunchPlan::after_frame();
            finish_launch(
                ctx,
                &mut app,
                &session,
                LaunchInputs {
                    store: &store,
                    first_run,
                    plan,
                },
            );
        }

        // Animation gets the frame cadence; an idle screen keeps the cheaper
        // poll. Sampling an 80 ms spinner every 150 ms skipped every other
        // frame, which reads as a stutter rather than as rotation.
        let poll_ms = if app.animating() { 80 } else { 150 };
        if event::poll(Duration::from_millis(poll_ms)).context("cannot poll the keyboard")? {
            // Any handled event may have mutated state the signature does
            // not enumerate — keys, mouse, paste, focus, and a resize (whose
            // new size the signature also carries). The next frame draws
            // whatever the signature says; only a poll timeout can skip.
            force_next_draw = true;
            match event::read().context("cannot read the keyboard")? {
                // Focus and resize carry no command; the panes pick up the new
                // size on the next draw. Paste is text: the open overlay
                // gets it first (an API key is always pasted into `/connect`),
                // and with no overlay it goes in the prompt, because losing a
                // pasted stack trace is the worst thing a terminal agent can do
                // with it.
                Event::FocusGained => {
                    focused = true;
                    attention = false;
                }
                Event::FocusLost => focused = false,
                Event::Paste(text) => {
                    if !app.overlay_stack.handle_paste(&text) && !app.overlay_stack.has_overlay() {
                        app.insert_paste(&text);
                        app.sync_slash();
                    }
                }
                Event::Resize(_, _) => {}
                Event::Mouse(mouse)
                    if !app.overlay_stack.has_overlay()
                        && matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                        && app.context_hit.is_some_and(|(row, start, end)| {
                            mouse.row == row && mouse.column >= start && mouse.column < end
                        }) =>
                {
                    open_overlay(&mut app, crate::tui::overlays::OverlayKind::Context);
                }
                Event::Mouse(mouse) if !app.overlay_stack.has_overlay() && app.home_showing() => {
                    if handle_composer_mouse(&mut app, mouse) {
                        // Composer selection owns pointer drags over the prompt.
                    } else {
                        match mouse.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                if let Some(row) =
                                    app.rail_selection_line_at(mouse.column, mouse.row)
                                {
                                    app.rail_selection_anchor = Some(row);
                                    app.rail_selection = None;
                                    app.home_selection_anchor = None;
                                    app.home_selection = None;
                                } else if let Some(row) =
                                    app.home_selection_line_at(mouse.column, mouse.row)
                                {
                                    app.home_selection_anchor = Some(row);
                                    app.home_selection = None;
                                    app.rail_selection_anchor = None;
                                    app.rail_selection = None;
                                } else {
                                    app.home_selection_anchor = None;
                                    app.home_selection = None;
                                    app.rail_selection_anchor = None;
                                    app.rail_selection = None;
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left)
                                if app.rail_selection_anchor.is_some() =>
                            {
                                let row =
                                    mouse.row.saturating_sub(app.rail_selection_origin.1) as usize;
                                app.extend_rail_selection(row);
                            }
                            MouseEventKind::Drag(MouseButton::Left)
                                if app.home_selection_anchor.is_some() =>
                            {
                                let row =
                                    mouse.row.saturating_sub(app.home_selection_origin.1) as usize;
                                app.extend_home_selection(row);
                            }
                            MouseEventKind::Up(MouseButton::Left)
                                if app.rail_selection_anchor.is_some() =>
                            {
                                if app.rail_selection.is_some() {
                                    let row = mouse.row.saturating_sub(app.rail_selection_origin.1)
                                        as usize;
                                    app.extend_rail_selection(row);
                                    if let Some(text) = app.finish_rail_selection() {
                                        copy_selection(&mut app, &text);
                                    }
                                } else {
                                    app.rail_selection_anchor = None;
                                }
                            }
                            MouseEventKind::Up(MouseButton::Left)
                                if app.home_selection_anchor.is_some() =>
                            {
                                if app.home_selection.is_some() {
                                    let row = mouse.row.saturating_sub(app.home_selection_origin.1)
                                        as usize;
                                    app.extend_home_selection(row);
                                    if let Some(text) = app.finish_home_selection() {
                                        copy_selection(&mut app, &text);
                                    }
                                } else {
                                    app.home_selection_anchor = None;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                // The wheel is the one mouse event that carries a command: a
                // touchpad swipe is a scroll, and a visible scrollbar no gesture
                // moves is a lie. Overlays and the brief own their own keys, so
                // the wheel belongs to the transcript.
                Event::Mouse(mouse) if !app.overlay_stack.has_overlay() && !app.home_showing() => {
                    if handle_composer_mouse(&mut app, mouse) {
                        // Composer selection owns pointer drags over the prompt.
                    } else {
                        match mouse.kind {
                            MouseEventKind::ScrollUp => app.wheel(WHEEL_LINES, true),
                            MouseEventKind::ScrollDown => app.wheel(WHEEL_LINES, false),
                            MouseEventKind::Down(MouseButton::Left) => {
                                app.mouse_row = Some(mouse.row);
                                // A click on a follow-up button fills the composer
                                // with that prompt as an editable draft and focuses
                                // it. Nothing is sent, and `scroll`/`follow` are not
                                // touched — the view stays exactly where it was.
                                if let Some(target) = app
                                    .detail_rows
                                    .iter()
                                    .find(|(row, _)| *row == mouse.row)
                                    .map(|(_, target)| *target)
                                {
                                    // A historical summary header opens its group;
                                    // a delegation row is the bridge to the fleet
                                    // and opens the Agent Deck on the run it names.
                                    match target {
                                        crate::tui::app::DetailTarget::Entry(index)
                                            if app.entries.get(index).is_some_and(|entry| {
                                                entry.role == EntryRole::Agent
                                            }) =>
                                        {
                                            app.focus_agent = app
                                                .entries
                                                .get(index)
                                                .and_then(|entry| entry.tool_call_id.clone());
                                            open_overlay(
                                                &mut app,
                                                crate::tui::overlays::OverlayKind::Deck,
                                            );
                                        }
                                        _ => {
                                            app.activate_detail_target(target);
                                        }
                                    }
                                } else if let Some(button) = app
                                    .follow_up_rows
                                    .iter()
                                    .find(|(row, _)| *row == mouse.row)
                                    .map(|(_, button)| *button)
                                {
                                    app.activate_follow_up(button);
                                } else {
                                    if let Some(row) =
                                        app.rail_selection_line_at(mouse.column, mouse.row)
                                    {
                                        app.rail_selection_anchor = Some(row);
                                        app.rail_selection = None;
                                        app.reset_selection();
                                    } else {
                                        app.rail_selection_anchor = None;
                                        app.rail_selection = None;
                                        app.reset_selection();
                                    }
                                    if app.rail_selection_anchor.is_none()
                                        && let Some(line) = app.visual_line_at_pointer(mouse.row)
                                    {
                                        app.begin_selection(line);
                                    }
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                app.mouse_row = Some(mouse.row);
                                if app.rail_selection_anchor.is_some() {
                                    let row = mouse.row.saturating_sub(app.rail_selection_origin.1)
                                        as usize;
                                    app.extend_rail_selection(row);
                                } else if let Some(line) = app.visual_line_at_pointer(mouse.row) {
                                    app.extend_selection(line);
                                }
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                if app.rail_selection_anchor.is_some() {
                                    if app.rail_selection.is_some() {
                                        let row =
                                            mouse.row.saturating_sub(app.rail_selection_origin.1)
                                                as usize;
                                        app.extend_rail_selection(row);
                                        if let Some(text) = app.finish_rail_selection() {
                                            copy_selection(&mut app, &text);
                                        }
                                    } else {
                                        app.rail_selection_anchor = None;
                                    }
                                } else if app.selection.is_some() {
                                    if let Some(line) = app.visual_line_at_pointer(mouse.row) {
                                        app.extend_selection(line);
                                    }
                                    if let Some(text) = app.finish_selection() {
                                        copy_selection(&mut app, &text);
                                    }
                                } else {
                                    app.reset_selection();
                                }
                            }
                            // Pointer motion is tracked for one thing only: the
                            // thinking header's expand hint appears while the
                            // pointer rests on it, and nowhere else.
                            MouseEventKind::Moved => app.mouse_row = Some(mouse.row),
                            // Horizontal scroll and non-left clicks have no action.
                            _ => {}
                        }
                    }
                }
                // An open overlay owns the mouse: the wheel scrolls its list
                // and clicks land on its rows, because a gesture that moves
                // the transcript behind a modal is a gesture that lies.
                Event::Mouse(mouse) => {
                    let mut stack = std::mem::take(&mut app.overlay_stack);
                    let action = stack.handle_mouse(mouse, &mut app);
                    app.overlay_stack = stack;
                    match action {
                        Some(crate::tui::overlays::OverlayAction::Close) => {
                            app.overlay_stack.pop();
                        }
                        Some(crate::tui::overlays::OverlayAction::CloseAll) => {
                            while app.overlay_stack.pop().is_some() {}
                        }
                        _ => {}
                    }
                }
                // Windows reports press and release; acting on both would type
                // every character twice. Every other `Event::Key` arm below
                // this one is unreachable, so this must stay the only one.
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    attention = false;
                    // A terminal that drops Shift from Enter makes the two
                    // chords identical; the physical key tells them apart
                    // while the event is the newest thing that happened.
                    let key = restore_shift_enter(key);
                    if let Some(mut picker) = app.cd_picker.take() {
                        match cd_picker_action(&key) {
                            CdPickerAction::Up => {
                                let len = picker.entries.len().max(1);
                                picker.selected = (picker.selected + len - 1) % len;
                                app.cd_picker = Some(picker);
                            }
                            CdPickerAction::Down => {
                                let len = picker.entries.len().max(1);
                                picker.selected = (picker.selected + 1) % len;
                                app.cd_picker = Some(picker);
                            }
                            CdPickerAction::Open => {
                                if let Some(path) = picker.entries.get(picker.selected) {
                                    let raw = path.to_string_lossy().into_owned();
                                    begin_cd(&mut app, ctx, &store, &session, &raw);
                                }
                            }
                            // Reset is the card's button back to the folder
                            // the terminal opened in. It takes the ordinary
                            // `/cd` commit, so the trust checks and the saved
                            // working directory stay one behaviour, not two.
                            CdPickerAction::Reset => {
                                let launch = app.launch_root.clone();
                                if launch.as_os_str().is_empty() {
                                    app.push(
                                        EntryRole::Info,
                                        "no launch folder recorded — start memnoth from the folder you want to return to, or use /cd <path>",
                                    );
                                } else {
                                    let raw = launch.to_string_lossy().into_owned();
                                    begin_cd(&mut app, ctx, &store, &session, &raw);
                                }
                            }
                            CdPickerAction::Cancel => {
                                app.push(EntryRole::Info, "stay here · nothing was changed");
                            }
                            CdPickerAction::Keep => app.cd_picker = Some(picker),
                        }
                    } else if let Some(pending) = app.pending_cd.take() {
                        // An untrusted `/cd` waits for one explicit key. Any
                        // other key leaves the decision standing, so a stray
                        // character can never move the session.
                        match pending_cd_action(&key) {
                            PendingCdAction::Trust => finish_cd(
                                &mut app,
                                ctx,
                                &store,
                                &session,
                                &pending.raw,
                                crate::cd::MoveMode::Trusted,
                            ),
                            PendingCdAction::Restricted => finish_cd(
                                &mut app,
                                ctx,
                                &store,
                                &session,
                                &pending.raw,
                                crate::cd::MoveMode::Restricted,
                            ),
                            PendingCdAction::Cancel => {
                                clear_pending_preview();
                                app.push(EntryRole::Info, "stay here · nothing was changed");
                            }
                            PendingCdAction::Keep => app.pending_cd = Some(pending),
                        }
                    } else if let Some(pending) = app.pending_consent.take() {
                        // The parked verb is the verb that runs. A key that is
                        // not an answer (Enter included) leaves the question
                        // standing rather than quietly discarding it.
                        match decision_answer(&key) {
                            Some(true) => {
                                run_verb(&mut app, ctx, &pending.line, pending.verb);
                            }
                            Some(false) => {
                                app.push(EntryRole::Info, "cancelled · nothing was changed");
                            }
                            None => app.pending_consent = Some(pending),
                        }
                    } else if let Some(pending) = app.pending_shell.take() {
                        // Three outcomes, not two: a key that is not an answer
                        // must leave the question standing. Only y/n/esc
                        // decide (Enter never does), and the command that was
                        // parked is the command that runs — it is not looked
                        // up a second time.
                        match decision_answer(&key) {
                            Some(true) => {
                                // The box keeps its promise: `background` decides
                                // whether this lands in the transcript or on the
                                // rail, and the command is the parked one.
                                if pending.background {
                                    start_job(&mut app, ctx, &pending.command);
                                } else {
                                    execute_shell_command(&mut app, ctx, &pending.command);
                                }
                                app.push(
                                    EntryRole::Info,
                                    format!("approved · {}", pending.command),
                                );
                            }
                            Some(false) => {
                                app.push(
                                    EntryRole::Info,
                                    format!("declined · {} was not run", pending.command),
                                );
                            }
                            None => app.pending_shell = Some(pending),
                        }
                    } else if let Some(pending) = approval.take() {
                        // Every answer goes through `decision_answer`, where
                        // Enter is not one and Ctrl-C declines: a pending
                        // approval is a question, and Ctrl-C answers it
                        // before it is ever a quit (see the ladder).
                        let decision = decision_answer(&key);
                        match decision {
                            Some(answer) => {
                                let _ = pending.reply.send(answer);
                                app.push(
                                    EntryRole::Info,
                                    format!(
                                        "{} · {}",
                                        if answer { "approved" } else { "declined" },
                                        pending.title
                                    ),
                                );
                                app.approval = None;
                            }
                            None => approval = Some(pending),
                        }
                    } else {
                        // First let overlays handle the key. The stack is moved
                        // out for the call so the overlay can borrow the app it
                        // is acting on; modals are single-threaded by design.
                        // Ctrl-C is peeled here, before the stack sees it: an
                        // open overlay consumes every key it is offered, so
                        // the ladder in `handle_key` could never run under
                        // one. See `dispatch_key_to_overlay_stack`.
                        let mut stack = std::mem::take(&mut app.overlay_stack);
                        let action = dispatch_key_to_overlay_stack(&mut stack, key, &mut app);
                        // A surface that acts hands over the line instead of
                        // running it: it lands in the composer, editable, and
                        // the key that asked is done.
                        let draft = stack.take_prompt();
                        app.overlay_stack = stack;
                        if let Some(draft) = draft {
                            app.draft(draft);
                        }
                        // No overlay was open: the session gets the key. When
                        // one is open it owns every key, so nothing it ignores
                        // can leak into the prompt behind it.
                        match action {
                            // A paste arrives here as a stream of key events on
                            // Windows. It gets first refusal so its newline is
                            // inserted as text; everything else is a keystroke.
                            None => {
                                let pasted = paste_burst_edit(
                                    &mut app,
                                    &mut paste,
                                    key,
                                    Instant::now(),
                                    cfg!(windows),
                                );
                                if !pasted {
                                    handle_key(&mut app, key, &ctx.root);
                                }
                            }
                            Some(crate::tui::overlays::OverlayAction::Close) => {
                                app.overlay_stack.pop();
                            }
                            Some(crate::tui::overlays::OverlayAction::CloseAll) => {
                                while app.overlay_stack.pop().is_some() {}
                            }
                            Some(crate::tui::overlays::OverlayAction::Push(kind)) => {
                                open_overlay(&mut app, kind);
                            }
                            Some(crate::tui::overlays::OverlayAction::Replace(kind)) => {
                                app.overlay_stack.pop();
                                open_overlay(&mut app, kind);
                            }
                            Some(crate::tui::overlays::OverlayAction::None) => {}
                        }
                    }
                }
                // Key releases, repeats and any future key event kind: no
                // command. This arm must come after the `Press` arm, never
                // before it, or nothing above is ever reached.
                Event::Key(_) => {}
            }
        }
        // The paste's keys have stopped: the newline the clipboard ended with
        // is not part of the text the person meant to keep.
        paste.settle(&mut app, Instant::now());
        // A cancel requested from the keyboard is honoured here, where the
        // in-flight receiver lives. Dropping it discards the answer instead of
        // letting a turn the person abandoned land in the transcript later.
        if app.cancel_turn {
            force_next_draw = true;
            app.cancel_turn = false;
            if discard_turn(
                &mut app,
                &mut busy,
                &mut approval,
                "turn cancelled — its answer will be discarded",
            ) {
                refresh(ctx, &mut app, &session);
            }
        }

        if app.pending_submit {
            force_next_draw = true;
            handle_submit(
                &mut app,
                ctx,
                &store,
                &mut session,
                &mut busy,
                &mut approval,
            );
        }

        // A screen may ask for a different conversation — `/new`, or a row in
        // the sessions picker — but it may not open one: the file is recorded
        // here, by this loop, and a second writer is how a transcript forks.
        // Taken before the draw so the next frame is already the new session,
        // and never while a turn is in flight: the answer would land in a
        // conversation nobody is looking at.
        // `/rewind`'s `f`: the fork is written here, where the session is, and
        // opened by the switch just below in this same pass. Its note is shown
        // after the switch, which clears the screen.
        let mut fork_note = None;
        if let Some(picked) = app.pending_fork.take() {
            force_next_draw = true;
            if busy.is_some() {
                app.push(
                    EntryRole::Info,
                    "a turn is still running \u{2014} cancel it, then fork".to_string(),
                );
            } else {
                fork_note = fork_at(&mut app, &store, &session, &picked);
            }
        }
        if let Some(switch) = app.pending_session.take() {
            force_next_draw = true;
            if busy.is_some() {
                app.push(
                    EntryRole::Info,
                    "this turn is still recording into the session \u{2014} cancel it, then switch"
                        .to_string(),
                );
                // The prompt waited for a switch that did not happen; firing it
                // now would file it into the conversation the person left.
                app.pending_prompt = None;
            } else {
                match switch_session(ctx, &mut app, &store, &mut session, switch) {
                    Ok(()) => {
                        // A question typed on the brief waited for the fresh
                        // conversation this switch just created.
                        if let Some(prompt) = app.pending_prompt.take() {
                            app.input = prompt;
                            busy = submit(&mut app, ctx, &store, &mut session);
                        }
                    }
                    Err(error) => {
                        app.pending_prompt = None;
                        app.push(EntryRole::Error, format!("{error:#}"));
                    }
                }
            }
        }
        if let Some(note) = fork_note {
            app.push(EntryRole::Info, note);
        }
    }

    // The row's `ended_at` is what rolls the session into the usage charts, so
    // the close is reported before the screen is torn down. `settle` has already
    // written the session file; this only tells the plane about it.
    crate::report::finished(ctx, &app.name, &session);
    // The close is queued, and the process is about to end: the worker is a
    // detached thread, so without waiting here the one report that makes the
    // plane roll this session into usage is killed with the process and the row
    // stays `running`. Bounded, so an unreachable plane delays exit by at most
    // five seconds and never more.
    crate::report::flush(std::time::Duration::from_secs(5));

    drop(terminal);
    drop(guard);
    Ok(())
}

/// Re-read what the frame shows after work has happened: a `/kg index` or a
/// `/vault init` must be visible on the startup screen the next time it is
/// shown, not only in the header.
fn refresh(ctx: &AppContext, app: &mut App, session: &Session) {
    // A fresh graph read walks the workspace; doing it on every refresh put
    // that walk on the frame after every submit. Reuse the last landed
    // status for the brief now and keep one read in flight off-thread —
    // its landing refreshes the row (and starts an index when due).
    if app.graph_status_rx.is_none() {
        spawn_graph_status(ctx, app);
    }
    let graph = app.graph_status.clone().unwrap_or_default();
    refresh_with_graph(ctx, app, session, &graph);
}

/// Provider settings resolved once per distinct config. Resolution walks
/// the credential store (keyring first), and the brief rebuild after every
/// command used to pay that walk per rebuild.
fn cached_settings(app: &mut App) -> Result<provider::Settings, String> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    format!("{:?}", app.config).hash(&mut hasher);
    let key = hasher.finish();
    if let Some((cached_key, settings)) = &app.settings_cache
        && *cached_key == key
    {
        return settings.clone();
    }
    let settings = provider::Settings::load(&app.config).map_err(|error| error.to_string());
    app.settings_cache = Some((key, settings.clone()));
    settings
}

/// Read the graph status for a freshly entered root on a worker thread.
///
/// The caller has already retargeted the brief with a neutral row; when the
/// answer lands, the loop drain refreshes with the real graph facts and
/// starts a background index when the new root's graph is missing or
/// behind — the same split launch uses after its first frame.
fn spawn_graph_status(ctx: &AppContext, app: &mut App) {
    let (tx, rx) = std::sync::mpsc::channel();
    app.graph_status_rx = Some(rx);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(graph_state(&ctx));
    });
}

/// The same refresh with the graph status already resolved. `finish_launch`
/// uses the one graph read it took for the first real brief, so an interactive
/// launch never opens the graph database twice before it is interactive.
fn refresh_with_graph(ctx: &AppContext, app: &mut App, session: &Session, graph: &GraphStatus) {
    // Read from the app, not from parameters captured when the screen opened:
    // `/new` and the sessions picker change which conversation this is, and a
    // brief that kept naming the old one would be describing a file nobody is
    // recording any more.
    let name = app.name.clone();
    let update_available = app
        .home
        .as_ref()
        .and_then(|home| home.update_available.clone());
    let settings = cached_settings(app);
    app.graph_status = Some(graph.clone());
    app.home = Some(home(
        ctx,
        &name,
        graph,
        session,
        false,
        &app.remote_team,
        &settings,
    ));
    if let Some(latest) = update_available
        && let Some(home) = &mut app.home
    {
        home.update_available = Some(latest);
    }
    app.graph_attention = graph.attention.clone();
    // Rate-limited inside: a rebuild after every command must not become a
    // request after every command.
    fetch_team_updates(ctx, app);
    app.home_reset_cursor();
    app.context = context_pane(ctx, session);
    refresh_provider_status(app, session, Some(&settings));
}

/// A failed background index must not look like a fresh graph.
///
/// The row turns yellow, names the manual verb, and the step comes back so the
/// fix is one key away. The error text stays out of the fact: it is a path or
/// a lock, and the row has one line.
fn graph_index_failed(app: &mut App, _error: &str) {
    if let Some(home) = &mut app.home {
        if let Some(fact) = home.facts.iter_mut().find(|fact| fact.label == "graph") {
            fact.value = "index failed — /kg index".to_string();
            fact.state = crate::tui::app::HomeState::Missing;
        }
        if !home.steps.iter().any(|step| step.command == "/kg index") {
            home.steps.insert(
                0,
                crate::tui::app::Step {
                    command: "/kg index".to_string(),
                    description: "retry the graph index".to_string(),
                    runnable: true,
                },
            );
        }
    }
    app.notify("graph index failed — /kg index", Duration::from_secs(4));
}

/// Load the model the next turn will use and initialize its context meter.
/// Called at startup and after state-changing actions, before the next draw.
fn refresh_provider_status(
    app: &mut App,
    session: &Session,
    settings: Option<&Result<provider::Settings, String>>,
) {
    app.context_window_used = None;
    // The label beside the prompt: the model the next turn will actually use,
    // including the case where it cannot run because no key is configured.
    // `app.config`, not `ctx.config`: the /models and /connect screens write the
    // app's copy and save it. Reading the startup snapshot here made the header
    // keep naming the old model after a successful switch.
    // A snapshot from the caller is used as-is so the brief and the composer
    // never walk the credential store twice on one refresh.
    let owned = settings
        .is_none()
        .then(|| provider::Settings::load(&app.config).map_err(|error| error.to_string()));
    let settings = settings.or(owned.as_ref()).expect("provider settings");
    app.model = match settings {
        Ok(settings) if settings.ready() => {
            schedule_context_discovery(app, settings, true);
            app.reasoning_effort = settings.reasoning_effort.clone();
            restore_context_usage(app, session, settings);
            settings.model.clone()
        }
        Ok(settings) => {
            // Local catalogue metadata is still useful, but a machine with no
            // key must not make a provider request just to draw the composer.
            schedule_context_discovery(app, settings, false);
            restore_context_usage(app, session, settings);
            app.reasoning_effort = settings.reasoning_effort.clone();
            format!("{} · no key", settings.model)
        }
        Err(_) => {
            app.reasoning_effort = None;
            app.context_window_size = None;
            app.context_window_source = None;
            app.context_model.clear();
            app.context_provider.clear();
            app.context_window_override_active = false;
            (!session.model.trim().is_empty())
                .then(|| session.model.clone())
                .or_else(|| std::env::var("MEMNOTH_MODEL").ok())
                .or_else(|| {
                    app.config
                        .provider
                        .as_ref()
                        .and_then(|provider| provider.model.clone())
                })
                .unwrap_or_else(|| {
                    let kind = app
                        .config
                        .provider
                        .as_ref()
                        .and_then(|provider| provider.kind.as_deref())
                        .and_then(|kind| provider::Kind::parse(kind).ok())
                        .unwrap_or(provider::Kind::Anthropic);
                    kind.default_model().to_string()
                })
        }
    };
}

fn restore_context_usage(app: &mut App, session: &Session, settings: &provider::Settings) {
    if settings.model != session.model {
        return;
    }
    let active_provider = settings
        .provider_name
        .as_deref()
        .unwrap_or_else(|| settings.kind.name());
    app.context_window_used = session.receipts.last().and_then(|receipt| {
        (receipt.context_window_model.as_deref() == Some(settings.model.as_str())
            && receipt
                .context_window_provider
                .as_deref()
                .is_some_and(|provider| provider.eq_ignore_ascii_case(active_provider)))
        .then_some(receipt.context_window_used)
        .flatten()
    });
    if let Some((id, used)) = &app.context_compaction_used
        && id == &session.id
    {
        app.context_window_used = Some(*used);
    }
}

/// Discover live model metadata without delaying the first TUI frame. A
/// provider list may publish an exact context limit that the compiled model
/// catalogue does not know.
fn schedule_context_discovery(app: &mut App, settings: &provider::Settings, allow_network: bool) {
    app.context_model = settings.model.clone();
    app.context_provider = settings
        .provider_name
        .clone()
        .unwrap_or_else(|| settings.kind.name().to_string());
    app.context_window_override_active = settings.context_window_override.is_some();
    app.context_window_size = settings.known_context_window().map(|size| size as u64);
    app.context_window_source = if app.context_window_override_active {
        Some("user configured override".to_string())
    } else if app
        .context_window_cache
        .contains_key(&context_cache_key(&app.context_provider, &settings.model))
    {
        Some("provider model catalog".to_string())
    } else if memnoth_provider_registry::context_window_for(&settings.model).is_some() {
        Some("built-in model catalog".to_string())
    } else {
        None
    };

    let cache_key = context_cache_key(&app.context_provider, &settings.model);
    if !app.context_window_override_active
        && let Some(window) = app.context_window_cache.get(&cache_key)
    {
        app.context_window_size = Some(*window);
    }
    if !allow_network {
        return;
    }
    let discovery_key = format!(
        "{}|{}",
        app.context_provider.to_ascii_lowercase(),
        settings.base_url
    );
    if app.context_discovery_key.as_deref() == Some(&discovery_key) {
        return;
    }
    app.context_discovery_key = Some(discovery_key);

    let provider_name = app.context_provider.clone();
    app.request_models(
        provider_name,
        settings.kind,
        settings.base_url.clone(),
        settings.api_key.clone(),
    );
}

/// A live provider value outranks the built-in catalogue, while an explicit
/// per-model user override always wins.
fn apply_context_metadata(app: &mut App, result: &crate::tui::app::ModelsLoaded) {
    if result.error.is_some() {
        return;
    }
    for model in &result.models {
        if let Some(window) = model.context_window {
            let key = context_cache_key(&result.provider, &model.id);
            app.context_window_cache
                .insert(key.clone(), u64::from(window));
            if app.context_discovery_key.is_some()
                && app.context_model.eq_ignore_ascii_case(&model.id)
                && app.context_provider.eq_ignore_ascii_case(&result.provider)
            {
                app.context_window_source = Some("provider model catalog".to_string());
            }
        }
    }
    if app.context_window_override_active
        || !app.context_provider.eq_ignore_ascii_case(&result.provider)
    {
        return;
    }
    if let Some(window) = app.context_window_cache.get(&context_cache_key(
        &app.context_provider,
        &app.context_model,
    )) {
        app.context_window_size = Some(*window);
    }
}

fn context_cache_key(provider: &str, model: &str) -> String {
    // Gateways may expose one catalog id for both paid and free routing
    // variants, while the selected request id carries a `:free` suffix.
    // Context capacity belongs to the underlying model, so both spellings
    // share the same metadata cache entry.
    let model = model
        .rsplit_once(':')
        .filter(|(_, variant)| variant.eq_ignore_ascii_case("free"))
        .map(|(base, _)| base)
        .unwrap_or(model);
    format!(
        "{}|{}",
        provider.to_ascii_lowercase(),
        model.to_ascii_lowercase()
    )
}

/// Name the window after the session, the turn state, or the finished turn.
/// Control characters are stripped: a session title is user text.
fn set_terminal_title(title: &str) {
    let clean: String = title
        .chars()
        .filter(|ch| !ch.is_control())
        .take(120)
        .collect();
    let mut out = io::stdout();
    let _ = write!(out, "\x1b]0;{clean}\x07");
    let _ = out.flush();
}

/// One audible mark for work that finished while the window was out of focus.
/// Never called on a guess: focus reporting must have said the terminal lost
/// focus, or the bell would interrupt someone already reading the answer.
fn ring_terminal_bell() {
    let mut out = io::stdout();
    let _ = out.write_all(b"\x07");
    let _ = out.flush();
}

/// Leave raw mode and the alternate screen, on every path.
struct RestoreTerminal {
    output_code_page: Option<u32>,
}

impl Drop for RestoreTerminal {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let mut out = io::stdout();
        set_terminal_title("memnoth");
        let _ = execute!(
            out,
            PopKeyboardEnhancementFlags,
            DisableFocusChange,
            DisableMouseCapture,
            DisableBracketedPaste,
            LeaveAlternateScreen,
            Show
        );
        let _ = out.flush();
        restore_console_output_code_page(self.output_code_page);
    }
}

#[cfg(windows)]
fn enable_utf8_console_output() -> Option<u32> {
    use windows_sys::Win32::System::Console::{GetConsoleOutputCP, SetConsoleOutputCP};
    // SAFETY: These Win32 calls only read and update the current console's
    // output encoding. The previous value is restored when the TUI exits.
    unsafe {
        let previous = GetConsoleOutputCP();
        if previous == 0 || previous == 65001 || SetConsoleOutputCP(65001) == 0 {
            None
        } else {
            Some(previous)
        }
    }
}

#[cfg(not(windows))]
fn enable_utf8_console_output() -> Option<u32> {
    None
}

#[cfg(windows)]
fn restore_console_output_code_page(previous: Option<u32>) {
    if let Some(previous) = previous {
        use windows_sys::Win32::System::Console::SetConsoleOutputCP;
        // SAFETY: `previous` came from GetConsoleOutputCP in this process.
        unsafe {
            SetConsoleOutputCP(previous);
        }
    }
}

#[cfg(not(windows))]
fn restore_console_output_code_page(_: Option<u32>) {}

/// Whether this key means "add a line" rather than "send the line".
///
/// Windows terminals have no Shift flag to attach to `Enter`, so the chord
/// reaches the process in one of three shapes, all of which mean the same
/// edit:
///
/// * `Enter` with SHIFT, when the terminal (or the physical-key sample in
///   [`restore_shift_enter`]) supplies the modifier.
/// * `Enter` with CONTROL, which is how ConPTY hands back the literal `\n` a
///   Windows Terminal profile sends when the chord is rebound with `sendInput`.
///   Without this arm that shape fell into the sending branch.
/// * A literal newline character, on platforms whose input parser delivers
///   text instead of a key code.
///
/// `Alt+Enter` is the steer chord only while a turn is running; idle, a
/// terminal may encode the newline that way too, so it adds a line there and
/// keeps its steering meaning while busy.
fn newline_chord(key: &KeyEvent, busy: bool) -> bool {
    match key.code {
        KeyCode::Char('\n' | '\r') => true,
        KeyCode::Enter => {
            key.modifiers
                .intersects(KeyModifiers::SHIFT | KeyModifiers::CONTROL)
                || (key.modifiers.contains(KeyModifiers::ALT) && !busy)
        }
        _ => false,
    }
}

/// Put Shift back on an `Enter` that lost it on the way in.
///
/// `Enter` is the one key Windows terminals encode without its modifier:
/// Windows Terminal writes a bare carriage return to ConPTY, so `Shift+Enter`
/// and `Enter` arrive identical and the composer sent the message instead of
/// adding a line. The physical key is still measurable at the moment the event
/// is read, so an unmodified `Enter` with Shift held is the newline the person
/// asked for. A chord the terminal did report is never second-guessed, and
/// Alt+Enter stays its own key (steering a running turn).
#[cfg(windows)]
fn restore_shift_enter(key: KeyEvent) -> KeyEvent {
    if key.code != KeyCode::Enter || !key.modifiers.is_empty() {
        return key;
    }
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
    // SAFETY: `GetAsyncKeyState` reads global key state. It takes no pointer and
    // borrows nothing, so there is no lifetime to get wrong. The sign bit is
    // set while the key is down.
    let shift_down = unsafe { GetAsyncKeyState(VK_SHIFT as i32) } < 0;
    enter_with_physical_shift(key, shift_down)
}

#[cfg(not(windows))]
fn restore_shift_enter(key: KeyEvent) -> KeyEvent {
    key
}

/// The decision [`restore_shift_enter`] makes, separated from the platform
/// call so the rule is testable on every host.
#[cfg(any(windows, test))]
fn enter_with_physical_shift(key: KeyEvent, shift_down: bool) -> KeyEvent {
    if key.code != KeyCode::Enter || !key.modifiers.is_empty() || !shift_down {
        return key;
    }
    let mut key = key;
    key.modifiers |= KeyModifiers::SHIFT;
    key
}

/// How close two keys must be to be part of one paste.
///
/// A person types at roughly 100 ms per key or slower even when going fast;
/// a terminal replaying a clipboard delivers the whole run with no gap worth
/// measuring. The gap is wide enough to survive a slow frame between two
/// pasted characters and still narrow enough that typing is never mistaken
/// for a paste.
const PASTE_BURST_GAP: Duration = Duration::from_millis(60);

/// Recognises a clipboard paste that arrives as key events.
///
/// Unix terminals report a paste as one [`Event::Paste`] because the TUI asks
/// for bracketed paste. Windows does not: `crossterm` reads the console's input
/// records there, and a paste is a fast run of `Char` events whose final newline
/// is an ordinary `Enter`. That `Enter` used to send the message before the
/// person could read it, which is the one thing a paste must never do.
///
/// So the pace decides: three or more keys inside [`PASTE_BURST_GAP`] of each
/// other are a paste, and the newline they carry is inserted at the cursor. The
/// clipboard's trailing newline is dropped once the run ends, the same way
/// [`App::insert_paste`] drops it, so a pasted line lands as a line and not as
/// a line plus a blank one.
#[derive(Default)]
struct PasteBurst {
    last: Option<Instant>,
    /// Consecutive keys closer together than [`PASTE_BURST_GAP`].
    run: u32,
    /// Newlines inserted at the end of the run, dropped when it stops.
    newlines: usize,
}

impl PasteBurst {
    /// Record a key and report whether it continued a fast run.
    fn observe(&mut self, now: Instant) -> bool {
        let fast = self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < PASTE_BURST_GAP);
        self.last = Some(now);
        self.run = if fast { self.run.saturating_add(1) } else { 1 };
        fast
    }

    /// Drop the newlines a finished paste ended with.
    ///
    /// Only newlines still at the very end of the line go: text pasted after
    /// them, or a newline the person typed later, is untouched because the
    /// count is cleared by every key that is not part of the run.
    fn trim(&mut self, app: &mut App) {
        for _ in 0..self.newlines {
            if app.cursor == app.input.chars().count() && app.input.ends_with('\n') {
                app.backspace();
            }
        }
        self.newlines = 0;
    }

    /// Drop that newline as soon as the run has clearly stopped.
    ///
    /// Waiting for the next key would leave a blank line in the composer for
    /// as long as the person reads it, so the idle loop settles the paste
    /// itself. The counter keeps this a no-op for ordinary typing.
    fn settle(&mut self, app: &mut App, now: Instant) {
        if self.newlines == 0 {
            return;
        }
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) >= PASTE_BURST_GAP)
        {
            self.trim(app);
        }
    }
}

/// Handle one key that may be part of a paste. Returns true when it was that.
///
/// Only newlines are claimed: every other key is dispatched exactly as typed
/// input always was, so a paste cannot change what a shortcut means. The
/// `Enter` that sends a message is claimed only when a real run precedes it —
/// a human reaching for `Enter` after a word has paused long enough that the
/// run is shorter.
///
/// `paste_arrives_as_keys` is the platform fact: Windows hands a clipboard over
/// as key events, so the pace decides, while a terminal with bracketed paste
/// reports it as one event and the detector stays inert. Keeping that as a
/// parameter lets the rule be exercised on every host.
fn paste_burst_edit(
    app: &mut App,
    burst: &mut PasteBurst,
    key: KeyEvent,
    now: Instant,
    paste_arrives_as_keys: bool,
) -> bool {
    if !paste_arrives_as_keys {
        return false;
    }
    if !burst.observe(now) {
        burst.trim(app);
        return false;
    }
    let newline = match key.code {
        // A pasted CR/LF is never a keystroke: `Enter` always arrives as
        // `KeyCode::Enter`, so a literal newline character is text.
        KeyCode::Char('\r' | '\n') => true,
        KeyCode::Enter if key.modifiers.is_empty() => burst.run >= 3,
        _ => false,
    };
    if !newline {
        burst.newlines = 0;
        return false;
    }
    app.insert_char('\n');
    app.sync_slash();
    burst.newlines += 1;
    true
}

/// Switch the shell surface and name its focus owner in one place, so the
/// hardcoded-looking ctrl+digit path and a `/keymap`-bound chord cannot
/// disagree about what a switch does.
fn activate_surface(app: &mut App, surface: crate::tui::surface::Surface) {
    app.surface = surface;
    app.surface_focus = match surface {
        crate::tui::surface::Surface::Chat => crate::tui::surface::FocusOwner::Chat,
        crate::tui::surface::Surface::Review => crate::tui::surface::FocusOwner::Review,
        crate::tui::surface::Surface::Agents => crate::tui::surface::FocusOwner::Agents,
        crate::tui::surface::Surface::Memory => crate::tui::surface::FocusOwner::Memory,
        crate::tui::surface::Surface::Context => crate::tui::surface::FocusOwner::Context,
        crate::tui::surface::Surface::Tasks => crate::tui::surface::FocusOwner::Tasks,
        crate::tui::surface::Surface::Sessions => crate::tui::surface::FocusOwner::Sessions,
        crate::tui::surface::Surface::Brief => crate::tui::surface::FocusOwner::Chat,
    };
    app.focus_owner = app.surface_focus.label().to_string();
}

/// The keymap table's turn at a key, before any hardcoded arm.
///
/// Only `surface:` and `open:` actions are claimed here — the table's other
/// rows (`enter`, `x`, …) name vocabulary owned by the arms below, and a
/// lookup that misses them must fall through untouched. This is what makes
/// `/keymap set alt+d=surface: review` do something instead of persisting a
/// no-op: the bound chord switches the surface on the next press. Ctrl+4's
/// one meaning lives here too (Memory surface + the vault browser), with no
/// busy/idle split.
fn handle_keymap_action(app: &mut App, key: &KeyEvent) -> bool {
    let Some(binding) = app.surface_keymap.lookup_event(key) else {
        return false;
    };
    let action = binding.action.clone();
    if let Some(surface) = crate::tui::keymap::surface_for_action(&action) {
        let memory = surface == crate::tui::surface::Surface::Memory;
        activate_surface(app, surface);
        if memory {
            open_overlay(app, crate::tui::overlays::OverlayKind::Vault);
        }
        return true;
    }
    if let Some(kind) = crate::tui::keymap::open_kind_for_action(&action) {
        open_overlay(app, kind);
        return true;
    }
    false
}

/// (Re)load `app.surface_keymap` from `$MEMNOTH_HOME/keymap.toml`: the file
/// when one was saved, the built-in table when none exists (after a reset).
/// A file that does not parse leaves the current table alone rather than
/// failing a launch over a keybinding.
fn reload_keymap(app: &mut App) {
    let Some(home) = app.ctx.as_ref().map(|ctx| ctx.home.clone()) else {
        return;
    };
    let path = home.join("keymap.toml");
    if !path.is_file() {
        app.surface_keymap = crate::tui::keymap::Keymap::new();
        return;
    }
    if let Ok(text) = std::fs::read_to_string(&path)
        && let Ok(table) = crate::tui::keymap::persist::from_string(&text)
    {
        app.surface_keymap = table;
    }
}

/// Whether a key event is the Ctrl-C chord, in either case a terminal may
/// report it: Ctrl+Shift+C arrives as `C` with the CONTROL bit still set,
/// and a ladder that only recognises lowercase would disarm on that press
/// and then match nothing.
fn is_ctrl_c(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C'))
}

/// Offer one key to the overlay stack, with the Ctrl-C peel the run loop
/// owes it.
///
/// An open overlay consumes every key — one it ignores returns
/// `OverlayAction::None`, which the loop treats as handled — so a Ctrl-C
/// offered down the stack never reached the ladder in [`handle_key`], and
/// the universal exit key did nothing in most modals. Ctrl-C therefore
/// never reaches the overlay as itself:
///
/// * the question card gets an Esc instead. Its reply channel must receive
///   the answers — unanswered ones as skipped — which only its own dismiss
///   path sends; a blind pop would drop the sender with nothing said. Esc
///   is also its peel: it leaves a half-typed custom answer first, then
///   dismisses the card.
/// * every other overlay is closed (`OverlayAction::Close`, so the loop
///   pops it and `hide()` runs its teardown — the theme picker's restore
///   included). Offering the key first would let an overlay that ignores
///   it swallow it, or one that claimed it for an inside action stay open.
///
/// Peeling a layer is not arming the quit, so the arm is cleared either
/// way: the next Ctrl-C moves to the next rung down (busy cancel, slash
/// list, draft, arm) instead of quitting over whatever is still standing.
fn dispatch_key_to_overlay_stack(
    stack: &mut crate::tui::overlays::OverlayStack,
    key: KeyEvent,
    app: &mut App,
) -> Option<crate::tui::overlays::OverlayAction> {
    if is_ctrl_c(&key) && stack.has_overlay() {
        app.ctrl_c_armed = false;
        if stack.top_is(crate::tui::overlays::OverlayKind::Questions) {
            let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
            return stack.handle_key(esc, app);
        }
        return Some(crate::tui::overlays::OverlayAction::Close);
    }
    stack.handle_key(key, app)
}

fn handle_key(app: &mut App, key: KeyEvent, workspace_root: &Path) {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    // The second ctrl-c only quits when it follows the first without
    // another key between them, so the disarm is the first thing here —
    // above every early return below. A key claimed by the table, the
    // mode cycle, the brief, the rail or the graph-fix chord is still
    // another key between the two presses, and a stale arm must never
    // turn a later press into a quit. Ctrl-D shares the arm (it sets it
    // while busy, below), so it does not disarm on its way in either.
    let is_ctrl_d = ctrl && matches!(key.code, KeyCode::Char('d'));
    if !is_ctrl_c(&key) && !is_ctrl_d {
        app.ctrl_c_armed = false;
    }

    // The table first: a `/keymap` binding for a surface or an overlay must
    // win over the arms below, which no longer hardcode ctrl+1..8 or
    // alt+a/alt+t — the built-in rows in `keymap.rs` are those bindings now,
    // and unsetting one in the file really unbinds it.
    if handle_keymap_action(app, &key) {
        return;
    }

    // One key, one list. `Shift+Tab` walks every mode — ask, plan, build,
    // debug, review — on the chord Claude Code and Cursor already put in
    // everyone's fingers, so there is nothing new to learn to reach all five.
    // It works while a turn is running too: the change is for the next prompt,
    // never for the turn already in flight, and the transcript says so.
    if key.code == KeyCode::BackTab && !ctrl && !app.overlay_stack.has_overlay() {
        app.set_mode(app.mode.cycle());
        if app.busy {
            app.push(
                EntryRole::Info,
                format!(
                    "mode set to {} · applies from the next prompt",
                    app.mode.heading()
                ),
            );
        }
        return;
    }
    // Ctrl+4 needs no arm here: its built-in row (`surface: memory`) is
    // claimed by `handle_keymap_action` above, which switches to the Memory
    // surface and opens the vault browser — busy or idle, one meaning.
    // Autonomy is a trust setting, not a per-message decision, so it does not
    // get to share the famous key. It keeps a quiet chord, and is otherwise
    // learned where it matters: the approval dialog's "always allow".
    if ctrl && key.code == KeyCode::Char('.') && !app.busy && !app.overlay_stack.has_overlay() {
        app.set_autonomy(app.autonomy.cycle());
        return;
    }

    // Multiline editing has priority over surface shortcuts: without this,
    // the home and task panes can consume Enter before the composer sees it.
    if newline_chord(&key, app.busy) {
        app.insert_char('\n');
        app.sync_slash();
        return;
    }

    // Follow-up buttons under the newest answer own a few keys, but only in
    // the least invasive state: the composer is empty, no completion list or
    // picker is open, nothing is busy and no prompt/approval is waiting. In
    // every other state these keys mean what they always meant — typing 1 in
    // a draft is a character, and Tab still completes a path first.
    //
    // Number keys 1–9 choose a button by position. A clarification option is a
    // complete answer, so choosing it sends the line; a derived suggestion only
    // fills an editable draft and waits for the person's Enter. Up/Down walk
    // the buttons when the transcript is focused, and Enter activates the
    // focused one. Tab is deliberately NOT used here — path completion and
    // pane navigation keep it.
    if app.follow_ups_visible()
        && app.active_pane == 0
        && !key.modifiers.contains(KeyModifiers::ALT)
    {
        match key.code {
            KeyCode::Char(ch) if ('1'..='9').contains(&ch) && !ctrl => {
                let index = ch.to_digit(10).unwrap_or(1) as usize - 1;
                if app.activate_follow_up(index) {
                    return;
                }
            }
            KeyCode::Down => {
                app.focus_follow_up_relative(1);
                return;
            }
            KeyCode::Up => {
                app.focus_follow_up_relative(-1);
                return;
            }
            KeyCode::Enter => {
                if let Some(index) = app.follow_up_focus
                    && app.activate_follow_up(index)
                {
                    return;
                }
            }
            _ => {}
        }
    }

    // Down on an empty composer is the global live-work switcher, including
    // the first-run brief (where `home_showing()` remains true until the first
    // turn). The home brief keeps its numbered quick picks below.
    if key.code == KeyCode::Down
        && app.input.is_empty()
        && !app.slash.is_open()
        && app.active_pane == 0
    {
        open_overlay(app, crate::tui::overlays::OverlayKind::Activity);
        return;
    }

    // The brief owns four keys while the prompt is empty: its `next` rows are
    // selectable by Up and the numbered quick picks. Down opens the activity
    // switcher above; the brief's footer names both ways to act.
    if app.home_showing() && app.input.is_empty() && !app.slash.is_open() {
        match key.code {
            KeyCode::Up => {
                app.home_move(-1);
                return;
            }
            // Nine, not three: the brief can list a setup step per missing
            // surface plus `/search`, and a row numbered above the accepted
            // range is an action the screen advertises and cannot run.
            KeyCode::Char(ch @ '1'..='9') if !ctrl => {
                app.home_jump(ch.to_digit(10).unwrap_or(0) as usize);
                return;
            }
            // `enter` runs the selected row: the command goes into the prompt and
            // is submitted by the same path a typed line takes, so the transcript
            // shows exactly what was run.
            KeyCode::Enter if !key.modifiers.contains(KeyModifiers::SHIFT) => {
                if let Some(command) = app.home_command() {
                    app.input = command;
                    app.cursor = app.input.chars().count();
                    app.pending_submit = true;
                }
                return;
            }
            // `tab` puts the row in the prompt and stops there, leaving a space for
            // the argument. It never runs: no key means two things in one surface.
            KeyCode::Tab => {
                if let Some(draft) = app.home_draft() {
                    app.input = draft;
                    app.cursor = app.input.chars().count();
                }
                return;
            }
            _ => {}
        }
    }

    // A focused task rail owns four keys while the prompt is empty: the
    // arrows walk jobs, Enter opens the selected job's output, and ctrl-x
    // stops it. With text in the prompt the keys belong to the line, so a
    // command can still be typed without leaving the rail.
    if app.active_pane == 2 && app.input.is_empty() {
        match key.code {
            KeyCode::Up => {
                app.tasks_pane.select_relative(-1);
                return;
            }
            KeyCode::Down => {
                app.tasks_pane.select_relative(1);
                return;
            }
            KeyCode::Enter => {
                if let Some(id) = app.tasks_pane.selected_task_id() {
                    push_job_logs(app, &id);
                }
                return;
            }
            KeyCode::Char('x') if ctrl => {
                if let Some(id) = app.tasks_pane.selected_task_id() {
                    cancel_job(app, &id);
                }
                return;
            }
            _ => {}
        }
    }
    // ctrl-g runs the fix the header is asking for. The command goes into the
    // prompt and is submitted by the same path a typed line takes, so the
    // transcript records exactly what ran. Empty line only: a half-written
    // message is never thrown away to satisfy a status chip.
    if ctrl && matches!(key.code, KeyCode::Char('g')) {
        if app.input.is_empty()
            && !app.slash.is_open()
            && let Some(attention) = &app.graph_attention
        {
            app.input = attention.fix.clone();
            app.cursor = app.input.chars().count();
            app.pending_submit = true;
        }
        // Consumed even when there is nothing to fix, so the key cannot mean
        // "insert a g" on one screen and "run the header's fix" on the next.
        return;
    }
    // Ctrl+1..8 (surfaces) and Alt+A/Alt+T (Deck/Trace) have no arms here any
    // more: their built-in rows are claimed by `handle_keymap_action` at the
    // top of this function, next to any chord the person bound themselves.
    // They stay global keys — consumed even when there is nothing running,
    // busy or not — because a key that sometimes opens a screen and sometimes
    // inserts a letter is two meanings for one press.

    // While the `/` dropdown is open it owns the navigation keys: ↑/↓ walk the
    // commands on screen, not the history behind it. Esc closes the list and
    // leaves the line alone, so a wrong guess costs one key.
    if app.slash.is_open() {
        match key.code {
            KeyCode::Up => {
                app.slash.select_previous();
                return;
            }
            KeyCode::Down => {
                app.slash.select_next();
                return;
            }
            KeyCode::PageUp => {
                app.slash.page_up();
                return;
            }
            KeyCode::PageDown => {
                app.slash.page_down();
                return;
            }
            KeyCode::Home => {
                app.slash.first();
                return;
            }
            KeyCode::End => {
                app.slash.last();
                return;
            }
            // Tab completes the line and stops there: the command is in the
            // prompt to be read or extended, never run by a completion key.
            KeyCode::Tab => {
                if accept_slash(app).is_some() {
                    app.pending_submit = false;
                }
                return;
            }
            // Enter completes a command, because a command is what the list is
            // for. With arguments on offer Enter runs the line instead: the
            // value is still being typed and tab is the key that fills it in,
            // so no key means two things in one surface.
            KeyCode::Enter => {
                if app.slash.choosing_command()
                    && let Some(submit) = accept_slash(app)
                {
                    app.pending_submit = submit;
                    return;
                }
                // Nothing matched: the line typed is the command, and the
                // ordinary Enter below runs it.
            }
            KeyCode::Esc => {
                // One esc clears the filter and keeps the list; the next closes.
                if let Some(length) = app.slash.filter_len() {
                    for _ in 0..length {
                        app.backspace();
                    }
                    app.sync_slash();
                } else {
                    app.slash.close();
                }
                return;
            }
            _ => {}
        }
    }

    // While a verb is running, Esc hides the progress overlay first; the
    // operation continues. A second Esc reaches the normal composer behavior.
    if key.code == KeyCode::Esc
        && app.running_verb.is_some()
        && !app.progress_lines.is_empty()
        && !app.progress_hidden
    {
        app.progress_hidden = true;
        return;
    }

    // Card preview owns one key on an empty prompt, where it is otherwise a
    // no-op: `o` opens or folds the newest tool card (`ctrl-o` attaches a
    // file by path, so it cannot be the toggle). With text in the prompt the
    // key keeps its typing meaning, and with no card standing it falls
    // through unchanged - an `o` with nothing to open is a letter.
    if app.input.is_empty()
        && !ctrl
        && !alt
        && app.active_pane == 0
        && !app.overlay_stack.has_overlay()
        && !app.home_showing()
        && !app.slash.is_open()
        && key.code == KeyCode::Char('o')
        && app.toggle_latest_tool_card()
    {
        return;
    }
    match key.code {
        KeyCode::Char('c' | 'C') if ctrl => {
            // A selected composer range copies instead of discarding the
            // draft; Ctrl+Shift+C is copy-only and never clears/cancels.
            if let Some(text) = app.selected_input() {
                copy_selection(app, &text);
                return;
            }
            if shift {
                app.notify(
                    "Nothing selected to copy",
                    std::time::Duration::from_secs(2),
                );
                return;
            }
            // The Ctrl-C ladder, one rung per press — never an instant quit
            // while anything is still standing between the person and an
            // empty, idle prompt:
            //   busy turn      -> cancel it (second press quits)
            //   slash dropdown -> close it
            //   overlay        -> pop the top one
            //   draft text     -> clear it
            //   idle + empty   -> arm; a second press quits
            // (Pending approval/consent/shell/`/cd` decisions are answered
            // decline/cancel by their own handlers before this arm runs, and
            // an open overlay is peeled by the stack dispatch in the run
            // loop before the key can reach this function at all; the
            // overlay rung here covers direct calls.)
            if app.busy {
                if app.ctrl_c_armed {
                    app.quit = true;
                } else {
                    app.ctrl_c_armed = true;
                    app.cancel_turn = true;
                    app.push(
                        EntryRole::Info,
                        "cancelling the turn — ctrl-c again to quit".to_string(),
                    );
                }
            } else if app.slash.is_open() {
                app.slash.close();
            } else if app.overlay_stack.has_overlay() {
                app.overlay_stack.pop();
            } else if !app.input.is_empty() {
                app.input.clear();
                app.cursor = 0;
                app.sync_slash();
                app.push(
                    EntryRole::Info,
                    "draft cleared — ctrl-c again to quit".to_string(),
                );
            } else if app.ctrl_c_armed {
                app.quit = true;
            } else {
                app.ctrl_c_armed = true;
                app.push(EntryRole::Info, "ctrl-c again to quit".to_string());
            }
        }
        // Ctrl-D quits only from an empty prompt; with a draft standing it
        // is not an answer to anything and must not throw the line away.
        // While a turn is running the first press only arms the shared quit
        // arm (set at the top of this function, cleared by any other key):
        // one reflexive press must never end the session mid-turn. It does
        // not cancel the turn — that is Ctrl-C's job, one rung up.
        KeyCode::Char('d' | 'D') if ctrl => {
            if app.input.is_empty() {
                if app.busy && !app.ctrl_c_armed {
                    app.ctrl_c_armed = true;
                    app.push(EntryRole::Info, "ctrl-d again to quit".to_string());
                } else {
                    app.quit = true;
                }
            } else {
                app.delete();
                app.sync_slash();
            }
        }
        KeyCode::Char('u' | 'U') if ctrl => {
            app.delete_to_line_start();
            app.sync_slash();
        }
        KeyCode::Char('z' | 'Z') if ctrl => {
            let changed = if shift {
                app.redo_input()
            } else {
                app.undo_input()
            };
            if changed {
                app.sync_slash();
            }
        }
        KeyCode::Char('y' | 'Y') if ctrl => {
            if app.redo_input() {
                app.sync_slash();
            }
        }
        KeyCode::Char('w' | 'W') if ctrl => {
            app.delete_word_back();
            app.sync_slash();
        }
        KeyCode::Char('k' | 'K') if ctrl && shift => {
            app.delete_to_line_end();
            app.sync_slash();
        }
        // The link a pending sign-in printed, opened without leaving the
        // session: the same helper the command line uses, and only when there
        // is a link to open. Nothing opens on its own — a browser that appears
        // unbidden mid-edit is the surprise this key exists to avoid.
        KeyCode::Char('o') if ctrl => {
            if let Some(signin) = app.login_prompt.clone() {
                match crate::auth::open_browser(&signin.url) {
                    Ok(()) => app.push(EntryRole::Info, format!("opened {}", signin.url)),
                    Err(error) => app.push(
                        EntryRole::Error,
                        format!("could not open a browser ({error}); select the link above"),
                    ),
                }
            } else if !app.overlay_stack.has_overlay() {
                crate::tui::overlays::present(
                    app,
                    Box::new(crate::tui::overlays::TranscriptOverlay::new()),
                );
            }
        }
        KeyCode::Char('l' | 'L') if ctrl => app.clear(),
        KeyCode::Char('a' | 'A') if ctrl => {
            if shift {
                app.select_all_input();
            } else {
                app.move_home();
            }
            app.sync_slash();
        }
        KeyCode::Char('e' | 'E') if ctrl => {
            if shift {
                app.move_end_extend();
            } else {
                app.move_end();
            }
            app.sync_slash();
        }
        // The newest thinking block, opened or tucked away.
        KeyCode::Char('r') if ctrl => app.toggle_thinking(),
        KeyCode::Char('b') if ctrl => {
            if app.screen_width >= 110 {
                app.toggle_dossier();
            } else {
                open_overlay(app, crate::tui::overlays::OverlayKind::Dossier);
            }
        }
        // Every detail in the transcript. This is the keyboard path to
        // historical reasoning and tool output that `ctrl-r` cannot reach.
        KeyCode::Char('e') if alt => app.toggle_all_details(),
        KeyCode::F(1) => {
            app.overlay_stack.push(crate::tui::overlays::create_overlay(
                crate::tui::overlays::OverlayKind::Help,
            ));
        }
        // Ctrl+M is Enter on terminals that fold the control bit into CR; where
        // it is reported separately, it opens the same model browser as
        // `/models`.
        KeyCode::Char('m') if ctrl || alt => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Models);
        }
        KeyCode::Char('t') if ctrl => app.toggle_tasks(),
        // Ctrl+1..4 focus_pane used to live here; it was unreachable behind
        // the surface switch and is gone. Pane focus is Tab's grammar now.
        // Ctrl+K is the command chord: the same action as typing `/` — a
        // bare slash at the cursor with the dropdown open over it. The
        // dropdown is the one command surface, so the chord opens it rather
        // than a second palette.
        KeyCode::Char('k') if ctrl => {
            app.insert_char('/');
            app.sync_slash();
        }

        // '/' starts a command, and the dropdown under the prompt lists them:
        // a command is discovered instead of remembered. `/palette` lands on
        // the same dropdown.
        KeyCode::Char('/') => {
            app.insert_char('/');
            app.sync_slash();
        }
        // '?' is help only when there is no line to ask about; otherwise it is
        // a character in the question.
        KeyCode::Char('?') if app.input.is_empty() => {
            app.overlay_stack.push(crate::tui::overlays::create_overlay(
                crate::tui::overlays::OverlayKind::Help,
            ));
        }
        KeyCode::Tab => {
            // `/cd <fragment>` completes directories against the session
            // root (sole candidate in full, else longest common prefix) —
            // the path version of the @file completion below.
            let cd_completed = if !app.busy
                && let Some(fragment) = app.input.trim_start().strip_prefix("/cd ")
                && let Some(ctx) = app.ctx.clone()
                && let Some(completed) = crate::cd::complete_directory_fragment(&ctx, fragment)
            {
                app.input = format!("/cd {completed}");
                app.cursor = app.input.chars().count();
                app.sync_slash();
                true
            } else {
                false
            };
            if cd_completed {
                // Directory completion handled it.
            } else if app.input.contains('@') && !app.busy {
                // @file fuzzy completion wins while it is active; otherwise
                // Tab is pane navigation, never a silent no-op.
                app.complete_path(workspace_root);
            } else {
                app.cycle_pane(true);
            }
        }
        KeyCode::BackTab => app.cycle_pane(false),
        // ctrl-o attaches the path the line starts with. The composer holds
        // prose, so the line doubles as the selection: `/tmp/shot.png what is
        // wrong here?` attaches the file and leaves the question on the line.
        KeyCode::Char('o') if ctrl => attach_from_input(app),
        // ctrl-v attaches the image on the clipboard. A screenshot is copied,
        // not typed, so requiring its path first made the common case a detour
        // through a file manager.
        KeyCode::Char('v' | 'V') if ctrl => {
            if shift || key.modifiers.contains(KeyModifiers::SUPER) {
                paste_clipboard_text(app);
            } else {
                paste_clipboard(app);
            }
        }
        KeyCode::Insert if shift => paste_clipboard_text(app),
        KeyCode::Insert if ctrl => {
            if let Some(text) = app.selected_input() {
                copy_selection(app, &text);
            }
        }
        // ctrl-x cuts selected text, else un-attaches the most recent image.
        KeyCode::Char('x' | 'X') if ctrl => {
            if let Some(text) = app.cut_input_selection() {
                copy_selection(app, &text);
                app.sync_slash();
            } else if app.attachments.pop().is_some() {
                app.notify(
                    "Removed the last attachment",
                    std::time::Duration::from_secs(2),
                );
            } else {
                app.notify("No attachment to remove", std::time::Duration::from_secs(2));
            }
        }
        KeyCode::Char(ch) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
            app.insert_char(ch);
            app.sync_slash();
        }
        // Ctrl+J is the portable multiline fallback for terminals that map
        // Shift+Enter to plain Enter and cannot report the modifier.
        KeyCode::Char('j' | 'J') if ctrl => {
            app.insert_char('\n');
            app.sync_slash();
        }
        KeyCode::Enter => {
            if !app.input.trim().is_empty() {
                app.pending_submit = true;
                // There is no queue: a line typed while busy steers whether
                // it arrives by Enter or Alt+Enter. The modifier is accepted
                // for muscle memory and terminal parity, not because it does
                // something different - `handle_submit` discards the running
                // turn on either path.
                if app.busy && alt {
                    app.steer_next = true;
                }
            }
        }
        KeyCode::Esc => {
            // Escape drops an active composer selection first, keeping the
            // draft; the next Escape performs its usual clear/cancel action.
            if app.composer_anchor.is_some() {
                app.composer_anchor = None;
                return;
            }
            // A wait for approval is the thing in front of you, so esc ends it —
            // but only where the prompt has nothing else for the key. The
            // states below all claim esc first, and each of them keeps `/login`
            // as the way out.
            if app.esc_cancels_signin() {
                stop_signin(app);
                return;
            }
            // The @ mention picker owns esc first: dismiss it and keep the
            // typed line, just like the slash dropdown. A second esc clears
            // the prompt.
            if app.mentions.active {
                app.mentions.active = false;
                return;
            }
            app.cancel_completion();
            if app.busy {
                // One Esc gets out of a running turn; the input that asked for
                // it is left alone, because the person may want to edit it.
                app.cancel_turn = true;
                app.push(
                    EntryRole::Info,
                    "cancelling the turn — esc again is harmless".to_string(),
                );
            } else if app.input.is_empty() && app.home_showing() {
                // esc cancels what is in front of you; on the brief that is the
                // brief itself. It stays put when there is no transcript to
                // return to.
                app.close_home();
            } else {
                app.input.clear();
                app.cursor = 0;
                app.sync_slash();
            }
        }
        KeyCode::Backspace if ctrl || alt => {
            app.cancel_completion();
            app.delete_word_back();
            app.sync_slash();
        }
        KeyCode::Char('h' | 'H') if ctrl => {
            app.cancel_completion();
            app.backspace();
            app.sync_slash();
        }
        KeyCode::Backspace => {
            app.cancel_completion();
            app.backspace();
            app.sync_slash();
        }
        KeyCode::Delete if ctrl || alt => {
            app.cancel_completion();
            app.delete_word_forward();
            app.sync_slash();
        }
        KeyCode::Delete if shift => {
            if let Some(text) = app.cut_input_selection() {
                copy_selection(app, &text);
                app.sync_slash();
            }
        }
        KeyCode::Delete => {
            app.cancel_completion();
            app.delete();
            app.sync_slash();
        }
        KeyCode::Left if (ctrl || alt) && shift => {
            app.cancel_completion();
            app.move_word_left_extend();
            app.sync_slash();
        }
        KeyCode::Left if ctrl || alt => {
            app.cancel_completion();
            app.move_word_left();
            app.sync_slash();
        }
        KeyCode::Left if shift => {
            app.cancel_completion();
            app.move_left_extend();
            app.sync_slash();
        }
        KeyCode::Left => {
            app.cancel_completion();
            app.move_left();
            app.sync_slash();
        }
        KeyCode::Right if (ctrl || alt) && shift => {
            app.cancel_completion();
            app.move_word_right_extend();
            app.sync_slash();
        }
        KeyCode::Right if ctrl || alt => {
            app.cancel_completion();
            app.move_word_right();
            app.sync_slash();
        }
        KeyCode::Right if shift => {
            app.cancel_completion();
            app.move_right_extend();
            app.sync_slash();
        }
        KeyCode::Right => {
            app.cancel_completion();
            app.move_right();
            app.sync_slash();
        }
        // When a draft exists Home/End move within it (Shift selects); with
        // an empty prompt they keep their transcript-jump meaning.
        KeyCode::Home if shift && !app.input.is_empty() => {
            app.cancel_completion();
            app.move_line_home_extend();
            app.sync_slash();
        }
        KeyCode::Home if !app.input.is_empty() => {
            app.cancel_completion();
            app.move_line_home();
            app.sync_slash();
        }
        KeyCode::Home => app.to_top(),
        KeyCode::End if shift && !app.input.is_empty() => {
            app.cancel_completion();
            app.move_line_end_extend();
            app.sync_slash();
        }
        KeyCode::End if !app.input.is_empty() => {
            app.cancel_completion();
            app.move_line_end();
            app.sync_slash();
        }
        KeyCode::End => app.to_bottom(),
        KeyCode::Up if shift => {
            app.cancel_completion();
            app.move_line_up_extend();
            app.sync_slash();
        }
        KeyCode::Up => {
            app.cancel_completion();
            app.clear_composer_selection();
            // While the mention picker is open Up walks its rows. Otherwise a
            // cursor with a line above it climbs the draft, and only the first
            // line hands Up to prompt history.
            if app.mentions.is_open() || !app.move_line_up() {
                app.history_prev();
            }
        }
        KeyCode::Down if shift => {
            app.cancel_completion();
            app.move_line_down_extend();
            app.sync_slash();
        }
        KeyCode::Down => {
            app.cancel_completion();
            app.clear_composer_selection();
            // Mirror of Up: move down inside the draft while a line follows,
            // else walk history forward or return to the stashed draft.
            if app.mentions.is_open() || !app.move_line_down() {
                app.history_next();
            }
        }
        KeyCode::PageUp => app.page_up(),
        KeyCode::PageDown => app.page_down(),
        _ => {}
    }
}

/// `ctrl-o`: read the leading token of the line as an image or PDF.
///
/// The read happens here, while the person is looking at the composer, so a
/// missing file or a mislabelled extension is answered immediately instead of
/// failing the turn after the question is already in the transcript.
fn attach_from_input(app: &mut App) {
    let line = app.input.trim().to_string();
    if line.is_empty() {
        app.push(
            EntryRole::Info,
            "ctrl-o takes a path: type the image or PDF path on the line first".to_string(),
        );
        return;
    }
    let candidate = line
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    match crate::provider::Attachment::read(&candidate) {
        Ok(file) => {
            let name = file.path.clone();
            app.attachments.push(file);
            let rest = line[candidate.len()..].trim_start().to_string();
            app.input = rest;
            app.cursor = app.input.chars().count();
            app.push(EntryRole::Info, format!("attached {name}"));
            app.sync_slash();
        }
        Err(error) => app.push(EntryRole::Error, format!("{error:#}")),
    }
}

/// `ctrl-v`: attach the image on the system clipboard.
///
/// The bytes are read here and decoded by the platform's own tool — no
/// clipboard crate is pulled in for one key. A clipboard with text, or none at
/// all, is answered with a sentence rather than a failed turn later.
fn paste_clipboard(app: &mut App) {
    let name = format!("clipboard-{}.png", crate::session::now_ms());
    match clipboard_image() {
        Ok(bytes) => match crate::provider::Attachment::from_bytes(name.clone(), bytes) {
            Ok(file) => {
                app.attachments.push(file);
            }
            Err(error) => app.push(EntryRole::Error, format!("{error:#}")),
        },
        Err(_) => match clipboard_text() {
            Ok(Some(text)) => {
                app.insert_paste(&text);
                app.sync_slash();
            }
            _ => app.push(EntryRole::Info, "clipboard has no text or supported image"),
        },
    }
}

#[cfg(windows)]
fn clipboard_text() -> Result<Option<String>> {
    use std::process::Command;
    let out = Command::new("powershell").args(["-NoProfile", "-STA", "-Command", "Add-Type -AssemblyName System.Windows.Forms; [Console]::Write([Windows.Forms.Clipboard]::GetText())"]).output()?;
    if !out.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    Ok((!text.is_empty()).then_some(text))
}

#[cfg(target_os = "macos")]
fn clipboard_text() -> Result<Option<String>> {
    let output = std::process::Command::new("pbpaste").output()?;
    if !output.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    Ok((!text.is_empty()).then_some(text))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn clipboard_text() -> Result<Option<String>> {
    use std::process::Command;
    let attempts: [(&str, &[&str]); 2] = [
        ("wl-paste", &["--no-newline"]),
        ("xclip", &["-selection", "clipboard", "-o"]),
    ];
    for (program, args) in attempts {
        if let Ok(output) = Command::new(program).args(args).output()
            && output.status.success()
        {
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            if !text.is_empty() {
                return Ok(Some(text));
            }
        }
    }
    Ok(None)
}

#[cfg(not(any(windows, unix)))]
fn clipboard_text() -> Result<Option<String>> {
    Ok(None)
}

/// The clipboard's image as PNG bytes.
///
/// Windows uses the .NET clipboard through PowerShell (STA, because the
/// clipboard is apartment-threaded). macOS uses `pngpaste`, which prints the
/// PNG to stdout. Linux tries Wayland first, then X11. Each failure names the
/// remedy: a key that silently does nothing is worse than no key.
#[cfg(windows)]
fn clipboard_image() -> Result<Vec<u8>> {
    use std::process::Command;
    let path = std::env::temp_dir().join(format!("memnoth-clipboard-{}.png", std::process::id()));
    let escaped = path.to_string_lossy().replace('\'', "''");
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; \
         $image = [System.Windows.Forms.Clipboard]::GetImage(); \
         if ($null -eq $image) {{ exit 3 }}; \
         $image.Save('{escaped}', [System.Drawing.Imaging.ImageFormat]::Png)"
    );
    let status = Command::new("powershell")
        .args(["-NoProfile", "-STA", "-Command", &script])
        .status()
        .map_err(|error| anyhow::anyhow!("cannot run PowerShell to read the clipboard: {error}"))?;
    let bytes = if status.success() {
        std::fs::read(&path).ok()
    } else {
        None
    };
    let _ = std::fs::remove_file(&path);
    match bytes {
        Some(bytes) if !bytes.is_empty() => Ok(bytes),
        _ => anyhow::bail!(
            "the clipboard holds no image — copy a screenshot and press ctrl-v again, or ctrl-o to attach a file by path"
        ),
    }
}

#[cfg(target_os = "macos")]
fn clipboard_image() -> Result<Vec<u8>> {
    let output = std::process::Command::new("pngpaste")
        .arg("-")
        .output()
        .map_err(|error| {
            anyhow::anyhow!("cannot read the clipboard (install pngpaste): {error}")
        })?;
    if output.status.success() && !output.stdout.is_empty() {
        return Ok(output.stdout);
    }
    anyhow::bail!("the clipboard holds no image — copy a screenshot and press ctrl-v again")
}

#[cfg(all(unix, not(target_os = "macos")))]
fn clipboard_image() -> Result<Vec<u8>> {
    use std::process::Command;
    let attempts: [(&str, &[&str]); 2] = [
        ("wl-paste", &["--type", "image/png"]),
        (
            "xclip",
            &["-selection", "clipboard", "-t", "image/png", "-o"],
        ),
    ];
    for (program, args) in attempts {
        if let Ok(output) = Command::new(program).args(args).output()
            && output.status.success()
            && !output.stdout.is_empty()
        {
            return Ok(output.stdout);
        }
    }
    anyhow::bail!("the clipboard holds no image (tried wl-paste and xclip)")
}

#[cfg(not(any(windows, unix)))]
fn clipboard_image() -> Result<Vec<u8>> {
    anyhow::bail!("this platform has no clipboard image reader")
}

/// Whether a submitted prompt must open a fresh conversation first.
///
/// The brief is drawn over a resumed file — that is what keeps its history one
/// `esc` away — so a question typed at the brief belongs to a new conversation,
/// never to the file standing behind it. An empty conversation is already
/// fresh; switching there would create a second empty file for no reason.
fn prompt_wants_fresh_chat(app: &App) -> bool {
    app.home_showing() && !app.entries.is_empty()
}

/// `/merge <run>`: name the child and say what a merge actually needs.
///
/// A merge needs a diff, and a diff needs a child that ran. The tree is
/// consulted first so the answer is about the run the person named, not a
/// generic refusal.
fn merge_child(app: &mut App, branch: &str) {
    let Some(delegator) = app.delegator.as_ref() else {
        app.push(
            EntryRole::Info,
            "no delegation tree in this session — /delegate <agent> <task> spawns a run first"
                .to_string(),
        );
        return;
    };
    let nodes = delegator.nodes();
    let target = nodes
        .iter()
        .find(|node| node.agent_id == branch || node.agent == branch);
    match target {
        None => app.push(
            EntryRole::Error,
            format!(
                "/merge {branch}: no child run with that id or agent — {} run(s) in the tree",
                nodes.len()
            ),
        ),
        Some(node) => {
            let status = delegator
                .registry()
                .get(&node.agent_id)
                .map(|entry| entry.status.as_str())
                .unwrap_or("unknown");
            let where_it_lives = node
                .worktree
                .as_ref()
                .map(|path| format!("worktree: {path}"))
                .unwrap_or_else(|| "no worktree — the child ran read-only".to_string());
            app.push(
                EntryRole::Info,
                format!(
                    "/merge {} — run is {status}\n  {where_it_lives}\n  git -C <worktree> diff HEAD --stat, then git merge, then /vault conflicts",
                    node.agent_id
                ),
            );
        }
    }
}

/// Files changed in a child worktree, relative to the worktree root. This is
/// evidence gathered from git, not a claim copied from the child result.
fn worktree_changed_files(path: &Path) -> Vec<String> {
    let mut files = Vec::new();
    for args in [
        vec!["diff", "--name-only", "HEAD"],
        vec!["ls-files", "--others", "--exclude-standard"],
    ] {
        let Ok(output) = std::process::Command::new("git")
            .arg("-C")
            .arg(path)
            .args(&args)
            .output()
        else {
            continue;
        };
        if !output.status.success() {
            continue;
        }
        for file in String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|file| !file.is_empty())
        {
            if !files.iter().any(|existing| existing == file) {
                files.push(file.to_string());
            }
        }
    }
    files
}

/// Contradictions in the vault that name a belief proposed by this child.
fn belief_conflicts_for_proposals(
    engine: &memnoth_engine::MemoryEngine,
    proposals: &[memnoth_engine::ProposedBelief],
) -> Vec<String> {
    let Ok(audit) = memnoth_engine::vault_contradictions_all(engine) else {
        return Vec::new();
    };
    let Some(rows) = audit
        .get("contradictions")
        .and_then(|value| value.as_array())
    else {
        return Vec::new();
    };
    let mut conflicts = Vec::new();
    for row in rows {
        let source = row.get("source").and_then(|value| value.as_str());
        let target = row.get("target").and_then(|value| value.as_str());
        let mut names = source.into_iter().chain(target);
        if !names.any(|name| proposals.iter().any(|proposal| proposal.entity == name)) {
            continue;
        }
        let kind = row
            .get("kind")
            .and_then(|value| value.as_str())
            .unwrap_or("relation");
        let reason = row
            .get("reason")
            .and_then(|value| value.as_str())
            .unwrap_or("contradicted");
        conflicts.push(format!(
            "{} {} {}: {}",
            source.unwrap_or("?"),
            kind,
            target.unwrap_or("?"),
            reason
        ));
    }
    conflicts
}

/// Create a child run under this session's root and put it on the Deck.
///
/// The run is real: it is in the registry, it has its own JSONL, and it is a
/// child of this session's root at depth 1. The card it pushes is the same node
/// the Deck draws, so the timeline and the deck cannot describe two fleets.
///
/// Spawning also drives the child: it gets its own worktree (W8-06), the
/// executor runs its read-only plan against a scoped vault slice, and the
/// parent accepts that slice into vault proposals with one episode per run
/// (W8-09). The delegator is taken out and put back because the executor
/// borrows it mutably for the whole run.
fn spawn_delegate(app: &mut App, ctx: &AppContext, session: &Session, name: &str, task: &str) {
    if name.trim().is_empty() || task.trim().is_empty() {
        app.push(
            EntryRole::Error,
            "usage: /delegate <agent> <task>".to_string(),
        );
        return;
    }
    if app.delegator.is_none() {
        app.delegator = Some(memnoth_agent::Delegator::new(ctx.home.join("agents")));
    }

    let root = match app.delegation_root.clone() {
        Some(id) => id,
        None => {
            let created = app
                .delegator
                .as_mut()
                .expect("delegator was just ensured")
                .root(Some(&session.id), "memnoth", "session");
            match created {
                Ok(root) => {
                    app.delegation_root = Some(root.agent_id.clone());
                    root.agent_id
                }
                Err(error) => {
                    app.push(EntryRole::Error, format!("{error}"));
                    return;
                }
            }
        }
    };

    let mut delegator = app.delegator.take().expect("delegator was just ensured");
    let spawned = delegator.spawn(Some(&root), Some(&session.id), name, task);
    let child = match spawned {
        Ok(child) => child,
        Err(error) => {
            app.delegator = Some(delegator);
            app.push(EntryRole::Error, format!("{error}"));
            return;
        }
    };

    // A child that may touch files gets its own checkout, so a bad edit cannot
    // land in the workspace it shares with the parent (W8-06). Best effort:
    // a workspace that is not a git repo runs read-only in place, and the run
    // says so on its card instead of refusing to spawn.
    let worktree = memnoth_worktree::create_worktree(&ctx.root, &child.agent_id, None, None).ok();
    if let Some(info) = &worktree {
        let _ = delegator.set_worktree(&child.agent_id, info.path.to_string_lossy().to_string());
    }

    // Read-only by default (D10): the child's plan reads, never writes. The
    // slice stages one scoped belief per step — the instruction it inspected —
    // and the closure does nothing else, because there is no model behind this
    // build yet and a plan that pretended otherwise would lie on the card.
    let steps = vec![
        memnoth_agent::Step::with_detail("read_file", task),
        memnoth_agent::Step::with_detail("grep", task),
    ];
    let agent_name = name.to_string();
    let task_owned = task.to_string();
    let started_at = memnoth_engine::now_ms();
    let mut executor = memnoth_agent::Executor::without_hooks(&mut delegator);
    let run_result = executor.run(&child.agent_id, &steps, |step, slice| {
        slice.propose(
            &agent_name,
            &format!("delegated task: {task_owned}"),
            "fact",
            0.5,
            &step.detail,
            1,
        );
        Ok(())
    });
    let proposals: Vec<memnoth_engine::ProposedBelief> = executor
        .slice(&child.agent_id)
        .map(|slice| slice.proposals().to_vec())
        .unwrap_or_default();
    drop(executor);
    app.delegator = Some(delegator);

    // The parent accepts the scoped slice through the ordinary vault path:
    // these become proposal rows (`vault proposals`), not beliefs, so nothing
    // the child staged is a fact until a person approves it (W8-09). One
    // episode covers the whole run, opened and closed here.
    let mut accepted = 0;
    let mut belief_conflicts = Vec::new();
    if let Ok(engine) = ctx.open_vault() {
        belief_conflicts = belief_conflicts_for_proposals(&engine, &proposals);
        let now = memnoth_engine::now_ms();
        for proposal in &proposals {
            let provenance = proposal.provenance.to_json();
            if engine
                .propose_belief(
                    &proposal.entity,
                    memnoth_engine::EntityKind::Concept,
                    &proposal.content,
                    &proposal.kind,
                    proposal.confidence,
                    &provenance,
                    now,
                )
                .is_ok()
            {
                accepted += 1;
            }
        }
        let summary = run_result
            .as_ref()
            .map(|result| result.summary.clone())
            .unwrap_or_else(|error| format!("failed: {error}"));
        if let Ok(episode) =
            engine.append_episode("delegate", Some(&agent_name), Some(&summary), started_at)
        {
            let _ = engine.close_episode(episode, memnoth_engine::now_ms());
        }
    }

    // The card is the timeline row: the same node the Deck draws, put
    // where the work was asked for (W13-18). It is projected from the child
    // result and the worktree/vault evidence gathered above, so the parent
    // sees what was done, where it lives, and what tests/conflicts it left.
    let worktree_files = worktree
        .as_ref()
        .map(|info| worktree_changed_files(&info.path))
        .unwrap_or_default();
    let info = crate::tui::agents::roster(app)
        .into_iter()
        .find(|candidate| candidate.agent_id == child.agent_id);
    if let Some(mut info) = info {
        let card = match &run_result {
            Ok(result) => {
                let card = crate::tui::agents::cards::AgentCard::from_result(
                    info.clone(),
                    result,
                    &worktree_files,
                    belief_conflicts,
                );
                app.push(
                    EntryRole::Info,
                    format!(
                        "delegated to {} — run {} (depth {}) — {} accepted proposal(s) into the vault",
                        child.agent, child.agent_id, child.depth, accepted
                    ),
                );
                card
            }
            Err(error) => {
                info.status = crate::tui::agents::AgentStatus::Failed;
                let mut card = crate::tui::agents::cards::AgentCard::new(info);
                card.activity = format!("failed: {error}");
                app.push(
                    EntryRole::Error,
                    format!("child {} failed: {error}", child.agent_id),
                );
                card
            }
        };
        app.push_card(&card);
    }
    app.push(EntryRole::Info, format!("log: {}", child.log.display()));
    if let Some(info) = &worktree {
        app.push(
            EntryRole::Info,
            format!(
                "worktree: {} on branch {}",
                info.path.display(),
                info.branch
            ),
        );
    } else {
        app.push(
            EntryRole::Info,
            "no worktree (not a git repo) — the child ran read-only in place".to_string(),
        );
    }
}

/// Set (or clear) the goal and open the overlay on the stored row.
fn open_goal(app: &mut App, ctx: &AppContext, condition: Option<&str>) {
    match crate::tui::commands::goal::run(ctx, condition) {
        Ok(outcome) => {
            let current = outcome.data["condition"].as_str().map(str::to_string);
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::agents::goal::GoalOverlay::new().with_condition(current)),
            );
            app.push(EntryRole::Info, outcome.text);
        }
        Err(error) => app.push(EntryRole::Error, error.message),
    }
}

/// Enter plan mode and open the overlay on the stored plan.
///
/// `/plan` is a mode switch first, through the same `set_mode` path
/// `/mode plan` uses: the composer border then reads PLAN and `[ui] mode`
/// persists it, so the next turn is actually gated. The overlay alone
/// never conferred that — it only described the stored plan while the
/// app stayed in whatever mode it already had. Only a successful run
/// switches: a `/plan` that found no session to attach to changes no
/// mode. `enter_mode == false` (`/plan --disable`) is the overlay-only
/// door for viewing a stored plan without moving the gate.
fn open_plan(
    app: &mut App,
    ctx: &AppContext,
    name: Option<&str>,
    step: Option<&str>,
    enter_mode: bool,
) {
    match crate::tui::commands::plan::run(ctx, name, step) {
        Ok(outcome) => {
            let task = outcome.data["task"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let steps: Vec<String> = outcome.data["steps"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter_map(|row| row.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::agents::plan::PlanOverlay::new().with_task(task, steps)),
            );
            app.push(EntryRole::Info, outcome.text);
            if enter_mode {
                let saved = app.set_mode(crate::mode::Mode::Plan);
                app.push(
                    EntryRole::Info,
                    format!(
                        "{} mode · refuses {}{}",
                        crate::mode::Mode::Plan.heading(),
                        crate::mode::Mode::Plan.refusal(),
                        if saved {
                            " · saved"
                        } else {
                            " · this session only"
                        }
                    ),
                );
            }
        }
        Err(error) => app.push(EntryRole::Error, error.message),
    }
}

/// Rename the conversation and keep writing to the new file.
fn rename_session(app: &mut App, ctx: &AppContext, session: &mut Session, name: &str) {
    match crate::tui::commands::rename::run(ctx, name) {
        Ok(outcome) => {
            let renamed = outcome.data["to"].as_str().unwrap_or_default().to_string();
            session.id = renamed.clone();
            app.name = renamed;
            app.push(EntryRole::Info, outcome.text);
        }
        Err(error) => app.push(EntryRole::Error, error.message),
    }
}

/// The session turn (0-based) a message picked in `/rewind` was saved as.
///
/// The screen and the file are separate lists, so the row must still hold the
/// picked text, and the turn is the `occurrence`-th saved prompt with exactly
/// that text. Anything else is an error in words, never a guess.
fn saved_turn_of(
    app: &App,
    session: &Session,
    picked: &crate::tui::app::PendingEdit,
) -> Result<usize, &'static str> {
    let on_screen = app
        .entries
        .get(picked.entry)
        .is_some_and(|entry| entry.role == EntryRole::User && entry.text == picked.text);
    if !on_screen {
        return Err("the message you picked is no longer on screen");
    }
    session
        .messages
        .iter()
        .filter(|message| message.role == Role::User)
        .enumerate()
        .filter(|(_, message)| message.content == picked.text)
        .nth(picked.occurrence)
        .map(|(turn, _)| turn)
        .ok_or("the message you picked was never saved to this session")
}

/// Start a new conversation from a message picked in `/rewind`, and switch to it.
///
/// The fork keeps everything up to and including that message's turn and
/// nothing after; the original file is not touched. Opening it reuses the
/// `/sessions` switch, so a turn in flight refuses the move the same way.
///
/// Returns the line to show once the fork is open: the switch clears the
/// screen, so a note pushed here would be wiped before it was ever drawn.
fn fork_at(
    app: &mut App,
    store: &SessionStore,
    session: &Session,
    picked: &crate::tui::app::PendingEdit,
) -> Option<String> {
    let turn = match saved_turn_of(app, session, picked) {
        Ok(turn) => turn,
        Err(why) => {
            app.push(EntryRole::Info, format!("{why} — nothing was forked"));
            return None;
        }
    };
    let mut forked = session.fork(&crate::session::now_ms().to_string());
    // Past the last turn there is nothing to cut, which is not an error.
    forked.cut_before_turn(turn + 1);
    if let Err(error) = store.save(&forked) {
        app.push(
            EntryRole::Error,
            format!("the fork was not saved: {error:#}"),
        );
        return None;
    }
    let note = format!(
        "forked as {} — {} is unchanged (/sessions to go back)",
        forked.id, session.id
    );
    app.pending_session = Some(SessionSwitch::Open(forked.id));
    Some(note)
}

/// Cut the session back to just before the message `/rewind`'s `e` put in the
/// composer, so the edited line is sent in its place.
///
/// The whole conversation is first saved as a fork and the fork's name is
/// printed: an edit must never be the way a person loses history. Anything
/// that does not line up (a command instead of a question, a screen that was
/// cleared, a message that never reached the session file) cuts nothing and
/// says so, and the line is sent as an ordinary new turn.
fn edit_cut(
    app: &mut App,
    store: &SessionStore,
    session: &mut Session,
    edit: &crate::tui::app::PendingEdit,
    line: &str,
) {
    let skip = |app: &mut App, why: &str| {
        app.push(
            EntryRole::Info,
            format!("{why} — nothing was cut; this is sent as a new turn"),
        );
    };
    if line.trim_start().starts_with('/') || line.trim_start().starts_with('!') {
        skip(app, "the edited line is a command, not a message");
        return;
    }
    let turn = match saved_turn_of(app, session, edit) {
        Ok(turn) => turn,
        Err(why) => {
            skip(app, why);
            return;
        }
    };

    let backup = session.fork(&crate::session::now_ms().to_string());
    if let Err(error) = store.save(&backup) {
        // No copy, no cut: the original stays whole and the edit is a new turn.
        app.push(
            EntryRole::Error,
            format!("could not keep a copy of the conversation, so nothing was cut: {error:#}"),
        );
        return;
    }
    session.cut_before_turn(turn);
    if let Err(error) = store.save(session) {
        app.push(
            EntryRole::Error,
            format!("the cut was not saved to the session: {error:#}"),
        );
    }
    app.entries.truncate(edit.entry);
    // A drag selection holds entry rows, and some of those rows are gone.
    app.reset_selection();
    app.touch_visual();
    app.push(
        EntryRole::Info,
        format!(
            "edited message — the turns after it were cut; the full conversation is kept as {} (/sessions or memnoth --resume {})",
            backup.id, backup.id
        ),
    );
}

/// Run one submitted line, returning a turn that is now in flight.
fn submit(
    app: &mut App,
    ctx: &AppContext,
    store: &SessionStore,
    session: &mut Session,
) -> Option<Busy> {
    let line = app.take_input();
    if line.is_empty() {
        return None;
    }
    app.remember_history(&line);
    if let Some(edit) = app.pending_edit.take() {
        edit_cut(app, store, session, &edit, &line);
    }

    // `/ext:<extension>:<command>` expands to the prompt the extension ships
    // and then takes the ordinary Ask path. An extension command is a prompt,
    // not a second execution model inside the TUI.
    let line = if line.trim_start().starts_with("/ext:") {
        match crate::extension_commands::expand(&ctx.home, &line) {
            Ok(Some(body)) => body,
            Ok(None) => line,
            Err(error) => {
                app.push(EntryRole::Error, format!("{error}"));
                return None;
            }
        }
    } else {
        line
    };

    match parse_line(&line) {
        Parsed::Empty => None,
        Parsed::Quit => {
            app.quit = true;
            None
        }
        Parsed::Clear => {
            app.clear();
            None
        }
        Parsed::Home => {
            app.open_home();
            None
        }
        Parsed::NewChat(name) => {
            // Parked rather than performed: the `Session` and its writer belong
            // to the run loop, and this function only has the screen.
            app.pending_session = Some(SessionSwitch::New(name.unwrap_or_default()));
            None
        }
        Parsed::Sessions => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Sessions);
            None
        }
        // `/vault` is a place, and `/vault <subject>` is that place already
        // pointed at the claim: the chain for it is open when it paints.
        Parsed::VaultOpen { subject } => {
            match subject {
                Some(subject) => crate::tui::overlays::present(
                    app,
                    Box::new(crate::tui::overlays::VaultOverlay::with_subject(subject)),
                ),
                None => open_overlay(app, crate::tui::overlays::OverlayKind::Vault),
            }
            None
        }
        // `/evidence <subject>` is a chain too, so it opens now rather than
        // after a worker round trip. The overlay reads the same composer the
        // verb answers with, so the two doors cannot disagree about the proof.
        Parsed::Run(Verb::Evidence(args)) => {
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::EvidenceOverlay::with_subject(
                    args.subject,
                )),
            );
            None
        }
        // `/delegate` and `/rename` change state the handler cannot see: the
        // live session's spawn tree, and the name the session is written under.
        Parsed::Run(Verb::Delegate(args)) => {
            spawn_delegate(app, ctx, session, &args.name, &args.task);
            None
        }
        Parsed::Run(Verb::Rename(args)) => {
            rename_session(app, ctx, session, &args.name);
            None
        }
        Parsed::CheckpointsOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Checkpoints);
            None
        }
        Parsed::ContextVerifyOverlay { path, turn } => {
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::ContextVerifyOverlay::with_request(
                    path, turn,
                )),
            );
            None
        }
        Parsed::ExitRampOverlay { path } => {
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::ExitRampOverlay::with_request(path)),
            );
            None
        }
        // The JSON surfaces open on the line they were typed with: the
        // tranche cores are stateless, so the overlay renders the receipt
        // for exactly that JSON and says nothing is stored behind it.
        Parsed::ReviewOverlay(tab, input) => {
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::ReviewOverlay::with_input(tab, input)),
            );
            None
        }
        Parsed::MissionOverlay(input) => {
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::MissionOverlay::with_input(input)),
            );
            None
        }
        Parsed::AuditOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Audit);
            None
        }
        Parsed::Run(Verb::Onboarding) => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Onboarding);
            None
        }
        Parsed::Run(Verb::Merge(args)) => {
            merge_child(app, &args.branch);
            None
        }
        // `/goal` and `/plan` write the session's goal file and then open the
        // overlay on the row they just wrote, so the screen and the store
        // cannot describe two different states.
        Parsed::Run(Verb::Goal(args)) => {
            open_goal(app, ctx, args.condition.as_deref());
            None
        }
        Parsed::Run(Verb::Plan(args)) => {
            // `--disable` keeps the overlay-only behaviour: the stored
            // plan opens and the mode gating the next turn does not move.
            open_plan(
                app,
                ctx,
                args.name.as_deref(),
                args.step.as_deref(),
                !args.disable,
            );
            None
        }
        // Destructive verbs are answered on the TUI's own surface. The CLI's
        // prompt would print inside the composer (that is exactly how
        // `/uninstall` broke), so the verb is parked and the modal asks.
        Parsed::Run(Verb::Install(args)) if !args.force => {
            let dir = crate::update_cmd::default_install_dir()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|_| "the default install directory".to_string());
            app.pending_consent = Some(PendingConsent {
                line: line.clone(),
                body: format!(
                    "Install this build outside the workspace?\n\n  destination  {dir}\n  files        memnoth, mn, memnoth-mcp\n\nVault, sessions and audit logs are not touched.\n\n  y install   ·   n / esc cancel"
                ),
                verb: Verb::Install(args),
            });
            None
        }
        Parsed::Run(Verb::Uninstall(args)) if !args.yes && !args.dry_run => {
            let dir = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|dir| dir.display().to_string()))
                .unwrap_or_else(|| "the install directory".to_string());
            app.pending_consent = Some(PendingConsent {
                line: line.clone(),
                body: format!(
                    "Uninstall memnoth from this directory?\n\n  directory  {dir}\n  removes    memnoth, mn, memnoth-mcp, shell completions\n  keeps      your vault, sessions, and audit logs\n\nIf this session is running from there, removal finishes after it exits.\n\n  y uninstall   ·   n / esc cancel"
                ),
                // The modal *is* the confirmation. Passing the verb through
                // with `yes = false` would make `execute_uninstall` ask a
                // second time, on stdin, over the alternate screen — the
                // exact bug this box replaces.
                verb: Verb::Uninstall(crate::cli::UninstallArgs { yes: true, ..args }),
            });
            None
        }
        Parsed::Run(Verb::Compact(args)) => {
            start_compact(app, ctx, store, session, &line, args.focus.as_deref());
            None
        }
        Parsed::Run(verb) => {
            run_verb(app, ctx, &line, verb);
            None
        }
        Parsed::TeamsOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Teams);
            None
        }
        Parsed::OrganizationOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Organization);
            None
        }
        Parsed::KeyCreate {
            name,
            scope,
            project,
            expires_in_days,
            never_expires,
        } => {
            // The flags that were typed are the form's starting values: a typed
            // flag is never silently dropped on the way to another screen.
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::KeyCreateOverlay::seeded(
                    name,
                    scope,
                    project,
                    expires_in_days,
                    never_expires,
                )),
            );
            None
        }
        Parsed::Invite { email, role } => {
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::InviteOverlay::seeded(email, role)),
            );
            None
        }
        Parsed::Ask(words) => {
            // A prompt typed on the brief opens a fresh conversation, always.
            // The brief is drawn over the resumed file — that is what keeps its
            // history one `esc` away — so answering here filed the new question
            // into a conversation the person had only glanced at. The loop owns
            // the session file, so the line is parked with the switch and
            // replayed once the fresh session exists.
            if prompt_wants_fresh_chat(app) {
                app.pending_session = Some(SessionSwitch::New(String::new()));
                app.pending_prompt = Some(line);
                return None;
            }
            ask(app, ctx, store, session, &line, &words)
        }
        Parsed::Search(words) => {
            local_search(app, ctx, store, session, &line, &words);
            None
        }
        Parsed::Shell(cmd) => {
            run_shell(app, ctx, &cmd);
            None
        }
        Parsed::Init => {
            run_init(app, ctx);
            None
        }
        Parsed::Memory => {
            run_memory(app, ctx);
            None
        }
        Parsed::MemoryOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Memory);
            None
        }
        Parsed::Help => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Help);
            None
        }
        Parsed::StatsOverlay => {
            let snapshot = crate::stats::collect(ctx);
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::stats::StatsOverlay::new(snapshot)),
            );
            None
        }
        Parsed::UsageReport { json } => {
            let text = crate::tui::commands::usage::render(
                session,
                app.context_window_size,
                &app.context_model,
                &app.context_provider,
                app.context_window_source.as_deref(),
                app.reasoning_effort.as_deref(),
                json,
            );
            app.push(EntryRole::Answer, text);
            None
        }
        Parsed::ModelsOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Models);
            None
        }
        Parsed::McpsOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Mcps);
            None
        }
        Parsed::LiveOverlay => {
            // `/live` is the Mcps screen preset to its traffic tab, not a
            // second overlay kind: one surface, two doors.
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::McpsOverlay::with_live()),
            );
            None
        }
        Parsed::ThemePicker => {
            open_overlay(app, crate::tui::overlays::OverlayKind::ThemePicker);
            None
        }
        Parsed::Mode(mode) => {
            let mode = mode.unwrap_or_else(|| app.mode.cycle());
            let saved = app.set_mode(mode);
            app.push(
                EntryRole::Info,
                format!(
                    "{} mode · refuses {}{}",
                    mode.heading(),
                    mode.refusal(),
                    if saved {
                        " · saved"
                    } else {
                        " · this session only"
                    }
                ),
            );
            None
        }
        Parsed::Autonomy(level) => {
            let level = level.unwrap_or_else(|| app.autonomy.cycle());
            let saved = app.set_autonomy(level);
            app.push(
                EntryRole::Info,
                format!(
                    "Autonomy {} · {}{}",
                    level.as_str(),
                    level.label(),
                    if saved {
                        " · saved"
                    } else {
                        " · this session only"
                    }
                ),
            );
            None
        }
        Parsed::Thinking(view) => {
            // A bare `/thinking` cycles; the row names what it landed on, so the
            // cycle explains itself without a second command.
            let view = view.unwrap_or_else(|| app.thinking_view.cycle());
            let saved = app.set_thinking(view);
            app.push(
                EntryRole::Info,
                format!(
                    "Thinking display: {}{}",
                    view.label(),
                    if saved {
                        " · saved"
                    } else {
                        " · this session only"
                    }
                ),
            );
            None
        }
        Parsed::Detail(mode) => {
            let mode = mode.unwrap_or_else(|| app.detail_mode.cycle());
            let saved = app.set_detail_mode(mode);
            app.push(
                EntryRole::Info,
                format!(
                    "Transcript detail: {}{}",
                    mode.label(),
                    if saved {
                        " — saved"
                    } else {
                        " — this session only"
                    }
                ),
            );
            None
        }
        Parsed::Dossier(open) => {
            let next = open.unwrap_or(!app.dossier);
            if next && app.screen_width < 110 {
                open_overlay(app, crate::tui::overlays::OverlayKind::Dossier);
                return None;
            }
            let saved = if next {
                app.active_pane = 0;
                app.pane_layout = 0;
                app.set_dossier(true)
            } else {
                app.set_dossier(false)
            };
            app.push(
                EntryRole::Info,
                format!(
                    "Case File rail: {}{}",
                    if next { "on" } else { "off" },
                    if saved {
                        " — saved"
                    } else {
                        " — this session only"
                    }
                ),
            );
            None
        }
        Parsed::ThemePalette(palette) => {
            crate::tui::theme::init_palette(palette);
            app.theme = palette.theme();
            app.config.ui.get_or_insert_default().theme = Some(palette.id().to_string());
            let saved = app.config.save(&app.config_path).is_ok();
            app.push(
                EntryRole::Info,
                format!(
                    "Theme set to {}{}",
                    palette.label(),
                    if saved {
                        " · saved"
                    } else {
                        " · this session only"
                    }
                ),
            );
            None
        }
        Parsed::Tasks(command) => {
            run_tasks(app, ctx, command);
            None
        }
        Parsed::SearchOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Search);
            None
        }
        Parsed::ContextOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Context);
            None
        }
        Parsed::DiffOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Diff);
            None
        }
        Parsed::RewindOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Rewind);
            None
        }
        Parsed::PermissionsOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Permissions);
            None
        }
        Parsed::FeedbackOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Feedback);
            None
        }
        Parsed::IssueOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Issue);
            None
        }
        Parsed::ConnectOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Connect);
            None
        }
        Parsed::Login => {
            start_login(app, ctx);
            None
        }
        Parsed::Logout => {
            sign_out(app, ctx);
            None
        }
        Parsed::PaletteOverlay => {
            // The inline dropdown is the one command surface: /palette puts
            // a bare "/" in the prompt and sync_slash opens the dropdown
            // over it — the same state typing "/" produces.
            app.input = "/".to_string();
            app.cursor = 1;
            app.sync_slash();
            None
        }
        Parsed::Onboarding => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Onboarding);
            None
        }
        Parsed::CommandsOverlay => {
            // /commands folds into Help: its Commands tab lists the same
            // projection rows, so there is no second browser to keep.
            open_overlay(app, crate::tui::overlays::OverlayKind::Help);
            None
        }
        Parsed::Info(message) => {
            app.push(EntryRole::Info, message);
            None
        }
        Parsed::TerminalVerb(verb) => {
            app.push(
                EntryRole::Info,
                crate::tui::app::terminal_verb_message(&verb),
            );
            None
        }
        Parsed::Usage(message) => {
            // A known command with the wrong arguments: the usage line is the
            // answer, and the session stays open so it can be retyped.
            app.push(EntryRole::Info, message);
            None
        }
        Parsed::Unknown(message) => {
            app.push(EntryRole::Error, message);
            None
        }
    }
}
/// `/tasks` and the keys the focused rail uses.
///
/// Every branch leaves a transcript line behind: a job that started silently
/// is one the person has to go looking for, and a cancel that did nothing must
/// say which of those two things happened.
fn run_tasks(app: &mut App, ctx: &AppContext, command: TasksCommand) {
    match command {
        TasksCommand::Show => app.toggle_tasks(),
        // A background job is the same command as `!cmd` with a different
        // destination, so it goes through the same rule set. The rail showed the
        // argv before; it did not ask anyone about it, and "in the background"
        // is not a permission.
        TasksCommand::Run(command) => match decide_shell(ctx, &command) {
            Ok(RuleDecision::Allow { .. }) => start_job(app, ctx, &command),
            Ok(RuleDecision::Deny { reason, rule }) => app.push(
                EntryRole::Error,
                format!(
                    "denied: {} (rule: {})\n  the job was not started",
                    reason, rule
                ),
            ),
            Ok(RuleDecision::Ask {
                reason,
                rule,
                destructive,
                kind,
            }) => {
                app.pending_shell = Some(PendingShell {
                    command,
                    decision: RuleDecision::Ask {
                        reason,
                        rule,
                        destructive,
                        kind,
                    },
                    background: true,
                });
            }
            Err(error) => app.push(
                EntryRole::Error,
                format!("sandbox: {error:#}\n  the job was not started"),
            ),
        },
        TasksCommand::Status => {
            app.sync_jobs();
            app.push(EntryRole::Info, app.jobs.status_text());
        }
        TasksCommand::Logs(id) => {
            app.sync_jobs();
            match id.or_else(|| app.tasks_pane.selected_task_id()) {
                Some(id) => push_job_logs(app, &id),
                None => app.push(
                    EntryRole::Info,
                    "no background jobs — /tasks run <command> starts one".to_string(),
                ),
            }
        }
        TasksCommand::Cancel(id) => cancel_job(app, &id),
    }
}

/// Start a command as a background job, under the same policy and boundary as
/// `!cmd`.
fn start_job(app: &mut App, ctx: &AppContext, command: &str) {
    let launch = launch_shell(ctx, command);
    say_if_unconfined(app, &launch.confinement);
    let started = app
        .jobs
        .start_with(&launch.program, &launch.args, command, &ctx.root);
    match started {
        Ok(id) => {
            app.sync_jobs();
            app.focus_pane(2);
            app.push(
                EntryRole::Info,
                format!("started {id}: {command}\n  /tasks logs {id} · /tasks cancel {id}"),
            );
        }
        Err(error) => app.push(EntryRole::Error, format!("{error:#}")),
    }
}

/// Print the tail of one job into the transcript.
fn push_job_logs(app: &mut App, id: &str) {
    let Some(job) = app.jobs.get(id) else {
        app.push(EntryRole::Error, format!("no job {id}"));
        return;
    };
    let tail = job.tail(40);
    let text = if tail.is_empty() {
        format!("{} · {} · no output yet", id, job.status.label())
    } else {
        format!("{} · {}\n{}", id, job.status.label(), tail.join("\n"))
    };
    app.push(EntryRole::Answer, text);
}

/// Stop one job, reporting which of "stopped" and "already finished" happened.
fn cancel_job(app: &mut App, id: &str) {
    match app.jobs.cancel(id) {
        Ok(true) => {
            app.sync_jobs();
            app.push(EntryRole::Info, format!("cancelled {id}"));
        }
        Ok(false) => app.push(EntryRole::Info, format!("{id} has already finished")),
        Err(error) => app.push(EntryRole::Error, format!("{error:#}")),
    }
}

/// Put the dropdown's highlighted command into the prompt.
///
/// A command that takes an argument stops with a trailing space rather than
/// being submitted and rejected for the one it is missing. Returns whether the
/// line should be run now, or `None` when nothing matched.
fn accept_slash(app: &mut App) -> Option<bool> {
    let (line, submit) = app.slash.accept()?;
    // The pick is the whole line, space included: a command that needs an
    // argument already carries the room for it, and a directory keeps its own
    // slash instead.
    app.input = line;
    app.cursor = app.input.chars().count();
    Some(submit)
}

/// Begin the device flow on a worker thread.
///
/// The poll blocks for up to a minute while someone finishes in the browser, so
/// it cannot run on the frame: a frozen screen reads as a hang. The code and
/// the URL arrive over the channel and land in the transcript.
/// End a pending sign-in. The waiting thread answers within a tick.
///
/// Two keys reach this: esc where the prompt has nothing else for it, and
/// `/login` a second time, which cancels in every state — a half-typed line and
/// a running turn both own esc and would otherwise leave no way out.
fn stop_signin(app: &mut App) {
    app.login_cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
    app.push(EntryRole::Info, "cancelling sign in…".to_string());
}

fn start_login(app: &mut App, ctx: &AppContext) {
    if app.login_busy {
        stop_signin(app);
        return;
    }
    if let Some(account) = &app.account {
        app.push(
            EntryRole::Info,
            format!(
                "{} · /logout first to use another account",
                login::status_line(Some(account))
            ),
        );
        return;
    }
    app.login_busy = true;
    app.login_started = Some(std::time::Instant::now());
    // A fresh flag per attempt: the previous one may still be set.
    app.login_cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.push(
        EntryRole::Info,
        "sign in: asking memnoth cloud for a one-time code…".to_string(),
    );
    login::start(
        ctx.clone(),
        "memnoth-cli".to_string(),
        app.login_tx.clone(),
        app.login_cancel.clone(),
    );
}

/// Forget this machine's credentials, revoking the token best-effort.
///
/// The verb is the same one `mn auth logout` runs, so the two doors cannot
/// disagree about what signing out clears.
fn sign_out(app: &mut App, ctx: &AppContext) {
    let verb = Verb::Auth(crate::cli::AuthArgs {
        action: crate::cli::AuthCommand::Logout(crate::cli::AuthLogoutArgs {}),
    });
    match crate::commands::execute(ctx, &verb) {
        Ok(outcome) => {
            app.account = None;
            let note = if outcome.data["was_logged_in"] == false {
                "not signed in — nothing to sign out"
            } else {
                "signed out"
            };
            app.push(EntryRole::Info, note.to_string());
        }
        Err(error) => app.push(EntryRole::Error, format!("sign out: {error:#}")),
    }
}

/// Put one overlay on the stack.
///
/// Every slash command that opens a modal comes through here, so "opening an
/// overlay" has exactly one definition.
fn open_overlay(app: &mut App, kind: crate::tui::overlays::OverlayKind) {
    // Opening is also reading: the model browser loads the catalogue, the
    // connect screen reads the keys, the team picker asks the org. None of them
    // can do that from `show`, which has no `App`.
    crate::tui::overlays::present(app, crate::tui::overlays::create_overlay(kind));
}

/// `/compact [focus]` in a live session: checkpoint on the worker thread,
/// summarise through the configured model with no tools, then show one calm
/// card in chat and replace the live session's history with the summary plus
/// the exact tail. The card is created immediately so the screen animates
/// while the model works; `finish_verb` applies the result on the UI thread.
fn start_compact(
    app: &mut App,
    ctx: &AppContext,
    store: &SessionStore,
    session: &Session,
    prompt: &str,
    focus: Option<&str>,
) {
    app.push(crate::tui::app::EntryRole::User, prompt);
    app.clear_follow_ups();
    if let Some(running) = app.running_verb.clone() {
        app.push(
            crate::tui::app::EntryRole::Info,
            format!("still running: {running} — wait for it, or quit and start again"),
        );
        return;
    }
    if session.messages.is_empty() {
        app.push(
            crate::tui::app::EntryRole::Info,
            "nothing to compact yet — ask something first",
        );
        return;
    }
    if !session.incognito
        && let Err(error) = store.save(session)
    {
        app.push(
            crate::tui::app::EntryRole::Error,
            format!("compact needs the session on disk before checkpointing: {error:#}"),
        );
        return;
    }
    app.running_verb = Some(prompt.to_string());
    app.note_verb(prompt);
    app.progress_lines.clear();
    app.progress_hidden = false;

    let before = session.messages.len();
    let live = crate::tui::app::Entry {
        role: crate::tui::app::EntryRole::Compaction,
        text: String::new(),
        at_ms: crate::session::now_ms(),
        live: true,
        expanded: false,
        group_expanded: false,
        group_touched: false,
        agent_failed: false,
        agent_run_id: None,
        duration_ms: None,
        stats: None,
        turn_detail: None,
        tool_call_id: None,
        tool_detail: Some(format!(
            "summarizing {before} messages · keeping the last {} exact",
            crate::tui::commands::compact::KEEP_TAIL
        )),
        tool_name: None,
        card: None,
        follow_ups: Vec::new(),
    };
    app.entries.push(live);
    app.home_visible = false;
    app.follow = true;
    app.touch_visual();

    let snapshot = session.clone();
    let focus = focus.map(str::to_string);
    let ctx = ctx.clone();
    let prompt_owned = prompt.to_string();
    let tx = app.verb_tx.clone();
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let result = crate::tui::commands::compact::compact_live(&ctx, &snapshot, focus.as_deref())
            .map(|mut compacted| {
                compacted.elapsed_ms = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
                compacted
            });
        let (outcome, compacted) = match result {
            Ok(compacted) => (
                Ok(crate::output::Outcome::new(
                    "compact",
                    compacted.summary.clone(),
                    serde_json::json!({
                        "verb": "compact",
                        "available": true,
                        "session": snapshot.id,
                        "before_messages": compacted.before_messages,
                        "kept_messages": compacted.kept_messages,
                        "checkpoint": compacted.checkpoint_snapshot,
                        "checkpoint_seq": compacted.checkpoint_seq,
                        "checkpoint_name": compacted.checkpoint_name,
                        "context_after": compacted.context_after,
                    }),
                )),
                Some(Box::new(compacted)),
            ),
            Err(error) => (Err(format!("{error:#}")), None),
        };
        let _ = tx.send(crate::tui::app::VerbDone {
            prompt: prompt_owned,
            result: outcome,
            directory: None,
            compacted,
        });
    });
}

/// Apply a finished live compaction: replace history, append the loss record,
/// save the session and settle the card in place with its token totals.
fn finish_compaction(
    app: &mut App,
    store: &SessionStore,
    session: &mut Session,
    compacted: crate::tui::commands::compact::TuiCompaction,
) {
    app.running_verb = None;
    app.verb_row = None;
    session.messages = compacted.messages.clone();
    if let Some(loss) = compacted.loss.clone()
        && let Err(error) = crate::compaction_loss::append_records_to_session(session, &[loss])
    {
        app.push(
            crate::tui::app::EntryRole::Error,
            format!("the compaction loss record was not saved to the session: {error:#}"),
        );
    }
    if let Err(error) = store.save(session) {
        app.push(
            crate::tui::app::EntryRole::Error,
            format!("compacted context was applied in memory but not saved: {error:#}"),
        );
    }
    app.context_window_used = Some(compacted.context_after);
    app.context_compaction_used = Some((session.id.clone(), compacted.context_after));
    let elapsed = compacted.elapsed_ms.max(0);
    let now = crate::session::now_ms();
    let stats = crate::tui::app::compaction_stats(
        compacted.input_tokens,
        compacted.output_tokens,
        compacted.input_estimated,
        compacted.output_estimated,
    );
    if let Some(index) = app
        .entries
        .iter()
        .rposition(|entry| entry.role == crate::tui::app::EntryRole::Compaction && entry.live)
    {
        let entry = &mut app.entries[index];
        entry.live = false;
        entry.at_ms = now.saturating_sub(elapsed);
        entry.duration_ms = Some(elapsed);
        entry.stats = Some(stats);
        entry.text = compacted.summary.clone();
        entry.tool_detail = None;
        entry.expanded = false;
    } else {
        app.push(
            crate::tui::app::EntryRole::Compaction,
            compacted.summary.clone(),
        );
        if let Some(entry) = app.entries.last_mut() {
            entry.at_ms = now.saturating_sub(elapsed);
            entry.duration_ms = Some(elapsed);
            entry.stats = Some(stats);
        }
    }
    app.touch_visual();
}

/// Run a verb without stopping the screen.
///
/// Every verb that reaches here talks to a store, a graph or a cloud, and any of
/// those can take long enough that a frozen frame is indistinguishable from a
/// hang. The work therefore runs on a thread and reports over a channel the run
/// loop drains: `/stats` used to block for up to a minute on two cloud calls.
fn run_verb(app: &mut App, ctx: &AppContext, prompt: &str, verb: Verb) {
    // Theme and screen reader are app state, not work: there is nothing to wait
    // for, and a thread would only make them land a frame late.
    match &verb {
        Verb::SetTheme(palette) => {
            app.theme = palette.theme();
            // Make the switch visible now, not on the next launch: every
            // renderer reads the process-wide palette via tokens().
            crate::tui::theme::init_palette(*palette);
            // The preference outlives the session: a theme chosen in the TUI is
            // the same `[ui] theme` a plain `mn` start reads. A read-only config
            // leaves the choice in force for this session and says so.
            app.config.ui.get_or_insert_default().theme = Some(palette.id().to_string());
            let saved = app.config.save(&app.config_path).is_ok();
            app.push(
                EntryRole::Info,
                format!(
                    "Theme set to {}{}",
                    palette.label(),
                    if saved {
                        " · saved"
                    } else {
                        " · this session only"
                    }
                ),
            );
            return;
        }
        Verb::SetScreenReader(mode) => {
            app.screen_reader = *mode;
            app.refresh_motion();
            app.config.ui.get_or_insert_default().screen_reader = Some(mode.as_str().to_string());
            let saved = app.config.save(&app.config_path).is_ok();
            app.push(
                EntryRole::Info,
                format!(
                    "Screen reader mode set to {:?}{}",
                    mode,
                    if saved {
                        " · saved"
                    } else {
                        " · this session only"
                    }
                ),
            );
            return;
        }
        _ => {}
    }

    app.push(EntryRole::User, prompt);
    // One at a time: two verbs in flight would interleave their answers in a
    // transcript where each entry is filed against the line that asked.
    if let Some(running) = app.running_verb.clone() {
        app.push(
            EntryRole::Info,
            format!("still running: {running} — wait for it, or quit and start again"),
        );
        return;
    }
    app.running_verb = Some(prompt.to_string());
    app.note_verb(prompt);
    app.progress_lines.clear();
    app.progress_hidden = false;

    let ctx = ctx.clone();
    let prompt = prompt.to_string();
    let tx = app.verb_tx.clone();
    let progress_tx = app.progress_tx.clone();
    // Read before the verb is moved into the worker: a failed list has to know
    // which page it was trying to open.
    let directory = directory_tab(&verb);
    std::thread::spawn(move || {
        let mut ctx = ctx;
        ctx.progress_tx = Some(progress_tx);
        let result = crate::commands::execute(&ctx, &verb).map_err(|error| format!("{error:#}"));
        let _ = tx.send(crate::tui::app::VerbDone {
            prompt,
            result,
            directory,
            compacted: None,
        });
    });
}

/// The directory tab a list verb opens.
///
/// `/projects` and `/teams` open the same tabbed directory `/org` does, and
/// naming the tab in one place keeps the success and failure paths from drifting:
/// a list that answered opened it from the answer, a list that could not reach
/// the cloud opens it anyway.
fn directory_tab(verb: &Verb) -> Option<crate::tui::overlays::DirectoryTab> {
    use crate::tui::overlays::DirectoryTab;
    match verb {
        Verb::Projects(args) if matches!(args.action, crate::cli::ProjectsCommand::List(_)) => {
            Some(DirectoryTab::Projects)
        }
        Verb::Teams(args) if matches!(args.action, crate::cli::TeamsCommand::List(_)) => {
            Some(DirectoryTab::Teams)
        }
        _ => None,
    }
}

/// Show a verb's answer, and file it against the line that asked for it.
fn finish_verb(app: &mut App, store: &SessionStore, session: &mut Session, done: VerbDone) {
    app.running_verb = None;
    app.verb_row = None;
    // A verb answer is not an agent turn; any offers on screen belong to an
    // older answer and must not survive this one.
    app.clear_follow_ups();
    // Progress belongs to the operation, not to history: collapse it and let
    // the single final answer carry the outcome.
    app.progress_lines.clear();
    app.progress_hidden = false;
    if let Some(compacted) = done.compacted {
        finish_compaction(app, store, session, *compacted);
        return;
    }
    match done.result {
        Ok(outcome) => {
            let text = answer_with_next(&outcome.text, &outcome.data);
            refresh_filing(app, &outcome);

            // A successful update makes the notice on the home screen stale in
            // this very session. The cache is written by the update itself;
            // this clears the copy already painted in the masthead.
            if outcome.command == "update"
                && outcome.data["installed_version"].is_string()
                && let Some(home) = &mut app.home
            {
                home.update_available = None;
            }
            // A `/keymap` change lands in the file on its thread; reload it
            // here so the very next press uses it, in this session.
            if outcome.command == "keymap" {
                reload_keymap(app);
            }

            // A list-shaped answer opens a window rather than flattening a table
            // into prose. It renders the same `data` the pipe gets, so the two
            // doors cannot disagree about what the verb found; the full text is
            // still what the session file keeps, so a resume reads as before.
            let directory = match outcome.command {
                "projects.list" => {
                    crate::tui::overlays::project_browser::ProjectBrowserOverlay::from_answer(
                        &outcome.data,
                    )
                    .map(crate::tui::overlays::DirectoryOverlay::with_projects)
                }
                "teams.list" => crate::tui::overlays::TeamsOverlay::from_answer(&outcome.data)
                    .map(crate::tui::overlays::DirectoryOverlay::with_teams),
                _ => None,
            };
            match directory {
                Some(overlay) => {
                    crate::tui::overlays::present(app, Box::new(overlay));
                    app.push(
                        EntryRole::Answer,
                        if outcome.command == "teams.list" {
                            "teams · browse and inspect; Enter opens a team\n  full-screen directory opened · esc returns to chat".to_string()
                        } else {
                            "projects · browse and inspect; Ctrl+Enter uses a project for this chat\n  full-screen directory opened · esc returns to chat".to_string()
                        },
                    );
                    persist(app, store, session, &done.prompt, &text);
                }
                None => match crate::tui::overlays::popover::PopoverOverlay::for_answer(
                    outcome.command,
                    &outcome.data,
                ) {
                    Some(spec) => {
                        let summary = spec.transcript_line();
                        crate::tui::overlays::present(
                            app,
                            Box::new(crate::tui::overlays::PopoverOverlay::new(spec)),
                        );
                        app.push(
                        EntryRole::Answer,
                        format!(
                            "{summary}\n  opened in a window — up/down to browse, enter to act, esc to close"
                        ),
                    );
                        persist(app, store, session, &done.prompt, &text);
                    }
                    None => {
                        app.push(EntryRole::Answer, text.clone());
                        persist(app, store, session, &done.prompt, &text);
                    }
                },
            }
        }
        Err(text) => {
            // A list verb that could not reach the cloud still opens the page it
            // was asked for. The tab fetches for itself and reports the failure
            // there, with Ctrl+R to retry, which is what `/org` has always done;
            // leaving only the error in the transcript gave the person no
            // directory and no way back to one.
            match done.directory {
                Some(tab) => {
                    crate::tui::overlays::present(
                        app,
                        Box::new(crate::tui::overlays::DirectoryOverlay::opening(tab)),
                    );
                    app.push(
                        EntryRole::Error,
                        format!(
                            "{} unavailable · full-screen directory opened\n  {text}\n  Ctrl+R retries · esc returns to chat",
                            tab.label()
                        ),
                    );
                }
                None => {
                    // A failed `/compact` removes its live card; the error row
                    // below is the whole story, not a spinner that never stops.
                    if let Some(index) = app
                        .entries
                        .iter()
                        .rposition(|entry| entry.role == EntryRole::Compaction && entry.live)
                    {
                        app.entries.remove(index);
                    }
                    app.push(EntryRole::Error, text.clone());
                }
            }
            persist(app, store, session, &done.prompt, &format!("error: {text}"));
        }
    }
}

/// Point the rail at what a projects verb just stored.
///
/// The rail is where a person sees which project their sessions are filed under,
/// so `/projects use acme` has to change it in the same breath rather than at the
/// next launch. The answer already carries the project it wrote, which is what
/// keeps this off the network: [`crate::projects::filed_under`] resolves a name
/// from the org, and a round trip here would put the cloud in front of the next
/// frame.
fn refresh_filing(app: &mut App, outcome: &crate::output::Outcome) {
    let name = outcome
        .data
        .get("project")
        .and_then(|project| project.get("name"))
        .and_then(|name| name.as_str());
    app.project = match outcome.command {
        "projects.use" => outcome
            .data
            .get("project_id")
            .and_then(|id| id.as_str())
            .map(|id| match name {
                Some(name) => format!("{name} ({id})"),
                None => id.to_string(),
            }),
        // A delete that cleared this machine's choice leaves nothing to name; a
        // delete of any other project left the choice alone.
        "projects.delete"
            if outcome.data.get("unset").and_then(|unset| unset.as_bool()) == Some(true) =>
        {
            None
        }
        _ => return,
    };
}

/// The answer plus the commands it suggests, rewritten to run in this session.
///
/// Commands emit `memnoth vault …`; here the same line is `/vault …`, so the
/// suggestion can be typed without the reader translating it first.
fn answer_with_next(text: &str, data: &serde_json::Value) -> String {
    let next: Vec<String> = crate::output::next_commands(data)
        .into_iter()
        .map(|command| match command.strip_prefix("memnoth ") {
            Some(rest) => format!("/{rest}"),
            None => command.to_string(),
        })
        .collect();
    if next.is_empty() {
        return text.to_string();
    }
    let mut out = text.trim_end().to_string();
    out.push_str("\n\nnext\n");
    for command in next {
        out.push_str("  ");
        out.push_str(&command);
        out.push('\n');
    }
    out
}

/// A plain question: a model turn when one is configured, the two stores when
/// one is not.
fn ask(
    app: &mut App,
    ctx: &AppContext,
    store: &SessionStore,
    session: &mut Session,
    prompt: &str,
    words: &[String],
) -> Option<Busy> {
    // `app.config`, not `ctx.config`: the screens write the app's copy and save
    // it, so a model picked in `/models` is the model the next turn uses. Reading
    // the startup snapshot here is what used to make a switch need a restart.
    match provider::Settings::load(&app.config) {
        Ok(settings) if settings.ready() => start_turn(app, ctx, session, prompt, settings),
        Ok(settings) => {
            app.push(
                EntryRole::Info,
                // The session screen has the fix on a key: `/models` lists the
                // providers, and entering a model on one with no key asks for
                // it right there. A shell command is for the shell.
                format!(
                    "no model key ({}): answering from the vault and the code graph.\n  \
                     /models connects one — enter on a model and paste its key; alt+p lists providers.",
                    settings.key_hint()
                ),
            );
            local_search(app, ctx, store, session, prompt, words);
            None
        }
        Err(error) => {
            // A broken provider config must be visible, and must not cost the
            // person the answer the local stores can give right now.
            app.push(
                EntryRole::Error,
                format!("model config: {error:#}\n  answering from the stores instead"),
            );
            local_search(app, ctx, store, session, prompt, words);
            None
        }
    }
}

/// The identity written into a turn's receipt.
///
/// `Kind` is the wire shape, so using it alone would merge every
/// OpenAI-compatible gateway into one row. The preset name is stable across
/// endpoints and is what the credential is stored under.
fn receipt_provider_id(settings: &provider::Settings) -> String {
    settings
        .provider_name
        .clone()
        .unwrap_or_else(|| settings.kind.name().to_string())
}

/// Start a model turn on a worker thread.
///
/// The worker owns a clone of the context (paths only), the settings and the
/// transcript excerpt; it never touches `Session`, the session file or the
/// terminal. That is what keeps the UI responsive and the session file
/// single-writer.
fn start_turn(
    app: &mut App,
    ctx: &AppContext,
    session: &Session,
    prompt: &str,
    settings: provider::Settings,
) -> Option<Busy> {
    app.push(EntryRole::User, prompt);
    // A new turn invalidates the offers under the previous answer: a late
    // result must never land on a question the person asked afterwards.
    app.clear_follow_ups();
    // Taken before the worker starts: the turn owns these bytes, and a second
    // turn must not silently resend what the first already carried.
    let attachments = std::mem::take(&mut app.attachments);
    app.turn_started_ms = crate::session::now_ms();
    // A failed turn may have left its stream indices pointing at entries
    // that are never going to finish; a new turn starts its own segments.
    app.stream_answer = None;
    app.stream_answer_first = None;
    app.stream_think = None;
    app.stream_reasoning_boundary = None;
    app.busy = true;

    // A window of the conversation, not all of it: eight exchanges are enough
    // for follow-ups, and a resume of a long session must not hammer the model
    // with the whole file.
    // The compacted summary is the one System row that must reach the
    // provider; it rides as the first user context turn, with the last eight
    // exchanges after it, so compaction survives the following turns instead
    // of falling out of the window.
    let mut history: Vec<provider::Exchange> = Vec::new();
    if let Some(summary) = session.messages.iter().find(|message| {
        message.role == Role::System && message.content.starts_with("Compacted summary of ")
    }) {
        history.push(provider::Exchange {
            role: Role::User,
            text: summary.content.clone(),
        });
    }
    let mut tail: Vec<provider::Exchange> = session
        .messages
        .iter()
        .filter(|message| matches!(message.role, Role::User | Role::Assistant))
        .map(|message| provider::Exchange {
            role: message.role,
            text: message.content.clone(),
        })
        .collect();
    tail.reverse();
    tail.truncate(8);
    tail.reverse();
    history.extend(tail);

    let model = settings.model.clone();
    // The preset name is the telemetry identity: `opencode-console` and
    // `opencode-go` both speak the `openai` wire, but collapsing them here
    // would merge two different lanes into one usage row.
    let provider_id = receipt_provider_id(&settings);
    let reasoning_effort = settings.reasoning_effort.clone();
    let context_provider = settings
        .provider_name
        .clone()
        .unwrap_or_else(|| settings.kind.name().to_string());
    let pricing = settings.pricing;
    let asked = prompt.to_string();
    let mode = app.mode;
    let autonomy = app.autonomy;
    app.turn_mode = Some(mode);
    // The mode reaches the model as a contract, not as a hint: the same words
    // the confirmation row uses, so what the person sees on screen and what the
    // model was told cannot drift. The check requirement is scoped here, at the
    // injection point, so a directory-only action does not send the model to
    // read build manifests before it creates a folder.
    let asked_on_worker = format!(
        "{}\n\nUser request: {asked}",
        scoped_directive(mode, autonomy)
    );
    let root = ctx.root.clone();
    let worker_ctx = ctx.clone();
    let (tx, rx) = mpsc::channel();
    let asker = tx.clone();
    // One token per turn: a clone rides the worker (toolbox + request loop),
    // the original stays on `Busy` for `discard_turn` to cancel.
    let cancel = provider::CancelToken::new();
    let worker_cancel = cancel.clone();

    // Counted before the worker starts: the transcript is read on this thread.
    // The id travels with the events so a socket consumer can file them under
    // the same session the screen is writing.
    let session_id = session.id.clone();
    let turn_id = session
        .messages
        .iter()
        .filter(|m| m.role == Role::User)
        .count();

    std::thread::spawn(move || {
        // Every write this turn attempts comes back through `asker` and stops
        // here until the screen answers.
        let approver: Box<dyn provider::Approver> = Box::new(PolicyApprover {
            screen: AskOnScreen { tx: asker },
            autonomy,
            mode,
            mode_decided: false,
            mode_refusal: None,
        });
        let sub_tx = tx.clone();
        let mut tools = provider::Toolbox::new(&worker_ctx)
            .with_approver(approver)
            .with_questioner(Box::new(ScreenQuestions { tx: tx.clone() }))
            .with_mode(mode, autonomy)
            .with_cancel_token(worker_cancel.clone())
            .with_turn_id(turn_id)
            .with_subagent_observer(Box::new(move |event| {
                let _ = sub_tx.send(TurnEvent::Subagent(event));
            }));
        let events = tx.clone();
        let mut emit = move |event: memnoth_harness_api::ApiEvent| {
            let _ = events.send(TurnEvent::Api(event));
        };
        // The transcript is driven by correlated ApiEvents. The old note
        // channel has no call identity and could reorder against results.
        let mut on_note = |_line: &str| {};
        let result = provider::run_turn_attached_with_cancel(
            &settings,
            &root,
            &history,
            &asked_on_worker,
            &attachments,
            None,
            &mut tools,
            &mut on_note,
            &session_id,
            &mut emit,
            worker_cancel,
        );
        // The screen needs the answer and what was written, not the toolbox:
        // the toolbox borrows this worker's context and cannot outlive it.
        let writes = tools.take_writes();
        let approvals = tools.take_approvals();
        let _ = tx.send(TurnEvent::Done(Box::new(
            result.map(|answer| (answer, writes, approvals)),
        )));
    });

    Some(Busy {
        rx,
        turn_id,
        prompt: asked,
        model,
        context_provider,
        provider_id,
        reasoning_effort,
        pricing,
        mode,
        cancel,
    })
}

/// Apply a finished turn: the answer, the accounting, and the session file.
fn settle(
    app: &mut App,
    store: &SessionStore,
    session: &mut Session,
    busy: &Busy,
    tools: usize,
    result: TurnOutcome,
) {
    // The session file is the resume path for the Deck too.
    app.turn_mode = None;
    app.sync_subagents(session);
    match result {
        Ok((answer, writes, approvals)) => {
            // Collect the turn's real facts BEFORE the receipts are moved into
            // the session. Nothing here calls a model, writes a file, or leaves
            // the app: it is a deterministic read of what the turn actually did.
            let mut facts = crate::tui::app::TurnFacts::default();
            for entry in app
                .entries
                .iter()
                .filter(|entry| entry.at_ms >= app.turn_started_ms && entry.tool_call_id.is_some())
            {
                let failed = matches!(
                    entry.role,
                    EntryRole::ToolFailed | EntryRole::ToolInterrupted
                );
                let name = entry
                    .text
                    .split(" · ")
                    .next()
                    .unwrap_or(&entry.text)
                    .trim()
                    .to_string();
                facts.tools.push((name, failed));
            }
            for write in &writes {
                facts.writes.push(write.path.clone());
            }
            let (input, output) = answer.usage();
            let elapsed = crate::session::now_ms() - app.turn_started_ms;
            let total = input.saturating_add(output);
            let beliefs = app
                .entries
                .iter()
                .filter(|entry| {
                    entry.at_ms >= app.turn_started_ms
                        && entry.tool_name.as_deref().is_some_and(|name| {
                            let name = name.to_ascii_lowercase();
                            name.starts_with("vault_")
                                && (name.contains("remember")
                                    || name.contains("add_fact")
                                    || name.contains("supersede")
                                    || name.contains("forget")
                                    || name.contains("correct"))
                        })
                })
                .count();
            let stats = crate::tui::app::turn_stats(elapsed, tools, total, answer.truncated);
            let detail = stats
                .as_ref()
                .map(|_| crate::tui::app::turn_detail(elapsed, output, tools, total, beliefs));
            // What was read is what was streamed: the finished turn replaces
            // the LAST answer segment with the authoritative answer. Tool and
            // thinking rows stay above it, so the transcript reads in the order
            // it happened. Anchoring on the FIRST segment used to promote the
            // answer above every tool call once the turn had used tools.
            let keeper = app
                .stream_answer
                .filter(|index| *index < app.entries.len())
                .or(app.stream_answer_first);
            let answer_index: Option<usize>;
            if let Some(keeper) = keeper
                && let Some(entry) = app.entries.get_mut(keeper)
            {
                entry.text = answer.text.clone();
                entry.stats = stats;
                entry.turn_detail = detail;
                let turn_start = app.turn_started_ms;
                // Remove the EARLIER answer segments from this turn, leaving the
                // final one (below the tool rows) as the single answer block.
                let extra: Vec<usize> = app
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(index, entry)| {
                        *index < keeper
                            && entry.role == crate::tui::app::EntryRole::Answer
                            && entry.at_ms >= turn_start
                    })
                    .map(|(index, _)| index)
                    .collect();
                let removed = extra.len();
                for index in extra.into_iter().rev() {
                    app.entries.remove(index);
                }
                // Every removed row was above the keeper, so its slot moves up.
                answer_index = keeper.checked_sub(removed);
            } else {
                app.push(EntryRole::Answer, answer.text.clone());
                if let Some(entry) = app.entries.last_mut() {
                    entry.stats = stats;
                    entry.turn_detail = detail;
                }
                answer_index = Some(app.entries.len() - 1);
            }
            app.touch_visual();
            app.finish_stream();
            // A clarification question's own options come first: they are the
            // answer to the question on screen, so they are offered whatever
            // the mode and however short the question is. Only when the answer
            // offers no menu do the turn's mode and facts decide the
            // suggestions: Ask, Plan and Review are read-only turns, so no
            // "run"/"commit" offer belongs on them, and a failed or empty
            // answer gets none either.
            let choices = crate::tui::app::clarification_choices(&answer.text);
            if !choices.is_empty() {
                app.set_follow_ups(answer_index, choices);
            } else if busy.mode.allows_writes()
                && !answer.text.trim().is_empty()
                && answer.text.trim().chars().count() >= 80
            {
                let offers = crate::tui::app::derive_followups(&facts);
                app.set_follow_ups(answer_index, offers);
            } else {
                app.clear_follow_ups();
            }
            // The file records the model that actually answered, so a resumed
            // session does not claim a model that never ran.
            session.model = busy.model.clone();
            session.account(input, output);

            // Add checkpoint for this turn
            let turn_id = session
                .messages
                .iter()
                .filter(|m| m.role == Role::User)
                .count();
            session.add_checkpoint(turn_id, format!("turn {}", turn_id));

            // Record write receipts from the turn
            for write in writes {
                session.record_write(write);
            }

            // And the decisions that authorised them. A write in the file with
            // no matching approval row is now a visible anomaly rather than the
            // normal state of every session.
            for approval in approvals {
                session.record_approval(approval);
            }

            // One receipt per turn is also what makes the pane's cost honest:
            // `Session::spend` sums priced receipts and counts the unpriced ones
            // separately, rather than treating an unknown price as free.
            session.record_receipt(TurnReceipt {
                at_ms: now_ms(),
                total_tokens: answer.context_tokens,
                // The prefix + tail uniquely identifies the prompt bytes the
                // model saw, so replay can reproduce them identically.
                prefix_hash: format!("{:016x}", answer.prefix_hash),
                layer_tokens: answer.layer_tokens,
                pieces: answer.pieces,
                input_tokens: input,
                context_window_used: answer.context_window_used,
                context_window_model: Some(busy.model.clone()),
                context_window_provider: Some(busy.context_provider.clone()),
                provider_id: Some(busy.provider_id.clone()),
                reasoning_effort: Some(
                    busy.reasoning_effort
                        .clone()
                        .unwrap_or_else(|| "provider default".to_string()),
                ),
                duration_ms: Some(elapsed.max(0) as u64),
                provider_requests: Some(answer.provider_requests),
                tool_calls: Some(tools.min(u32::MAX as usize) as u32),
                provider_reasoning_tokens: answer.reasoning_tokens,
                provider_cache_read_tokens: answer.cache_read_tokens,
                provider_cache_write_tokens: answer.cache_write_tokens,
                provider_usage_reported: Some(
                    answer.input_usage_reported || answer.output_usage_reported,
                ),
                provider_input_reported: Some(answer.input_usage_reported),
                provider_output_reported: Some(answer.output_usage_reported),
                output_tokens: output,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                cost_micros: busy
                    .pricing
                    .map(|pricing| pricing.cost_micros(input, output)),
                prompt: answer.prompt.clone(),
                turn_id: Some(turn_id),
            });
            // What this turn's compaction threw away is recorded beside the
            // receipt, stamped onto the session's existing loss chain so it
            // continues across saves instead of restarting each process.
            if let Err(error) = crate::compaction_loss::append_records_to_session(
                session,
                &answer.compaction_losses,
            ) {
                app.push(
                    EntryRole::Error,
                    format!(
                        "the compaction loss record for this turn was not saved to the session: {error:#}"
                    ),
                );
            }
            app.context_window_used = answer.context_window_used;
            app.context_compaction_used = None;
            persist(app, store, session, &busy.prompt, &answer.text);
        }
        Err(error) => {
            app.push(EntryRole::Error, format!("{error:#}"));
            app.clear_follow_ups();
            // The question is kept and the answer is empty: a failed turn has to
            // be visible on resume, not silently dropped.
            persist(app, store, session, &busy.prompt, "");
        }
    }
}
/// `/search`: the local answer, even when a model is configured.
fn local_search(
    app: &mut App,
    ctx: &AppContext,
    store: &SessionStore,
    session: &mut Session,
    prompt: &str,
    words: &[String],
) {
    app.push(EntryRole::User, prompt);
    app.clear_follow_ups();

    let vault = crate::commands::execute(
        ctx,
        &Verb::Vault(VaultArgs {
            action: VaultCommand::Recall {
                query: words.to_vec(),
                limit: 8,
                at: None,
            },
        }),
    )
    .map(|outcome| outcome.data)
    .map_err(|error| format!("{error:#}"));

    let graph = crate::commands::execute(
        ctx,
        &Verb::Kg(KgArgs {
            action: KgCommand::Search {
                query: words.to_vec(),
                limit: 8,
            },
        }),
    )
    .map(|outcome| outcome.data)
    .map_err(|error| format!("{error:#}"));

    let answer = combined_search_answer(&vault, &graph);
    app.push(EntryRole::Answer, answer.clone());
    persist(app, store, session, prompt, &answer);
}

/// Write the exchange, and report a failed write without losing the answer that
/// was already on screen.
fn persist(app: &mut App, store: &SessionStore, session: &mut Session, prompt: &str, answer: &str) {
    if let Err(error) = store.record(session, prompt, answer) {
        app.push(
            EntryRole::Error,
            format!("the answer above was not saved to the session: {error:#}"),
        );
    }
}

/// The startup screen. It names paths, not labels: the first support question
/// is always "which vault did it open" — and it puts what this workspace is
/// still missing at the top of `next`, so the screen is a next step rather than
/// a splash.
///
/// The first row that needs no setup is always in the list, even on a machine
/// where everything is missing: a briefing that only lists prerequisites tells
/// a new person the product does not work yet.
///
/// `session` is the conversation this process is recording. Its size is shown
/// rather than assumed absent: a launch always starts here, so the screen has
/// to say that `esc` opens something — and how much of it there is.
fn home(
    ctx: &AppContext,
    name: &str,
    graph: &GraphStatus,
    session: &Session,
    first_run: bool,
    remote: &[TeamUpdate],
    settings: &Result<provider::Settings, String>,
) -> Home {
    let turns = session.turns().len();
    let (model, model_ready) = model_state_from(settings);
    let identity = crate::auth::signed_in_identity();

    let mut facts = vec![Fact {
        label: "workspace",
        value: display_path(&ctx.root),
        state: HomeState::Ready,
    }];
    let vault = vault_fact(ctx);
    let vault_unreadable = vault.state == HomeState::Missing && ctx.vault_path.exists();
    facts.push(vault);
    // An indexed-but-never-built graph is no graph: it answered "up to
    // date" for a tree it holds nothing about, which read as all-good
    // while every graph question answered empty. A graph that was built
    // while the tree was empty is honestly empty (0 files, Ready) and
    // must not re-index on every landing. Counts always show once built;
    // staleness rides along instead of replacing them.
    let graph_empty = graph.indexed && !graph.built;
    facts.push(Fact {
        label: "graph",
        value: if !graph.indexed || graph_empty {
            "not indexed".to_string()
        } else if graph.wrong_root {
            "built from another root".to_string()
        } else {
            let mut value = format!(
                "{} files · {} symbols",
                thousands(graph.files),
                thousands(graph.symbols)
            );
            if graph.stale > 0 {
                let age = file_age(&ctx.graph_path)
                    .map(|age| format!(" · {age}"))
                    .unwrap_or_default();
                let bound = if graph.truncated { "+" } else { "" };
                value.push_str(&format!(" · {bound}{} stale{age}", graph.stale));
            }
            value
        },
        state: if !graph.indexed || graph_empty || graph.wrong_root {
            HomeState::Missing
        } else if graph.stale > 0 {
            HomeState::Stale
        } else {
            HomeState::Ready
        },
    });
    facts.push(Fact {
        label: "model",
        value: model.clone(),
        state: if model_ready {
            HomeState::Ready
        } else {
            HomeState::Missing
        },
    });

    let conversations = session_file_count(ctx);
    let mut sandbox_refused = false;
    match memnoth_sandbox::profiles::load_sandbox_config(&ctx.root).and_then(|config| {
        memnoth_sandbox::backend::BackendPlan::build(
            memnoth_sandbox::backend::OsBackend::host(),
            &memnoth_sandbox::profiles::ProfileName::Workspace,
            &ctx.root,
            &config,
        )
    }) {
        // No sandbox fact row makes the brief: on most machines the honest
        // value is some variant of "not enforced here", which read as noise
        // nobody could act on (reported as such). The full sandbox state
        // stays in `doctor`; a refused policy still earns its `/doctor`
        // step below.
        Ok(_) => {}
        Err(_) => {
            sandbox_refused = true;
        }
    }

    let mut steps: Vec<Step> = Vec::new();
    let mut setup = |command: &str, description: &str| {
        steps.push(Step {
            command: command.to_string(),
            description: description.to_string(),
            runnable: true,
        });
    };
    if !model_ready {
        setup("/model", "no model ready — configure a model for chat");
    }
    if should_index_for(graph) || graph_empty {
        setup(
            "/kg index",
            if graph.wrong_root {
                "graph built from another root — index this workspace from its own root"
            } else if graph.indexed && graph.stale > 0 {
                "graph stale — refresh stale files"
            } else {
                "graph not indexed — index this workspace"
            },
        );
    }
    if !ctx.vault_path.exists() {
        setup(
            "/vault init",
            "vault not initialized — start a local memory vault",
        );
    }
    if vault_unreadable {
        setup("/doctor", "vault unreadable — doctor names the cause");
    }
    if sandbox_refused {
        setup("/doctor", "sandbox policy refused — doctor names the cause");
    }
    steps.push(Step {
        command: "/search".to_string(),
        description: "answer from both stores, no model needed".to_string(),
        runnable: true,
    });
    // Only worth a row once there is something to come back to: a picker that
    // opens on one empty conversation is a door into an empty room.
    if conversations > 1 && steps.len() <= 2 {
        steps.push(Step {
            command: "/sessions".to_string(),
            description: "pick up a conversation you left".to_string(),
            runnable: true,
        });
    }

    Home {
        identity: identity_line(identity.as_ref(), name),
        facts,
        steps,
        // The board reports itself on every rebuild: a local read, no network,
        // and a sentence rather than an empty table when there is no account
        // or no activity.
        team: team_updates(ctx, identity.as_ref(), first_run, remote),
        // Turns, not messages: a briefing that says "6 earlier turns" for three
        // questions and three answers is off by the half people count.
        hidden_turns: turns,
        invitation: None,
        update_available: None,
    }
}

/// What the team board has to report, newest first.
///
/// The brief is drawn before the first command and after every one, so this
/// reads the local coordination room only: the file is already on disk and
/// nothing here waits on the cloud. A machine in no team says so in one row
/// instead of drawing an empty table, and the first launch says nothing — its
/// brief is a setup list.
fn team_updates(
    ctx: &AppContext,
    identity: Option<&crate::auth::Identity>,
    first_run: bool,
    remote: &[TeamUpdate],
) -> Vec<TeamUpdate> {
    let sentence = |text: &str| {
        vec![TeamUpdate {
            age: String::new(),
            actor: String::new(),
            text: text.to_string(),
            unread: false,
            command: None,
            at: 0,
        }]
    };
    let action = |command: &str, description: &str| TeamUpdate {
        age: String::new(),
        actor: String::new(),
        text: description.to_string(),
        unread: false,
        command: Some(command.to_string()),
        at: 0,
    };
    if first_run {
        return Vec::new();
    }
    match identity {
        Some(identity) if identity.in_team() => {}
        Some(_) => {
            return vec![action(
                "/teams",
                "create a team, or join one with an invite code",
            )];
        }
        None => return vec![action("/login", "sign in to share memory with a team")],
    }
    // The cloud's rows are already events: no local board file is needed to
    // show what teammates did.
    let remote_rows = || {
        let mut rows = remote.to_vec();
        rows.sort_by_key(|row| std::cmp::Reverse(row.at));
        rows.truncate(3);
        rows
    };
    if !ctx.coord_path().exists() {
        if !remote.is_empty() {
            return remote_rows();
        }
        // Nothing to report yet, so the section offers what there is to do
        // instead of a sentence that ends the thought.
        return vec![
            action("/teams tasks", "open the board and claim work"),
            action("/teams inbox", "read messages and handoffs"),
        ];
    }
    let Ok(coord) = memnoth_coord::Coord::open(&ctx.coord_path()) else {
        if !remote.is_empty() {
            return remote_rows();
        }
        return sentence("the team board could not be read");
    };
    let now = now_ms();
    // The board stores session ids, which are opaque and change per room. The
    // feed names the person: an id column tells a reader nothing.
    let names: std::collections::HashMap<String, String> = coord
        .status()
        .map(|sessions| {
            sessions
                .into_iter()
                .map(|session| (session.session_id, session.name))
                .collect()
        })
        .unwrap_or_default();
    let actor = |id: &str| {
        names
            .get(id)
            .cloned()
            .unwrap_or_else(|| id.chars().take(8).collect())
    };
    // Ages under a minute are "just now": a feed that opens on `13ms ago`
    // reports the clock, not the event.
    let age = |at: i64| update_age(at, now);
    let mut events: Vec<(i64, TeamUpdate)> = Vec::new();
    if let Ok(messages) = coord.recent_messages(4) {
        for message in messages {
            let body = message.body.split('\n').next().unwrap_or_default().trim();
            if body.is_empty() {
                continue;
            }
            events.push((
                message.created_at,
                TeamUpdate {
                    age: age(message.created_at),
                    actor: actor(&message.from_session),
                    text: body.to_string(),
                    unread: message.acked_at.is_none(),
                    command: Some("/teams inbox".to_string()),
                    at: message.created_at,
                },
            ));
        }
    }
    if let Ok(tasks) = coord.task_list() {
        for task in tasks {
            events.push((
                task.updated_at,
                TeamUpdate {
                    age: age(task.updated_at),
                    actor: task
                        .claimed_by
                        .as_deref()
                        .map(actor)
                        .unwrap_or_else(|| "board".to_string()),
                    text: format!("{} · {}", task.title, task.status.as_str()),
                    unread: false,
                    command: Some("/teams tasks".to_string()),
                    at: task.updated_at,
                },
            ));
        }
    }
    for update in remote {
        events.push((update.at, update.clone()));
    }
    events.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let rows: Vec<TeamUpdate> = events
        .into_iter()
        .take(3)
        .map(|(_, update)| update)
        .collect();
    if rows.is_empty() {
        return vec![
            action("/teams tasks", "open the board and claim work"),
            action("/teams inbox", "read messages and handoffs"),
        ];
    }
    rows
}

/// `just now` under a minute, a human age after that.
fn update_age(at: i64, now: i64) -> String {
    if now.saturating_sub(at) < 60_000 {
        "just now".to_string()
    } else {
        human_age(at, now)
    }
}

/// One cloud activity row, in the shape the team section draws.
///
/// The actor is the local part of the email: the section is one line wide, and
/// the domain is the same for every colleague in an org.
fn team_update_from_remote(item: memnoth_cloud_client::UpdateItem, now: i64) -> TeamUpdate {
    let at = chrono::DateTime::parse_from_rfc3339(&item.at)
        .map(|at| at.timestamp_millis())
        .unwrap_or(now);
    let actor = item
        .who
        .split('@')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("team")
        .to_string();
    TeamUpdate {
        age: update_age(at, now),
        actor,
        text: item.what,
        unread: false,
        // The row is org activity, so Enter opens the team directory rather
        // than a local board view that does not hold it.
        command: Some("/teams".to_string()),
        at,
    }
}

/// Ask the control plane for the org's recent activity, at most once a minute.
///
/// The brief is rebuilt after every command; a request per rebuild would turn
/// a feed into a poll. A signed-out or teamless machine asks for nothing, and
/// an unreachable plane yields an empty feed rather than a launch failure.
fn fetch_team_updates(ctx: &AppContext, app: &mut App) {
    // Rate-limit first: the identity read walks the credential store, and
    // the brief rebuilds after every command — 59 of those 60 checks must
    // cost one Instant comparison, not a keyring round-trip.
    if app
        .team_fetch_at
        .is_some_and(|at| at.elapsed() < Duration::from_secs(60))
    {
        return;
    }
    let Some(identity) = crate::auth::signed_in_identity() else {
        return;
    };
    if !identity.in_team() {
        return;
    }
    app.team_fetch_at = Some(std::time::Instant::now());
    let tx = app.team_remote_tx.clone();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let now = now_ms();
        let rows = crate::teams::remote_updates(&ctx, 4)
            .map(|items| {
                items
                    .into_iter()
                    .map(|item| team_update_from_remote(item, now))
                    .collect()
            })
            .unwrap_or_default();
        let _ = tx.send(rows);
    });
}

/// Account context for the home caption, without leaking placeholder values
/// such as the default org's literal name `Default` into the UI.
fn account_caption(identity: Option<&crate::auth::Identity>) -> String {
    match identity {
        None => "local workspace".to_string(),
        Some(id) => {
            let org = id.org_name.trim();
            if org.is_empty() || org.eq_ignore_ascii_case("default") {
                "signed in".to_string()
            } else if org.eq_ignore_ascii_case("personal") {
                "personal account".to_string()
            } else {
                format!("signed in · {org}")
            }
        }
    }
}

/// `session "payments" · signed in · Astrivya`, or a quiet empty string for
/// any auto-generated conversation. The version rides on the line above.
///
/// Auto-generated ids (`chat-12`) and the first prompt are not an identity;
/// the home already shows the turn count, and the prompt is in the transcript.
/// Only a name a person chose belongs here. Account details stay one `/whoami`
/// away.
fn identity_line(identity: Option<&crate::auth::Identity>, name: &str) -> String {
    if name == crate::session::DEFAULT_SESSION || crate::session::is_generated_chat_name(name) {
        return String::new();
    }
    format!("session \"{name}\" · {}", account_caption(identity))
}

/// The vault row: counters when it exists, the word `missing` when it does not.
///
/// `18 closed` is `entities_total - entities_current`: the beliefs this vault
/// stopped standing behind. It is the number that makes the vault a vault
/// rather than a notes file, and it costs one subtraction on counters the
/// engine already returns.
fn vault_fact(ctx: &AppContext) -> Fact {
    if !ctx.vault_path.exists() {
        return Fact {
            label: "vault",
            value: "not initialized".to_string(),
            state: HomeState::Missing,
        };
    }
    // One entry cache keyed by the vault file's identity: opening the
    // engine replays migrations and verifies the audit chain, and the
    // brief rebuild after every command paid that per rebuild. The file's
    // (mtime, length) changes on every write, which is exactly when the
    // counts can have changed — an unchanged file serves the last fact.
    fn stamp(ctx: &AppContext) -> Option<VaultFactKey> {
        let meta = std::fs::metadata(&ctx.vault_path).ok()?;
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| {
                d.as_secs()
                    .wrapping_mul(1_000_000_000)
                    .wrapping_add(d.subsec_nanos() as u64)
            })
            .unwrap_or(0);
        Some((mtime_ns, meta.len() as u128, ctx.vault_path.clone()))
    }
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<(VaultFactKey, Fact)>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let (Some(key), Ok(cache)) = (stamp(ctx), cache.lock())
        && let Some((cached_key, fact)) = &*cache
        && *cached_key == key
    {
        return fact.clone();
    }
    let fact = vault_fact_uncached(ctx);
    if let (Some(key), Ok(mut cache)) = (stamp(ctx), cache.lock()) {
        *cache = Some((key, fact.clone()));
    }
    fact
}

type VaultFactKey = (u64, u128, std::path::PathBuf);
fn vault_fact_uncached(ctx: &AppContext) -> Fact {
    let value = match crate::vault::open_existing(ctx) {
        Ok(engine) => match engine.stats() {
            Ok(stats) => {
                if stats.entities_current <= 0 {
                    "empty · local".to_string()
                } else {
                    format!(
                        "{} beliefs · local",
                        thousands(stats.entities_current as u64)
                    )
                }
            }
            Err(_) => "unreadable · /doctor".to_string(),
        },
        Err(_) => "unreadable · /doctor".to_string(),
    };
    let state = if value.starts_with("unreadable") {
        HomeState::Missing
    } else if value.starts_with("empty") {
        HomeState::Empty
    } else {
        HomeState::Ready
    };
    Fact {
        label: "vault",
        value,
        state,
    }
}

/// How many conversations exist on disk.
///
/// Counted from file names, not from parsed transcripts: the brief is rebuilt
/// after every command, and `SessionStore::list` reads every session to derive
/// its title — the wrong price to pay for one number.
fn session_file_count(ctx: &AppContext) -> usize {
    let Ok(entries) = std::fs::read_dir(&ctx.sessions_dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| entry.path().extension().and_then(|ext| ext.to_str()) == Some("jsonl"))
        .count()
}

/// `148k tokens · ~$1.24`, or the truth that this conversation has not run yet.
///
/// The same numbers the context pane reports, from the same receipts, so the
/// brief and the rail cannot quote two different bills.
#[cfg(test)]
fn spend_line(ctx: &AppContext, session: &Session) -> String {
    let tokens = session.input_tokens.saturating_add(session.output_tokens);
    if tokens == 0 {
        return "no turns yet".to_string();
    }
    let tokens = thousands(tokens);
    match session_cost_micros(ctx, session) {
        Some(0) => format!("{tokens} tokens · free"),
        Some(micros) => format!("{tokens} tokens · ~${:.2}", micros as f64 / 1_000_000.0),
        // No rate for this model: the token count is still a fact, the bill is
        // not, and inventing one would put a number nobody measured on screen.
        None => format!("{tokens} tokens"),
    }
}

/// The rate that applies to this conversation: the configured one when it
/// describes the same model, otherwise the built-in list price for the model.
///
/// A configured pair is what this deployment actually pays, so it outranks a
/// published list price — but only for the model it was written for. An older
/// conversation on another model is priced by that model's own family.
fn session_rate(ctx: &AppContext, session: &Session) -> Option<provider::Pricing> {
    if let Ok(settings) = provider::Settings::load(&ctx.config)
        && settings.model == session.model
        && let Some(pricing) = settings.pricing
    {
        return Some(pricing);
    }
    provider::builtin_price(&session.model)
}

/// What this session has cost, in micro-dollars, when it can be known.
///
/// Receipts written before a model had a price carry no `cost_micros`, so the
/// rate in force is applied to their token counts here instead of leaving an
/// older conversation permanently "cost unknown". `None` means the model has no
/// price at all — the one answer that is not a number.
///
/// The brief and the context rail both call this, so the two cannot quote
/// different bills for the same conversation.
fn session_cost_micros(ctx: &AppContext, session: &Session) -> Option<u64> {
    if session.receipts.is_empty() {
        return None;
    }
    let rate = session_rate(ctx, session);
    let mut total = 0u64;
    for receipt in &session.receipts {
        total += match receipt.cost_micros {
            Some(micros) => micros,
            None => rate?.cost_micros(receipt.input_tokens, receipt.output_tokens),
        };
    }
    Some(total)
}

/// The team row. Presence and claims are local (one `coord.db`), so the row
/// says `on this machine` rather than implying two laptops agree.
#[cfg(test)]
fn vault_recent(ctx: &AppContext) -> Vec<(i64, String)> {
    let Ok(engine) = crate::vault::open_existing(ctx) else {
        return Vec::new();
    };
    let Ok(mut stmt) = engine.connection().prepare(
        "SELECT e.name, o.content, o.valid_from
         FROM observations o JOIN entities e ON e.id = o.entity_id
         WHERE o.valid_to IS NULL
         ORDER BY o.valid_from DESC, o.id DESC
         LIMIT 3",
    ) else {
        return Vec::new();
    };
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
        ))
    });
    let Ok(rows) = rows else {
        return Vec::new();
    };
    rows.filter_map(Result::ok)
        .map(|(entity, content, at)| {
            (
                at,
                format!(
                    "{entity}   {}",
                    content.split('\n').next().unwrap_or_default().trim()
                ),
            )
        })
        .collect()
}

/// The last three things that happened, newest first.
///
/// A home screen with no activity on it is a header: the facts say what exists
/// and `next` says what to do, but neither says the tool has been used. Three
/// sources answer that, all already on disk — the vault's own timeline, the
/// conversations this machine has open, and when this one last ran. Nothing is
/// counted here that was not measured.
#[cfg(test)]
fn recent_activity(ctx: &AppContext, name: &str, session: &Session) -> Vec<String> {
    let now = now_ms();
    let mut rows: Vec<(i64, String)> = Vec::new();
    if ctx.vault_path.exists() {
        rows.extend(vault_recent(ctx));
    }
    // Two conversations, not three: this session's own row is usually the
    // newest, and three files plus it would push the vault off the strip.
    for summary in SessionStore::new(ctx.sessions_dir.clone()).recent(2) {
        if summary.name == name || summary.title.is_empty() {
            continue;
        }
        // Generated filenames stay off the strip: the auto-title is the row.
        let label = if summary.name == crate::session::DEFAULT_SESSION
            || crate::session::is_generated_chat_name(&summary.name)
        {
            summary.title.clone()
        } else {
            format!("{}   {}", summary.name, summary.title)
        };
        rows.push((summary.modified_ms, label));
    }
    if let Some(last) = session
        .messages
        .iter()
        .rev()
        .find(|message| matches!(message.role, Role::User))
    {
        let title = crate::session::title_of(session);
        rows.push((
            last.at_ms,
            if title.is_empty() {
                "this session".to_string()
            } else {
                format!("this session   {title}")
            },
        ));
    }
    rows.sort_by_key(|row| std::cmp::Reverse(row.0));
    rows.into_iter()
        .take(3)
        // The age is a column, so it is padded: three rows of ragged ages read
        // as three unrelated lines rather than as one timeline.
        .map(|(at, row)| format!("{:<9} {row}", human_age(at, now)))
        .collect()
}

/// `1204` as `1,204`: a file count is read, not abbreviated.
fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// The model row, and whether a turn can actually run: the same settings
/// `doctor` prints, reduced to what fits on one line.
///
/// The value is the whole sentence — model, then `ready` or the key that is
/// missing — because a fact row may not carry its own fix (§2.1).
/// The model row from an already-resolved settings snapshot, so a refresh does
/// not read the credential store once for the brief and again for the composer.
fn model_state_from(settings: &Result<provider::Settings, String>) -> (String, bool) {
    match settings {
        Ok(settings) if settings.ready() => (format!("{} · ready", settings.label()), true),
        Ok(settings) => (
            format!(
                "{} · no key — export {}",
                settings.model,
                settings.key_hint()
            ),
            false,
        ),
        Err(_) => ("not configured · /model".to_string(), false),
    }
}

/// What the graph row says, and whether it is there at all.
#[derive(Debug, Clone, Default)]
pub(crate) struct GraphStatus {
    /// Whether there is a graph to query.
    indexed: bool,
    /// Files changed since the last index.
    stale: u64,
    /// An index run has completed (built_at_ms > 0). Distinguishes a
    /// never-indexed workspace from one indexed while empty: the first
    /// must auto-index, the second must not re-index on every landing.
    built: bool,
    /// Files in the graph after the last index.
    files: u64,
    /// Declarations in the graph after the last index.
    symbols: u64,
    /// The staleness sweep hit its cap; the count is a lower bound.
    truncated: bool,
    /// The graph was built from another root; its paths are not this tree.
    wrong_root: bool,
    /// What the header says when this needs a person, with the verb that fixes
    /// it. `None` when there is nothing to act on — decided here, beside the
    /// facts, so the header never has to parse a display string back apart.
    attention: Option<Attention>,
}

/// The graph row, taken from the same `kg status` JSON `--json` prints, plus
/// how long ago the graph was last written.
///
/// The age is the field that makes `/kg index` worth remembering: `12 stale`
/// with no date is a number, `12 stale · 2m old` is a decision.
pub(crate) fn graph_state(ctx: &AppContext) -> GraphStatus {
    let verb = Verb::Kg(KgArgs {
        action: KgCommand::Status,
    });
    match crate::commands::execute(ctx, &verb) {
        Ok(outcome) if outcome.data["indexed"].as_bool().unwrap_or(false) => {
            let stale = outcome.data["stale_files"].as_u64().unwrap_or(0);
            let wrong_root = outcome.data["wrong_root"].as_bool().unwrap_or(false);
            let truncated = outcome.data["truncated"].as_bool().unwrap_or(false);
            let attention = if wrong_root {
                Some(Attention {
                    label: "graph built from another root".to_string(),
                    fix: "/kg index".to_string(),
                })
            } else if stale > 0 {
                Some(Attention {
                    label: format!("graph {stale} stale"),
                    fix: "/kg index".to_string(),
                })
            } else {
                None
            };
            GraphStatus {
                indexed: true,
                stale,
                built: outcome.data["built_at_ms"].as_i64().unwrap_or(0) > 0,
                files: outcome.data["files"].as_u64().unwrap_or(0),
                symbols: outcome.data["symbols"].as_u64().unwrap_or(0),
                truncated,
                wrong_root,
                attention,
            }
        }
        Ok(_) => GraphStatus {
            indexed: false,
            stale: 0,
            built: false,
            files: 0,
            symbols: 0,
            truncated: false,
            wrong_root: false,
            attention: Some(Attention {
                label: "graph not indexed".to_string(),
                fix: "/kg index".to_string(),
            }),
        },
        Err(_) => GraphStatus {
            indexed: false,
            stale: 0,
            built: false,
            files: 0,
            symbols: 0,
            truncated: false,
            wrong_root: false,
            attention: Some(Attention {
                label: "graph unavailable".to_string(),
                fix: "/doctor".to_string(),
            }),
        },
    }
}

/// How long ago a file was written, in the words the fact rows use.
fn file_age(path: &std::path::Path) -> Option<String> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let ms = modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    Some(human_age(ms, now_ms()))
}

/// The context pane: what the vault believes, and who else is in the room.
///
/// Every read is allowed to fail independently; a missing vault must not blank
/// the coordination section, and a stale coordination row must not hide the
/// vault's decisions.
fn context_pane(ctx: &AppContext, session: &Session) -> String {
    let mut out = String::new();

    out.push_str("vault\n");
    match crate::vault::open_existing(ctx) {
        Ok(engine) => {
            match engine.stats() {
                Ok(stats) => out.push_str(&format!(
                    "  {} entities\n  {} facts\n",
                    stats.entities_current, stats.observations_total
                )),
                Err(error) => out.push_str(&format!("  unreadable ({error})\n")),
            }
            match engine.brain_feed() {
                Ok(feed) => {
                    if !feed.decisions.is_empty() {
                        out.push_str("\ndecisions\n");
                        for decision in feed.decisions.iter().take(3) {
                            out.push_str(&format!(
                                "  • {}\n",
                                ellipsize(decision.title.trim(), 22)
                            ));
                        }
                    }
                    if !feed.lessons.is_empty() {
                        out.push_str("\nlessons\n");
                        for lesson in feed.lessons.iter().take(3) {
                            out.push_str(&format!("  • {}\n", ellipsize(lesson.text.trim(), 22)));
                        }
                    }
                    if feed.decisions.is_empty() && feed.lessons.is_empty() {
                        out.push_str("\nno decisions yet\n  /vault remember <name> <fact…>\n");
                    }
                }
                Err(error) => out.push_str(&format!("\nbrain unavailable ({error})\n")),
            }
        }
        Err(_) => out.push_str("  missing\n  /vault init\n"),
    }

    // Coordination is its own database in the state directory — the same one
    // `mn team` reads. Opening is skipped until it exists so a status screen
    // never creates a board as a side effect.
    if ctx.coord_path().exists() {
        out.push_str("\ncoordination\n");
        match memnoth_coord::Coord::open(&ctx.coord_path()) {
            Ok(coord) => match coord.status() {
                Ok(rows) => {
                    let active: Vec<_> = rows.iter().filter(|row| !row.stale).collect();
                    let claims: usize = active.iter().map(|row| row.active_claims.len()).sum();
                    if active.is_empty() {
                        out.push_str("  no sessions\n");
                    } else {
                        out.push_str(&format!(
                            "  {} session(s), {claims} claim(s)\n",
                            active.len()
                        ));
                        for row in active.iter().take(3) {
                            out.push_str(&format!("  • {}\n", ellipsize(row.name.trim(), 22)));
                        }
                    }
                }
                Err(error) => out.push_str(&format!("  unavailable ({error})\n")),
            },
            Err(error) => out.push_str(&format!("  unavailable ({error})\n")),
        }
    }

    out.push_str("\nusage\n");
    let model = match provider::Settings::load(&ctx.config) {
        Ok(settings) if settings.ready() => settings.model,
        _ => "local only".to_string(),
    };
    out.push_str(&format!("  {}\n", ellipsize(&model, 24)));
    if session.receipts.is_empty() {
        out.push_str("  no model turns yet\n");
    } else {
        out.push_str(&format!(
            "  {} turn(s) · {} in · {} out\n",
            session.receipts.len(),
            human_count(session.input_tokens.min(usize::MAX as u64) as usize),
            human_count(session.output_tokens.min(usize::MAX as u64) as usize),
        ));
        match session_cost_micros(ctx, session) {
            // A free model has a price: zero. Saying so beats a prompt to
            // configure rates the provider does not charge.
            Some(0) => out.push_str("  free\n"),
            // Labelled an estimate because the rate is a list price or a
            // configured one, not an invoice: cache reads and provider
            // rounding are not modelled here.
            Some(micros) => out.push_str(&format!(
                "  ~${:.2} (estimate)\n",
                micros as f64 / 1_000_000.0
            )),
            None => out.push_str("  cost unknown — set provider rates\n"),
        }
    }

    out
}

/// Make `switch` the conversation this screen is recording.
///
/// Everything that identifies the session moves together — the name in the
/// header, the resumed flag, the transcript and the panes built from it — so
/// the frame after this cannot describe two conversations at once. The store is
/// the only writer: `/new` writes its file immediately (a session that exists
/// only in memory is a name the picker cannot show), and opening one reads the
/// file rather than trusting the row it was chosen from.
fn switch_session(
    ctx: &AppContext,
    app: &mut App,
    store: &SessionStore,
    session: &mut Session,
    switch: SessionSwitch,
) -> Result<()> {
    // An edit names a row of the conversation being left; carried over, it
    // could match a row of the next one and cut the wrong session.
    if !matches!(switch, SessionSwitch::Rename { .. }) {
        app.pending_edit = None;
        app.pending_fork = None;
    }
    match switch {
        SessionSwitch::New(requested) => {
            let name = if requested.trim().is_empty() {
                store.next_name()
            } else {
                validate_name(&requested)?
            };
            let fresh = store.create(&name)?;
            store.save(&fresh)?;
            *session = fresh;
            app.name = name;
            app.resumed = false;
            app.entries.clear();
            // The Deck is this session's fleet. A child delegated in the old
            // conversation must not follow the person into the new one.
            app.subagents.clear();
            app.delegation_root = None;
            app.focus_agent = None;
            // A fresh conversation has nothing to show yet, so it shows the
            // brief — the same screen a launch gives, naming the new session.
            app.home_visible = true;
            // A conversation the person asked for is a conversation on their
            // dashboard, whether or not a turn has run in it yet.
            crate::report::started(ctx, &app.name, session);
        }
        SessionSwitch::Open(name) => {
            *session = store.load(&name)?;
            app.name = session.id.clone();
            app.resumed = true;
            app.entries.clear();
            app.subagents.clear();
            app.delegation_root = None;
            app.focus_agent = None;
            app.seed(session);
            // The conversation is what was picked, so it is what is shown.
            app.home_visible = false;
            // Resuming a conversation re-posts its own id, so the plane updates
            // the row it already has rather than opening a second one.
            crate::report::started(ctx, &app.name, session);
        }
        SessionSwitch::Rename { from, to } => {
            let renamed = store.rename(&from, &to)?;
            // The file moved, so the writer moves with it: `Session::id` is the
            // file name, and leaving it behind would recreate the old path on
            // the next save.
            if app.name == from {
                session.id = renamed.clone();
                app.name = renamed.clone();
            }
            app.push(
                EntryRole::Info,
                format!("renamed \"{from}\" to \"{renamed}\""),
            );
        }
    }
    app.home_reset_cursor();
    app.scroll = 0;
    app.follow = true;
    // A drag from the previous conversation would point at visual rows that no
    // longer exist; drop it with the transcript it belonged to.
    app.reset_selection();
    app.touch_visual();
    refresh(ctx, app, session);
    Ok(())
}

/// The plan a shell command runs under, or why there is none.
///
/// One function for `!cmd` and `/tasks run`, so the two cannot disagree about
/// which profile is in force. A profile that cannot be resolved is a refusal:
/// an unenforced shell is worse than none.
fn shell_plan(ctx: &AppContext) -> anyhow::Result<memnoth_sandbox::backend::BackendPlan> {
    // An unparseable `sandbox.toml` is a refusal, not an empty policy: the
    // deny lists it carries are protection, and a typo must not drop them.
    let config = load_sandbox_config(&ctx.root)?;
    memnoth_sandbox::backend::BackendPlan::build(
        memnoth_sandbox::backend::OsBackend::host(),
        &ProfileName::Workspace,
        &ctx.root,
        &config,
    )
}

/// What the rule set says about one command line.
///
/// `~/.memnoth/rules.txt` is parsed here, and a rule file that does not parse is
/// an error rather than an empty rule set: a typo must not quietly downgrade
/// the policy to the built-in defaults.
fn decide_shell(ctx: &AppContext, cmd: &str) -> anyhow::Result<RuleDecision> {
    let rules_path = ctx.home.join("rules.txt");
    let user_rules = match std::fs::read_to_string(&rules_path) {
        Ok(text) => memnoth_sandbox::rules::parse_rules(&text)
            .map_err(|error| anyhow::anyhow!("{}: {error:#}", rules_path.display()))?,
        Err(_) => Vec::new(),
    };
    let rule_set = RuleSet::with_user_rules(user_rules);
    Ok(decide(&rule_set, "Bash", cmd))
}

/// One command, ready to spawn, with the boundary that will (or will not) hold it.
struct Launch {
    program: String,
    args: Vec<String>,
    confinement: memnoth_sandbox::Confinement,
}

/// Decide the argv for a command line and confine it where this machine can.
///
/// The plan is applied here rather than in the child, because there is no child
/// yet: `bwrap` *is* the child, and its argv is the boundary.
fn launch_shell(ctx: &AppContext, cmd: &str) -> Launch {
    let (program, args) = jobs::shell_argv(cmd);
    let mut argv = vec![program.clone()];
    argv.extend(args.iter().cloned());
    let confinement = match shell_plan(ctx) {
        Ok(plan) => memnoth_sandbox::confine(&plan, &ctx.root, &argv),
        Err(error) => memnoth_sandbox::Confinement::Unavailable {
            reason: format!("{error:#}"),
        },
    };
    match confinement.confined_argv() {
        Some((wrapped, wrapped_args)) => Launch {
            program: wrapped,
            args: wrapped_args,
            confinement,
        },
        None => Launch {
            program,
            args,
            confinement,
        },
    }
}

/// Print the boundary once per session, before the first command that has none.
///
/// Once, and not under every command: a warning repeated on each line is one the
/// reader learns to skip, and the answer is the same every time.
fn say_if_unconfined(app: &mut App, confinement: &memnoth_sandbox::Confinement) {
    if confinement.is_enforced() || app.sandbox_notice_shown {
        return;
    }
    app.sandbox_notice_shown = true;
    app.push(EntryRole::Info, confinement.describe());
}

/// Execute a shell command with sandbox policy checking.
fn run_shell(app: &mut App, ctx: &AppContext, cmd: &str) {
    app.push(EntryRole::User, format!("!{}", cmd));

    let decision = match decide_shell(ctx, cmd) {
        Ok(decision) => decision,
        Err(error) => {
            app.push(
                EntryRole::Error,
                format!("sandbox: {error:#}\n  the command was not run"),
            );
            return;
        }
    };

    match decision {
        RuleDecision::Allow { .. } => execute_shell_command(app, ctx, cmd),
        RuleDecision::Deny { reason, rule } => {
            app.push(
                EntryRole::Error,
                format!("denied: {} (rule: {})", reason, rule),
            );
        }
        RuleDecision::Ask {
            reason,
            rule,
            destructive,
            kind,
        } => {
            // Parked for confirmation. The question itself is the modal in
            // `ui::draw`, not a transcript line: a line can scroll away, and a
            // second copy of the same sentence under the box read as noise.
            app.pending_shell = Some(PendingShell {
                command: cmd.to_string(),
                decision: RuleDecision::Ask {
                    reason: reason.clone(),
                    rule: rule.clone(),
                    destructive,
                    kind,
                },
                background: false,
            });
        }
    }
}

/// Actually execute the shell command and capture output.
fn execute_shell_command(app: &mut App, ctx: &AppContext, cmd: &str) {
    use std::process::Command;
    let launch = launch_shell(ctx, cmd);
    say_if_unconfined(app, &launch.confinement);
    // A `!` command is work, so it is recorded like work: a tool row that the
    // Activity panel's Commands list already reads. It used to push only the
    // output, which made a build vanish from the one surface built to show it.
    app.push_tool(format!("shell  {cmd}"));
    let card_index = app.entries.len().saturating_sub(1);
    let started = Instant::now();
    let output = Command::new(&launch.program).args(&launch.args).output();
    let code = output
        .as_ref()
        .ok()
        .and_then(|result| result.status.code())
        .unwrap_or(-1);
    let ok = output.as_ref().is_ok_and(|result| result.status.success());
    // The card's tail is stdout then stderr, the order the pushes below
    // print them in; the full text still lands as its own rows.
    let tail = match &output {
        Ok(result) => {
            let mut text = String::from_utf8_lossy(&result.stdout).into_owned();
            if !result.stderr.is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&String::from_utf8_lossy(&result.stderr));
            }
            crate::tui::app::shell_tail(&text)
        }
        Err(_) => String::new(),
    };
    if let Some(entry) = app.entries.last_mut()
        && entry.role == EntryRole::Tool
    {
        entry.role = if ok {
            EntryRole::ToolDone
        } else {
            EntryRole::ToolFailed
        };
        entry.text = format!("shell · exit {code}");
        entry.live = false;
        entry.card = Some(ToolCard::Shell {
            cmd: cmd.to_string(),
            tail,
            ok,
            secs: Some(started.elapsed().as_secs_f64()),
        });
        app.touch_visual();
    }
    if !ok {
        app.expanded_tools.insert(card_index);
    }
    match output {
        Ok(result) => {
            let stdout = String::from_utf8_lossy(&result.stdout);
            let stderr = String::from_utf8_lossy(&result.stderr);
            if !stdout.is_empty() {
                app.push(EntryRole::Answer, stdout.to_string());
            }
            if !stderr.is_empty() {
                app.push(EntryRole::Error, stderr.to_string());
            }
            if result.status.success() {
                app.push(
                    EntryRole::Info,
                    format!("exit code: {}", result.status.code().unwrap_or(0)),
                );
            } else {
                app.push(
                    EntryRole::Error,
                    format!("exit code: {}", result.status.code().unwrap_or(-1)),
                );
            }
        }
        Err(e) => {
            app.push(
                EntryRole::Error,
                format!("failed to execute command: {}", e),
            );
        }
    }
}

/// Generate AGENTS.md file.
fn run_init(app: &mut App, ctx: &AppContext) {
    app.push(EntryRole::User, "/init".to_string());

    let agents_path = ctx.root.join("AGENTS.md");
    let content = format!(
        "# Agent Instructions for {}\n\nThis file was generated by `memnoth /init`.\n\n## Workspace\n- Root: {}\n- Vault: {}\n\n## Commands\n- `/vault init` — Create the temporal vault\n- `/kg index` — Build the code graph\n- `/model` — Configure a model for turns\n- `!<cmd>` — Run shell commands (sandbox policy applies)\n\n## Notes\nAdd project-specific instructions here for AI agents.\n",
        ctx.root.file_name().unwrap_or_default().to_string_lossy(),
        display_path(&ctx.root),
        display_path(&ctx.vault_path)
    );

    match std::fs::write(&agents_path, content) {
        Ok(_) => {
            app.push(
                EntryRole::Answer,
                format!("Created {}", display_path(&agents_path)),
            );
        }
        Err(e) => {
            app.push(
                EntryRole::Error,
                format!("Failed to create AGENTS.md: {}", e),
            );
        }
    }
}

/// Project memory (the vault) as a hub: its real state, then the three ways to
/// change it.
///
/// It answered "not yet implemented" while the palette advertised it — the
/// broken promise W13-31 names. The numbers come from `vault::status`, so this
/// screen and `mn vault status` cannot disagree.
fn run_memory(app: &mut App, ctx: &AppContext) {
    app.push(EntryRole::User, "/memory".to_string());
    match crate::vault::status(ctx) {
        Ok(outcome) => {
            for line in outcome.text.lines() {
                app.push(EntryRole::Info, line.to_string());
            }
            app.push(
                EntryRole::Info,
                "next\n  /vault remember <fact>   /vault status   /vault forget <id>".to_string(),
            );
        }
        Err(err) => {
            app.push(EntryRole::Error, err.message.clone());
            if let Some(fix) = err.fix.clone() {
                app.push(EntryRole::Info, format!("fix: {fix}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::Config;

    /// The same decision drives launch and `/cd`: a graph that is absent,
    /// behind, or describes another root must be rebuilt before its answers
    /// are trusted. A fresh graph must not be reindexed on every retarget.
    #[test]
    fn a_retarget_decides_to_reindex_on_missing_stale_or_wrong_root_only() {
        let fresh = GraphStatus {
            indexed: true,
            stale: 0,
            built: true,
            files: 10,
            symbols: 20,
            truncated: false,
            wrong_root: false,
            attention: None,
        };
        assert!(!should_index_for(&fresh));
        assert!(should_index_for(&GraphStatus {
            stale: 2,
            attention: Some(Attention {
                label: "graph 2 stale".to_string(),
                fix: "/kg index".to_string(),
            }),
            ..fresh.clone()
        }));
        assert!(should_index_for(&GraphStatus {
            wrong_root: true,
            ..fresh.clone()
        }));
        assert!(should_index_for(&GraphStatus {
            indexed: false,
            ..fresh.clone()
        }));
        // Indexed-but-never-built (an empty database file is not a graph):
        // must index once. Built-while-empty must not loop forever.
        assert!(should_index_for(&GraphStatus {
            built: false,
            files: 0,
            symbols: 0,
            ..fresh.clone()
        }));
        assert!(!should_index_for(&GraphStatus {
            files: 0,
            symbols: 0,
            ..fresh
        }));
    }

    /// A frame drawn through the loop's draw entry point moves the process
    /// draw counter by exactly one, and nothing else.
    #[test]
    fn a_drawn_frame_moves_the_draw_counter() {
        use ratatui::backend::TestBackend;

        perf::reset();
        let mut app = App::new("s", false);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
        draw_session_frame(&mut terminal, &mut app).expect("draw must not fail");
        draw_session_frame(&mut terminal, &mut app).expect("second draw must not fail");
        assert_eq!(
            perf::snapshot(),
            perf::PerfSnapshot {
                draws: 2,
                ..perf::PerfSnapshot::default()
            }
        );

        // The skipping gate shares this test on purpose: the counters are
        // process-wide, so a second drawing test would race this one's
        // reset. Deltas from here, never absolutes.
        let mut last_drawn = None;
        assert!(
            draw_session_frame_if_changed(&mut terminal, &mut app, &mut last_drawn, false)
                .expect("first gated draw must not fail")
        );
        let drawn_buffer = terminal.backend().buffer().clone();
        let before_skip = perf::snapshot();
        assert!(
            !draw_session_frame_if_changed(&mut terminal, &mut app, &mut last_drawn, false)
                .expect("unchanged frame must not fail")
        );
        let after_skip = perf::snapshot();
        assert_eq!(after_skip.draws, before_skip.draws);
        assert_eq!(
            after_skip.coalesced_skips,
            before_skip.coalesced_skips + 1,
            "a skipped unchanged frame records one coalesced skip"
        );
        assert_eq!(
            terminal.backend().buffer(),
            &drawn_buffer,
            "a skipped frame leaves the screen exactly as drawn"
        );

        // A composer change is in the signature: it redraws, and the new
        // text reaches the buffer.
        app.draft("hello".to_string());
        assert!(
            draw_session_frame_if_changed(&mut terminal, &mut app, &mut last_drawn, false)
                .expect("changed frame must not fail")
        );
        assert_ne!(terminal.backend().buffer(), &drawn_buffer);

        // So is a scroll-only change, which touches no text at all.
        app.scroll += 1;
        assert!(
            draw_session_frame_if_changed(&mut terminal, &mut app, &mut last_drawn, false)
                .expect("scrolled frame must not fail")
        );

        // And a forced draw redraws even an unchanged frame.
        let before_force = perf::snapshot();
        assert!(
            draw_session_frame_if_changed(&mut terminal, &mut app, &mut last_drawn, true)
                .expect("forced draw must not fail")
        );
        assert_eq!(perf::snapshot().draws, before_force.draws + 1);

        // A resize changes the size in the signature, so it redraws too.
        terminal.backend_mut().resize(40, 10);
        assert!(
            draw_session_frame_if_changed(&mut terminal, &mut app, &mut last_drawn, false)
                .expect("resized frame must not fail")
        );
    }

    /// The signature moves on the visible state a frame reads — size, mode,
    /// composer, scroll, and the newest entry — and only on state, so two
    /// polls over the same app agree exactly.
    #[test]
    fn frame_signature_covers_the_drawn_state_triggers() {
        let app = App::new("s", false);
        let base = FrameSignature::new(&app, (80, 24));
        assert_eq!(base, FrameSignature::new(&app, (80, 24)));
        assert_ne!(base, FrameSignature::new(&app, (81, 24)), "terminal size");

        let mut app = App::new("s", false);
        app.mode = crate::mode::Mode::Plan;
        assert_ne!(base, FrameSignature::new(&app, (80, 24)), "mode");

        let mut app = App::new("s", false);
        app.draft("half typed".to_string());
        assert_ne!(
            base,
            FrameSignature::new(&app, (80, 24)),
            "input and cursor"
        );

        let mut app = App::new("s", false);
        app.scroll = 3;
        assert_ne!(base, FrameSignature::new(&app, (80, 24)), "scroll");

        let mut app = App::new("s", false);
        app.push(EntryRole::Info, "a line lands".to_string());
        assert_ne!(base, FrameSignature::new(&app, (80, 24)), "newest entry");
    }

    /// A palette switch must not be skipped just because the legacy three-way
    /// `app.theme` is still `Default` for both palettes.
    #[test]
    fn frame_signature_tracks_the_active_palette() {
        let _guard = crate::tui::theme::palette_test_guard();
        let app = App::new("s", false);
        crate::tui::theme::init_palette(crate::tui::theme::Palette::Dark);
        let dark = FrameSignature::new(&app, (80, 24));
        crate::tui::theme::init_palette(crate::tui::theme::Palette::Cream);
        let cream = FrameSignature::new(&app, (80, 24));
        assert_eq!(dark.theme, cream.theme, "same legacy theme bucket");
        assert_ne!(dark, cream, "different active palette must redraw");
    }

    /// Frames that read the clock are never skipped: their pixels change
    /// between polls with no state change at all.
    #[test]
    fn clock_dependent_frames_are_never_skipped() {
        let mut app = App::new("s", false);
        assert!(!frame_clock_dependent(&app), "a plain idle screen may skip");
        app.notify("copied", Duration::from_secs(2));
        assert!(frame_clock_dependent(&app), "a toast counts down");

        let mut app = App::new("s", false);
        app.busy = true;
        assert!(frame_clock_dependent(&app), "a running turn spins");

        let mut app = App::new("s", false);
        app.login_busy = true;
        assert!(frame_clock_dependent(&app), "the sign-in wait counts up");
    }

    /// The injected contract must not demand a repository check for a folder
    /// creation or a note: only source-changing work has a check to run. The
    /// BUILD directive itself stays intact for real code changes.
    #[test]
    fn the_injected_build_directive_scopes_the_check_to_code_changes() {
        let build = scoped_directive(crate::mode::Mode::Build, crate::mode::Autonomy::Ask);
        assert!(build.contains("change to source, tests or build files"));
        assert!(build.contains("directory-only, note-only or docs-only change"));
        assert!(build.contains("no repository check or command report"));
        assert!(!build.contains(
            "Before claiming success, run the repository's own check through run_command"
        ));

        // Other modes never carried the check demand, and must not gain one.
        for mode in [
            crate::mode::Mode::Ask,
            crate::mode::Mode::Plan,
            crate::mode::Mode::Review,
        ] {
            let text = scoped_directive(mode, crate::mode::Autonomy::Ask);
            assert!(!text.contains("run the repository's own check"), "{text}");
        }
        // The scoping lives in the shared directive itself now: the boundary
        // adds nothing, so headless and child turns see the same words.
        assert_eq!(
            build,
            crate::mode::directive(crate::mode::Mode::Build, crate::mode::Autonomy::Ask)
        );
    }

    /// The inline door takes the whole rest of the line as the path, so a
    /// directory with spaces or unicode is one argument, and bare `/cd` asks
    /// for a choice instead of jumping home.
    #[test]
    fn directory_verb_keeps_paths_with_spaces_and_bare_cd_as_a_picker() {
        let (pwd, args) = directory_verb("/cd").unwrap();
        assert!(!pwd);
        assert!(args.path.is_none());
        let (pwd, args) = directory_verb("/cd ../my repos/ünicode").unwrap();
        assert!(!pwd);
        assert_eq!(args.path.as_deref(), Some("../my repos/ünicode"));
        let (pwd, _) = directory_verb("/pwd").unwrap();
        assert!(pwd);
        assert!(directory_verb("/cdfoo").is_none());
        assert!(directory_verb("cd elsewhere").is_none());
    }

    /// The pending `/cd` decision keys: an explicit answer decides, ctrl-c
    /// cancels (instead of being swallowed by the standing question), and a
    /// stray character never moves the session.
    #[test]
    fn pending_cd_keys_decide_or_keep_the_question_standing() {
        let key = |code, modifiers| KeyEvent::new(code, modifiers);
        for code in [KeyCode::Char('y'), KeyCode::Char('Y')] {
            assert_eq!(
                pending_cd_action(&key(code, KeyModifiers::NONE)),
                PendingCdAction::Trust,
                "{code:?}"
            );
        }
        for code in [KeyCode::Char('r'), KeyCode::Char('R')] {
            assert_eq!(
                pending_cd_action(&key(code, KeyModifiers::NONE)),
                PendingCdAction::Restricted,
                "{code:?}"
            );
        }
        for code in [KeyCode::Esc, KeyCode::Char('n'), KeyCode::Char('N')] {
            assert_eq!(
                pending_cd_action(&key(code, KeyModifiers::NONE)),
                PendingCdAction::Cancel,
                "{code:?}"
            );
        }
        assert_eq!(
            pending_cd_action(&key(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            PendingCdAction::Cancel
        );
        for code in [
            KeyCode::Char('x'),
            KeyCode::Char('q'),
            KeyCode::Tab,
            KeyCode::Down,
            KeyCode::Enter,
        ] {
            assert_eq!(
                pending_cd_action(&key(code, KeyModifiers::NONE)),
                PendingCdAction::Keep,
                "{code:?} must not decide a /cd trust question"
            );
        }
    }

    /// D4: Enter is not an answer to a write, shell or consent decision —
    /// only an explicit `y` approves and `n`/Esc declines.
    #[test]
    fn enter_never_decides_an_approval_shell_or_consent_question() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(decision_answer(&key(KeyCode::Char('y'))), Some(true));
        assert_eq!(decision_answer(&key(KeyCode::Char('Y'))), Some(true));
        assert_eq!(decision_answer(&key(KeyCode::Char('n'))), Some(false));
        assert_eq!(decision_answer(&key(KeyCode::Esc)), Some(false));
        assert_eq!(
            decision_answer(&key(KeyCode::Enter)),
            None,
            "enter leaves the question standing"
        );
        assert_eq!(decision_answer(&key(KeyCode::Char('x'))), None);
        // Ctrl-C declines a standing question; it is never a quit from
        // inside a decision.
        assert_eq!(
            decision_answer(&KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(false)
        );
    }

    /// Ctrl-C peels one layer at a time: a draft is cleared before it can
    /// quit, and an idle empty prompt takes two presses — the first arms,
    /// the second quits. An instant quit on the first press from idle was
    /// the reported "ctrl-c just closes it" defect.
    #[test]
    fn ctrl_c_peels_one_layer_before_it_can_quit() {
        let ctrl_c = || KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let root = std::path::Path::new(".");
        let mut app = App::new("s", false);
        app.draft("a half-typed thought".to_string());
        handle_key(&mut app, ctrl_c(), root);
        assert!(!app.quit, "first ctrl-c must not quit over a draft");
        assert!(app.input.is_empty(), "first ctrl-c clears the draft");

        handle_key(&mut app, ctrl_c(), root);
        assert!(!app.quit, "idle ctrl-c arms before it quits");
        assert!(app.ctrl_c_armed);
        handle_key(&mut app, ctrl_c(), root);
        assert!(app.quit, "the second idle ctrl-c quits");
    }

    /// Drive one key through the overlay-stack dispatch the run loop uses
    /// and apply the returned action the way the loop does, without a
    /// terminal. A key no overlay claimed (`None` from the stack) falls
    /// through to `handle_key`, exactly as in the loop.
    fn key_through_overlay_dispatch(app: &mut App, key: KeyEvent) {
        let mut stack = std::mem::take(&mut app.overlay_stack);
        let action = dispatch_key_to_overlay_stack(&mut stack, key, app);
        let draft = stack.take_prompt();
        app.overlay_stack = stack;
        if let Some(draft) = draft {
            app.draft(draft);
        }
        match action {
            None => handle_key(app, key, std::path::Path::new(".")),
            Some(crate::tui::overlays::OverlayAction::Close) => {
                let _ = app.overlay_stack.pop();
            }
            Some(crate::tui::overlays::OverlayAction::CloseAll) => {
                while app.overlay_stack.pop().is_some() {}
            }
            Some(crate::tui::overlays::OverlayAction::Push(kind)) => open_overlay(app, kind),
            Some(crate::tui::overlays::OverlayAction::Replace(kind)) => {
                let _ = app.overlay_stack.pop();
                open_overlay(app, kind);
            }
            Some(crate::tui::overlays::OverlayAction::None) => {}
        }
    }

    /// Ctrl-C peels layer by layer through the run loop's stack dispatch:
    /// first the open modal, then the draft behind it, then the quit arm.
    /// The overlay rung used to be unreachable — the stack consumed the
    /// key and `handle_key` never ran while a modal was open, so Ctrl-C
    /// did nothing at all in most of them.
    #[test]
    fn ctrl_c_peels_overlay_then_draft_then_quit_arm() {
        let ctrl_c = || KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let mut app = App::new("s", false);
        app.draft("a half-typed thought".to_string());
        open_overlay(&mut app, crate::tui::overlays::OverlayKind::Help);
        assert!(app.overlay_stack.has_overlay());
        app.ctrl_c_armed = true;

        key_through_overlay_dispatch(&mut app, ctrl_c());
        assert!(
            !app.overlay_stack.has_overlay(),
            "first ctrl-c closes the modal"
        );
        assert!(!app.quit, "closing a modal never quits");
        assert!(!app.ctrl_c_armed, "peeling a layer is not arming the quit");
        assert_eq!(
            app.input, "a half-typed thought",
            "the draft behind the modal survives"
        );

        key_through_overlay_dispatch(&mut app, ctrl_c());
        assert!(app.input.is_empty(), "second ctrl-c clears the draft");
        assert!(!app.quit);

        key_through_overlay_dispatch(&mut app, ctrl_c());
        assert!(!app.quit, "idle ctrl-c arms first");
        assert!(app.ctrl_c_armed);

        key_through_overlay_dispatch(&mut app, ctrl_c());
        assert!(app.quit, "the press after arming quits");
    }

    /// The question card is the one overlay Ctrl-C must not blind-pop: its
    /// reply channel has to receive the answers. Ctrl-C therefore peels it
    /// like Esc — first out of a half-typed custom answer, with the card
    /// still standing, then dismissed with the unanswered question skipped
    /// and sent on the reply channel rather than dropped with the card.
    #[test]
    fn ctrl_c_on_the_question_card_peels_typing_then_dismisses_as_skipped() {
        let (tx, rx) = std::sync::mpsc::channel();
        let request = crate::provider::QuestionRequest {
            questions: vec![crate::provider::Question {
                header: "Scope".to_string(),
                question: "What topics?".to_string(),
                options: vec![
                    crate::provider::QuestionOption {
                        label: "Broad".to_string(),
                        description: "the whole market".to_string(),
                        recommended: true,
                    },
                    crate::provider::QuestionOption {
                        label: "One brand".to_string(),
                        description: "deepest".to_string(),
                        recommended: false,
                    },
                ],
                multi_select: false,
            }],
        };
        let mut app = App::new("s", false);
        app.overlay_stack
            .push(Box::new(crate::tui::overlays::QuestionOverlay::new(
                request, tx,
            )));

        // A printable key starts a half-typed custom answer.
        key_through_overlay_dispatch(
            &mut app,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        );

        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        key_through_overlay_dispatch(&mut app, ctrl_c);
        assert!(
            app.overlay_stack.has_overlay(),
            "first ctrl-c only leaves the half-typed answer"
        );
        assert!(!app.quit);
        assert_eq!(
            rx.try_recv().ok(),
            None,
            "nothing is sent while the card stands"
        );

        key_through_overlay_dispatch(&mut app, ctrl_c);
        assert!(
            !app.overlay_stack.has_overlay(),
            "second ctrl-c dismisses the card"
        );
        assert!(!app.quit);
        assert_eq!(
            rx.recv().unwrap(),
            vec![String::new()],
            "unanswered is skipped, sent on the reply channel"
        );
    }

    /// The quit arm survives only back-to-back Ctrl-C presses: a key
    /// claimed by an early return above the ladder — the keymap table, the
    /// mode cycle, the graph-fix chord — is still another key between the
    /// two presses, so it disarms and the next Ctrl-C re-arms instead of
    /// quitting.
    #[test]
    fn an_intervening_key_disarms_the_ctrl_c_quit_arm_before_the_ladder() {
        let ctrl_c = || KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let root = std::path::Path::new(".");
        for (name, intervening) in [
            (
                "keymap-claimed chord",
                KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT),
            ),
            (
                "mode cycle",
                KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE),
            ),
            (
                "graph-fix chord",
                KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL),
            ),
        ] {
            let mut app = App::new("s", false);
            if name == "keymap-claimed chord" {
                app.surface_keymap.rebind(crate::tui::keymap::KeyBinding {
                    key: "alt+d".into(),
                    action: "surface: review".into(),
                    description: "bound by /keymap".into(),
                });
            }
            handle_key(&mut app, ctrl_c(), root);
            assert!(app.ctrl_c_armed, "{name}: first ctrl-c arms");
            handle_key(&mut app, intervening, root);
            assert!(!app.ctrl_c_armed, "{name}: the intervening key disarms");
            handle_key(&mut app, ctrl_c(), root);
            assert!(
                !app.quit,
                "{name}: ctrl-c after another key re-arms, never quits"
            );
            assert!(app.ctrl_c_armed, "{name}: and the arm is set again");
        }
    }

    /// Ctrl-D must not end the session in one press while a turn is
    /// running: the first press arms, the second quits. Idle it still
    /// quits at once from an empty prompt, and a standing draft is never
    /// thrown away by it.
    #[test]
    fn ctrl_d_while_busy_needs_a_second_press_to_quit() {
        let ctrl_d = || KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        let root = std::path::Path::new(".");

        let mut busy = App::new("s", false);
        busy.busy = true;
        handle_key(&mut busy, ctrl_d(), root);
        assert!(
            !busy.quit,
            "first busy ctrl-d arms instead of quitting mid-turn"
        );
        assert!(busy.ctrl_c_armed);
        handle_key(&mut busy, ctrl_d(), root);
        assert!(busy.quit, "second busy ctrl-d quits");

        let mut idle = App::new("s", false);
        handle_key(&mut idle, ctrl_d(), root);
        assert!(idle.quit, "idle ctrl-d from an empty prompt quits at once");

        let mut drafting = App::new("s", false);
        drafting.busy = true;
        drafting.draft("keep this".to_string());
        handle_key(&mut drafting, ctrl_d(), root);
        assert!(!drafting.quit, "ctrl-d never throws away a draft");
        assert_eq!(drafting.input, "keep this");
    }

    /// The slash rung closes the list and keeps the line; the next press
    /// clears the draft. A terminal reporting Ctrl+Shift+C as an uppercase
    /// `C` follows the same ladder as lowercase.
    #[test]
    fn ctrl_c_closes_the_slash_list_before_the_draft_and_uppercase_matches() {
        let root = std::path::Path::new(".");
        let mut app = App::new("s", false);
        app.draft("/he".to_string());
        assert!(app.slash.is_open(), "the dropdown is open on the draft");

        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            root,
        );
        assert!(!app.slash.is_open(), "ctrl-c closes the list");
        assert_eq!(app.input, "/he", "closing the list keeps the line");
        assert!(!app.quit);

        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('C'), KeyModifiers::CONTROL),
            root,
        );
        assert!(
            app.input.is_empty(),
            "uppercase ctrl-c clears the draft next"
        );
        assert!(!app.quit);

        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('C'), KeyModifiers::CONTROL),
            root,
        );
        assert!(
            app.ctrl_c_armed && !app.quit,
            "uppercase ctrl-c arms like lowercase"
        );
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            root,
        );
        assert!(app.quit, "the paired press quits in either case");
    }

    #[test]
    fn identity_caption_only_names_chosen_sessions_and_hides_placeholder_org_names() {
        let default_org = crate::auth::Identity {
            email: "dev@example.com".to_string(),
            org_name: "Default".to_string(),
            role: "owner".to_string(),
        };
        let team = crate::auth::Identity {
            email: "dev@example.com".to_string(),
            org_name: "Astrivya".to_string(),
            role: "owner".to_string(),
        };
        let personal = crate::auth::Identity {
            email: "dev@example.com".to_string(),
            org_name: "personal".to_string(),
            role: "owner".to_string(),
        };

        // Auto-generated conversations and the default stay quiet.
        for name in [crate::session::DEFAULT_SESSION, "chat-35", "chat"] {
            assert_eq!(identity_line(Some(&default_org), name), "", "{name}");
            assert_eq!(identity_line(None, name), "", "{name}");
        }

        // Chosen names keep their identity, with clear account wording.
        assert_eq!(
            identity_line(Some(&default_org), "payments"),
            "session \"payments\" · signed in"
        );
        assert_eq!(
            identity_line(Some(&team), "payments"),
            "session \"payments\" · signed in · Astrivya"
        );
        assert_eq!(
            identity_line(Some(&personal), "payments"),
            "session \"payments\" · personal account"
        );
        assert_eq!(
            identity_line(None, "payments"),
            "session \"payments\" · local workspace"
        );
    }

    /// D3: a chord bound through the keymap table switches surfaces — the
    /// persisted binding is consulted before any hardcoded arm.
    #[test]
    fn a_rebound_key_switches_the_surface_via_the_keymap_table() {
        let mut app = App::new("s", false);
        app.surface_keymap.rebind(crate::tui::keymap::KeyBinding {
            key: "alt+d".into(),
            action: "surface: review".into(),
            description: "bound by /keymap".into(),
        });
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT),
            std::path::Path::new("."),
        );
        assert_eq!(app.surface, crate::tui::surface::Surface::Review);
        assert_eq!(app.focus_owner, "review");
        assert!(app.input.is_empty(), "a bound chord is not a character");
    }

    /// D2: Ctrl+4 means the same thing busy or idle — Memory surface plus
    /// the vault browser, never the old pane-focus meaning.
    #[test]
    fn ctrl_4_is_memory_plus_vault_busy_or_idle() {
        for busy in [false, true] {
            let mut app = App::new("s", false);
            app.busy = busy;
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Char('4'), KeyModifiers::CONTROL),
                std::path::Path::new("."),
            );
            assert_eq!(
                app.surface,
                crate::tui::surface::Surface::Memory,
                "busy={busy}"
            );
            assert!(
                app.overlay_stack
                    .top_is(crate::tui::overlays::OverlayKind::Vault),
                "busy={busy}: the vault browser is the surface's content"
            );
            assert_eq!(app.active_pane, 0, "busy={busy}: no pane-focus meaning");
        }
    }

    /// A stashed preview belongs only to the raw path it was previewed from.
    #[test]
    fn a_stashed_preview_matches_only_its_own_raw_path() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let preview = crate::cd::preview(&ctx, ".").unwrap();
        assert!(preview_matches(&preview, "."));
        assert!(preview_matches(&preview, "  .  "));
        assert!(!preview_matches(&preview, ".."));
    }

    /// Bare `/cd` lists the current folder's subdirectories and selects the
    /// first row. Choosing a row goes through the same trust check as a typed
    /// path; opening the list itself changes nothing.
    #[test]
    fn bare_cd_opens_a_sorted_directory_picker() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join("README.md"), "not a directory").unwrap();
        let mut ctx = context(dir.path());
        let mut app = App::new("s", false);
        let store = SessionStore::new(dir.path().join("sessions"));
        let session = Session::new(crate::session::SESSION_MODEL);
        inline_cd(
            &mut app,
            &mut ctx,
            &store,
            &session,
            "/cd",
            &crate::cli::CdArgs::default(),
        );
        let picker = app.cd_picker.as_ref().expect("the picker state");
        let names: Vec<String> = picker
            .entries
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["docs", "src"], "sorted folders, no files");
        assert_eq!(picker.selected, 0);
        assert_eq!(picker.root, dir.path());
        assert!(app.pending_cd.is_none(), "opening a list moves nothing");
    }

    #[test]
    fn bare_cd_without_subdirectories_says_so() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("README.md"), "not a directory").unwrap();
        let mut ctx = context(dir.path());
        let mut app = App::new("s", false);
        let store = SessionStore::new(dir.path().join("sessions"));
        let session = Session::new(crate::session::SESSION_MODEL);
        inline_cd(
            &mut app,
            &mut ctx,
            &store,
            &session,
            "/cd",
            &crate::cli::CdArgs::default(),
        );
        let text = &app.entries.last().expect("the empty-list entry").text;
        assert!(text.contains("No subdirectories in"), "{text}");
        assert!(text.contains("/cd <path>"), "{text}");
        assert!(app.cd_picker.is_none());
    }

    /// The way back must not depend on the folder having children: a leaf
    /// folder still opens the card when there is a launch folder to reset to.
    #[test]
    fn bare_cd_in_a_leaf_folder_still_offers_the_reset_row() {
        let dir = tempfile::tempdir().unwrap();
        let launch = dir.path().join("project");
        let leaf = launch.join("leaf");
        std::fs::create_dir_all(&leaf).unwrap();
        std::fs::write(leaf.join("README.md"), "no folders here").unwrap();
        let mut ctx = context(&leaf);
        let mut app = App::new("s", false);
        app.launch_root = launch.clone();
        let store = SessionStore::new(dir.path().join("sessions"));
        let session = Session::new(crate::session::SESSION_MODEL);
        inline_cd(
            &mut app,
            &mut ctx,
            &store,
            &session,
            "/cd",
            &crate::cli::CdArgs::default(),
        );
        let picker = app
            .cd_picker
            .as_ref()
            .expect("the card must open for the reset row");
        assert!(picker.entries.is_empty());
        assert_eq!(picker.root, leaf);
    }

    #[test]
    fn cd_picker_keys_open_or_cancel_the_list() {
        let key = |code, modifiers| KeyEvent::new(code, modifiers);
        assert_eq!(
            cd_picker_action(&key(KeyCode::Up, KeyModifiers::NONE)),
            CdPickerAction::Up
        );
        assert_eq!(
            cd_picker_action(&key(KeyCode::Down, KeyModifiers::NONE)),
            CdPickerAction::Down
        );
        assert_eq!(
            cd_picker_action(&key(KeyCode::Enter, KeyModifiers::NONE)),
            CdPickerAction::Open
        );
        assert_eq!(
            cd_picker_action(&key(KeyCode::Char('r'), KeyModifiers::NONE)),
            CdPickerAction::Reset,
            "r is the card's reset key"
        );
        assert_eq!(
            cd_picker_action(&key(KeyCode::Esc, KeyModifiers::NONE)),
            CdPickerAction::Cancel
        );
        assert_eq!(
            cd_picker_action(&key(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            CdPickerAction::Cancel
        );
        for code in [KeyCode::Char('x'), KeyCode::Tab, KeyCode::Backspace] {
            assert_eq!(
                cd_picker_action(&key(code, KeyModifiers::NONE)),
                CdPickerAction::Keep,
                "{code:?} must leave the folder list standing"
            );
        }
    }

    /// The launch budget is the contract for "immediately": nothing that can
    /// touch SQLite, the keyring, a host config or a network host is allowed
    /// before the first frame. `finish_launch` flips every one of these on
    /// only after the screen has been drawn.
    #[test]
    fn the_first_frame_defers_every_non_essential_read() {
        let first = LaunchPlan::first_frame();
        assert!(!first.first_frame_done);
        assert!(
            !first.vault
                && !first.graph
                && !first.session_usage
                && !first.team_updates
                && !first.home
                && !first.graph_index
                && !first.context
                && !first.provider
                && !first.account
                && !first.project
                && !first.report
                && !first.update_check,
            "a first frame must not wait on machine state: {first:?}"
        );

        let after = LaunchPlan::after_frame();
        assert!(after.first_frame_done);
        assert!(
            after.vault
                && after.graph
                && after.session_usage
                && after.team_updates
                && after.home
                && after.graph_index
                && after.context
                && after.provider
                && after.account
                && after.project
                && after.report
                && after.update_check,
            "everything deferred must actually run after the frame: {after:?}"
        );
    }

    /// A machine with no configured key must not make a provider request just
    /// to draw the composer. The local catalogue metadata is still resolved.
    #[test]
    fn a_no_key_provider_does_not_start_model_discovery() {
        let mut app = App::new("s", false);
        let session = Session::new("model");
        app.config.provider = Some(crate::provider::ProviderConfig {
            kind: Some("kilo".to_string()),
            model: Some("anthropic/claude-sonnet-4.5".to_string()),
            ..Default::default()
        });
        // The snapshot is passed in rather than read from the ambient
        // keyring/env, so the assertion does not depend on this machine.
        let mut settings = provider::Settings::load(&app.config).expect("settings load");
        settings.api_key = None;
        settings.keyless = false;
        let settings = Ok(settings);
        refresh_provider_status(&mut app, &session, Some(&settings));
        assert!(
            app.context_discovery_key.is_none(),
            "no key means no model-list request on launch"
        );
        assert!(
            app.model.contains("no key"),
            "the composer still names the model and why it cannot run: {:?}",
            app.model
        );
    }

    fn receipt(input: u64, output: u64, cost_micros: Option<u64>) -> TurnReceipt {
        TurnReceipt {
            at_ms: 1,
            total_tokens: (input + output) as usize,
            prefix_hash: String::new(),
            layer_tokens: [0; 4],
            pieces: 0,
            input_tokens: input,
            context_window_used: Some(input),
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
            output_tokens: output,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            prompt: String::new(),
            cost_micros,
            turn_id: None,
        }
    }

    #[test]
    fn composer_model_label_follows_the_app_config_after_a_switch() {
        // /models saves the app's config copy, not the startup snapshot. The
        // label beside the prompt has to read that same live copy or it keeps
        // naming the previous model until restart.
        let mut app = App::new("s", false);
        let session = Session::new("old-model");
        app.config.provider = Some(crate::provider::ProviderConfig {
            kind: Some("kilo".to_string()),
            name: Some("kilo".to_string()),
            model: Some("anthropic/claude-sonnet-4.5".to_string()),
            base_url: Some("https://ai-gateway.kilo.ai/api/v1".to_string()),
            ..Default::default()
        });
        refresh_provider_status(&mut app, &session, None);
        assert!(
            app.model.contains("anthropic/claude-sonnet-4.5"),
            "composer label must name the switched model, got {:?}",
            app.model
        );
    }

    #[test]
    fn shift_tab_walks_every_mode_and_ctrl_dot_walks_autonomy() {
        let mut app = App::new("s", false);
        let root = tempfile::tempdir().unwrap();
        app.input = "continue with the draft".into();
        app.cursor = app.input.chars().count();
        let tab = KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT);
        assert_eq!(app.mode, crate::mode::Mode::Build);
        assert_eq!(
            app.autonomy,
            crate::mode::Autonomy::Ask,
            "new sessions ask before writing"
        );
        handle_key(&mut app, tab, root.path());
        assert_eq!(app.mode, crate::mode::Mode::Debug, "build cycles to debug");
        assert_eq!(
            app.autonomy,
            crate::mode::Autonomy::Ask,
            "shift+tab walks modes, not trust"
        );
        assert_eq!(
            app.input, "continue with the draft",
            "reaching every mode must not eat the draft"
        );
        // It keeps walking: debug → review → ask, never into autonomy.
        handle_key(&mut app, tab, root.path());
        assert_eq!(
            app.mode,
            crate::mode::Mode::Review,
            "debug cycles to review"
        );
        handle_key(&mut app, tab, root.path());
        assert_eq!(app.mode, crate::mode::Mode::Ask, "review wraps to ask");
        assert_eq!(app.input, "continue with the draft", "the draft survives");

        // The trust axis keeps its quiet chord, so the famous key stays one thing.
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('.'), KeyModifiers::CONTROL),
            root.path(),
        );
        assert_eq!(
            app.autonomy,
            crate::mode::Autonomy::AcceptEdits,
            "ctrl+. walks the trust axis from Ask"
        );
        assert_eq!(app.mode, crate::mode::Mode::Ask, "ctrl+. is not mode");

        // Alt+A belongs to the Agent Deck and must stay there: a mode shortcut
        // that ate it made the roster unreachable and silently changed mode.
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT),
            root.path(),
        );
        assert_eq!(
            app.mode,
            crate::mode::Mode::Ask,
            "alt+a must not change the mode"
        );
        assert!(
            app.overlay_stack
                .top_is(crate::tui::overlays::OverlayKind::Deck),
            "alt+a opens the Agent Deck"
        );
    }

    #[test]
    fn shift_tab_while_busy_changes_the_next_prompt_not_the_running_turn() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new("s", false);
        app.config_path = dir.path().join("config.toml");
        app.mode = crate::mode::Mode::Plan;
        app.busy = true;
        let (_tx, rx) = mpsc::channel();
        let busy = Busy {
            rx,
            turn_id: 1,
            prompt: "the old prompt".into(),
            model: "m".into(),
            context_provider: "m".into(),
            provider_id: "m".into(),
            reasoning_effort: None,
            pricing: None,
            mode: app.mode,
            cancel: provider::CancelToken::new(),
        };
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
            dir.path(),
        );
        assert_eq!(app.mode, crate::mode::Mode::Build, "the next prompt builds");
        assert_eq!(
            busy.mode,
            crate::mode::Mode::Plan,
            "the turn in flight keeps its own contract"
        );
        assert!(
            app.entries.iter().any(|entry| {
                entry.role == EntryRole::Info
                    && entry.text.contains("mode set to BUILD")
                    && entry.text.contains("applies from the next prompt")
            }),
            "the deferral is visible, not a silent mode switch"
        );
    }

    #[test]
    fn a_switched_mode_does_not_give_the_running_turn_new_follow_ups() {
        fn answer() -> provider::Answer {
            provider::Answer {
                text: "A substantive answer with enough content to earn a follow-up offer."
                    .repeat(3),
                input_tokens: 10,
                context_window_used: Some(10),
                output_tokens: 10,
                input_usage_reported: true,
                output_usage_reported: true,
                provider_requests: 1,
                reasoning_tokens: None,
                cache_read_tokens: None,
                cache_write_tokens: None,
                rounds: 1,
                prompt: String::new(),
                prefix_hash: 0,
                context_tokens: 20,
                layer_tokens: [0; 4],
                pieces: 0,
                dropped: Vec::new(),
                compaction_losses: Vec::new(),
                truncated: false,
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("sessions"));
        let mut session = Session::new("s");
        let mut app = App::new("s", false);
        let (_tx, rx) = mpsc::channel();
        let busy = Busy {
            rx,
            turn_id: 1,
            prompt: "the old prompt".into(),
            model: "m".into(),
            context_provider: "m".into(),
            provider_id: "m".into(),
            reasoning_effort: None,
            pricing: None,
            mode: crate::mode::Mode::Plan,
            cancel: provider::CancelToken::new(),
        };
        // The person switched to Build while it was running, but the turn was
        // planned and read-only: it must not offer "run"/"commit" afterwards.
        app.set_mode(crate::mode::Mode::Build);
        settle(
            &mut app,
            &store,
            &mut session,
            &busy,
            0,
            Ok((
                answer(),
                vec![WriteReceipt {
                    at_ms: 1,
                    path: "src/a.rs".into(),
                    before: "one".into(),
                    after: "two".into(),
                    turn_id: Some(1),
                }],
                Vec::new(),
            )),
        );
        assert!(
            !app.follow_ups_visible(),
            "follow-ups obey the turn's mode, not the live app.mode"
        );
    }

    #[test]
    fn a_settled_turn_closes_with_its_evidence_line() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("sessions"));
        let mut session = Session::new("s");
        let mut app = App::new("s", false);
        let (_tx, rx) = mpsc::channel();
        let busy = Busy {
            rx,
            turn_id: 1,
            prompt: "the old prompt".into(),
            model: "m".into(),
            context_provider: "m".into(),
            provider_id: "m".into(),
            reasoning_effort: None,
            pricing: None,
            mode: crate::mode::Mode::Ask,
            cancel: provider::CancelToken::new(),
        };
        settle(
            &mut app,
            &store,
            &mut session,
            &busy,
            1,
            Ok((
                provider::Answer {
                    text: "an answer".into(),
                    input_tokens: 600,
                    context_window_used: Some(600),
                    output_tokens: 600,
                    input_usage_reported: true,
                    output_usage_reported: true,
                    provider_requests: 1,
                    reasoning_tokens: None,
                    cache_read_tokens: None,
                    cache_write_tokens: None,
                    rounds: 1,
                    prompt: String::new(),
                    prefix_hash: 0,
                    context_tokens: 1200,
                    layer_tokens: [0; 4],
                    pieces: 0,
                    dropped: Vec::new(),
                    compaction_losses: Vec::new(),
                    truncated: false,
                },
                Vec::new(),
                Vec::new(),
            )),
        );
        let answer = app
            .entries
            .iter()
            .find(|entry| entry.role == EntryRole::Answer)
            .expect("the answer entry");
        let stats = answer
            .stats
            .clone()
            .expect("the answer carries the compact one-line turn footer");
        assert!(
            stats.contains("1 tool") && stats.contains("1.2k tok") && stats.ends_with("evidence ▸"),
            "compact stats line: {stats}"
        );
        assert!(
            !stats.contains('\n') && !stats.contains("tok/s"),
            "turn footer stays compact on one line: {stats}"
        );
        let detail = answer
            .turn_detail
            .as_deref()
            .expect("full metrics stay one click away in the Evidence overlay");
        assert!(
            detail.contains("tok/s") && detail.contains("1 tool") && detail.contains("1.2k tokens"),
            "overlay detail: {detail}"
        );
        assert!(
            !app.entries.iter().any(|entry| {
                entry.role == EntryRole::Info && entry.text.starts_with("evidence")
            }),
            "the evidence line is folded into the answer stats, not a second bullet"
        );
        assert!(
            !app.overlay_stack.has_overlay(),
            "the per-answer line is not the five-page evidence header"
        );
    }

    #[test]
    fn a_second_prompt_while_busy_steers_now_instead_of_queuing() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = context(dir.path());
        let store = SessionStore::new(ctx.sessions_dir.clone());
        let mut session = Session::new("s");
        let mut app = App::new("s", false);
        app.config = ctx.config.clone();
        app.config_path = ctx.config_path.clone();
        app.busy = true;
        app.input = "/models".into();
        app.cursor = app.input.chars().count();
        app.pending_submit = true;
        app.approval = Some("a waiting approval".into());
        let (_tx, rx) = mpsc::channel();
        let (reply, _answer) = mpsc::channel();
        let discarded_token = provider::CancelToken::new();
        let mut busy = Some(Busy {
            rx,
            turn_id: 1,
            prompt: "the old prompt".into(),
            model: "m".into(),
            context_provider: "m".into(),
            provider_id: "m".into(),
            reasoning_effort: None,
            pricing: None,
            mode: crate::mode::Mode::Build,
            cancel: discarded_token.clone(),
        });
        let mut approval = Some(Pending {
            reply,
            title: "old approval".into(),
        });
        handle_submit(
            &mut app,
            &mut ctx,
            &store,
            &mut session,
            &mut busy,
            &mut approval,
        );
        assert!(approval.is_none(), "the old turn's approval goes with it");
        assert!(
            discarded_token.is_cancelled(),
            "discarding a turn cancels its token, not just its receiver"
        );
        assert!(
            app.entries.iter().any(|entry| {
                entry.role == EntryRole::Info
                    && entry.text.contains("steering — previous turn discarded")
            }),
            "the steer is visible"
        );
        assert!(
            !app.entries
                .iter()
                .any(|entry| entry.text.contains("queued:")),
            "there is no command queue to sit in"
        );
        assert!(
            app.overlay_stack.has_overlay() || busy.is_some(),
            "the new line starts now, either as a surface or a turn"
        );
    }

    #[test]
    fn build_mode_auto_approves_local_writes_and_still_prompts_for_external_systems() {
        let (tx, rx) = mpsc::channel();
        // Nothing reads the screen channel, so a prompt would read as a no.
        drop(rx);
        let mut approver = PolicyApprover {
            screen: AskOnScreen { tx },
            autonomy: crate::mode::Autonomy::Ask,
            mode: crate::mode::Mode::Build,
            mode_decided: false,
            mode_refusal: None,
        };
        use provider::Approver as _;
        for tool in [
            "run_command",
            "edit_file",
            "write_file",
            "create_dir",
            "vault_remember",
        ] {
            assert!(
                approver.approve(&provider::ApprovalRequest {
                    tool,
                    title: format!("{tool} in the workspace"),
                    body: String::new(),
                    classification: provider::ApprovalClassification::Allow,
                }),
                "{tool} runs on the folder trust in Build mode"
            );
            assert_eq!(approver.decision_rule(), Some("mode"));
        }
        assert!(
            !approver.approve(&provider::ApprovalRequest {
                tool: "mcp_call",
                title: "run MCP github.create_issue".into(),
                body: String::new(),
                classification: provider::ApprovalClassification::Allow,
            }),
            "an external system still needs the screen, whatever the mode"
        );
        assert_eq!(approver.decision_rule(), None);
    }

    #[test]
    fn ask_classified_command_prompts_in_build_and_debug_whatever_the_autonomy() {
        use provider::Approver as _;
        // The rules engine said Ask: neither Build/Debug nor any autonomy
        // level may waive the prompt the way Allow-classified local writes
        // are waived above.
        for mode in [crate::mode::Mode::Build, crate::mode::Mode::Debug] {
            for autonomy in crate::mode::Autonomy::ALL {
                let (tx, rx) = mpsc::channel();
                let responder = std::thread::spawn(move || {
                    if let Ok(TurnEvent::Ask { request, reply }) = rx.recv() {
                        assert_eq!(
                            request.classification,
                            provider::ApprovalClassification::Ask,
                            "the screen sees the Ask classification, not a bare prompt"
                        );
                        let _ = reply.send(true);
                    }
                });
                let mut approver = PolicyApprover {
                    screen: AskOnScreen { tx },
                    autonomy,
                    mode,
                    mode_decided: false,
                    mode_refusal: None,
                };
                assert!(
                    approver.approve(&provider::ApprovalRequest {
                        tool: "run_command",
                        title: "run curl https://example.com/x".into(),
                        body: String::new(),
                        classification: provider::ApprovalClassification::Ask,
                    }),
                    "{mode}/{autonomy}: an Ask-classified command reaches the screen"
                );
                assert_eq!(
                    approver.decision_rule(),
                    None,
                    "{mode}/{autonomy}: the screen decided this one, not the mode"
                );
                responder.join().unwrap();
            }
        }
        // With no screen to answer, an Ask is a refusal — never the silent
        // auto-approve Build used to give it.
        let (tx, rx) = mpsc::channel();
        drop(rx);
        let mut approver = PolicyApprover {
            screen: AskOnScreen { tx },
            autonomy: crate::mode::Autonomy::Auto,
            mode: crate::mode::Mode::Build,
            mode_decided: false,
            mode_refusal: None,
        };
        assert!(
            !approver.approve(&provider::ApprovalRequest {
                tool: "run_command",
                title: "run curl https://example.com/x".into(),
                body: String::new(),
                classification: provider::ApprovalClassification::Ask,
            }),
            "an unanswered Ask prompt refuses instead of running receipted"
        );
        assert_eq!(approver.decision_rule(), None);
    }

    #[test]
    fn ask_classified_command_is_refused_without_a_prompt_in_read_only_modes() {
        use provider::Approver as _;
        // Ask/Plan refuse the operation itself: the Ask classification does
        // not turn a read-only mode into a prompt-and-allow.
        for mode in [crate::mode::Mode::Ask, crate::mode::Mode::Plan] {
            let (tx, rx) = mpsc::channel();
            drop(rx);
            let mut approver = PolicyApprover {
                screen: AskOnScreen { tx },
                autonomy: crate::mode::Autonomy::Auto,
                mode,
                mode_decided: false,
                mode_refusal: None,
            };
            assert!(
                !approver.approve(&provider::ApprovalRequest {
                    tool: "run_command",
                    title: "run curl https://example.com/x".into(),
                    body: String::new(),
                    classification: provider::ApprovalClassification::Ask,
                }),
                "{mode} refuses the Ask-classified command without prompting"
            );
            let reason = approver.refusal_reason().expect("a rule-based refusal");
            assert!(reason.contains("read-only"), "{reason}");
            assert_eq!(approver.decision_rule(), Some("mode"));
        }
    }

    #[test]
    fn read_only_modes_refuse_local_writes_with_a_reason_and_no_prompt() {
        use provider::Approver as _;
        for mode in [crate::mode::Mode::Ask, crate::mode::Mode::Plan] {
            let (tx, rx) = mpsc::channel();
            drop(rx);
            let mut approver = PolicyApprover {
                screen: AskOnScreen { tx },
                autonomy: crate::mode::Autonomy::Auto,
                mode,
                mode_decided: false,
                mode_refusal: None,
            };
            assert!(
                !approver.approve(&provider::ApprovalRequest {
                    tool: "run_command",
                    title: "run cargo test".into(),
                    body: String::new(),
                    classification: provider::ApprovalClassification::Allow,
                }),
                "{mode} must not ask the screen or run the command"
            );
            let reason = approver.refusal_reason().expect("a rule-based refusal");
            assert!(reason.contains(mode.as_str()), "{reason}");
            assert!(reason.contains("read-only"), "{reason}");
            assert_eq!(approver.decision_rule(), Some("mode"));
        }
    }

    #[test]
    fn plan_mode_still_allows_its_one_plan_document_write() {
        let (tx, rx) = mpsc::channel();
        drop(rx);
        let mut approver = PolicyApprover {
            screen: AskOnScreen { tx },
            autonomy: crate::mode::Autonomy::AcceptEdits,
            mode: crate::mode::Mode::Plan,
            mode_decided: false,
            mode_refusal: None,
        };
        use provider::Approver as _;
        for tool in ["edit_file", "write_file"] {
            assert!(approver.approve(&provider::ApprovalRequest {
                tool,
                title: "create plans/01-work.md".into(),
                body: String::new(),
                classification: provider::ApprovalClassification::Allow,
            }));
            assert_eq!(approver.decision_rule(), None, "autonomy decided this one");
        }
    }

    #[test]
    fn plan_mode_ask_autonomy_screens_the_plan_document_write() {
        let (tx, rx) = mpsc::channel();
        let responder = std::thread::spawn(move || {
            if let Ok(TurnEvent::Ask { reply, .. }) = rx.recv() {
                let _ = reply.send(true);
            }
        });
        let mut approver = PolicyApprover {
            screen: AskOnScreen { tx },
            autonomy: crate::mode::Autonomy::Ask,
            mode: crate::mode::Mode::Plan,
            mode_decided: false,
            mode_refusal: None,
        };
        use provider::Approver as _;
        assert!(
            approver.approve(&provider::ApprovalRequest {
                tool: "edit_file",
                title: "create plans/01-work.md".into(),
                body: String::new(),
                classification: provider::ApprovalClassification::Allow,
            }),
            "Ask autonomy screens the plan write instead of silently refusing it"
        );
        assert_eq!(
            approver.decision_rule(),
            None,
            "the screen decided this one"
        );
        responder.join().unwrap();

        let (tx, rx) = mpsc::channel();
        let responder = std::thread::spawn(move || {
            if let Ok(TurnEvent::Ask { reply, .. }) = rx.recv() {
                let _ = reply.send(true);
            }
        });
        let mut approver = PolicyApprover {
            screen: AskOnScreen { tx },
            autonomy: crate::mode::Autonomy::Ask,
            mode: crate::mode::Mode::Plan,
            mode_decided: false,
            mode_refusal: None,
        };
        assert!(
            approver.approve(&provider::ApprovalRequest {
                tool: "write_file",
                title: "create plans/01-work.md".into(),
                body: String::new(),
                classification: provider::ApprovalClassification::Allow,
            }),
            "Ask autonomy screens a write_file plan write the same way"
        );
        assert_eq!(
            approver.decision_rule(),
            None,
            "the screen decided this one"
        );
        responder.join().unwrap();
    }

    #[test]
    fn composer_editing_shortcuts_dispatch_from_keys() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut app = App::new("s", false);
        app.input = "alpha beta gamma".into();
        app.cursor = app.input.chars().count();

        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Backspace, KeyModifiers::CONTROL),
            root,
        );
        assert_eq!(app.input, "alpha beta ");
        assert_eq!(app.cursor, 11);

        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL | KeyModifiers::SHIFT),
            root,
        );
        assert_eq!(app.selected_input().as_deref(), Some("beta "));

        handle_key(
            &mut app,
            KeyEvent::new(
                KeyCode::Char('a'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            ),
            root,
        );
        assert_eq!(app.selected_input().as_deref(), Some("alpha beta "));

        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            root,
        );
        assert!(app.composer_anchor.is_none());
        assert_eq!(app.input, "alpha beta ");

        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            root,
        );
        assert_eq!(app.input, "");
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL),
            root,
        );
        assert_eq!(app.input, "alpha beta ");
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL),
            root,
        );
        assert_eq!(app.input, "");

        app.input = "one\ntwo".into();
        app.cursor = app.input.chars().count();
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
            root,
        );
        assert_eq!(app.cursor, 4);
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
            root,
        );
        assert_eq!(app.cursor, 7);
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Home, KeyModifiers::SHIFT),
            root,
        );
        assert_eq!(app.selected_input().as_deref(), Some("two"));
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
            root,
        );
        assert_eq!(app.input, "one\n");
    }

    #[test]
    fn a_number_key_fills_the_composer_without_sending() {
        let mut app = App::new("s", false);
        app.push(EntryRole::Answer, "a substantive answer with real content");
        let items = crate::tui::app::derive_followups(&crate::tui::app::TurnFacts {
            tools: vec![("cargo test".into(), true)],
            writes: vec!["/ws/src/main.rs".into()],
        });
        let expected = items[0].prompt.clone();
        app.set_follow_ups(Some(0), items);
        let root = tempfile::tempdir().unwrap();
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
            root.path(),
        );
        assert_eq!(app.input, expected);
        assert!(!app.pending_submit, "selection alone never starts a task");
    }

    #[test]
    fn a_number_key_answers_a_clarification_question_in_one_press() {
        let mut app = App::new("s", false);
        app.push(
            EntryRole::Answer,
            "What is the main purpose?\n\nA) Room bookings\nB) Billing",
        );
        app.set_follow_ups(
            Some(0),
            crate::tui::app::clarification_choices("A) Room bookings\nB) Billing"),
        );
        let root = tempfile::tempdir().unwrap();
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
            root.path(),
        );
        assert_eq!(app.input, "B) Billing");
        assert!(
            app.pending_submit,
            "choosing an option is the answer, not a draft"
        );
    }

    #[test]
    fn a_number_key_in_a_draft_is_just_a_character() {
        let mut app = App::new("s", false);
        app.push(EntryRole::Answer, "a substantive answer with real content");
        app.set_follow_ups(
            Some(0),
            crate::tui::app::derive_followups(&crate::tui::app::TurnFacts {
                writes: vec!["/ws/src/main.rs".into()],
                ..crate::tui::app::TurnFacts::default()
            }),
        );
        app.input = "draft".into();
        app.cursor = 5;
        let root = tempfile::tempdir().unwrap();
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
            root.path(),
        );
        assert_eq!(app.input, "draft1", "normal typing is never stolen");
    }

    #[test]
    fn enter_from_a_focused_followup_fills_the_draft() {
        let mut app = App::new("s", false);
        app.push(EntryRole::Answer, "a substantive answer with real content");
        let items = crate::tui::app::derive_followups(&crate::tui::app::TurnFacts {
            writes: vec!["/ws/src/main.rs".into()],
            ..crate::tui::app::TurnFacts::default()
        });
        let expected = items[0].prompt.clone();
        app.set_follow_ups(Some(0), items);
        app.focus_follow_up_relative(1);
        assert_eq!(app.follow_up_focus, Some(0));
        let root = tempfile::tempdir().unwrap();
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            root.path(),
        );
        assert_eq!(app.input, expected);
        assert!(!app.pending_submit);
    }

    #[test]
    fn next_commands_are_rewritten_for_the_session() {
        let data = serde_json::json!({
            "next_commands": ["memnoth vault status", "memnoth kg index"]
        });
        let text = answer_with_next("wrote 2 facts", &data);
        assert!(text.starts_with("wrote 2 facts"), "{text}");
        assert!(text.contains("\nnext\n  /vault status"), "{text}");
        assert!(text.contains("  /kg index"), "{text}");
    }

    #[test]
    fn an_answer_with_no_follow_ups_is_left_alone() {
        let data = serde_json::json!({});
        assert_eq!(answer_with_next("done", &data), "done");
    }

    /// Two exchanges on screen and in the file, as a real session has them.
    fn two_turns(app: &mut App, session: &mut Session) {
        for (question, answer) in [("first", "one"), ("second", "two")] {
            app.push(EntryRole::User, question);
            app.push(EntryRole::Answer, answer);
            session.user(question);
            session.assistant(answer);
        }
    }

    fn edit_of(entry: usize, text: &str) -> crate::tui::app::PendingEdit {
        crate::tui::app::PendingEdit {
            entry,
            text: text.to_string(),
            occurrence: 0,
        }
    }

    /// The point of editing: the model must not read the old answer beside the
    /// new question, and the person must not lose the original conversation.
    #[test]
    fn an_edited_message_cuts_the_turns_after_it_and_keeps_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("sessions"));
        let (mut session, _) = store.load_or_create("s").unwrap();
        let mut app = App::new("s", false);
        two_turns(&mut app, &mut session);

        edit_cut(
            &mut app,
            &store,
            &mut session,
            &edit_of(2, "second"),
            "second, but better",
        );

        let texts: Vec<&str> = session
            .messages
            .iter()
            .map(|m| m.content.as_str())
            .collect();
        assert_eq!(
            texts,
            vec!["first", "one"],
            "the edited turn and its answer are gone"
        );
        assert_eq!(app.entries.len(), 3, "two kept rows and the note");
        let note = &app.entries[2].text;
        assert!(note.contains("-fork-"), "the note names the copy: {note}");

        let copies: Vec<_> = store
            .list()
            .into_iter()
            .filter(|s| s.name.contains("-fork-"))
            .collect();
        assert_eq!(copies.len(), 1, "the whole conversation was kept");
        assert_eq!(copies[0].messages, 4);
        assert_eq!(
            Session::load(&store.path("s").unwrap())
                .unwrap()
                .messages
                .len(),
            2,
            "the cut is on disk, not only in memory"
        );
    }

    #[test]
    fn an_edit_that_became_a_command_cuts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("sessions"));
        let (mut session, _) = store.load_or_create("s").unwrap();
        let mut app = App::new("s", false);
        two_turns(&mut app, &mut session);

        edit_cut(
            &mut app,
            &store,
            &mut session,
            &edit_of(2, "second"),
            "/help",
        );

        assert_eq!(session.messages.len(), 4);
        assert!(app.entries.last().unwrap().text.contains("nothing was cut"));
        assert!(
            store.list().iter().all(|s| !s.name.contains("-fork-")),
            "no copy for no cut"
        );
    }

    /// The screen and the file can drift apart (a `/clear`, a command line
    /// that was never saved); a guess there would cut the wrong turn.
    #[test]
    fn an_edit_that_no_longer_lines_up_cuts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("sessions"));
        let (mut session, _) = store.load_or_create("s").unwrap();
        let mut app = App::new("s", false);
        two_turns(&mut app, &mut session);

        // The row at 2 is no longer the message the edit started from.
        edit_cut(
            &mut app,
            &store,
            &mut session,
            &edit_of(2, "something else"),
            "new",
        );
        assert_eq!(session.messages.len(), 4);

        // On screen, but never saved to the file.
        app.push(EntryRole::User, "/help");
        let entry = app.entries.len() - 1;
        edit_cut(
            &mut app,
            &store,
            &mut session,
            &edit_of(entry, "/help"),
            "new",
        );
        assert_eq!(session.messages.len(), 4);
        assert!(app.entries.last().unwrap().text.contains("never saved"));
    }

    /// A fork keeps the picked turn and its answer, drops what came after,
    /// leaves the original file whole, and asks the loop to open the fork.
    #[test]
    fn a_fork_keeps_the_picked_turn_and_leaves_the_original_alone() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("sessions"));
        let (mut session, _) = store.load_or_create("s").unwrap();
        let mut app = App::new("s", false);
        two_turns(&mut app, &mut session);
        store.save(&session).unwrap();

        let note = fork_at(&mut app, &store, &session, &edit_of(0, "first"))
            .expect("a saved fork has a note to show once it is open");
        assert!(note.contains("s is unchanged"), "{note}");

        let Some(SessionSwitch::Open(name)) = app.pending_session.clone() else {
            panic!(
                "the fork is opened by the switch: {:?}",
                app.pending_session
            );
        };
        assert!(name.starts_with("s-fork-"), "{name}");
        let forked = Session::load(&store.path(&name).unwrap()).unwrap();
        let texts: Vec<&str> = forked.messages.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(texts, vec!["first", "one"]);
        assert_eq!(session.messages.len(), 4, "the live session is untouched");
        assert_eq!(
            Session::load(&store.path("s").unwrap())
                .unwrap()
                .messages
                .len(),
            4,
            "and so is its file"
        );
    }

    #[test]
    fn a_fork_from_a_message_that_was_never_saved_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("sessions"));
        let (mut session, _) = store.load_or_create("s").unwrap();
        let mut app = App::new("s", false);
        two_turns(&mut app, &mut session);
        app.push(EntryRole::User, "/help");
        let entry = app.entries.len() - 1;

        assert_eq!(
            fork_at(&mut app, &store, &session, &edit_of(entry, "/help")),
            None
        );

        assert!(app.pending_session.is_none());
        assert!(store.list().iter().all(|s| !s.name.contains("-fork-")));
        assert!(
            app.entries
                .last()
                .unwrap()
                .text
                .contains("nothing was forked")
        );
    }

    /// A pending edit names a row of this conversation; after a switch it must
    /// not be matched against a row of the next one.
    #[test]
    fn switching_sessions_drops_a_pending_edit() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let store = SessionStore::new(ctx.sessions_dir.clone());
        let (mut session, _) = store.load_or_create("s").unwrap();
        let mut app = App::new("s", false);
        app.pending_edit = Some(edit_of(0, "first"));

        switch_session(
            &ctx,
            &mut app,
            &store,
            &mut session,
            SessionSwitch::New("t".into()),
        )
        .unwrap();

        assert_eq!(app.pending_edit, None);
    }

    /// The same question asked twice: the edit cuts at the one that was picked.
    #[test]
    fn a_repeated_question_is_cut_at_the_copy_that_was_picked() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("sessions"));
        let (mut session, _) = store.load_or_create("s").unwrap();
        let mut app = App::new("s", false);
        for answer in ["a", "b"] {
            app.push(EntryRole::User, "again");
            app.push(EntryRole::Answer, answer);
            session.user("again");
            session.assistant(answer);
        }
        let mut edit = edit_of(2, "again");
        edit.occurrence = 1;

        edit_cut(&mut app, &store, &mut session, &edit, "again, differently");

        let texts: Vec<&str> = session
            .messages
            .iter()
            .map(|m| m.content.as_str())
            .collect();
        assert_eq!(texts, vec!["again", "a"]);
    }

    /// A question typed on the brief is a new conversation, not a message in
    /// the file the brief happens to be standing in front of.
    #[test]
    fn a_prompt_typed_on_the_brief_is_a_new_conversation_not_the_old_one() {
        let mut app = App::new("payments", true);
        app.home = Some(Home::default());
        // Order matters: an entry clears `home_visible`, which is the rule that
        // keeps the brief from covering an answer. The state under test is the
        // one `/home` and a launch produce: history, with the brief in front.
        app.push(EntryRole::User, "the earlier question");
        app.home_visible = true;
        assert!(
            prompt_wants_fresh_chat(&app),
            "the brief over a resumed file must not absorb the new question"
        );

        app.entries.clear();
        assert!(
            !prompt_wants_fresh_chat(&app),
            "an empty conversation is already fresh: switching would create a second empty file"
        );
    }

    /// A verb answers from its own thread, and the screen is usable until it does.
    ///
    /// `/stats` used to run inline with two cloud calls at a 30-second timeout
    /// each, so the frame stopped until the network did — which is reported as
    /// "hangs", not as "slow".
    #[test]
    fn a_verb_answers_without_freezing_the_screen() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let store = SessionStore::new(ctx.sessions_dir.clone());
        let (mut session, _) = store.load_or_create("s").unwrap();
        let mut app = App::new("s", false);

        run_verb(
            &mut app,
            &ctx,
            "/kg status",
            Verb::Kg(crate::cli::KgArgs {
                action: crate::cli::KgCommand::Status,
            }),
        );
        assert_eq!(app.running_verb.as_deref(), Some("/kg status"));

        // A second verb is refused by name rather than queued: two answers would
        // be filed against one prompt, or against none.
        run_verb(
            &mut app,
            &ctx,
            "/vault status",
            Verb::Vault(crate::cli::VaultArgs {
                action: crate::cli::VaultCommand::Status,
            }),
        );
        assert_eq!(app.running_verb.as_deref(), Some("/kg status"));
        assert!(
            app.entries
                .iter()
                .any(|entry| entry.text.contains("still running")),
            "the refusal has to be on screen, not silent"
        );

        let done = wait_for_verb(&mut app);
        assert_eq!(done.prompt, "/kg status", "the answer knows its question");
        finish_verb(&mut app, &store, &mut session, done);
        assert_eq!(
            app.running_verb, None,
            "the slot frees when the answer lands"
        );
        assert!(
            app.entries.iter().any(|entry| {
                matches!(entry.role, EntryRole::Answer | EntryRole::Error)
                    && !entry.text.trim().is_empty()
            }),
            "the answer is in the transcript"
        );
    }

    /// `/theme` and `/screen-reader` are answered inline: the verb never reaches
    /// the worker thread, so they must persist the preference themselves. This is
    /// the regression for the old gap where the TUI intercepted the verb before
    /// the config save ran and the choice was lost on the next launch.
    #[test]
    fn theme_and_screen_reader_verbs_persist_to_config() {
        let _guard = crate::tui::theme::palette_test_guard();
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let mut app = App::new("s", false);
        app.config = ctx.config.clone();
        app.config_path = ctx.config_path.clone();

        run_verb(
            &mut app,
            &ctx,
            "/theme high-contrast",
            Verb::SetTheme(crate::tui::theme::Palette::HighContrast),
        );
        assert_eq!(app.theme, crate::tui::app::Theme::HighContrast);
        let saved = Config::load(&app.config_path).expect("theme must be saved to disk");
        assert_eq!(
            saved.ui.and_then(|ui| ui.theme),
            Some(crate::tui::theme::Palette::HighContrast.id().to_string()),
            "the next launch reads [ui] theme; it must hold what /theme set"
        );

        run_verb(
            &mut app,
            &ctx,
            "/screen-reader plain",
            Verb::SetScreenReader(crate::tui::app::ScreenReaderMode::Plain),
        );
        assert_eq!(app.screen_reader, crate::tui::app::ScreenReaderMode::Plain);
        let saved = Config::load(&app.config_path).expect("screen-reader mode must be saved");
        assert_eq!(
            saved.ui.and_then(|ui| ui.screen_reader),
            Some(
                crate::tui::app::ScreenReaderMode::Plain
                    .as_str()
                    .to_string()
            ),
            "the next launch reads [ui] screen_reader"
        );
    }

    /// `/thinking` writes `[ui] thinking` through one helper, so the slash
    /// command, the palette row and `mn config set ui.thinking` cannot drift.
    #[test]
    fn the_thinking_display_persists_across_launches() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let mut app = App::new("s", false);
        app.config = ctx.config.clone();
        app.config_path = ctx.config_path.clone();

        assert!(
            app.set_thinking(crate::tui::app::ThinkingView::Always),
            "an ordinary config saves"
        );
        assert_eq!(app.thinking_view, crate::tui::app::ThinkingView::Always);
        let saved = Config::load(&app.config_path).expect("thinking display must be saved");
        assert_eq!(
            saved.ui.and_then(|ui| ui.thinking),
            Some("always".to_string()),
            "the next launch reads [ui] thinking"
        );
    }

    #[test]
    fn the_mode_and_autonomy_persist_and_accept_their_spellings() {
        assert!(matches!(parse_line("/mode"), Parsed::Mode(None)));
        assert!(matches!(
            parse_line("/mode debug"),
            Parsed::Mode(Some(crate::mode::Mode::Debug))
        ));
        assert!(matches!(
            parse_line("/mode architect"),
            Parsed::Mode(Some(crate::mode::Mode::Plan))
        ));
        assert!(matches!(parse_line("/mode turbo"), Parsed::Unknown(_)));
        assert!(matches!(
            parse_line("/autonomy auto"),
            Parsed::Autonomy(Some(crate::mode::Autonomy::Auto))
        ));
        assert!(matches!(parse_line("/autonomy"), Parsed::Autonomy(None)));

        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let mut app = App::new("s", false);
        app.config = ctx.config.clone();
        app.config_path = ctx.config_path.clone();
        assert!(app.set_mode(crate::mode::Mode::Review));
        assert!(app.set_autonomy(crate::mode::Autonomy::AcceptEdits));
        let saved = Config::load(&app.config_path).expect("mode must be saved");
        assert_eq!(
            saved.ui.as_ref().and_then(|ui| ui.mode.clone()),
            Some("review".into())
        );
        assert_eq!(
            saved.ui.and_then(|ui| ui.autonomy),
            Some("accept-edits".into()),
            "the next launch keeps the autonomy the person chose"
        );
    }

    /// `/plan` is a mode switch, not only a viewer: submitting it lands
    /// the app in Plan through the same `set_mode` path `/mode plan`
    /// uses, persists `[ui] mode`, and says so in the transcript the
    /// way `/mode` does. The composer border reads its word off
    /// `app.mode.heading()`, so the PLAN banner and this assertion are
    /// the same fact.
    #[test]
    fn plan_slash_command_enters_plan_mode_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let store = SessionStore::new(ctx.sessions_dir.clone());
        let (mut session, _) = store.load_or_create("s").unwrap();
        store.save(&session).unwrap();
        let mut app = App::new("s", false);
        app.config = ctx.config.clone();
        app.config_path = ctx.config_path.clone();
        assert_eq!(app.mode, crate::mode::Mode::Build);

        app.input = "/plan".into();
        app.cursor = app.input.chars().count();
        let _ = submit(&mut app, &ctx, &store, &mut session);

        assert_eq!(app.mode, crate::mode::Mode::Plan);
        assert_eq!(crate::mode::Mode::Plan.heading(), "PLAN");
        let saved = Config::load(&app.config_path).expect("plan mode must be saved");
        assert_eq!(
            saved.ui.and_then(|ui| ui.mode),
            Some("plan".to_string()),
            "the next launch reads [ui] mode; it must hold what /plan set"
        );
        assert!(
            app.entries.iter().any(|entry| {
                entry.role == EntryRole::Info
                    && entry
                        .text
                        .contains("PLAN mode · refuses writes only plans/*.md · saved")
            }),
            "/plan must announce the switch like /mode does: {:?}",
            app.entries
                .iter()
                .map(|entry| &entry.text)
                .collect::<Vec<_>>()
        );
    }

    /// `--disable` is the overlay-only door: the stored plan opens and
    /// the mode that gates the next turn does not move.
    #[test]
    fn plan_slash_command_with_disable_views_without_switching_mode() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let mut app = App::new("s", false);
        app.config = ctx.config.clone();
        app.config_path = ctx.config_path.clone();
        assert!(app.set_mode(crate::mode::Mode::Build));

        open_plan(&mut app, &ctx, Some("s"), None, false);

        assert_eq!(app.mode, crate::mode::Mode::Build);
        assert!(app.overlay_stack.has_overlay(), "the plan still opens");
        assert!(
            !app.entries
                .iter()
                .any(|entry| entry.text.contains("PLAN mode · refuses")),
            "no mode switch was announced: {:?}",
            app.entries
                .iter()
                .map(|entry| &entry.text)
                .collect::<Vec<_>>()
        );
    }

    /// A `/plan` that cannot attach to a session changes no mode:
    /// claiming PLAN for a plan that never opened would be the false
    /// promise the switch exists to remove.
    #[test]
    fn plan_slash_command_without_a_session_leaves_the_mode_alone() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let mut app = App::new("s", false);
        app.config = ctx.config.clone();
        app.config_path = ctx.config_path.clone();
        assert!(app.set_mode(crate::mode::Mode::Build));

        open_plan(&mut app, &ctx, None, None, true);

        assert_eq!(app.mode, crate::mode::Mode::Build);
        assert!(
            app.entries
                .iter()
                .any(|entry| entry.role == EntryRole::Error)
        );
    }

    #[test]
    fn thinking_accepts_its_spellings_and_cycles_when_bare() {
        assert!(matches!(parse_line("/thinking"), Parsed::Thinking(None)));
        assert!(matches!(
            parse_line("/thinking always"),
            Parsed::Thinking(Some(crate::tui::app::ThinkingView::Always))
        ));
        assert!(matches!(
            parse_line("/reasoning never"),
            Parsed::Thinking(Some(_))
        ));
        assert!(matches!(parse_line("/thinking loud"), Parsed::Unknown(_)));
        assert_eq!(
            crate::tui::app::ThinkingView::Auto.cycle(),
            crate::tui::app::ThinkingView::Always
        );
        assert_eq!(
            crate::tui::app::ThinkingView::Never.cycle(),
            crate::tui::app::ThinkingView::Auto
        );
    }

    /// A list verb names the directory tab it opens, so a failed fetch can still
    /// put the person on that page instead of only printing an error.
    #[test]
    fn the_directory_verbs_name_the_tab_they_open() {
        use crate::tui::overlays::DirectoryTab;

        let projects = Verb::Projects(crate::cli::ProjectsArgs {
            action: crate::cli::ProjectsCommand::List(crate::cli::ProjectsListArgs { json: false }),
        });
        assert_eq!(directory_tab(&projects), Some(DirectoryTab::Projects));

        let teams = Verb::Teams(crate::cli::TeamsArgs {
            action: crate::cli::TeamsCommand::List(crate::cli::TeamsListArgs { json: false }),
        });
        assert_eq!(directory_tab(&teams), Some(DirectoryTab::Teams));

        let create = Verb::Projects(crate::cli::ProjectsArgs {
            action: crate::cli::ProjectsCommand::Create(crate::cli::ProjectsCreateArgs {
                name: "acme".into(),
                visibility: None,
                json: false,
            }),
        });
        assert_eq!(
            directory_tab(&create),
            None,
            "only a list is the directory; a write is not"
        );
    }

    /// `/projects` used to stop at a bare `network error` in the transcript,
    /// while `/org` opened the tabbed directory and reported the failure inside
    /// it. A failed list now opens its page, which carries the error and Ctrl+R.
    #[test]
    fn a_failed_project_list_still_opens_the_directory() {
        use crate::tui::overlays::DirectoryTab;

        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let store = SessionStore::new(ctx.sessions_dir.clone());
        let (mut session, _) = store.load_or_create("s").unwrap();
        let mut app = App::new("s", false);

        finish_verb(
            &mut app,
            &store,
            &mut session,
            VerbDone {
                prompt: "/projects".to_string(),
                result: Err("memnoth: network error: error sending request for url \
                     (http://127.0.0.1:8787/api/v1/projects)"
                    .to_string()),
                directory: Some(DirectoryTab::Projects),
                compacted: None,
            },
        );

        assert!(
            app.overlay_stack.has_overlay(),
            "the directory has to be on screen after a failed list"
        );
        let text = app
            .entries
            .last()
            .map(|entry| entry.text.clone())
            .unwrap_or_default();
        assert!(text.contains("Projects unavailable"), "{text}");
        assert!(text.contains("Ctrl+R"), "{text}");
    }

    fn wait_for_verb(app: &mut App) -> VerbDone {
        for _ in 0..500 {
            if let Some(done) = app.try_recv_verb() {
                return done;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the verb never answered on its thread");
    }

    fn context(root: &std::path::Path) -> AppContext {
        AppContext {
            root: root.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: root.join(".memnoth"),
            vault_path: root.join(".memnoth").join("vault.db"),
            namespace: "default".into(),
            graph_path: root.join(".memnoth").join("graph.db"),
            sessions_dir: root.join("sessions"),
            config_path: root.join("config.toml"),
            exe_path: std::path::PathBuf::from("memnoth"),
            config: Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
        }
    }

    #[test]
    fn the_brief_reports_a_fresh_workspace_and_always_leaves_a_runnable_row() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let graph = graph_state(&ctx);
        let session = Session::new(crate::session::SESSION_MODEL);
        let settings = provider::Settings::load(&ctx.config).map_err(|e| e.to_string());
        let home = home(&ctx, "payments", &graph, &session, false, &[], &settings);

        // Not the `solo` prefix: whether this machine is signed in is the
        // machine's business, and a test that fails on the developer's account
        // tells nobody anything. What the brief must always say is which
        // session it opened.
        assert!(
            home.identity.contains("session \"payments\""),
            "{}",
            home.identity
        );

        let vault = home.facts.iter().find(|fact| fact.label == "vault");
        let vault = vault.expect("the vault row is always there");
        assert_eq!(vault.value, "not initialized");
        assert_eq!(vault.state, HomeState::Missing);

        // A briefing that only lists prerequisites tells a new person the
        // product does not work yet.
        assert!(
            home.steps.iter().any(|step| step.runnable),
            "{:?}",
            home.steps
        );
        assert!(
            home.steps.iter().any(|step| step.command == "/vault init"),
            "{:?}",
            home.steps
        );
    }

    #[test]
    fn first_run_home_keeps_only_workspace_actions() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let graph = graph_state(&ctx);
        let session = Session::new(crate::session::SESSION_MODEL);
        let settings = provider::Settings::load(&ctx.config).map_err(|e| e.to_string());
        let fresh = home(&ctx, "first", &graph, &session, true, &[], &settings);
        assert!(fresh.steps.len() <= 4, "{:?}", fresh.steps);
        assert!(
            fresh
                .steps
                .iter()
                .all(|step| step.command != "/doctor" && step.command != "/login")
        );
        assert!(fresh.invitation.is_none());
    }

    #[test]
    fn the_team_section_reports_the_account_before_the_board() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());

        // No account: one actionable row, not a sentence that ends the
        // thought.
        let signed_out = team_updates(&ctx, None, false, &[]);
        assert_eq!(signed_out.len(), 1);
        assert_eq!(signed_out[0].command.as_deref(), Some("/login"));
        assert!(signed_out[0].text.contains("sign in"), "{signed_out:?}");

        // The first launch has no team section at all.
        assert!(team_updates(&ctx, None, true, &[]).is_empty());

        let member = crate::auth::Identity {
            email: "a@example.com".into(),
            org_name: "astrivya".into(),
            role: "member".into(),
        };
        let personal = crate::auth::Identity {
            org_name: String::new(),
            ..member.clone()
        };
        let solo = team_updates(&ctx, Some(&personal), false, &[]);
        assert_eq!(solo[0].command.as_deref(), Some("/teams"));
        assert!(solo[0].text.contains("create a team"), "{solo:?}");

        // A member with no board yet gets the two rows that open one; there is
        // nothing to date, so this is the empty state, not an empty table.
        let empty = team_updates(&ctx, Some(&member), false, &[]);
        assert_eq!(empty.len(), 2);
        assert!(empty.iter().all(|row| row.age.is_empty()));
        assert_eq!(empty[0].command.as_deref(), Some("/teams tasks"));
        assert_eq!(empty[1].command.as_deref(), Some("/teams inbox"));

        // A cloud row needs no local board file, and it is not replaced by the
        // two empty-state actions.
        let remote_row = TeamUpdate {
            age: "just now".into(),
            actor: "sam".into(),
            text: "Finished a session on gpt".into(),
            unread: false,
            command: Some("/teams".into()),
            at: 1,
        };
        let remote_only = team_updates(
            &ctx,
            Some(&member),
            false,
            std::slice::from_ref(&remote_row),
        );
        assert_eq!(remote_only.len(), 1, "{remote_only:?}");
        assert_eq!(remote_only[0].command.as_deref(), Some("/teams"));

        // A message and a task become dated updates, newest first and bounded.
        std::fs::create_dir_all(&ctx.home).unwrap();
        let coord = memnoth_coord::Coord::open(&ctx.coord_path()).unwrap();
        let session = coord.join("sam", 1, "/w").unwrap();
        coord
            .send_message(&session, None, "review src/api.rs")
            .unwrap();
        coord.task_create("fix the parser", "", None).unwrap();

        let rows = team_updates(&ctx, Some(&member), false, &[]);
        assert!(!rows.is_empty() && rows.len() <= 3, "{rows:?}");
        assert!(rows.iter().all(|row| !row.age.is_empty()), "{rows:?}");
        assert!(
            rows.iter().any(|row| row.text.contains("review src/api.rs")
                && row.unread
                && row.actor == "sam"
                && row.command.as_deref() == Some("/teams inbox")),
            "the unread message names its sender and opens the inbox: {rows:?}"
        );
        assert!(
            rows.iter().any(|row| row.text.contains("fix the parser")
                && row.actor == "board"
                && row.command.as_deref() == Some("/teams tasks")),
            "an unclaimed task names the board and opens it: {rows:?}"
        );

        // Remote and local rows share one time-ordered feed, newest first.
        let mut newest = remote_row;
        newest.at = now_ms();
        let merged = team_updates(&ctx, Some(&member), false, &[newest]);
        assert!(merged.len() <= 3, "{merged:?}");
        assert_eq!(merged[0].command.as_deref(), Some("/teams"), "{merged:?}");
    }

    #[test]
    fn a_cloud_row_names_the_actor_and_opens_the_team_directory() {
        let at = chrono::DateTime::parse_from_rfc3339("2026-12-01T09:00:00Z")
            .unwrap()
            .timestamp_millis();
        let row = team_update_from_remote(
            memnoth_cloud_client::UpdateItem {
                kind: "session".into(),
                what: "Finished a session on gpt".into(),
                who: "sam@example.com".into(),
                at: "2026-12-01T09:00:00Z".into(),
            },
            at + 120_000,
        );
        assert_eq!(row.actor, "sam");
        assert_eq!(row.at, at);
        assert_eq!(row.command.as_deref(), Some("/teams"));
        assert!(row.text.contains("Finished a session"), "{row:?}");
        assert!(!row.age.is_empty(), "{row:?}");
    }

    #[test]
    fn the_context_pane_reports_tokens_and_the_estimated_cost() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let mut session = Session::new("claude-sonnet-4-5");
        assert!(
            context_pane(&ctx, &session).contains("no model turns yet"),
            "a fresh session says so instead of showing zeroes"
        );

        // 1.2M in at $3/Mtok plus 0.4M out at $15/Mtok is $9.60.
        session.account(1_200_000, 400_000);
        session.record_receipt(receipt(1_200_000, 400_000, Some(9_600_000)));

        let pane = context_pane(&ctx, &session);
        assert!(pane.contains("1 turn(s)"), "{pane}");
        assert!(pane.contains("~$9.60"), "{pane}");
        assert!(pane.contains("estimate"), "{pane}");
    }

    #[test]
    fn an_unpriced_turn_is_reported_as_unknown_rather_than_free() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let mut session = Session::new("some-local-model");
        session.account(10, 5);
        session.record_receipt(receipt(10, 5, None));

        let pane = context_pane(&ctx, &session);
        assert!(pane.contains("cost unknown"), "{pane}");
        assert!(!pane.contains("$0.00"), "{pane}");
    }

    #[test]
    fn an_older_turn_is_priced_from_the_rate_in_force() {
        // Receipts written before a model had a price carry no `cost_micros`.
        // The rate is still known, so the bill is shown rather than leaving the
        // conversation permanently "cost unknown".
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let mut session = Session::new("claude-sonnet-4-5");
        session.account(1_000_000, 0);
        session.record_receipt(receipt(1_000_000, 0, None));

        let pane = context_pane(&ctx, &session);
        assert!(pane.contains("~$3.00 (estimate)"), "{pane}");
        assert!(
            spend_line(&ctx, &session).contains("~$3.00"),
            "{}",
            spend_line(&ctx, &session)
        );
    }

    #[test]
    fn a_configured_rate_prices_an_older_turn_on_that_model() {
        // `[provider]` is what this deployment actually pays, so it outranks the
        // published list price for the model it was written for.
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = context(dir.path());
        ctx.config.provider = Some(crate::provider::ProviderConfig {
            model: Some("claude-sonnet-4-5".to_string()),
            input_per_mtok: Some(1.0),
            output_per_mtok: Some(2.0),
            ..Default::default()
        });
        let mut session = Session::new("claude-sonnet-4-5");
        session.account(1_000_000, 0);
        session.record_receipt(receipt(1_000_000, 0, None));

        let pane = context_pane(&ctx, &session);
        assert!(pane.contains("~$1.00 (estimate)"), "{pane}");
        assert!(
            spend_line(&ctx, &session).contains("~$1.00"),
            "{}",
            spend_line(&ctx, &session)
        );
    }

    #[test]
    fn a_free_model_says_free_rather_than_asking_for_rates() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let mut session = Session::new("kilo-auto/free");
        session.account(6_000, 228);
        session.record_receipt(receipt(6_000, 228, None));

        let pane = context_pane(&ctx, &session);
        assert!(pane.contains("free"), "{pane}");
        assert!(!pane.contains("cost unknown"), "{pane}");
        assert!(
            spend_line(&ctx, &session).ends_with("free"),
            "{}",
            spend_line(&ctx, &session)
        );
    }

    #[test]
    fn a_background_job_asks_the_same_question_as_a_foreground_one() {
        // The rail used to start whatever it was given. A job is a process with
        // the person's permissions, so it asks first — and the box has to know
        // the answer puts it on the rail, not in the transcript.
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let mut app = App::new("s", false);
        run_tasks(
            &mut app,
            &ctx,
            TasksCommand::Run("rm -rf build".to_string()),
        );
        let pending = app.pending_shell.expect("a destructive job asks first");
        assert!(pending.background, "yes starts a job, not a foreground run");
        assert!(
            pending.prompt().contains("background job"),
            "{}",
            pending.prompt()
        );
        assert!(
            app.jobs.get("job-1").is_none(),
            "nothing started unapproved"
        );
    }

    #[test]
    fn a_denied_command_never_becomes_a_job() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let mut app = App::new("s", false);
        run_tasks(
            &mut app,
            &ctx,
            TasksCommand::Run("sudo rm -rf /tmp/x".to_string()),
        );
        let last = app.entries.last().expect("a line saying why");
        assert!(format!("{last:?}").contains("denied"), "{last:?}");
        assert!(app.pending_shell.is_none(), "a deny is not a question");
        assert!(app.jobs.get("job-1").is_none());
    }

    #[test]
    fn the_activity_strip_names_this_session_and_the_conversations_beside_it() {
        // A home screen with no activity on it is a header: the strip is the
        // only row that says the tool has been used.
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let store = SessionStore::new(&ctx.sessions_dir);
        let mut other = store.create("payments").unwrap();
        store
            .record(
                &mut other,
                "index the payments service",
                "indexed 412 files",
            )
            .unwrap();

        let mut session = Session::new("claude-sonnet-4-5");
        session.id = "session".to_string();
        session.messages.push(memnoth_session::Message::new(
            Role::User,
            "why does the retry cap reset after a restart",
        ));

        let rows = recent_activity(&ctx, "session", &session);
        assert!(rows.len() <= 3, "{rows:?}");
        assert!(rows.iter().any(|row| row.contains("payments")), "{rows:?}");
        assert!(
            rows.iter().any(|row| row.contains("this session")),
            "{rows:?}"
        );
    }

    /// One keystroke through the real key handler, which is where the dropdown
    /// and the prompt agree or disagree.
    fn press(app: &mut App, code: KeyCode) {
        handle_key(
            app,
            KeyEvent::new(code, KeyModifiers::NONE),
            std::path::Path::new("."),
        );
    }

    /// One keystroke with Alt held: the agent key layer.
    fn press_alt(app: &mut App, code: KeyCode) {
        handle_key(
            app,
            KeyEvent::new(code, KeyModifiers::ALT),
            std::path::Path::new("."),
        );
    }

    #[test]
    fn alt_a_opens_the_deck_and_alt_t_the_trace_without_typing() {
        let mut app = App::new("s", false);
        let empty = format!("{:?}", app.overlay_stack);

        press_alt(&mut app, KeyCode::Char('a'));
        let after_deck = format!("{:?}", app.overlay_stack);
        assert_ne!(empty, after_deck, "alt-a opens the agent deck");

        press_alt(&mut app, KeyCode::Char('t'));
        let after_trace = format!("{:?}", app.overlay_stack);
        assert_ne!(after_deck, after_trace, "alt-t stacks the trace");

        // Neither key is a letter: the prompt is unchanged, so a chord cannot
        // half-open a screen and half-type a message.
        assert!(app.input.is_empty(), "{:?}", app.input);
    }

    #[test]
    fn ctrl_digits_switch_surfaces_and_name_the_focus_owner() {
        let mut app = App::new("s", false);
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('3'), KeyModifiers::CONTROL),
            std::path::Path::new("."),
        );
        assert_eq!(app.surface, crate::tui::surface::Surface::Agents);
        // The status line names the owner the surface calls itself: "agent",
        // not the surface's plural title.
        assert_eq!(app.focus_owner, "agent");
        assert!(app.input.is_empty(), "a surface key is not a character");
    }

    #[test]
    fn a_slash_opens_the_dropdown_and_the_arrows_walk_it() {
        let mut app = App::new("s", false);
        press(&mut app, KeyCode::Char('/'));
        assert!(app.slash.is_open(), "a slash lists the commands");

        let first = app.slash.selected_index();
        press(&mut app, KeyCode::Down);
        assert_ne!(
            app.slash.selected_index(),
            first,
            "down moves the highlight, not the history"
        );
        press(&mut app, KeyCode::Up);
        assert_eq!(app.slash.selected_index(), first, "up comes back");

        // Navigating the list must never run the line it describes.
        assert_eq!(app.input, "/");
        assert!(!app.pending_submit);
    }

    #[test]
    fn tab_fills_the_prompt_and_enter_runs_it() {
        let mut app = App::new("s", false);
        for ch in "/help".chars() {
            press(&mut app, KeyCode::Char(ch));
        }

        press(&mut app, KeyCode::Tab);
        assert_eq!(app.input, "/help", "the pick lands in the prompt");
        assert!(!app.pending_submit, "a completion key never runs the line");
        assert!(!app.slash.is_open(), "the pick closes the list");

        press(&mut app, KeyCode::Enter);
        assert!(app.pending_submit, "enter on a finished line runs it");
    }

    /// `/onboarding` is the way back to the first-run tour. It has to be in the
    /// dropdown — a command only the parser knows is unreachable in practice —
    /// and it opens the tour instead of landing an error line in the transcript.
    #[test]
    fn onboarding_is_offered_and_opens_the_tour() {
        assert!(
            matches!(parse_line("/onboarding"), Parsed::Onboarding),
            "/onboarding must parse with no arguments"
        );
        assert!(
            crate::tui::overlays::command_rows::palette_items()
                .iter()
                .any(|item| item.command == "/onboarding"),
            "the `/` dropdown must offer /onboarding"
        );

        let mut app = App::new("s", false);
        for ch in "/onboarding".chars() {
            press(&mut app, KeyCode::Char(ch));
        }
        assert_eq!(app.input, "/onboarding", "the line is in the prompt");

        // `create_overlay` plus `push`, not `open_overlay`: `show()` is the
        // tour's own no-I/O entry point, while `on_open` reads the provider
        // ladder out of the machine's credential store. The mapping from the
        // kind to the overlay is the same one `open_overlay` uses.
        app.overlay_stack.push(crate::tui::overlays::create_overlay(
            crate::tui::overlays::OverlayKind::Onboarding,
        ));
        assert!(
            app.overlay_stack
                .top_is(crate::tui::overlays::OverlayKind::Onboarding),
            "the tour is the screen in front of the person"
        );
    }

    /// ctrl-g, which the shared `press` helper cannot express (it sends no
    /// modifiers).
    fn press_ctrl(app: &mut App, ch: char) {
        handle_key(
            app,
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL),
            std::path::Path::new("."),
        );
    }

    #[test]
    fn shift_enter_adds_a_line_instead_of_sending() {
        let mut app = App::new("s", false);
        app.input = "first line".to_string();
        app.cursor = app.input.chars().count();
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
            std::path::Path::new("."),
        );
        assert_eq!(app.input, "first line\n");
        assert!(!app.pending_submit, "shift-enter is an edit, not a send");
    }

    #[test]
    fn up_and_down_move_between_prompt_lines_and_keep_the_column() {
        let mut app = App::new("s", false);
        app.remember_history("old prompt");
        app.input = "alpha\nbeta gamma\nzeta".to_string();
        // Column 3 of the second line ("beta gamma").
        app.cursor = 6 + 3;

        press(&mut app, KeyCode::Up);
        assert_eq!(
            app.input, "alpha\nbeta gamma\nzeta",
            "the text is untouched"
        );
        assert_eq!(app.cursor, 3, "same column on the first line");
        assert_eq!(app.history_pos, None, "climbing lines is not history");
        assert!(!app.pending_submit, "moving the caret never sends");

        press(&mut app, KeyCode::Down);
        assert_eq!(app.cursor, 6 + 3, "down comes back to the same column");
        assert_eq!(app.history_pos, None);
        assert!(!app.pending_submit);

        // A column past the end of a shorter line clamps to that line's end.
        app.input = "short\na much longer line".to_string();
        app.cursor = app.input.chars().count();
        press(&mut app, KeyCode::Up);
        assert_eq!(app.cursor, 5, "the end of the shorter first line");
        assert_eq!(app.input, "short\na much longer line");
    }

    #[test]
    fn up_on_the_first_line_recalls_history_and_down_returns_to_the_draft() {
        let mut app = App::new("s", false);
        app.remember_history("first prompt");
        app.remember_history("second prompt");
        app.input = "draft line one\ndraft line two".to_string();
        app.cursor = 5;

        press(&mut app, KeyCode::Up);
        assert_eq!(app.input, "second prompt", "up on line one recalls history");
        assert_eq!(app.cursor, "second prompt".chars().count());
        assert!(!app.pending_submit, "recall never sends");

        press(&mut app, KeyCode::Up);
        assert_eq!(app.input, "first prompt");
        press(&mut app, KeyCode::Up);
        assert_eq!(app.input, "first prompt", "the oldest prompt is the stop");

        press(&mut app, KeyCode::Down);
        assert_eq!(app.input, "second prompt");
        press(&mut app, KeyCode::Down);
        assert_eq!(
            app.input, "draft line one\ndraft line two",
            "the draft returns"
        );
        assert_eq!(app.history_pos, None);
        assert!(!app.pending_submit, "walking history never sends");
    }

    #[test]
    fn down_from_the_first_line_moves_into_the_next_line_not_history() {
        let mut app = App::new("s", false);
        app.remember_history("old prompt");
        app.input = "one\ntwo".to_string();
        app.cursor = 1;

        press(&mut app, KeyCode::Down);
        assert_eq!(app.input, "one\ntwo", "down inside the draft edits nothing");
        assert_eq!(app.cursor, 5, "column 1 of the second line");
        assert_eq!(
            app.history_pos, None,
            "down inside the draft is not history"
        );
        assert!(!app.pending_submit);

        press(&mut app, KeyCode::Up);
        assert_eq!(app.cursor, 1, "up returns to column 1 of the first line");
        assert_eq!(app.input, "one\ntwo");
        assert_eq!(app.history_pos, None);
    }

    #[test]
    fn a_recalled_multiline_prompt_can_be_edited_with_the_arrows() {
        let mut app = App::new("s", false);
        app.remember_history("old\nlines");
        app.input.clear();
        app.cursor = 0;

        press(&mut app, KeyCode::Up);
        assert_eq!(app.input, "old\nlines");
        assert_eq!(app.cursor, 9, "recall puts the caret at the end");

        press(&mut app, KeyCode::Up);
        assert_eq!(app.cursor, 3, "up climbs to the end of the shorter line");
        assert_eq!(app.input, "old\nlines", "the recalled prompt stays put");

        press(&mut app, KeyCode::Down);
        assert_eq!(app.cursor, 7, "down keeps column 3 on the second line");
        press(&mut app, KeyCode::Down);
        assert_eq!(
            app.input, "",
            "down past the newest prompt restores the draft"
        );
        assert_eq!(app.history_pos, None);
        assert!(!app.pending_submit, "arrow keys never submit");
    }

    #[test]
    fn empty_prompt_o_toggles_the_newest_card() {
        let mut app = App::new("s", false);
        app.start_tool_call("c1", "edit_file");
        app.append_tool_input("c1", r#"{"path":"a.rs","old":"x","new":"y"}"#);
        app.finish_tool_call("c1", "edited a.rs", None);
        assert!(
            app.expanded_tools.contains(&0),
            "an edit card starts expanded"
        );
        let root = std::path::Path::new(".");

        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
            root,
        );
        assert!(!app.expanded_tools.contains(&0), "o folds the newest card");
        assert!(app.input.is_empty(), "o did not type");
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
            root,
        );
        assert!(app.expanded_tools.contains(&0), "o opens it again");

        // With a draft standing, o means what it always meant.
        app.input = "draft".to_string();
        app.cursor = 5;
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
            root,
        );
        assert_eq!(app.input, "drafto", "o types into a draft");
        assert!(
            app.expanded_tools.contains(&0),
            "and does not fold the card"
        );
    }

    #[test]
    fn an_enter_stripped_of_shift_inserts_a_line_instead_of_sending() {
        let mut app = App::new("s", false);
        app.input = "first line".to_string();
        app.cursor = app.input.chars().count();
        // What Windows Terminal delivers for Shift+Enter: the same bare Enter
        // as the sending chord, with the modifier lost on the way to ConPTY.
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let restored = enter_with_physical_shift(enter, true);
        assert!(
            restored.modifiers.contains(KeyModifiers::SHIFT),
            "the held Shift is put back on the event"
        );
        handle_key(&mut app, restored, std::path::Path::new("."));
        assert_eq!(app.input, "first line\n", "the new line is under the old");
        assert!(!app.pending_submit, "shift-enter never sends");

        // A chord the terminal did report is never second-guessed, and Shift
        // that is not held leaves Enter the send it always was.
        let alt = KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT);
        assert_eq!(enter_with_physical_shift(alt, true), alt);
        assert_eq!(enter_with_physical_shift(enter, false), enter);
    }

    #[test]
    fn every_shape_a_newline_enter_takes_is_an_edit() {
        // A Windows terminal has no Shift flag to put on Enter, so the chord
        // arrives as one of these: the modifier in the record, the literal LF
        // a rebinding sends (ConPTY hands it back as Ctrl+Enter), or text.
        let chords = [
            KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Char('\n'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('\r'), KeyModifiers::NONE),
        ];
        for key in chords {
            let mut app = App::new("s", false);
            app.input = "first".to_string();
            app.cursor = 5;
            handle_key(&mut app, key, std::path::Path::new("."));
            assert_eq!(app.input, "first\n", "{key:?} adds a line");
            assert!(!app.pending_submit, "{key:?} never sends");
        }

        // Enter alone still sends.
        let mut app = App::new("s", false);
        app.input = "first".to_string();
        app.cursor = 5;
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            std::path::Path::new("."),
        );
        assert!(app.pending_submit);

        // Alt+Enter is the newline when idle and keeps steering a running turn.
        let mut idle = App::new("s", false);
        idle.input = "first".to_string();
        idle.cursor = 5;
        handle_key(
            &mut idle,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
            std::path::Path::new("."),
        );
        assert_eq!(idle.input, "first\n");
        assert!(!idle.pending_submit);

        let mut busy = App::new("s", false);
        busy.busy = true;
        busy.input = "first".to_string();
        busy.cursor = 5;
        handle_key(
            &mut busy,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
            std::path::Path::new("."),
        );
        assert_eq!(
            busy.input, "first",
            "alt-enter steers, not edits, while busy"
        );
        assert!(busy.steer_next);
    }

    #[test]
    fn ctrl_g_runs_the_fix_the_header_names() {
        let mut app = App::new("s", false);
        app.graph_attention = Some(Attention {
            label: "graph not indexed".to_string(),
            fix: "/kg index".to_string(),
        });
        press_ctrl(&mut app, 'g');
        assert_eq!(app.input, "/kg index", "the fix lands in the prompt");
        assert!(app.pending_submit, "and runs the way a typed line does");
    }

    #[test]
    fn ctrl_g_leaves_a_half_written_line_alone() {
        let mut app = App::new("s", false);
        app.graph_attention = Some(Attention {
            label: "graph not indexed".to_string(),
            fix: "/kg index".to_string(),
        });
        app.input = "/vau".to_string();
        press_ctrl(&mut app, 'g');
        assert_eq!(app.input, "/vau", "typing is never overwritten");
        assert!(!app.pending_submit, "and nothing runs unasked");
    }

    #[test]
    fn esc_ends_a_pending_sign_in_only_when_the_prompt_has_nothing_for_it() {
        // Nothing typed, no turn, no brief: the wait is the thing in front of
        // you, and esc is the key that cancels what is in front of you.
        let mut app = App::new("s", false);
        app.login_busy = true;
        press(&mut app, KeyCode::Esc);
        assert!(
            app.login_cancel.load(std::sync::atomic::Ordering::Relaxed),
            "the wait was asked to stop"
        );

        // A half-typed line owns esc: it clears the line and leaves the sign-in
        // alone, which `/login` still cancels.
        let mut app = App::new("s", false);
        app.login_busy = true;
        app.input = "fix the parser".to_string();
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.input, "", "esc still clears the line");
        assert!(
            !app.login_cancel.load(std::sync::atomic::Ordering::Relaxed),
            "a line in the prompt means the wait keeps going"
        );
    }

    #[test]
    fn receipts_name_the_preset_not_the_wire_shape() {
        let mut settings = provider::Settings {
            kind: provider::Kind::OpenAi,
            model: "test".to_string(),
            base_url: "https://example.test".to_string(),
            max_tokens: 32,
            api_key: None,
            auth_style: provider::AuthStyle::Bearer,
            keyless: false,
            headers: std::collections::BTreeMap::new(),
            models_endpoint: None,
            allow_local_network: false,
            pricing: None,
            provider_name: Some("opencode-console".to_string()),
            temperature: None,
            top_p: None,
            reasoning_effort: None,
            reasoning_efforts: Vec::new(),
            context_window_override: None,
            key_source: None,
        };
        assert_eq!(receipt_provider_id(&settings), "opencode-console");
        settings.provider_name = Some("opencode-go".to_string());
        assert_eq!(receipt_provider_id(&settings), "opencode-go");
        assert_ne!(
            receipt_provider_id(&settings),
            settings.kind.name(),
            "the wire shape cannot identify a gateway lane"
        );
        settings.provider_name = None;
        assert_eq!(receipt_provider_id(&settings), "openai");
    }

    #[test]
    fn esc_clears_the_filter_before_closing_the_dropdown() {
        let mut app = App::new("s", false);
        for ch in "/vau".chars() {
            press(&mut app, KeyCode::Char(ch));
        }
        assert!(app.slash.is_open());

        // First esc removes the typed filter but keeps the list open.
        press(&mut app, KeyCode::Esc);
        assert!(app.slash.is_open(), "the first esc must clear, not close");
        assert_eq!(app.input, "/", "the filter should be gone, the slash kept");

        // Second esc closes the list and leaves the line alone.
        press(&mut app, KeyCode::Esc);
        assert!(!app.slash.is_open());
        assert_eq!(app.input, "/", "closing the list must not clear the line");
    }

    /// One key through the paste detector at an explicit moment, falling
    /// through to the real key handler exactly as the event loop does. Returns
    /// true when the paste detector claimed the key.
    fn paste_at(app: &mut App, burst: &mut PasteBurst, code: KeyCode, at_ms: u64) -> bool {
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        if paste_burst_edit(
            app,
            burst,
            key,
            Instant::now() + Duration::from_millis(at_ms),
            true,
        ) {
            return true;
        }
        handle_key(app, key, std::path::Path::new("."));
        false
    }

    #[test]
    fn a_pasted_line_lands_in_the_composer_and_never_sends() {
        let mut app = App::new("s", false);
        let mut burst = PasteBurst::default();
        // What Windows delivers for a copied line: one key per character, then
        // the clipboard's CRLF as a literal `\r` and a real `Enter`.
        for (step, ch) in "pasted text".chars().enumerate() {
            assert!(
                !paste_at(&mut app, &mut burst, KeyCode::Char(ch), step as u64 * 4),
                "{ch:?} is text, not a paste event"
            );
        }
        assert!(paste_at(&mut app, &mut burst, KeyCode::Char('\r'), 60));
        assert!(paste_at(&mut app, &mut burst, KeyCode::Enter, 64));
        assert_eq!(
            app.input, "pasted text\n\n",
            "both halves of CRLF stay text"
        );
        assert!(
            !app.pending_submit,
            "a pasted newline is an edit, never a send"
        );

        // Once the keys stop, the clipboard's trailing newline goes too.
        burst.settle(&mut app, Instant::now() + Duration::from_millis(300));
        assert_eq!(app.input, "pasted text", "the copied line, not its Enter");
        assert!(!app.pending_submit);

        // A human Enter after the paste is the deliberate send it always was.
        assert!(!paste_at(&mut app, &mut burst, KeyCode::Enter, 900));
        assert!(app.pending_submit, "enter on a finished paste runs it");
        assert_eq!(app.input, "pasted text", "nothing was sent before that");
    }

    #[test]
    fn typing_at_a_human_pace_keeps_enter_a_send() {
        let mut app = App::new("s", false);
        let mut burst = PasteBurst::default();
        for (step, ch) in "fix it".chars().enumerate() {
            assert!(!paste_at(
                &mut app,
                &mut burst,
                KeyCode::Char(ch),
                step as u64 * 200
            ));
        }
        // 200 ms between keys is a person, so Enter after a word is a send.
        assert!(!paste_at(&mut app, &mut burst, KeyCode::Enter, 1_400));
        assert!(app.pending_submit);
    }

    #[test]
    fn a_pasted_block_keeps_its_inner_lines_and_drops_the_absent_tail() {
        let mut app = App::new("s", false);
        let mut burst = PasteBurst::default();
        // "one\ntwo\r\n": the newline between the lines is content; the one
        // after the last line is the clipboard's, and it is not.
        for (step, ch) in "one".chars().enumerate() {
            paste_at(&mut app, &mut burst, KeyCode::Char(ch), step as u64 * 3);
        }
        assert!(paste_at(&mut app, &mut burst, KeyCode::Char('\n'), 12));
        for (step, ch) in "two".chars().enumerate() {
            paste_at(
                &mut app,
                &mut burst,
                KeyCode::Char(ch),
                18 + step as u64 * 3,
            );
        }
        assert!(paste_at(&mut app, &mut burst, KeyCode::Char('\r'), 30));
        assert!(paste_at(&mut app, &mut burst, KeyCode::Enter, 33));
        burst.settle(&mut app, Instant::now() + Duration::from_millis(400));
        assert_eq!(app.input, "one\ntwo", "inner newlines stay");
        assert!(!app.pending_submit, "pasting never sends");
    }

    #[test]
    fn a_terminal_that_reports_paste_never_has_its_keys_guessed() {
        let mut app = App::new("s", false);
        let mut burst = PasteBurst::default();
        let at = Instant::now();
        // What a PTY or a bracketed-paste terminal delivers for a scripted
        // slash command: every key, then Enter, with no human pace at all.
        for (step, ch) in "/usage".chars().enumerate() {
            let key = KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
            assert!(!paste_burst_edit(
                &mut app,
                &mut burst,
                key,
                at + Duration::from_millis(step as u64),
                false
            ));
        }
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            !paste_burst_edit(
                &mut app,
                &mut burst,
                enter,
                at + Duration::from_millis(7),
                false
            ),
            "Enter after fast keys is a send where the terminal reports paste"
        );
    }

    #[test]
    fn a_lone_fast_character_before_enter_does_not_eat_the_send() {
        let mut app = App::new("s", false);
        let mut burst = PasteBurst::default();
        assert!(!paste_at(&mut app, &mut burst, KeyCode::Char('x'), 0));
        // One fast key is a keystroke, not a paste: Enter still sends.
        assert!(!paste_at(&mut app, &mut burst, KeyCode::Enter, 10));
        assert_eq!(app.input, "x");
        assert!(app.pending_submit, "a short run never swallows the Enter");
    }
    #[test]
    fn a_live_compaction_replaces_history_saves_its_loss_chain_and_settles_the_card() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("sessions"));
        let (mut session, _) = store.load_or_create("s").unwrap();
        let mut app = App::new("s", false);
        two_turns(&mut app, &mut session);
        store.save(&session).unwrap();

        let summary = "## Summary\n\n- kept `src/a.rs` exact".to_string();
        let compacted = crate::tui::commands::compact::build_compacted(
            &session,
            &summary,
            crate::tui::commands::compact::KEEP_TAIL,
        );
        let loss = crate::compaction_loss::record_from_manual(
            &session.id,
            "tui",
            &session.messages,
            &summary,
            crate::tui::commands::compact::KEEP_TAIL,
            None,
            u64::try_from(crate::session::now_ms()).unwrap_or(0),
            false,
        );
        let before = session.messages.len();
        let kept = compacted.messages.len().saturating_sub(1);
        let now = crate::session::now_ms();
        app.push(EntryRole::User, "/compact");
        app.push(EntryRole::Compaction, String::new());
        if let Some(entry) = app.entries.last_mut() {
            entry.live = true;
            entry.at_ms = now;
            entry.tool_detail = Some(format!("summarizing {before} messages"));
        }
        app.running_verb = Some("/compact".to_string());
        let task = crate::tui::commands::compact::TuiCompaction {
            summary: summary.clone(),
            messages: compacted.messages,
            input_tokens: 790_300,
            output_tokens: 3_100,
            input_estimated: false,
            output_estimated: false,
            context_after: 640,
            before_messages: before,
            kept_messages: kept,
            loss,
            checkpoint_seq: 1,
            checkpoint_name: "before compact".to_string(),
            checkpoint_snapshot: "snapshot".to_string(),
            elapsed_ms: 1_200,
        };
        finish_compaction(&mut app, &store, &mut session, task);
        assert!(app.running_verb.is_none());
        assert_eq!(session.messages.len(), 3, "summary plus the last two kept");
        assert_eq!(session.messages[0].role, Role::System);
        assert!(session.messages[0].content.contains("src/a.rs"));
        assert_eq!(session.compaction_losses().len(), 1);
        let records = crate::compaction_loss::records_from_session(&session).unwrap();
        assert_eq!(records[0].surface, "tui");
        assert_eq!(
            crate::compaction_loss::records_from_session(&store.load_or_create("s").unwrap().0)
                .unwrap()
                .len(),
            1,
            "the loss chain is saved beside the compacted messages"
        );
        let saved = store.load_or_create("s").unwrap().0;
        assert_eq!(saved.messages.len(), 3);
        let card = app
            .entries
            .iter()
            .find(|entry| entry.role == EntryRole::Compaction)
            .expect("card");
        assert!(!card.live);
        assert_eq!(card.text, summary);
        assert_eq!(card.stats.as_deref(), Some("790.3k in · 3.1k out"));
        assert_eq!(card.duration_ms, Some(1_200));
        assert_eq!(app.context_window_used, Some(640));
        assert_eq!(app.context_compaction_used, Some(("s".to_string(), 640)));
    }

    #[test]
    fn compact_is_offered_in_the_command_palette() {
        assert!(
            crate::tui::overlays::command_rows::palette_items()
                .iter()
                .any(|item| item.command == "/compact"),
            "the `/` dropdown must offer /compact"
        );
        assert!(matches!(
            parse_line("/compact"),
            Parsed::Run(crate::cli::Verb::Compact(_))
        ));
    }
}
