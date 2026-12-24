impl Overlay for HelpOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Help
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.open();
    }

    fn hide(&mut self) {
        self.visible = false;
        self.search_mode = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        // Handle search mode
        if self.search_mode {
            match key.code {
                KeyCode::Esc => {
                    self.search_mode = false;
                    self.search_query.clear();
                    self.search_cursor = 0;
                    self.update_filtered();
                }
                KeyCode::Enter => {
                    self.search_mode = false;
                }
                KeyCode::Char('c') if ctrl => {
                    self.copy_selected(app);
                }
                KeyCode::Char(ch) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                    self.search_query.insert(self.search_cursor, ch);
                    self.search_cursor += 1;
                    self.update_filtered();
                }
                KeyCode::Backspace => {
                    if self.search_cursor > 0 {
                        self.search_cursor -= 1;
                        self.search_query.remove(self.search_cursor);
                        self.update_filtered();
                    }
                }
                KeyCode::Delete => {
                    if self.search_cursor < self.search_query.len() {
                        self.search_query.remove(self.search_cursor);
                        self.update_filtered();
                    }
                }
                KeyCode::Left => {
                    if self.search_cursor > 0 {
                        self.search_cursor -= 1;
                    }
                }
                KeyCode::Right => {
                    if self.search_cursor < self.search_query.len() {
                        self.search_cursor += 1;
                    }
                }
                KeyCode::Up => {
                    if self.selected > 0 {
                        self.selected -= 1;
                        self.list_state.select(Some(self.selected));
                    }
                }
                KeyCode::Down if self.selected + 1 < self.filtered_bindings.len() => {
                    self.selected += 1;
                    self.list_state.select(Some(self.selected));
                }
                _ => {}
            }
            return OverlayAction::None;
        }

        match key.code {
            KeyCode::Esc => return OverlayAction::Close,
            KeyCode::Char('q') => return OverlayAction::Close,
            KeyCode::Char('/') => {
                self.search_mode = true;
                self.search_query.clear();
                self.search_cursor = 0;
            }
            KeyCode::Tab => {
                self.active_tab = (self.active_tab + 1) % self.tabs.len();
                self.selected = 0;
                self.list_state.select(Some(0));
            }
            KeyCode::BackTab => {
                self.active_tab = (self.active_tab + self.tabs.len() - 1) % self.tabs.len();
                self.selected = 0;
                self.list_state.select(Some(0));
            }
            KeyCode::Up => {
                let _len = match self.tab() {
                    HelpTab::Global => self
                        .global_help
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Overlays => Self::build_overlay_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Commands => Self::build_command_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Shortcuts => Self::build_shortcut_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                };
                if self.selected > 0 {
                    self.selected -= 1;
                    self.list_state.select(Some(self.selected));
                }
            }
            KeyCode::Down => {
                let len = match self.tab() {
                    HelpTab::Global => self
                        .global_help
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Overlays => Self::build_overlay_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Commands => Self::build_command_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Shortcuts => Self::build_shortcut_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                };
                if self.selected + 1 < len {
                    self.selected += 1;
                    self.list_state.select(Some(self.selected));
                }
            }
            KeyCode::PageUp => {
                self.selected = self.selected.saturating_sub(10);
                self.list_state.select(Some(self.selected));
            }
            KeyCode::PageDown => {
                let len = match self.tab() {
                    HelpTab::Global => self
                        .global_help
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Overlays => Self::build_overlay_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Commands => Self::build_command_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Shortcuts => Self::build_shortcut_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                };
                self.selected = (self.selected + 10).min(len.saturating_sub(1));
                self.list_state.select(Some(self.selected));
            }
            KeyCode::Home => {
                self.selected = 0;
                self.list_state.select(Some(0));
            }
            KeyCode::End => {
                let len = match self.tab() {
                    HelpTab::Global => self
                        .global_help
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Overlays => Self::build_overlay_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Commands => Self::build_command_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Shortcuts => Self::build_shortcut_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                };
                self.selected = len.saturating_sub(1);
                self.list_state.select(Some(self.selected));
            }
            KeyCode::Char('c') if ctrl => {
                self.copy_selected(app);
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible {
            return;
        }
        let t = tokens();

        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),                                    // Tabs
                Constraint::Length(if self.search_mode { 3 } else { 0 }), // Search bar
                Constraint::Min(0),                                       // Content
                // Three rows, not two: a bordered block in a two-row chunk
                // has no interior row, so the footer text never drew at all.
                Constraint::Length(3), // Help footer
            ])
            .split(area);

        // Tabs
        let tab_titles: Vec<&str> = self
            .tabs
            .iter()
            .map(|tab| match tab {
                HelpTab::Global => "Global",
                HelpTab::Overlays => "Overlays",
                HelpTab::Commands => "Commands",
                HelpTab::Shortcuts => "Shortcuts",
            })
            .collect();
        let tabs = Tabs::new(tab_titles)
            .block(Block::default().borders(Borders::ALL).title(" Help "))
            .select(self.active_tab)
            .style(Style::default().fg(t.muted))
            .highlight_style(Style::default().fg(t.accent).add_modifier(Modifier::BOLD));
        frame.render_widget(tabs, chunks[0]);

        // Content is always the third chunk. The search bar is chunks[1] and
        // collapses to zero height when it is closed, so using it here drew the
        // whole list into a zero-height rect and the overlay looked empty.
        let content_area = chunks[2];

        // Search bar
        if self.search_mode {
            let search_text = format!("/{}_", self.search_query);
            let search = Paragraph::new(search_text)
                .style(Style::default().fg(t.accent))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(" Search (Esc to cancel) "),
                );
            frame.render_widget(search, chunks[1]);

            // Show cursor
            frame.set_cursor_position((
                chunks[1].x + 2 + self.search_cursor as u16,
                chunks[1].y + 1,
            ));
        }

        // Content
        if self.search_mode && !self.search_query.is_empty() {
            self.render_search_results(frame, content_area);
        } else {
            match self.tab() {
                HelpTab::Global => self.render_global_help(frame, content_area),
                HelpTab::Overlays => self.render_overlay_help(frame, content_area),
                HelpTab::Commands => self.render_command_help(frame, content_area),
                HelpTab::Shortcuts => self.render_shortcut_help(frame, content_area),
            }
        }

        // Help footer
        let help_text = if self.search_mode {
            "type to filter · ↑↓: navigate · enter: exit search · ctrl+c: copy selected · esc: clear search"
        } else {
            "↑↓: navigate · pgup/pgdn: page · home/end: top/bottom · /: search · tab: next tab · ctrl+c: copy selected · esc: close"
        };
        let help = Paragraph::new(help_text)
            .style(Style::default().fg(t.muted))
            .block(Block::default().borders(Borders::ALL));
        frame.render_widget(help, chunks[chunks.len() - 1]);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("/help", "Open help overlay"),
            ("Tab", "Switch tabs (Global/Overlays/Commands/Shortcuts)"),
            ("↑/↓", "Navigate"),
            ("PgUp/PgDn", "Page up/down"),
            ("Home/End", "First/last"),
            ("/", "Search/filter"),
            ("Ctrl+C", "Copy selected binding to the clipboard"),
            ("Esc", "Close overlay"),
        ]
    }
}
