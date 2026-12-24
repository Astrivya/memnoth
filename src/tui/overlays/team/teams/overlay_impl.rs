impl Default for TeamsOverlay {
    fn default() -> Self {
        Self::new()
    }
}
impl Overlay for TeamsOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Teams
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.filter.clear();
        self.selected = 0;
        self.detail = None;
        self.detail_rx = None;
        self.detail_scroll = 0;
    }

    fn on_open(&mut self, app: &mut App) {
        self.ctx = app.ctx.clone();
        self.apply_preferences(app);
        self.reload();
    }

    /// The answer arrives here: the UI thread is the only one allowed to change
    /// what is drawn, so the worker sends and this reads.
    fn on_tick(&mut self, _app: &mut App) {
        if let Some(rx) = self.panel_rx.take() {
            match rx.try_recv() {
                Ok(Ok(body)) => self.panel_body = Some(body),
                Ok(Err(error)) => self.panel_error = Some(error),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.panel_error = Some("the panel did not arrive".to_string())
                }
                Err(mpsc::TryRecvError::Empty) => self.panel_rx = Some(rx),
            }
        }
        if let Some(rx) = self.detail_rx.take() {
            match rx.try_recv() {
                Ok(Ok(detail)) => self.detail = Some(DetailLoaded::Ready(detail)),
                Ok(Err(error)) => self.detail = Some(DetailLoaded::Failed(error)),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.detail = Some(DetailLoaded::Failed("team detail did not arrive".into()))
                }
                Err(mpsc::TryRecvError::Empty) => self.detail_rx = Some(rx),
            }
        }
        let Some(rx) = self.rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok((teams, demo))) => {
                self.demo = demo;
                self.loaded = Loaded::Ready(teams);
                self.clamp();
            }
            Ok(Err(message)) => self.loaded = Loaded::Failed(message),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.loaded = Loaded::Failed(
                    "the team list did not arrive — press ctrl+r to try again".to_string(),
                );
            }
            Err(mpsc::TryRecvError::Empty) => self.rx = Some(rx),
        }
    }

    fn hide(&mut self) {
        self.visible = false;
        self.detail = None;
        self.detail_rx = None;
        self.detail_scroll = 0;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if !ctrl && !self.filtering {
            match key.code {
                KeyCode::Char('y') => {
                    self.copy_selected_id(app);
                    return OverlayAction::None;
                }
                KeyCode::Char('o') => {
                    self.open_in_console(app);
                    return OverlayAction::None;
                }
                KeyCode::Char('s') => {
                    self.set_sort(app, self.sort.next(), self.sort_desc);
                    return OverlayAction::None;
                }
                KeyCode::Char('S') => {
                    self.set_sort(app, self.sort, !self.sort_desc);
                    return OverlayAction::None;
                }
                KeyCode::Char('b') => {
                    self.open_panel(PanelKind::Board, app);
                    return OverlayAction::None;
                }
                KeyCode::Char('p') => {
                    self.open_panel(PanelKind::Presence, app);
                    return OverlayAction::None;
                }
                _ => {}
            }
        }
        // Sibling navigation belongs to the directory chrome. The old Ctrl+O
        // Push path would stack an org screen above the tabbed directory.
        // Detail is a distinct browsing state. Never let navigation or typed
        // characters mutate the hidden team list or leak into the chat prompt.
        if self.panel.is_some() {
            match key.code {
                KeyCode::Esc => {
                    self.panel = None;
                    self.panel_rx = None;
                    self.panel_body = None;
                    self.panel_error = None;
                }
                KeyCode::Up => self.panel_scroll = self.panel_scroll.saturating_sub(1),
                KeyCode::Down => self.panel_scroll = self.panel_scroll.saturating_add(1),
                KeyCode::PageUp => self.panel_scroll = self.panel_scroll.saturating_sub(8),
                KeyCode::PageDown => self.panel_scroll = self.panel_scroll.saturating_add(8),
                KeyCode::Home => self.panel_scroll = 0,
                _ => {}
            }
            return OverlayAction::None;
        }
        if self.detail.is_some() {
            match key.code {
                KeyCode::Esc => {
                    self.detail = None;
                    self.detail_rx = None;
                    self.detail_scroll = 0;
                }
                KeyCode::Up => self.detail_scroll = self.detail_scroll.saturating_sub(1),
                KeyCode::Down => self.detail_scroll = self.detail_scroll.saturating_add(1),
                KeyCode::PageUp => self.detail_scroll = self.detail_scroll.saturating_sub(8),
                KeyCode::PageDown => self.detail_scroll = self.detail_scroll.saturating_add(8),
                KeyCode::Home => self.detail_scroll = 0,
                _ => {}
            }
            return OverlayAction::None;
        }
        match key.code {
            KeyCode::Esc => OverlayAction::Close,
            KeyCode::Char('r') if ctrl => {
                self.reload();
                OverlayAction::None
            }
            KeyCode::Up => {
                self.select_previous();
                OverlayAction::None
            }
            KeyCode::Down => {
                self.select_next();
                OverlayAction::None
            }
            KeyCode::Tab => {
                self.select_next();
                OverlayAction::None
            }
            KeyCode::PageUp => {
                self.page(false, 10);
                OverlayAction::None
            }
            KeyCode::PageDown => {
                self.page(true, 10);
                OverlayAction::None
            }
            KeyCode::Home => {
                self.selected = 0;
                OverlayAction::None
            }
            KeyCode::End => {
                self.selected = self.total().saturating_sub(1);
                OverlayAction::None
            }
            KeyCode::Enter => {
                let chosen = self
                    .matches()
                    .get(self.selected)
                    .map(|team| team.id.clone());
                if let Some(id) = chosen {
                    self.open_detail(id);
                }
                OverlayAction::None
            }
            KeyCode::Backspace => {
                if self.filter.pop().is_some() {
                    self.selected = 0;
                }
                OverlayAction::None
            }
            KeyCode::Char(ch) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.filter.push(ch);
                self.selected = 0;
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible || area.width < 24 || area.height < 8 {
            return;
        }
        let t = tokens();
        // Use the full content area: browsing teams is a page in the TUI, not a
        // small dialog that hides the list and leaves an unusable prompt behind.
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);

        let demo = if self.demo { " · demo" } else { "" };
        let shown = self.total();
        let position = if shown == 0 {
            0
        } else {
            self.selected.min(shown - 1) + 1
        };
        let count = if self.filter.is_empty() {
            format!("{position}/{shown} teams{demo}")
        } else {
            format!("{position}/{shown} of {}{demo}", self.loaded_count())
        };
        let body = directory::render_header(frame, area, DirectoryTab::Teams, &count);
        if body.height < 4 || body.width < 8 {
            return;
        }

        if let Some(kind) = self.panel {
            let mut lines = vec![
                Line::from(Span::styled(
                    kind.title(),
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
            ];
            if let Some(error) = &self.panel_error {
                lines.push(Line::from(Span::styled(
                    error.clone(),
                    Style::default().fg(t.warning),
                )));
            } else if let Some(body) = &self.panel_body {
                if body.trim().is_empty() {
                    lines.push(Line::from(Span::styled(
                        "Nothing reported.",
                        Style::default().fg(t.muted),
                    )));
                }
                for line in body.lines() {
                    lines.push(Line::from(Span::styled(
                        line.to_string(),
                        Style::default().fg(t.text),
                    )));
                }
            } else {
                lines.push(Line::from(Span::styled(
                    "Reading…",
                    Style::default().fg(t.muted),
                )));
            }
            frame.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .scroll((self.panel_scroll, 0)),
                Rect::new(body.x, body.y, body.width, body.height.saturating_sub(1)),
            );
            return;
        }

        if let Some(detail) = &self.detail {
            let content = Self::detail_lines(detail, body.width);
            frame.render_widget(
                Paragraph::new(content)
                    .wrap(Wrap { trim: true })
                    .scroll((self.detail_scroll, 0)),
                Rect::new(body.x, body.y, body.width, body.height.saturating_sub(1)),
            );
            return;
        }

        let body_area = Rect::new(
            body.x,
            body.y + 2,
            body.width,
            body.height.saturating_sub(2),
        );
        let sort = self.sort_context();
        directory::render_command_bar(
            frame,
            Rect::new(body.x, body.y, body.width, 1),
            "filter teams… (press /)",
            &self.filter,
            &sort,
        );
        if let Some(note) = &self.sort_note {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    note.clone(),
                    Style::default().fg(t.warning),
                )))
                .alignment(Alignment::Right),
                Rect::new(body.x, body.y + 1, body.width, 1),
            );
        }

        if let Some(text) = self.state_text() {
            frame.render_widget(
                Paragraph::new(text)
                    .wrap(Wrap { trim: true })
                    .alignment(Alignment::Left),
                body_area,
            );
        } else if self.total() == 0 {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    format!(" no team matches \"{}\"", self.filter),
                    Style::default().fg(tokens().warning),
                ))),
                body_area,
            );
        } else {
            let split = body_area.width >= 96 && body_area.height >= 5;
            let (list_area, preview_area) = if split {
                let chunks = Layout::horizontal([
                    Constraint::Percentage(55),
                    Constraint::Length(1),
                    Constraint::Min(30),
                ])
                .split(body_area);
                frame.render_widget(
                    Paragraph::new(vec![
                        Line::from(Span::styled(
                            "│",
                            Style::default().fg(t.muted)
                        ));
                        body_area.height as usize
                    ]),
                    chunks[1],
                );
                (
                    chunks[0],
                    Some(Rect::new(
                        chunks[2].x.saturating_add(2),
                        chunks[2].y,
                        chunks[2].width.saturating_sub(2),
                        chunks[2].height,
                    )),
                )
            } else {
                (body_area, None)
            };
            let id_width = if list_area.width >= 80 { 36 } else { 0 };
            let rows: Vec<Row> = self
                .matches()
                .iter()
                .enumerate()
                .map(|(index, team)| {
                    let selected = index == self.selected;
                    let mut facts = Vec::new();
                    if team.is_member {
                        facts.push("yours".to_string());
                    }
                    if team.can_manage {
                        facts.push("can manage".to_string());
                    }
                    facts.push(format!("{} members", team.member_count));
                    facts.push(format!("{} projects", team.project_count));
                    let name_style = if selected {
                        Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(t.text)
                    };
                    let pointer_style = if selected {
                        name_style
                    } else {
                        Style::default().fg(t.muted)
                    };
                    Row::new(vec![
                        Cell::from(Line::from(vec![
                            Span::styled(if selected { "› " } else { "  " }, pointer_style),
                            Span::styled(team.name.clone(), name_style),
                            Span::styled(
                                format!("   {}", facts.join(" · ")),
                                Style::default().fg(t.muted),
                            ),
                        ])),
                        Cell::from(if id_width > 0 {
                            team.id.clone()
                        } else {
                            String::new()
                        })
                        .style(Style::default().fg(t.muted)),
                    ])
                })
                .collect();

            let mut state = TableState::default();
            state.select(if rows.is_empty() {
                None
            } else {
                Some(self.selected)
            });
            let table = Table::new(rows, [Constraint::Min(24), Constraint::Length(id_width)])
                .column_spacing(2);
            frame.render_stateful_widget(table, list_area, &mut state);
            self.list_area = Some(list_area);
            self.list_offset = state.offset();

            if let Some(preview) = preview_area {
                if let Some(team) = self.matches().get(self.selected).copied() {
                    frame.render_widget(
                        Paragraph::new(Self::preview_lines(team)).wrap(Wrap { trim: true }),
                        preview,
                    );
                } else {
                    frame.render_widget(
                        Paragraph::new("No team selected.").style(Style::default().fg(t.muted)),
                        preview,
                    );
                }
            }
        }
    }

    fn set_filtering(&mut self, on: bool) {
        self.filtering = on;
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("/", "filter by name or id"),
            ("up/down", "move"),
            ("enter", "inspect the selected team's details"),
            ("n / j", "create a team / join with an invite code"),
            (
                "b / p",
                "open the shared board or presence in the team card",
            ),
            ("y / o", "copy the selected id / open it in the console"),
            ("s / shift+s", "change sort key / reverse direction"),
            ("ctrl+r", "read the list again"),
            ("tab / shift-tab", "switch directory tab"),
            ("esc", "close"),
        ]
    }
}
