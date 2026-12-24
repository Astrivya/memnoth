/// A selected row is ink, not a fill: accent foreground plus bold, so no orange
/// band covers the text. The literal `›` pointer stays its own cue; under
/// NO_COLOR reverse video carries the meaning without asking for colour.
fn selection(t: Tokens) -> Style {
    if t.colored() {
        Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().add_modifier(Modifier::REVERSED)
    }
}
/// State words are drawn literally; colour is a redundant second cue only.
fn state_color(state: &str, t: Tokens) -> Color {
    match state {
        "waiting" | "orphaned" | "failed" | "parked" => t.error,
        "running" | "starting" | "queued" => t.text,
        "done" | "completed" => t.success,
        _ => t.muted,
    }
}
/// Compact state mark that rides beside the literal state word. Colour is
/// redundant; the glyph and the word carry the meaning in plain terminals.
fn state_glyph(state: &str) -> &'static str {
    match state {
        "waiting" => "!",
        "orphaned" => "?",
        "failed" => "×",
        "running" => "●",
        "starting" => "◐",
        "queued" => "○",
        "parked" => "‖",
        "done" | "completed" => "✓",
        "stopped" => "■",
        _ => "·",
    }
}
/// One subtle kind mark merged into the title column, never its own dead
/// column: run, shell command, or an action this surface can start.
fn kind_glyph(kind: WorkKind) -> &'static str {
    match kind {
        WorkKind::Run => "◆",
        WorkKind::Command => "❯",
        WorkKind::Action => "+",
    }
}
/// Build one single-line row. Returns whether the inline detail was clipped so
/// the caller can show the full description as a quiet second line directly
/// beneath the selected row.
fn row_line(row: &WorkRow, selected: bool, avail: usize, t: Tokens) -> (Line<'static>, bool) {
    let pointer = if selected { "› " } else { "  " };
    let pointer_style = if selected {
        selection(t)
    } else {
        Style::default()
    };
    let indent_width = row.depth * 2;
    let base = 2 + indent_width + 2;

    let state_mark = if row.state.is_empty() {
        ""
    } else {
        state_glyph(&row.state)
    };
    let state_len = if row.state.is_empty() {
        0
    } else {
        2 + state_mark.chars().count() + 1 + row.state.chars().count()
    };

    let mut content_width = avail.saturating_sub(base);
    // The badge yields before the title/state do. Cap it so a long model name
    // cannot starve the row on a narrow pane.
    let badge_room = content_width.saturating_sub(state_len + 10).min(16);
    let badge = if row.badge.is_empty() || badge_room < 2 {
        String::new()
    } else {
        ellipsize(&row.badge, badge_room)
    };
    let badge_width = badge.chars().count();
    let badge_reserve = if badge_width > 0 { badge_width + 2 } else { 0 };
    content_width = content_width.saturating_sub(badge_reserve);

    let mut state_text = if row.state.is_empty() {
        String::new()
    } else {
        format!("  {state_mark} {}", row.state)
    };
    if !state_text.is_empty() && content_width.saturating_sub(state_text.chars().count()) == 0 {
        state_text.clear();
    }
    let state_width = state_text.chars().count();
    let title_room = content_width.saturating_sub(state_width);
    let title = ellipsize(&row.title, title_room);
    let title_used = title.chars().count();
    let title_style = if selected {
        selection(t).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.text)
    };
    let mark_style = if selected {
        selection(t).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.muted)
    };
    let kind = kind_glyph(row.kind);
    let mut spans = vec![
        Span::styled(pointer, pointer_style),
        Span::raw(" ".repeat(indent_width)),
        Span::styled(format!("{kind} "), mark_style),
        Span::styled(title, title_style),
    ];
    let mut used = base + title_used;
    if !state_text.is_empty() {
        spans.push(Span::styled(
            state_text,
            Style::default().fg(state_color(&row.state, t)),
        ));
        used += state_width;
    }

    let detail_full = row.detail.chars().count();
    let remaining = content_width.saturating_sub(title_used + state_width);
    let mut detail_truncated = false;
    if !row.detail.is_empty() {
        if remaining > 3 {
            let detail = ellipsize(&row.detail, remaining - 2);
            detail_truncated = detail.chars().count() < detail_full;
            used += 2 + detail.chars().count();
            spans.push(Span::styled(
                format!("  {detail}"),
                Style::default().fg(t.muted),
            ));
        } else {
            detail_truncated = true;
        }
    }

    if !badge.is_empty() {
        let gap = avail.saturating_sub(used + badge_width);
        if gap > 0 {
            spans.push(Span::raw(" ".repeat(gap)));
        }
        spans.push(Span::styled(badge, Style::default().fg(t.muted)));
    }

    (Line::from(spans), detail_truncated)
}
