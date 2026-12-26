impl Overlay for AgentDeck {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Deck
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
    }

    fn on_open(&mut self, app: &mut App) {
        self.attention_filter = AttentionFilterCache::default();
        self.inbox_selected_id = None;
        self.inbox_selected = 0;
        self.refresh(app);
        self.refresh_attention_filter(app);
        // The deck opens on the newest run: Alt+A is how you inspect the
        // delegation you just made, not the session itself. With rows in spawn
        // order the newest is the last row in flat view, and selecting by
        // spawn_seq covers the tree view too, where depth decides position.
        let newest = app
            .focus_agent
            .as_deref()
            .and_then(|id| {
                self.children
                    .iter()
                    .find(|child| child.agent_id == id)
                    .map(|child| child.spawn_seq)
            })
            .or_else(|| self.children.iter().map(|child| child.spawn_seq).max());
        if let Some(newest) = newest
            && let Some(index) = self.visible_position(|child| child.spawn_seq == newest)
        {
            self.selected = index;
        }
    }

    fn on_tick(&mut self, app: &mut App) {
        // A run that finishes while the deck is open lands without a keypress.
        self.refresh(app);
        self.refresh_attention_filter(app);
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        self.refresh_attention_filter(app);
        if self.steer_open {
            return self.handle_steer_key(key, app);
        }
        if self.detail_open {
            return self.handle_detail_key(key, app);
        }
        if self.searching {
            match key.code {
                KeyCode::Esc => {
                    self.searching = false;
                    self.restore_pre_search(app);
                }
                KeyCode::Enter => self.searching = false,
                KeyCode::Backspace => match self.mode {
                    Mode::Roster => {
                        self.query.pop();
                        self.selected = 0;
                    }
                    Mode::Inbox => {
                        self.inbox_query.pop();
                        self.inbox_selected = 0;
                    }
                },
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    match self.mode {
                        Mode::Roster => {
                            self.query.clear();
                            self.selected = 0;
                        }
                        Mode::Inbox => {
                            self.inbox_query.clear();
                            self.inbox_selected = 0;
                        }
                    }
                }
                KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    match self.mode {
                        Mode::Roster => {
                            self.query.push(ch);
                            self.selected = 0;
                        }
                        Mode::Inbox => {
                            self.inbox_query.push(ch);
                            self.inbox_selected = 0;
                        }
                    }
                }
                _ => {}
            }
            if self.mode == Mode::Roster {
                self.rebuild_filter();
                self.selected = self
                    .selected
                    .min(self.filtered_order.len().saturating_sub(1));
            } else {
                self.refresh_attention_filter(app);
            }
            return OverlayAction::None;
        }
        match key.code {
            KeyCode::Esc
                if match self.mode {
                    Mode::Roster => !self.query.is_empty(),
                    Mode::Inbox => !self.inbox_query.is_empty(),
                } =>
            {
                self.restore_pre_search(app);
                OverlayAction::None
            }
            KeyCode::Esc => OverlayAction::Close,
            KeyCode::Char('q') => OverlayAction::Close,
            KeyCode::Char('/') => {
                self.snapshot_pre_search();
                self.searching = true;
                OverlayAction::None
            }
            KeyCode::Tab => {
                self.peeked = None;
                self.mode = match self.mode {
                    Mode::Roster => Mode::Inbox,
                    Mode::Inbox => Mode::Roster,
                };
                OverlayAction::None
            }
            KeyCode::Up if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.scroll_inspector_by(-1);
                OverlayAction::None
            }
            KeyCode::Down if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.scroll_inspector_by(1);
                OverlayAction::None
            }
            KeyCode::PageUp if key.modifiers.contains(KeyModifiers::CONTROL) => {
                let page = self.inspector_viewport.max(1) as isize;
                self.scroll_inspector_by(-page);
                OverlayAction::None
            }
            KeyCode::PageDown if key.modifiers.contains(KeyModifiers::CONTROL) => {
                let page = self.inspector_viewport.max(1) as isize;
                self.scroll_inspector_by(page);
                OverlayAction::None
            }
            KeyCode::Home if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.inspector_scroll = 0;
                OverlayAction::None
            }
            KeyCode::End if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.inspector_scroll = self.inspector_max_scroll;
                OverlayAction::None
            }
            KeyCode::Up => {
                match self.mode {
                    Mode::Roster => {
                        let len = self.filtered_order.len();
                        if len > 0 {
                            self.selected = self.selected.saturating_sub(1);
                            self.peeked = None;
                        }
                    }
                    Mode::Inbox => {
                        self.inbox_selected = self.inbox_selected.saturating_sub(1);
                    }
                }
                OverlayAction::None
            }
            KeyCode::Down => {
                match self.mode {
                    Mode::Roster => {
                        let len = self.filtered_order.len();
                        if len > 0 {
                            self.selected = (self.selected + 1).min(len - 1);
                            self.peeked = None;
                        }
                    }
                    Mode::Inbox => {
                        let len = self.attention_filter.source_indexes.len();
                        if len > 0 {
                            self.inbox_selected = (self.inbox_selected + 1).min(len - 1);
                        }
                    }
                }
                OverlayAction::None
            }
            KeyCode::PageUp | KeyCode::PageDown => {
                let page = 8usize;
                let forward = key.code == KeyCode::PageDown;
                match self.mode {
                    Mode::Roster => {
                        let len = self.filtered_order.len();
                        if forward {
                            self.selected = self
                                .selected
                                .saturating_add(page)
                                .min(len.saturating_sub(1));
                        } else {
                            self.selected = self.selected.saturating_sub(page);
                        }
                        self.peeked = None;
                    }
                    Mode::Inbox => {
                        let len = self.attention_filter.source_indexes.len();
                        if forward {
                            self.inbox_selected = self
                                .inbox_selected
                                .saturating_add(page)
                                .min(len.saturating_sub(1));
                        } else {
                            self.inbox_selected = self.inbox_selected.saturating_sub(page);
                        }
                    }
                }
                OverlayAction::None
            }
            KeyCode::Home | KeyCode::End => {
                let end = key.code == KeyCode::End;
                match self.mode {
                    Mode::Roster => {
                        self.selected = if end {
                            self.filtered_order.len().saturating_sub(1)
                        } else {
                            0
                        };
                        self.peeked = None;
                    }
                    Mode::Inbox => {
                        self.inbox_selected = if end {
                            self.attention_filter.source_indexes.len().saturating_sub(1)
                        } else {
                            0
                        };
                    }
                }
                OverlayAction::None
            }
            KeyCode::F(5) => {
                self.refresh(app);
                OverlayAction::None
            }
            KeyCode::Enter => {
                if self.mode == Mode::Inbox {
                    // Keep it pending while the user reviews and drafts a
                    // response. Focus removes it only after the steer succeeds.
                    if let Some(request) = self
                        .attention_filter
                        .source_indexes
                        .get(self.inbox_selected)
                        .and_then(|index| app.delegator.as_ref()?.attention().get(*index))
                        .cloned()
                    {
                        app.focus_agent = Some(request.run_id.clone());
                        app.focus_attention = Some(request.id.clone());
                        app.push(
                            crate::tui::app::EntryRole::Info,
                            format!(
                                "attention {} opened for {} — still waiting for your response",
                                request.id, request.run_id
                            ),
                        );
                        return OverlayAction::Push(OverlayKind::Focus);
                    }
                    return OverlayAction::None;
                }
                // Enter opens the child as a real conversation, matching the
                // main agent's interface. `d` keeps the tabbed audit page for
                // when the job is evidence, not a chat.
                if let Some(child) = self.selected_child() {
                    app.focus_agent = Some(child.agent_id.clone());
                    return OverlayAction::Push(OverlayKind::Focus);
                }
                OverlayAction::None
            }
            KeyCode::Char('d')
                if self.mode == Mode::Roster && !key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.open_detail();
                OverlayAction::None
            }
            KeyCode::Char(' ') => {
                if let Some(child) = self.selected_child().cloned() {
                    self.peeked = Some(self.log_tail_of(app, &child));
                }
                OverlayAction::None
            }
            KeyCode::Char('p') => {
                if let Some(child) = self.selected_child().cloned() {
                    self.peeked = Some(self.receipt_of(app, &child));
                }
                OverlayAction::None
            }
            KeyCode::Char('m') => {
                // Merge is a command: say where the work lives and what a merge
                // needs, in the transcript, rather than pretending it happened.
                if let Some(child) = self.selected_child().cloned() {
                    app.push(
                        crate::tui::app::EntryRole::Info,
                        match &child.worktree {
                            Some(worktree) => format!(
                                "merge {} — worktree: {worktree}\n  git -C {} diff HEAD --stat, then git merge, then /vault conflicts",
                                child.agent_id, worktree
                            ),
                            None => format!(
                                "merge {} — no worktree; the child ran read-only, nothing to merge",
                                child.agent_id
                            ),
                        },
                    );
                }
                OverlayAction::None
            }
            KeyCode::Char('t') => {
                let selected_id = self.selected_child().map(|child| child.agent_id.clone());
                self.tree_view = !self.tree_view;
                self.rebuild_order();
                self.rebuild_filter();
                let selected_index = selected_id.and_then(|selected_id| {
                    self.visible_position(|child| child.agent_id == selected_id)
                });
                if let Some(index) = selected_index {
                    self.selected = index;
                }
                OverlayAction::None
            }
            KeyCode::Char('s') => {
                // Open the real steer composer when the runtime can deliver a
                // note; otherwise show the not-wired answer, never a dead box.
                if self.mode == Mode::Roster
                    && let Some(child) = self.selected_child().cloned()
                {
                    self.open_steer(app, &child);
                }
                OverlayAction::None
            }
            KeyCode::Char('a') if self.mode == Mode::Inbox => {
                self.review_allow_once(app);
                OverlayAction::None
            }
            KeyCode::Char('d') if self.mode == Mode::Inbox => {
                self.review_deny(app);
                OverlayAction::None
            }
            KeyCode::Char('x') => {
                // Stop one child; the parent and siblings keep running.
                if let Some(child) = self.selected_child().cloned() {
                    let id = child.agent_id.clone();
                    if let Some(delegator) = app.delegator.as_mut() {
                        match delegator.stop_one(&id) {
                            Ok(true) => app.push(
                                crate::tui::app::EntryRole::Info,
                                format!("stopped {id} — parent and siblings untouched"),
                            ),
                            Ok(false) => app.push(
                                crate::tui::app::EntryRole::Info,
                                format!("{id} is already stopped"),
                            ),
                            Err(error) => app.push(
                                crate::tui::app::EntryRole::Error,
                                format!("stop {id}: {error}"),
                            ),
                        }
                    }
                    self.refresh(app);
                }
                OverlayAction::None
            }
            KeyCode::Char('r') => {
                if let Some(child) = self.selected_child().cloned() {
                    let id = child.agent_id.clone();
                    if let Some(delegator) = app.delegator.as_mut() {
                        match delegator.revive(&id) {
                            Ok(()) => app.push(
                                crate::tui::app::EntryRole::Info,
                                format!("revived {id} — log and history kept"),
                            ),
                            Err(error) => app.push(
                                crate::tui::app::EntryRole::Error,
                                format!("revive {id}: {error}"),
                            ),
                        }
                    }
                    self.refresh(app);
                }
                OverlayAction::None
            }
            KeyCode::Char('i') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                // Interrupt: the whole subtree stops, not one child.
                if let Some(child) = self.selected_child().cloned() {
                    let id = child.agent_id.clone();
                    if let Some(delegator) = app.delegator.as_mut() {
                        match delegator.cancel(&id) {
                            Ok(stopped) => app.push(
                                crate::tui::app::EntryRole::Info,
                                format!("interrupted {id} — {stopped} run(s) stopped"),
                            ),
                            Err(error) => app.push(
                                crate::tui::app::EntryRole::Error,
                                format!("interrupt {id}: {error}"),
                            ),
                        }
                    }
                    self.refresh(app);
                }
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent, app: &mut App) -> OverlayAction {
        if self.detail_open || self.steer_open || self.searching {
            return OverlayAction::None;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.scroll_inspector_by(-3);
                return OverlayAction::None;
            }
            MouseEventKind::ScrollDown => {
                self.scroll_inspector_by(3);
                return OverlayAction::None;
            }
            _ => {}
        }
        if !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            return OverlayAction::None;
        }
        let row = self
            .row_hits
            .iter()
            .find(|(top, _)| mouse.row == *top || mouse.row == top.saturating_add(1))
            .map(|(_, index)| *index);
        let Some(index) = row else {
            return OverlayAction::None;
        };
        self.selected = index;
        self.peeked = None;
        if let Some(child) = self.selected_child() {
            app.focus_agent = Some(child.agent_id.clone());
            return OverlayAction::Push(OverlayKind::Focus);
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        self.refresh_attention_filter(app);
        let t = tokens();
        if self.steer_open {
            self.render_steer_panel(frame, area);
            return;
        }
        if self.detail_open {
            self.render_detail_panel(frame, area, app);
            return;
        }
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        let inbox_len = app
            .delegator
            .as_ref()
            .map(|d| d.attention().len())
            .unwrap_or(0);
        let compact = area.width < 100;
        let header_height = 2.min(area.height);
        let footer_height = 1.min(area.height.saturating_sub(header_height));
        let body_height = area.height.saturating_sub(header_height + footer_height);
        let vertical = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(header_height),
                Constraint::Length(body_height),
                Constraint::Length(footer_height),
            ])
            .split(area);

        // Title band: title and mode chips on one line, compact totals or the
        // search field on the next. No run-on "· N needs you" sentence.
        let counters = self.deck_counters(area.width as usize);
        let tab_style = |active: bool, attention: bool| {
            if active {
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
            } else if attention {
                Style::default().fg(t.warning)
            } else {
                Style::default().fg(t.muted)
            }
        };
        let second_line = if self.searching {
            let query = match self.mode {
                Mode::Roster => &self.query,
                Mode::Inbox => &self.inbox_query,
            };
            Line::from(vec![
                Span::styled("Search  ", Style::default().fg(t.muted)),
                Span::styled("/", Style::default().fg(t.accent)),
                Span::styled(query.clone(), Style::default().fg(t.text)),
                Span::styled("▏", Style::default().fg(t.accent)),
            ])
        } else {
            Line::from(Span::styled(
                truncate_row(&counters, area.width as usize),
                Style::default().fg(t.muted),
            ))
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(vec![
                    Span::styled(
                        "Agent Deck",
                        Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("   "),
                    Span::styled(
                        format!("Runs {}", self.children.len()),
                        tab_style(self.mode == Mode::Roster, false),
                    ),
                    Span::raw("   "),
                    Span::styled(
                        format!("Needs you {inbox_len}"),
                        tab_style(self.mode == Mode::Inbox, inbox_len > 0),
                    ),
                ]),
                second_line,
            ]),
            vertical[0],
        );

        if self.mode == Mode::Roster && self.children.is_empty() && inbox_len == 0 {
            let empty = vec![
                Line::from(Span::styled(
                    "No delegated runs yet",
                    Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    "Delegate a bounded task from chat with /delegate <agent> <task>.",
                    Style::default().fg(t.muted),
                )),
                Line::from(Span::styled(
                    "Runs and their returned work will appear here.",
                    Style::default().fg(t.muted),
                )),
            ];
            frame.render_widget(
                Paragraph::new(empty).wrap(ratatui::widgets::Wrap { trim: true }),
                vertical[1],
            );
            frame.render_widget(
                Paragraph::new(truncate_row(
                    "/delegate start  ·  Esc return to chat",
                    area.width as usize,
                ))
                .style(Style::default().fg(t.muted)),
                vertical[2],
            );
            return;
        }

        let body = vertical[1];
        let show_rail = !compact && body.width >= 100;
        let columns = if show_rail {
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
                .split(body)
        } else {
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(100), Constraint::Length(0)])
                .split(body)
        };
        let (list_area, compact_detail_area) = if show_rail {
            (columns[0], None)
        } else if body.height >= 10 {
            let list_height = (body.height / 3).clamp(5, 8);
            // One blank row separates the runs list from the inspector; the
            // inspector itself leaves another blank row under its own title.
            let sections = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(list_height),
                    Constraint::Length(1),
                    Constraint::Min(3),
                ])
                .split(body);
            (sections[0], Some(sections[2]))
        } else {
            (body, None)
        };
        let roster_total = self.filtered_order.len();
        let visible_attention = &self.attention_filter.source_indexes;
        let inbox_total = app
            .delegator
            .as_ref()
            .map(|delegator| delegator.attention().len())
            .unwrap_or(0);
        // Two lines per run: identity and spend on the first, the assigned task
        // or current activity on the second. A quiet list header appears only
        // while a search narrows the list.
        let list_header = match self.mode {
            Mode::Roster if !self.query.is_empty() => Some(format!(
                "Runs  {roster_total} of {}{}",
                self.children.len(),
                if self.searching {
                    String::new()
                } else {
                    format!("  ·  {}", self.query)
                }
            )),
            Mode::Inbox if !self.inbox_query.is_empty() => Some(format!(
                "Needs you  {} of {inbox_total}{}",
                visible_attention.len(),
                if self.searching {
                    String::new()
                } else {
                    format!("  ·  {}", self.inbox_query)
                }
            )),
            _ => None,
        };
        let header_rows = u16::from(list_header.is_some());
        let row_height = if self.mode == Mode::Roster { 2 } else { 1 };
        let content_height = list_area.height.saturating_sub(header_rows) as usize;
        // Reserve two lines for the sentence-case group labels so the centred
        // window always fits even when both groups appear inside it.
        let viewport = if self.mode == Mode::Roster {
            content_height.saturating_sub(2) / row_height
        } else {
            content_height / row_height
        };
        let roster_window = Self::row_window(roster_total, self.selected, viewport);
        let inbox_window = Self::row_window(visible_attention.len(), self.inbox_selected, viewport);
        // Words replace glyphs in screen-reader mode; colour is only ever an
        // extra cue, so a NO_COLOR palette loses no meaning either way.
        let plain = !matches!(app.screen_reader, crate::tui::app::ScreenReaderMode::Off);
        let mut rows: Vec<ListItem<'static>> = Vec::new();
        let mut row_heights: Vec<usize> = Vec::new();
        let mut row_owners: Vec<Option<usize>> = Vec::new();
        let mut selected_row: Option<usize> = None;

        if self.mode == Mode::Inbox {
            for (visible_index, source_index) in visible_attention
                .iter()
                .enumerate()
                .skip(inbox_window.start)
                .take(inbox_window.len())
            {
                let Some(request) = app
                    .delegator
                    .as_ref()
                    .and_then(|delegator| delegator.attention().get(*source_index))
                else {
                    continue;
                };
                let selected = visible_index == self.inbox_selected;
                if selected {
                    selected_row = Some(rows.len());
                }
                let marker = if plain {
                    if selected { "sel " } else { "    " }
                } else {
                    ""
                };
                let marker_width = marker.chars().count();
                let detail = format!("{} · {}", request.kind, request.summary);
                let detail_width = (list_area.width as usize)
                    .saturating_sub(marker_width + request.agent.chars().count() + 2);
                rows.push(ListItem::new(Line::from(vec![
                    Span::styled(marker, Style::default().fg(t.accent)),
                    Span::styled(
                        request.agent.clone(),
                        Style::default()
                            .fg(if selected { t.accent } else { t.text })
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("  "),
                    Span::styled(
                        truncate_row(&detail, detail_width),
                        Style::default().fg(t.muted),
                    ),
                ])));
                row_heights.push(1);
                row_owners.push(None);
            }
        } else {
            let mut current_group: Option<&'static str> = None;
            for (index, child) in self.visible_window(roster_window.clone()) {
                let group = run_group(child.status);
                if current_group != Some(group) {
                    rows.push(ListItem::new(Line::from(Span::styled(
                        group,
                        Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
                    ))));
                    row_heights.push(1);
                    row_owners.push(None);
                    current_group = Some(group);
                }
                let selected = index == self.selected;
                if selected {
                    selected_row = Some(rows.len());
                }
                // Colour is decoration only: the phase is carried by the
                // glyph or, in screen-reader mode, by its written label.
                let status_color = match child.status {
                    AgentStatus::Running => t.text,
                    AgentStatus::Done => t.success,
                    AgentStatus::Failed => t.error,
                    AgentStatus::Waiting => t.warning,
                    AgentStatus::Orphaned => t.warning,
                    AgentStatus::Killed | AgentStatus::Parked | AgentStatus::Starting => t.muted,
                };
                let indent = if self.tree_view {
                    "  ".repeat(child.depth.min(8))
                } else {
                    String::new()
                };
                let marker = if plain {
                    if selected { "sel " } else { "    " }
                } else {
                    ""
                };
                let status = if plain {
                    format!("{} ", child.status.label())
                } else {
                    format!("{} ", child.status.glyph())
                };
                let marker_width = marker.chars().count();
                let status_width = status.chars().count();
                let indent_width = indent.chars().count();
                let role_text = format!("{indent}{}", child.role);
                let role = Span::styled(
                    role_text.clone(),
                    Style::default()
                        .fg(if selected { t.accent } else { t.text })
                        .add_modifier(Modifier::BOLD),
                );
                let usage = child
                    .usage
                    .map(|usage| {
                        format!(
                            "{}{} tok",
                            if usage.estimated { "~" } else { "" },
                            crate::tui::app::compact_tokens(usage.tokens)
                        )
                    })
                    .unwrap_or_else(|| "usage —".to_string());
                let duration = self.active_duration(child).unwrap_or_default();
                let metrics = if duration.is_empty() {
                    usage
                } else {
                    format!("{usage} · {duration}")
                };
                // Right-align metrics without a table widget: the roster is
                // a list of cards, not a spreadsheet, and a wide terminal
                // should not leave the number stranded beside the name.
                let left_width =
                    marker_width + status_width + indent_width + child.role.chars().count();
                let gap = (list_area.width as usize)
                    .saturating_sub(left_width + metrics.chars().count() + 2)
                    .max(1);
                let line_one = Line::from(vec![
                    Span::styled(marker, Style::default().fg(t.accent)),
                    Span::styled(status, Style::default().fg(status_color)),
                    role,
                    Span::raw(" ".repeat(gap)),
                    Span::styled(metrics, Style::default().fg(t.muted)),
                ]);
                let activity = child.current.as_deref().unwrap_or(&child.task);
                let description_indent = " ".repeat(marker_width + status_width + indent_width);
                let description_width = list_area
                    .width
                    .saturating_sub(description_indent.chars().count() as u16)
                    as usize;
                let line_two = Line::from(vec![
                    Span::raw(description_indent),
                    Span::styled(
                        truncate_row(activity, description_width),
                        Style::default().fg(t.muted),
                    ),
                ]);
                rows.push(ListItem::new(vec![line_one, line_two]));
                row_heights.push(row_height);
                row_owners.push(Some(index));
            }
        }
        let empty_message = if self.mode == Mode::Roster {
            if self.query.is_empty() {
                "No delegated runs yet"
            } else {
                "No runs match this search"
            }
        } else if !self.inbox_query.is_empty() {
            "No requests match this search"
        } else {
            "No requests waiting for you"
        };
        if rows.is_empty() {
            rows.push(ListItem::new(Line::from(Span::styled(
                empty_message,
                Style::default().fg(t.muted),
            ))));
            row_heights.push(1);
            row_owners.push(None);
        }
        if let Some(header) = &list_header {
            frame.render_widget(
                Paragraph::new(truncate_row(header, list_area.width as usize))
                    .style(Style::default().fg(t.muted)),
                Rect {
                    height: 1,
                    ..list_area
                },
            );
        }
        let content_area = Rect {
            y: list_area.y.saturating_add(header_rows),
            height: list_area.height.saturating_sub(header_rows),
            ..list_area
        };
        let list = List::new(rows)
            .highlight_symbol("")
            .highlight_style(Style::default());
        let mut list_state = ListState::default();
        list_state.select(selected_row);
        // Click targets follow the rendered rows, so group labels never
        // shift a hit onto the run below them.
        let mut top = content_area.y;
        self.row_hits = row_owners
            .iter()
            .zip(row_heights)
            .filter_map(|(owner, height)| {
                let hit = owner
                    .filter(|_| self.mode == Mode::Roster && top < content_area.bottom())
                    .map(|index| (top, index));
                top = top.saturating_add(height as u16);
                hit
            })
            .collect();
        frame.render_stateful_widget(list, content_area, &mut list_state);

        if show_rail || compact_detail_area.is_some() {
            let detail_area = if show_rail {
                columns[1]
            } else {
                compact_detail_area.expect("compact details were allocated")
            };
            if show_rail {
                frame.render_widget(
                    Block::default()
                        .borders(Borders::LEFT)
                        .border_style(Style::default().fg(t.border)),
                    detail_area,
                );
            }
            let inset = if show_rail { 2 } else { 0 };
            let content_x = detail_area.x.saturating_add(inset);
            let content_width = detail_area.width.saturating_sub(inset);
            let detail_title = Rect {
                x: content_x,
                y: detail_area.y,
                width: content_width,
                height: 1.min(detail_area.height),
            };
            let detail = if self.mode == Mode::Inbox {
                self.attention_review_lines(app)
            } else {
                self.inspector_lines(app)
            };
            let mut primary = false;
            let mut styled = Vec::with_capacity(detail.len() + 1);
            // One quiet row between the panel title and the dossier.
            styled.push(Line::from(""));
            for (index, line) in detail.into_iter().enumerate() {
                if is_inspector_heading(&line) {
                    primary = matches!(line.as_str(), "Task" | "Current" | "Failure" | "Inspect");
                    styled.push(Line::from(Span::styled(
                        line,
                        Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
                    )));
                } else if line.starts_with('█') || line.starts_with('░') {
                    styled.push(Line::from(Span::styled(
                        line,
                        Style::default().fg(t.accent),
                    )));
                } else if line.starts_with('~') || index == 0 {
                    styled.push(Line::from(Span::styled(
                        line,
                        Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                    )));
                } else if line.is_empty() {
                    primary = false;
                    styled.push(Line::from(""));
                } else if primary {
                    styled.push(Line::from(Span::styled(line, Style::default().fg(t.text))));
                } else if line.starts_with("Allow once") {
                    styled.push(Line::from(Span::styled(
                        line,
                        Style::default().fg(t.accent),
                    )));
                } else {
                    styled.push(Line::from(Span::styled(line, Style::default().fg(t.muted))));
                }
            }
            // A blank row after the title keeps the dossier from touching the
            // panel header; the same gap exists between the list and the panel.
            let detail_content = Rect {
                x: content_x,
                y: detail_area.y.saturating_add(2),
                width: content_width,
                height: detail_area.height.saturating_sub(2),
            };
            let paragraph = Paragraph::new(styled)
                .style(Style::default().fg(t.muted))
                .wrap(ratatui::widgets::Wrap { trim: true });
            let total_rows = paragraph.line_count(detail_content.width);
            let selection_key = match self.mode {
                Mode::Roster => self
                    .selected_child()
                    .map(|child| format!("run:{}", child.agent_id)),
                Mode::Inbox => Some(format!(
                    "inbox:{}",
                    self.inbox_selected_id.as_deref().unwrap_or("none")
                )),
            };
            if self.inspector_run_id != selection_key {
                self.inspector_run_id = selection_key;
                self.inspector_scroll = 0;
            }
            let max_scroll = total_rows.saturating_sub(detail_content.height as usize);
            self.inspector_max_scroll = max_scroll;
            self.inspector_viewport = (detail_content.height as usize).max(1);
            self.inspector_scroll = self.inspector_scroll.min(max_scroll);
            let title_text = if self.mode == Mode::Inbox {
                "REQUEST"
            } else {
                "INSPECTOR"
            };
            let scroll_note = if total_rows > detail_content.height as usize {
                format!(
                    "   {}/{}   Ctrl+↑↓",
                    (self.inspector_scroll + 1).min(total_rows.max(1)),
                    total_rows
                )
            } else {
                String::new()
            };
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(
                        title_text,
                        Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(scroll_note, Style::default().fg(t.muted)),
                ])),
                detail_title,
            );
            frame.render_widget(
                paragraph.scroll((
                    self.inspector_scroll.min(u16::MAX as usize) as u16,
                    0,
                )),
                detail_content,
            );
        }

        let footer = if self.mode == Mode::Inbox {
            if self.searching {
                "type to filter  ·  Enter apply  ·  Esc clear"
            } else if !self.inbox_query.is_empty() {
                "↑↓ move  ·  a allow  ·  d deny  ·  Enter open  ·  Esc clear"
            } else {
                "↑↓ move  ·  a allow  ·  d deny  ·  Enter open  ·  Tab runs"
            }
        } else if self.searching {
            "type to filter  ·  Enter apply  ·  Esc clear"
        } else if !self.query.is_empty() {
            "↑↓ move  ·  Enter open  ·  d detail  ·  / search  ·  Esc clear"
        } else if area.width < 72 {
            "↑↓ move  ·  Enter open  ·  d detail  ·  Esc close"
        } else {
            "↑↓ move  ·  Enter open  ·  d detail  ·  s steer  ·  Tab inbox  ·  Esc close"
        };
        frame.render_widget(
            Paragraph::new(truncate_row(footer, area.width as usize))
                .style(Style::default().fg(t.muted)),
            vertical[2],
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("↑↓", "navigate"),
            ("Home/End", "first / last run"),
            ("PgUp/PgDn", "move by page"),
            ("Ctrl+↑↓ / wheel", "scroll the inspector"),
            ("Ctrl+PgUp/PgDn", "page the inspector"),
            ("F5", "refresh roster"),
            ("/", "search runs or requests"),
            ("Enter", "open the child run as a conversation"),
            ("d", "open the read-only run detail page"),
            ("Tab", "runs ⇄ needs you; page detail tabs"),
            ("Space", "peek recent events"),
            ("m", "show worktree merge instructions"),
            ("p", "show run receipt"),
            ("t", "flat/tree"),
            (
                "s",
                "open the real steer composer, or an honest not-wired state",
            ),
            ("a / d", "allow once / deny the focused attention request"),
            ("1-4", "Overview / Activity / Result / Details"),
            ("x", "stop one child"),
            ("r", "revive"),
            ("Ctrl+i", "interrupt subtree"),
            ("Esc/q", "close"),
        ]
    }
}
