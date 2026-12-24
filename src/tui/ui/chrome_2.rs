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
