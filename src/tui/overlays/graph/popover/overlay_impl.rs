impl Overlay for PopoverOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Popover
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.selected = first_row(&self.spec.rows);
        self.scroll = 0;
        self.status = None;
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let rows = self.spec.rows.len();
        match key.code {
            KeyCode::Esc => OverlayAction::Close,
            // This window has no filter field, so every letter that is not a
            // button is free to be navigation.
            KeyCode::Up | KeyCode::Char('k') if !ctrl => {
                let next = step(&self.spec.rows, self.selected, false);
                self.move_to(next, self.viewport);
                OverlayAction::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if rows == 0 {
                    self.status = Some("nothing in this window".to_string());
                    return OverlayAction::None;
                }
                let next = step(&self.spec.rows, self.selected, true);
                self.move_to(next, self.viewport);
                OverlayAction::None
            }
            KeyCode::Home | KeyCode::Char('g') => {
                let next = first_row(&self.spec.rows);
                self.selected = next;
                self.scroll = 0;
                OverlayAction::None
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.selected = last_row(&self.spec.rows);
                OverlayAction::None
            }
            KeyCode::PageDown => {
                let mut next = self.selected;
                for _ in 0..5 {
                    next = step(&self.spec.rows, next, true);
                }
                self.move_to(next, self.viewport);
                OverlayAction::None
            }
            KeyCode::PageUp => {
                let mut next = self.selected;
                for _ in 0..5 {
                    next = step(&self.spec.rows, next, false);
                }
                self.move_to(next, self.viewport);
                OverlayAction::None
            }
            KeyCode::Enter => match self.selected_action().cloned() {
                Some(action) => self.act(action, app),
                None => {
                    let status = self
                        .spec
                        .rows
                        .get(self.selected)
                        .and_then(|row| row.shortcut.as_ref())
                        .map(|button| {
                            format!(
                                "details are shown above — press {} to {}",
                                button.key, button.label
                            )
                        })
                        .unwrap_or_else(|| {
                            "this row has nothing to run — j/k moves, esc closes".to_string()
                        });
                    self.status = Some(status);
                    OverlayAction::None
                }
            },
            KeyCode::Char(ch) if !ctrl => {
                let row_button = self
                    .spec
                    .rows
                    .get(self.selected)
                    .filter(|row| !row.header)
                    .and_then(|row| row.shortcut.as_ref())
                    .filter(|button| button.key == ch)
                    .cloned();
                if let Some(button) = row_button {
                    return self.act(button.action, app);
                }
                let button = self
                    .spec
                    .buttons
                    .iter()
                    .find(|button| button.key == ch)
                    .cloned();
                match button {
                    Some(button) => self.act(button.action, app),
                    None => {
                        self.status = Some(if self.spec.buttons.is_empty() {
                            format!("'{ch}' is not a key here — enter, j/k, esc")
                        } else {
                            let keys: Vec<String> = self
                                .spec
                                .buttons
                                .iter()
                                .map(|button| button.key.to_string())
                                .collect();
                            format!("'{ch}' is not a key here — enter, {}, esc", keys.join("/"))
                        });
                        OverlayAction::None
                    }
                }
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        let t = tokens();
        // A window, not a full screen: the session behind it stays readable, so
        // closing it is a choice rather than an escape.
        let width = area.width.saturating_sub(6).clamp(24, 96);
        let height = (self.spec.rows.len() as u16 + 6)
            .min(area.height.saturating_sub(4))
            .max(7);
        let x = area.x + (area.width.saturating_sub(width)) / 2;
        let y = area.y + (area.height.saturating_sub(height)) / 2;
        let window = Rect::new(x, y, width, height);
        crate::tui::theme::clear_with(frame, window, crate::tui::theme::tokens().surface);

        let title = format!(" {} ", self.spec.title);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.border))
            .title(Span::styled(
                title,
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            ))
            .title_alignment(Alignment::Left);
        let inner = block.inner(window);
        frame.render_widget(block, window);
        if inner.height == 0 || inner.width == 0 {
            return;
        }

        // The footer is measured first — a note, what the last key said, and the
        // button chips — so the rows get the rest of the window and nothing is
        // ever drawn over anything.
        let mut footer: Vec<Line> = Vec::new();
        if let Some(note) = &self.spec.note {
            footer.push(Line::from(Span::styled(
                note.clone(),
                Style::default().fg(t.muted),
            )));
        }
        if let Some(status) = &self.status {
            footer.push(Line::from(Span::styled(
                status.clone(),
                Style::default().fg(t.warning),
            )));
        }
        footer.push(self.footer());
        let footer_height = (footer.len() as u16).min(inner.height);

        let rows_area = Rect::new(
            inner.x,
            inner.y,
            inner.width,
            inner.height.saturating_sub(footer_height),
        );
        let visible = rows_area.height as usize;
        self.viewport = visible;

        // Keep the cursor inside the window: scrolling follows selection, and the
        // selection never leaves the rows it can see. `handle_key` already does
        // this with the last known viewport; this is the same rule applied to the
        // height the window actually got this frame.
        if self.selected < self.scroll {
            self.scroll = self.selected;
        }
        if visible > 0 && self.selected >= self.scroll + visible {
            self.scroll = self.selected + 1 - visible;
        }

        let mut lines: Vec<Line> = Vec::new();
        if !self.spec.subtitle.is_empty() {
            lines.push(Line::from(Span::styled(
                self.spec.subtitle.clone(),
                Style::default().fg(t.muted),
            )));
        }

        let width = inner.width as usize;
        for (index, row) in self
            .spec
            .rows
            .iter()
            .enumerate()
            .skip(self.scroll)
            .take(visible.saturating_sub(lines.len()))
        {
            if row.header {
                lines.push(Line::from(Span::styled(
                    format!(" {}", row.title.to_uppercase()),
                    Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
                )));
                continue;
            }

            let selected = index == self.selected;
            // The glyph plus BOLD/UNDERLINED ink is the selection cue; no
            // background band is painted behind the row.
            let marker = if selected { "› " } else { "  " };
            let mut spans = vec![Span::styled(
                marker.to_string(),
                if selected {
                    selected_ink()
                } else {
                    Style::default()
                },
            )];
            spans.push(Span::styled(
                row.title.clone(),
                if selected {
                    selected_ink()
                } else {
                    Style::default().fg(t.muted)
                },
            ));
            if let Some(tag) = &row.tag {
                spans.push(Span::raw(" "));
                spans.push(Span::styled(
                    format!(" {tag} "),
                    Style::default().fg(t.selected_fg).bg(if tag == "call" {
                        t.success
                    } else {
                        t.muted
                    }),
                ));
            }
            // One row is one row: a long path is cut, never wrapped into a second
            // line that looks like another entry.
            let used = marker.len() + row.title.chars().count() + 2;
            let room = width.saturating_sub(used + 1);
            if !row.detail.is_empty() && room > 8 {
                let detail: String = row.detail.chars().take(room).collect();
                spans.push(Span::raw("  "));
                spans.push(Span::styled(detail, Style::default().fg(t.muted)));
            }
            lines.push(Line::from(spans));
        }

        if lines.is_empty() {
            lines.push(Line::from(Span::styled(
                "nothing to show",
                Style::default().fg(t.muted),
            )));
        }

        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), rows_area);

        let footer_area = Rect::new(
            inner.x,
            inner.bottom().saturating_sub(footer_height),
            inner.width,
            footer_height,
        );
        if footer_area.height > 0 {
            frame.render_widget(
                Paragraph::new(footer).wrap(Wrap { trim: false }),
                footer_area,
            );
        }
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("up/down", "move the selection"),
            ("enter", "run what the selected row points at"),
            ("buttons", "the chips on the window's last line"),
            ("esc", "close the window"),
        ]
    }
}
