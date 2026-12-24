/// Only the field under the caret gets the accent. The caret is drawn as an
/// actual cursor position too, so focus is never carried by colour alone.
fn field_label_style(focused: bool, t: Tokens) -> Style {
    if focused {
        Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.muted)
    }
}
/// A validation refusal or the server's answer under the fields. The leading
/// `!` carries the meaning; the colour only reinforces it.
fn note_style(t: Tokens) -> Style {
    Style::default().fg(t.error)
}
/// Delivery is reported, never assumed. The words say which state it is, the
/// colour only reinforces them.
fn delivery_style(sent: bool, t: Tokens) -> Style {
    if sent {
        Style::default().fg(t.success)
    } else {
        Style::default().fg(t.warning)
    }
}
/// The geometry both screens share: a centred popup, an explanation band, the
/// body, a note band that is always reserved, and the footer.
///
/// The bands are fixed so a validation message does not shove the fields up under
/// the cursor — the same reason `/connect` keeps its status line when it is empty.
fn frame_for(area: Rect, lines: u16, done: bool) -> (Rect, Vec<Rect>) {
    let width = area
        .width
        .saturating_sub(4)
        .min(84)
        .max(area.width.min(44))
        .max(1);
    let height = (if done {
        22.min(area.height)
    } else {
        (lines + 7).min(area.height)
    })
    .max(7.min(area.height));

    let popup = Rect::new(
        area.x + (area.width.saturating_sub(width)) / 2,
        area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    );

    let inner = Block::default().borders(Borders::ALL).inner(popup);
    let rows = if done {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(5),
                Constraint::Min(4),
                Constraint::Length(2),
                Constraint::Length(2),
            ])
            .split(inner)
            .to_vec()
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(3),
                Constraint::Length(2),
                Constraint::Length(1),
            ])
            .split(inner)
            .to_vec()
    };
    (popup, rows)
}
fn draw_shell(
    frame: &mut Frame,
    popup: Rect,
    title: &str,
    explanation: &str,
    rows: &[Rect],
    note: Option<&str>,
    footer: &str,
) {
    let t = tokens();
    crate::tui::theme::clear_with(frame, popup, crate::tui::theme::tokens().surface);
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .title(format!(" {title} "))
            .border_style(Style::default().fg(t.border)),
        popup,
    );

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            ellipsize(explanation, rows[0].width as usize),
            Style::default().fg(t.muted),
        ))),
        rows[0],
    );

    if let Some(note) = note {
        // `!` and the words carry the meaning; the colour only reinforces it.
        let lines = vec![
            Line::from(Span::styled(
                ellipsize(&format!("! {note}"), rows[rows.len() - 2].width as usize),
                note_style(t),
            )),
            Line::from(""),
        ];
        frame.render_widget(Paragraph::new(lines), rows[rows.len() - 2]);
    }

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            ellipsize(footer, rows[rows.len() - 1].width as usize),
            Style::default().fg(t.muted),
        ))),
        rows[rows.len() - 1],
    );
}
