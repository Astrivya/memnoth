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
            "run_command"
                | "start_run"
                | "run_control"
                | "edit_file"
                | "write_file"
                | "create_dir"
                | "vault_remember"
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
/// The mode contract as the model receives it.
///
/// The BUILD check requirement is scoped inside `Mode::Build::directive`
/// itself (source/test/build changes only), so this boundary is a pass-through:
/// string surgery here used to append a second, contradictory check demand
/// whenever the shared wording drifted.
pub(crate) fn scoped_directive(mode: crate::mode::Mode, autonomy: crate::mode::Autonomy) -> String {
    crate::mode::directive(mode, autonomy)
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
    let live_job = app
        .jobs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|job| job.status.is_live());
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
