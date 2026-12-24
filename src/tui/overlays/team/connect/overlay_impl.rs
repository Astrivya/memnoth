impl Default for ConnectOverlay {
    fn default() -> Self {
        Self::new()
    }
}
impl Overlay for ConnectOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Connect
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.key = None;
        self.delete_armed = None;
        self.info = None;
        self.note = None;
    }

    fn on_open(&mut self, app: &mut App) {
        self.reload(app);
    }

    fn on_provider_test(&mut self, result: &ProviderTestResult) {
        // Found by preset, not by position: `reload` re-sorts the list, so the
        // index recorded when the thread started may name another provider by
        // the time the answer lands.
        let Some(row) = self.rows.iter_mut().find(|row| row.name == result.provider) else {
            return;
        };
        row.testing = false;
        row.last = Some((result.success, result.message.clone()));
        if result.success {
            row.model_count = result.model_count;
        }
    }

    fn on_models_loaded(&mut self, result: &ModelsLoaded) {
        // A live list is a better model count than a probe's snapshot, and this
        // screen already reports how many a provider advertises.
        if result.error.is_none()
            && let Some(row) = self.rows.iter_mut().find(|row| row.name == result.provider)
        {
            row.model_count = result.models.len();
        }
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }

        // The info popup owns the keyboard while it is up: Esc/i/q dismiss
        // only the popup, arrows scroll it, and no other key reaches the
        // table behind it (Enter must not save a provider from under a
        // popup that is supposedly just showing details).
        if self.info.is_some() {
            match key.code {
                KeyCode::Esc | KeyCode::Char('i' | 'q') => {
                    self.info = None;
                    self.info_scroll = 0;
                }
                KeyCode::Up | KeyCode::Char('K') => {
                    self.info_scroll = self.info_scroll.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('J') => {
                    self.info_scroll = self.info_scroll.saturating_add(1);
                }
                KeyCode::PageUp => {
                    self.info_scroll = self.info_scroll.saturating_sub(5);
                }
                KeyCode::PageDown => {
                    self.info_scroll = self.info_scroll.saturating_add(5);
                }
                _ => {}
            }
            return OverlayAction::None;
        }
        if let Some(mut form) = self.key.take() {
            match form.handle_key(key) {
                KeyInput::Edit => self.key = Some(form),
                KeyInput::Cancelled => self.note = None,
                KeyInput::Empty => {
                    self.fail("empty key — nothing stored");
                    self.key = Some(form);
                }
                KeyInput::Failed(error) => {
                    self.fail(error);
                    self.key = Some(form);
                }
                KeyInput::Stored => {
                    let provider = form.provider().to_string();
                    let display = form.display().to_string();
                    self.reload(app);
                    // Warm the model browser for the provider that just got a
                    // key. `/models` may not be open, and waiting until it is
                    // would bring back the "restart to see its models" delay.
                    app.invalidate_models(&provider);
                    app.request_provider_models(&provider, true);
                    self.ok(format!(
                        "key stored for {display} — press enter to use it, t to test it"
                    ));
                }
            }
            return OverlayAction::None;
        }

        // Arming a delete survives exactly one keypress: the second `x` is the
        // confirmation, anything else withdraws the question.
        if key.code != KeyCode::Char('x') {
            self.delete_armed = None;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return OverlayAction::Close,
            KeyCode::Up | KeyCode::Char('K') => self.move_by(-1),
            KeyCode::Down | KeyCode::Char('J') => self.move_by(1),
            KeyCode::Home => {
                self.selected = self.rows.first().map(|row| row.name);
                self.sync_table();
            }
            KeyCode::End => {
                self.selected = self.rows.last().map(|row| row.name);
                self.sync_table();
            }
            KeyCode::Enter => self.save_active(app),
            KeyCode::Char('k') => self.begin_key(),
            KeyCode::Char('x') => self.delete_key(app),
            KeyCode::Char('t') => self.start_test(app),
            KeyCode::Char('d') => self.disconnect(app),
            KeyCode::Char('i') => {
                self.info = self.row().map(|row| row.name);
                self.info_scroll = 0;
            }
            KeyCode::Char('r') => {
                self.reload(app);
                self.ok("reloaded from the config and the credential store");
            }
            _ => {}
        }
        OverlayAction::None
    }

    /// A pasted key is the normal way to enter one.
    ///
    /// Whitespace is dropped: a clipboard paste usually carries a trailing
    /// newline or a space, and a key with a newline in it is a 401 that looks
    /// like a bad key.
    fn handle_paste(&mut self, text: &str) -> bool {
        let Some(form) = self.key.as_mut() else {
            return false;
        };
        form.paste(text);
        true
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible {
            return;
        }
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        let t = tokens();

        // Four bands, and the bottom two exist even when empty: a status line
        // that appears and disappears moves everything above it, including the
        // row the cursor is on.
        let chunks = Layout::default()
            .direction(ratatui::layout::Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(4),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .split(area);

        frame.render_widget(
            Paragraph::new(self.header())
                .block(Block::default().borders(Borders::ALL).title(" Connect ")),
            chunks[0],
        );

        let mut rows: Vec<Row> = Vec::new();
        for row in &self.rows {
            let (status, color) = row.status();
            let selected = self.selected == Some(row.name);
            // Selection is carried by ink and weight, never a fill: the old
            // selected_bg painted a bright orange band across the whole row.
            // `selected_fg` is near-black on Dark and would vanish without that
            // fill, so it is deliberately not used; the `★` marker and BOLD
            // still name the selection when NO_COLOR strips every token.
            let style = if selected {
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            // With no fill the status dot stays legible, so it keeps its
            // semantic colour (ready/failed/testing) on every row.
            let status_style = Style::default().fg(color);
            rows.push(
                Row::new(vec![
                    Cell::from(format!("{} {}", row.marker(), row.display)),
                    Cell::from(Span::styled(status, status_style)),
                    Cell::from(ellipsize(&row.key_source, 21)),
                    Cell::from(row.test_detail()),
                ])
                .style(style),
            );
        }

        let header = Row::new(vec![
            Cell::from("provider"),
            Cell::from("status"),
            Cell::from("key"),
            Cell::from("last test"),
        ])
        .style(Style::default().fg(t.muted).add_modifier(Modifier::BOLD));

        // The provider column is the widest thing on the row, and the last test
        // gets what is left: no column is cut mid-word by a fixed width that was
        // measured on someone else's terminal.
        let table = Table::new(
            rows,
            [
                Constraint::Min(26),
                Constraint::Length(11),
                Constraint::Length(22),
                Constraint::Min(12),
            ],
        )
        .header(header)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" {} providers ", self.rows.len())),
        )
        // Ratatui layers this over the row style, so it must carry no fill
        // either — one bg here would repaint the whole orange band. The `›`
        // glyph names the cursor row even when NO_COLOR turns every token
        // Reset; BOLD survives colour stripping. The `★` in the name column
        // marks the *active* provider, which is not always the selected row.
        .row_highlight_style(Style::default().fg(t.accent).add_modifier(Modifier::BOLD))
        .highlight_symbol("› ");

        let mut state = self.table.clone();
        state.select(if self.rows.is_empty() {
            None
        } else {
            Some(self.index())
        });
        frame.render_stateful_widget(table, chunks[1], &mut state);

        frame.render_widget(Paragraph::new(self.status(chunks[2].width)), chunks[2]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                ellipsize(self.hints(), chunks[3].width as usize),
                Style::default().fg(t.muted),
            ))),
            chunks[3],
        );

        // The caret belongs inside the field being typed into, not on the prompt
        // line behind the overlay.
        if let Some(position) = self.key_caret(chunks[2]) {
            frame.set_cursor_position(position);
        }

        if let Some(name) = self.info
            && let Some(row) = self.rows.iter().find(|row| row.name == name)
        {
            Self::render_info(frame, area, row, &mut self.info_scroll);
        }
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            (
                "/connect",
                "Provider connections — the key is the connection",
            ),
            (
                "enter",
                "Use the selected provider; with no key, ask for one",
            ),
            ("k", "Set or replace its API key (masked)"),
            ("x", "Delete the stored key (twice), then k sets a new one"),
            ("t", "Test with one real completion"),
            ("d", "Remove the active provider from the config (key kept)"),
            ("i", "Details, including where the key came from"),
            ("r", "Reload"),
        ]
    }
}
