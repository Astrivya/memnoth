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
        || app
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|job| job.status.is_live())
}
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
            jobs: {
                let jobs = app.jobs.lock().unwrap_or_else(|e| e.into_inner());
                jobs.iter().count()
            },
            live_jobs: {
                let jobs = app.jobs.lock().unwrap_or_else(|e| e.into_inner());
                jobs.iter().filter(|job| job.status.is_live()).count()
            },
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
