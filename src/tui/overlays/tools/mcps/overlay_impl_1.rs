impl Overlay for McpsOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Mcps
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.selected = 0;
        self.tab = Tab::Hosts;
        self.query.clear();
        self.searching = false;
        self.server_filter = ServerFilter::All;
        self.install_name = None;
        self.install_targets.clear();
        self.clear_note();
        self.show_help = false;
        self.live.reset_view();
    }

    fn on_open(&mut self, app: &mut App) {
        self.ctx = app.ctx.clone();
        self.ensure_live_dir();
        self.reload();
        // A mint that finished while this screen was closed was parked on
        // the app; opening is where it lands, after the reload above has
        // had its say about the environment token.
        if let Some(minted) = app.pending_mcp_token.take() {
            self.apply_mint_result(minted.result);
        }
        if self.tab == Tab::Live {
            self.live.poll();
        }
    }

    fn on_tick(&mut self, app: &mut App) {
        // The run loop ticks open overlays every poll pass (the keyboard
        // poll times out at 150ms idle / 80ms animating, see `tui::run`),
        // so the journal tail refreshes without anyone pressing a key.
        // `handle_key` polls as well, which keeps the stream current on
        // the very keypress that acts on it.
        if self.tab == Tab::Live {
            self.live.poll();
        }
        self.poll_host_state();
        // A finished mint parks on the app (the run loop drained it there);
        // an open screen collects it here, a closed one on its next open.
        if let Some(minted) = app.pending_mcp_token.take() {
            self.apply_mint_result(minted.result);
        }
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        if self.tab == Tab::Live {
            // Every key first tails the journal, so an arrow acts on the
            // newest stream rather than the one from the last frame.
            self.live.poll();
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('?') if !ctrl && !self.searching => {
                self.show_help = !self.show_help;
                self.help_scroll = 0;
                OverlayAction::None
            }
            KeyCode::Esc => {
                if self.show_help {
                    self.show_help = false;
                    self.help_scroll = 0;
                } else if self.tab == Tab::Servers && self.install_name.is_some() {
                    self.cancel_install_picker();
                } else if self.tab == Tab::Hosts && self.note.is_some()
                    || self.outcome.is_some()
                    || self.receipt_status.is_some()
                {
                    // Undo the last thing that changed before closing the
                    // screen: esc dismisses a note, the second press closes.
                    self.clear_note();
                } else if self.searching {
                    self.searching = false;
                    self.query.clear();
                    self.selected = 0;
                } else if self.tab == Tab::Live && self.live.detail_open() {
                    // Esc folds the detail block first; the next press
                    // closes the screen, as the footer says.
                    self.live.close_detail();
                } else {
                    return OverlayAction::Close;
                }
                OverlayAction::None
            }
            KeyCode::Tab | KeyCode::Right if !self.searching => {
                if self.install_name.is_some() {
                    self.cancel_install_picker();
                }
                self.tab = self.tab.next(1);
                self.selected = 0;
                self.clear_note();
                if self.tab == Tab::Live {
                    self.live.poll();
                }
                OverlayAction::None
            }
            KeyCode::BackTab | KeyCode::Left if !self.searching => {
                if self.install_name.is_some() {
                    self.cancel_install_picker();
                }
                self.tab = self.tab.next(-1);
                self.selected = 0;
                self.clear_note();
                if self.tab == Tab::Live {
                    self.live.poll();
                }
                OverlayAction::None
            }
            KeyCode::Char(' ') if !ctrl && !self.searching => {
                self.space();
                OverlayAction::None
            }
            KeyCode::Char('/') if !ctrl && !self.searching => {
                self.searching = true;
                self.query.clear();
                self.selected = 0;
                self.clear_note();
                OverlayAction::None
            }
            KeyCode::Char(ch) if self.searching && !ctrl => {
                self.query.push(ch);
                self.selected = 0;
                self.clear_note();
                OverlayAction::None
            }
            KeyCode::Backspace if self.searching => {
                self.query.pop();
                self.selected = 0;
                self.clear_note();
                OverlayAction::None
            }
            KeyCode::Enter if self.searching => {
                self.searching = false;
                OverlayAction::None
            }
            KeyCode::Enter => {
                if self.tab == Tab::Live {
                    self.live.toggle_detail();
                } else if self.tab == Tab::Hosts {
                    self.connect_host_selected();
                } else if self.tab == Tab::Servers && self.install_name.is_some() {
                    self.finish_install_picker();
                } else if !(self.tab == Tab::Servers && self.start_install_picker()) {
                    self.copy(app);
                }
                OverlayAction::None
            }
            KeyCode::Char('u') if !ctrl && !self.searching => {
                if self.tab == Tab::Hosts {
                    self.upload_selected_host_check(app);
                } else if let Some(url) = self.docs_target() {
                    match crate::auth::copy_to_clipboard(&url) {
                        Ok(()) => app.notify(
                            format!("Documentation URL copied: {url}"),
                            std::time::Duration::from_secs(4),
                        ),
                        Err(error) => {
                            self.note = Some(format!("{url}\nClipboard unavailable: {error}"))
                        }
                    }
                } else {
                    self.note = Some("The selected row has no documentation URL.".into());
                }
                OverlayAction::None
            }
            KeyCode::Char('U') if !ctrl && !self.searching => {
                if self.tab == Tab::Hosts {
                    self.upload_context_snapshot(app);
                }
                OverlayAction::None
            }
            KeyCode::Char('A') if !ctrl && !self.searching => {
                if self.tab == Tab::Hosts {
                    self.apply_remote_actions(app);
                }
                OverlayAction::None
            }
            KeyCode::Char('t') if !ctrl && !self.searching => {
                // The Servers tab's Enabled column is the agent's switch, so
                // the hosts' own flags need their own key.
                if self.tab == Tab::Servers {
                    if self.install_name.is_some() {
                        return OverlayAction::None;
                    }
                    let name = self.rows().get(self.selected).cloned();
                    match name {
                        Some(name) if self.local_hosts(&name).is_some() => {
                            self.toggle_local(&name);
                        }
                        Some(name) => {
                            self.note = Some(format!(
                                "{name} is not in a host config yet. Enter chooses hosts to install it there."
                            ));
                        }
                        None => {
                            self.note =
                                Some("Nothing here to switch; this section is empty.".into());
                        }
                    }
                } else {
                    self.note = Some("t switches host configs on the Servers tab.".into());
                }
                OverlayAction::None
            }
            KeyCode::Char('f') if !ctrl && !self.searching => {
                if self.tab == Tab::Servers && self.install_name.is_none() {
                    self.server_filter = self.server_filter.next(1);
                    self.selected = 0;
                    self.clear_note();
                    self.note = Some(format!("Servers source: {}", self.server_filter.label()));
                }
                OverlayAction::None
            }
            KeyCode::Char('g') if !ctrl && !self.searching => {
                // `t` already means the host switch above, so the hosted
                // token's key is the other half of its own name: get token.
                self.request_token(app);
                OverlayAction::None
            }
            KeyCode::Char('p') if !ctrl && !self.searching => {
                if let Some(path) = self.path_target() {
                    match crate::auth::copy_to_clipboard(&path) {
                        Ok(()) => app.notify(
                            format!("Config path copied: {path}"),
                            std::time::Duration::from_secs(4),
                        ),
                        Err(error) => {
                            self.note = Some(format!("{path}\nClipboard unavailable: {error}"))
                        }
                    }
                } else {
                    self.note = Some("The selected row has no config path.".into());
                }
                OverlayAction::None
            }
            KeyCode::Up | KeyCode::Char('k') if !ctrl => {
                if self.show_help {
                    self.scroll_help(-1);
                } else {
                    self.step(-1);
                }
                OverlayAction::None
            }
            KeyCode::Down | KeyCode::Char('j') if !ctrl => {
                if self.show_help {
                    self.scroll_help(1);
                } else {
                    self.step(1);
                }
                OverlayAction::None
            }
            KeyCode::PageUp => {
                if self.show_help {
                    self.scroll_help(-8);
                } else {
                    self.step(-8);
                }
                OverlayAction::None
            }
            KeyCode::PageDown => {
                if self.show_help {
                    self.scroll_help(8);
                } else {
                    self.step(8);
                }
                OverlayAction::None
            }
            KeyCode::Home => {
                if self.show_help {
                    self.help_scroll = 0;
                } else if self.tab == Tab::Live {
                    self.clear_note();
                    self.live.jump_home();
                } else {
                    self.clear_note();
                    self.selected = 0;
                }
                OverlayAction::None
            }
            KeyCode::End => {
                if self.show_help {
                    self.help_scroll = self.help_max_scroll;
                } else if self.tab == Tab::Live {
                    self.clear_note();
                    self.live.jump_end();
                } else {
                    self.clear_note();
                    self.selected = self.rows().len().saturating_sub(1);
                }
                OverlayAction::None
            }
            KeyCode::Char('d') if !ctrl && !self.searching => {
                if let Some(ctx) = self.ctx.clone() {
                    let (tx, rx) = mpsc::channel();
                    self.probe_rx = Some(rx);
                    self.note = Some("Probing registered hosts on this machine…".into());
                    std::thread::spawn(move || {
                        let _ = tx.send(crate::mcp::probe_host_launches(&ctx));
                    });
                } else {
                    self.note = Some("No session context: cannot probe hosts.".into());
                }
                OverlayAction::None
            }
            KeyCode::Char('v') if !ctrl && !self.searching => {
                // On Live, v is the footer’s values toggle; on Connect host
                // it verifies the selected host's handshake; everywhere else
                // it keeps its receipt-chain meaning.
                if self.tab == Tab::Live {
                    self.live.toggle_values();
                } else if self.tab == Tab::Hosts {
                    self.verify_host_selected();
                } else {
                    self.check_receipt_chain();
                }
                OverlayAction::None
            }
            KeyCode::Char('x') if !ctrl && !self.searching => {
                match self.tab {
                    Tab::Hosts => self.disconnect_host_selected(),
                    Tab::Servers => {
                        if self.install_name.is_some() {
                            self.cancel_install_picker();
                        } else {
                            let selected = self.rows().get(self.selected).cloned();
                            if selected
                                .as_deref()
                                .is_some_and(|name| self.agent_server(name).is_some())
                            {
                                self.remove_agent_selected();
                            } else {
                                self.note = Some(
                                    "Only the agent's own copy can be removed here; Hosts x disconnects a coding agent.".into(),
                                );
                            }
                        }
                    }
                    Tab::Live => {}
                }
                OverlayAction::None
            }
            KeyCode::Char('s') if !ctrl && !self.searching => {
                if self.tab == Tab::Hosts {
                    self.toggle_host_scope_selected();
                }
                OverlayAction::None
            }
            KeyCode::Char('i') if !ctrl && !self.searching => {
                if self.tab == Tab::Hosts {
                    self.index_workspace_selected();
                }
                OverlayAction::None
            }
            KeyCode::Char('c') if !ctrl && !self.searching => {
                // The Live tab’s filter cycle (the chips are also clickable).
                if self.tab == Tab::Live {
                    self.live.cycle_filter();
                }
                OverlayAction::None
            }
            KeyCode::Char('X') if !ctrl && !self.searching => {
                match self.tab {
                    Tab::Hosts => self.disconnect_host_selected(),
                    Tab::Servers => {
                        if self.install_name.is_none()
                            && self
                                .rows()
                                .get(self.selected)
                                .cloned()
                                .is_some_and(|name| self.agent_server(&name).is_some())
                        {
                            self.remove_agent_selected();
                        }
                    }
                    // A journal line is a record, not a registration.
                    Tab::Live => {}
                }
                OverlayAction::None
            }
            KeyCode::Char('r') if !ctrl && !self.searching => {
                if self.reload() {
                    self.note = Some("Re-read host configs on this machine.".into());
                }
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    /// The same work the keys do: the wheel moves the selection, a click on a
    /// tab switches section, and a click on a row selects it.
    fn handle_mouse(&mut self, mouse: MouseEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                if self.show_help {
                    self.scroll_help(-1);
                } else {
                    self.step(-1);
                }
            }
            MouseEventKind::ScrollDown => {
                if self.show_help {
                    self.scroll_help(1);
                } else {
                    self.step(1);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if self.token_zone.is_some_and(|(y, start, end)| {
                    mouse.row == y && mouse.column >= start && mouse.column < end
                }) {
                    self.request_token(app);
                    return OverlayAction::None;
                }
                if mouse.row == self.tabs_area.y
                    && let Some((_, _, tab)) = self
                        .tab_zones
                        .iter()
                        .find(|(start, end, _)| mouse.column >= *start && mouse.column < *end)
                        .copied()
                {
                    self.tab = tab;
                    self.selected = 0;
                    self.clear_note();
                    self.show_help = false;
                    if self.tab == Tab::Live {
                        self.live.poll();
                    }
                    return OverlayAction::None;
                }
                if self.tab == Tab::Live
                    && let Some((_, _, _, filter)) = self
                        .chip_zones
                        .iter()
                        .find(|(y, start, end, _)| {
                            mouse.row == *y && mouse.column >= *start && mouse.column < *end
                        })
                        .cloned()
                {
                    self.live.set_filter(filter);
                    return OverlayAction::None;
                }
                if mouse.row >= self.rows_area.y
                    && mouse.row < self.rows_area.bottom()
                    && mouse.column >= self.rows_area.x
                    && mouse.column < self.rows_area.right()
                {
                    let row_height = self.row_height.max(1) as usize;
                    let raw_line =
                        self.list_offset as usize + (mouse.row - self.rows_area.y) as usize;
                    let line = raw_line / row_height;
                    let index = match self.list_entries().get(line) {
                        Some(ListEntry::Row(index)) => Some(*index),
                        // A click on a group rule selects nothing: the rule is
                        // not a server.
                        _ => None,
                    };
                    if let Some(index) = index {
                        if self.tab == Tab::Live {
                            self.live.select(index);
                            self.clear_note();
                            return OverlayAction::None;
                        }
                        let on_switch = self.toggle_zone.is_some_and(|(start, end)| {
                            mouse.column >= start && mouse.column < end
                        });
                        self.selected = index;
                        self.clear_note();
                        if on_switch {
                            self.space();
                        }
                    }
                }
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        if !self.visible {
            return;
        }
        if let Some(rx) = self.know_rx.take() {
            match rx.try_recv() {
                Ok(Ok((title, detail))) => {
                    self.note = None;
                    self.know_last = Some(detail.clone());
                    self.outcome = Some(Outcome::done(title).wrote(detail));
                }
                Ok(Err(error)) => {
                    self.note = None;
                    self.outcome = Some(
                        Outcome::warn("MCP upload failed")
                            .failed(error.chars().take(240).collect::<String>()),
                    );
                }
                Err(TryRecvError::Empty) => self.know_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.note = Some("MCP upload ended without a result.".into());
                }
            }
        }
        if let Some(rx) = self.probe_rx.take() {
            match rx.try_recv() {
                Ok(rows) => {
                    let count = rows.len();
                    self.probes = rows
                        .into_iter()
                        .map(|row| (row.client.clone(), row))
                        .collect();
                    self.note = Some(format!(
                        "Probed {count} host registration(s) · d refreshes."
                    ));
                }
                Err(TryRecvError::Empty) => self.probe_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.note = Some("Host probe ended without a result.".into());
                }
            }
        }
        if let Some(rx) = self.verify_rx.take() {
            match rx.try_recv() {
                Ok(verify) => {
                    let text = verify_status_text(&verify, env!("CARGO_PKG_VERSION"));
                    self.note = Some(format!("{}: {text}", verify.client));
                    self.verifies.insert(verify.client.clone(), verify);
                }
                Err(TryRecvError::Empty) => self.verify_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.note = Some("Host verify ended without a result.".into());
                }
            }
        }
        if let Some(rx) = self.index_rx.take() {
            match rx.try_recv() {
                Ok(Ok((files, symbols))) => {
                    let line = format!("indexed {files} files · {symbols} symbols");
                    self.graph_line = Some(line.clone());
                    self.note = Some(line);
                }
                Ok(Err(error)) => {
                    let first = error.lines().next().unwrap_or("index failed").trim();
                    let clipped: String = first.chars().take(120).collect();
                    self.note = Some(format!("index failed: {clipped}"));
                }
                Err(TryRecvError::Empty) => self.index_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.note = Some("Index ended without a result.".into());
                }
            }
        }
        // Rebuilt by the endpoint row below; clearing here keeps the help
        // page and the too-small notice from honouring a stale click span.
        self.token_zone = None;
        if area.width < 60 || area.height < 20 {
            let message = vec![
                Line::from("Terminal too small for /mcps."),
                Line::from("Resize to at least 60×20; esc closes."),
            ];
            crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
            frame.render_widget(
                Paragraph::new(message)
                    .alignment(Alignment::Center)
                    .wrap(Wrap { trim: true })
                    .style(Style::default().fg(tokens().muted)),
                area,
            );
            return;
        }
        let t = tokens();
        let plain = !matches!(app.screen_reader, ScreenReaderMode::Off);
        let width = (area.width * 88 / 100).clamp(48, area.width);
        let height = (area.height * 84 / 100).clamp(20, area.height);
        let popup = Rect::new(
            area.x + area.width.saturating_sub(width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        );
        crate::tui::theme::clear_with(frame, popup, crate::tui::theme::tokens().surface);
        frame.render_widget(
            ratatui::widgets::Block::default()
                .style(Style::default().bg(t.surface))
                .borders(ratatui::widgets::Borders::ALL)
                .border_type(ratatui::widgets::BorderType::Rounded)
                .border_style(Style::default().fg(t.border))
                .title(Line::from(vec![
                    Span::styled(
                        " MCP ",
                        Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("servers & hosts ", Style::default().fg(t.muted)),
                ])),
            popup,
        );
        let inner = Rect::new(
            popup.x + 2,
            popup.y + 1,
            popup.width.saturating_sub(4),
            popup.height.saturating_sub(2),
        );
        if inner.height < 13 {
            return;
        }
        // The key page owns the whole panel. Every key in a fixed nine-row box
        // could never show its last line.
        if self.show_help {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(
                        "keys",
                        Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("  every key /mcps answers", Style::default().fg(t.muted)),
                ])),
                Rect::new(inner.x, inner.y, inner.width, 1),
            );
            let mut help_lines = Vec::new();
            for (key, action) in self.help_text() {
                let action_width = (inner.width as usize).saturating_sub(14).max(10);
                for (index, text) in wrap_text(action, action_width).into_iter().enumerate() {
                    let mut spans = Vec::new();
                    spans.push(Span::styled(
                        if index == 0 {
                            format!("{key:<12}")
                        } else {
                            " ".repeat(12)
                        },
                        Style::default().fg(t.accent),
                    ));
                    spans.push(Span::styled(text, Style::default().fg(t.text)));
                    help_lines.push(Line::from(spans));
                }
            }
            let body = Rect::new(
                inner.x,
                inner.y + 2,
                inner.width,
                inner.height.saturating_sub(4),
            );
            self.help_max_scroll = (help_lines.len() as u16).saturating_sub(body.height);
            self.help_scroll = self.help_scroll.min(self.help_max_scroll);
            frame.render_widget(
                Paragraph::new(help_lines).scroll((self.help_scroll, 0)),
                body,
            );
            let help_footer = if self.help_max_scroll > 0 {
                "↑↓ pgup/pgdn scroll   ? or esc closes"
            } else {
                "? or esc closes"
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    help_footer,
                    Style::default().fg(t.muted),
                )))
                .alignment(Alignment::Center),
                Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 1),
            );
            return;
        }
        // Six fixed rows (tabs, endpoint, context, headings, rule, footer),
        // a four-row floor for the list, and a deliberately small block for
        // the selected entry: the list is what this screen is for, and a
        // 12-line detail panel used to leave only four visible servers.
        let detail_height = (inner.height as usize).saturating_sub(9).clamp(5, 10) as u16;
        let [
            tabs_area,
            endpoint_area,
            context_area,
            headings_area,
            list_chunk,
            rule_area,
            detail_area,
            footer_area,
        ] = Layout::vertical([
            Constraint::Length(1),             // tabs and position
            Constraint::Length(1),             // endpoint and token
            Constraint::Length(1),             // context, filter
            Constraint::Length(1),             // column headings
            Constraint::Min(4),                // rows
            Constraint::Length(1),             // rule
            Constraint::Length(detail_height), // selected entry
            Constraint::Length(1),             // footer
        ])
        .areas(inner);
        self.tabs_area = tabs_area;
        self.rows_area = list_chunk;
        self.tab_zones.clear();

        // The active tab is bold, underlined, and carries its count. In plain
        // mode it also gets an ASCII marker, because colour is not a signal a
        // screen reader can use.
        let rows = self.rows();
        let position = if self.tab == Tab::Live {
            // The Live selection lives in `LiveState`, indexed into the
            // filtered view; the shared index belongs to the other tabs.
            let shown = self.live.filtered_len();
            if shown == 0 {
                "0/0".to_string()
            } else {
                format!("{}/{}", self.live.selected() + 1, shown)
            }
        } else if rows.is_empty() {
            "0/0".to_string()
        } else {
            format!("{}/{}", self.selected + 1, rows.len())
        };
        let [tab_row, tab_position] =
            Layout::horizontal([Constraint::Min(30), Constraint::Length(9)]).areas(tabs_area);
        let mut tabs = Vec::new();
        let mut zones = Vec::new();
        let mut used: u16 = 0;
        for (index, tab) in Tab::ALL.into_iter().enumerate() {
            let active = tab == self.tab;
            let style = if active {
                Style::default()
                    .fg(t.accent)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                Style::default().fg(t.muted)
            };
            let count_style = if active {
                Style::default().fg(t.accent)
            } else {
                Style::default().fg(t.muted)
            };
            if index > 0 {
                tabs.push(Span::raw("   "));
                used += 3;
            }
            let marker = active && plain;
            let count = self.rows_for(tab).len();
            let width = tab.label().chars().count() as u16
                + 1
                + count.to_string().len() as u16
                + if marker { 2 } else { 0 };
            // A click anywhere on the label or its count switches section.
            zones.push((tab_row.x + used, tab_row.x + used + width, tab));
            if marker {
                tabs.push(Span::styled("> ", count_style));
            }
            tabs.push(Span::styled(tab.label(), style));
            tabs.push(Span::styled(format!(" {count}"), count_style));
            used += width;
        }
        self.tab_zones = zones;
        frame.render_widget(Paragraph::new(Line::from(tabs)), tab_row);
        frame.render_widget(
            Paragraph::new(position)
                .style(Style::default().fg(t.muted))
                .alignment(Alignment::Right),
            tab_position,
        );

        // The hosted endpoint is only a Hosts-tab line: it used to shout on
        // every tab even when the person was there to wire a local stdio
        // server. With no token the line carries the ask itself.
        if self.tab == Tab::Hosts {
            let endpoint_text = if self.endpoint.is_empty() {
                "—".to_string()
            } else {
                self.endpoint.clone()
            };
            let mut used = "hosted endpoint  ".chars().count() as u16
                + endpoint_text.chars().count() as u16
                + "   ·   ".chars().count() as u16;
            let mut endpoint = vec![Span::styled(
                "hosted endpoint  ",
                Style::default().fg(t.muted),
            )];
            endpoint.push(Span::styled(endpoint_text, Style::default().fg(t.text)));
            endpoint.push(Span::styled("   ·   ", Style::default().fg(t.border)));
            match &self.token_state {
                TokenState::Ready { expires_hhmm, .. } => {
                    let text = if expires_hhmm.is_empty() {
                        "token set".to_string()
                    } else {
                        format!("token set · expires {expires_hhmm}")
                    };
                    endpoint.push(Span::styled(text, Style::default().fg(t.accent)));
                }
                TokenState::Minting => {
                    endpoint.push(Span::styled("minting…", Style::default().fg(t.accent)));
                }
                TokenState::Missing => {
                    endpoint.push(Span::styled("no token", Style::default().fg(t.warning)));
                    used += "no token".chars().count() as u16;
                    self.token_zone = Some((
                        endpoint_area.y,
                        endpoint_area.x + used,
                        endpoint_area.x + used + " [get token]".chars().count() as u16,
                    ));
                    endpoint.push(Span::styled(" [get token]", Style::default().fg(t.accent)));
                }
                TokenState::Failed(message) => {
                    endpoint.push(Span::styled(
                        message.clone(),
                        Style::default().fg(t.warning),
                    ));
                    used += message.chars().count() as u16;
                    self.token_zone = Some((
                        endpoint_area.y,
                        endpoint_area.x + used,
                        endpoint_area.x + used + " [get token]".chars().count() as u16,
                    ));
                    endpoint.push(Span::styled(" [get token]", Style::default().fg(t.accent)));
                }
            }
            frame.render_widget(Paragraph::new(Line::from(endpoint)), endpoint_area);
        }

        // The Live tab keeps the shared chrome above (tabs, endpoint) and
        // draws its own body below: statistics, client chips, the stream.
        if self.tab == Tab::Live {
            self.render_live(
                frame,
                context_area,
                headings_area,
                list_chunk,
                rule_area,
                detail_area,
                footer_area,
                plain,
            );
            return;
        }

        // One line answers "what am I looking at?" — the section's summary,
        // source filter, or query — with the row position on the right.
        let [context_area, hint_area] =
            Layout::horizontal([Constraint::Min(24), Constraint::Length(20)]).areas(context_area);
        let filtering = self.searching || !self.query.is_empty();
        if self.tab == Tab::Hosts {
            let text = if self.searching {
                format!("/ {}▏", self.query)
            } else if !self.query.is_empty() {
                format!("/  {}", self.query)
            } else {
                self.hosts_summary()
            };
            frame.render_widget(
                Paragraph::new(text).style(Style::default().fg(if filtering {
                    t.text
                } else {
                    t.muted
                })),
                context_area,
            );
        } else if self.tab == Tab::Servers {
            if self.searching {
                frame.render_widget(
                    Paragraph::new(format!("/ {}▏", self.query)).style(Style::default().fg(t.text)),
                    context_area,
                );
            } else if !self.query.is_empty() {
                frame.render_widget(
                    Paragraph::new(format!("/  {}", self.query)).style(Style::default().fg(t.text)),
                    context_area,
                );
            } else if let Some(name) = &self.install_name {
                frame.render_widget(
                    Paragraph::new(format!(
                        "Install {name} · space checks a host · enter writes · esc cancels"
                    ))
                    .style(Style::default().fg(t.text)),
                    context_area,
                );
            } else {
                let mut spans = vec![Span::styled("source  ", Style::default().fg(t.muted))];
                for (index, filter) in ServerFilter::ALL.into_iter().enumerate() {
                    if index > 0 {
                        spans.push(Span::styled(" · ", Style::default().fg(t.border)));
                    }
                    let active = filter == self.server_filter;
                    spans.push(Span::styled(
                        filter.label(),
                        if active {
                            Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(t.muted)
                        },
                    ));
                }
                frame.render_widget(Paragraph::new(Line::from(spans)), context_area);
            }
        }
        let hint = if self.tab == Tab::Hosts {
            if plain { "tab switches" } else { "? keys" }
        } else if self.install_name.is_some() {
            "space · enter · esc"
        } else if plain {
            "f filter · tab switches"
        } else {
            "f filter · ? keys"
        };
        frame.render_widget(
            Paragraph::new(hint)
                .style(Style::default().fg(t.muted))
                .alignment(Alignment::Right),
            hint_area,
        );

        // Hosts draws calm two-line rows, so it owns the list/detail/footer
        // path below. Servers keeps the dense one-line table.
        if self.tab == Tab::Hosts {
            self.row_height = 2;
            let list_area = Rect::new(
                list_chunk.x,
                list_chunk.y,
                list_chunk.width.saturating_sub(1),
                list_chunk.height,
            );
            let scroll_area = Rect::new(
                list_chunk.x + list_chunk.width.saturating_sub(1),
                list_chunk.y,
                1,
                list_chunk.height,
            );
            frame.render_widget(Paragraph::new(""), headings_area);
            let entries = self.list_entries();
            let mut lines = Vec::new();
            for entry in &entries {
                let ListEntry::Row(index) = entry else {
                    continue;
                };
                let Some(name) = rows.get(*index) else {
                    continue;
                };
                let selected = *index == self.selected;
                let state = self.host_connect_state(name);
                let undetected = self.host_detected(name) == Some(false);
                let name_style = if selected {
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                } else if undetected {
                    Style::default().fg(t.muted)
                } else {
                    Style::default().fg(t.text)
                };
                let state_style = match state {
                    "connected" => Style::default().fg(t.success),
                    "broken" | "unreadable" => Style::default().fg(t.error),
                    "disabled" => Style::default().fg(t.warning),
                    _ => Style::default().fg(t.muted),
                };
                let glyph = if plain {
                    ""
                } else {
                    Self::host_connect_glyph(state)
                };
                let marker = if selected {
                    if plain { "> " } else { "▸ " }
                } else {
                    "  "
                };
                let suffix = if plain {
                    state.to_string()
                } else {
                    format!("{glyph}  {state}")
                };
                let left = format!("{marker}{suffix} · {name}");
                let enabled = self.enabled_cell(name, true);
                let right = if state == "connected" || state == "disabled" {
                    format!("enabled {enabled}")
                } else {
                    String::new()
                };
                let right_len = right.chars().count();
                let available = list_area.width as usize;
                let left_max = available.saturating_sub(right_len + 2);
                let mut first = vec![
                    Span::styled(
                        marker.to_string(),
                        Style::default()
                            .fg(if selected { t.accent } else { t.muted })
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        truncate(&format!("{suffix} · {name}"), left_max),
                        name_style,
                    ),
                ];
                if !right.is_empty() {
                    let used = left.chars().count().min(left_max) + right_len;
                    if available > used + 1 {
                        first.push(Span::raw(" ".repeat(available - used - 1)));
                        first.push(Span::styled(right, state_style));
                    }
                }
                lines.push(Line::from(first));
                lines.push(Line::from(Span::styled(
                    format!("    {}", self.host_row_detail(name)),
                    Style::default().fg(t.muted),
                )));
            }
            if lines.is_empty() {
                lines.push(Line::from(Span::styled(
                    format!("  {}", self.hosts_empty_line()),
                    Style::default().fg(t.muted),
                )));
            }
            let row_count = rows.len();
            let visible_rows = (list_area.height as usize / 2).max(1);
            let offset_rows = if row_count <= visible_rows {
                0
            } else {
                self.selected
                    .saturating_sub(visible_rows.saturating_sub(1))
                    .min(row_count - visible_rows)
            };
            let offset_lines = offset_rows * 2;
            self.list_offset = offset_lines as u16;
            frame.render_widget(
                Paragraph::new(lines).scroll((offset_lines as u16, 0)),
                list_area,
            );
            if list_area.height > 0 && row_count > visible_rows {
                let mut state = ScrollbarState::new(row_count)
                    .position(offset_rows)
                    .viewport_content_length(visible_rows);
                let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
                    .begin_symbol(Some("▲"))
                    .end_symbol(Some("▼"))
                    .track_symbol(Some("│"))
                    .thumb_symbol("█")
                    .thumb_style(Style::default().fg(t.accent))
                    .track_style(Style::default().fg(t.border))
                    .begin_style(Style::default().fg(t.muted))
                    .end_style(Style::default().fg(t.muted));
                frame.render_stateful_widget(scrollbar, scroll_area, &mut state);
            }
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "─".repeat(inner.width as usize),
                    Style::default().fg(t.border),
                ))),
                rule_area,
            );
            frame.render_widget(
                Paragraph::new(self.detail_lines(inner.width as usize)),
                detail_area,
            );
            let token_hint = if self.token_state.wants_token()
                || matches!(self.token_state, TokenState::Minting)
            {
                "  g get token"
            } else {
                ""
            };
            let footer = if plain {
                format!("up/down space enter x s  v check  u upload  U sync{token_hint}  ? keys")
            } else {
                format!("↑↓ space enter x s  v check  u upload  U sync{token_hint}  ? keys")
            };
            frame.render_widget(
                Paragraph::new(footer)
                    .style(Style::default().fg(t.muted))
                    .alignment(Alignment::Center),
                footer_area,
            );
            return;
        }
        self.row_height = 1;

        // Column headings and widths. The first column sizes to the longest
        // visible name; the rest keep a fixed width so the eye can scan a
        // single column instead of re-reading a sentence per row.
        let picker = self.install_name.is_some();
        let headers: &[&str] = if picker {
            &["Host", "Target"]
        } else {
            &["Name", "Source", "Where", "Enabled", "State"]
        };
        let longest_name = rows
            .iter()
            .map(|name| name.chars().count())
            .chain(std::iter::once(headers[0].chars().count()))
            .max()
            .unwrap_or(8);
        // Leave a one-column gutter on the right for the scrollbar, whether
        // or not it is drawn, so filtering a list never changes the column
        // widths under the reader.
        let list_area = Rect::new(
            list_chunk.x,
            list_chunk.y,
            list_chunk.width.saturating_sub(1),
            list_chunk.height,
        );
        let scroll_area = Rect::new(
            list_chunk.x + list_chunk.width.saturating_sub(1),
            list_chunk.y,
            1,
            list_chunk.height,
        );
        let fixed = if picker { 16 + 8 } else { 13 + 9 + 9 + 13 + 8 };
        let name_width = longest_name
            .clamp(8, 18)
            .min((list_area.width as usize).saturating_sub(fixed).max(8));
        let widths = if picker {
            vec![name_width, 16]
        } else {
            vec![name_width, 13, 9, 9, 13]
        };
        // The Enabled cell is the only click target that changes something.
        // Its span is recorded from the same widths the rows use, so a click
        // cannot drift onto the neighbouring column when a name grows.
        let toggle_column = if picker { 1 } else { 3 };
        let toggle_start = list_area.x
            + 2
            + widths[..toggle_column]
                .iter()
                .map(|width| width + 2)
                .sum::<usize>() as u16;
        self.toggle_zone = Some((toggle_start, toggle_start + widths[toggle_column] as u16));
        let mut headings = vec![Span::raw("  ")];
        for (column, header) in headers.iter().enumerate() {
            if column > 0 {
                headings.push(Span::raw("  "));
            }
            headings.push(Span::styled(
                fit(header, widths[column]),
                Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(headings)), headings_area);

        let entries = self.list_entries();
        let mut lines = Vec::new();
        for entry in &entries {
            let index = match entry {
                ListEntry::Group { label, count } => {
                    // A rule, not a row: the two groups answer different
                    // questions and used to read as one list.
                    let head = format!("── {label} · {count} ");
                    let used = head.chars().count();
                    lines.push(Line::from(vec![
                        Span::styled(
                            head,
                            Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            "─".repeat((list_area.width as usize).saturating_sub(used + 1)),
                            Style::default().fg(t.border),
                        ),
                    ]));
                    continue;
                }
                ListEntry::Row(index) => *index,
            };
            let Some(name) = rows.get(index) else {
                continue;
            };
            let selected = index == self.selected;
            let mut spans = vec![Span::styled(
                if selected {
                    if plain { "> " } else { "▸ " }
                } else {
                    "  "
                },
                Style::default()
                    .fg(if selected { t.accent } else { t.muted })
                    .add_modifier(Modifier::BOLD),
            )];
            for (column, cell) in self.table_cells(name, plain).iter().enumerate() {
                if column > 0 {
                    spans.push(Span::raw("  "));
                }
                spans.push(Span::styled(
                    fit(cell, widths[column]),
                    if column == 0 {
                        if selected {
                            Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(t.text)
                        }
                    } else {
                        Style::default().fg(t.muted)
                    },
                ));
            }
            lines.push(Line::from(spans));
        }
        if lines.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No servers match. Press f for another source or / to clear the filter.",
                Style::default().fg(t.muted),
            )));
        }
        let view_height = list_area.height as usize;
        // The selection is a row index, the list is drawn in lines: the group
        // rules take space, so the offset is computed from the selected row's
        // line, not from its index.
        let selected_line = entries
            .iter()
            .position(|entry| matches!(entry, ListEntry::Row(index) if *index == self.selected))
            .unwrap_or(0);
        let offset = if entries.len() <= view_height {
            0
        } else {
            selected_line
                .saturating_sub(view_height.saturating_sub(1))
                .min(entries.len() - view_height)
        };
        self.list_offset = offset as u16;
        frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), list_area);
        if view_height > 0 && entries.len() > view_height {
            let mut state = ScrollbarState::new(entries.len())
                .position(offset)
                .viewport_content_length(view_height);
            let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(Some("▲"))
                .end_symbol(Some("▼"))
                .track_symbol(Some("│"))
                .thumb_symbol("█")
                .thumb_style(Style::default().fg(t.accent))
                .track_style(Style::default().fg(t.border))
                .begin_style(Style::default().fg(t.muted))
                .end_style(Style::default().fg(t.muted));
            frame.render_stateful_widget(scrollbar, scroll_area, &mut state);
        }

        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "─".repeat(inner.width as usize),
                Style::default().fg(t.border),
            ))),
            rule_area,
        );
        frame.render_widget(
            Paragraph::new(self.detail_lines(inner.width as usize)),
            detail_area,
        );

        let get_hint =
            if self.token_state.wants_token() || matches!(self.token_state, TokenState::Minting) {
                "   g get token"
            } else {
                ""
            };
        let footer = if picker {
            if plain {
                "up/down  space check  enter install  esc cancel".to_string()
            } else {
                "↑↓  space check  enter install  esc cancel".to_string()
            }
        } else if plain {
            format!(
                "up/down  space agent  t host  enter choose/copy  f source  v receipts{get_hint}"
            )
        } else {
            format!("↑↓  space agent  t host  enter choose/copy  f source  /  v receipts{get_hint}")
        };
        frame.render_widget(
            Paragraph::new(footer)
                .style(Style::default().fg(t.muted))
                .alignment(Alignment::Center),
            footer_area,
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        if self.tab == Tab::Hosts {
            return vec![
                ("↑/↓", "choose host"),
                (
                    "enter",
                    "connect, repair, or enable at profile code, then verify",
                ),
                (
                    "space",
                    "enable or disable in the host: native switch, or a parked entry where the host has no switch field",
                ),
                ("x", "disconnect: removes only the memnoth entry"),
                ("s", "toggle project/user scope (hosts that support it)"),
                ("v", "run the full local check for this host"),
                ("u", "upload this host's check and context to the MCP page"),
                (
                    "U",
                    "upload the full /mcps context snapshot (hosts and servers)",
                ),
                (
                    "A",
                    "apply MCP changes queued from the web page to this device",
                ),
                ("i", "index this workspace graph"),
                ("d", "probe every registered host"),
                ("p", "copy the host config path"),
                ("r", "re-read host configs"),
                ("tab/←→", "switch section"),
                ("?", "toggle this help"),
                ("esc", "back"),
            ];
        }
        if self.tab == Tab::Live {
            return vec![
                ("↑/↓", "select request"),
                ("end", "follow newest traffic"),
                ("space", "pause / resume following"),
                ("enter", "toggle request detail"),
                ("v", "toggle argument values"),
                (
                    "g",
                    "get a hosted MCP token (signs in first when signed out)",
                ),
                ("c", "cycle client filter (chips are clickable too)"),
                ("tab/←→", "switch section"),
                ("?", "toggle this help"),
                ("esc", "back"),
            ];
        }
        vec![
            ("↑/↓", "choose entry"),
            ("tab/←→", "switch section"),
            ("f", "cycle source: all, in hosts, memnoth agent, suggested"),
            (
                "space",
                "toggle the agent's own copy, or check a host in the install picker",
            ),
            ("t", "switch a locally found server in the host app configs"),
            (
                "g",
                "get a hosted MCP token (signs in first when signed out)",
            ),
            ("/", "filter by name, task or source"),
            (
                "enter",
                "choose target hosts for a suggested server, or copy this row's path",
            ),
            ("u", "copy the vendor documentation URL"),
            ("p", "copy the host config path"),
            ("d", "probe registered hosts: initialize + tools/list"),
            ("v", "verify the call-receipt chain beside the vault"),
            ("x/X", "remove the selected agent-owned server"),
            ("r", "re-read host configs"),
            ("?", "toggle this help"),
            ("esc", "back"),
        ]
    }
}
