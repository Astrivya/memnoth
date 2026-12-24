/// The narrowest window that can carry the context pane. Below this its share
/// of the width is a sliver that stacks one word per line, which reads worse
/// than not having it: the transcript takes the whole frame instead.
const CONTEXT_MIN_WIDTH: u16 = 88;
/// At or above this height a narrow terminal gives the context meter its own
/// one-row strip above the composer; below it the percentage joins the footer
/// so no transcript row is spent on it.
const CONTEXT_STRIP_MIN_HEIGHT: u16 = 30;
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
