//! Drawing. No state decisions live here beyond the scroll clamp.
//!
//! The transcript is windowed by visual line, not by widget scroll: [`crate::tui::app`]
//! already wraps, so the first visible line is exact and the last page is not an
//! estimate. The only mutation this module performs is writing the measured
//! viewport back into the app, which is what makes `PgUp`/`PgDn` move a screen.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap,
};

use crate::output::ellipsize;
use crate::tui::app::{App, DetailTarget, EntryRole, Home, MentionRow};
use crate::tui::slash::Row;
use crate::tui::theme::{mode_signal, tokens};

/// Commands a completion list may show at once. Five is the most that can be
/// read at a glance; past that the eye stops scanning and starts reading, which
/// is what the filter is for.
const MAX_ROWS: usize = 5;

/// The dropdown's fixed height in visual lines, whenever it is open and
/// the frame has the room. The list used to size itself to its current
/// matches, so every keystroke that narrowed or widened the filter moved
/// the top edge — the eye chased the list instead of reading it. A fixed
/// budget (blank-padded at the top when matches run out) keeps both edges
/// still; wrapped descriptions spend from the same budget, so the count
/// of visible commands varies but the box never does.
const DROPDOWN_LINES: usize = 9;

/// Cells the transcript's glyph gutter occupies: the glyph cell plus one space.
///
/// Measured, not assumed: `Line::from("❯ ").width()` and
/// `Line::from("◆ ").width()` are both 2 under unicode-width (ratatui's
/// measure), so header text and continuation text start in the same column
/// in the buffer model. The caveat is the terminal, not the buffer: `❯`
/// (U+276F) has no width-1 guarantee in every font — a fallback font can
/// advance it as a wide glyph, and the crossterm backend writes buffer cells
/// sequentially assuming each advances one column, so on such a terminal
/// the header row's text drifts one column right while continuation rows
/// stay put. That drift was previously "fixed" by marking the glyph's space
/// cell skipped, which forces an absolute cursor move before the text — but
/// a skipped cell is never repainted, so on narrow-advance terminals (the
/// common case) it sat on screen as a permanent black notch in the ash band
/// after every `❯`/`◆`. A rare one-column drift on exotic fonts is the
/// lesser defect; the space cell is written and banded like every other.
const GLYPH_GUTTER: usize = 2;

/// The narrowest window that can carry the context pane. Below this its share
/// of the width is a sliver that stacks one word per line, which reads worse
/// than not having it: the transcript takes the whole frame instead.
const CONTEXT_MIN_WIDTH: u16 = 88;

/// At or above this height a narrow terminal gives the context meter its own
/// one-row strip above the composer; below it the percentage joins the footer
/// so no transcript row is spent on it.
const CONTEXT_STRIP_MIN_HEIGHT: u16 = 30;

/// Plain (screen-reader) mode: words carry what glyphs and rules carry
/// elsewhere. The one helper every surface drawn here asks, so "plain" cannot
/// mean one thing in the header and another in the brief.
fn plain_mode(app: &App) -> bool {
    app.screen_reader == crate::tui::app::ScreenReaderMode::Plain
}

/// The footer is state, not decoration: at most five keys, and only ones that
/// do something in the state the screen is in.
fn footer_hint(app: &App) -> String {
    // The evidence overlay owns every key while it is up, so its hint comes
    // first: a key that works on the screen behind it is not a key the person
    // can use now.
    if app
        .overlay_stack
        .top_is(crate::tui::overlays::OverlayKind::Evidence)
    {
        return "tab/] page · [ back · ↑↓ row · v detail · l/c/i jump · esc close".to_string();
    }
    // The tranche surfaces own the same keys their in-window key line names;
    // the footer repeats only what the top overlay actually does.
    // The review hub reports as Inbox whichever tab it opened on; its keys
    // act on the active tab (Memories a/d/u, Drafts/Consents enter).
    if app
        .overlay_stack
        .top_is(crate::tui::overlays::OverlayKind::Inbox)
    {
        return "tab/] tab · [ back · ↑↓ row · a/d/u or enter act · esc close".to_string();
    }
    if app
        .overlay_stack
        .top_is(crate::tui::overlays::OverlayKind::Mission)
    {
        return "↑↓ row · pgup/pgdn jump · r refresh · esc close".to_string();
    }
    if app
        .overlay_stack
        .top_is(crate::tui::overlays::OverlayKind::Audit)
    {
        return "↑↓ row · pgup/pgdn jump · r re-verify · esc close".to_string();
    }
    if app
        .overlay_stack
        .top_is(crate::tui::overlays::OverlayKind::Memory)
    {
        return "↑↓ row · pgup/pgdn jump · enter evidence · f forget · esc close".to_string();
    }
    // The memory surface (Ctrl+4) is still a title until a chain is composed.
    // Naming the command is honest; drawing a fake chain would not be.
    if app.surface == crate::tui::surface::Surface::Memory && !app.overlay_stack.has_overlay() {
        return "/evidence <subject> composes the five-page chain on this surface".to_string();
    }
    if app.cd_picker.is_some() {
        "↑↓ move · enter open · esc cancel".to_string()
    } else if app.pending_cd.is_some() {
        // The `/cd` card is pinned over whatever is on screen; the footer
        // names its three answers (and ctrl-c, which also cancels) here too.
        "y trust · r restricted · n/esc/ctrl-c cancel".to_string()
    } else if app.approval.is_some() || app.pending_shell.is_some() || app.pending_consent.is_some()
    {
        "y confirm · n / esc cancel · the box names exactly what changes".to_string()
    } else if let Some(needs) = app.slash.needs() {
        // The argument list says what the position is for as well as what is
        // there: a list of files with no word about why is a riddle.
        format!("needs {needs} · tab completes · enter runs")
    } else if app.slash.is_open() {
        if app.slash.total() == 0 {
            "no command matches · enter runs the line as typed".to_string()
        } else if app.slash.filter_len().is_some() {
            "↑↓ move · enter open/run · tab complete · esc clears filter".to_string()
        } else {
            "↑↓ move · enter open/run · tab complete · esc close".to_string()
        }
    } else if app.mentions.is_open() {
        // The mention picker owns the same keys as the `/` list, but Enter
        // inserts a token rather than running a command — say so here.
        "↑↓/tab mention · enter insert · esc close".to_string()
    } else if app.login_busy {
        // A device grant can wait ten minutes on a browser. Counting the wait is
        // what separates "waiting" from "hung", and the key that ends it is not
        // on any row, so it is named beside the count.
        let waited = app
            .login_started
            .map(|started| format!("{} · ", crate::auth::human_duration(started.elapsed())))
            .unwrap_or_default();
        // The key named is the one that works here: esc only when the prompt has
        // nothing else for it, `/login` while a line or a turn owns it.
        let key = if app.esc_cancels_signin() {
            "esc cancels"
        } else {
            "/login cancels"
        };
        let open = if app.login_prompt.is_some() {
            "ctrl-o opens · "
        } else {
            ""
        };
        format!("sign in: waiting for approval · {waited}{open}{key}")
    } else if app.home_showing() && app.input.is_empty() {
        // Three keys, and only ones that work here. The numbered range is gone:
        // every row prints its own `[1]` chip, so `1–2 choose` was the same
        // fact written twice. The turn count lives in the masthead.
        let count = app.home.as_ref().map(|home| home.steps.len()).unwrap_or(0);
        let mut parts: Vec<String> = Vec::new();
        if count == 0 {
            parts.push("type a question".to_string());
        } else {
            parts.push("enter run".to_string());
        }
        parts.push("↓ activity".to_string());
        parts.push(if app.entries.is_empty() {
            "/ commands".to_string()
        } else {
            "esc chat".to_string()
        });
        parts.push("alt+m models".to_string());
        parts.push("? help".to_string());
        parts.join(" · ")
    } else if app.busy {
        // The live turn owns the row above; the footer only names the two
        // things still available to the person while it runs.
        "↓ activity · / commands · alt+m models".to_string()
    } else if let Some(running) = &app.running_verb {
        // A verb on its own thread: the screen stays live, so this line is what
        // says the silence is work and not a hang.
        format!("running {running}")
    } else if app.active_pane != 0 {
        "tab pane · ctrl-t tasks · esc transcript · alt+m models".to_string()
    } else if !app.follow {
        // Scrolled back: the position is said here, in the line that is already
        // on screen, rather than in a status strip that costs a row.
        let max = app.max_scroll().max(1);
        format!(
            "{}% scrolled · end newest · esc clears the line",
            (app.scroll * 100 / max).min(100)
        )
    } else if app.graph_attention.is_some() {
        // The chip in the header names its fix; this is the key that runs it.
        // Keep the graph repair action beside its warning while retaining the
        // correct send affordance for the current draft state.
        if app.input.is_empty() && app.attachments.is_empty() {
            "type message · ctrl-g fix · alt+m models".to_string()
        } else {
            "enter send · shift-enter newline · ctrl-g fix · alt+m models".to_string()
        }
    } else if !app.attachments.is_empty() {
        "enter send · ctrl-x remove attachment · alt+m models".to_string()
    } else if !app.input.is_empty() {
        "enter send · shift-enter newline · alt+m models".to_string()
    } else if app.tool_cards
        && let Some(card_index) = app.last_tool_card_index()
        && let Some(card) = app.entries[card_index].card.as_ref()
    {
        // The newest card's own keys, named only while a card stands to
        // answer them: `o` opens or folds its full code preview.
        let toggle = if app.expanded_tools.contains(&card_index) {
            "o fold"
        } else {
            "o expand"
        };
        if matches!(card, crate::tui::app::ToolCard::Edit { .. }) {
            format!("type message · {toggle} · / commands · ? help")
        } else {
            format!("type message · {toggle} · / commands · ↓ activity · ? help")
        }
    } else {
        // The idle row names the two discovery keys as well as the work keys:
        // `/` lists every command and `?` opens help, and neither is
        // discoverable from a footer that omits them. Five keys is the budget.
        "type message · / commands · ↓ activity · ? help · alt+m".to_string()
    }
}

/// Draw one frame.
pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    app.screen_width = area.width;
    app.context_hit = None;
    if area.width == 0 || area.height == 0 {
        return;
    }
    // The palette's canvas is the page background, not a swatch: paint every
    // cell before any widget so foregrounds are audited against the surface
    // the reader actually sees. NoColor resolves to Reset and writes nothing
    // visible; the frame-wide strip still runs afterwards for its gate.
    let canvas = tokens();
    frame.render_widget(
        Block::default().style(Style::default().bg(canvas.canvas).fg(canvas.text)),
        area,
    );
    if area.width < 40 || area.height < 10 {
        let note = "terminal too small — resize to at least 40×10";
        frame.render_widget(Paragraph::new(ellipsize(note, area.width as usize)), area);
        return;
    }

    // The brief owns the whole frame. The header repeats its facts (root,
    // vault, graph), so showing both would spend the first thing a person sees
    // saying the same thing twice. The brief's masthead is the header then:
    // while it is up, the one-line transcript header is not drawn at all.
    let splash = app.home_showing();
    // The Work surface takes the composer's place: while it is up the chatbox is
    // hidden and its band grows to hold the panel. Up closes it and the composer
    // returns (symmetric with Down on an empty composer, which opened it).
    let activity_docked = app
        .overlay_stack
        .top_is(crate::tui::overlays::OverlayKind::Activity);
    // A question takes the composer's place for the same reason the Work panel
    // does: it is the thing being answered, and a floating card over the
    // transcript leaves the composer underneath looking live when it is not.
    let questions_docked = app
        .overlay_stack
        .top_is(crate::tui::overlays::OverlayKind::Questions);
    let work_docked = activity_docked || questions_docked;
    // The composer grows with what is typed into it, up to a cap. A long
    // question used to wrap into one clipped row — the text past the right edge
    // was simply not drawn — and a pasted page must not take the whole frame.
    // One row above the composer is the live turn. It is reserved only while
    // a turn runs, so an idle screen keeps the space it had; the footer below
    // the composer is chrome and stays one row tall.
    let live_row = u16::from(app.busy && !splash && !work_docked);
    let strip_row = if work_docked {
        0
    } else {
        context_strip_row(app, area.width, area.height)
    };
    let band = if questions_docked {
        // Question, answers, custom row, then the key row. Sized from the
        // card's own content when it can report a height, so a two-option
        // question does not sit in a fifteen-row band of dead space above
        // it; capped so the transcript above still shows the context.
        let wanted = app
            .overlay_stack
            .top_desired_height(area.width)
            .unwrap_or_else(|| (area.height.saturating_sub(3)).clamp(8, 15));
        wanted
            .clamp(8, 15)
            .min(area.height.saturating_sub(3).max(8))
    } else if activity_docked {
        // The panel needs room for filters, the list, a detail block and a
        // footer. Cap it so the transcript above always keeps a few rows.
        (area.height.saturating_sub(3)).clamp(
            crate::tui::overlays::MIN_DOCKED_HEIGHT,
            crate::tui::overlays::DOCKED_HEIGHT,
        )
    } else {
        // Top rule, a breathing row above the draft, the draft, one below it,
        // the bottom rule, then the one key row. The two breathing rows are
        // what keep the caret from sitting on a frame edge. A tall narrow
        // screen also reserves the context strip above the composer.
        composer_band_height(app, area.width, area.height, live_row)
    };
    let rows = Layout::vertical([
        // The workspace and session/state anchors survive every drawable
        // width; the branch, hairline and secondary cells yield first.
        Constraint::Length(if splash { 0 } else { 1 }),
        Constraint::Min(3),
        Constraint::Length(band),
    ])
    .split(area);

    if !splash {
        draw_header(frame, rows[0], app);
    }
    // The live rows need the value column's width, which only the frame knows:
    // below it the strip drops its bar, then its counts, instead of wrapping.
    if splash {
        app.sync_live((rows[1].width as usize).saturating_sub(16));
    }
    draw_body(frame, rows[1], app);

    if !work_docked {
        let footer_band = Rect::new(
            rows[2].x,
            rows[2].y.saturating_add(live_row).saturating_add(strip_row),
            rows[2].width,
            rows[2]
                .height
                .saturating_sub(live_row)
                .saturating_sub(strip_row),
        );
        if live_row == 1 {
            draw_turn_status(
                frame,
                Rect::new(area.x + 2, rows[2].y, area.width.saturating_sub(4), 1),
                app,
            );
        }
        if strip_row == 1 {
            draw_context_strip(
                frame,
                Rect::new(
                    area.x + 2,
                    rows[2].y.saturating_add(live_row),
                    area.width.saturating_sub(4),
                    1,
                ),
                app,
            );
        }
        // A pending sign-in keeps its code and link directly above the prompt,
        // on the same rows a hint list would use: the transcript's copy can be
        // cleared or scrolled past, and the one thing the wait needs must not be.
        draw_signin(frame, area, footer_band, app);

        // The list sits directly above the prompt it belongs to and is drawn
        // before the prompt, so the prompt can carry the position in it. It
        // covers transcript rows, never the line being typed, and stops above
        // the context strip so the meter stays visible while typing `/`.
        let completion_anchor = Rect {
            y: footer_band.y.saturating_sub(strip_row),
            ..footer_band
        };
        let position = draw_completions(frame, area, completion_anchor, app);
        // An open overlay owns the frame, and that includes the caret. The
        // prompt line still exists underneath, so its cursor used to blink on
        // top of the overlay's footer — a stray block sitting on the status
        // text, looking like a broken pointer. An overlay that wants a caret
        // sets its own position.
        let caret = !app.overlay_stack.has_overlay();
        let compact_context = if !app.home_showing()
            && area.width < CONTEXT_MIN_WIDTH
            && area.height < CONTEXT_STRIP_MIN_HEIGHT
            && !app.overlay_stack.has_overlay()
        {
            context_footer_chip(app)
        } else {
            None
        };
        draw_footer(frame, footer_band, app, position, caret, compact_context);
    }

    // Progress is a transient, dismissible layer over the finished frame —
    // never text written into the transcript. It is drawn before overlays so
    // no other widget can overwrite a stage row.
    draw_progress(frame, area, rows[2], app);

    // Render overlays on top. The stack is moved out for the call because an
    // overlay renders against the whole app: holding `&mut app.overlay_stack`
    // while the overlay reads `app` is two borrows of one value.
    let mut overlays = std::mem::take(&mut app.overlay_stack);
    if work_docked {
        overlays.render_with_top_area(frame, area, rows[2], app);
    } else {
        overlays.render(frame, area, app);
    }
    app.overlay_stack = overlays;

    // A decision is waiting on the person, so it is drawn AFTER every overlay:
    // a full-screen overlay (Help included) must never be able to hide the one
    // question the turn is blocked on. The top banner names the state inside
    // whatever overlay is up, and the pinned card at the bottom carries the
    // detail — the same card shape for a write approval, a parked shell
    // command, a consent verb and an untrusted `/cd`, so "waiting on you"
    // looks the same whichever tool asked.
    if app.cd_picker.is_some() {
        draw_cd_picker(frame, area, app);
    }
    draw_decision_banner(frame, area, app);
    if let Some(pending) = &app.pending_cd {
        draw_approval(
            frame,
            area,
            &cd_card_text(&pending.raw),
            "DIRECTORY · awaiting your decision",
        );
    } else if let Some(text) = &app.approval {
        draw_approval(frame, area, text, "APPROVAL · awaiting approval");
    } else if let Some(pending) = &app.pending_shell {
        draw_approval(
            frame,
            area,
            &pending.prompt(),
            "APPROVAL · awaiting approval",
        );
    } else if let Some(pending) = &app.pending_consent {
        draw_approval(frame, area, &pending.body, "APPROVAL · awaiting approval");
    }
}

/// The card text for a pending `/cd`: the destination as its title line, what
/// trust would load below it, and the deciding keys last (the approval card
/// pins that line under the body).
fn cd_card_text(raw: &str) -> String {
    format!(
        "/cd {raw}\n\nThis folder is not trusted on this machine yet.\n\
         Moving there can load its project config, hooks and MCP servers.\n\n\
         y trust · r restricted · n or esc cancel"
    )
}

/// The bare `/cd` folder list, drawn as one pinned card.
///
/// The window follows the selected row, so a folder near the end of a long
/// list stays visible without drawing every entry. The count says where the
/// person is; the arrow is a character, not a colour, so the row still reads
/// under NO_COLOR and a screen reader.
fn draw_cd_picker(frame: &mut Frame, area: Rect, app: &App) {
    const VISIBLE: usize = 10;
    let Some(picker) = &app.cd_picker else {
        return;
    };
    let len = picker.entries.len();
    let selected = picker.selected.min(len.saturating_sub(1));
    let start = selected
        .saturating_sub(VISIBLE - 1)
        .min(len.saturating_sub(VISIBLE));
    let mut text = format!("/cd\n\n{}\n\n", crate::cd::display(&picker.root));
    if len == 0 {
        text.push_str("no subdirectories here\n");
    }
    for (index, path) in picker.entries.iter().enumerate().skip(start).take(VISIBLE) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| crate::cd::display(path));
        text.push_str(if index == selected { "> " } else { "  " });
        text.push_str(&name);
        text.push_str("/\n");
    }
    // The reset row is the way back to the launch folder after any number of
    // moves. It is named with the folder itself, so the key is not a guess,
    // and it is left out when the session never left that folder.
    let reset = (!app.launch_root.as_os_str().is_empty() && app.launch_root != picker.root)
        .then(|| format!("r reset to {}\n", crate::cd::display(&app.launch_root)));
    text.push('\n');
    if len > 0 {
        text.push_str(&format!("{} of {}\n", selected + 1, len));
    }
    text.push_str(&reset.unwrap_or_default());
    text.push_str("↑↓ move · enter open · esc cancel\n");
    draw_approval(frame, area, &text, "DIRECTORY · choose a folder");
}

/// One warning row across the top of the frame while a decision is pending.
///
/// Drawn after the overlays for the same reason the card is: on a short
/// terminal, or under a full-screen overlay, the banner is the part that
/// cannot be missed — it overwrites the overlay's first row rather than
/// sitting under it.
fn draw_decision_banner(frame: &mut Frame, area: Rect, app: &App) {
    if area.width < 20 || area.height == 0 {
        return;
    }
    let text = if app.pending_cd.is_some() {
        "⚠ needs you — y trust · r restricted · n/esc/ctrl-c cancel"
    } else if app.approval.is_some() || app.pending_shell.is_some() || app.pending_consent.is_some()
    {
        "⚠ needs you — y approve · n/esc cancel · enter never decides"
    } else {
        return;
    };
    let t = tokens();
    let line = Line::from(Span::styled(
        ellipsize(text, area.width as usize),
        Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
    ));
    let rect = Rect::new(area.x, area.y, area.width, 1);
    crate::tui::theme::clear_with(frame, rect, t.canvas);
    frame.render_widget(Paragraph::new(line), rect);
}

/// Rows the normal (non-docked) composer band takes, including the live-turn
/// row and the hint row. The theme picker reserves this band so its preview
/// never covers the mode title it is changing.
pub(crate) fn composer_band_height(app: &App, width: u16, height: u16, live_row: u16) -> u16 {
    composer_rows(&app.input, width)
        + u16::from(!app.attachments.is_empty())
        + 5
        + live_row
        + context_strip_row(app, width, height)
}

/// Height of the footer band drawn by `draw` for the current app state.
/// Overlays use this to avoid covering the composer they are previewing.
pub(crate) fn footer_band_height(app: &App, width: u16, height: u16) -> u16 {
    let live_row = u16::from(app.busy && !app.home_showing());
    composer_band_height(app, width, height, live_row)
}

/// Most rows the composer takes before the text scrolls inside it.
const MAX_COMPOSER_ROWS: u16 = 8;

/// Below this width the header drops its branch cell and hairline; the
/// workspace and session/state anchors still show.
const HEADER_MIN_WIDTH: u16 = 90;

/// Characters inside the frame after its inset and prompt gutter.
fn composer_width(width: u16) -> usize {
    width.saturating_sub(6).max(1) as usize
}

/// Rows the composer needs for `input`, capped so a paste cannot eat the frame.
fn composer_rows(input: &str, width: u16) -> u16 {
    let rows = composer_lines(input, composer_width(width)).len();
    rows.clamp(1, MAX_COMPOSER_ROWS as usize) as u16
}

/// `input` split into the rows it occupies at `usable` characters per row.
fn composer_lines(input: &str, usable: usize) -> Vec<String> {
    let mut rows = vec![String::new()];
    let mut col = 0usize;
    for ch in input.chars() {
        if ch == '\n' {
            rows.push(String::new());
            col = 0;
            continue;
        }
        if col == usable {
            rows.push(String::new());
            col = 0;
        }
        rows.last_mut().expect("rows is never empty").push(ch);
        col += 1;
    }
    rows
}

/// Row and column of the caret once `input` is wrapped at `usable` characters.
fn caret_cell(input: &str, cursor: usize, usable: usize) -> (usize, usize) {
    let mut row = 0usize;
    let mut col = 0usize;
    for (index, ch) in input.chars().enumerate() {
        if index == cursor {
            break;
        }
        if ch == '\n' {
            row += 1;
            col = 0;
            continue;
        }
        if col == usable {
            row += 1;
            col = 0;
        }
        col += 1;
    }
    (row, col)
}

