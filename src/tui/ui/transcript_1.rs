/// Commands a completion list may show at once. Five is the most that can be
/// read at a glance; past that the eye stops scanning and starts reading, which
/// is what the filter is for.
const MAX_ROWS: usize = 5;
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
/// Whether the narrow layout has room for the dedicated context strip.
fn context_strip_row(app: &App, width: u16, height: u16) -> u16 {
    u16::from(
        !app.home_showing()
            && width < CONTEXT_MIN_WIDTH
            && height >= CONTEXT_STRIP_MIN_HEIGHT
            && context_has_data(app),
    )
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
