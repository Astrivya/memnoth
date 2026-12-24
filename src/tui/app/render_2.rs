impl App {
    /// Build the wrapped transcript. Only called on a cache miss; everything
    /// that decides what a row says lives here and nowhere else.
    fn build_visual_lines(&self, width: usize) -> Vec<VisualLine> {
        // Every row is drawn after a [`GUTTER`]-wide glyph, so the text may only
        // use what is left of the pane. Wrapping to the full width let the
        // terminal re-wrap the last word onto a line of its own.
        let width = width.saturating_sub(GUTTER).max(1);
        let mut out = Vec::new();
        let mut seen_thinking: std::collections::HashSet<(usize, usize)> =
            std::collections::HashSet::new();
        let mut seen_work: std::collections::HashSet<(usize, usize)> =
            std::collections::HashSet::new();
        let mut seen_focus: std::collections::HashSet<(usize, usize)> =
            std::collections::HashSet::new();
        for (index, entry) in self.entries.iter().enumerate() {
            let turn = self.turn_range(index);
            if self.detail_mode == DetailMode::Focus
                && (entry.role == EntryRole::Thinking || Self::is_work_role(entry.role))
            {
                if seen_focus.insert(turn) {
                    self.push_focus_group(&mut out, width, index);
                }
                continue;
            }
            if entry.role == EntryRole::Compaction {
                if out.last().is_some_and(|row| row.1.width() > 0) {
                    push_air(&mut out);
                }
                let t = crate::tui::theme::tokens();
                let now = crate::session::now_ms();
                let head = if entry.live {
                    format!(
                        "Compacting · {}",
                        format_agent_duration(now.saturating_sub(entry.at_ms).max(0))
                    )
                } else if let Some(stats) = entry.stats.as_deref().filter(|stats| !stats.is_empty())
                {
                    format!("Compaction · {stats}")
                } else {
                    "Compaction".to_string()
                };
                out.push((
                    EntryRole::Compaction,
                    ratatui::text::Line::from(head),
                    true,
                    None,
                    Some(index),
                    Some(DetailTarget::Entry(index)),
                ));
                if entry.live {
                    if let Some(detail) = entry
                        .tool_detail
                        .as_deref()
                        .map(str::trim)
                        .filter(|detail| !detail.is_empty())
                    {
                        let line = ratatui::text::Line::from(ratatui::text::Span::styled(
                            detail.to_string(),
                            ratatui::style::Style::default()
                                .fg(t.muted)
                                .add_modifier(ratatui::style::Modifier::ITALIC),
                        ));
                        out.push((EntryRole::Compaction, line, false, None, Some(index), None));
                    }
                } else if !entry.text.trim().is_empty() {
                    let rendered = crate::tui::markdown::lines(entry.text.trim(), width);
                    let total = rendered.len();
                    let collapsed = !entry.expanded && total > COMPACTION_PREVIEW_LINES;
                    let keep = if collapsed {
                        COMPACTION_PREVIEW_LINES
                    } else {
                        total
                    };
                    for line in rendered.into_iter().take(keep) {
                        out.push((EntryRole::Compaction, line, false, None, Some(index), None));
                    }
                    if collapsed {
                        let remaining = total - keep;
                        let line = ratatui::text::Line::from(ratatui::text::Span::styled(
                            format!("… {remaining} more lines · click or o to expand"),
                            ratatui::style::Style::default().fg(t.muted),
                        ));
                        out.push((
                            EntryRole::Compaction,
                            line,
                            false,
                            None,
                            Some(index),
                            Some(DetailTarget::Entry(index)),
                        ));
                    }
                }
                let next_is_user = self
                    .entries
                    .get(index + 1)
                    .is_some_and(|next| next.role == EntryRole::User);
                if index + 1 < self.entries.len() && !next_is_user {
                    push_air(&mut out);
                }
                continue;
            }
            if entry.role == EntryRole::Agent {
                if out.last().is_some_and(|row| row.1.width() > 0) {
                    push_air(&mut out);
                }
                let t = crate::tui::theme::tokens();
                let role_name = agent_display_name(entry.tool_name.as_deref().unwrap_or("agent"));
                let now = crate::session::now_ms();
                let head = if entry.live {
                    format!(
                        "{role_name} working · {}",
                        format_agent_duration(now.saturating_sub(entry.at_ms).max(0))
                    )
                } else {
                    let state = if entry.agent_failed {
                        "failed"
                    } else {
                        "finished"
                    };
                    match entry.stats.as_deref().filter(|stats| !stats.is_empty()) {
                        Some(stats) => format!("{role_name} {state} · {stats}"),
                        None => format!("{role_name} {state}"),
                    }
                };
                out.push((
                    EntryRole::Agent,
                    ratatui::text::Line::from(head),
                    true,
                    None,
                    Some(index),
                    Some(DetailTarget::Entry(index)),
                ));
                let task = entry.text.trim();
                if !task.is_empty() {
                    for chunk in wrap_text(task, width) {
                        let line = ratatui::text::Line::from(ratatui::text::Span::styled(
                            chunk,
                            ratatui::style::Style::default().fg(t.muted),
                        ));
                        out.push((EntryRole::Agent, line, false, None, Some(index), None));
                    }
                }
                if entry.live {
                    if let Some(activity) = entry
                        .tool_detail
                        .as_deref()
                        .map(str::trim)
                        .filter(|activity| !activity.is_empty() && *activity != "delegated")
                    {
                        let line = ratatui::text::Line::from(ratatui::text::Span::styled(
                            format!("· {}", clip_plain(activity, width.saturating_sub(3).max(8))),
                            ratatui::style::Style::default()
                                .fg(t.muted)
                                .add_modifier(ratatui::style::Modifier::ITALIC),
                        ));
                        out.push((EntryRole::Agent, line, false, None, Some(index), None));
                    }
                } else if entry.expanded
                    && let Some(detail) = entry
                        .tool_detail
                        .as_deref()
                        .map(str::trim)
                        .filter(|detail| !detail.is_empty())
                {
                    for chunk in wrap_text(detail, width.saturating_sub(2)) {
                        let line = ratatui::text::Line::from(ratatui::text::Span::styled(
                            format!("  {chunk}"),
                            ratatui::style::Style::default().fg(t.muted),
                        ));
                        out.push((EntryRole::Agent, line, false, None, Some(index), None));
                    }
                }
                let next_is_user = self
                    .entries
                    .get(index + 1)
                    .is_some_and(|next| next.role == EntryRole::User);
                if index + 1 < self.entries.len() && !next_is_user {
                    push_air(&mut out);
                }
                continue;
            }
            if entry.role == EntryRole::Thinking {
                if seen_thinking.insert(turn) {
                    let indices = self.turn_group_indices(index, TurnGroupKind::Thinking);
                    self.push_thinking_group(&mut out, width, &indices);
                }
                continue;
            }
            if Self::is_work_role(entry.role) {
                if seen_work.insert(turn) {
                    let indices = self.turn_group_indices(index, TurnGroupKind::Work);
                    self.push_work_group(&mut out, width, &indices);
                }
                continue;
            }
            // A user turn opens with a blank visual line. It is the top padding
            // of the ash card, not a rule and not a glyph: a `❯` on an empty
            // row would read as a second prompt. The trailing padding is added
            // after the message's rows, so both pads are real visual lines and
            // the viewport, follow and hit-test math stay exact.
            if entry.role == EntryRole::User {
                // One unbanded row of air at the end of the previous turn,
                // mirroring the gap below this card: without it the last
                // answer/info line sits directly on the card's grey top pad.
                // A previous user turn already ends with that gap after its
                // card, so consecutive prompts do not double it. The banded
                // top pad itself is unconditional, so even the first card of
                // a transcript is padded instead of sitting flush at the top.
                if index > 0 && self.entries[index - 1].role != EntryRole::User {
                    push_air(&mut out);
                }
                out.push((
                    EntryRole::User,
                    ratatui::text::Line::from(""),
                    false,
                    None,
                    None,
                    None,
                ));
            }
            if entry.role == EntryRole::Error {
                // A compact notice, not a stack trace: the host it failed on,
                // then the next action. No URL path reaches the screen.
                let lines = error_display_lines(&entry.text, width);
                for (position, line) in lines.into_iter().enumerate() {
                    out.push((
                        EntryRole::Error,
                        line,
                        position == 0,
                        None,
                        Some(index),
                        None,
                    ));
                }
                continue;
            }
            // One unbanded row of air between the activity stack and the
            // answer it produced. Thinking and Work are metadata; the reply is
            // the artifact and starts after a breath, never on its glyph.
            if entry.role == EntryRole::Answer
                && out.last().is_some_and(|row| row.1.width() > 0)
                && out.last().is_some_and(|row| {
                    matches!(
                        row.0,
                        EntryRole::Thinking
                            | EntryRole::Tool
                            | EntryRole::ToolDone
                            | EntryRole::ToolFailed
                            | EntryRole::ToolInterrupted
                            | EntryRole::Agent
                            | EntryRole::Error
                    )
                })
            {
                push_air(&mut out);
            }
            let text = entry.text.clone();
            // An answer is markdown and is rendered as such: headings without
            // their hashes, bullets with a hanging indent, code without its
            // backticks. A prompt or an info row is text the person typed or
            // the session printed, so it is wrapped and never reinterpreted.
            let rendered: Vec<ratatui::text::Line<'static>> = match entry.role {
                EntryRole::Answer | EntryRole::Info => crate::tui::markdown::lines(&text, width),
                _ => wrap_text(&text, width)
                    .into_iter()
                    .map(ratatui::text::Line::from)
                    .collect(),
            };
            let is_answer = entry.role == EntryRole::Answer;
            let stats = if !entry.live {
                entry.stats.clone()
            } else {
                None
            };
            for (position, line) in rendered.into_iter().enumerate() {
                // No trailing caret on the last line: while streaming it reads
                // as a stray block at the end of the person's text, and if a
                // live flag ever outlives its turn it stays there forever.
                // Motion lives in the gutter glyphs instead.
                out.push((entry.role, line, position == 0, None, Some(index), None));
            }
            // Close the user's card with the same blank padded row that opened
            // it. It carries no glyph and no author word — only space inside
            // the band — and it is counted like any other visual line.
            if entry.role == EntryRole::User {
                out.push((
                    EntryRole::User,
                    ratatui::text::Line::from(""),
                    false,
                    None,
                    None,
                    None,
                ));
            }
            // One unbanded row of air after the user's card. Without it the
            // next reasoning header sits directly on the surface band and the
            // turn reads as one dense block. When the next entry is another
            // user turn (a steer), suppress it: the two cards' banded pads
            // already separate them, and an unbanded row between would slit
            // the band in two.
            let next_is_user = self
                .entries
                .get(index + 1)
                .is_some_and(|next| next.role == EntryRole::User);
            if entry.role == EntryRole::User && !next_is_user {
                push_air(&mut out);
            }
            // The pace line belongs to the answer, not to the session. Give it
            // its own row of air so the answer is not followed immediately by
            // a second line of numbers. The next user's leading blank closes
            // the gap before their card.
            if is_answer && let Some(stats) = stats {
                push_air(&mut out);
                out.push((
                    EntryRole::Info,
                    ratatui::text::Line::from(stats),
                    false,
                    None,
                    None,
                    Some(DetailTarget::Evidence(index)),
                ));
            }
            // Concrete follow-ups live in the transcript flow, directly under
            // the answer they belong to. They are data, not widgets: one row
            // per button, so scrolling and mouse hit-testing stay exact.
            if is_answer
                && let Some((_owner, items)) =
                    self.follow_ups.iter().find(|(owner, _)| *owner == index)
            {
                if !items.is_empty() {
                    // One row of air before the buttons so they read as a
                    // separate offer, not as more answer text.
                    push_air(&mut out);
                }
                for (position, item) in items.iter().enumerate() {
                    let focused = self.follow_up_focus == Some(position);
                    let marker = if focused { "▸" } else { " " };
                    let prefix = format!("{marker} [{}] ", position + 1);
                    let avail = width.saturating_sub(prefix.chars().count()).max(1);
                    // Long labels wrap under the label text instead of
                    // truncating at the pane edge; every wrapped line keeps
                    // the button index for hit-testing.
                    for (chunk_at, chunk) in wrap_text(&item.label, avail).into_iter().enumerate() {
                        let indent = if chunk_at == 0 {
                            prefix.clone()
                        } else {
                            " ".repeat(prefix.chars().count())
                        };
                        let text = ratatui::text::Line::from(format!("{indent}{chunk}"));
                        out.push((EntryRole::Info, text, false, Some(position), None, None));
                    }
                }
            }
        }
        out
    }

}
