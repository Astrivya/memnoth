impl Default for ModelsOverlay {
    fn default() -> Self {
        Self::new()
    }
}
impl Overlay for ModelsOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Models
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.focus = FocusZone::Table;
        self.compare = None;
        self.note = None;
    }

    fn on_open(&mut self, app: &mut App) {
        self.reload(app);
    }

    fn on_models_loaded(&mut self, result: &ModelsLoaded) {
        // Any finished request can update the rows: a list fetched by startup
        // metadata discovery is just as real as one this screen asked for.
        self.loading.remove(&result.provider);
        match &result.error {
            None => {
                self.replace_live_rows(&result.provider, &result.models);
                self.live_for.insert(result.provider.clone());
                self.sync_rail_entry(&result.provider);
                self.note = Some((
                    true,
                    format!(
                        "{} models listed by {} — enter uses one",
                        result.models.len(),
                        result.provider
                    ),
                ));
            }
            Some(error) => {
                self.sync_rail_entry(&result.provider);
                self.note = Some((
                    false,
                    format!(
                        "{} did not list its models ({error}) — showing the last known list",
                        result.provider
                    ),
                ));
            }
        }
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }

        // A popup owns its dismissal, so the key that closes it cannot also act
        // on the row behind it — and no other key dismisses it either.
        if self.handle_compare_key(&key) {
            return OverlayAction::None;
        }

        // The key field owns the keyboard while it is open: a character typed
        // for a key must never also land in the search behind it.
        if let Some(mut form) = self.key_form.take() {
            match form.handle_key(key) {
                KeyInput::Edit => self.key_form = Some(form),
                KeyInput::Cancelled => {
                    self.wanted = None;
                    self.note = Some((false, "key not set — nothing stored".to_string()));
                }
                KeyInput::Empty => {
                    self.note = Some((false, "empty key — nothing stored".to_string()));
                    self.key_form = Some(form);
                }
                KeyInput::Failed(error) => {
                    self.note = Some((false, error));
                    self.key_form = Some(form);
                }
                KeyInput::Stored => {
                    let provider = form.provider().to_string();
                    let display = form.display().to_string();
                    // The key makes a different catalogue visible, so the old
                    // list is not evidence any more. Invalidate and ask for the
                    // provider that was just connected, not the configured one:
                    // this is the step that used to require a restart.
                    app.invalidate_models(&provider);
                    app.request_provider_models(&provider, true);
                    // Re-read connectivity from the credential store before
                    // anything else: the row this key was for has to stop
                    // saying "no key" before it is used.
                    self.reload(app);
                    self.provider_filter = Some(provider);
                    self.apply_filters();
                    match self.wanted.take() {
                        Some(id) => {
                            self.focus(&id);
                            self.apply_selection(app);
                        }
                        None if self
                            .provider_filter
                            .as_ref()
                            .is_some_and(|provider| self.loading.contains(provider)) =>
                        {
                            self.note = Some((
                                true,
                                format!("key stored for {display} — loading its models…"),
                            ));
                        }
                        None => {
                            self.note =
                                Some((true, format!("key stored for {display} — enter uses one")));
                        }
                    }
                }
            }
            return OverlayAction::None;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc if self.focus == FocusZone::Rail => self.focus = FocusZone::Table,
            KeyCode::Esc => {
                // Esc peels one layer at a time: search, then provider, then
                // the screen. A narrowing surface whose filter cannot be
                // undone by the cancel key is a trap.
                if !self.search.is_empty() {
                    self.search.clear();
                    self.apply_filters();
                } else if self.provider_filter.is_some() {
                    self.provider_filter = None;
                    self.apply_filters();
                } else {
                    return OverlayAction::Close;
                }
            }
            KeyCode::Backspace if !alt => {
                self.search.pop();
                self.apply_filters();
            }
            // Tab walks the three zones the arrows belong to. The rail joins
            // the loop when it is drawn, and is skipped when the terminal is
            // too narrow to show it.
            KeyCode::Tab | KeyCode::BackTab => {
                let forward = key.code == KeyCode::Tab;
                let rail = self.rail_area.width > 0;
                self.focus = match (self.focus, forward) {
                    (FocusZone::Tabs, true) if rail => FocusZone::Rail,
                    (FocusZone::Tabs, true) => FocusZone::Table,
                    (FocusZone::Rail, true) => FocusZone::Table,
                    (FocusZone::Table, true) => FocusZone::Tabs,
                    (FocusZone::Tabs, false) => FocusZone::Table,
                    (FocusZone::Table, false) if rail => FocusZone::Rail,
                    (FocusZone::Table, false) => FocusZone::Tabs,
                    (FocusZone::Rail, false) => FocusZone::Tabs,
                };
            }
            KeyCode::Up => match self.focus {
                // Up past the first model reaches the tab bar; the grid is one
                // surface, not two screens stacked.
                FocusZone::Table if self.selected == 0 => self.focus = FocusZone::Tabs,
                FocusZone::Table => self.move_by(-1),
                FocusZone::Tabs => self.cycle_tab(false),
                FocusZone::Rail => self.rail_by(-1),
            },
            KeyCode::Down => match self.focus {
                FocusZone::Tabs => self.focus = FocusZone::Table,
                FocusZone::Table => self.move_by(1),
                FocusZone::Rail => self.rail_by(1),
            },
            KeyCode::PageUp => {
                if self.focus == FocusZone::Table {
                    self.move_by(-10);
                } else {
                    self.cycle_tab(false);
                }
            }
            KeyCode::PageDown => {
                if self.focus == FocusZone::Table {
                    self.move_by(10);
                } else {
                    self.cycle_tab(true);
                }
            }
            KeyCode::Home => {
                self.selected = 0;
                self.table.select(Some(0));
            }
            KeyCode::End => {
                self.selected = self.filtered.len().saturating_sub(1);
                self.table.select(Some(self.selected));
            }
            // The horizontal arrows belong to the focused zone: tabs on the
            // tab bar, reasoning effort on a model row. The visual difference
            // is in the render, not in a mode the person has to remember.
            KeyCode::Left => match self.focus {
                FocusZone::Tabs => self.cycle_tab(false),
                FocusZone::Table => self.cycle_effort(app, false),
                FocusZone::Rail => self.rail_by(-1),
            },
            KeyCode::Right => match self.focus {
                FocusZone::Tabs => self.cycle_tab(true),
                FocusZone::Table => self.cycle_effort(app, true),
                FocusZone::Rail => self.rail_by(1),
            },
            // Enter makes it the default. Shift+Enter tries it for this session
            // only, so an experiment never has to become a stored preference.
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.apply_selection_session(app)
            }
            KeyCode::Enter => match self.focus {
                FocusZone::Rail => self.enter_rail(app),
                _ => self.apply_selection(app),
            },
            // Typing searches, so the one-letter actions moved behind alt:
            // the letters they used to take are the letters of the models.
            KeyCode::Char(ch) if alt => match ch.to_ascii_lowercase() {
                'f' => self.toggle_favorite(app),
                'c' => {
                    self.compare = Some(self.selected);
                    self.compare_scroll = 0;
                }
                's' => {
                    self.sort = self.sort.next();
                    self.apply_filters();
                }
                'r' => self.refresh_live(app),
                // `p` cannot be bare — typing searches — so the rail is a
                // modifier away, like every other action here.
                'p' => {
                    // A hidden rail cannot take the arrows; on a narrow screen
                    // the key says so in the status row rather than focusing
                    // a ghost or doing nothing invisibly.
                    if self.rail_area.width > 0 {
                        self.focus = if self.focus == FocusZone::Rail {
                            FocusZone::Table
                        } else {
                            FocusZone::Rail
                        };
                    } else {
                        self.note = Some((
                            false,
                            "provider rail hidden — widen the window to 76+ columns".to_string(),
                        ));
                    }
                }
                '0' => {
                    self.provider_filter = None;
                    self.apply_filters();
                }
                _ => {}
            },
            KeyCode::Char('s') if ctrl => {
                self.descending = !self.descending;
                self.apply_filters();
            }
            // A saved model is one keystroke, not an alt chord: ctrl+f is the
            // key the rest of the screen already taught for "keep this".
            KeyCode::Char('f') if ctrl => self.toggle_favorite(app),
            KeyCode::Char('r') if ctrl => self.refresh_live(app),
            // Everything else types: the search is on from the moment the
            // screen opens, so finding a model never needs a prefix key.
            KeyCode::Char(ch) if !ctrl && !alt => {
                self.search.push(ch);
                self.apply_filters();
            }
            _ => {}
        }
        OverlayAction::None
    }

    /// A pasted query is a search, not a set of key presses — unless a key
    /// field is open, which is what a paste is usually for.
    fn handle_paste(&mut self, text: &str) -> bool {
        if let Some(form) = self.key_form.as_mut() {
            form.paste(text);
            return true;
        }
        self.search
            .extend(text.chars().filter(|ch| !ch.is_control()));
        self.apply_filters();
        true
    }

    /// Clicks and the wheel. Tabs are four equal quarters of their bar; a
    /// model row selects, a second click on the selected row uses it, and
    /// the reasoning column steps the effort. Every region the render drew
    /// is clickable, because a row that looks like a button and is not one
    /// is a lie.
    fn handle_mouse(&mut self, mouse: MouseEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        let position = mouse.column;
        let row = mouse.row;
        match mouse.kind {
            MouseEventKind::ScrollUp => self.wheel(true),
            MouseEventKind::ScrollDown => self.wheel(false),
            MouseEventKind::Down(MouseButton::Left) => {
                if self.rail_area.contains(Position::new(position, row)) {
                    // One line per provider, under the rail's heading, in the
                    // order the rail draws — not the order it stores.
                    let first = self.rail_area.y.saturating_add(1);
                    if row >= first {
                        let drawn = (row - first) as usize;
                        if let Some(&index) = self.rail_order().get(drawn) {
                            self.rail_selected = index;
                            self.focus = FocusZone::Rail;
                            self.enter_rail(app);
                        }
                    }
                } else if self.tabs_area.contains(Position::new(position, row)) {
                    let picked = self
                        .tab_zones
                        .iter()
                        .find(|(start, end, _)| position >= *start && position < *end)
                        .map(|(_, _, tab)| *tab);
                    if let Some(tab) = picked
                        && tab != self.tab
                    {
                        self.tab = tab;
                        self.selected = 0;
                        self.apply_filters();
                    }
                    self.focus = FocusZone::Tabs;
                } else if self.table_area.contains(Position::new(position, row)) {
                    // First content row is under the one-line header, and each
                    // model is two airy lines (label, then muted secondary).
                    let first = self.table_area.y.saturating_add(1);
                    if row >= first {
                        let offset = ((row - first) / 2) as usize;
                        let target = self.table.offset() + offset;
                        if target < self.filtered.len() {
                            let in_effort =
                                position >= self.effort_col.0 && position < self.effort_col.1;
                            if in_effort && target == self.selected {
                                self.cycle_effort(app, true);
                            } else if in_effort && target != self.selected {
                                self.selected = target;
                                self.table.select(Some(target));
                                self.cycle_effort(app, true);
                            } else if target == self.selected {
                                self.apply_selection(app);
                            } else {
                                self.selected = target;
                                self.table.select(Some(target));
                            }
                            self.focus = FocusZone::Table;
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
        let t = tokens();
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);

        // Seven bands, with the two that must not move pinned to the foot:
        // a provider reply or a note never shoves the list under the cursor.
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // identity
                Constraint::Length(1), // tabs
                Constraint::Length(1), // search
                Constraint::Min(7),    // rail + models
                Constraint::Length(2), // detail strip
                Constraint::Length(1), // note
                Constraint::Length(1), // hints
            ])
            .split(area);

        // ── Identity: scope and source, and what a turn would use ──────────
        // One line. The provider name and the count used to appear four times
        // (tab box title, search caption, table title, note); they are one fact
        // and are now said once.
        let scope = self
            .provider_filter
            .as_ref()
            .map(|provider| display_name(provider))
            .unwrap_or_else(|| "all providers".to_string());
        let asking = self
            .provider_filter
            .as_ref()
            .is_some_and(|provider| self.loading.contains(provider));
        let source = if asking {
            "asking…".to_string()
        } else if self
            .provider_filter
            .as_ref()
            .is_some_and(|provider| self.live_for.contains(provider))
        {
            format!("{} listed", self.filtered.len())
        } else if self.live_for.is_empty() {
            "built-in list".to_string()
        } else {
            format!("{} live", self.live_for.len())
        };
        let current = self
            .current
            .as_ref()
            .and_then(|id| self.rows.iter().find(|row| &row.id == id))
            .map(|row| row.label.clone())
            .unwrap_or_else(|| "no model".to_string());
        let right = format!("● {current}");
        let right_width = (right.chars().count() as u16).min(chunks[0].width / 2);
        let head = Layout::horizontal([Constraint::Min(0), Constraint::Length(right_width)])
            .split(chunks[0]);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    "models",
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("   {scope}"), Style::default().fg(t.text)),
                Span::styled(format!("   ·   {source}"), Style::default().fg(t.muted)),
            ])),
            head[0],
        );
        let chip_color = if self.current.is_some() {
            t.success
        } else {
            t.muted
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                ellipsize(&right, right_width as usize),
                Style::default().fg(chip_color),
            )))
            .alignment(ratatui::layout::Alignment::Right),
            head[1],
        );

        // ── Tabs: every filter on one line, each with its count ───────────
        // The count answers the question before the tab is visited: an empty
        // saved list says so without being opened.
        let mut tab_line: Vec<Span> = Vec::new();
        self.tab_zones.clear();
        let mut x = chunks[1].x;
        for (at, tab) in [Tab::All, Tab::Connected, Tab::Favorites, Tab::Reasoning]
            .into_iter()
            .enumerate()
        {
            if at > 0 {
                tab_line.push(Span::raw("   "));
                x = x.saturating_add(3);
            }
            let label = tab.label();
            let count = self.tab_count(tab).to_string();
            let width = (label.chars().count() + 1 + count.chars().count()) as u16;
            self.tab_zones.push((x, x.saturating_add(width), tab));
            x = x.saturating_add(width);
            let active = tab == self.tab;
            let style = if active {
                Style::default()
                    .fg(t.accent)
                    .add_modifier(Modifier::BOLD)
                    .add_modifier(Modifier::UNDERLINED)
            } else {
                Style::default().fg(t.muted)
            };
            tab_line.push(Span::styled(label, style));
            tab_line.push(Span::styled(" ", style));
            tab_line.push(Span::styled(count, style));
        }
        self.tabs_area = chunks[1];
        frame.render_widget(Paragraph::new(Line::from(tab_line)), chunks[1]);

        // ── Search: typing filters from the first keystroke ────────────────
        // The sort is the only caption the identity line does not already
        // carry, so it is the only one here, right-aligned.
        let sort = format!(
            "sort {} {}",
            self.sort.label(),
            if self.descending { "▼" } else { "▲" }
        );
        let sort_width = (sort.chars().count() as u16).min(chunks[2].width / 2);
        let search_rows = Layout::horizontal([Constraint::Min(0), Constraint::Length(sort_width)])
            .split(chunks[2]);
        let search_line = if self.search.is_empty() {
            Line::from(vec![
                Span::styled("/ ", Style::default().fg(t.accent)),
                Span::styled("type to search", Style::default().fg(t.muted)),
            ])
        } else {
            Line::from(vec![
                Span::styled("/ ", Style::default().fg(t.accent)),
                Span::styled(self.search.clone(), Style::default().fg(t.text)),
            ])
        };
        frame.render_widget(Paragraph::new(search_line), search_rows[0]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                ellipsize(&sort, sort_width as usize),
                Style::default().fg(t.muted),
            )))
            .alignment(ratatui::layout::Alignment::Right),
            search_rows[1],
        );
        // A real caret in the field, not a block glyph that cannot be typed
        // over: ratatui places the terminal's own cursor.
        if chunks[2].width > 0 {
            let prefix = "/ ".chars().count() as u16;
            let typed = self.search.chars().count() as u16;
            let x =
                (chunks[2].x + prefix + typed).min(chunks[2].x + chunks[2].width.saturating_sub(1));
            frame.set_cursor_position(Position::new(x, chunks[2].y));
        }

        // ── Panes: the rail when there is room, the models beside it ────────
        // A slim, borderless rail with a single divider column when there is
        // room; a narrow screen keeps the list and drops the side road.
        let (rail_rect, divider_rect, table_rect) = if chunks[3].width >= 76 {
            let panes = Layout::horizontal([
                Constraint::Length(22),
                Constraint::Length(1),
                Constraint::Min(40),
            ])
            .split(chunks[3]);
            (panes[0], panes[1], panes[2])
        } else {
            (Rect::default(), Rect::default(), chunks[3])
        };
        self.rail_area = rail_rect;
        self.table_area = table_rect;
        self.render_rail(frame, rail_rect);
        if divider_rect.width > 0 && divider_rect.height > 0 {
            let color = if self.focus == FocusZone::Rail {
                t.accent
            } else {
                t.border
            };
            let rule = Line::from(Span::styled("│", Style::default().fg(color)));
            frame.render_widget(
                Paragraph::new(vec![rule; divider_rect.height as usize]),
                divider_rect,
            );
        }

        // One plan decides every width. The old table always asked for seven
        // columns and let ratatui squeeze all of them, which is how a real
        // header came to read `pr ct $in $o re st`.
        let columns = column_plan(table_rect.width);
        let spacing = 1u16;
        let selection_width = 2u16; // the ▸ gutter, always reserved
        let optionals = columns.context.is_some() as u16
            + columns.price.is_some() as u16
            + columns.effort.is_some() as u16;
        let shown_columns = 3 + optionals; // mark, name, status + optionals
        let gaps = shown_columns.saturating_sub(1).saturating_mul(spacing);
        let fixed = columns.mark
            + columns.status
            + columns.context.unwrap_or(0)
            + columns.price.unwrap_or(0)
            + columns.effort.unwrap_or(0);
        let name_budget = table_rect
            .width
            .saturating_sub(selection_width + gaps + fixed);
        let name_width = name_budget.min(columns.name);

        // Numeric and status columns are right-aligned inside their cells.
        let right = |text: &str, width: u16, style: Style| -> Cell<'static> {
            let room = width as usize;
            Cell::from(Line::from(Span::styled(
                format!("{:>width$}", ellipsize(text, room), width = room),
                style,
            )))
        };

        let default_model = self.current.clone();
        let mut rows: Vec<Row> = Vec::new();
        for (position, index) in self.filtered.iter().enumerate() {
            let row = &self.rows[*index];
            let selected = position == self.selected;
            let is_default = default_model.as_deref() == Some(row.id.as_str());
            let favorite = self.favorites.iter().any(|id| id == &row.id);
            let effort = self.effort(&row.id, &row.variants);
            let (status, status_color) = if row.deprecated {
                ("deprecated", t.muted)
            } else if is_default {
                ("in use", t.success)
            } else if row.connected {
                ("ready", t.muted)
            } else {
                ("no key", t.warning)
            };

            // Two glyphs, two sub-columns: the star is what you saved, the
            // dot is what a turn would use. Both stay visible when both are
            // true, instead of whichever branch happened to come first.
            let mark = Line::from(vec![
                Span::styled(
                    if favorite { "★" } else { " " },
                    Style::default().fg(t.accent),
                ),
                Span::styled(
                    if is_default { "●" } else { " " },
                    Style::default().fg(t.success),
                ),
            ]);

            // Selection is ink, not a fill: the ▸ gutter and BOLD carry it
            // when colour is stripped.
            let style = if selected && self.focus == FocusZone::Table {
                selected_ink()
            } else if selected {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.text)
            };

            // Primary label on the first line; muted provider/id on the
            // second. The second line is what keeps the row scannable without
            // turning the name into a run-on caption.
            let label = ellipsize(&row.label, name_width as usize);
            let mut secondary = row.provider.clone();
            if !row.id.eq_ignore_ascii_case(&row.label) {
                secondary.push_str(" · ");
                secondary.push_str(&row.id);
            }
            let name_cell = Text::from(vec![
                Line::from(Span::styled(
                    label,
                    Style::default().add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    ellipsize(&secondary, name_width as usize),
                    Style::default().fg(t.muted),
                )),
            ]);

            let mut cells = vec![Cell::from(mark), Cell::from(name_cell)];
            if let Some(width) = columns.context {
                cells.push(right(
                    &format_context(row.context),
                    width,
                    Style::default().fg(t.muted),
                ));
            }
            if let Some(width) = columns.price {
                let price = format!(
                    "{} / {}",
                    format_price(row.input_per_mtok),
                    format_price(row.output_per_mtok)
                );
                cells.push(right(&price, width, Style::default().fg(t.muted)));
            }
            if let Some(width) = columns.effort {
                let cell = match effort {
                    Some(effort) => right(&effort, width, Style::default().fg(t.accent)),
                    None => right("—", width, Style::default().fg(t.muted)),
                };
                cells.push(cell);
            }
            // Narrow panes get the status glyph, not a truncated word.
            let status_text = if columns.status < 9 {
                match status {
                    "in use" => "●",
                    "ready" => "✓",
                    "deprecated" => "–",
                    _ => "✗",
                }
            } else {
                status
            };
            cells.push(right(
                status_text,
                columns.status,
                Style::default().fg(status_color),
            ));
            rows.push(Row::new(cells).style(style));
        }

        let header_style = Style::default().fg(t.muted).add_modifier(Modifier::BOLD);
        let mut header_cells = vec![Cell::from(""), Cell::from("model")];
        if let Some(width) = columns.context {
            header_cells.push(right("ctx", width, header_style));
        }
        if let Some(width) = columns.price {
            header_cells.push(right("$/Mtok", width, header_style));
        }
        if let Some(width) = columns.effort {
            header_cells.push(right("effort", width, header_style));
        }
        header_cells.push(right(
            if columns.status < 9 { "·" } else { "status" },
            columns.status,
            header_style,
        ));
        let header = Row::new(header_cells).style(header_style);

        let mut constraints = vec![
            Constraint::Length(columns.mark),
            Constraint::Length(name_width),
        ];
        for width in [columns.context, columns.price, columns.effort]
            .into_iter()
            .flatten()
        {
            constraints.push(Constraint::Length(width));
        }
        constraints.push(Constraint::Length(columns.status));

        let table = Table::new(rows, constraints)
            .header(header)
            .column_spacing(spacing)
            .highlight_spacing(HighlightSpacing::Always)
            .row_highlight_style(Style::default().add_modifier(Modifier::BOLD))
            .highlight_symbol("▸ ");

        // The effort column's x range, measured from the same layout the table
        // drew (selection gutter, columns and the spacing between them).
        self.effort_col = match columns.effort {
            Some(width) => {
                let mut x = table_rect
                    .x
                    .saturating_add(selection_width)
                    .saturating_add(columns.mark)
                    .saturating_add(spacing); // start of the name column
                x = x.saturating_add(name_width).saturating_add(spacing);
                if let Some(context) = columns.context {
                    x = x.saturating_add(context).saturating_add(spacing);
                }
                if let Some(price) = columns.price {
                    x = x.saturating_add(price).saturating_add(spacing);
                }
                (x, x.saturating_add(width))
            }
            None => (0, 0),
        };
        let mut state = self.table.clone();
        state.select(if self.filtered.is_empty() {
            None
        } else {
            Some(self.selected)
        });
        frame.render_stateful_widget(table, table_rect, &mut state);
        self.table = state;
        self.render_detail(frame, chunks[4], app);

        frame.render_widget(Paragraph::new(self.status(chunks[5].width)), chunks[5]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                ellipsize(self.hints(), chunks[6].width as usize),
                Style::default().fg(t.muted),
            ))),
            chunks[6],
        );
        if let Some(index) = self.compare
            && let Some(row) = self.filtered.get(index).and_then(|i| self.rows.get(*i))
        {
            self.render_compare(frame, area, row, default_model.as_deref());
        }

        // The key field is drawn last, over everything: while it is open it owns
        // the keyboard, so it has to own the eye as well.
        if let Some(form) = &self.key_form {
            let width = area.width.saturating_sub(8).clamp(32, 72).min(area.width);
            let height = 5.min(area.height);
            if width > 0 && height > 0 {
                let popup = Rect::new(
                    area.x + (area.width - width) / 2,
                    area.y + (area.height - height) / 2,
                    width,
                    height,
                );
                form.render(frame, popup);
            }
        }
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("/models", "The models your provider lists (alias: /model)"),
            (
                "type",
                "Find by any word in id, name, provider or capability — partial and fuzzy",
            ),
            ("↑/↓", "Move through models; ↑ at the top reaches the tabs"),
            ("←/→", "Effort on a model row, tabs on the tab bar"),
            ("Enter", "Use this model, and make it the default"),
            ("Shift+Enter", "Use it for this session only"),
            ("Tab", "Cycle tabs → providers → models"),
            (
                "Ctrl+F",
                "Save to the saved tab — Enter on the rail still connects a key",
            ),
            ("Ctrl+R", "Ask the provider you are viewing for its list"),
            ("Alt+C", "Compare with the current model"),
            ("Alt+S, Ctrl+S", "Sort field, direction"),
            ("Alt+P", "Jump to the provider rail"),
            ("Alt+0", "Clear the provider filter"),
            ("wheel / click", "Scroll, pick a tab, pick a model, use it"),
            ("esc", "Clear the search, then the provider, then close"),
        ]
    }
}