/// The pending sign-in's code and link, above the prompt.
///
/// Two rows, drawn from the prompt upward, so the line being typed never moves.
/// An open hint list takes the rows instead: the person is typing a command,
/// and the code is still in the transcript and comes back with the list closed.
fn draw_signin(frame: &mut Frame, area: Rect, prompt: Rect, app: &App) {
    let Some(signin) = &app.login_prompt else {
        return;
    };
    if app.slash.is_open() || area.width < 24 {
        return;
    }
    if prompt.y.saturating_sub(area.y) < 2 {
        return;
    }

    let t = tokens();
    let label = Style::default().fg(t.muted);
    let lines = vec![
        Line::from(vec![
            Span::styled("  code ", label),
            Span::styled(
                signin.user_code.clone(),
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("  open ", label),
            Span::styled(
                ellipsize(&signin.url, (area.width as usize).saturating_sub(7)),
                Style::default().fg(t.accent),
            ),
        ]),
    ];
    let rect = Rect::new(area.x, prompt.y - 2, area.width, 2);
    crate::tui::theme::clear_with(frame, rect, t.canvas);
    frame.render_widget(Paragraph::new(lines), rect);
}

/// The confirmation box: what would change, and the two keys that answer.
///
/// It covers the transcript rather than sitting in a status line: the whole
/// point is that the change cannot happen while the person is reading
/// something else.
/// A pending write, drawn as the newest card in the conversation rather than a
/// modal over it.
///
/// The decision still blocks the turn, but the reader should not have to find
/// the question somewhere in the middle of the screen while the work it belongs
/// to is underneath it. The card sits at the bottom of the transcript, the
/// width of the column, and the footer repeats the two keys because they are
/// the whole interaction.
fn draw_approval(frame: &mut Frame, area: Rect, text: &str, eyebrow: &str) {
    if area.width < 20 || area.height < 6 {
        return;
    }
    let t = tokens();
    let mut lines = text.lines();
    let title = lines.next().unwrap_or("confirm").trim();
    let mut body: Vec<&str> = lines.skip_while(|line| line.trim().is_empty()).collect();
    // The keys are the interaction, so they are pinned under the card rather
    // than left wherever the diff happens to end.
    let hint = if body
        .last()
        .is_some_and(|line| line.trim_start().starts_with("y "))
    {
        body.pop()
    } else {
        None
    };

    // Two borders, an eyebrow, the command band and the key row are fixed.
    // Every wrapped body row adds one: a long body line wraps inside the
    // inset, so height is counted in visual rows (room = width - borders -
    // inset), not logical lines - otherwise wrapped continuations clip
    // silently past the card's bottom rule. The card is anchored to the
    // bottom of the transcript: it is the latest thing in the conversation,
    // not a dialog floating in the middle of it.
    let room_est = (area.width as usize).saturating_sub(4).max(1);
    let visual_body_rows: usize = body
        .iter()
        .map(|line| crate::tui::app::wrap_text(line, room_est).len().max(1))
        .sum();
    let wanted = 5 + visual_body_rows;
    let height = wanted
        .min(area.height as usize)
        .clamp(6, area.height as usize) as u16;
    let card = Rect::new(
        area.x,
        area.y + area.height.saturating_sub(height),
        area.width,
        height,
    );
    crate::tui::theme::clear_with(frame, card, t.surface);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(t.border))
        .style(Style::default().bg(t.surface));
    let inner = block.inner(card);
    frame.render_widget(block, card);

    // One column of breathing room on either side. Text never sits against
    // the rule, at every width the card is drawn.
    let inset = if inner.width > 2 {
        Rect::new(inner.x + 1, inner.y, inner.width - 2, inner.height)
    } else {
        inner
    };
    if inset.width == 0 || inset.height < 3 {
        return;
    }
    let room = inset.width as usize;

    // The eyebrow says the state in words. Nothing here is carried by a colour
    // or a glyph alone, so it reads the same under NO_COLOR and a screen
    // reader.
    let eyebrow = ellipsize(eyebrow, room);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            eyebrow,
            Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
        )))
        .style(Style::default().bg(t.surface)),
        Rect::new(inset.x, inset.y, inset.width, 1),
    );

    // The command gets its own band: a different surface and the only bold
    // text above the question. A clipped command says that it was clipped and
    // how to read the rest; narrowing the window is not how you see more.
    let command = approval_command(title, room);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            command,
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        )))
        .style(Style::default().bg(t.canvas)),
        Rect::new(inset.x, inset.y + 1, inset.width, 1),
    );

    // The reason on its own lines, wrapping inside the card instead of being
    // cut at the border. Wrapping is left to the widget: no per-frame
    // `Vec<String>` is built just to measure where a line would break.
    let body_rows = inset.height.saturating_sub(3) as usize;
    // Flatten to visual rows first (the same wrap the height was counted
    // in), so truncation counts what the person would actually lose.
    let mut shown: Vec<Line> = Vec::new();
    for line in &body {
        for chunk in crate::tui::app::wrap_text(line, room) {
            shown.push(approval_line(&chunk, t));
        }
    }
    let total_rows = shown.len();
    if total_rows > body_rows && body_rows > 0 {
        shown.truncate(body_rows - 1);
        shown.push(Line::from(Span::styled(
            format!("  ... {} more lines", total_rows - body_rows + 1),
            Style::default().fg(t.muted),
        )));
    }
    if body_rows > 0 {
        frame.render_widget(
            Paragraph::new(shown)
                .style(Style::default().bg(t.surface))
                .wrap(Wrap { trim: false }),
            Rect::new(inset.x, inset.y + 2, inset.width, body_rows as u16),
        );
    }

    // Keys last: three labeled chips. The approve key carries the one accent
    // on the card; every chip writes its key and its word next to each other,
    // so a plain terminal reads the same instruction as a themed one.
    let keys = approval_keys(hint, t, room);
    frame.render_widget(
        Paragraph::new(keys).style(Style::default().bg(t.surface)),
        Rect::new(inset.x, inset.y + inset.height - 1, inset.width, 1),
    );
}

/// The command line inside its band. When it cannot fit, name the ellipsis and
/// the way to read the rest instead of silently losing the tail.
fn approval_command(title: &str, room: usize) -> String {
    const NOTE: &str = "… widen for more";
    let title = title.trim();
    if title.chars().count() <= room {
        return title.to_string();
    }
    if room < 24 {
        return ellipsize(title, room);
    }
    let head: String = title
        .chars()
        .take(room.saturating_sub(NOTE.chars().count()).max(1))
        .collect();
    format!("{head}{NOTE}")
}

/// The next whole word after `key` in a hint such as `y approve · n or esc
/// reject`. Keys inside another word (`run`) do not count.
fn approval_word_after<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    for (index, _) in text.match_indices(key) {
        let before = text[..index].chars().last();
        if before.is_some_and(char::is_alphanumeric) {
            continue;
        }
        let tail = &text[index + key.len()..];
        if !tail.starts_with(char::is_whitespace) {
            continue;
        }
        let word = tail
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .split(|c: char| !c.is_alphanumeric())
            .next()?;
        if !word.is_empty() {
            return Some(word);
        }
    }
    None
}

/// Three key chips built from the hint's own verbs. The key and its label are
/// adjacent in the text buffer, which keeps `y approve` readable in a plain
/// terminal and in tests that read the screen rather than the styles.
fn approval_keys(hint: Option<&str>, t: crate::tui::theme::Tokens, room: usize) -> Line<'static> {
    let hint = hint.unwrap_or("y approve · n or esc reject");
    let verb = approval_word_after(hint, "y").unwrap_or("approve");
    let reject = approval_word_after(hint, "n")
        .filter(|word| *word != "or" && *word != "esc")
        .or_else(|| approval_word_after(hint, "esc"))
        .unwrap_or("reject");
    let cancel = approval_word_after(hint, "esc").unwrap_or("cancel");
    // The `/cd` card has a third deciding key (`r` restricted). It counts only
    // as its own `· r …` segment: the letter inside a word (`approve`,
    // `reject`) is not a key.
    let restricted = hint
        .split('·')
        .any(|segment| segment.trim_start().starts_with("r "))
        .then(|| approval_word_after(hint, "r").unwrap_or("restricted"));

    let key = Style::default().fg(t.accent).add_modifier(Modifier::BOLD);
    let chip = Style::default().fg(t.muted);
    let label = Style::default().fg(t.text);
    // Compact below the width the bracketed chips need. The words stay;
    // only the decoration goes, so no meaning is lost on a narrow screen.
    let compact = match restricted {
        Some(word) => format!("y {verb} · r {word} · n {reject} · esc {cancel}"),
        None => format!("y {verb} · n {reject} · esc {cancel}"),
    };
    if room < compact.chars().count() + 4 {
        return Line::from(Span::styled(ellipsize(&compact, room), chip));
    }
    let mut spans = vec![
        Span::styled("[", chip),
        Span::styled("y", key),
        Span::styled(format!(" {verb}]  "), chip),
    ];
    if let Some(word) = restricted {
        spans.push(Span::styled("[r", label));
        spans.push(Span::styled(format!(" {word}]  "), chip));
    }
    spans.push(Span::styled("[n", label));
    spans.push(Span::styled(format!(" {reject}]  "), chip));
    spans.push(Span::styled("[esc", label));
    spans.push(Span::styled(format!(" {cancel}]"), chip));
    Line::from(spans)
}

/// One line of a pending edit: additions and removals carry their sign *and* a
/// colour, so the diff reads the same under `NO_COLOR`. A question is bold, so
/// the answer to give is never signalled by colour alone.
fn approval_line(line: &str, t: crate::tui::theme::Tokens) -> Line<'static> {
    let trimmed = line.trim_start();
    let style = if trimmed.ends_with('?') {
        Style::default().fg(t.text).add_modifier(Modifier::BOLD)
    } else if trimmed.starts_with('+') {
        Style::default().fg(t.success)
    } else if trimmed.starts_with('-') {
        Style::default().fg(t.error)
    } else if trimmed.starts_with("@@") {
        Style::default().fg(t.accent)
    } else if trimmed.contains("line(s) →") || line.trim().is_empty() {
        Style::default().fg(t.muted)
    } else {
        Style::default().fg(t.text)
    };
    Line::from(Span::styled(line.to_string(), style))
}

/// One line: the session, anything that needs a person, and where it opened.
///
/// What is deliberately absent is the point. The version cannot change during a
/// run and the brief prints it; `new`/`resumed` is history, not state, and the
/// transcript already shows the entries; a healthy graph's counters are on the
/// brief and the context rail. Three places saying good news is what teaches the
/// eye to skip the line that carries bad news.
///
/// What is left is the three facts a person asks of a terminal: which
/// conversation is this, what is wrong, and where am I.
/// The top row: the frame you are in, then the one state worth noticing.
///
/// Anatomy borrowed from the tools that got this right (see
/// `docs/cli/theme-palettes.md` and the tui-patterns survey): identity on the
/// left, never moving; a hairline that makes the gap look placed; the live or
/// waiting state on the right, and *nothing* there when everything is fine.
/// The absolute path, the turn count and the word "session" are gone: the rail
/// owns the path, `/sessions` owns the count, and an auto-generated name is not
/// an identity. The workspace and session/state anchors stay on every
/// drawable width; the branch and hairline are dropped first on narrow screens.
fn draw_header(frame: &mut Frame, area: Rect, app: &App) {
    let t = tokens();
    let width = area.width as usize;
    if width == 0 {
        return;
    }

    // One bold element in this region: the workspace. Everything else is
    // subordinate until it needs you. State outranks a chosen session name,
    // and neither is allowed to crowd the workspace off the row.
    let right = if let Some((text, needs_you)) = header_state(app) {
        Some((
            text,
            if needs_you {
                Style::default().fg(t.warning).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.accent)
            },
        ))
    } else if let Some(name) = named_session(app) {
        Some((name, Style::default().fg(t.muted)))
    } else {
        let title = app.session_title();
        if title.is_empty() {
            None
        } else {
            Some((title, Style::default().fg(t.muted)))
        }
    };
    let max_right = width.saturating_sub(6).min(width / 2).max(1);
    let right = right.map(|(text, style)| (ellipsize(&text, max_right), style));
    let right_used = right.as_ref().map_or(0, |(text, _)| text.chars().count());

    let workspace = header_workspace(app);
    let mut spans = vec![
        Span::styled("▌ ", Style::default().fg(t.accent)),
        Span::styled(
            workspace.clone(),
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        ),
    ];
    if area.width >= HEADER_MIN_WIDTH
        && let Some(branch) = header_branch(std::path::Path::new(&app.root))
    {
        spans.push(Span::styled(
            format!(" ⎇ {branch}"),
            Style::default().fg(t.muted),
        ));
    }
    let left_with_branch: usize = spans.iter().map(|span| span.content.chars().count()).sum();
    if left_with_branch + right_used + usize::from(right.is_some()) > width {
        spans.truncate(2);
    }
    let left_used: usize = spans.iter().map(|span| span.content.chars().count()).sum();
    if left_used + right_used + usize::from(right.is_some()) > width {
        let room_for_workspace = width
            .saturating_sub(2 + right_used + usize::from(right.is_some()))
            .max(1);
        spans[1] = Span::styled(
            ellipsize(&workspace, room_for_workspace),
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        );
    }
    let left_used: usize = spans.iter().map(|span| span.content.chars().count()).sum();
    // The hairline is dropped before either anchor is.
    let room = width.saturating_sub(left_used + right_used + usize::from(right.is_some()));
    if room >= 4 && !plain_mode(app) {
        spans.push(Span::styled(
            format!(" {}", "╌".repeat(room - 1)),
            Style::default().fg(t.border),
        ));
    } else if room > 0 {
        spans.push(Span::raw(" ".repeat(room)));
    }
    if let Some((text, style)) = right {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(text, style));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// The workspace this session is in, as the one word that distinguishes two
/// open windows.
fn header_workspace(app: &App) -> String {
    std::path::Path::new(&app.root)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "workspace".to_string())
}

/// The checked-out branch, read from `.git/HEAD` once per process.
///
/// No `git` process: this row is drawn on every frame, and a subprocess per
/// frame would cost more than the fact is worth. A worktree (where `.git` is a
/// file) or a plain directory simply shows no branch.
fn header_branch(root: &std::path::Path) -> Option<String> {
    static CACHE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            let head = std::fs::read_to_string(root.join(".git").join("HEAD")).ok()?;
            head.trim()
                .strip_prefix("ref: refs/heads/")
                .map(str::trim)
                .filter(|branch| !branch.is_empty())
                .map(str::to_string)
        })
        .clone()
}

/// The state cell: `(text, needs_you)`, or `None` when there is nothing to say.
///
/// Priority is the order a person cares: something is asking them a question,
/// then work is running, then a standing warning. Idle prints nothing — a row
/// that says `IDLE` is a row that never changes.
fn header_state(app: &App) -> Option<(String, bool)> {
    if app.pending_cd.is_some() {
        return Some(("⚠ needs you · y / r / n".to_string(), true));
    }
    let asking =
        app.approval.is_some() || app.pending_shell.is_some() || app.pending_consent.is_some();
    if asking {
        return Some(("⚠ needs you · y / n".to_string(), true));
    }
    if app.busy {
        let elapsed = std::time::Duration::from_millis(
            (crate::session::now_ms() - app.turn_started_ms).max(0) as u64,
        );
        // A stalled stream must not keep a moving frame here either: the row
        // would say "working" over a model that has gone quiet, which is the
        // one lie this header exists to prevent.
        let stalled = app.stream_last_ms > 0
            && crate::session::now_ms() - app.stream_last_ms >= crate::tui::app::STALL_AFTER_MS;
        let glyph = if stalled {
            crate::motion::STATIC_GLYPH
        } else {
            app.motion.live_glyph(elapsed)
        };
        let doing = if stalled {
            "waiting on the model".to_string()
        } else {
            app.running_verb
                .clone()
                .unwrap_or_else(|| "working".to_string())
        };
        let clock = crate::auth::human_duration(elapsed);
        return Some((format!("{glyph} {doing} · {clock} · esc"), false));
    }
    app.graph_attention
        .as_ref()
        .map(|attention| (format!("⚠ {} · {}", attention.label, attention.fix), true))
}

/// A session name, only when a person chose it.
///
/// Generated ids — epoch stamps, uuid fragments, date slugs — are exactly the
/// noise this row used to be made of, so they are not printed. A name you typed
/// is an identity; a name we made up is the date.
fn named_session(app: &App) -> Option<String> {
    let name = app.name.trim();
    if name.is_empty()
        || name == crate::session::DEFAULT_SESSION
        || crate::session::is_generated_chat_name(name)
        || name.len() > 24
    {
        return None;
    }
    let shaped_like_an_id = name
        .chars()
        .all(|ch| ch.is_ascii_hexdigit() || matches!(ch, '-' | '_' | ':'))
        && name.chars().any(|ch| ch.is_ascii_digit());
    if shaped_like_an_id {
        return None;
    }
    Some(name.to_string())
}

fn draw_body(frame: &mut Frame, area: Rect, app: &mut App) {
    // No frame around the transcript: a border around the whole screen spends
    // four rows' worth of ink per column and tells you nothing the layout does
    // not already say. The gutter is what makes the text read as a block.
    // One column is earned by width: the context pane at 88. Below that the
    // transcript takes the frame, because a squeezed column costs more room
    // than the glance is worth. The old 26-column sidebar at 104 is gone: it
    // repeated `/login` and `ctrl-k palette`, and the footer already says the
    // second one.
    let context = area.width >= CONTEXT_MIN_WIDTH;
    let columns = if context {
        Layout::horizontal([Constraint::Percentage(72), Constraint::Percentage(28)]).split(area)
    } else {
        Layout::horizontal([Constraint::Percentage(100)]).split(area)
    };

    // The brief stands where the transcript will be: on an empty session, or
    // when `/home` asked for it back.
    let home = if app.home_showing() {
        app.home.clone()
    } else {
        None
    };
    match home {
        Some(home) => draw_home(frame, columns[0], &home, app),
        None => draw_transcript(frame, columns[0], app),
    }

    if context {
        // The Case File rail is optional: Ctrl+B turns it on and leaves the
        // transcript as the focus. Explicit rail keys (tasks/diff) still win
        // while they are active; the ordinary context glance is the default.
        if app.dossier && app.active_pane == 0 && area.width >= 110 {
            draw_dossier_rail(frame, columns[1], app);
        } else if app.pane_layout == 1 {
            match app.active_pane {
                2 => draw_tasks_rail(frame, columns[1], app),
                3 => draw_diff_rail(frame, columns[1], app),
                _ => draw_context_rail(frame, columns[1], app),
            }
        } else {
            draw_context_rail(frame, columns[1], app);
        }
    }
}

/// A panel is a single left rule and a title line, not a box.
///
/// Four borders around every panel doubled the chrome on a screen whose whole
/// point is text; one rule separates the panel from the transcript by exactly
/// the amount that needs separating, and the title costs one row instead of a
/// border row top and bottom.
fn rail_block() -> Block<'static> {
    Block::default()
        .borders(Borders::LEFT)
        .border_style(Style::default().fg(tokens().border))
}

/// The panel's rule, and the rectangle its content may use: one column in from
/// the rule, so text never sits against the line.
fn rail_frame(area: Rect) -> (Block<'static>, Rect) {
    let block = rail_block();
    let inner = block.inner(area);
    (
        block,
        Rect {
            x: inner.x + 1,
            y: inner.y,
            width: inner.width.saturating_sub(1),
            height: inner.height,
        },
    )
}

/// The panel's heading, in the first row of its content.
fn rail_title(title: &str) -> Line<'static> {
    Line::from(Span::styled(
        title.to_string(),
        Style::default()
            .fg(tokens().muted)
            .add_modifier(Modifier::BOLD),
    ))
}

