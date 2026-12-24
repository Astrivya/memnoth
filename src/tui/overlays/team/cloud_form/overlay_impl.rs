impl Default for KeyCreateOverlay {
    fn default() -> Self {
        Self::new()
    }
}
impl Default for InviteOverlay {
    fn default() -> Self {
        Self::new()
    }
}
impl Overlay for KeyCreateOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::KeyCreate
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.stage = Stage::Form;
        self.note = None;
        // Reopening starts from the fields again: a secret from a previous open
        // must not survive into this one.
        self.done = None;
    }

    fn on_open(&mut self, app: &mut App) {
        // Copied here, not read per frame: the submit thread needs to own it.
        self.ctx = app.ctx.clone();
    }

    fn on_tick(&mut self, app: &mut App) {
        self.apply_pending(app);
    }

    fn hide(&mut self) {
        self.visible = false;
        // Closing the screen is what forgets the secret.
        self.done = None;
        self.pending = None;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        if self.stage == Stage::Working {
            // One key has a meaning while a mint is in flight: leave.
            return match key.code {
                KeyCode::Esc => OverlayAction::Close,
                _ => OverlayAction::None,
            };
        }

        match key.code {
            KeyCode::Esc => return OverlayAction::Close,
            KeyCode::Enter => {
                if self.stage == Stage::Done {
                    return OverlayAction::Close;
                }
                self.submit(app);
            }
            KeyCode::Tab | KeyCode::Down => self.form.next(),
            KeyCode::BackTab | KeyCode::Up => self.form.previous(),
            KeyCode::Backspace => self.form.backspace(),
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                if self.stage == Stage::Done {
                    // The answer is read-only: a keystroke must not quietly edit
                    // the form behind it while the secret is on screen.
                    return OverlayAction::None;
                }
                self.form.insert(ch);
                self.note = None;
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn handle_paste(&mut self, text: &str) -> bool {
        if self.stage != Stage::Form {
            return false;
        }
        // A pasted project id usually carries a newline; a value with one in it is
        // a 404 that looks like a wrong id.
        for ch in text.chars().filter(|ch| !ch.is_control()) {
            self.form.insert(ch);
        }
        self.note = None;
        true
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible {
            return;
        }
        let t = tokens();
        let done = self.stage == Stage::Done;
        let (popup, rows) = frame_for(area, self.form.labels.len() as u16, done);
        let explanation = key_explanation(done);
        let footer = match self.stage {
            Stage::Form => "tab next · shift-tab back · enter mint · esc cancel",
            Stage::Working => "minting… esc closes this screen",
            Stage::Done => "copy the secret · esc closes and forgets it",
        };
        draw_shell(
            frame,
            popup,
            "Mint a key",
            explanation,
            &rows,
            self.note.as_deref(),
            footer,
        );

        if done {
            frame.render_widget(Paragraph::new(self.done_lines()), rows[1]);
            frame.render_widget(
                Paragraph::new(self.secret_lines())
                    .wrap(Wrap { trim: false })
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title(" the secret — shown once ")
                            .border_style(Style::default().fg(t.warning)),
                    ),
                rows[2],
            );
            frame.render_widget(
                Paragraph::new(self.outcome_note())
                    .wrap(Wrap { trim: false })
                    .style(Style::default().fg(t.muted)),
                rows[3],
            );
            return;
        }

        let fields = rows[1];
        frame.render_widget(Paragraph::new(self.form.lines()), fields);
        if self.stage == Stage::Form
            && let Some(position) = caret_for(fields, &self.form)
        {
            frame.set_cursor_position(position);
        }
        if self.stage == Stage::Working {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "asking the control plane…",
                    Style::default().fg(t.muted),
                ))),
                Rect::new(rows[2].x, rows[2].y, rows[2].width, rows[2].height.min(1)),
            );
        }
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            (
                "/keys create",
                "Mint an API key; the secret appears here, not in the transcript",
            ),
            ("tab", "Next field"),
            ("enter", "Mint the key"),
            ("esc", "Close — and forget a secret that was shown"),
        ]
    }
}
impl Overlay for InviteOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Invite
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.stage = Stage::Form;
        self.note = None;
        self.done = None;
    }

    fn on_open(&mut self, app: &mut App) {
        self.ctx = app.ctx.clone();
    }

    fn on_tick(&mut self, app: &mut App) {
        self.apply_pending(app);
    }

    fn hide(&mut self) {
        self.visible = false;
        self.done = None;
        self.pending = None;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        if self.stage == Stage::Working {
            return match key.code {
                KeyCode::Esc => OverlayAction::Close,
                _ => OverlayAction::None,
            };
        }

        match key.code {
            KeyCode::Esc => return OverlayAction::Close,
            KeyCode::Enter => {
                if self.stage == Stage::Done {
                    return OverlayAction::Close;
                }
                self.submit(app);
            }
            KeyCode::Tab | KeyCode::Down => self.form.next(),
            KeyCode::BackTab | KeyCode::Up => self.form.previous(),
            KeyCode::Backspace => self.form.backspace(),
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                if self.stage == Stage::Done {
                    return OverlayAction::None;
                }
                self.form.insert(ch);
                self.note = None;
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn handle_paste(&mut self, text: &str) -> bool {
        if self.stage != Stage::Form {
            return false;
        }
        for ch in text.chars().filter(|ch| !ch.is_control()) {
            self.form.insert(ch);
        }
        self.note = None;
        true
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible {
            return;
        }
        let t = tokens();
        let done = self.stage == Stage::Done;
        let (popup, rows) = frame_for(area, self.form.labels.len() as u16, done);
        let explanation = invite_explanation(done);
        let footer = match self.stage {
            Stage::Form => "tab next · shift-tab back · enter invite · esc cancel",
            Stage::Working => "inviting… esc closes this screen",
            Stage::Done => "copy the link and code · esc closes and forgets them",
        };
        draw_shell(
            frame,
            popup,
            "Invite someone",
            explanation,
            &rows,
            self.note.as_deref(),
            footer,
        );

        if done {
            frame.render_widget(Paragraph::new(self.done_lines()), rows[1]);
            frame.render_widget(
                Paragraph::new(self.secret_lines())
                    .wrap(Wrap { trim: false })
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title(" the link and code — shown once ")
                            .border_style(Style::default().fg(t.warning)),
                    ),
                rows[2],
            );
            frame.render_widget(
                Paragraph::new(self.outcome_note())
                    .wrap(Wrap { trim: false })
                    .style(Style::default().fg(t.muted)),
                rows[3],
            );
            return;
        }

        let fields = rows[1];
        frame.render_widget(Paragraph::new(self.form.lines()), fields);
        if self.stage == Stage::Form
            && let Some(position) = caret_for(fields, &self.form)
        {
            frame.set_cursor_position(position);
        }
        if self.stage == Stage::Working {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "asking the control plane…",
                    Style::default().fg(t.muted),
                ))),
                Rect::new(rows[2].x, rows[2].y, rows[2].width, rows[2].height.min(1)),
            );
        }
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            (
                "/org invite",
                "Invite by email; the link and code appear here, not in the transcript",
            ),
            ("tab", "Next field"),
            ("enter", "Create the invite"),
            ("esc", "Close — and forget a link or code that was shown"),
        ]
    }
}
