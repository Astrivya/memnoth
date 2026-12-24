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