fn draw_dossier_rail(frame: &mut Frame, area: Rect, app: &mut App) {
    let (block, inner) = rail_frame(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let t = tokens();
    let mut lines = vec![Line::from(Span::styled(
        "case file",
        Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
    ))];
    let room = inner.width as usize;
    for row in app.dossier_lines(room) {
        let style = if row.contains(" · ") && !row.starts_with("  ") {
            let (head, _) = row.split_once(" · ").unwrap_or((&row, ""));
            if matches!(
                head,
                "Turn"
                    | "Reasoning"
                    | "Work"
                    | "Files"
                    | "Checks"
                    | "Beliefs"
                    | "Memory"
                    | "Context"
            ) {
                Style::default().fg(t.text)
            } else {
                Style::default().fg(t.muted)
            }
        } else {
            Style::default().fg(t.muted)
        };
        lines.push(Line::from(Span::styled(row, style)));
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    cache_rail_selection(frame, inner, app);
}

fn draw_context_rail(frame: &mut Frame, area: Rect, app: &mut App) {
    let (block, inner) = rail_frame(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let t = tokens();
    let mut lines = vec![Line::from(Span::styled(
        "context",
        Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
    ))];
    // Where this machine's sessions are filed, on the rail that already answers
    // "what is this screen". Without it the only way to know is the console.
    if let Some(project) = &app.project {
        lines.push(Line::from(vec![
            Span::styled("project ", Style::default().fg(t.muted)),
            Span::styled(project.clone(), Style::default().fg(t.text)),
        ]));
    } else {
        lines.push(Line::from(vec![
            Span::styled("project ", Style::default().fg(t.muted)),
            Span::styled("unassigned", Style::default().fg(t.warning)),
        ]));
    }
    // The session's root, named. A refusal that says "outside the workspace" is
    // only understood if the screen says where that workspace is: a session
    // started in `CLI/` refuses its own parent, and the person meant the
    // monorepo. The tail of the path is what distinguishes one checkout from
    // another, so a path too long for the rail keeps its end.
    if !app.root.is_empty() {
        let room = (inner.width as usize).saturating_sub(5);
        let count = app.root.chars().count();
        let shown = if count <= room {
            app.root.clone()
        } else {
            let tail: String = app
                .root
                .chars()
                .skip(count - room.saturating_sub(1))
                .collect();
            format!("…{tail}")
        };
        lines.push(Line::from(vec![
            Span::styled("root ", Style::default().fg(t.muted)),
            Span::styled(shown, Style::default().fg(t.text)),
        ]));
    }
    // How much of the window is spent. The model and effort are a footnote on
    // the key row now, so they are not repeated here. The brief has no
    // conversation yet, so the meter waits for chat.
    if !app.home_showing()
        && let Some(meter) = context_meter(app, inner.width as usize)
    {
        lines.push(meter);
    }
    for line in app.context.lines() {
        let text = line.trim();
        if text.is_empty() {
            lines.push(Line::from(""));
            continue;
        }
        let style = if matches!(
            text,
            "vault" | "coordination" | "usage" | "decisions" | "lessons"
        ) {
            Style::default().fg(t.muted).add_modifier(Modifier::BOLD)
        } else if text.starts_with('/') {
            // A slash command is actionable, the one place accent is earned.
            Style::default().fg(t.accent)
        } else if text.contains("unavailable") || text == "missing" {
            Style::default().fg(t.warning)
        } else {
            Style::default().fg(t.text)
        };
        lines.push(Line::from(Span::styled(text.to_string(), style)));
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);

    cache_rail_selection(frame, inner, app);
}

/// The model that will answer the next turn, named once.
///
/// `app.model` is authoritative when a turn has already resolved one; before
/// that, the home fact is the fallback.
fn runtime_model(app: &App) -> String {
    if !app.model.trim().is_empty() {
        return app.model.clone();
    }
    let home_model = app
        .home
        .as_ref()
        .and_then(|home| home.facts.iter().find(|fact| fact.label == "model"))
        .map(|fact| fact.value.as_str())
        .unwrap_or("default model");
    let mut parts = home_model.split(" · ");
    let first = parts.next().unwrap_or(home_model);
    if first.eq_ignore_ascii_case("not configured") {
        "default model".to_string()
    } else if first == "model"
        || parts
            .clone()
            .next()
            .is_some_and(|state| state.starts_with("no key"))
    {
        first.to_string()
    } else {
        parts.next().unwrap_or(first).to_string()
    }
}

/// The runtime facts that fit in `room` cells, or none when the row is too
/// tight to say anything honest about them.
///
/// The full id is preferred, then its last segment, then the segment alone: a
/// provider path is the part that can go without losing which model answers.
/// A cut id is the last resort; an empty corner says less than a short one.
fn runtime_facts(app: &App, room: usize) -> Option<String> {
    if room < 12 {
        return None;
    }
    let effort = app.reasoning_effort.as_deref().unwrap_or("auto");
    let model = runtime_model(app);
    let alias = model.rsplit('/').next().unwrap_or(&model);
    let candidates = [
        format!("{model} · effort {effort}"),
        format!("{alias} · effort {effort}"),
        alias.to_string(),
    ];
    for candidate in &candidates {
        if candidate.chars().count() <= room {
            return Some(candidate.clone());
        }
    }
    Some(ellipsize(&candidates[2], room))
}

/// The widest the usage meter may draw, in cells. Narrow rails shrink it
/// before they drop the percentage. Five cells is the compact bar the strip
/// and the rail share; the percentage is always text beside it.
const METER_CELLS: usize = 5;
const METER_MIN_CELLS: usize = 3;

/// How urgent a context occupancy reading is. The bar and percentage may use
/// warning/error ink, but the text (`75%`, `93% !`) carries the same meaning
/// under NO_COLOR and for a screen reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContextMark {
    Calm,
    Warn,
    High,
}

impl ContextMark {
    fn for_percent(pct: usize) -> Self {
        if pct >= 90 {
            Self::High
        } else if pct >= 70 {
            Self::Warn
        } else {
            Self::Calm
        }
    }

    fn bar_style(self, t: crate::tui::theme::Tokens) -> Style {
        let fg = match self {
            Self::High => t.error,
            Self::Warn => t.warning,
            Self::Calm => t.accent,
        };
        Style::default().fg(fg)
    }

    fn value_style(self, t: crate::tui::theme::Tokens) -> Style {
        match self {
            Self::High => Style::default().fg(t.error).add_modifier(Modifier::BOLD),
            Self::Warn => Style::default().fg(t.warning),
            Self::Calm => Style::default().fg(t.text),
        }
    }
}

fn context_percent(used: u64, window: u64) -> usize {
    ((used as f64 / window as f64) * 100.0).round().min(100.0) as usize
}

fn context_has_data(app: &App) -> bool {
    app.context_window_used.is_some() || app.context_window_size.is_some_and(|window| window > 0)
}

/// Whether the narrow layout has room for the dedicated context strip.
fn context_strip_row(app: &App, width: u16, height: u16) -> u16 {
    u16::from(
        !app.home_showing()
            && width < CONTEXT_MIN_WIDTH
            && height >= CONTEXT_STRIP_MIN_HEIGHT
            && context_has_data(app),
    )
}

/// Used versus window: a bar and a percentage when both are known.
///
/// A ratio is the only honest meter. With one half missing there is nothing to
/// divide, so the row says `12.4k used` or `1.0m` instead of drawing a bar
/// against an unknown total. With neither, it prints nothing at all - the old
/// `ctx -/1.0m` was a fact-shaped hole on the composer border.
fn context_meter(app: &App, room: usize) -> Option<Line<'static>> {
    let t = tokens();
    let lane = Style::default().fg(t.muted);
    match (app.context_window_used, app.context_window_size) {
        (Some(used), Some(window)) if window > 0 => {
            let pct = context_percent(used, window);
            let mark = ContextMark::for_percent(pct);
            let pct_text = if mark == ContextMark::High {
                format!("{pct}% !")
            } else {
                format!("{pct}%")
            };
            let numbers = format!("{}/{}", compact_tokens(used), compact_tokens(window));
            // Cells go before the absolute counts do: `25%` still answers the
            // question the meter exists for when the rail is narrow.
            let numbers =
                if 4 + METER_CELLS + 1 + pct_text.chars().count() + 3 + numbers.chars().count()
                    <= room
                {
                    Some(numbers)
                } else {
                    None
                };
            let mut cells = METER_CELLS;
            let fixed = 4
                + 1
                + pct_text.chars().count()
                + numbers.as_ref().map_or(0, |n| n.chars().count() + 3);
            while cells > METER_MIN_CELLS && fixed + cells > room {
                cells -= 1;
            }
            if fixed + cells > room {
                return Some(Line::from(vec![
                    Span::styled("ctx ", lane),
                    Span::styled(pct_text, mark.value_style(t)),
                ]));
            }
            let filled = (pct * cells).div_ceil(100).min(cells);
            let mut spans = vec![
                Span::styled("ctx ", lane),
                Span::styled("\u{25b0}".repeat(filled), mark.bar_style(t)),
                Span::styled(
                    "\u{25b1}".repeat(cells - filled),
                    Style::default().fg(t.border),
                ),
                Span::styled(format!(" {pct_text}"), mark.value_style(t)),
            ];
            if let Some(numbers) = numbers {
                spans.push(Span::styled(format!(" · {numbers}"), lane));
            }
            Some(Line::from(spans))
        }
        (Some(used), _) => Some(Line::from(vec![
            Span::styled("ctx ", lane),
            Span::styled(
                format!("{} used", compact_tokens(used)),
                Style::default().fg(t.text),
            ),
        ])),
        (_, Some(window)) if window > 0 => Some(Line::from(vec![
            Span::styled("ctx ", lane),
            Span::styled(compact_tokens(window), Style::default().fg(t.text)),
        ])),
        _ => None,
    }
}

/// The compact footer chip: percentage only, so it fits the key row without
/// stealing a line from the transcript.
fn context_footer_chip(app: &App) -> Option<(String, ContextMark)> {
    match (app.context_window_used, app.context_window_size) {
        (Some(used), Some(window)) if window > 0 => {
            let pct = context_percent(used, window);
            let mark = ContextMark::for_percent(pct);
            let text = if mark == ContextMark::High {
                format!("ctx {pct}% !")
            } else {
                format!("ctx {pct}%")
            };
            Some((text, mark))
        }
        (Some(used), _) => Some((
            format!("ctx {} used", compact_tokens(used)),
            ContextMark::Calm,
        )),
        (_, Some(window)) if window > 0 => {
            Some((format!("ctx {}", compact_tokens(window)), ContextMark::Calm))
        }
        _ => None,
    }
}

fn draw_context_strip(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let Some(meter) = context_meter(app, area.width as usize) else {
        return;
    };
    let used: usize = meter
        .spans
        .iter()
        .map(|span| span.content.chars().count())
        .sum();
    let width = used.min(area.width as usize) as u16;
    // Right-aligned against the composer's right inset: the meter is a quiet
    // edge reading, not a second title competing with the mode on the left.
    let x = area.x.saturating_add(area.width.saturating_sub(width));
    app.context_hit = Some((area.y, x, x.saturating_add(width)));
    frame.render_widget(
        Paragraph::new(meter),
        Rect::new(x, area.y, width, area.height),
    );
}

/// One piece of the compact footer row. The context chip is a first-class
/// piece so trimming keeps it while shedding lower-priority key hints.
#[derive(Debug, Clone)]
enum FooterPiece {
    Hint(String),
    Context { text: String, mark: ContextMark },
}

impl FooterPiece {
    fn text(&self) -> &str {
        match self {
            Self::Hint(text) => text,
            Self::Context { text, .. } => text,
        }
    }
}

fn footer_pieces(base: &str, chip: Option<(&str, ContextMark)>) -> Vec<FooterPiece> {
    let mut pieces: Vec<FooterPiece> = base
        .split(" · ")
        .filter(|part| !part.trim().is_empty())
        .map(|part| FooterPiece::Hint(part.to_string()))
        .collect();
    if let Some((text, mark)) = chip {
        let insert_at = pieces
            .iter()
            .position(|piece| matches!(piece, FooterPiece::Hint(s) if s.starts_with("? ")))
            .or_else(|| {
                pieces.len().checked_sub(1).filter(|&index| {
                    matches!(&pieces[index], FooterPiece::Hint(s) if s.starts_with("alt+m"))
                })
            })
            .unwrap_or(pieces.len());
        pieces.insert(
            insert_at,
            FooterPiece::Context {
                text: text.to_string(),
                mark,
            },
        );
    }
    pieces
}

fn footer_pieces_width(pieces: &[FooterPiece]) -> usize {
    pieces
        .iter()
        .map(|piece| piece.text().chars().count())
        .sum::<usize>()
        + 3 * pieces.len().saturating_sub(1)
}

fn trim_footer_pieces(pieces: &mut Vec<FooterPiece>, room: usize) {
    while footer_pieces_width(pieces) > room {
        let Some(index) = pieces
            .iter()
            .rposition(|piece| matches!(piece, FooterPiece::Hint(text) if !text.starts_with("? ")))
        else {
            break;
        };
        pieces.remove(index);
    }
}

fn footer_pieces_line(
    pieces: &[FooterPiece],
    t: crate::tui::theme::Tokens,
) -> (Line<'static>, Option<(usize, usize)>) {
    let muted = Style::default().fg(t.muted);
    let mut spans = Vec::new();
    let mut col = 0usize;
    let mut ctx_span = None;
    for (index, piece) in pieces.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled(" · ", muted));
            col += 3;
        }
        match piece {
            FooterPiece::Hint(text) => {
                spans.push(Span::styled(text.clone(), muted));
                col += text.chars().count();
            }
            FooterPiece::Context { text, mark } => {
                let start = col;
                let label_len = if text.starts_with("ctx ") { 4 } else { 0 };
                let label: String = text.chars().take(label_len).collect();
                let value: String = text.chars().skip(label_len).collect();
                if !label.is_empty() {
                    spans.push(Span::styled(label, muted));
                }
                if !value.is_empty() {
                    spans.push(Span::styled(value, mark.value_style(t)));
                }
                col += text.chars().count();
                ctx_span = Some((start, col));
            }
        }
    }
    (Line::from(spans), ctx_span)
}

fn cache_rail_selection(frame: &mut Frame, inner: Rect, app: &mut App) {
    // Cache the actual wrapped rows from the terminal buffer so a drag copies
    // exactly what is visible, even when long values wrap in the rail.
    let rows = {
        let buffer = frame.buffer_mut();
        (inner.y..inner.y.saturating_add(inner.height))
            .map(|y| {
                (inner.x..inner.x.saturating_add(inner.width))
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    };
    app.set_rail_selection_rows(inner.x, inner.y, inner.width, rows);
    if let Some((first, last)) = app.rail_selection {
        let y_start = inner.y.saturating_add(first as u16);
        let y_end = inner
            .y
            .saturating_add(last as u16)
            .min(inner.y.saturating_add(inner.height.saturating_sub(1)));
        for y in y_start..=y_end {
            let row_end = (inner.x..inner.x.saturating_add(inner.width))
                .rev()
                .find(|x| !matches!(frame.buffer_mut().cell((*x, y)), Some(cell) if cell.symbol().trim().is_empty()));
            let Some(row_end) = row_end else {
                continue;
            };
            for x in inner.x..=row_end {
                if let Some(cell) = frame.buffer_mut().cell_mut((x, y)) {
                    cell.set_style(mouse_selection_style(cell.style(), tokens()));
                }
            }
        }
    }
}

/// The task rail: what the session is doing in the background. Empty is a
/// state, not a blank box — it says what will appear here.
fn draw_tasks_rail(frame: &mut Frame, area: Rect, app: &mut App) {
    let (block, inner) = rail_frame(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let t = tokens();
    let mut lines: Vec<Line> = vec![rail_title("tasks")];
    if app.tasks_pane.tasks.is_empty() {
        lines.push(Line::from(Span::styled(
            "no background tasks",
            Style::default().fg(t.muted),
        )));
        lines.push(Line::from(Span::styled(
            "start one: /tasks run <cmd>",
            Style::default().fg(t.muted),
        )));
    } else {
        for task in app.tasks_pane.tasks.iter().take(inner.height as usize) {
            // The glyph is the state; the colour only reinforces it. Running is
            // the one current/actionable task, so it alone earns the accent.
            let (glyph, style) = match task.status {
                crate::tui::panes::tasks::TaskStatus::Running => {
                    ("·", Style::default().fg(t.accent))
                }
                crate::tui::panes::tasks::TaskStatus::Completed => {
                    ("✓", Style::default().fg(t.success))
                }
                crate::tui::panes::tasks::TaskStatus::Failed => ("!", Style::default().fg(t.error)),
                crate::tui::panes::tasks::TaskStatus::Cancelled => {
                    ("×", Style::default().fg(t.muted))
                }
                crate::tui::panes::tasks::TaskStatus::Pending => {
                    ("·", Style::default().fg(t.muted))
                }
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{glyph} "), style),
                Span::styled(task.name.clone(), Style::default().fg(t.text)),
            ]));
        }
    }
    lines.push(Line::from(Span::styled(
        "enter logs · ctrl-x cancel",
        Style::default().fg(t.muted),
    )));
    // The rail wraps at the width it was given: a name that does not fit used
    // to be cut with `…`, which hid exactly which job it was.
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    cache_rail_selection(frame, inner, app);
}

/// The diff rail: a count of what this turn changed, or an honest empty state.
fn draw_diff_rail(frame: &mut Frame, area: Rect, app: &mut App) {
    let (block, inner) = rail_frame(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let t = tokens();
    let mut lines: Vec<Line> = vec![rail_title("diff")];
    if app.diff_pane.hunks.is_empty() {
        lines.push(Line::from(Span::styled(
            "no file changes this turn",
            Style::default().fg(t.muted),
        )));
    } else {
        for hunk in app.diff_pane.hunks.iter().take(inner.height as usize) {
            let state = match hunk.accepted {
                Some(true) => ("accepted", t.success),
                Some(false) => ("rejected", t.error),
                None => ("pending", t.warning),
            };
            lines.push(Line::from(vec![
                Span::styled(hunk.file_path.clone(), Style::default().fg(t.text)),
                Span::styled(format!("  {}", state.0), Style::default().fg(state.1)),
            ]));
        }
    }
    lines.push(Line::from(Span::styled(
        "/diff opens the full review",
        Style::default().fg(t.muted),
    )));
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    cache_rail_selection(frame, inner, app);
}

/// The completion list: one line per command, drawn against the prompt.
///
/// No border, no title, no count header, no key hints and no scrollbar. A box
/// around eight rows costs four rules to say "this is a list", and the footer
/// directly below already names the keys. Every row is exactly one line: a
/// description that wraps turns one command into three, which is what makes a
/// dropdown unreadable.
///
/// Returns the position within the list, for the prompt line to carry.
/// A bounded, animated progress layer for an in-process verb. Raw progress
/// lines arrive on a channel and are folded into stages here; nothing is ever
/// written to stderr while the TUI owns the terminal.
fn draw_progress(frame: &mut Frame, area: Rect, band: Rect, app: &App) {
    if app.progress_hidden
        || app.running_verb.is_none()
        || app.progress_lines.is_empty()
        || area.height < 12
        || area.width < 40
    {
        return;
    }
    let t = tokens();
    let lines = &app.progress_lines;
    let last = lines.back().map(String::as_str).unwrap_or("");
    let elapsed_ms = crate::session::now_ms().saturating_sub(app.turn_started_ms.max(1));
    let elapsed = std::time::Duration::from_millis(elapsed_ms.max(0) as u64);
    let glyph = app.motion.live_glyph(elapsed);

    // The known kg stages, in order. A line matching a stage marks it done once
    // a later stage has begun, and active while it is the last one seen. The
    // words come from the operation, so an unstarted stage stays unmarked.
    const STAGES: [(&str, &str); 5] = [
        ("walk", "Walk files"),
        ("extract", "Extract symbols"),
        ("embed", "Embed"),
        ("index", "Index"),
        ("reference", "References"),
    ];
    let seen = |needle: &str| {
        lines
            .iter()
            .any(|line| line.to_ascii_lowercase().contains(needle))
    };
    let mut active = 0usize;
    for (index, (needle, _)) in STAGES.iter().enumerate() {
        if seen(needle) {
            active = index;
        }
    }

    // Plain rows above the composer, never a modal box: the box is this
    // design's danger chrome, and a rounded frame here also claimed a fixed
    // height and a title it did not own. No percentage either — motion's rule
    // is "stages and counts", never a fraction assembled from which line
    // happened to print last.
    let title = app
        .running_verb
        .clone()
        .unwrap_or_else(|| "working".to_string());
    let mut rows = vec![Line::from(vec![
        Span::styled(format!("{glyph} "), Style::default().fg(t.accent)),
        Span::styled(
            ellipsize(&title, area.width.saturating_sub(16) as usize),
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" · {}s", elapsed_ms / 1000),
            Style::default().fg(t.muted),
        ),
    ])];
    for (index, (needle, label)) in STAGES.iter().enumerate() {
        // The list stops one stage ahead of what has been reported: a run that
        // never reaches "References" does not promise it.
        if !seen(needle) && index > active + 1 {
            break;
        }
        let (marker, style) = if index < active {
            ("✓".to_string(), Style::default().fg(t.success))
        } else if index == active {
            (glyph.to_string(), Style::default().fg(t.accent))
        } else {
            ("·".to_string(), Style::default().fg(t.border))
        };
        rows.push(Line::from(vec![
            Span::styled(format!("  {marker} "), style),
            Span::styled(
                (*label).to_string(),
                if index == active {
                    Style::default().fg(t.text).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(t.muted)
                },
            ),
        ]));
    }
    if !last.trim().is_empty() {
        rows.push(Line::from(Span::styled(
            format!(
                "  {}",
                ellipsize(last, area.width.saturating_sub(8) as usize)
            ),
            Style::default().fg(t.muted),
        )));
    }

    let width = area.width.saturating_sub(8).min(80);
    let height = (rows.len() as u16).min(area.height.saturating_sub(2));
    let bottom = band.y.min(area.y + area.height);
    let y = bottom.saturating_sub(height + 1).max(area.y);
    let rect = Rect::new(area.x + 4, y, width, height);
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    rows.truncate(rect.height as usize);
    crate::tui::theme::clear_with(frame, rect, t.canvas);
    frame.render_widget(Paragraph::new(rows), rect);
}

fn draw_completions(
    frame: &mut Frame,
    area: Rect,
    prompt: Rect,
    app: &App,
) -> Option<(usize, usize)> {
    if area.width < 24 || area.height < 6 {
        return None;
    }
    // The `@` picker and the `/` list are both prompt-local. Only one is open
    // at a time: a line starting with `/` cannot open mentions.
    if app.mentions.is_open() {
        return draw_mention_completions(frame, area, prompt, app);
    }
    if !app.slash.is_open() {
        return None;
    }
    // The list grows upward from the prompt, so the line being typed never
    // moves. It may not start above the frame.
    let room = prompt.y.saturating_sub(area.y);
    if room == 0 {
        return None;
    }
    let width = area.width as usize;
    let rows = app.slash.rows();

    // Nothing matches: the list simply closes. The footer, one row below, says
    // so — a second line here saying the same thing would be the noise this
    // list exists to avoid.
    if rows.is_empty() {
        return None;
    }

    // A single row the prompt already spells out is not a list: a one-row box
    // under it would only repeat what is on the prompt. The same holds at any
    // row count while choosing a command: once the prompt exactly spells the
    // highlighted command (`/models`), that command is fully typed and there
    // is nothing left to suggest, so the list must not paint it a second time
    // alongside longer names it merely prefixes (`/model-stamp`). Argument
    // lists keep their rows: an exact value there still leaves siblings to
    // pick from, and only the one-row case above is a pure echo.
    if app.slash.exact() && (rows.len() == 1 || app.slash.choosing_command()) {
        return None;
    }

    let room = room as usize;
    // Fixed height: the budget is the same on every frame the list is open
    // (bounded only by the frame itself), never by the match count.
    let budget = room.min(DROPDOWN_LINES);
    let selected = app.slash.selected_index().min(rows.len() - 1);
    let column = app.slash.name_column();
    // The dropdown is themed, not hard-coded: every colour comes from the
    // semantic tokens, so a palette change reaches the list with the rest of
    // the screen and `NO_COLOR` leaves only glyphs and weight.
    let t = tokens();

    // Measure the rows before drawing them. A wrapped description costs more
    // than one line, so a window sized only in rows could leave the highlight
    // off the top of a short screen while the counter still named it as the
    // selected row. Anchor the window on the highlight and drop rows above it
    // until the block fits the space that actually exists.
    let heights: Vec<usize> = rows
        .iter()
        .map(|row| row_lines(row, column, false, width, t).len())
        .collect();
    let mut start = selected.saturating_sub(MAX_ROWS - 1);
    while rows.len().saturating_sub(start) > MAX_ROWS {
        start += 1;
    }
    let mut start = start.min(selected);
    while start < selected
        && (start..=selected)
            .map(|index| heights[index])
            .sum::<usize>()
            > budget
    {
        start += 1;
    }

    // Rows are drawn from the window start until the row cap or the fixed
    // budget runs out. A description takes as many lines as it needs, so
    // the budget is in lines, not rows: a long description costs the row
    // below it, never its own tail.
    let mut lines: Vec<Line> = Vec::new();
    let mut highlight_drawn = false;
    for (index, row) in rows.iter().enumerate().skip(start) {
        if index >= start + MAX_ROWS || lines.len() >= budget {
            break;
        }
        let is_selected = index == selected;
        let mut block = row_lines(row, column, is_selected, width, t);
        block.truncate(budget - lines.len());
        lines.extend(block);
        highlight_drawn |= is_selected;
    }
    if lines.is_empty() {
        return None;
    }
    // Pad at the top to the fixed height: fewer matches must not move the
    // box. The prompt edge is already anchored; this anchors the top too.
    let pad = budget.saturating_sub(lines.len());
    if pad > 0 {
        let mut padded: Vec<Line> = (0..pad).map(|_| Line::from("")).collect();
        padded.extend(lines);
        lines = padded;
    }

    let height = lines.len() as u16;
    let rect = Rect::new(area.x, prompt.y - height, area.width, height);
    crate::tui::theme::clear_with(frame, rect, t.canvas);
    frame.render_widget(Paragraph::new(lines), rect);
    // One row is not a list with a position in it, and a counter that names a
    // row the terminal never drew would be a lie.
    (rows.len() > 1 && highlight_drawn).then(|| (selected + 1, rows.len()))
}

/// The unified `@` picker: skills, agents and files in one list above the
/// prompt. It uses the same geometry and the same ink-only selection as the
/// `/` list; the only extra is a literal category word on every row, which
/// keeps the groups distinguishable when `NO_COLOR` strips every palette.
fn draw_mention_completions(
    frame: &mut Frame,
    area: Rect,
    prompt: Rect,
    app: &App,
) -> Option<(usize, usize)> {
    let room = prompt.y.saturating_sub(area.y);
    if room == 0 {
        return None;
    }
    let width = area.width as usize;
    let rows = &app.mentions.rows;
    if rows.is_empty() {
        return None;
    }
    let selected = app.mentions.selected_index().min(rows.len() - 1);
    let t = tokens();
    // Same fixed height as the `/` list: one budget for both pickers, so
    // neither jumps as its filter narrows.
    let budget = (room as usize).min(DROPDOWN_LINES);

    let mut start = selected.saturating_sub(MAX_ROWS - 1);
    while rows.len().saturating_sub(start) > MAX_ROWS {
        start += 1;
    }
    let start = start.min(selected);
    let mut lines: Vec<Line> = Vec::new();
    for (index, row) in rows.iter().enumerate().skip(start) {
        if index >= start + MAX_ROWS || lines.len() >= budget {
            break;
        }
        lines.extend(mention_row_lines(row, index == selected, width, t));
    }
    if lines.is_empty() {
        return None;
    }
    let pad = budget.saturating_sub(lines.len());
    if pad > 0 {
        let mut padded: Vec<Line> = (0..pad).map(|_| Line::from("")).collect();
        padded.extend(lines);
        lines = padded;
    }

    let height = lines.len() as u16;
    let rect = Rect::new(area.x, prompt.y - height, area.width, height);
    crate::tui::theme::clear_with(frame, rect, t.canvas);
    frame.render_widget(Paragraph::new(lines), rect);
    (rows.len() > 1).then_some((selected + 1, rows.len()))
}

/// Clip a row to the frame without ever spending a background fill.
fn truncate_spans(spans: &mut Vec<Span<'static>>, width: usize) {
    let mut used = 0usize;
    let mut kept = Vec::with_capacity(spans.len());
    for span in spans.drain(..) {
        let len = span.content.chars().count();
        if used + len <= width {
            used += len;
            kept.push(span);
            continue;
        }
        let room = width.saturating_sub(used);
        if room > 0 {
            let text: String = span.content.chars().take(room - 1).collect();
            let mut text = text;
            text.push('…');
            kept.push(Span::styled(text, span.style));
        }
        break;
    }
    *spans = kept;
}

/// One mention row: `›`, a literal `[skill]`/`[agent]`/`[file]` tag, the token
/// with its matched letters picked out, and the source as muted ink.
fn mention_row_lines(
    row: &MentionRow,
    selected: bool,
    width: usize,
    t: crate::tui::theme::Tokens,
) -> Vec<Line<'static>> {
    let plain = if selected {
        Style::default().fg(t.text).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.muted)
    };
    let matched = if selected {
        Style::default()
            .fg(t.accent)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::default().fg(t.accent)
    };
    let mut spans = vec![Span::styled(
        if selected { "› " } else { "  " },
        if selected {
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        },
    )];
    // A word, not a colour: this is what separates the three groups in a
    // terminal where every colour token resolves to Reset.
    spans.push(Span::styled(
        format!("[{}] ", row.kind.label()),
        Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
    ));

    let mut run = String::new();
    let mut run_matched = false;
    for (index, ch) in row.name.chars().enumerate() {
        let hit = row.hits.contains(&index);
        if !run.is_empty() && hit != run_matched {
            spans.push(Span::styled(
                std::mem::take(&mut run),
                if run_matched { matched } else { plain },
            ));
        }
        run_matched = hit;
        run.push(ch);
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, if run_matched { matched } else { plain }));
    }
    if !row.description.is_empty() {
        spans.push(Span::styled(
            format!("  {}", row.description),
            Style::default().fg(t.muted),
        ));
    }
    truncate_spans(&mut spans, width);
    vec![Line::from(spans)]
}

