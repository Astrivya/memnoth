impl Overlay for ActivityOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Activity
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.filter = WorkFilter::All;
        self.selected = 0;
        self.query.clear();
        self.notice = None;
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        if let Some(filter) = WorkFilter::from_key(key.code) {
            self.filter = filter;
            self.selected = 0;
            self.query.clear();
            self.notice = None;
            return OverlayAction::None;
        }
        match key.code {
            KeyCode::Tab | KeyCode::Right => {
                self.filter = self.filter.next(1);
                self.selected = 0;
                self.query.clear();
                self.notice = None;
                OverlayAction::None
            }
            KeyCode::BackTab | KeyCode::Left => {
                self.filter = self.filter.next(-1);
                self.selected = 0;
                self.query.clear();
                self.notice = None;
                OverlayAction::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.move_selection(app, 1);
                OverlayAction::None
            }
            // Up is the symmetric exit: Down on an empty composer opened Work,
            // so Up closes it and brings the composer back. `k` still walks the
            // list for anyone who expects vim keys.
            KeyCode::Up => OverlayAction::Close,
            KeyCode::Char('k') => {
                self.move_selection(app, -1);
                OverlayAction::None
            }
            // Specific chars with meaning must precede the query-append arm.
            KeyCode::Char('X') => {
                if let Some(WorkRow {
                    action: RowAction::Job(id),
                    ..
                }) = self.rows(app).get(self.selected)
                {
                    let cancelled = {
                        let mut jobs = app.jobs.lock().unwrap_or_else(|e| e.into_inner());
                        jobs.cancel(id)
                    };
                    match cancelled {
                        Ok(true) => {
                            app.sync_jobs();
                            self.notice = Some(format!("Stopped job {id}."));
                        }
                        Ok(false) => self.notice = Some(format!("Job {id} already finished.")),
                        Err(error) => self.notice = Some(format!("Could not stop {id}: {error}")),
                    }
                }
                OverlayAction::None
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                if c == '/' && self.query.is_empty() {
                    return OverlayAction::None;
                }
                self.query.push(c);
                self.clamp(self.rows(app).len());
                self.selected = 0;
                OverlayAction::None
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.clamp(self.rows(app).len());
                OverlayAction::None
            }
            KeyCode::Esc => {
                if !self.query.is_empty() {
                    self.query.clear();
                    self.clamp(self.rows(app).len());
                    OverlayAction::None
                } else {
                    OverlayAction::Close
                }
            }
            KeyCode::Enter => self.activate(app),
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        let t = tokens();
        // The Work surface is docked in the composer's band, not floated over
        // the frame: it fills the rectangle it is given. Callers pass the whole
        // frame only for the legacy floating case, where we still centre a card.
        let rect = if area.height > DOCKED_HEIGHT + 4 {
            let width = area.width.saturating_sub(2).min(96);
            let height = area.height.saturating_sub(2).min(22);
            let x = area.x + (area.width - width) / 2;
            let y = area.y + (area.height - height) / 2;
            Rect::new(x, y, width, height)
        } else {
            area
        };
        if rect.width < 40 || rect.height < MIN_DOCKED_HEIGHT {
            frame.render_widget(
                Paragraph::new("Resize the terminal to open Work")
                    .style(Style::default().fg(t.muted))
                    .alignment(Alignment::Center),
                area,
            );
            return;
        }
        crate::tui::theme::clear_with(frame, rect, crate::tui::theme::tokens().surface);
        // The card owns the whole screen, not just its own rectangle: letting
        // the transcript show through above the first row is noise the eye
        // reads as part of the card.
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        frame.render_widget(Block::default().style(Style::default().bg(t.surface)), area);
        frame.render_widget(Block::default().style(Style::default().bg(t.surface)), rect);
        // One quiet gutter for everything, so the title, tabs, rows and footer
        // share the same left edge. Two columns hold the selection pointer and
        // a matching right margin keeps the pane breathable without a frame.
        let inner = Rect::new(
            rect.x + 2,
            rect.y + 1,
            rect.width.saturating_sub(4),
            rect.height.saturating_sub(2),
        );
        let rows = self.rows(app);
        self.clamp(rows.len());
        let counts: Vec<usize> = FILTERS
            .iter()
            .map(|filter| {
                self.rows_for_filter(app, *filter)
                    .into_iter()
                    .filter(|row| row.kind != WorkKind::Action)
                    .count()
            })
            .collect();
        let header = self.header_lines(&counts, inner.width as usize, t);
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(header.len() as u16), // title, tabs, search
                Constraint::Length(1),                   // hairline rule
                Constraint::Min(1),                      // list + selected detail
                Constraint::Length(1),                   // footer
            ])
            .split(inner);
        frame.render_widget(Paragraph::new(header), chunks[0]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "─".repeat(inner.width as usize),
                Style::default().fg(t.border),
            ))),
            chunks[1],
        );

        // Single-line rows. The selected row expands in place to one quiet
        // muted line only when its inline detail had to be clipped, so the
        // description sits under the row instead of in a fixed bottom drawer.
        let body_area = chunks[2];
        let body_width = body_area.width as usize;
        let body_height = body_area.height as usize;
        let selected_row = rows.get(self.selected);
        let selected_preview = selected_row.map(|row| row_line(row, true, body_width, t));
        let reserve_detail = selected_preview
            .as_ref()
            .is_some_and(|(_, truncated)| *truncated)
            && body_height >= 2;
        let visible_rows = body_height
            .saturating_sub(usize::from(reserve_detail))
            .max(1);
        let start = self.selected.saturating_sub(visible_rows.saturating_sub(1));
        let mut lines: Vec<Line<'static>> = Vec::new();
        for (offset, row) in rows.iter().skip(start).take(visible_rows).enumerate() {
            let index = start + offset;
            let selected = index == self.selected;
            let line = if selected {
                selected_preview
                    .as_ref()
                    .map(|(line, _)| line.clone())
                    .unwrap_or_else(|| row_line(row, true, body_width, t).0)
            } else {
                row_line(row, false, body_width, t).0
            };
            lines.push(line);
            if selected && reserve_detail {
                let prefix = 4 + row.depth * 2;
                let room = body_width.saturating_sub(prefix);
                if room > 0 {
                    lines.push(Line::from(vec![
                        Span::raw(" ".repeat(prefix)),
                        Span::styled(ellipsize(&row.detail, room), Style::default().fg(t.muted)),
                    ]));
                }
            }
        }
        if rows.is_empty() {
            let message = if self.query.is_empty() {
                "No running work.".to_string()
            } else {
                format!(
                    "No work matches \"{}\".",
                    ellipsize(&self.query, body_width.saturating_sub(22).max(1))
                )
            };
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(message, Style::default().fg(t.muted)),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), body_area);

        // Footer: one line, never wrapped. Contextual keys only: Up closes Work,
        // Down/k move, enter opens, shift-x stops a job (plain x types into
        // the search), 1/2/3 filter, typing searches. A notice takes the row
        // until it clears instead of colliding with the hint.
        let footer_width = chunks[3].width as usize;
        let footer = if let Some(notice) = self.notice.as_deref() {
            Line::from(Span::styled(
                ellipsize(notice, footer_width),
                Style::default().fg(t.accent),
            ))
        } else {
            Line::from(Span::styled(
                self.footer_for_width(footer_width),
                Style::default().fg(t.muted),
            ))
        };
        frame.render_widget(Paragraph::new(footer), chunks[3]);
    }
}
