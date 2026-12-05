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
pub mod rail;
pub mod slash;
pub mod surface;
pub mod theme;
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
    SessionSwitch, Step, TasksCommand, TeamUpdate, combined_search_answer, display_path,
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

/// Plan mode is enforced at the write approval boundary, not just described in
/// the prompt. A model cannot modify files or memory while this approver is in
/// use.
struct DeclineWrites;

impl provider::Approver for DeclineWrites {
    fn approve(&mut self, _request: &provider::ApprovalRequest) -> bool {
        false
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

pub fn run(ctx: &AppContext, name: &str) -> Result<()> {
    let store = SessionStore::new(ctx.sessions_dir.clone());
    let (mut session, resumed) = store.load_or_create(name)?;

    // The startup screen's facts are read before the terminal changes state:
    // a store that fails to open is a message here, not a half-drawn frame
    // after raw mode has already been entered.
    //
    // The vault is derived local state like the code graph: opening a session
    // creates it when missing and applies the engine's migrations when it is
    // old. A failure does not stop the launch; the home row still says the
    // vault is missing, and the first vault command reports the real error.
    let vault_startup_error = crate::vault::ensure(ctx).err();
    let graph = graph_state(ctx);
    let mut app = App::new(name, resumed);
    if let Some(error) = vault_startup_error {
        app.notify(
            format!("Vault could not be prepared: {error:#}"),
            Duration::from_secs(5),
        );
    }
    app.config = ctx.config.clone();
    app.config_path = ctx.config_path.clone();
    // The four-move card is shown once. Showing it is not dismissing it: the
    // flag is written by the overlay on skip or completion, so a crash before
    // either brings the card back. `/onboarding` replays it without writing.
    let onboarded = app
        .config
        .ui
        .as_ref()
        .and_then(|ui| ui.onboarded)
        .unwrap_or(false);
    let first_run = !onboarded;
    // Overlays that talk to the cloud (`/teams members`, `/keys create`,
    // `/org invite`) need the invocation's paths and credentials, and the
    // overlay trait only ever sees the app.
    app.ctx = Some(ctx.clone());
    // The Deck and the Trace read this tree; child logs live beside the
    // session files, under the same home.
    app.delegator = Some(memnoth_agent::Delegator::new(ctx.home.join("agents")));
    // First run: the capability card sits above the brief. `present` calls
    // `on_open`, which reads this machine's real state for the four rows.
    if first_run {
        crate::tui::overlays::present(
            &mut app,
            Box::new(crate::tui::overlays::OnboardingOverlay::first_run()),
        );
    }
    // The ranking and the run counts are what this machine actually does, so
    // they outlive the terminal: `/` after a restart already leads with the
    // commands the person uses. A missing or unreadable file reads as no
    // history, never as a failure to start.
    app.slash
        .adopt(crate::tui::slash::load_usage(&store.usage_path()));

    // A preference written by `mn set-theme` or `mn set-screen-reader` shapes
    // the next session; `/theme` still overrides it live.
    if let Some(ui) = &ctx.config.ui {
        if let Some(theme) = ui.theme.as_deref() {
            app.theme = crate::tui::app::Theme::parse(theme).unwrap_or_default();
        }
        if let Some(mode) = ui.screen_reader.as_deref() {
            app.screen_reader = crate::tui::app::ScreenReaderMode::parse(mode).unwrap_or_default();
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
    let palette = ctx
        .config
        .ui
        .as_ref()
        .and_then(|ui| ui.theme.as_deref())
        .and_then(crate::tui::theme::Palette::parse_id)
        .filter(|_| crate::tui::theme::theme_from_env().is_none())
        .unwrap_or_else(|| crate::tui::theme::Palette::from_env(app.theme));
    crate::tui::theme::init_palette(palette);
    app.set_paths(display_path(&ctx.root), display_path(&ctx.vault_path));
    app.seed(&session);
    // The brief is what a launch shows, over whatever the file held. Splitting
    // the two — history loaded, brief in front — is what makes `mn` open the
    // same way on a fresh machine and on the fortieth day of a session, while
    // still leaving `esc` with something to show.
    app.home_visible = true;
    app.home = Some(home(
        ctx,
        name,
        resumed,
        &graph,
        &session,
        first_run,
        &app.remote_team,
    ));
    fetch_team_updates(ctx, &mut app);
    app.graph_attention = graph.attention.clone();
    // The graph is derived, so launch decides when it is rebuilt: a graph that
    // is missing or behind indexes itself off the UI thread and the home row
    // reports the stages. First paint does not wait for it.
    if !graph.indexed || graph.stale > 0 {
        app.graph_index.start(ctx);
    }
    app.context = context_pane(ctx, &session);
    // Initialize the composer model and start metadata discovery before the
    // first frame. The regular refresh path runs after a turn, which used to
    // leave the home composer without a context limit until then.
    refresh_provider_status(&mut app, &session);
    // Read before the first frame: the account line is part of what the screen
    // opened with, not something that appears a redraw later.
    app.account = crate::auth::signed_in_account();
    // Where sessions are filed, named on the context rail. Resolved once here: it
    // is a setting, and a network call per frame to spell it out would be absurd.
    app.project = crate::projects::filed_under(ctx);
    // The dashboard's row for this conversation exists from the moment the screen
    // opens, not only after the first turn: a session a person is about to work
    // in is a session their console should show. Fire-and-forget, so a plane that
    // cannot be reached costs a log line and never a launch.
    crate::report::started(ctx, name, &session);

    // A newer release is worth knowing about and never worth waiting for: the
    // check runs on its own thread behind a day-long cache, and its answer
    // arrives through a channel this loop already polls. Nothing here can stop
    // a launch — an unreachable host is one silent `None`.
    let (update_tx, update_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = update_tx.send(crate::update_cmd::passive_notice(
            memnoth_update::Channel::Stable,
        ));
    });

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
    let mut finished = false;
    // Windows has no bracketed paste, so a paste is recognised by its pace.
    // One detector per session: a run of keys faster than a person types is a
    // paste, and the newline such a run carries is an edit, never a send. It
    // stays inert where the terminal reports a paste as one `Event::Paste`.
    let mut paste = PasteBurst::default();
    // The first tool row of the turn in flight. Every running tool row from
    // here on belongs to it, so the answer can resolve them without guessing
    // from text.
    let mut tools_from: Option<usize> = None;
    while !app.quit {
        // the answer is applied here, on the UI thread, so the session file has
        // exactly one writer.
        if let Some(current) = busy.take() {
            let mut running = true;
            finished = false;
            loop {
                match current.rx.try_recv() {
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
                                app.collapse_thinking();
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
                    Ok(TurnEvent::Done(result)) => {
                        running = false;
                        finished = true;
                        app.busy = false;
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
                }
                login::LoginEvent::Enriched { org_name, .. } => {
                    app.push(EntryRole::Info, format!("organization {org_name}"));
                }
                login::LoginEvent::Cancelled => {
                    app.login_busy = false;
                    app.login_started = None;
                    app.login_prompt = None;
                    app.push(
                        EntryRole::Info,
                        "sign in cancelled — nothing was stored".to_string(),
                    );
                }
                login::LoginEvent::Failed(message) => {
                    app.login_busy = false;
                    app.login_started = None;
                    app.login_prompt = None;
                    app.push(EntryRole::Error, format!("sign in failed: {message}"));
                }
            }
        }

        // The org's activity arrives on its own thread. Applying it here keeps
        // a slow or unreachable plane from holding the first frame, and the
        // rebuild is what puts the rows beside the local board.
        while let Ok(rows) = app.team_remote_rx.try_recv() {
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
            app.overlay_stack.deliver_provider_test(&result);
        }

        // Model lists do the same, for the same reason: `/model` asks the
        // provider on a thread, and the answer lands here rather than inside a
        // draw that would freeze the screen until the request timed out.
        while let Some(result) = app.try_recv_models_loaded() {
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
            finish_verb(&mut app, &store, &mut session, done);
            refresh(ctx, &mut app, &session);
        }
        // Progress lines arrive off-thread; drain them into a bounded buffer so
        // the overlay can draw a stable stage list instead of raw stderr bytes.
        while let Ok(line) = app.progress_rx.try_recv() {
            if app.progress_lines.len() >= 64 {
                app.progress_lines.pop_front();
            }
            app.progress_lines.push_back(line);
        }

        // The background graph index reports its stages here. The frame is
        // drawn every pass, so the row animates without a timer of its own.
        match app.graph_index.poll() {
            Some(crate::tui::graph_index::Finished::Indexed) => refresh(ctx, &mut app, &session),
            Some(crate::tui::graph_index::Finished::Failed(error)) => {
                graph_index_failed(&mut app, &error)
            }
            None => {}
        }
        // The release check answers once, on the first frame after it lands.
        // One entry, filed as information: it is not an error, and it must not
        // look like the answer to anything the person asked.
        if let Ok(Some(notice)) = update_rx.try_recv() {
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
            format!("memnoth · {}", app.name)
        };
        if title != last_title {
            set_terminal_title(&title);
            last_title = title;
        }
        terminal
            .draw(|frame| {
                let area = frame.area();
                ui::draw(frame, &mut app);
                crate::tui::rail::Rail::default().render(frame, area);
                if app.theme == crate::tui::app::Theme::NoColor {
                    crate::tui::theme::strip_colors(frame.buffer_mut());
                }
            })
            .context("cannot draw the session")?;
        if event::poll(Duration::from_millis(150)).context("cannot poll the keyboard")? {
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
                Event::Mouse(mouse) if !app.overlay_stack.has_overlay() && app.home_showing() => {
                    match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            if let Some(row) = app.rail_selection_line_at(mouse.column, mouse.row) {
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
                                let row =
                                    mouse.row.saturating_sub(app.rail_selection_origin.1) as usize;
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
                                let row =
                                    mouse.row.saturating_sub(app.home_selection_origin.1) as usize;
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
                // The wheel is the one mouse event that carries a command: a
                // touchpad swipe is a scroll, and a visible scrollbar no gesture
                // moves is a lie. Overlays and the brief own their own keys, so
                // the wheel belongs to the transcript.
                Event::Mouse(mouse) if !app.overlay_stack.has_overlay() && !app.home_showing() => {
                    match mouse.kind {
                        MouseEventKind::ScrollUp => app.wheel(WHEEL_LINES, true),
                        MouseEventKind::ScrollDown => app.wheel(WHEEL_LINES, false),
                        MouseEventKind::Down(MouseButton::Left) => {
                            app.mouse_row = Some(mouse.row);
                            // A click on a follow-up button fills the composer
                            // with that prompt as an editable draft and focuses
                            // it. Nothing is sent, and `scroll`/`follow` are not
                            // touched — the view stays exactly where it was.
                            if let Some(index) = app
                                .detail_rows
                                .iter()
                                .find(|(row, _)| *row == mouse.row)
                                .map(|(_, index)| *index)
                            {
                                // A historical reasoning/tool header opens
                                // itself; `ctrl-r` remains the newest-row
                                // shortcut for keyboard-only use. A delegation
                                // row is the bridge to the fleet: it opens the
                                // Agent Deck on the run it names.
                                if app
                                    .entries
                                    .get(index)
                                    .is_some_and(|entry| entry.role == EntryRole::Agent)
                                {
                                    app.focus_agent = app
                                        .entries
                                        .get(index)
                                        .and_then(|entry| entry.tool_call_id.clone());
                                    open_overlay(&mut app, crate::tui::overlays::OverlayKind::Deck);
                                } else {
                                    app.toggle_detail(index);
                                }
                            } else if let Some(prompt) = app
                                .follow_up_rows
                                .iter()
                                .find(|(row, _)| *row == mouse.row)
                                .map(|(_, prompt)| prompt.clone())
                            {
                                app.fill_follow_up(prompt);
                            } else {
                                if let Some(row) =
                                    app.rail_selection_line_at(mouse.column, mouse.row)
                                {
                                    app.rail_selection_anchor = Some(row);
                                    app.rail_selection = None;
                                    app.selection_anchor = None;
                                    app.selection = None;
                                } else {
                                    app.rail_selection_anchor = None;
                                    app.rail_selection = None;
                                    app.selection = None;
                                }
                                if app.rail_selection_anchor.is_none() && mouse.row > 0 {
                                    let line = app.scroll.saturating_add(mouse.row as usize - 1);
                                    app.selection_anchor = Some(line);
                                }
                            }
                        }
                        MouseEventKind::Drag(MouseButton::Left) => {
                            app.mouse_row = Some(mouse.row);
                            if app.rail_selection_anchor.is_some() {
                                let row =
                                    mouse.row.saturating_sub(app.rail_selection_origin.1) as usize;
                                app.extend_rail_selection(row);
                            } else if mouse.row > 0 {
                                let line = app.scroll.saturating_add(mouse.row as usize - 1);
                                app.extend_selection(line);
                            }
                        }
                        MouseEventKind::Up(MouseButton::Left) => {
                            if app.rail_selection_anchor.is_some() {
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
                            } else if app.selection.is_some() {
                                if mouse.row > 0 {
                                    let line = app.scroll.saturating_add(mouse.row as usize - 1);
                                    app.extend_selection(line);
                                }
                                if let Some(text) = app.finish_selection() {
                                    copy_selection(&mut app, &text);
                                }
                            } else {
                                app.selection_anchor = None;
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
                    if let Some(pending) = app.pending_consent.take() {
                        // The parked verb is the verb that runs. A key that is
                        // not an answer leaves the question standing rather
                        // than quietly discarding it.
                        match key.code {
                            KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
                                run_verb(&mut app, ctx, &pending.line, pending.verb);
                            }
                            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                                app.push(EntryRole::Info, "cancelled · nothing was changed");
                            }
                            _ => app.pending_consent = Some(pending),
                        }
                    } else if let Some(pending) = app.pending_shell.take() {
                        // Three outcomes, not two: a key that is not an answer
                        // must leave the question standing. Only y/n/enter/esc
                        // decide, and the command that was parked is the command
                        // that runs — it is not looked up a second time.
                        match key.code {
                            KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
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
                            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                                app.push(
                                    EntryRole::Info,
                                    format!("declined · {} was not run", pending.command),
                                );
                            }
                            _ => app.pending_shell = Some(pending),
                        }
                    } else if let Some(pending) = approval.take() {
                        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                        let decision = match key.code {
                            KeyCode::Char('y' | 'Y') | KeyCode::Enter => Some(true),
                            KeyCode::Char('n' | 'N') | KeyCode::Esc => Some(false),
                            KeyCode::Char('c') if ctrl => {
                                app.quit = true;
                                None
                            }
                            _ => None,
                        };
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
                        let mut stack = std::mem::take(&mut app.overlay_stack);
                        let action = stack.handle_key(key, &mut app);
                        app.overlay_stack = stack;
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
            app.cancel_turn = false;
            finished = false;
            if let Some(current) = busy.take() {
                app.interrupt_tool_calls();
                drop(current);
                app.busy = false;
                app.approval = None;
                approval = None;
                app.push(
                    EntryRole::Info,
                    "turn cancelled — its answer will be discarded".to_string(),
                );
                refresh(ctx, &mut app, &session);
            }
        }

        if app.pending_submit {
            app.pending_submit = false;
            // Remembered before the line is taken: `/` next time offers what was
            // actually run, at the top, without a filter. The history is written
            // now rather than on exit, so a session that is killed still keeps
            // what it ran; a failed write costs a ranking, not a turn.
            app.slash.record(&app.input);
            let _ = crate::tui::slash::save_usage(&store.usage_path(), &app.slash.usage());
            if busy.is_some() {
                if app.steer_next {
                    app.steer_next = false;
                    // The in-flight worker is detached by dropping its
                    // receiver: its answer is discarded, exactly like a
                    // cancellation, and the new line starts this pass.
                    if let Some(current) = busy.take() {
                        app.interrupt_tool_calls();
                        drop(current);
                        app.busy = false;
                        app.approval = None;
                        approval = None;
                        app.push(
                            EntryRole::Info,
                            "steering — previous turn discarded".to_string(),
                        );
                    }
                    let line = app.take_input();
                    if !line.is_empty() {
                        app.input = line;
                        busy = submit(&mut app, ctx, &store, &mut session);
                        refresh(ctx, &mut app, &session);
                    }
                } else {
                    // Queue the command instead of rejecting it
                    let line = app.take_input();
                    if !line.is_empty() {
                        app.push(EntryRole::Info, format!("queued: {line}"));
                        app.command_queue.push_back(line);
                    }
                }
            } else {
                busy = submit(&mut app, ctx, &store, &mut session);
                refresh(ctx, &mut app, &session);
            }
            // The line is gone, so the dropdown that described it goes too.
            app.sync_slash();
        }

        // A screen may ask for a different conversation — `/new`, or a row in
        // the sessions picker — but it may not open one: the file is recorded
        // here, by this loop, and a second writer is how a transcript forks.
        // Taken before the draw so the next frame is already the new session,
        // and never while a turn is in flight: the answer would land in a
        // conversation nobody is looking at.
        if let Some(switch) = app.pending_session.take() {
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

        // Process command queue when turn completes
        if finished
            && !app.command_queue.is_empty()
            && let Some(queued_line) = app.command_queue.pop_front()
        {
            app.input = queued_line;
            app.pending_submit = true;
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
    let graph = graph_state(ctx);
    // Read from the app, not from parameters captured when the screen opened:
    // `/new` and the sessions picker change which conversation this is, and a
    // brief that kept naming the old one would be describing a file nobody is
    // recording any more.
    let name = app.name.clone();
    let resumed = app.resumed;
    let update_available = app
        .home
        .as_ref()
        .and_then(|home| home.update_available.clone());
    app.home = Some(home(
        ctx,
        &name,
        resumed,
        &graph,
        session,
        false,
        &app.remote_team,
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
    refresh_provider_status(app, session);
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
fn refresh_provider_status(app: &mut App, session: &Session) {
    app.context_window_used = None;
    // The label beside the prompt: the model the next turn will actually use,
    // including the case where it cannot run because no key is configured.
    // `app.config`, not `ctx.config`: the /models and /connect screens write the
    // app's copy and save it. Reading the startup snapshot here made the header
    // keep naming the old model after a successful switch.
    app.model = match provider::Settings::load(&app.config) {
        Ok(settings) if settings.ready() => {
            schedule_context_discovery(app, &settings);
            app.reasoning_effort = settings.reasoning_effort.clone();
            restore_context_usage(app, session, &settings);
            settings.model
        }
        Ok(settings) => {
            schedule_context_discovery(app, &settings);
            restore_context_usage(app, session, &settings);
            app.reasoning_effort = settings.reasoning_effort;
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
}

/// Discover live model metadata without delaying the first TUI frame. A
/// provider list may publish an exact context limit that the compiled model
/// catalogue does not know.
fn schedule_context_discovery(app: &mut App, settings: &provider::Settings) {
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
    let discovery_key = format!(
        "{}|{}",
        app.context_provider.to_ascii_lowercase(),
        settings.base_url
    );
    if app.context_discovery_key.as_deref() == Some(&discovery_key) {
        return;
    }
    app.context_discovery_key = Some(discovery_key);

    let tx = app.models_tx.clone();
    let provider_name = app.context_provider.clone();
    let kind = settings.kind;
    let base_url = settings.base_url.clone();
    let api_key = settings.api_key.clone();
    std::thread::spawn(move || {
        let result = provider::fetch_provider_models(kind, &base_url, api_key.as_deref());
        let (models, error) = match result {
            Ok(models) => (provider::deduplicate_provider_models(models), None),
            Err(error) => (Vec::new(), Some(format!("{error:#}"))),
        };
        let _ = tx.send(crate::tui::app::ModelsLoaded {
            provider: provider_name,
            models,
            error,
        });
    });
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

fn handle_key(app: &mut App, key: KeyEvent, workspace_root: &Path) {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    // The composer advertises Shift+Tab even when empty, so this chord owns
    // mode switching whenever no overlay or running turn has focus.
    if key.code == KeyCode::BackTab && !ctrl && !app.busy && !app.overlay_stack.has_overlay() {
        app.plan_mode = !app.plan_mode;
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
    // Number keys 1–4 put the exact prompt in the composer as an editable
    // draft. They never send it: the person presses Enter when ready. Up/Down
    // walk the buttons when the transcript is focused, and Enter fills from
    // the focused one. Tab is deliberately NOT used here — path completion
    // and pane navigation keep it.
    if app.follow_ups_visible()
        && app.active_pane == 0
        && !key.modifiers.contains(KeyModifiers::ALT)
    {
        match key.code {
            KeyCode::Char(ch @ '1'..='4') if !ctrl => {
                let index = ch.to_digit(10).unwrap_or(1) as usize - 1;
                if let Some(prompt) = app
                    .follow_ups
                    .first()
                    .and_then(|(_, items)| items.get(index))
                    .map(|item| item.prompt.clone())
                {
                    app.fill_follow_up(prompt);
                }
                return;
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
                if let Some(prompt) = app.focused_follow_up() {
                    app.fill_follow_up(prompt);
                }
                return;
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
    // Ctrl+1..8 switch surfaces: chat, review, agents, memory, context,
    // tasks, sessions, brief. Global keys: work whether a prompt is being
    // typed or not.
    if ctrl && matches!(key.code, KeyCode::Char('1'..='8')) {
        let index = match key.code {
            KeyCode::Char(d) => d.to_digit(10).unwrap_or(0) as u8,
            _ => 0,
        };
        app.surface.switch(index);
        app.surface_focus = match app.surface {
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
        return;
    }

    // Alt+A opens the live Agent Deck and Alt+T the trace tree. Global keys,
    // consumed even when there is nothing running: a key that sometimes opens
    // a roster and sometimes inserts a letter is two meanings for one press.
    if key.modifiers.contains(KeyModifiers::ALT) {
        match key.code {
            KeyCode::Char('a' | 'A') => {
                open_overlay(app, crate::tui::overlays::OverlayKind::Deck);
                return;
            }
            KeyCode::Char('t' | 'T') => {
                open_overlay(app, crate::tui::overlays::OverlayKind::Trace);
                return;
            }
            _ => {}
        }
    }

    let is_ctrl_c = ctrl && matches!(key.code, KeyCode::Char('c'));
    // The second ctrl-c only quits when it follows the first without another
    // key between them; a stale arm must never turn a later press into a quit.
    if !is_ctrl_c {
        app.ctrl_c_armed = false;
    }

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

    match key.code {
        KeyCode::Char('c') if ctrl => {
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
            } else {
                app.quit = true;
            }
        }
        KeyCode::Char('d') if ctrl => app.quit = true,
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
            }
        }
        KeyCode::Char('l') if ctrl => app.clear(),
        KeyCode::Char('a') if ctrl => app.move_home(),
        KeyCode::Char('e') if ctrl => app.move_end(),
        // The newest thinking block, opened or tucked away.
        KeyCode::Char('r') if ctrl => app.toggle_thinking(),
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
        KeyCode::Char('m') if ctrl => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Models);
        }
        KeyCode::Char('t') if ctrl => app.toggle_tasks(),
        KeyCode::Char(ch) if ctrl && ('1'..='4').contains(&ch) => {
            app.focus_pane(ch as u8 - b'1');
        }
        // Ctrl+K is deliberately unbound: it is a chord in VS Code and other
        // terminal hosts, so it must reach the IDE rather than open a palette
        // here. The palette stays reachable through `/palette`, and `/` lists
        // every command without a chord.

        // '/' starts a command, and the dropdown under the prompt lists them:
        // a command is discovered instead of remembered. `/palette` opens the
        // full modal for someone who wants it.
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
            // @file fuzzy completion wins while it is active; otherwise Tab is
            // pane navigation, never a silent no-op.
            if app.input.contains('@') && !app.busy {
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
        KeyCode::Char('v') if ctrl => paste_clipboard(app),
        // ctrl-x un-attaches the most recent image/PDF. Pasting is one key and
        // undo must be just as cheap: a mistake should not cost a whole line.
        KeyCode::Char('x') if ctrl => {
            if app.attachments.pop().is_some() {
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
                // Alt+Enter is the deliberate version of typing while busy:
                // stop the current turn and run this line now. Plain Enter
                // keeps the quieter queue-and-wait behaviour.
                if app.busy && alt {
                    app.steer_next = true;
                }
            }
        }
        KeyCode::Esc => {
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
        KeyCode::Backspace => {
            app.cancel_completion();
            app.backspace();
            app.sync_slash();
        }
        KeyCode::Delete => {
            app.cancel_completion();
            app.delete();
            app.sync_slash();
        }
        KeyCode::Left => {
            app.cancel_completion();
            app.move_left();
            app.sync_slash();
        }
        KeyCode::Right => {
            app.cancel_completion();
            app.move_right();
            app.sync_slash();
        }
        KeyCode::Home => {
            app.cancel_completion();
            app.move_home();
            app.sync_slash();
        }
        // End is "newest output", which is the key people reach for while a
        // transcript is running; ctrl-e is end-of-line.
        KeyCode::End => app.to_bottom(),
        KeyCode::Up => {
            app.cancel_completion();
            app.history_prev();
        }
        KeyCode::Down => {
            app.cancel_completion();
            app.history_next();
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

#[cfg(not(windows))]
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
fn open_plan(app: &mut App, ctx: &AppContext, name: Option<&str>, step: Option<&str>) {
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
            open_plan(app, ctx, args.name.as_deref(), args.step.as_deref());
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
        Parsed::ThemePicker => {
            open_overlay(app, crate::tui::overlays::OverlayKind::ThemePicker);
            None
        }
        Parsed::ThemePalette(palette) => {
            crate::tui::theme::init_palette(palette);
            app.theme = match palette {
                crate::tui::theme::Palette::NoColor => crate::tui::app::Theme::NoColor,
                crate::tui::theme::Palette::HighContrast => crate::tui::app::Theme::HighContrast,
                _ => crate::tui::app::Theme::Default,
            };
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
            open_overlay(app, crate::tui::overlays::OverlayKind::Palette);
            None
        }
        Parsed::Onboarding => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Onboarding);
            None
        }
        Parsed::CommandsOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Commands);
            None
        }
        Parsed::Info(message) => {
            app.push(EntryRole::Info, message);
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
        Ok(_) => {
            app.account = None;
            app.push(EntryRole::Info, "signed out".to_string());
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
        Verb::SetTheme(theme) => {
            app.theme = *theme;
            // Make the switch visible now, not on the next launch: every
            // renderer reads the process-wide palette via tokens(). The legacy
            // Theme enum maps onto the palette set; detailed themes are picked
            // in the palette picker and stored directly in [ui] theme.
            let palette = match theme {
                crate::tui::app::Theme::NoColor => crate::tui::theme::Palette::NoColor,
                crate::tui::app::Theme::HighContrast => crate::tui::theme::Palette::HighContrast,
                crate::tui::app::Theme::Default => {
                    crate::tui::theme::Palette::from_env(crate::tui::app::Theme::Default)
                }
            };
            crate::tui::theme::init_palette(palette);
            // The preference outlives the session: a theme chosen in the TUI is
            // the same `[ui] theme` a plain `mn` start reads. A read-only config
            // leaves the choice in force for this session and says so.
            app.config.ui.get_or_insert_default().theme = Some(theme.as_str().to_string());
            let saved = app.config.save(&app.config_path).is_ok();
            app.push(
                EntryRole::Info,
                format!(
                    "Theme set to {:?}{}",
                    theme,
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
    match done.result {
        Ok(outcome) => {
            let text = answer_with_next(&outcome.text, &outcome.data);
            refresh_filing(app, &outcome);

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
                None => app.push(EntryRole::Error, text.clone()),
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
    let mut history: Vec<provider::Exchange> = session
        .messages
        .iter()
        .filter(|message| matches!(message.role, Role::User | Role::Assistant))
        .map(|message| provider::Exchange {
            role: message.role,
            text: message.content.clone(),
        })
        .collect();
    history.reverse();
    history.truncate(8);
    history.reverse();

    let model = settings.model.clone();
    let provider_id = settings.kind.name().to_string();
    let reasoning_effort = settings.reasoning_effort.clone();
    let context_provider = settings
        .provider_name
        .clone()
        .unwrap_or_else(|| settings.kind.name().to_string());
    let pricing = settings.pricing;
    let asked = prompt.to_string();
    let plan_mode = app.plan_mode;
    let asked_on_worker = if plan_mode {
        format!(
            "Plan mode is active. Inspect and reason as needed, but do not make changes. Return a concise plan with ordered steps, risks, and questions.\n\nUser request: {asked}"
        )
    } else {
        asked.clone()
    };
    let root = ctx.root.clone();
    let worker_ctx = ctx.clone();
    let (tx, rx) = mpsc::channel();
    let asker = tx.clone();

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
        let approver: Box<dyn provider::Approver> = if plan_mode {
            Box::new(DeclineWrites)
        } else {
            Box::new(AskOnScreen { tx: asker })
        };
        let sub_tx = tx.clone();
        let mut tools = provider::Toolbox::new(&worker_ctx)
            .with_approver(approver)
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
        let result = provider::run_turn_attached(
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
            let cost = busy
                .pricing
                .map(|pricing| pricing.cost_micros(input, output));
            let stats =
                crate::tui::app::turn_stats(elapsed, input, output, cost, tools).map(|line| {
                    if answer.truncated {
                        format!("{line} · cut at token limit")
                    } else {
                        line
                    }
                });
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
                }
                answer_index = Some(app.entries.len() - 1);
            }
            app.finish_stream();
            // Offer concrete next steps only for a successful, substantive
            // answer. Plan mode is a read-only turn, so no "run"/"commit" offer
            // belongs on it; a failed or empty answer gets none either.
            if !app.plan_mode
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
            app.context_window_used = answer.context_window_used;
            // What it cost and how it was reached, under the answer: the line
            // that separates an answer from a claim. Both numbers are known
            // here, so neither is guessed. Hidden for now: the row is a
            // receipt, not a status bar, and the receipt is already in the
            // session file. One switch brings it back.
            const SHOW_EVIDENCE: bool = false;
            if SHOW_EVIDENCE {
                let total = input.saturating_add(output);
                app.push(
                    EntryRole::Info,
                    format!(
                        "evidence · {} {} · {} tokens",
                        tools,
                        if tools == 1 { "tool" } else { "tools" },
                        human_count(total.min(usize::MAX as u64) as usize)
                    ),
                );
            }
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
    resumed: bool,
    graph: &GraphStatus,
    session: &Session,
    first_run: bool,
    remote: &[TeamUpdate],
) -> Home {
    let turns = session.turns().len();
    let (model, model_ready) = model_state(ctx);
    let identity = crate::auth::signed_in_identity();

    let mut facts = vec![Fact {
        label: "workspace",
        value: display_path(&ctx.root),
        state: HomeState::Ready,
    }];
    facts.push(vault_fact(ctx));
    facts.push(Fact {
        label: "graph",
        value: if !graph.indexed {
            "not indexed".to_string()
        } else if graph.stale > 0 {
            let age = file_age(&ctx.graph_path)
                .map(|age| format!(" · {age}"))
                .unwrap_or_default();
            format!("{} stale files{age}", graph.stale)
        } else if graph.files > 0 {
            // The date is gone because it is no longer a decision: launch
            // keeps the graph current. What it holds is the useful fact.
            format!("{} files · {} symbols", graph.files, graph.symbols)
        } else {
            "up to date".to_string()
        },
        state: if !graph.indexed {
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
    match memnoth_sandbox::profiles::load_sandbox_config(&ctx.root).and_then(|config| {
        memnoth_sandbox::backend::BackendPlan::build(
            memnoth_sandbox::backend::OsBackend::host(),
            &memnoth_sandbox::profiles::ProfileName::Workspace,
            &ctx.root,
            &config,
        )
    }) {
        Ok(plan) => {
            let status = memnoth_sandbox::status::status(&plan);
            // The row states what is true of this machine, in the status
            // model's own words: the filesystem claim and the network claim,
            // separately, because they are separate facts. It used to name the
            // absent Windows helper instead, which made a working policy
            // sandbox read as broken and pointed at `/doctor` — a verb with no
            // fix to offer. The helper detail stays in `doctor`, where it can
            // be read beside everything else.
            facts.push(Fact {
                label: "sandbox",
                value: format!(
                    "{} · net {}",
                    status.report.filesystem, status.report.network
                ),
                state: if status.report.mode == "off" {
                    HomeState::Missing
                } else {
                    HomeState::Ready
                },
            });
        }
        Err(_) => {
            facts.push(Fact {
                label: "sandbox",
                value: "not enforced — policy refused".to_string(),
                state: HomeState::Missing,
            });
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
        setup("/model", "configure a model for chat");
    }
    if !graph.indexed || graph.stale > 0 {
        setup(
            "/kg index",
            if graph.indexed {
                "refresh stale files"
            } else {
                "index this workspace"
            },
        );
    }
    if !ctx.vault_path.exists() {
        setup("/vault init", "start a local memory vault");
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
        identity: identity_line(identity.as_ref(), name, resumed),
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
    let Some(identity) = crate::auth::signed_in_identity() else {
        return;
    };
    if !identity.in_team() {
        return;
    }
    if app
        .team_fetch_at
        .is_some_and(|at| at.elapsed() < Duration::from_secs(60))
    {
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

/// `session "payments" · local`, or the org and role a team account adds
/// after it. The version rides on the line above.
///
/// The session comes first because it is the thing the person is in, and it is
/// the segment that survives when a narrow window has to cut the caption.
fn identity_line(identity: Option<&crate::auth::Identity>, name: &str, _resumed: bool) -> String {
    // The default conversation on a local machine says nothing: the name is
    // the default and there is no account, so the row would restate the screen.
    // It appears when the name is one someone chose, or when an account changes
    // who can see this conversation. The role was dropped: it is `/whoami`
    // detail, not something that changes the next action.
    if name == crate::session::DEFAULT_SESSION && identity.is_none() {
        return String::new();
    }
    let who = match identity {
        Some(id) if id.in_team() => id.org_name.trim().to_string(),
        Some(_) => "personal".to_string(),
        None => "local".to_string(),
    };
    format!("session \"{name}\" · {who}")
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
        rows.push((
            summary.modified_ms,
            format!("{}   {}", summary.name, summary.title),
        ));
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
pub(crate) fn model_state(ctx: &AppContext) -> (String, bool) {
    match provider::Settings::load(&ctx.config) {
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
    /// Files in the graph after the last index.
    files: u64,
    /// Declarations in the graph after the last index.
    symbols: u64,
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
            GraphStatus {
                indexed: true,
                stale,
                files: outcome.data["files"].as_u64().unwrap_or(0),
                symbols: outcome.data["symbols"].as_u64().unwrap_or(0),
                attention: (stale > 0).then(|| Attention {
                    label: format!("graph {stale} stale"),
                    fix: "/kg index".to_string(),
                }),
            }
        }
        Ok(_) => GraphStatus {
            indexed: false,
            stale: 0,
            files: 0,
            symbols: 0,
            attention: Some(Attention {
                label: "graph not indexed".to_string(),
                fix: "/kg index".to_string(),
            }),
        },
        Err(_) => GraphStatus {
            indexed: false,
            stale: 0,
            files: 0,
            symbols: 0,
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
    let output = Command::new(&launch.program).args(&launch.args).output();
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
        refresh_provider_status(&mut app, &session);
        assert!(
            app.model.contains("anthropic/claude-sonnet-4.5"),
            "composer label must name the switched model, got {:?}",
            app.model
        );
    }

    #[test]
    fn shift_tab_toggles_plan_mode_while_editing_and_keeps_the_draft() {
        let mut app = App::new("s", false);
        let root = tempfile::tempdir().unwrap();
        app.input = "continue with the draft".into();
        app.cursor = app.input.chars().count();
        let key = KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT);
        handle_key(&mut app, key, root.path());
        assert!(app.plan_mode);
        assert_eq!(app.input, "continue with the draft");
        handle_key(&mut app, key, root.path());
        assert!(!app.plan_mode);
    }

    #[test]
    fn shift_tab_with_an_empty_prompt_switches_mode() {
        let mut app = App::new("s", false);
        let root = tempfile::tempdir().unwrap();
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
            root.path(),
        );
        assert!(app.plan_mode);
        assert!(app.input.is_empty());
    }

    #[test]
    fn plan_mode_approver_declines_write_requests() {
        let request = provider::ApprovalRequest {
            tool: "edit_file",
            title: "edit src/main.rs".into(),
            body: "change a line".into(),
        };
        assert!(!provider::Approver::approve(&mut DeclineWrites, &request));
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
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let mut app = App::new("s", false);
        app.config = ctx.config.clone();
        app.config_path = ctx.config_path.clone();

        run_verb(
            &mut app,
            &ctx,
            "/theme high-contrast",
            Verb::SetTheme(crate::tui::app::Theme::HighContrast),
        );
        assert_eq!(app.theme, crate::tui::app::Theme::HighContrast);
        let saved = Config::load(&app.config_path).expect("theme must be saved to disk");
        assert_eq!(
            saved.ui.and_then(|ui| ui.theme),
            Some(crate::tui::app::Theme::HighContrast.as_str().to_string()),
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
        let home = home(&ctx, "payments", false, &graph, &session, false, &[]);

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
    fn the_onboarding_card_has_four_state_derived_rows() {
        // A developer's exported API keys make `Settings::load` report a ready
        // model, and the card would name an example instead of the unlock. A
        // fresh machine has no keys in the environment either: strip them.
        let stripped: Vec<(&str, Option<String>)> = [
            "ANTHROPIC_API_KEY",
            "OPENAI_API_KEY",
            "KILO_API_KEY",
            "MEMNOTH_PROVIDER",
            "MEMNOTH_MODEL",
        ]
        .iter()
        .map(|name| (*name, std::env::var(name).ok()))
        .collect();
        unsafe {
            for (name, _) in &stripped {
                std::env::remove_var(name);
            }
        }
        let rows = {
            let dir = tempfile::tempdir().unwrap();
            let ctx = context(dir.path());
            crate::tui::overlays::onboarding::rows_for(&ctx)
        };
        unsafe {
            for (name, value) in &stripped {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
        assert_eq!(rows.len(), 4, "{rows:?}");
        assert_eq!(rows[0].label, "Ask");
        // A fresh machine has no model, so the row names the unlock rather
        // than an example that cannot run.
        assert_eq!(rows[0].example, "/model");
        assert_eq!(rows[1].label, "Remember");
        assert_eq!(rows[2].label, "Prove");
        assert_eq!(rows[3].label, "Delegate");
        assert_eq!(
            rows[3].action,
            crate::tui::overlays::onboarding::RowAction::Explain
        );
    }

    #[test]
    fn first_run_home_keeps_only_workspace_actions() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let graph = graph_state(&ctx);
        let session = Session::new(crate::session::SESSION_MODEL);
        let fresh = home(&ctx, "first", false, &graph, &session, true, &[]);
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
}