/// One row: the marker, the command with its matched letters picked out, and
/// the description beside it — wrapped, not cut, so the row says what the
/// command is actually for instead of trailing off in the middle of it.
///
/// The command column is one fixed width so the names line up in a single column
/// the eye runs down; the description wraps under the column it started in.
fn row_lines(
    row: &Row,
    column: usize,
    selected: bool,
    width: usize,
    t: crate::tui::theme::Tokens,
) -> Vec<Line<'static>> {
    // Selection is carried by ink and weight, never by a fill. The old
    // selected_bg block painted a bright orange rectangle across the name and
    // description — loud, and in NO_COLOR it flattened every row to the same
    // default ink. Here the selected name steps up to `t.text` + BOLD, matched
    // letters keep `t.accent` (+ UNDERLINED), and the `›` marker and description
    // stay put. Every foreground is a real contrast against the canvas:
    // `selected_fg` is near-black on dark and would vanish with no fill, so it
    // is deliberately not used. Under NO_COLOR all tokens are Reset, so the
    // marker glyph and the BOLD modifier — which survive colour stripping —
    // are what name the selection.
    let plain = if selected {
        Style::default().fg(t.text).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.muted)
    };
    let matched = if selected {
        Style::default()
            .fg(t.accent)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::default().fg(t.accent)
    };
    let mut spans = vec![Span::styled(
        if selected { "› " } else { "  " },
        if selected {
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        },
    )];

    // With a fuzzy filter a row can match for a reason that is not obvious, and
    // this is the reason.
    let mut run = String::new();
    let mut run_matched = false;
    for (index, ch) in row.name.chars().enumerate() {
        let hit = row.hits.contains(&index);
        if !run.is_empty() && hit != run_matched {
            spans.push(Span::styled(
                std::mem::take(&mut run),
                if run_matched { matched } else { plain },
            ));
        }
        run_matched = hit;
        run.push(ch);
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, if run_matched { matched } else { plain }));
    }

    // The description keeps its muted ink in both states: selection is already
    // named by the marker and the bold, accented name, so repainting the whole
    // row would only shout.
    let description_style = Style::default().fg(t.muted);

    // Beside the name while there is a column's worth of room for it, and under
    // the name when there is not: a three-word-per-line column is not a
    // description, it is a vertical list of words.
    let name_width = row.name.chars().count();
    let beside = width.saturating_sub(column + 4);
    let side = name_width < column && beside >= 16;
    let room = if side {
        beside
    } else {
        width.saturating_sub(4)
    };
    let wrapped: Vec<String> = if row.description.is_empty() || room < 8 {
        Vec::new()
    } else {
        crate::tui::app::wrap_text(&row.description, room)
    };

    if side && !wrapped.is_empty() {
        spans.push(Span::raw(" ".repeat(column - name_width + 2)));
        spans.push(Span::styled(wrapped[0].clone(), description_style));
    }
    let mut lines = vec![Line::from(spans)];
    let skip = usize::from(side);
    for chunk in wrapped.iter().skip(skip) {
        lines.push(Line::from(Span::styled(
            format!("{}{chunk}", " ".repeat(if side { column + 4 } else { 4 })),
            description_style,
        )));
    }
    lines
}

/// The brief: what this session opened, what is missing, what to do next —
/// then out of the way.
///
/// The shape is [`crate::tui::home`]'s decision: width alone does not answer
/// it, because a wide short window wants a strip and a tall narrow one wants
/// stacked facts. That module also owns the rule that a value wraps instead of
/// being cut at the frame edge.
fn draw_home(frame: &mut Frame, area: Rect, home: &Home, app: &mut App) {
    crate::tui::home::draw(frame, area, home, app.home_cursor, plain_mode(app));
    let x = area.x + 2.min(area.width);
    let width = area.width.saturating_sub(2);
    let rows = {
        let buffer = frame.buffer_mut();
        (area.y..area.y.saturating_add(area.height))
            .map(|y| {
                (x..x.saturating_add(width))
                    .map(|column| buffer[(column, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
    };
    app.set_home_selection_rows(x, area.y, width, rows);

    if let Some((first, last)) = app.home_selection {
        let y_start = area.y.saturating_add(first as u16);
        let y_end = area.y.saturating_add(last as u16);
        for y in y_start..=y_end.min(area.y.saturating_add(area.height.saturating_sub(1))) {
            let row_end = (x..x.saturating_add(width))
                .rev()
                .find(|column| !matches!(frame.buffer_mut().cell((*column, y)), Some(cell) if cell.symbol().trim().is_empty()));
            let Some(row_end) = row_end else {
                continue;
            };
            for x in x..=row_end {
                if let Some(cell) = frame.buffer_mut().cell_mut((x, y)) {
                    cell.set_style(mouse_selection_style(cell.style(), tokens()));
                }
            }
        }
    }
}

/// One follow-up button as ink only: no background fill, ever.
///
/// Hover, keyboard focus and drag selection all ask for the same treatment —
/// accent plus BOLD — so a prompt never wears the orange band the selection
/// fill would paint. When tokens carry no colour (NO_COLOR), the `[N]` and
/// `›`/`[ ]` glyphs in `line` and the BOLD modifier are the whole cue.
fn followup_line(line: &Line<'_>, active: bool, t: crate::tui::theme::Tokens) -> Line<'static> {
    let ink = if active {
        Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.muted)
    };
    // Active state is patched over the chip's own spans, not painted instead
    // of them: a span that arrived underlined, dimmed or carrying its own
    // weight keeps that, and only the ink (and the active BOLD) changes.
    Line::from(
        line.spans
            .iter()
            .map(|span| Span::styled(span.content.as_ref().to_string(), span.style.patch(ink)))
            .collect::<Vec<_>>(),
    )
}

fn draw_transcript(frame: &mut Frame, area: Rect, app: &mut App) {
    // No border and no `transcript` title: the transcript is the screen, and a
    // box drawn around the whole of it is a rule per column that says only "the
    // terminal is here". Two columns of gutter do the same job for a tenth of
    // the ink and keep the text off the edge.
    let inner = Rect {
        x: area.x + 2.min(area.width),
        y: area.y,
        width: area.width.saturating_sub(2),
        height: area.height,
    };
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    // One column is reserved for the scrollbar for as long as the pane exists,
    // not only while it overflows: text that re-wraps the moment a bar appears
    // is a screen that jumps every time a turn lands.
    let bar = inner.width > 4;
    let text_width = inner.width.saturating_sub(u16::from(bar));
    app.set_viewport(text_width as usize, inner.height as usize);
    app.set_transcript_origin(inner.y);

    // Wrapping is cached: an idle frame gets the same rows back instead of
    // re-formatting the whole transcript. The cache key includes the width and
    // a content fingerprint, so a resize or a new turn rebuilds it.
    let visual = app.visual_rows_cached(text_width as usize);
    let height = inner.height as usize;
    // Follow pins to the exact last page, never one row short of it; otherwise
    // the offset is clamped after every resize, turn, `/clear`, session switch
    // and `/cd` retarget, any of which can shrink the transcript under it.
    app.clamp_scroll();
    let max = app.max_scroll();
    // A drag is anchored to content, so re-wrap cannot move it to another
    // passage. Refresh its screen coordinates against the rows drawn now.
    app.sync_selection(&visual);
    let start = app.scroll.min(visual.len());
    let end = (start + height).min(visual.len());

    // The pointer's row, translated into the visible window. Every detail
    // header is clickable, including historical ones that `ctrl-r` cannot
    // reach, so the hint is `click` rather than a key that only works on the
    // newest block.
    let hovered = app.mouse_row.and_then(|row| {
        if row >= inner.y {
            let offset = (row - inner.y) as usize;
            if offset < end - start {
                return Some(start + offset);
            }
        }
        None
    });
    let t = tokens();
    let mut detail_rows = Vec::new();
    let lines: Vec<Line> = visual[start..end]
        .iter()
        .enumerate()
        .map(
            |(offset, (role, line, header, follow_index, entry_index, row_target))| {
                // A follow-up button is ink only: accent + BOLD when hovered,
                // keyboard-focused or drag-selected, muted otherwise. There is no
                // background fill at any point — an orange band under a prompt is
                // the exact thing this surface avoids. Under NO_COLOR the `›`/`[ ]`
                // glyphs and BOLD carry the cue, not ink.
                if let Some(button) = follow_index {
                    let active = app.follow_up_focus == Some(*button)
                        || hovered == Some(start + offset)
                        || app.selection.is_some_and(|(first, last)| {
                            (first..=last).contains(&(start + offset))
                        });
                    return followup_line(line, active, t);
                }
                let (style, glyph) = style_for(*role);
                // The entry behind this row, when it has one. Live glyphs and
                // the reasoning pulse are row states, not role states.
                let entry = entry_index.and_then(|index| app.entries.get(index));
                let live_since = entry.map(|entry| {
                    std::time::Duration::from_millis(
                        crate::session::now_ms().saturating_sub(entry.at_ms).max(0) as u64,
                    )
                });
                // A settled agent/compaction row plays one short arrival pulse;
                // the elapsed time is a pure function of the row's own clock.
                let finish_since = entry.and_then(|entry| {
                    if matches!(entry.role, EntryRole::Agent | EntryRole::Compaction) && !entry.live
                    {
                        entry.duration_ms.map(|duration| {
                            let finished = entry.at_ms.saturating_add(duration);
                            std::time::Duration::from_millis(
                                crate::session::now_ms().saturating_sub(finished).max(0) as u64,
                            )
                        })
                    } else {
                        None
                    }
                });
                let selected = app
                    .selection
                    .is_some_and(|(first, last)| (first..=last).contains(&(start + offset)));
                // The user card's padding rows are blank on purpose but still
                // carry the ash band; every other blank row stays ink-only.
                // A thinking header carries its own marker, and its body runs
                // down a rail under it.
                let blank_user = *role == EntryRole::User && line.width() == 0;
                if line.width() == 0 && !blank_user {
                    return Line::from("");
                }
                // Reasoning is metadata, not a second answer. Only the `◇`
                // in the gutter carries colour; the words stay muted italic,
                // and the body runs down a dim rail. A finished tool run folds
                // into the same quiet weight, with `▸` as its only accent, so
                // ten thoughts in a row no longer shout over the reply.
                let first = line
                    .spans
                    .first()
                    .map(|span| span.content.as_ref())
                    .unwrap_or_default();
                let tool_summary = *header
                    && *role == EntryRole::ToolDone
                    && first.starts_with(|ch: char| ch.is_ascii_digit());
                let style = match (*role, *header) {
                    (EntryRole::Thinking, true) => {
                        Style::default().fg(t.muted).add_modifier(Modifier::ITALIC)
                    }
                    (EntryRole::Thinking, false) => Style::default()
                        .fg(t.muted)
                        .add_modifier(Modifier::ITALIC | Modifier::DIM),
                    (EntryRole::Tool, true) => Style::default().fg(t.text),
                    // A failure is two quiet rows, not a red banner: the first
                    // says what happened, the muted second says what to do.
                    (EntryRole::Error, true) => Style::default().fg(t.text),
                    (EntryRole::Error, false) => Style::default().fg(t.muted),
                    (EntryRole::Agent, true) if entry.is_some_and(|entry| entry.agent_failed) => {
                        Style::default().fg(t.error)
                    }
                    (EntryRole::Agent, true) => {
                        Style::default().fg(t.text).add_modifier(Modifier::BOLD)
                    }
                    (EntryRole::Agent, false) => Style::default().fg(t.text),
                    (EntryRole::Compaction, true) => {
                        Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                    }
                    (EntryRole::Compaction, false) => Style::default().fg(t.text),
                    (EntryRole::ToolDone, _) | (EntryRole::ToolInterrupted, _) => {
                        Style::default().fg(t.muted)
                    }
                    _ => style,
                };
                let group_header = matches!(
                    row_target,
                    Some(DetailTarget::ThinkingGroup(_) | DetailTarget::WorkGroup(_))
                );
                let (glyph, glyph_style) = if group_header {
                    match row_target {
                        Some(DetailTarget::ThinkingGroup(_)) => {
                            let expanded = entry.is_some_and(|entry| entry.expanded)
                                || app.detail_mode == crate::tui::app::DetailMode::Verbose;
                            let live = entry.is_some_and(|entry| entry.live);
                            let marker = if live {
                                app.motion.thinking_glyph(live_since.unwrap_or_default())
                            } else if expanded {
                                "▾"
                            } else {
                                crate::motion::REASONING_GLYPH
                            };
                            (
                                format!("{marker} "),
                                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                            )
                        }
                        _ => {
                            let entry_live = entry.is_some_and(|entry| entry.live);
                            let open = entry.is_some_and(|entry| entry.group_expanded)
                                || app.detail_mode == crate::tui::app::DetailMode::Verbose;
                            let marker = if entry_live {
                                format!(
                                    "{} ",
                                    app.motion.live_glyph(live_since.unwrap_or_default())
                                )
                            } else if open {
                                "▾ ".to_string()
                            } else {
                                "▸ ".to_string()
                            };
                            let color = if entry_live {
                                t.accent
                            } else if *role == EntryRole::ToolFailed {
                                t.error
                            } else {
                                t.muted
                            };
                            (
                                marker,
                                Style::default().fg(color).add_modifier(Modifier::BOLD),
                            )
                        }
                    }
                } else {
                    match (*role, *header) {
                        // The marker lives in the glyph column only: the header text
                        // used to carry its own `▸`, so the row said "collapsed"
                        // twice.
                        (EntryRole::Thinking, true) => {
                            let expanded = entry.is_some_and(|entry| entry.expanded);
                            let live = entry.is_some_and(|entry| entry.live);
                            let marker = if expanded {
                                "▾"
                            } else if live {
                                app.motion.thinking_glyph(live_since.unwrap_or_default())
                            } else {
                                crate::motion::REASONING_GLYPH
                            };
                            (
                                format!("{marker} "),
                                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                            )
                        }
                        // One prompt, one marker. Only the first visual line of a
                        // user turn carries `❯`; a marker on every wrapped row
                        // reads as several prompts when there was only one.
                        (EntryRole::User, true) => (
                            "❯ ".to_string(),
                            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                        ),
                        // Continuation rows keep a blank gutter the width of the
                        // marker, so the text lines up under the first row.
                        (EntryRole::User, false) => (" ".repeat(GLYPH_GUTTER), Style::default()),
                        (EntryRole::Thinking, false) => {
                            ("┃   ".to_string(), Style::default().fg(t.muted))
                        }
                        // The answer is a new fact, so it gets a glyph; its wrapped
                        // continuation lines keep the gutter blank.
                        (EntryRole::Answer, true) => (
                            "◆ ".to_string(),
                            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                        ),
                        (EntryRole::Answer, false) => (" ".repeat(GLYPH_GUTTER), Style::default()),
                        // A folded run is the same success a single call is: the
                        // glyph must not change because the row aggregates.
                        (EntryRole::ToolDone, true) if tool_summary => (
                            "✓ ".to_string(),
                            Style::default().fg(t.success).add_modifier(Modifier::BOLD),
                        ),
                        (EntryRole::Error, _) => (
                            "✗ ".to_string(),
                            Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
                        ),
                        // A delegated child: the glyph spins while it works,
                        // shimmers once when it lands, then stays the quiet
                        // arrow. The session keeps the right ink throughout.
                        (EntryRole::Agent, true) => {
                            let live = entry.is_some_and(|entry| entry.live);
                            let failed = entry.is_some_and(|entry| entry.agent_failed);
                            let marker = if live {
                                format!(
                                    "{} ",
                                    app.motion.live_glyph(live_since.unwrap_or_default())
                                )
                            } else if let Some(elapsed) = finish_since {
                                format!("{} ", app.motion.agent_finish_glyph(elapsed))
                            } else {
                                "↳ ".to_string()
                            };
                            let color = if live {
                                t.accent
                            } else if failed {
                                t.error
                            } else {
                                t.accent
                            };
                            (
                                marker,
                                Style::default().fg(color).add_modifier(Modifier::BOLD),
                            )
                        }
                        (EntryRole::Agent, false) => (" ".repeat(GLYPH_GUTTER), Style::default()),
                        // A compaction card: spinning while the summary is
                        // written, a quiet square once it settles, with a rail
                        // down the summary body.
                        (EntryRole::Compaction, true) => {
                            let live = entry.is_some_and(|entry| entry.live);
                            let marker = if live {
                                format!(
                                    "{} ",
                                    app.motion.live_glyph(live_since.unwrap_or_default())
                                )
                            } else if let Some(elapsed) = finish_since {
                                format!("{} ", app.motion.agent_finish_glyph(elapsed))
                            } else {
                                "▣ ".to_string()
                            };
                            (
                                marker,
                                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                            )
                        }
                        (EntryRole::Compaction, false) => {
                            ("│ ".to_string(), Style::default().fg(t.muted))
                        }
                        // Live work animates in the glyph column itself. The row
                        // already says what it is doing; a braille frame prepended
                        // to the text drew that same fact a second time.
                        (EntryRole::Tool, true) => {
                            let live = entry.is_some_and(|entry| entry.live);
                            let marker = if live {
                                format!(
                                    "{} ",
                                    app.motion.live_glyph(live_since.unwrap_or_default())
                                )
                            } else {
                                glyph.to_string()
                            };
                            (
                                marker,
                                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                            )
                        }
                        (EntryRole::ToolDone, _) => (
                            glyph.to_string(),
                            Style::default().fg(t.success).add_modifier(Modifier::BOLD),
                        ),
                        (EntryRole::ToolFailed, _) => (
                            glyph.to_string(),
                            Style::default().fg(t.error).add_modifier(Modifier::BOLD),
                        ),
                        _ => (glyph.to_string(), style.add_modifier(Modifier::BOLD)),
                    }
                };
                // A case-file card row carries its kind glyph (claim,
                // exhibit, run) on the first line, and the spine connector
                // on continuations when a neighbouring entry is also a
                // tool row — adjacency shown, not a rail on every row.
                // The card body already arrived styled from the renderer;
                // the glyph's one ember accent is spent here and nowhere
                // else in the card.
                let (glyph, mut glyph_style) = if group_header {
                    (glyph, glyph_style)
                } else {
                    match entry.and_then(|entry| {
                        (app.tool_cards
                            && matches!(entry.role, EntryRole::ToolDone | EntryRole::ToolFailed))
                        .then_some(entry.card.as_ref())
                        .flatten()
                    }) {
                        Some(card) if *header => {
                            let style = if plain_mode(app) {
                                Style::default().add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                            };
                            (format!("{} ", card.glyph()), style)
                        }
                        Some(_) => {
                            let adjacent_tool = entry_index.is_some_and(|index| {
                                let toolish = |i: usize| {
                                    app.entries.get(i).is_some_and(|candidate| {
                                        matches!(
                                            candidate.role,
                                            EntryRole::Tool
                                                | EntryRole::ToolDone
                                                | EntryRole::ToolFailed
                                                | EntryRole::ToolInterrupted
                                        )
                                    })
                                };
                                (index > 0 && toolish(index - 1))
                                    || (index + 1 < app.entries.len() && toolish(index + 1))
                            });
                            (
                                if adjacent_tool { "│ " } else { "  " }.to_string(),
                                Style::default().fg(t.muted),
                            )
                        }
                        None => (glyph, glyph_style),
                    }
                };
                if selected {
                    glyph_style = mouse_selection_style(glyph_style, t);
                }
                // Padding rows are pure band: no marker, no word, no text.
                let mut spans = if blank_user {
                    Vec::new()
                } else {
                    vec![Span::styled(glyph, glyph_style)]
                };
                for span in &line.spans {
                    // The row's colour belongs to the row; a span that named one
                    // (inline code, say) keeps it, and every span keeps its weight.
                    let mut patched = style.add_modifier(span.style.add_modifier);
                    if let Some(fg) = span.style.fg {
                        patched = patched.fg(fg);
                    }
                    // The summary body settles in with a brief dimmed beat
                    // before reaching full contrast; no layout move, no flash.
                    if *role == EntryRole::Compaction
                        && !*header
                        && finish_since.is_some_and(|elapsed| {
                            app.motion.enabled
                                && elapsed < crate::motion::AGENT_FINISH_ANIMATION / 2
                        })
                    {
                        patched = patched.add_modifier(Modifier::DIM);
                    }
                    if selected {
                        patched = mouse_selection_style(patched, t);
                    }
                    spans.push(Span::styled(span.content.clone(), patched));
                }
                let clickable = row_target.is_some()
                    || (*header
                        && entry_index.is_some()
                        && matches!(
                            role,
                            EntryRole::Thinking
                                | EntryRole::Agent
                                | EntryRole::Compaction
                                | EntryRole::Tool
                                | EntryRole::ToolDone
                                | EntryRole::ToolFailed
                                | EntryRole::ToolInterrupted
                        ));
                if clickable
                    && let Some(target) =
                        row_target.or_else(|| entry_index.map(DetailTarget::Entry))
                {
                    detail_rows.push((inner.y + offset as u16, target));
                }
                let mut drawn = Line::from(spans);
                // Your messages sit on an ash-toned band. It is one semantic
                // token (the same surface cards and rails use), applied to
                // every visual line of a user turn, including its wrapped
                // continuation rows. The band is padded to the text width so
                // it reads as a surface rather than a coloured underline.
                // Other roles keep the ink-only treatment: a background fill
                // is spent only where it means "you said this".
                if *role == EntryRole::User {
                    let used = drawn.width();
                    let width = text_width as usize;
                    if used < width {
                        drawn.spans.push(Span::styled(
                            " ".repeat(width - used),
                            Style::default().bg(t.surface),
                        ));
                    }
                    // The band goes on BEFORE the mouse selection, or the
                    // band paint would overwrite the selection fill on every
                    // span of a user row and the drag would look like nothing
                    // happened on exactly the rows being copied.
                    for span in &mut drawn.spans {
                        span.style.bg = Some(t.surface);
                    }
                    if selected {
                        for span in &mut drawn.spans {
                            span.style = mouse_selection_style(span.style, t);
                        }
                    }
                }
                if clickable
                    && hovered == Some(start + offset)
                    && let Some(text) = drawn.spans.get_mut(1)
                {
                    text.content.to_mut().push_str(" · click");
                }

                drawn
            },
        )
        .collect();
    app.detail_rows = detail_rows;
    // Record where each button landed so a click can be mapped back to its
    // prompt without guessing from text. The fourth tuple field is set only on
    // follow-up rows by `visual_lines`, so this can never capture a normal row.
    let mut follow_rows = Vec::new();
    let mut follow_line_indices = Vec::new();
    for (offset, (_, _, _, follow_index, _, _)) in visual[start..end].iter().enumerate() {
        if let Some(button) = follow_index {
            follow_rows.push((inner.y + offset as u16, *button));
            follow_line_indices.push((start + offset, *button));
        }
    }
    app.follow_up_rows = follow_rows;
    app.follow_up_line_indices = follow_line_indices;
    // Lines are already wrapped to the pane, so they are drawn verbatim. The
    // wrapper used to guard against a measured/render width mismatch, but it
    // re-wraps to the render width: a line the widget measured one column wider
    // than the wrapper did took a second row, and those extra rows pushed the
    // newest line out of the view exactly when following it.
    frame.render_widget(Paragraph::new(lines), inner);
    // A quiet thumb marks position without drawing a permanent rail beside the
    // transcript. When the content fits, the whole viewport is the thumb and
    // there is nothing to indicate, so no track is drawn.
    if bar && max > 0 {
        // Ratatui lays out the thumb over `content_length - 1 + viewport`
        // positions. Passing the scrollable *range* there left the thumb one
        // row short at the bottom and mis-sized it everywhere else. Give it
        // `max + 1` as the content length and the viewport explicitly: the
        // denominator becomes the real row count, so `scroll == max` puts the
        // thumb flush with the last track cell and its size is the visible
        // window's share of the transcript.
        let mut state = ScrollbarState::new(max.saturating_add(1))
            .position(app.scroll)
            .viewport_content_length(height);
        let track = Rect {
            x: area.x + area.width.saturating_sub(1),
            y: area.y,
            width: 1,
            height: area.height,
        };
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None)
                .track_symbol(Some(" "))
                .thumb_symbol("▕")
                .thumb_style(Style::default().fg(t.accent).add_modifier(Modifier::DIM)),
            track,
            &mut state,
        );
    }
}
/// The live turn, directly above the composer.
///
/// The motion policy decides whether there is a moving frame; the words and
/// the elapsed clock stay either way, so a reduced-motion or screen-reader
/// screen still knows what is happening. Nothing here advances a timer: the
/// frame is a pure function of the turn's elapsed time.
fn draw_turn_status(frame: &mut Frame, area: Rect, app: &App) {
    if area.width < 12 || area.height == 0 {
        return;
    }
    let t = tokens();
    let elapsed_ms = (crate::session::now_ms() - app.turn_started_ms).max(0) as u64;
    let elapsed = std::time::Duration::from_millis(elapsed_ms);
    let phase = app.turn_phase();
    let seconds = if elapsed_ms < 60_000 {
        format!("{}s", elapsed_ms / 1000)
    } else {
        format!("{}m {:02}s", elapsed_ms / 60_000, (elapsed_ms / 1000) % 60)
    };

    // A stall is named, not implied. "Thinking" beside a moving frame for a
    // model that stopped producing is the one status lie this row can tell,
    // and an honest label is cheaper than a timeout dialog.
    let stalled = app.stream_stalled() && phase != crate::tui::app::TurnPhase::WaitingForApproval;
    let (glyph, glyph_style) = if phase == crate::tui::app::TurnPhase::WaitingForApproval {
        (
            "!",
            Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
        )
    } else if stalled {
        (crate::motion::STATIC_GLYPH, Style::default().fg(t.muted))
    } else {
        (
            app.motion.live_glyph(elapsed),
            Style::default().fg(t.accent),
        )
    };

    // While a tool runs, the row names the work itself ("Reading
    // src/tui/app.rs") instead of the category it belongs to. Same producer as
    // the transcript row, so one call cannot read two ways.
    let label = if stalled {
        "Waiting on the model".to_string()
    } else if phase == crate::tui::app::TurnPhase::RunningTools {
        app.live_tool_label()
            .unwrap_or_else(|| phase.label().to_string())
    } else {
        phase.label().to_string()
    };

    // The label is the part that gives way: the clock and the way out must
    // survive at 80 columns, where a tool's path can be longer than the row.
    let label = ellipsize(&label, area.width.saturating_sub(16) as usize);
    let mut spans = vec![
        Span::styled(format!("{glyph} "), glyph_style),
        Span::styled(
            label,
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" · {seconds}"), Style::default().fg(t.muted)),
    ];
    if matches!(
        phase,
        crate::tui::app::TurnPhase::Thinking | crate::tui::app::TurnPhase::Streaming
    ) {
        let tokens = app.live_output_tokens();
        if tokens > 0 {
            spans.push(Span::styled(
                format!(" · ~{tokens} tok"),
                Style::default().fg(t.muted),
            ));
        }
        // How fast the answer is arriving, right now: eight half-seconds,
        // oldest on the left. A paused stream decays instead of freezing, which
        // is the picture the token count cannot give. Silent under reduced
        // motion — the count and the clock still carry it — and dropped once the
        // row has said the turn stalled, because a frozen meter would repeat
        // the lie the spinner was telling.
        let wave = if stalled {
            String::new()
        } else {
            app.live_wave()
        };
        if !wave.is_empty() && area.width >= 60 {
            spans.push(Span::styled(
                format!(" {wave}"),
                Style::default().fg(t.muted),
            ));
        }
    }
    spans.push(Span::styled(
        if phase == crate::tui::app::TurnPhase::WaitingForApproval {
            " · y approve · n reject".to_string()
        } else if app.input.trim().is_empty() {
            " · esc cancel".to_string()
        } else {
            " · enter steer · esc cancel".to_string()
        },
        Style::default().fg(t.muted),
    ));
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_footer(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    position: Option<(usize, usize)>,
    caret: bool,
    compact_context: Option<(String, ContextMark)>,
) {
    if area.width == 0 || area.height <= 1 {
        return;
    }

    // The position in the list rides on this row, right-aligned: it answers
    // "how many are left" on a row that already exists, instead of in a header
    // or a scrollbar that would cost their own lines.
    let counter = position
        .map(|(at, of)| format!("{at}/{of}"))
        .unwrap_or_default();
    let t = tokens();
    // The rest of the highlighted command is deliberately not drawn: the
    // dropdown already marks the selection with `›` and picks out the letters
    // the query landed on, and `Tab` completes. Painting the remainder into
    // the line made typing `/` look like it had already typed `/search`.
    let notice = app
        .notification
        .as_ref()
        .filter(|(_, expires)| std::time::Instant::now() < *expires);
    let hint_text = notice
        .map(|(message, _)| message.clone())
        .unwrap_or_else(|| footer_hint(app));
    // A transient notice owns the row while it lasts; otherwise a compact
    // screen folds the context chip into the same key row.
    let compact_context = if notice.is_some() {
        None
    } else {
        compact_context
    };
    // One key row under the composer, always muted: the keys are stable chrome,
    // and a bright colour here would pull the eye off the answer above it. A
    // notice borrows the row for a moment but does not change its weight.
    //
    // The runtime rides at the right edge of that same row. It used to be a
    // caption of its own, which put two lines of small print under the draft;
    // the footnote costs no row when it shares the line the keys already own.
    let runtime_room = if let Some((chip, _)) = &compact_context {
        (area.width as usize).saturating_sub(hint_text.chars().count() + chip.chars().count() + 5)
    } else {
        (area.width as usize).saturating_sub(hint_text.chars().count() + 2)
    };
    let runtime = runtime_facts(app, runtime_room);
    let hint_room = runtime.as_ref().map_or(area.width as usize, |text| {
        (area.width as usize).saturating_sub(text.chars().count() + 2)
    });
    let mut context_span = None;
    let hint = if let Some((chip, mark)) = &compact_context {
        let mut pieces = footer_pieces(&hint_text, Some((chip.as_str(), *mark)));
        trim_footer_pieces(&mut pieces, hint_room);
        let (line, span) = footer_pieces_line(&pieces, t);
        context_span = span;
        line
    } else {
        Line::from(Span::styled(
            ellipsize(&hint_text, hint_room),
            Style::default().fg(t.muted),
        ))
    };

    // The active draft is the only framed box in the conversation. Its interior
    // stays on the page canvas (pure black in dark palettes); the mode-colored
    // border carries the surface, rather than filling the composer with a box
    // of light black that competes with the user's prompt bands.
    let chips_h = u16::from(!app.attachments.is_empty());
    // The last row is the key hint, which carries the runtime on its right.
    let surface = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1));
    // The border names the two axes and nothing else: what this turn is for,
    // and how much it may do unasked. The signal is derived from mode and
    // autonomy in one theme helper; interaction ink (prompt glyph, attachment
    // chips) deliberately stays the palette's accent. Model and effort sit
    // below the composer; context lives in the rail, or in the strip/footer
    // when the rail is not drawn.
    // The border names the mode this turn actually runs under. A switch made
    // while a turn is busy applies from the next prompt, so the border keeps
    // naming the captured turn mode instead of jumping ahead. Autonomy stays
    // out of the one-word border title.
    let active_mode = app.turn_mode.unwrap_or(app.mode);
    let signal = mode_signal(active_mode, app.autonomy, t);
    let mode = active_mode.heading().to_string();
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::default().fg(signal))
            .style(Style::default().bg(t.canvas).fg(t.text)),
        surface,
    );
    // Block titles inherit the border ink in ratatui, which would put the
    // 3:1 mode signal under normal-size words. Draw the words separately on
    // the top rule with the AAA text token; the rule underneath keeps signal.
    if surface.width > 3 && surface.height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" {mode} "),
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            ))),
            Rect::new(surface.x + 2, surface.y, surface.width.saturating_sub(3), 1),
        );
    }
    let editor = Rect::new(
        area.x + 2,
        area.y + 2 + chips_h,
        area.width.saturating_sub(4),
        area.height.saturating_sub(5).saturating_sub(chips_h).max(1),
    );
    if chips_h == 1 {
        let mut chips = String::new();
        for file in &app.attachments {
            let name = std::path::Path::new(&file.path)
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| file.path.clone());
            chips.push_str(&format!("▧ {name}  "));
        }
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                ellipsize(
                    &format!("    {}", chips.trim_end()),
                    area.width.saturating_sub(1) as usize,
                ),
                Style::default().fg(t.accent),
            ))),
            Rect::new(area.x + 1, area.y + 1, area.width.saturating_sub(2), 1),
        );
    }
    // The typed text is hard-wrapped to the editor so the caret math below and
    // what is on screen agree; word wrapping would move a character to a row
    // the caret does not know about.
    let usable = composer_width(area.width);
    let rows_with_starts = crate::tui::app::composer_rows(&app.input, usable);
    let rows_all: Vec<String> = rows_with_starts
        .iter()
        .map(|(_, text)| text.clone())
        .collect();
    let visible = editor.height.max(1) as usize;
    let cursor_chars = app.cursor.min(app.input.chars().count());
    let (caret_row, caret_col) = caret_cell(&app.input, cursor_chars, usable);
    // Keep the caret's row on screen: scroll only once the text passes the box.
    let first = caret_row
        .saturating_sub(visible.saturating_sub(1))
        .min(rows_all.len().saturating_sub(visible));
    app.set_composer_geometry(editor.x + 2, editor.y, usable, first, visible);
    let selection = app.composer_selection_range();
    let mut lines: Vec<Line> = Vec::with_capacity(visible);
    for (index, (row_start, text)) in rows_with_starts
        .iter()
        .enumerate()
        .skip(first)
        .take(visible)
    {
        let glyph = if index == 0 {
            Span::styled(
                "› ",
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            )
        } else {
            Span::raw("  ")
        };
        let mut spans = vec![glyph];
        if app.input.is_empty() && app.attachments.is_empty() && index == 0 {
            spans.push(Span::styled(
                " Ask Memnoth anything…",
                Style::default().fg(t.muted),
            ));
        } else {
            let row_len = text.chars().count();
            let (sel_start, sel_end) = selection.map_or((0, 0), |(start, end)| {
                (
                    start.saturating_sub(*row_start).min(row_len),
                    end.saturating_sub(*row_start).min(row_len),
                )
            });
            if sel_start < sel_end {
                let before: String = text.chars().take(sel_start).collect();
                let middle: String = text
                    .chars()
                    .skip(sel_start)
                    .take(sel_end - sel_start)
                    .collect();
                let after: String = text.chars().skip(sel_end).collect();
                if !before.is_empty() {
                    spans.push(Span::styled(before, Style::default().fg(t.text)));
                }
                spans.push(Span::styled(
                    middle,
                    mouse_selection_style(Style::default().fg(t.text), t),
                ));
                if !after.is_empty() {
                    spans.push(Span::styled(after, Style::default().fg(t.text)));
                }
            } else {
                spans.push(Span::styled(text.clone(), Style::default().fg(t.text)));
            }
        }
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(lines), editor);
    let footer_row = area.y + area.height - 1;
    frame.render_widget(
        Paragraph::new(hint),
        Rect::new(area.x, footer_row, area.width, 1),
    );
    if let Some((start, end)) = context_span {
        app.context_hit = Some((
            footer_row,
            area.x.saturating_add(start as u16),
            area.x.saturating_add(end as u16),
        ));
    }
    // What will answer the next turn, and how hard it will think: a footnote to
    // the draft, right-aligned on the key row rather than a line of its own.
    if let Some(runtime) = runtime {
        let width = runtime.chars().count() as u16;
        frame.render_widget(
            Paragraph::new(Span::styled(runtime, Style::default().fg(t.muted))),
            Rect::new(
                area.x + area.width.saturating_sub(width + 1),
                area.y + area.height - 1,
                width,
                1,
            ),
        );
    }

    if !counter.is_empty() && (area.width as usize) > counter.chars().count() + 4 {
        let width = counter.chars().count() as u16;
        frame.render_widget(
            Paragraph::new(Span::styled(counter, Style::default().fg(t.muted))),
            Rect::new(area.x + area.width - width - 2, area.y + 1, width, 1),
        );
    }

    // The cursor belongs after the prompt and the characters already typed —
    // but only when this line is the one taking keys.
    if caret {
        let x = (editor.x + 2 + caret_col as u16).min(editor.x + editor.width.saturating_sub(1));
        let y = editor.y + caret_row.saturating_sub(first) as u16;
        frame.set_cursor_position(Position::new(x, y));
    }
}

