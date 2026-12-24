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