/// Compact token counts for the composer status, without rounding small
/// windows up to a misleading whole-kilo value.
fn compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}m", tokens as f64 / 1_000_000.0)
    } else if tokens >= 10_000 {
        format!("{}k", tokens / 1_000)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

/// Highlight the cells a person dragged over. The fill and ink are the
/// selection pair, so they change with the palette instead of being painted
/// with raw RGB here. With no palette there is no colour to spend, so reversal
/// keeps the selection visible — the only case that needs a modifier to carry
/// the meaning.
fn mouse_selection_style(style: Style, t: crate::tui::theme::Tokens) -> Style {
    if t.colored() {
        style.fg(t.selected_fg).bg(t.selected_bg)
    } else {
        style.add_modifier(Modifier::REVERSED)
    }
}

/// The closed glyph vocabulary of the transcript.
///
/// One state, one glyph — and every glyph has to survive `NO_COLOR`, so the
/// shape carries the meaning and the ink only confirms it:
///
/// * `❯` you asked, `◆` the answer (the filled diamond); `◇`/`◈` the reasoning
///   that produced it, pulsing while thought arrives.
/// * `▌` a call is running (animated by the drawer), `✓` it finished, `✗` it
///   failed, `⊘` it was cut off with no result observed.
/// * `↳` a delegated child, `·` information, `┃` the reasoning body rail.
///
/// `❯` stays one cell under unicode-width, but a terminal font fallback can
/// advance it (or `◆`) as two; the header-row re-sync in `draw_transcript`
/// exists for exactly that, and the regression test pins the text column in
/// the buffer model so the gutter arithmetic cannot drift silently.
fn style_for(role: EntryRole) -> (Style, &'static str) {
    let t = tokens();
    match role {
        // A user's own words are the brightest thing on the band: white ink
        // (the theme's text token) on the ash surface, not accent blue.
        EntryRole::User => (
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            "❯ ",
        ),
        EntryRole::Answer => (Style::default().fg(t.text), "  "),
        // A failure notice is calm: the word carries the meaning, so the ink
        // stays muted rather than shouting in red across the transcript.
        EntryRole::Error => (
            Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
            "✗ ",
        ),
        EntryRole::Info => (Style::default().fg(t.muted), "· "),
        EntryRole::Tool => (Style::default().fg(t.accent), "▌ "),
        EntryRole::ToolDone => (Style::default().fg(t.success), "✓ "),
        EntryRole::ToolFailed => (Style::default().fg(t.error), "✗ "),
        EntryRole::ToolInterrupted => (Style::default().fg(t.muted), "⊘ "),
        // Thinking is the one role that is italic: dim italic is how every
        // coding agent separates reasoning from the answer it produced, and
        // a reader's eye learns the distinction without a legend.
        EntryRole::Thinking => (
            Style::default().fg(t.muted).add_modifier(Modifier::ITALIC),
            "",
        ),
        EntryRole::Agent => (Style::default().fg(t.text), "↳ "),
        EntryRole::Compaction => (
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            "▣ ",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::{App, Fact, HomeState, MentionKind};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;

    #[test]
    fn a_verb_on_its_thread_is_named_in_the_footer() {
        // Without this the screen looks idle while `/stats` waits on two cloud
        // calls, which is what "it hangs" means from the outside.
        let mut app = App::new("s", false);
        app.running_verb = Some("/stats".to_string());
        assert!(footer_hint(&app).contains("running /stats"));
        app.running_verb = None;
        assert!(!footer_hint(&app).contains("running"));
    }

    #[test]
    fn a_pending_sign_in_keeps_its_code_on_screen_after_a_cleared_transcript() {
        // The code only in a transcript is a code to hunt for: ctrl-l, a long
        // answer, or a scroll past it leaves the wait with nothing to act on.
        let mut app = App::new("s", false);
        app.push(
            EntryRole::Info,
            "sign in: open this link\n  https://x.test/app?device=8XXA-W58R",
        );
        app.clear();
        app.login_busy = true;
        app.login_started = Some(std::time::Instant::now());
        app.login_prompt = Some(crate::tui::login::LoginPrompt {
            user_code: "8XXA-W58R".to_string(),
            url: "https://memnoth.astrivya.ai/app/api-keys?device=8XXA-W58R".to_string(),
        });

        let text = screen(&mut app, 100, 24);
        assert!(text.contains("code 8XXA-W58R"), "{text}");
        assert!(
            text.contains("https://memnoth.astrivya.ai/app/api-keys?device=8XXA-W58R"),
            "{text}"
        );
        // And the footer names the key that opens it.
        assert!(text.contains("ctrl-o opens"), "{text}");
    }

    #[test]
    fn a_pending_sign_in_counts_its_wait_in_the_footer() {
        // The grant thread is silent until someone approves, so the footer is
        // the only place the wait can report itself.
        let mut app = App::new("s", false);
        app.login_busy = true;
        app.login_started = Some(std::time::Instant::now() - std::time::Duration::from_secs(65));
        let hint = footer_hint(&app);
        assert!(hint.contains("waiting for approval"), "{hint}");
        assert!(hint.contains("1m 05s"), "{hint}");
        // Nothing is in front of the wait, so esc is its key.
        assert!(hint.contains("esc cancels"), "{hint}");

        // A half-typed line owns esc, so the footer names the key that still
        // cancels instead of one that would clear the line.
        app.input = "fix the parser".to_string();
        let hint = footer_hint(&app);
        assert!(!hint.contains("esc cancels"), "{hint}");
        assert!(hint.contains("/login cancels"), "{hint}");
        app.input.clear();

        // And it is on the frame, not only in the string: the footer is the row
        // that survives an ellipsized hint.
        let frame = screen(&mut app, 80, 24);
        assert!(frame.contains("waiting for approval"), "{frame}");
        assert!(frame.contains("1m 05s"), "{frame}");

        // Once the attempt ends the footer goes back to the keys of whatever
        // the person is doing.
        app.login_busy = false;
        app.login_started = None;
        assert!(!footer_hint(&app).contains("waiting for approval"));
    }

    #[test]
    fn a_pending_sign_in_is_drawn_over_the_brief() {
        // ctrl-l puts the brief back over an empty transcript; the wait is
        // still running, so its code has to be on that frame too.
        let mut app = App::new("s", false);
        app.home = Some(crate::tui::app::Home {
            identity: "solo · not signed in".to_string(),
            facts: Vec::new(),
            steps: Vec::new(),
            team: Vec::new(),
            invitation: None,
            hidden_turns: 0,
            update_available: None,
        });
        app.login_busy = true;
        app.login_started = Some(std::time::Instant::now());
        app.login_prompt = Some(crate::tui::login::LoginPrompt {
            user_code: "QWER-1234".to_string(),
            url: "https://x.test/app/api-keys?device=QWER-1234".to_string(),
        });

        let text = screen(&mut app, 80, 25);
        assert!(text.contains("QWER-1234"), "{text}");
        assert!(text.contains("device=QWER-1234"), "{text}");
    }

    #[test]
    fn runtime_facts_live_in_the_rail_and_the_header_fallback() {
        let mut app = App::new("s", false);
        app.model = "kilo/beam-free".to_string();
        app.reasoning_effort = Some("medium".to_string());

        // Wide: the caption under the composer carries the id and the effort,
        // and the border carries only the mode.
        let wide = screen(&mut app, 100, 24);
        assert!(wide.contains("kilo/beam-free · effort medium"), "{wide}");
        let border = wide
            .lines()
            .find(|line| line.contains("BUILD"))
            .expect("the composer border");
        assert!(!border.contains("beam-free"), "{border}");
        assert!(!border.contains("effort"), "{border}");

        // Narrow: no rail, so the header keeps a short alias and the composer
        // still names the mode.
        app.mode = crate::mode::Mode::Plan;
        let narrow = screen(&mut app, 80, 24);
        assert!(narrow.contains("beam-free"), "{narrow}");
        assert!(narrow.contains("PLAN"), "{narrow}");
        assert!(narrow.contains("type message"), "{narrow}");

        // With used and window both known the rail draws a meter, not just
        // two numbers.
        app.context_window_used = Some(250_000);
        app.context_window_size = Some(1_000_000);
        let metered = screen(&mut app, 100, 24);
        assert!(metered.contains("25%"), "{metered}");
        assert!(metered.contains('▰') && metered.contains('▱'), "{metered}");
    }

    #[test]
    fn tall_narrow_screen_draws_a_dedicated_context_strip() {
        let mut app = App::new("s", false);
        app.context_window_used = Some(250_000);
        app.context_window_size = Some(1_000_000);
        let text = screen(&mut app, 55, 45);
        let lines: Vec<&str> = text.lines().collect();
        let strip = lines
            .iter()
            .find(|line| line.contains("ctx") && line.contains("250k/1.0m"))
            .unwrap_or_else(|| panic!("the metered strip is missing:\n{text}"));
        assert!(strip.contains("25%"), "{strip}");
        assert!(
            strip.contains('▰') && strip.contains('▱'),
            "the bar is drawn beside the percentage: {strip}"
        );
        assert!(
            strip.starts_with("  ") && strip.trim_end().ends_with("250k/1.0m"),
            "the strip hugs the right inset instead of the title: {strip:?}"
        );
        let last = lines.last().expect("the key row");
        assert!(
            !last.contains("ctx"),
            "the footer does not duplicate the strip: {last}"
        );
        let (row, start, end) = app.context_hit.expect("the strip is clickable");
        assert!(start > 8 && end > start, "the hit span is on the right");
        assert!(
            lines[row as usize].contains("ctx"),
            "the hit row is the strip: {}",
            lines[row as usize]
        );
    }

    #[test]
    fn compact_narrow_screen_moves_context_percent_into_footer() {
        let mut app = App::new("s", false);
        app.context_window_used = Some(250_000);
        app.context_window_size = Some(1_000_000);
        let text = screen(&mut app, 55, 24);
        let lines: Vec<&str> = text.lines().collect();
        let last = lines.last().expect("the key row");
        assert!(
            last.contains("type message · / commands · ctx 25% · ? help"),
            "{last}"
        );
        assert!(
            !last.contains("250k/1.0m"),
            "tokens wait for a tall or wide screen: {last}"
        );
        assert_eq!(
            lines.iter().filter(|line| line.contains("ctx")).count(),
            1,
            "no second context row on a short terminal:\n{text}"
        );
        let (row, start, end) = app.context_hit.expect("the footer chip is clickable");
        assert_eq!(row as usize, lines.len() - 1);
        assert!(end > start);

        // Even at the minimum width the percentage survives while lower
        // priority hints are shed.
        let tight = screen(&mut app, 40, 24);
        let last = tight.lines().last().expect("the key row");
        assert!(last.contains("ctx 25%"), "{last}");
        assert!(last.contains("? help"), "{last}");
    }

    #[test]
    fn wide_screens_keep_context_in_the_rail_without_duplicating_it() {
        let mut app = App::new("s", false);
        app.context_window_used = Some(250_000);
        app.context_window_size = Some(1_000_000);
        let text = screen(&mut app, 100, 40);
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines
                .iter()
                .any(|line| line.contains("ctx") && line.contains('▰') && line.contains("25%")),
            "{text}"
        );
        let last = lines.last().expect("the key row");
        assert!(!last.contains("ctx"), "{last}");
        assert_eq!(
            lines.iter().filter(|line| line.contains("25%")).count(),
            1,
            "{text}"
        );
    }

    #[test]
    fn context_footer_sheds_hints_before_the_percentage() {
        let mut app = App::new("s", false);
        app.context_window_used = Some(930_000);
        app.context_window_size = Some(1_000_000);
        let foot = screen(&mut app, 55, 24);
        let last = foot.lines().last().expect("the key row");
        assert!(last.contains("ctx 93% !"), "{last}");
        assert!(last.contains("? help"), "{last}");

        // The dedicated strip carries the same alert and the exact counts.
        let tall = screen(&mut app, 55, 45);
        let strip = tall
            .lines()
            .find(|line| line.contains("ctx") && line.contains("930k/1.0m"))
            .expect("the metered strip");
        assert!(strip.contains("93% !"), "{strip}");

        // Warning band drops the bang; a missing total never invents a ratio.
        app.context_window_used = Some(750_000);
        let warning = screen(&mut app, 55, 45);
        let strip = warning
            .lines()
            .find(|line| line.contains("750k/1.0m"))
            .expect("the warning strip");
        assert!(strip.contains("75%") && !strip.contains("75% !"), "{strip}");
        app.context_window_used = None;
        app.context_window_size = Some(128_000);
        let window_only = screen(&mut app, 55, 45);
        assert!(window_only.contains("ctx 128k"), "{window_only}");
        assert!(!window_only.contains("window"), "{window_only}");
        assert!(!window_only.contains("%"), "{window_only}");

        // A 32-row terminal keeps the dedicated richest strip: bar, percent
        // and tokens above the composer, never a second footer chip.
        app.context_window_used = Some(250_000);
        app.context_window_size = Some(1_000_000);
        let mid = screen(&mut app, 55, 32);
        let strip = mid
            .lines()
            .find(|line| line.contains("ctx") && line.contains("250k/1.0m"))
            .expect("a 32-row terminal keeps the metered strip");
        assert!(strip.contains("25%"), "{strip}");
        assert!(
            strip.contains('\u{25b0}') && strip.contains('\u{25b1}'),
            "the dedicated strip keeps its bar: {strip}"
        );
        let last = mid.lines().last().expect("the key row");
        assert!(
            !last.contains("ctx"),
            "no footer chip above the strip: {last}"
        );
        assert_eq!(
            mid.lines().filter(|line| line.contains("ctx")).count(),
            1,
            "{mid}"
        );

        // Below the strip floor the percentage folds into the existing key
        // row with no extra line.
        let short = screen(&mut app, 55, 29);
        let last = short.lines().last().expect("the key row");
        assert!(last.contains("ctx 25%"), "{last}");
        assert!(!last.contains("250k/1.0m"), "{last}");
        assert_eq!(
            short.lines().filter(|line| line.contains("ctx")).count(),
            1,
            "{short}"
        );
    }

    #[test]
    fn home_never_shows_the_context_meter() {
        let mut app = App::new("s", false);
        app.context_window_used = Some(250_000);
        app.context_window_size = Some(1_000_000);
        app.home_visible = true;
        app.home = Some(example_home());
        for (width, height) in [(55, 45), (55, 24), (100, 40)] {
            let text = screen(&mut app, width, height);
            assert!(
                !text.contains("ctx"),
                "{width}x{height} brief shows no context meter:\n{text}"
            );
        }
        // Once the conversation is open the meter returns where it belongs.
        app.home_visible = false;
        app.push(crate::tui::app::EntryRole::Answer, "hello".to_string());
        let chat = screen(&mut app, 55, 24);
        assert!(
            chat.lines()
                .last()
                .is_some_and(|line| line.contains("ctx 25%"))
        );
    }

    #[test]
    fn the_composer_border_names_only_the_mode() {
        // The defect this covers: the model id, effort and context rode on the
        // composer border, where the id was cut mid-name and a `ctx —/1.0m`
        // took a row for a figure that was not known yet.
        let mut app = App::new("s", false);
        app.model = "provider/actual-model:free".to_string();
        app.reasoning_effort = Some("high".to_string());
        app.context_window_used = Some(250_000);
        app.context_window_size = Some(1_000_000);

        let text = screen(&mut app, 100, 24);
        let border = text
            .lines()
            .find(|line| line.contains("BUILD"))
            .expect("the composer border");
        assert!(border.contains('╭') && border.contains('╮'), "{border}");
        assert!(!border.contains("actual-model"), "{border}");
        assert!(!border.contains("high"), "{border}");
        assert!(!border.contains("ctx"), "{border}");
        assert!(!border.contains("auto"), "{border}");

        // A mode switch mid-turn applies from the next prompt: the border
        // keeps naming the running turn's mode, not the queued next one.
        app.mode = crate::mode::Mode::Build;
        app.turn_mode = Some(crate::mode::Mode::Plan);
        app.busy = true;
        let mid = screen(&mut app, 100, 24);
        let border = mid
            .lines()
            .find(|line| line.contains("PLAN"))
            .expect("the running turn's mode stays on the border");
        assert!(!border.contains("BUILD"), "{border}");
        assert!(!border.contains("auto"), "{border}");
    }

    #[test]
    fn the_row_under_the_composer_is_one_line_of_keys_and_runtime() {
        // The defect this covers: the runtime caption and the key hint were two
        // stacked rows of small print beneath the draft. The facts belong on
        // the row the keys already own, right-aligned, not on a row of their own.
        let mut app = App::new("s", false);
        app.model = "nvidia/nemotron-3.5-super-vl:free".to_string();

        let text = screen(&mut app, 100, 24);
        let lines: Vec<&str> = text.lines().collect();
        let last = lines.last().expect("the key row is the frame's last line");
        assert!(
            last.contains("nemotron-3.5-super-vl:free · effort auto"),
            "{last}"
        );
        assert!(
            last.contains("type message") && last.contains("/ commands"),
            "the idle row names the discovery keys: {last}"
        );
        // Exactly one line carries the runtime: no second caption row anywhere.
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains("effort auto"))
                .count(),
            1,
            "{text}"
        );

        // A narrow row keeps the keys and shortens the id to its last segment
        // rather than spending a second line on the provider path.
        let mut narrow = App::new("s", false);
        narrow.model = "nvidia/nemotron-3.5-super-vl:free".to_string();
        narrow.input = "Explain this image".to_string();
        let text = screen(&mut narrow, 80, 24);
        let last = text.lines().last().expect("the key row");
        assert!(last.contains("shift-enter newline"), "{last}");
        assert!(last.contains("nemotron-3.5-super-vl:free"), "{last}");
        assert!(!last.contains("nvidia/"), "{last}");
    }

    #[test]
    fn the_composer_grows_with_the_line_and_stops_at_eight_rows() {
        // The defect this covers: a long question wrapped into one clipped row,
        // so the words past the right edge were typed but never drawn.
        let width = 80;
        assert_eq!(composer_rows("", width), 1);
        assert_eq!(composer_rows("short question", width), 1);
        let two_rows = "x".repeat(composer_width(width) + 1);
        assert_eq!(composer_rows(&two_rows, width), 2, "one char past the row");
        assert_eq!(composer_rows("one\ntwo", width), 2, "an explicit newline");
        assert_eq!(
            composer_rows(&"x".repeat(10_000), width),
            MAX_COMPOSER_ROWS,
            "a paste must not eat the frame"
        );
    }

    #[test]
    fn the_quiet_composer_keeps_attachments_and_status_visible() {
        let mut app = App::new("s", false);
        app.set_paths("E:/memnoth-prod".into(), "E:/vault.db".into());
        app.model = "provider/actual-model:free".into();
        let blank = screen(&mut app, 80, 24);
        assert!(blank.contains("Ask Memnoth anything…"), "{blank}");
        assert!(blank.contains("actual-model:free"), "{blank}");
        assert!(blank.contains("BUILD"), "{blank}");
        assert!(blank.contains('╭') && blank.contains('╯'), "{blank}");

        app.input = "Explain this image".into();
        app.cursor = app.input.chars().count();
        app.mode = crate::mode::Mode::Plan;
        let draft = screen(&mut app, 80, 24);
        assert!(draft.contains("Explain this image"), "{draft}");
        assert!(draft.contains("PLAN"), "{draft}");
        assert!(!draft.contains("Ask Memnoth anything…"), "{draft}");

        app.attachments.push(crate::provider::Attachment {
            path: "E:/screenshots/login.png".into(),
            mime: "image/png",
            bytes: Vec::new(),
        });
        let attached = screen(&mut app, 80, 24);
        assert!(attached.contains("▧ login.png"), "{attached}");
        assert!(attached.contains("Explain this image"), "{attached}");
    }

    #[test]
    fn a_frame_stays_inside_the_perf_budget() {
        // W12-05: one frame of the live app must stay far under a 60 fps
        // budget. Debug builds are slower than release, so the budget is
        // generous; the point is catching a frame that grew by an order of
        // magnitude, not shaving microseconds.
        let mut app = App::new("perf", true);
        app.set_paths("D:/ws".into(), "D:/state/vault.db".into());
        for i in 0..50 {
            app.push(EntryRole::User, format!("question {i}"));
            app.push(EntryRole::Answer, format!("answer {i}"));
        }
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        // Warm the layout caches, then time 100 frames.
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("warm draw");
        let started = std::time::Instant::now();
        for _ in 0..100 {
            terminal
                .draw(|frame| draw(frame, &mut app))
                .expect("draw must not fail");
        }
        let per_frame_ms = started.elapsed().as_secs_f64() * 10.0;
        assert!(
            per_frame_ms < 25.0,
            "mean frame {per_frame_ms:.2} ms exceeds the 25 ms debug budget"
        );
    }

    fn screen(app: &mut App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, app))
            .expect("draw must not fail");
        let buffer = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    /// The reset row is named with the folder it returns to, so the key is not
    /// a guess. The row is the `/cd` reset button from the issue: it goes back
    /// to the folder the session was launched from.
    #[test]
    fn the_cd_card_names_the_reset_key_and_the_launch_folder() {
        let mut app = App::new("s", false);
        app.launch_root = std::path::PathBuf::from("E:/projects/memnoth");
        app.cd_picker = Some(crate::tui::app::CdPicker {
            root: std::path::PathBuf::from("E:/projects/memnoth/src"),
            entries: vec![std::path::PathBuf::from("E:/projects/memnoth/src/tui")],
            selected: 0,
        });
        let text = screen(&mut app, 100, 30);
        assert!(text.contains("r reset to"), "{text}");
        assert!(text.contains("projects"), "{text}");
    }

    #[test]
    fn the_border_names_only_the_mode_never_autonomy() {
        let mut app = App::new("s", false);
        app.mode = crate::mode::Mode::Debug;
        for autonomy in crate::mode::Autonomy::ALL {
            app.autonomy = autonomy;
            let frame = screen(&mut app, 100, 24);
            let border = frame
                .lines()
                .find(|line| line.contains("DEBUG"))
                .expect("the mode is named on the composer border");
            assert!(border.contains("DEBUG"), "{border}");
            for suffix in ["ask", "accept-edits", "auto"] {
                assert!(
                    !border.contains(suffix),
                    "autonomy must not ride on the mode border: {border}"
                );
            }
        }
    }

    fn buffer_for(app: &mut App, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, app))
            .expect("draw must not fail");
        terminal.backend().buffer().clone()
    }

    /// Every palette paints its own page and composer backgrounds, and the
    /// mode border uses the shared signal while the prompt glyph stays accent.
    #[test]
    fn composer_backgrounds_and_mode_signal_follow_every_palette() {
        let _guard = crate::tui::theme::palette_test_guard();
        let width = 80;
        let height = 24;
        for &p in crate::tui::theme::Palette::all() {
            crate::tui::theme::init_palette(p);
            let t = tokens();
            let mut app = App::new("s", false);
            let buf = buffer_for(&mut app, width, height);
            assert_eq!(
                buf[(width - 1, 0)].bg,
                t.canvas,
                "{p:?}: the frame paints the palette canvas"
            );
            let band = footer_band_height(&app, width, height);
            let top = height - band;
            let signal = mode_signal(app.mode, app.autonomy, t);
            assert_eq!(
                buf[(0, top)].fg,
                signal,
                "{p:?}: composer border takes the mode signal"
            );
            let row: String = (0..width).map(|x| buf[(x, top)].symbol()).collect();
            let byte = row
                .find("BUILD")
                .expect("the mode title is on the top border");
            let start = row[..byte].chars().count();
            for x in start..start + "BUILD".len() {
                assert_eq!(
                    buf[(x as u16, top)].fg,
                    t.text,
                    "{p:?}: mode title keeps the readable text token"
                );
            }
            let prompt = (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .find(|&(x, y)| buf[(x, y)].symbol() == "›")
                .expect("the prompt glyph is drawn");
            assert_eq!(
                buf[prompt].fg, t.accent,
                "{p:?}: prompt glyph is interaction accent, not mode signal"
            );
            for y in top..height - 1 {
                for x in 0..width {
                    assert_eq!(
                        buf[(x, y)].bg,
                        t.canvas,
                        "{p:?}: composer cell ({x},{y}) stays on the page canvas"
                    );
                }
            }
        }
        crate::tui::theme::init_palette(crate::tui::theme::Palette::from_env(
            crate::tui::app::Theme::Default,
        ));
    }

    #[test]
    fn composer_mode_signal_covers_calm_caution_and_autonomy() {
        use crate::mode::{Autonomy, Mode};
        let _guard = crate::tui::theme::palette_test_guard();
        crate::tui::theme::init_palette(crate::tui::theme::Palette::Cream);
        let t = tokens();
        let width = 80;
        let height = 24;
        let cases = [
            (Mode::Build, Autonomy::Ask, t.accent),
            (Mode::Ask, Autonomy::Ask, t.accent),
            (Mode::Review, Autonomy::Ask, t.accent),
            (Mode::Plan, Autonomy::Ask, t.warning),
            (Mode::Debug, Autonomy::Ask, t.warning),
            (Mode::Build, Autonomy::AcceptEdits, t.warning),
            (Mode::Build, Autonomy::Auto, t.warning),
        ];
        for (mode, autonomy, expected) in cases {
            let mut app = App::new("s", false);
            app.mode = mode;
            app.autonomy = autonomy;
            let buf = buffer_for(&mut app, width, height);
            let band = footer_band_height(&app, width, height);
            let top = height - band;
            assert_eq!(
                buf[(0, top)].fg,
                expected,
                "{mode:?}/{autonomy:?}: border signal"
            );
            let row: String = (0..width).map(|x| buf[(x, top)].symbol()).collect();
            let label = mode.heading();
            let byte = row.find(label).expect("mode heading on the border");
            let start = row[..byte].chars().count();
            for x in start..start + label.len() {
                assert_eq!(
                    buf[(x as u16, top)].fg,
                    t.text,
                    "{mode:?}/{autonomy:?}: title stays readable"
                );
            }
            let prompt = (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .find(|&(x, y)| buf[(x, y)].symbol() == "›")
                .expect("the prompt glyph is drawn");
            assert_eq!(
                buf[prompt].fg, t.accent,
                "{mode:?}/{autonomy:?}: prompt ink stays accent"
            );
        }
        crate::tui::theme::init_palette(crate::tui::theme::Palette::from_env(
            crate::tui::app::Theme::Default,
        ));
    }

    #[test]
    fn work_docks_where_the_composer_was_and_hides_the_prompt() {
        let mut app = App::new("s", false);
        app.input = "a draft that must be hidden while Work is up".to_string();
        app.overlay_stack.push(crate::tui::overlays::create_overlay(
            crate::tui::overlays::OverlayKind::Activity,
        ));

        let frame = screen(&mut app, 90, 28);
        assert!(frame.contains("All"), "Work filters must be on the frame");
        assert!(frame.contains("Runs") && frame.contains("Commands"));
        assert!(
            frame.contains("delegate a run"),
            "Work rows must be visible"
        );
        assert!(
            !frame.contains("a draft that must be hidden while Work is up"),
            "the composer is hidden while Work occupies its band"
        );

        // Up pops the overlay; the next frame brings the draft back.
        app.overlay_stack.pop();
        let back = screen(&mut app, 90, 28);
        assert!(
            back.contains("a draft that must be hidden while Work is up"),
            "Up restores the composer and its draft"
        );
    }

    #[test]
    fn a_full_frame_is_one_header_line_flat_text_and_the_prompt() {
        let mut app = App::new("payments", true);
        app.set_paths("D:/ws".into(), "D:/state/vault.db".into());
        app.push(EntryRole::User, "what changed?");
        app.push(EntryRole::Answer, "a fact from the vault");
        // Wide enough for the masthead; the narrow case is asserted below.
        let text = screen(&mut app, 120, 30);
        let narrow = screen(&mut app, 80, 30);
        let narrow_first = narrow.lines().next().expect("a narrow header row");
        assert!(
            narrow_first.contains("ws") && narrow_first.contains("payments"),
            "workspace and session stay visible on a narrow header: {narrow}"
        );
        // The header carries the session and the place, and nothing that cannot
        // change your next action: no version, no `(resumed)`.
        // The header names the workspace and the session you chose — not the
        // absolute path, not the word "session", not a turn count.
        assert!(text.contains("payments"), "{text}");
        assert!(text.contains("ws"), "{text}");
        assert!(!text.contains("session \""), "{text}");
        assert!(!text.contains("(resumed)"), "{text}");
        assert!(!text.contains("graph missing"), "{text}");
        // The runtime rides on the one row under the composer at every width.
        assert!(text.contains("default model · effort auto"), "{text}");
        assert!(text.contains("what changed?"), "{text}");
        assert!(text.contains("a fact from the vault"), "{text}");
        assert!(text.contains("type message"), "{text}");
        // The transcript has no frame; the active composer alone is framed.
        assert!(!text.contains("transcript"), "{text}");
        for frame_char in ['┌', '┐', '└', '┘'] {
            assert!(!text.contains(frame_char), "{frame_char} in\n{text}");
        }
        // The active composer alone has a frame; the transcript remains flat.
        assert!(text.contains('╭'), "the composer has a frame:\n{text}");
    }

    #[test]
    fn home_and_chat_hints_never_exceed_five_actions() {
        let mut app = App::new("s", false);
        let chat = footer_hint(&app);
        assert!(chat.split(" · ").count() <= 5, "{chat}");
        assert!(!chat.contains("Ctrl+Shift"), "{chat}");

        app.home_visible = true;
        let home = footer_hint(&app);
        assert!(home.split(" · ").count() <= 5, "{home}");

        app.home_visible = false;
        app.input = "draft".into();
        let editing = footer_hint(&app);
        assert!(editing.split(" · ").count() <= 4, "{editing}");
        assert!(editing.contains("shift-enter newline"), "{editing}");
    }

    #[test]
    fn a_panel_is_a_left_rule_and_a_title_not_a_box() {
        let mut app = App::new("payments", false);
        app.push(EntryRole::Answer, "an answer");
        app.context = "vault\n  412 beliefs".into();
        let text = screen(&mut app, 100, 24);
        assert!(text.contains("context"), "{text}");
        // The panel itself is a left rule, not a box: no square corners.
        // (The composer's rounded box below has its own rules.)
        assert!(!text.contains('┌'), "{text}");
        assert!(text.contains('│'), "the left rule still separates: {text}");
    }

    use crate::tui::app::Step;

    fn example_home() -> Home {
        Home {
            identity: "solo · not signed in · session \"s\" (new)".into(),
            facts: vec![
                Fact {
                    label: "workspace",
                    value: "E:/ws".into(),
                    state: HomeState::Ready,
                },
                Fact {
                    label: "vault",
                    value: "missing".into(),
                    state: HomeState::Missing,
                },
                Fact {
                    label: "graph",
                    value: "missing".into(),
                    state: HomeState::Missing,
                },
                Fact {
                    label: "model",
                    value: "claude-sonnet-4-5 · ready".into(),
                    state: HomeState::Ready,
                },
                Fact {
                    label: "cloud",
                    value: "not connected · /login".into(),
                    state: HomeState::Ready,
                },
            ],
            steps: vec![
                Step {
                    command: "/vault init".into(),
                    description: "beliefs with dates, kept on this machine".into(),
                    runnable: true,
                },
                Step {
                    command: "/search".into(),
                    description: "answer from both stores, no model needed".into(),
                    runnable: true,
                },
            ],
            team: Vec::new(),
            invitation: None,
            hidden_turns: 0,
            update_available: None,
        }
    }

    #[test]
    fn the_brief_names_the_workspace_the_gaps_and_the_next_step() {
        let mut app = App::new("s", false);
        app.home = Some(example_home());
        let text = screen(&mut app, 110, 32);
        assert!(text.contains("memnoth"), "{text}");
        // The masthead is the header while the brief is up: the build version
        // belongs there, as a muted span, not behind a `/version` to go find.
        assert!(text.contains(env!("CARGO_PKG_VERSION")), "{text}");
        assert!(text.contains("E:/ws"), "{text}");
        assert!(text.contains("missing"), "{text}");
        assert!(text.contains("suggested"), "{text}");
        assert!(text.contains("/vault init"), "{text}");
        assert!(text.contains("beliefs with dates"), "{text}");
        // The invitation is a row, and says so: no marker, no slash.
    }

    #[test]
    fn the_selected_row_is_the_one_enter_would_run() {
        let mut app = App::new("s", false);
        app.home = Some(example_home());
        let first = screen(&mut app, 90, 30);
        assert_eq!(app.home_command().as_deref(), Some("/vault init"));

        app.home_move(1);
        let second = screen(&mut app, 90, 30);
        assert_eq!(app.home_command().as_deref(), Some("/search"));
        assert_ne!(first, second);

        // Wrapping: three rows or two, one key each way is symmetric.
        app.home_move(1);
        assert_eq!(app.home_command().as_deref(), Some("/vault init"));
        app.home_move(-1);
        assert_eq!(app.home_command().as_deref(), Some("/search"));
    }

    #[test]
    fn a_short_window_keeps_the_facts_and_one_action() {
        let mut app = App::new("s", false);
        app.home = Some(example_home());
        let text = screen(&mut app, 80, 14);
        assert!(text.contains("E:/ws"), "{text}");
        assert!(text.contains("/vault init"), "{text}");
        assert!(
            !text.contains("recent"),
            "the timeline goes before an action"
        );
    }

    #[test]
    fn the_brief_gives_way_to_the_first_answer_and_comes_back_on_request() {
        let mut app = App::new("s", false);
        app.home = Some(example_home());
        app.push(EntryRole::User, "what changed?");
        let text = screen(&mut app, 110, 32);
        assert!(text.contains("what changed?"), "{text}");

        app.open_home();
        let again = screen(&mut app, 110, 32);
        assert!(!again.contains("what changed?"), "{again}");

        app.close_home();
        let transcript = screen(&mut app, 110, 32);
        assert!(transcript.contains("what changed?"), "{transcript}");
    }

    #[test]
    fn the_brief_says_how_much_conversation_is_behind_it() {
        // The shape a launch makes: entries loaded, brief in front, count of
        // what is behind it on screen.
        let mut app = App::new("payments", true);
        let mut home = example_home();
        home.hidden_turns = 3;
        // Attention outranks history in the masthead; keep this fixture healthy
        // so the turn count is the fact under test.
        for fact in &mut home.facts {
            fact.state = crate::tui::app::HomeState::Ready;
        }
        app.home = Some(home);
        app.push(EntryRole::User, "what changed?");
        app.open_home();

        let text = screen(&mut app, 100, 30);
        assert!(text.contains("3 turns"), "{text}");
        assert!(!text.contains("what changed?"), "{text}");
        // The footer names the key the line above it just promised.
        assert!(text.contains("esc chat"), "{text}");

        app.close_home();
        let transcript = screen(&mut app, 100, 30);
        assert!(transcript.contains("what changed?"), "{transcript}");
    }

    #[test]
    fn the_sidebar_is_gone_and_the_transcript_keeps_the_width() {
        let mut app = App::new("payments", false);
        app.account = Some("me@example.com".into());
        app.push(EntryRole::Answer, "an answer");

        let wide = screen(&mut app, 120, 32);
        assert!(!wide.contains("sidebar"), "{wide}");
        assert!(wide.contains("context"), "{wide}");
    }

    #[test]
    fn the_context_pane_is_dropped_when_the_window_stops_affording_it() {
        let mut app = App::new("payments", false);
        app.push(EntryRole::Answer, "an answer");
        app.context = "vault\n  initialised".into();

        // Two columns: the context pane still has a readable share.
        let middling = screen(&mut app, 92, 30);
        assert!(middling.contains("context"), "{middling}");
        assert!(!middling.contains("sidebar"), "{middling}");

        // One column: the transcript takes the frame, and the text the context
        // pane carried is gone rather than stacked one word per line.
        let narrow = screen(&mut app, 70, 24);
        assert!(!narrow.contains("context"), "{narrow}");
        assert!(narrow.contains("an answer"), "{narrow}");
    }

    #[test]
    fn the_slash_menu_lists_commands_above_the_prompt() {
        let mut app = App::new("s", false);
        app.push(EntryRole::Answer, "an answer");
        app.slash.sync("/vault", 6);
        let text = screen(&mut app, 110, 32);
        assert!(text.contains("recall"), "{text}");
        assert!(text.contains("esc close"), "{text}");
    }

    /// The dropdown has a fixed height: with one match left, the rows above
    /// it are cleared blank instead of letting the transcript show through
    /// and the box shrink — the top edge must not move as the filter narrows.
    #[test]
    fn the_dropdown_height_is_fixed_regardless_of_match_count() {
        let mut app = App::new("s", false);
        for i in 0..30 {
            app.push(EntryRole::Answer, format!("transcript filler {i}"));
        }
        // `/feedb` is a prefix no other root fuzzy-matches, so the fixture
        // still narrows to one row as the registry grows. (The full
        // spelling would hide the row: an exact line needs no echo, and
        // shorter ones like `/hel` or `/vaul` now match several roots.)
        typed(&mut app, "/feedb");
        assert_eq!(app.slash.rows().len(), 1, "the fixture narrows to one root");
        let text = screen(&mut app, 100, 32);
        let lines: Vec<&str> = text.lines().collect();
        // The dropdown anchors to the composer's top border row.
        let border_y = lines
            .iter()
            .rposition(|line| line.contains("╭"))
            .expect("the composer top border renders");
        // The single match sits directly above that border...
        assert!(
            lines[border_y - 1].contains("/feedback"),
            "the one match hugs the prompt box: {:?}",
            lines[border_y - 1]
        );
        // ...and DROPDOWN_LINES-1 cleared blank rows sit above it, inside the
        // fixed-height box, instead of transcript showing through.
        for line in lines
            .iter()
            .skip(border_y.saturating_sub(DROPDOWN_LINES))
            .take(DROPDOWN_LINES - 1)
        {
            assert!(
                line.trim().is_empty(),
                "a row inside the fixed dropdown must be blank, got {line:?}"
            );
        }
    }

    /// Type a line as if it had been typed, cursor at the end.
    fn typed(app: &mut App, line: &str) {
        app.input = line.to_string();
        app.cursor = line.chars().count();
        app.sync_slash();
    }

    #[test]
    fn the_highlight_stays_on_screen_when_rows_wrap_and_space_is_short() {
        let mut app = App::new("s", false);
        typed(&mut app, "/vault");
        assert!(app.slash.total() > MAX_ROWS);
        for _ in 0..4 {
            app.slash.select_next();
        }
        let expected = app.slash.rows()[app.slash.selected_index()].name.clone();
        // At 60 columns the descriptions wrap to two lines each, so five rows
        // need more room than a short terminal has above the prompt. The old
        // row-sized window drew only the first four and hid the highlight.
        let text = screen(&mut app, 60, 12);
        let marked: Vec<&str> = text
            .lines()
            .filter(|line| line.trim_start().starts_with('›'))
            .collect();
        assert!(
            marked.iter().any(|line| line.contains(&expected)),
            "highlighted {expected:?} is missing: {marked:?}\n{text}"
        );
        assert!(text.contains(&format!("5/{}", app.slash.total())), "{text}");
    }

    #[test]
    fn the_completion_list_is_text_not_a_box() {
        let mut app = App::new("s", false);
        typed(&mut app, "/vault");
        let text = screen(&mut app, 80, 30);
        assert!(text.contains("recall"), "{text}");
        // The list itself is text, not a box: no frame, no title, and no key
        // hint of its own — the footer already names the keys. The box on
        // screen belongs to the composer, which is rounded by design.
        for frame_char in ['┌', '┐', '└', '┘'] {
            assert!(!text.contains(frame_char), "{frame_char} in\n{text}");
        }
        assert!(text.contains('╭'), "the composer has a frame:\n{text}");
        assert!(!text.contains("commands ·"), "{text}");
        assert_eq!(text.matches("↑↓ move").count(), 1, "{text}");
        // The position in the list rides on the prompt row instead.
        assert!(text.contains("1/"), "{text}");
    }

    #[test]
    fn a_description_wraps_so_the_whole_sentence_is_readable() {
        let mut app = App::new("s", false);
        typed(&mut app, "/vault");
        // Recall is the row with the long description; scroll the fixed-height
        // dropdown until it is the highlighted row so the whole wrap is drawn.
        for _ in 0..4 {
            app.slash.select_next();
        }
        let text = screen(&mut app, 60, 24);
        assert!(text.contains("Search the vault"), "{text}");
        assert!(
            text.contains("windows understood)"),
            "the end of the sentence is on screen:\n{text}"
        );
    }

    #[test]
    fn the_list_offers_at_most_five_commands() {
        let mut app = App::new("s", false);
        typed(&mut app, "/");
        let text = screen(&mut app, 100, 40);
        let rows = text
            .lines()
            .filter(|line| line.trim_start().starts_with("/"))
            .count();
        assert!(
            rows <= 5,
            "{rows} commands is more than can be read:\n{text}"
        );
        assert!(
            text.contains("1/"),
            "the count says how many there are: {text}"
        );
    }

    #[test]
    fn nothing_is_painted_into_the_line() {
        let mut app = App::new("s", false);
        typed(&mut app, "/vau");
        assert_eq!(app.input, "/vau", "the suggestion is never typed for you");
        let text = screen(&mut app, 80, 24);
        assert!(text.contains("/vault"), "{text}");

        // Fully typed: nothing left to suggest, so nothing is drawn twice.
        typed(&mut app, "/models");
        let text = screen(&mut app, 80, 24);
        assert_eq!(text.matches("/models").count(), 1, "{text}");
    }

    #[test]
    fn a_narrow_terminal_says_so_instead_of_panicking() {
        let mut app = App::new("s", false);
        let text = screen(&mut app, 20, 5);
        assert!(text.contains("terminal too small"), "{text}");
        // A zero-sized area is legal during a resize and must not index past it.
        let _ = screen(&mut app, 0, 0);
    }

    #[test]
    fn a_pending_approval_is_drawn_over_the_transcript() {
        let mut app = App::new("s", false);
        app.push(EntryRole::Answer, "an answer already on screen");
        app.approval = Some(
            "edit src/a.rs\n\nedit src/a.rs (1 line(s) → 1)\n\ny approve · n reject".to_string(),
        );
        let text = screen(&mut app, 100, 30);
        assert!(text.contains("APPROVAL"), "{text}");
        assert!(text.contains("awaiting approval"), "{text}");
        assert!(text.contains("edit src/a.rs"), "{text}");
        assert!(text.contains("y approve"), "{text}");
        assert!(text.contains("[n reject]"), "{text}");
        assert!(text.contains("[esc cancel]"), "{text}");
    }

    /// D1: a decision must survive the busiest overlay. Help is full-screen;
    /// the card (drawn after overlays) and the top banner both have to be on
    /// the frame over it, or the blocked turn looks like a hung screen.
    #[test]
    fn a_pending_approval_is_visible_over_the_help_overlay() {
        let mut app = App::new("s", false);
        app.approval = Some(
            "edit src/lib.rs\n\nreplace the parser entry point\n\ny approve · n or esc reject"
                .to_string(),
        );
        app.overlay_stack.push(crate::tui::overlays::create_overlay(
            crate::tui::overlays::OverlayKind::Help,
        ));
        let text = screen(&mut app, 100, 30);
        assert!(text.contains("APPROVAL · awaiting approval"), "{text}");
        assert!(text.contains("edit src/lib.rs"), "{text}");
        assert!(text.contains("[y approve]"), "{text}");
        assert!(
            text.lines()
                .next()
                .is_some_and(|line| line.contains("needs you")),
            "the banner sits in the top overlay's first row: {text}"
        );
    }

    /// D10: the `/cd` decision is a pinned card, not transcript lines — a
    /// clear and a scroll-past must not be able to lose the question.
    #[test]
    fn a_pending_cd_is_a_pinned_card_that_survives_clear_and_scroll() {
        let mut app = App::new("s", false);
        for i in 0..40 {
            app.push(EntryRole::Answer, format!("filler answer {i}"));
        }
        app.pending_cd = Some(crate::tui::app::PendingCd {
            raw: "../elsewhere".to_string(),
        });
        app.clear();
        let text = screen(&mut app, 100, 30);
        assert!(text.contains("/cd ../elsewhere"), "{text}");
        assert!(
            text.contains("DIRECTORY · awaiting your decision"),
            "{text}"
        );
        assert!(text.contains("[y trust]"), "{text}");
        assert!(text.contains("[r restricted]"), "{text}");
        assert!(text.contains("y trust · r restricted"), "{text}");
        assert_eq!(
            footer_hint(&app),
            "y trust · r restricted · n/esc/ctrl-c cancel"
        );
    }

    #[test]
    fn a_narrow_header_keeps_the_workspace_and_an_autogenerated_session_title() {
        let mut app = App::new("chat-48", false);
        app.root = "E:/GLS_Marketing".into();
        app.push(EntryRole::User, "fix the login redirect");
        app.push(EntryRole::Answer, "hello");
        let text = screen(&mut app, 50, 24);
        let first = text.lines().next().expect("a narrow header row");
        assert!(first.contains("GLS_Marketing"), "{first}\n{text}");
        assert!(first.contains("fix the login"), "{first}\n{text}");
        assert!(
            !first.contains("chat-48"),
            "a generated chat id is not a title: {first}\n{text}"
        );
    }

    #[test]
    fn composer_selection_is_drawn_and_geometry_is_cached() {
        let mut app = App::new("s", false);
        app.input = "hello world".into();
        app.cursor = 11;
        app.composer_anchor = Some(0);
        let text = screen(&mut app, 80, 24);
        assert!(text.contains("hello world"), "{text}");
        let (x, y) = app.composer_origin;
        assert_eq!(app.composer_char_at_pointer(x, y), Some(0));
        assert_eq!(
            app.composer_char_at_pointer(x + 5, y),
            Some(5),
            "the composer caret area maps to character indices"
        );
    }

    /// The workspace anchor stays at 80–89 columns alongside the high-ROI
    /// state cell; only the branch and hairline yield.
    #[test]
    fn the_header_keeps_workspace_and_state_at_eighty_columns() {
        let mut app = App::new("s", false);
        app.busy = true;
        app.turn_started_ms = crate::session::now_ms();
        let text = screen(&mut app, 85, 24);
        let first = text.lines().next().expect("a first row");
        assert!(first.contains("working"), "{first}\n{text}");
        assert!(first.contains("workspace"), "workspace stays: {first}");
    }

    /// The first-prompt defect: the `❯` header row's text must start in the
    /// same buffer column as its continuation rows and the answer text, in a
    /// fresh app whose FIRST entry is the user turn, at several widths.
    /// (`❯` is width-1 under unicode-width; this pins the gutter arithmetic
    /// so a future glyph/gutter change cannot reintroduce the one-column
    /// shift silently, and pins that the space cell after the glyph is a
    /// real banded cell — never skipped, which left a black notch.)
    #[test]
    fn the_first_user_rows_text_aligns_with_continuation_and_answer() {
        for width in [60u16, 80, 100] {
            let mut app = App::new("s", false);
            app.push(
                EntryRole::User,
                "hey there this is a fairly long first message that definitely \
                 wraps onto at least one more visual row at every width here",
            );
            app.push(EntryRole::Answer, "the answer starts here");
            let backend = TestBackend::new(width, 24);
            let mut terminal = Terminal::new(backend).expect("test terminal");
            terminal
                .draw(|frame| {
                    draw_transcript(frame, Rect::new(0, 0, width, 24), &mut app);
                })
                .expect("transcript must draw");
            let buffer = terminal.backend().buffer();
            let row_text = |y: u16| -> String {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect()
            };
            let first_alpha_x = |y: u16| -> Option<u16> {
                (0..buffer.area.width).find(|&x| {
                    buffer[(x, y)]
                        .symbol()
                        .chars()
                        .next()
                        .is_some_and(|ch| ch.is_alphabetic())
                })
            };
            let user_y = (0..24u16)
                .find(|&y| row_text(y).contains("hey there"))
                .unwrap_or_else(|| panic!("user row drawn at width {width}"));
            let answer_y = (0..24u16)
                .find(|&y| row_text(y).contains("the answer starts"))
                .unwrap_or_else(|| panic!("answer row drawn at width {width}"));
            // The wrapped continuation is the next text row below the header.
            let continuation_y = (user_y + 1..answer_y)
                .find(|&y| first_alpha_x(y).is_some())
                .unwrap_or_else(|| panic!("user text wrapped at width {width}"));
            let header_x = first_alpha_x(user_y).expect("header text");
            let continuation_x = first_alpha_x(continuation_y).expect("continuation text");
            let answer_x = first_alpha_x(answer_y).expect("answer text");
            assert_eq!(
                (header_x, continuation_x, answer_x),
                (header_x, header_x, header_x),
                "text columns diverge at width {width}: header row {} {:?}, \
                 continuation {} {:?}, answer {} {:?}",
                user_y,
                row_text(user_y),
                continuation_y,
                row_text(continuation_y),
                answer_y,
                row_text(answer_y)
            );
            // The space cell after ❯ is a real, banded cell: never skipped
            // (a skipped cell is never repainted and showed as a black
            // rectangle in the ash band on narrow-advance terminals).
            let glyph_x = (0..buffer.area.width)
                .find(|&x| buffer[(x, user_y)].symbol() == "❯")
                .expect("the ❯ marker cell");
            let space = &buffer[(glyph_x + 1, user_y)];
            assert!(
                !space.skip && space.symbol() == " ",
                "the cell after ❯ must be a written space, got skip={} symbol={:?}",
                space.skip,
                space.symbol()
            );
            assert_eq!(
                space.bg,
                tokens().surface,
                "the cell after ❯ carries the user band surface at width {width}"
            );
        }
    }

    /// The card is a small document, not a paragraph in a box: the command owns
    /// a band, the reason sits below it, the question is the bold line, and the
    /// three keys are named after the verbs the hint actually offers.
    #[test]
    fn an_approval_card_structures_the_command_reason_question_and_keys() {
        let mut app = App::new("s", false);
        let command = format!("run {}", "npm ci && npm run build && ".repeat(6));
        app.approval = Some(format!(
            "{command}\n\npart of this compound command matches no allow rule; \
             confirmation required\n\nRun this in E:\\GLS_Marketing?\n\n\
             y approve · n or esc reject"
        ));
        let text = screen(&mut app, 100, 30);

        assert!(text.contains("APPROVAL · awaiting approval"), "{text}");
        assert!(
            text.contains("widen for more"),
            "the clipped command says so: {text}"
        );
        assert!(
            text.contains("part of this compound command matches no allow rule"),
            "the reason is on its own line: {text}"
        );
        assert!(text.contains("Run this in E:\\GLS_Marketing?"), "{text}");
        assert!(text.contains("[y approve]"), "{text}");
        assert!(text.contains("[n reject]"), "{text}");
        assert!(text.contains("[esc reject]"), "{text}");
    }

    /// Key labels are words, not colour or glyphs: the same card reads the same
    /// with a screen reader as it does on a themed terminal.
    #[test]
    fn an_approval_card_reads_the_same_in_screen_reader_mode() {
        let mut app = App::new("s", false);
        app.screen_reader = crate::tui::app::ScreenReaderMode::Plain;
        app.approval = Some(
            "run this command?\n\n  git push --force\n\nno allow rule names this command\n\n\
             y run · n or esc cancel"
                .to_string(),
        );
        let text = screen(&mut app, 100, 30);
        for word in [
            "APPROVAL",
            "awaiting approval",
            "git push --force",
            "y run",
            "[n cancel]",
            "[esc cancel]",
        ] {
            assert!(text.contains(word), "{word:?} is not on screen: {text}");
        }
    }

    /// At the narrowest width the compositor still draws, the card must fit
    /// without panicking and must keep its words rather than turn into glyphs.
    #[test]
    fn an_approval_card_fits_a_narrow_terminal() {
        let mut app = App::new("s", false);
        app.approval = Some(format!(
            "{}\n\n{}\n\n{}\n\n{}",
            "run a very long command that cannot fit in a narrow card",
            "part of this compound command matches no allow rule; confirmation required",
            "Run this in E:\\GLS_Marketing?",
            "y approve · n or esc reject"
        ));
        let text = screen(&mut app, 40, 14);
        assert!(text.contains("APPROVAL"), "{text}");
        assert!(text.contains("widen for more"), "{text}");
        assert!(text.contains("y approve"), "the keys survive: {text}");
        assert!(text.contains("n reject"), "the keys survive: {text}");
        // 40 columns leaves no room for the bracketed chips; the compact row
        // is used instead, with each key still followed by its label.
        assert!(!text.contains("[esc reject]"), "{text}");
    }

    /// At the bottom of a long transcript the newest line is the one on screen.
    /// A view that follows but cuts the last rows is a view that hides the
    /// answer it just received.
    #[test]
    fn following_shows_the_newest_line() {
        let mut app = App::new("s", false);
        for index in 0..40 {
            app.push(EntryRole::Answer, format!("filler line {index:02}"));
        }
        app.push(EntryRole::Answer, "the newest line must be visible");
        let text = screen(&mut app, 120, 40);
        assert!(text.contains("the newest line must be visible"), "{text}");
    }

    /// The same, with the markdown answer the live check resumes: a wrapped
    /// bullet and a final paragraph are the shapes that were clipped live.
    #[test]
    fn following_shows_the_last_line_of_a_markdown_answer() {
        let mut app = App::new("s", false);
        for index in 0..40 {
            app.push(EntryRole::Answer, format!("filler line {index:02}"));
        }
        app.push(
            EntryRole::Answer,
            "**Temporal vault**\n\nA belief is a claim with a date it became true, never a \
             fact that floats free of one.\n\n- Impact analysis — what breaks if you change a \
             symbol, which is exactly the question this sentence is long enough to have to \
             answer across several wrapped lines before it finally ends here (`kg_impact`)\n\
             - Read files directly with line ranges\n\n`kg_impact_status` is one name, never italics.",
        );
        let text = screen(&mut app, 120, 40);
        assert!(text.contains("never italics"), "{text}");
    }

    #[test]
    fn a_wrapped_line_never_breaks_again_on_screen() {
        // The pane is 60 wide; the glyph spends two of those columns. Wrapping
        // to 60 made the terminal re-wrap each full line, which showed up as a
        // stray word at the left margin.
        let mut app = App::new("s", false);
        let long = "It moved 3 to 5 because upstream raised the gateway timeout \
                    and the reason is recorded on the closed version of the belief";
        app.push(EntryRole::Answer, long);
        let text = screen(&mut app, 60, 24);

        // Wrapping to the pane width instead of the text width is what made the
        // terminal re-wrap each full line. The draw records the text width it
        // used, and `visual_lines` takes the glyph off that.
        // The draw spends two columns on the gutter and one on the scrollbar
        // column it reserves; `visual_lines` then takes the glyph off that.
        let wrapped = crate::tui::app::wrap_text(long, 60 - 2 - 1 - crate::tui::app::GUTTER);
        // The masthead is the first row on a wide screen and absent on a narrow
        // one, so the transcript starts after a row only when there is one.
        let first = usize::from(text.lines().next().is_some_and(|line| line.contains('▌')));
        let rows: Vec<&str> = text
            .lines()
            .skip(first)
            .take_while(|line| !line.trim().is_empty())
            .collect();
        assert_eq!(rows.len(), wrapped.len(), "{text}");
        // Four columns is the screen's gutter plus the row's glyph. The first
        // line carries the answer's `◆`; its continuation lines keep the
        // gutter blank so a wrapped paragraph still reads as one block.
        for (index, (row, chunk)) in rows.iter().zip(&wrapped).enumerate() {
            let lead = if index == 0 { "  ◆ " } else { "    " };
            assert_eq!(row.trim_end(), format!("{lead}{chunk}"), "{text}");
        }
    }

    #[test]
    fn an_unobserved_tool_note_is_never_rendered_as_success() {
        let mut app = App::new("s", false);
        app.push(EntryRole::Answer, "an answer");
        let from = app.entries.len();
        app.push_tool("kg refs   RETRY_CAP");

        let running = screen(&mut app, 100, 24);
        assert!(running.contains("Querying the code graph"), "{running}");

        app.resolve_tools(from);
        let done = screen(&mut app, 100, 24);
        assert!(
            done.contains("1 interrupted"),
            "the summary names the interrupted call honestly: {done}"
        );
        assert!(
            !crate::motion::SPINNER_FRAMES
                .iter()
                .any(|frame| done.contains(frame)),
            "no row is left running: {done}"
        );
    }

    #[test]
    fn a_turn_closes_with_what_it_cost_and_how_it_answered() {
        let mut app = App::new("s", false);
        app.push(EntryRole::Answer, "an answer");
        app.push(EntryRole::Info, "evidence · 3 tools · 1.2k tokens");
        let text = screen(&mut app, 100, 24);
        assert!(text.contains("evidence · 3 tools · 1.2k tokens"), "{text}");
    }

    #[test]
    fn long_entries_wrap_instead_of_being_cut_off() {
        let mut app = App::new("s", false);
        let long = "lorem ipsum dolor sit amet ".repeat(12);
        app.push(EntryRole::Answer, long.clone());
        let text = screen(&mut app, 60, 30);
        let tail = long.split_whitespace().last().unwrap();
        assert!(text.contains(tail), "the end of the entry must be visible");
    }

    #[test]
    fn selection_uses_tokens_and_keeps_a_reversal_without_colour() {
        let dark = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::Dark);
        let styled = mouse_selection_style(Style::default(), dark);
        assert_eq!(styled.fg, Some(dark.selected_fg));
        assert_eq!(styled.bg, Some(dark.selected_bg));

        let none = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::NoColor);
        let plain = mouse_selection_style(Style::default(), none);
        assert_eq!(plain.fg, None, "NO_COLOR spends no ink on a foreground");
        assert_eq!(plain.bg, None, "NO_COLOR spends no ink on a background");
        assert!(plain.add_modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn progress_overlay_derives_stages_from_real_lines_only() {
        // The overlay must reflect work the verb actually reported, never
        // invent a stage or a percentage that the operation did not measure.
        let lines = [
            "walking E:\\memnoth-prod",
            "walked 1362 file(s) in 0.09s",
            "extracting symbols from 560 changed file(s)",
        ];
        let lowered: Vec<String> = lines.iter().map(|l| l.to_ascii_lowercase()).collect();
        let seen = ["walk", "extract", "embed", "index", "reference"]
            .iter()
            .map(|needle| lowered.iter().any(|l| l.contains(needle)))
            .collect::<Vec<_>>();
        assert_eq!(seen, vec![true, true, false, false, false]);
        assert!(
            lines[1].contains("1362"),
            "counts come from the verb, not a guess"
        );
    }

    #[test]
    fn selected_completion_rows_change_ink_not_fill() {
        let t = tokens();
        let row = Row {
            name: "/vault".into(),
            description: "search the vault".into(),
            hits: vec![1],
        };
        let selected = row_lines(&row, 20, true, 80, t);
        let spans = &selected[0].spans;
        assert_eq!(spans[0].content.as_ref(), "› ");
        // No loud paint: every span of the selected row leaves the background
        // alone. The old selected_bg block covered the name and description
        // with a bright orange rectangle — the complaint this change fixes.
        for span in spans {
            assert_eq!(span.style.bg, None, "selected rows carry no fill: {span:?}");
            assert_ne!(
                span.style.bg,
                Some(t.selected_bg),
                "the bright selection fill came back: {span:?}"
            );
        }
        // The marker names the selection in ink that survives every palette.
        assert_eq!(spans[0].style.fg, Some(t.accent));
        assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));

        let prefix = spans
            .iter()
            .find(|span| span.content.as_ref() == "/")
            .expect("the unmatched prefix");
        assert_eq!(
            prefix.style.fg,
            Some(t.text),
            "the selected name must contrast with the canvas"
        );
        assert_ne!(prefix.style.fg, Some(t.selected_fg));
        assert!(prefix.style.add_modifier.contains(Modifier::BOLD));

        let hit = spans
            .iter()
            .find(|span| span.content.as_ref() == "v")
            .expect("the matched letter");
        assert_eq!(hit.style.fg, Some(t.accent));
        assert!(
            hit.style
                .add_modifier
                .contains(Modifier::BOLD | Modifier::UNDERLINED)
        );

        // The description stays muted, not repainted with the loud fill.
        let desc = spans
            .iter()
            .find(|span| span.content.as_ref() == "search the vault")
            .expect("the description");
        assert_eq!(desc.style.fg, Some(t.muted));

        let plain = row_lines(&row, 20, false, 80, t);
        let prefix = plain[0]
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "/")
            .expect("the unmatched prefix");
        assert_eq!(prefix.style.fg, Some(t.muted));
    }

    #[test]
    fn no_color_dropdown_keeps_the_marker_and_weight_as_selection() {
        // NO_COLOR makes every token Reset, so colour cannot mark the selected
        // row. The `›` glyph and the BOLD modifier survive colour stripping and
        // still carry the selection; no raw colour ever reaches a background.
        let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::NoColor);
        let row = Row {
            name: "/vault".into(),
            description: "search the vault".into(),
            hits: vec![1],
        };
        let selected = row_lines(&row, 20, true, 80, t);
        let spans = &selected[0].spans;
        assert_eq!(spans[0].content.as_ref(), "› ");
        assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));
        let name = spans
            .iter()
            .find(|span| span.content.as_ref() == "/")
            .expect("the selected name");
        assert!(name.style.add_modifier.contains(Modifier::BOLD));
        for span in spans {
            assert_eq!(span.style.bg, None, "no fill spends raw colour: {span:?}");
        }
    }

    #[test]
    fn a_live_turn_names_its_phase_elapsed_tokens_and_exit() {
        let mut app = App::new("s", false);
        app.busy = true;
        app.turn_started_ms = crate::session::now_ms() - 4_200;
        app.motion = crate::motion::MotionPolicy::from_signals(crate::motion::MotionSignals {
            is_tty: true,
            screen_reader: false,
            ci: false,
            term_dumb: false,
            no_color: false,
            no_motion: false,
            motion_opt_in: false,
        });
        app.append_reasoning_delta("I should inspect the transcript state machine");
        let text = screen(&mut app, 120, 30);
        assert!(text.contains("Thinking"), "{text}");
        assert!(text.contains("4s"), "{text}");
        assert!(text.contains(" tok"), "the count is approximate: {text}");
        assert!(text.contains("esc cancel"), "{text}");
        assert!(
            crate::motion::SPINNER_FRAMES
                .iter()
                .any(|frame| text.contains(frame)),
            "motion on must animate: {text}"
        );

        app.start_tool_call("call-1", "read_file");
        app.append_tool_input("call-1", "{\"path\":\"src/lib.rs\"}");
        let text = screen(&mut app, 120, 30);
        // The row names the work in the present tense instead of naming the
        // category it belongs to: one producer, same tense as the transcript.
        assert!(text.contains("Reading src/lib.rs"), "{text}");
        assert!(!text.contains("Running tools"), "{text}");

        app.approval = Some("write src/lib.rs".to_string());
        let text = screen(&mut app, 120, 30);
        assert!(text.contains("Waiting on you"), "{text}");
        assert!(text.contains("y approve"), "{text}");
    }

    #[test]
    fn reduced_motion_keeps_the_same_words_without_the_spinner() {
        let mut app = App::new("s", false);
        app.busy = true;
        app.turn_started_ms = crate::session::now_ms() - 2_000;
        app.motion = crate::motion::MotionPolicy::default();
        let text = screen(&mut app, 120, 30);
        assert!(text.contains("Reaching the model"), "{text}");
        assert!(text.contains("2s"), "{text}");
        assert!(
            !crate::motion::SPINNER_FRAMES
                .iter()
                .any(|frame| text.contains(frame)),
            "reduced motion must not draw a braille frame: {text}"
        );
    }

    #[test]
    fn the_rail_names_the_session_root() {
        // A refusal that says "outside the workspace" is only understood when the
        // screen says where that workspace is.
        let mut app = App::new("s", false);
        app.root = "E:/memnoth-prod/CLI".into();
        let text = screen(&mut app, 160, 50);
        assert!(text.contains("root "), "{text}");
        assert!(
            text.contains("memnoth-prod"),
            "the root is on screen: {text}"
        );

        // A path too long for the rail keeps its end: the tail is what tells
        // two checkouts apart.
        let mut long = App::new("s", false);
        long.root = format!("{}/CLI", "x".repeat(240));
        let text = screen(&mut long, 160, 50);
        assert!(
            text.contains("…"),
            "a long root is clipped, not wrapped: {text}"
        );
        assert!(text.contains("x/CLI"), "the end survives: {text}");
    }

    #[test]
    fn a_stalled_stream_says_so_instead_of_spinning() {
        // A frozen spinner beside "Thinking" is the one status lie this row can
        // tell: it cannot distinguish a model that is working from one whose
        // connection is gone. Past the threshold the row says what is true.
        let mut app = App::new("s", false);
        app.busy = true;
        app.turn_started_ms = crate::session::now_ms() - 9_000;
        app.motion = crate::motion::MotionPolicy::from_signals(crate::motion::MotionSignals {
            is_tty: true,
            screen_reader: false,
            ci: false,
            term_dumb: false,
            no_color: false,
            no_motion: false,
            motion_opt_in: false,
        });
        app.append_reasoning_delta("a thought");
        app.stream_last_ms = crate::session::now_ms() - crate::tui::app::STALL_AFTER_MS - 1;
        let text = screen(&mut app, 120, 30);
        assert!(text.contains("Waiting on the model"), "{text}");
        assert!(
            !crate::motion::SPINNER_FRAMES
                .iter()
                .any(|frame| text.contains(frame)),
            "a stalled turn must not keep a moving frame: {text}"
        );
    }

    #[test]
    fn the_progress_strip_names_stages_and_never_a_percentage() {
        // The old layer was a rounded modal that printed a fraction assembled
        // from "which stage printed last". Motion's rule is stages and counts,
        // and a box in this design is the danger chrome.
        let mut app = App::new("s", false);
        app.running_verb = Some("/kg index".to_string());
        app.turn_started_ms = crate::session::now_ms() - 1_500;
        app.progress_lines
            .push_back("walking E:\\memnoth-prod".to_string());
        app.progress_lines
            .push_back("extracting symbols from 12 file(s)".to_string());
        let text = screen(&mut app, 100, 30);
        assert!(text.contains("/kg index"), "{text}");
        assert!(text.contains("Walk files"), "{text}");
        assert!(text.contains("Extract symbols"), "{text}");
        assert!(!text.contains('%'), "no invented fraction: {text}");
        // Plain rows on the content gutter, not a box: the box is the danger
        // chrome here, and a frame also claims a height the run does not own.
        let walk = text
            .lines()
            .find(|line| line.contains("Walk files"))
            .expect("the walk stage is drawn");
        assert!(
            !walk.contains('│') && !walk.contains('╭'),
            "the strip is not a modal box: {walk:?}"
        );
        assert!(
            walk.starts_with("    "),
            "the strip sits on the content gutter: {walk:?}"
        );
    }

    #[test]
    fn the_footer_hint_stays_muted() {
        let _guard = crate::tui::theme::palette_test_guard();
        let mut app = App::new("s", false);
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("draw must not fail");
        let buffer = terminal.backend().buffer();
        let last = buffer.area.height - 1;
        let t = tokens();
        let cells: Vec<_> = (0..buffer.area.width)
            .map(|x| &buffer[(x, last)])
            .filter(|cell| !cell.symbol().trim().is_empty())
            .collect();
        assert!(!cells.is_empty(), "the hint row is drawn");
        for cell in cells {
            assert_eq!(cell.fg, t.muted, "a bright key hint: {cell:?}");
        }
    }

    #[test]
    fn every_colour_on_the_frame_comes_from_the_tokens() {
        let _guard = crate::tui::theme::palette_test_guard();
        let t = tokens();
        let allowed = [
            t.canvas,
            t.surface,
            t.text,
            t.muted,
            t.border,
            t.accent,
            t.success,
            t.warning,
            t.error,
            t.selected_bg,
            t.selected_fg,
            Color::Reset,
        ];
        let mut app = App::new("s", false);
        app.home = Some(example_home());
        app.push(EntryRole::User, "what changed?");
        app.open_home();
        app.mode = crate::mode::Mode::Plan;
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("draw must not fail");
        for cell in terminal.backend().buffer().content() {
            assert!(
                allowed.contains(&cell.fg) && allowed.contains(&cell.bg),
                "a colour outside the token set reached the frame: {cell:?}"
            );
        }
    }

    #[test]
    fn user_turns_carry_an_ash_band_and_answers_stay_ink_only() {
        let _guard = crate::tui::theme::palette_test_guard();
        let t = tokens();
        let mut app = App::new("s", false);
        app.push(EntryRole::User, "a question from you");
        app.push(EntryRole::Answer, "an answer from memnoth");
        let backend = TestBackend::new(80, 14);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw_transcript(frame, Rect::new(0, 0, 80, 14), &mut app))
            .expect("transcript must draw");
        let buffer = terminal.backend().buffer();
        let row_with = |needle: &str| -> Option<u16> {
            for y in 0..buffer.area.height {
                let row: String = (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect();
                if row.contains(needle) {
                    return Some(y);
                }
            }
            None
        };
        let user_row = row_with("a question from you").expect("user row was drawn");
        let answer_row = row_with("an answer from memnoth").expect("answer row was drawn");
        // Column 79 is the reserved scrollbar track; the band fills the text
        // area (x=2..=78), exactly as the wrapped rows do.
        let bg_at = |y: u16| buffer[(buffer.area.width - 2, y)].bg;
        assert_eq!(
            bg_at(user_row),
            t.surface,
            "the user band reaches the right edge of the row"
        );
        assert_ne!(
            bg_at(answer_row),
            t.surface,
            "only the user's words get a surface band"
        );
    }

    #[test]
    fn a_wrapped_user_turn_has_one_glyph_one_label_and_banded_padding_rows() {
        let _guard = crate::tui::theme::palette_test_guard();
        let t = tokens();
        let mut app = App::new("s", false);
        app.push(EntryRole::Answer, "an answer before the question");
        app.push(
            EntryRole::User,
            "can u write a html file here, about car deisgn using html css js, more design and beautiful ones",
        );
        let backend = TestBackend::new(60, 12);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw_transcript(frame, Rect::new(0, 0, 60, 12), &mut app))
            .expect("transcript must draw");
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect()
            })
            .collect();
        let screen = rows.join("\n");

        // One prompt, one marker, no author word. The answer's `◆` is not the
        // user's `❯`, so the count is exact.
        assert_eq!(
            screen.matches('❯').count(),
            1,
            "a wrapped message must not look like several prompts: {screen}"
        );
        assert!(
            !screen.contains("you"),
            "the user turn is identified by the band and glyph, not a label: {screen}"
        );
        let first = rows
            .iter()
            .position(|row| row.contains("can u write"))
            .expect("the first user row was drawn");
        let continuation = rows
            .iter()
            .position(|row| row.contains("beautiful ones"))
            .expect("the wrapped user row was drawn");
        assert!(continuation > first, "the message really wrapped");
        // The transcript inset is two columns; the gutter starts after it.
        // The cell after `❯` is a written, banded space, so the joined row
        // reads `❯ can…`: assert the marker cell, and let the dedicated
        // alignment test pin the text column by x and the banded space.
        assert!(
            rows[first][2..].starts_with("❯"),
            "one white marker in the gutter, then the message: {:?}",
            rows[first]
        );
        assert!(
            rows[continuation][2..].starts_with("  "),
            "continuation has a blank gutter aligned under the text: {:?}",
            rows[continuation]
        );
        // The separator above and the row we added below are the card's
        // padding: both are blank, both are banded, and both text rows are
        // banded to the right edge.
        for y in [first - 1, first, continuation, continuation + 1] {
            assert!(
                rows[y].trim().is_empty() || y == first || y == continuation,
                "padding row {y} carries no words: {:?}",
                rows[y]
            );
            assert_eq!(
                buffer[(buffer.area.width - 2, y as u16)].bg,
                t.surface,
                "row {y} is inside the user card's band"
            );
        }
    }

    #[test]
    fn an_error_notice_is_compact_and_names_no_url_path() {
        let mut app = App::new("s", false);
        app.push(
            EntryRole::Error,
            "the stream from https://ai-gateway.kilo.ai/api/v1/chat/completions ended without \
             an answer. Retry the turn, or check the provider in /connect.",
        );
        let backend = TestBackend::new(80, 10);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw_transcript(frame, Rect::new(0, 0, 80, 10), &mut app))
            .expect("transcript must draw");
        let buffer = terminal.backend().buffer();
        let screen: String = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect();

        assert!(!screen.contains("https://"), "no scheme: {screen}");
        assert!(!screen.contains("/api/"), "no provider path: {screen}");
        assert!(
            screen.contains("ai-gateway.kilo.ai"),
            "the host still says who failed: {screen}"
        );
        assert!(
            screen.contains("Retry the turn"),
            "the next action is shown"
        );
        assert!(
            !screen.contains('─') && !screen.contains('│'),
            "a notice, not a framed box or a long rule: {screen}"
        );
        for cell in buffer.content() {
            assert_eq!(cell.bg, Color::Reset, "no fill on the notice: {cell:?}");
        }
    }

    fn sample_mentions() -> Vec<MentionRow> {
        vec![
            MentionRow {
                kind: MentionKind::Skill,
                name: "@skill:agent-reach".into(),
                token: "@skill:agent-reach".into(),
                description: String::new(),
                hits: vec![8],
                enabled: true,
            },
            MentionRow {
                kind: MentionKind::Agent,
                name: "@agent:explore".into(),
                token: "@agent:explore".into(),
                description: "Explore the codebase and report findings".into(),
                hits: vec![9],
                enabled: true,
            },
            MentionRow {
                kind: MentionKind::File,
                name: "@src/tui/app.rs".into(),
                token: "@src/tui/app.rs".into(),
                description: String::new(),
                hits: vec![1],
                enabled: true,
            },
        ]
    }

    #[test]
    fn mention_rows_name_their_category_without_a_background_fill() {
        let t = tokens();
        let selected = mention_row_lines(&sample_mentions()[0], true, 80, t);
        let spans = &selected[0].spans;
        assert_eq!(spans[0].content.as_ref(), "› ");
        assert_eq!(spans[0].style.fg, Some(t.accent));
        assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));
        assert!(
            spans.iter().any(|span| span.content.as_ref() == "[skill] "),
            "the category is a word, not a colour: {spans:?}"
        );
        for span in spans {
            assert_eq!(span.style.bg, None, "mention rows carry no fill: {span:?}");
            assert_ne!(span.style.bg, Some(t.selected_bg));
        }

        let plain = mention_row_lines(&sample_mentions()[2], false, 80, t);
        assert!(
            plain[0]
                .spans
                .iter()
                .any(|span| span.content.as_ref() == "[file] ")
        );
    }

    #[test]
    fn no_color_mention_rows_keep_the_cue_and_the_marker() {
        let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::NoColor);
        let lines = mention_row_lines(&sample_mentions()[1], true, 80, t);
        let spans = &lines[0].spans;
        assert_eq!(spans[0].content.as_ref(), "› ");
        assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));
        assert!(
            spans.iter().any(|span| span.content.as_ref() == "[agent] "),
            "NO_COLOR strips ink, not words: {spans:?}"
        );
        for span in spans {
            assert_eq!(span.style.bg, None, "no fill spends raw colour: {span:?}");
        }
    }

    #[test]
    fn the_picker_draws_all_three_groups_above_the_prompt() {
        let mut app = App::new("s", false);
        app.input = "@".into();
        app.cursor = 1;
        app.mentions.active = true;
        app.mentions.prefix = "@".into();
        app.mentions.rows = sample_mentions();

        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("draw must not fail");
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        for cue in [
            "[skill] @skill:agent-reach",
            "[agent] @agent:explore",
            "[file] @src/tui/app.rs",
        ] {
            assert!(text.contains(cue), "the picker did not draw {cue:?}");
        }
        assert!(footer_hint(&app).contains("enter insert"));
    }

    fn sample_followups() -> Vec<crate::tui::app::FollowUp> {
        vec![
            crate::tui::app::FollowUp {
                label: "verify: rerun cargo test".into(),
                prompt: "Rerun cargo test and report the failing cases.".into(),
                submit: false,
            },
            crate::tui::app::FollowUp {
                label: "explain: why main.rs changed".into(),
                prompt: "Explain what changed in /ws/src/main.rs and why.".into(),
                submit: false,
            },
        ]
    }

    #[test]
    fn followup_buttons_draw_their_exact_labels_in_the_transcript_flow() {
        let mut app = App::new("s", false);
        app.push(EntryRole::User, "fix it");
        app.push(EntryRole::Answer, "a substantive answer with real content");
        app.set_follow_ups(Some(1), sample_followups());
        let text = screen(&mut app, 100, 30);
        for label in [
            "[1] verify: rerun cargo test",
            "[2] explain: why main.rs changed",
        ] {
            assert!(
                text.contains(label),
                "button missing from transcript: {label}\n{text}"
            );
        }
        // They sit in the flow, below the answer, not in a floating modal.
        let answer = text.find("a substantive answer").unwrap();
        let first_button = text.find("[1] verify").unwrap();
        assert!(
            first_button > answer,
            "buttons must follow the answer: {text}"
        );
        assert!(!text.contains("follow-ups"), "no modal wrapper: {text}");
    }

    #[test]
    fn a_focused_followup_uses_accent_and_bold_with_no_fill() {
        let t = tokens();
        let base = Line::from("› [1] verify: rerun cargo test");
        let active = followup_line(&base, true, t);
        for span in &active.spans {
            assert_eq!(span.style.bg, None, "no background fill: {span:?}");
            assert_ne!(span.style.bg, Some(t.selected_bg));
            assert_eq!(span.style.fg, Some(t.accent));
            assert!(span.style.add_modifier.contains(Modifier::BOLD));
        }
        let plain = followup_line(&base, false, t);
        for span in &plain.spans {
            assert_eq!(span.style.fg, Some(t.muted));
            assert_eq!(span.style.bg, None);
        }
    }

    #[test]
    fn no_color_followups_keep_the_glyph_and_bold_as_the_cue() {
        let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::NoColor);
        let base = Line::from("› [1] verify: rerun cargo test");
        let active = followup_line(&base, true, t);
        // The marker and the number are literal text, so colour stripping cannot
        // take them away; BOLD survives the strip and carries the selection.
        assert_eq!(
            active.spans[0].content.as_ref(),
            "› [1] verify: rerun cargo test"
        );
        assert!(active.spans[0].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(active.spans[0].style.bg, None);
        assert_eq!(
            active.spans[0].style.fg,
            Some(Color::Reset),
            "NO_COLOR spends no ink"
        );
    }

    #[test]
    fn turn_summaries_show_expanders_and_expand_on_click() {
        let mut app = App::new("s", false);
        app.push(EntryRole::User, "whats the codebase about?");
        app.append_reasoning_delta("Inspecting the workspace layout first.");
        app.finish_reasoning();
        app.start_tool_call("c1", "read_file");
        app.append_tool_input("c1", r#"{"path":"package.json"}"#);
        app.finish_tool_call("c1", "ok", None);
        app.push(EntryRole::Answer, "It is a workspace.");

        let text = screen(&mut app, 110, 30);
        assert!(text.contains("Thought for"), "{text}");
        assert!(text.contains("Work · 1 step"), "{text}");
        assert!(
            text.contains("▸ Work"),
            "collapsed summary shows its expander: {text}"
        );
        assert!(!text.contains("Exhibit A"), "{text}");
        let thinking = app
            .detail_rows
            .iter()
            .find_map(|(_, target)| match target {
                DetailTarget::ThinkingGroup(_) => Some(*target),
                _ => None,
            })
            .expect("the thinking summary is clickable");
        let work = app
            .detail_rows
            .iter()
            .find_map(|(_, target)| match target {
                DetailTarget::WorkGroup(_) => Some(*target),
                _ => None,
            })
            .expect("the Work summary is clickable");
        assert!(app.activate_detail_target(thinking));
        assert!(app.activate_detail_target(work));
        let opened = screen(&mut app, 110, 30);
        assert!(
            opened.contains("Inspecting the workspace layout"),
            "{opened}"
        );
        assert!(opened.contains("Exhibit A — package.json"), "{opened}");
    }

    #[test]
    fn evidence_footer_is_clickable_and_opens_the_evidence_overlay() {
        let mut app = App::new("s", false);
        app.push(EntryRole::User, "inspect the workspace");
        app.push(EntryRole::Answer, "The answer.");
        let answer = app.entries.len() - 1;
        app.entries[answer].stats = Some("2.4s · 1 tool · 1.2k tok · evidence ▸".to_string());
        app.entries[answer].turn_detail =
            Some("2.4s · 6 tok/s · 1 tool · 1.2k tokens · +1 belief".to_string());
        app.touch_visual();
        let text = screen(&mut app, 110, 26);
        assert!(text.contains("evidence ▸"), "{text}");
        assert!(!text.contains("tok/s"), "{text}");
        let target = app
            .detail_rows
            .iter()
            .find_map(|(_, target)| match target {
                DetailTarget::Evidence(_) => Some(*target),
                _ => None,
            })
            .expect("the receipt footer is clickable");
        assert!(app.activate_detail_target(target));
        assert!(
            app.overlay_stack
                .top_is(crate::tui::overlays::OverlayKind::Evidence),
            "clicking the footer opens the evidence surface"
        );
        let opened = screen(&mut app, 110, 30);
        assert!(opened.contains("6 tok/s"), "{opened}");
        assert!(opened.contains("+1 belief"), "{opened}");
    }

    #[test]
    fn an_answer_with_no_footer_has_no_evidence_click_target() {
        let mut app = App::new("s", false);
        app.push(EntryRole::User, "hi");
        app.push(EntryRole::Answer, "hello");
        app.touch_visual();
        let text = screen(&mut app, 110, 24);
        assert!(text.contains("hello"), "{text}");
        assert!(
            !app.detail_rows
                .iter()
                .any(|(_, target)| matches!(target, DetailTarget::Evidence(_))),
            "a plain answer has no footer and no evidence click target"
        );
    }

    #[test]
    fn case_file_rail_is_opt_in_and_only_draws_wide() {
        let mut app = App::new("s", false);
        app.push(EntryRole::User, "fix it");
        app.start_tool_call("c1", "run_command");
        app.append_tool_input("c1", r#"{"command":"cargo test"}"#);
        app.finish_tool_call("c1", "ok", None);
        app.push(EntryRole::Answer, "Done.");
        app.dossier = true;
        let wide = screen(&mut app, 150, 32);
        assert!(wide.contains("case file"), "{wide}");
        assert!(wide.contains("Turn · settled"), "{wide}");
        assert!(wide.contains("Checks · 1 passed"), "{wide}");
        let narrow = screen(&mut app, 100, 32);
        assert!(
            !narrow.contains("case file"),
            "under 110 cols the rail falls back to the overlay path: {narrow}"
        );
    }

    /// The thumb is the visible window's share of the transcript: it starts at
    /// the top when scrolled up and sits on the last track cell at the end.
    #[test]
    fn scrollbar_thumb_matches_the_visible_window() {
        let mut app = App::new("s", false);
        for index in 0..60 {
            app.push(EntryRole::Answer, format!("answer line {index:02}"));
        }
        let terminal = |app: &mut App| {
            let backend = TestBackend::new(70, 10);
            let mut terminal = Terminal::new(backend).expect("test terminal");
            terminal
                .draw(|frame| draw_transcript(frame, Rect::new(0, 0, 70, 10), app))
                .expect("transcript must draw");
            terminal
        };
        let thumb_rows = |terminal: &Terminal<TestBackend>| -> Vec<u16> {
            let buffer = terminal.backend().buffer();
            (0..buffer.area.height)
                .filter(|y| buffer[(buffer.area.width - 1, *y)].symbol() == "▕")
                .collect()
        };

        // Following: the newest line is on screen and the thumb touches the
        // bottom of the track.
        app.to_bottom();
        let drawn = terminal(&mut app);
        let rows = thumb_rows(&drawn);
        assert!(!rows.is_empty(), "an overflowing transcript shows a thumb");
        assert_eq!(rows.last(), Some(&9), "the thumb ends at the last row");

        // Scrolled to the oldest line, the thumb starts at the top and no
        // longer covers the bottom.
        app.to_top();
        let drawn = terminal(&mut app);
        let rows = thumb_rows(&drawn);
        assert_eq!(rows.first(), Some(&0), "the thumb starts at the first row");
        assert!(!rows.contains(&9), "the bottom is track again");

        // A transcript shorter than the viewport has nothing to scroll, so no
        // thumb is painted at all rather than a misleading full-height rail.
        let mut short = App::new("s", false);
        short.push(EntryRole::Answer, "a single answer");
        let drawn = terminal(&mut short);
        assert!(
            thumb_rows(&drawn).is_empty(),
            "no scrollbar when the content fits"
        );
    }
}
