impl StatsOverlay {
    pub(crate) fn new(snapshot: Snapshot) -> Self {
        let at_ms = if snapshot.at_ms > 0 {
            snapshot.at_ms
        } else {
            memnoth_session::now_ms()
        };
        Self {
            visible: false,
            snapshot,
            tab: Tab::Overview,
            weeks: 52,
            cursor: stats::local_day(at_ms),
        }
    }

    fn today(&self) -> i64 {
        let at_ms = if self.snapshot.at_ms > 0 {
            self.snapshot.at_ms
        } else {
            memnoth_session::now_ms()
        };
        stats::local_day(at_ms)
    }

    /// Move the selected day without leaving the window the heatmap draws.
    fn nudge(&mut self, delta: i64) {
        let today = self.today();
        let start =
            (today - (self.weeks as i64 * 7 - 1)).max(today - stats::HEATMAP_DAYS as i64 + 1);
        self.cursor = (self.cursor + delta).clamp(start, today);
    }

    fn cycle_weeks(&mut self) {
        let index = RANGES
            .iter()
            .position(|weeks| *weeks == self.weeks)
            .unwrap_or(RANGES.len() - 1);
        self.weeks = RANGES[(index + 1) % RANGES.len()];
        self.cursor = self.today();
    }

    fn refresh(&mut self, app: &App) {
        let Some(ctx) = &app.ctx else {
            return;
        };
        self.snapshot = stats::collect(ctx);
        self.cursor = self.today();
    }

    fn draw(&self, frame: &mut Frame, area: Rect) {
        let t = tokens();
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        frame.render_widget(Block::default().style(Style::default().bg(ground(t))), area);

        if area.width < 48 || area.height < 14 {
            frame.render_widget(
                Paragraph::new(" /stats needs a wider window")
                    .style(Style::default().fg(t.muted).bg(ground(t))),
                area,
            );
            return;
        }

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(4),
                Constraint::Length(1),
            ])
            .split(area);

        self.header(frame, rows[0], t);
        self.tab_bar(frame, rows[1], t);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "─".repeat(area.width as usize),
                Style::default().fg(blend(t.canvas, t.border, 45)),
            ))),
            rows[2],
        );
        match self.tab {
            Tab::Overview => self.overview(frame, rows[3], t),
            Tab::Activity => self.activity(frame, rows[3], t),
            Tab::Memory => self.memory(frame, rows[3], t),
            Tab::Mcp => self.mcp(frame, rows[3], t),
            Tab::Sessions => self.sessions(frame, rows[3], t),
        }
        self.footer(frame, rows[4], t);
    }

    fn header(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(24), Constraint::Length(30)])
            .split(area);
        let title = Line::from(vec![
            Span::styled(
                " ◈ MEMNOTH ",
                Style::default()
                    .fg(t.canvas)
                    .bg(t.accent)
                    .add_modifier(BOLD),
            ),
            Span::styled(" /stats ", Style::default().fg(t.text).add_modifier(BOLD)),
            Span::styled(
                self.tab.tagline(),
                Style::default().fg(t.muted).add_modifier(Modifier::ITALIC),
            ),
        ]);
        frame.render_widget(Paragraph::new(title), cols[0]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                range_label(self.today()),
                Style::default().fg(t.muted),
            )))
            .alignment(Alignment::Right),
            cols[1],
        );
    }

    fn tab_bar(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(40), Constraint::Length(10)])
            .split(area);
        let mut spans = Vec::new();
        for (index, tab) in Tab::ALL.iter().enumerate() {
            if index > 0 {
                spans.push(Span::styled(" ", Style::default()));
            }
            let style = if *tab == self.tab {
                Style::default()
                    .fg(t.canvas)
                    .bg(t.accent)
                    .add_modifier(BOLD)
            } else {
                Style::default().fg(t.muted)
            };
            spans.push(Span::styled(format!(" {} ", tab.label()), style));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), cols[0]);
        let pill = if self.tab == Tab::Activity {
            format!("{}W ", self.weeks)
        } else {
            "LOCAL ".to_string()
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                pill,
                Style::default()
                    .fg(blend(t.canvas, t.accent, 70))
                    .add_modifier(BOLD),
            )))
            .alignment(Alignment::Right),
            cols[1],
        );
    }

    fn footer(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let hints: &[(&str, &str)] = match self.tab {
            Tab::Activity => &[
                ("esc", "close"),
                ("tab", "switch"),
                ("1-5", "jump"),
                ("←→", "day"),
                ("↑↓", "week"),
                ("w", "range"),
                ("r", "refresh"),
            ],
            _ => &[
                ("esc", "close"),
                ("tab", "switch"),
                ("1-5", "jump"),
                ("r", "refresh"),
            ],
        };
        let mut spans = Vec::new();
        for (index, (key, description)) in hints.iter().enumerate() {
            if index > 0 {
                spans.push(Span::styled("  ", Style::default()));
            }
            // Key chips are accent ink + BOLD, never a selected_bg fill:
            // the fill belongs to no selection here, and at NO_COLOR the
            // bold key text is the whole cue.
            spans.push(Span::styled(
                format!(" {key} "),
                Style::default().fg(t.accent).add_modifier(BOLD),
            ));
            spans.push(Span::styled(
                format!(" {description}"),
                Style::default().fg(t.muted),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    // ── Overview ──────────────────────────────────────────────────────────

    fn overview(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let hero_height = if area.height < 20 { 7 } else { 9 };
        let mut constraints = vec![Constraint::Length(hero_height)];
        if area.height >= 20 {
            constraints.push(Constraint::Length(4));
        }
        constraints.push(Constraint::Min(3));
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);

        self.hero(frame, rows[0], t);
        if rows.len() == 3 {
            self.kpis(frame, rows[1], t);
            self.overview_panels(frame, rows[2], t);
        } else {
            self.overview_panels(frame, rows[1], t);
        }
    }

    fn hero(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let history = &self.snapshot.history;
        let vault = &self.snapshot.vault;
        let mcp = &self.snapshot.mcp;
        let (value, label, caption) = if history.tokens() > 0 {
            (
                history.tokens(),
                "TOKENS PROCESSED",
                format!(
                    "{} in · {} out · {} turns · {}",
                    compact(history.tokens_in),
                    compact(history.tokens_out),
                    compact(history.turns),
                    cost_caption(history)
                ),
            )
        } else if history.messages > 0 {
            (
                history.messages,
                "MESSAGES",
                format!(
                    "{} sessions · {} edits · {} checkpoints",
                    compact(history.sessions),
                    compact(history.edits),
                    compact(history.checkpoints)
                ),
            )
        } else if vault.entities > 0 {
            (
                vault.entities.max(0) as u64,
                "MEMORIES STORED",
                format!(
                    "{} relations · {} facts · {} on disk",
                    compact(vault.relations.max(0) as u64),
                    compact(vault.observations.max(0) as u64),
                    human_bytes(vault.bytes)
                ),
            )
        } else if mcp.calls > 0 {
            (
                mcp.calls,
                "MCP CALLS",
                format!(
                    "{} tools · {} errors · {} ms avg",
                    mcp.top_tools.len(),
                    compact(mcp.errors),
                    mcp.avg_ms
                ),
            )
        } else {
            (
                0,
                "NOTHING MEASURED YET",
                "ask a question, index the graph, or open an MCP server".to_string(),
            )
        };

        let mut lines = vec![Line::raw("")];
        for row in big_count(value) {
            lines.push(Line::from(Span::styled(
                row,
                Style::default().fg(t.accent).add_modifier(BOLD),
            )));
        }
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            spaced(label),
            Style::default().fg(t.text).add_modifier(BOLD),
        )));
        lines.push(Line::from(Span::styled(
            caption,
            Style::default().fg(t.muted),
        )));
        frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
    }

    fn kpis(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let cards = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Ratio(1, 4),
                Constraint::Ratio(1, 4),
                Constraint::Ratio(1, 4),
                Constraint::Ratio(1, 4),
            ])
            .split(area);
        let history = &self.snapshot.history;
        let mcp = &self.snapshot.mcp;
        kpi(
            frame,
            cards[0],
            t,
            history.active_days,
            "ACTIVE DAYS",
            &format!(
                "{} day streak now · {} best",
                history.current_streak, history.best_streak
            ),
            t.accent,
        );
        kpi(
            frame,
            cards[1],
            t,
            history.sessions,
            "SESSIONS",
            &format!(
                "{} messages · {} turns",
                compact(history.messages),
                compact(history.turns)
            ),
            t.success,
        );
        kpi(
            frame,
            cards[2],
            t,
            history.edits,
            "EDITS",
            &format!("{} checkpoints", compact(history.checkpoints)),
            t.warning,
        );
        let sub = if mcp.present {
            format!(
                "{} err · {} ok",
                compact(mcp.errors),
                success_label(mcp.calls, mcp.errors)
            )
        } else {
            "not recorded yet".to_string()
        };
        kpi(frame, cards[3], t, mcp.calls, "MCP CALLS", &sub, t.accent);
    }

    fn overview_panels(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        if area.height < 4 {
            return;
        }
        let wide = area.width >= 86;
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(area);

        let heat_area = if wide { cols[0] } else { area };
        let block = panel("ACTIVITY · LAST 16 WEEKS", t, t.accent);
        let inner = block.inner(heat_area);
        frame.render_widget(block, heat_area);
        let weeks = ((inner.width.saturating_sub(2)) as usize).clamp(4, 16);
        let mut lines = heatmap_lines(t, &self.snapshot.history, self.today(), weeks, None, 1);
        lines.push(legend_line(t, 1));
        lines.push(Line::from(Span::styled(
            "  messages + MCP calls · local time",
            Style::default().fg(t.muted),
        )));
        frame.render_widget(Paragraph::new(lines), inner);

        if !wide {
            return;
        }
        let right = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(6), Constraint::Min(0)])
            .split(cols[1]);
        self.top_tools(frame, right[0], t);
        self.model_mix(frame, right[1], t);
    }

    fn top_tools(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("TOP TOOLS", t, t.warning);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mcp = &self.snapshot.mcp;
        if mcp.top_tools.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "  no MCP calls yet",
                    Style::default().fg(t.muted),
                ))),
                inner,
            );
            return;
        }
        let bar_width = inner.width.saturating_sub(26).max(4) as usize;
        let mut lines = Vec::new();
        for (tool, count) in mcp.top_tools.iter().take(inner.height as usize) {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<12}", shorten(tool, 12)),
                    Style::default().fg(t.text),
                ),
                bar(*count, bar_width, t.warning),
                Span::styled(format!(" {count}"), Style::default().fg(t.muted)),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn model_mix(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("MODEL MIX", t, t.success);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let models = &self.snapshot.history.models;
        if models.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "  no priced turns recorded",
                    Style::default().fg(t.muted),
                ))),
                inner,
            );
            return;
        }
        let width = inner.width.saturating_sub(12).max(6) as usize;
        let mut lines = Vec::new();
        for row in models.iter().take(inner.height as usize) {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<width$}", shorten(&row.label, width), width = width),
                    Style::default().fg(t.text),
                ),
                Span::styled(
                    format!("{:>5} turns", compact(row.turns)),
                    Style::default().fg(t.muted),
                ),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    // ── Activity ──────────────────────────────────────────────────────────

    fn activity(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(12), Constraint::Min(4)])
            .split(area);

        let block = panel("ACTIVITY · MESSAGES + MCP CALLS", t, t.accent);
        let inner = block.inner(rows[0]);
        frame.render_widget(block, rows[0]);
        let weeks = ((inner.width.saturating_sub(2) / 2) as usize).clamp(1, self.weeks);
        let mut lines = heatmap_lines(
            t,
            &self.snapshot.history,
            self.today(),
            weeks,
            Some(self.cursor),
            2,
        );
        lines.push(legend_line(t, 2));
        if inner.height as usize > lines.len() {
            lines.push(Line::from(Span::styled(
                format!(
                    "  {} · one cell = messages + MCP calls · local time",
                    if weeks == self.weeks {
                        format!("last {weeks} weeks")
                    } else {
                        format!("{weeks} of {weeks} weeks fit")
                    }
                ),
                Style::default().fg(t.muted),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);

        self.day_detail(frame, rows[1], t);
    }

    fn day_detail(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        if area.height < 4 {
            return;
        }
        let wide = area.width >= 90;
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(46), Constraint::Percentage(54)])
            .split(area);
        let day = self.cursor;
        let activity = self.snapshot.history.day(day).cloned().unwrap_or_default();

        let block = panel(
            &format!(
                "{} · {}",
                stats::full_day_label(day).to_uppercase(),
                stats::weekday_name(day).to_uppercase()
            ),
            t,
            t.accent,
        );
        let inner = block.inner(cols[0]);
        frame.render_widget(block, cols[0]);
        let mut lines = vec![
            day_field("sessions", compact(activity.sessions), t),
            day_field("messages", compact(activity.messages), t),
            day_field("edits", compact(activity.edits), t),
            day_field("checkpoints", compact(activity.checkpoints), t),
            day_field("tokens", compact(activity.tokens), t),
            day_field(
                "mcp calls",
                if activity.mcp_errors > 0 {
                    format!(
                        "{} · {} err",
                        compact(activity.mcp_calls),
                        compact(activity.mcp_errors)
                    )
                } else {
                    compact(activity.mcp_calls)
                },
                t,
            ),
        ];
        if activity.cost_micros > 0 {
            lines.push(day_field("cost", money(activity.cost_micros), t));
        }
        lines.truncate(inner.height as usize);
        frame.render_widget(Paragraph::new(lines), inner);

        if !wide {
            return;
        }
        let block = panel("7-DAY PULSE · MESSAGES", t, t.success);
        let inner = block.inner(cols[1]);
        frame.render_widget(block, cols[1]);
        let bar_width = inner.width.saturating_sub(16).max(4) as usize;
        let mut lines = Vec::new();
        for offset in (0..7).rev() {
            let day = self.cursor - offset;
            let row = self.snapshot.history.day(day).cloned().unwrap_or_default();
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<7}", stats::day_label(day)),
                    Style::default().fg(if day == self.cursor { t.text } else { t.muted }),
                ),
                bar(row.messages, bar_width, t.success),
                Span::styled(
                    format!(" {}", compact(row.messages)),
                    Style::default().fg(t.muted),
                ),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    // ── Memory ────────────────────────────────────────────────────────────

    fn memory(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let wide = area.width >= 92;
        let stack = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(8), Constraint::Length(3)])
            .split(area);
        let panels = if wide {
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(stack[0])
        } else {
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(stack[0])
        };
        self.vault_panel(frame, panels[0], t);
        self.graph_panel(frame, panels[1], t);

        let block = panel("RECORDED WORK", t, t.accent);
        let inner = block.inner(stack[1]);
        frame.render_widget(block, stack[1]);
        let history = &self.snapshot.history;
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!(" {} sessions", compact(history.sessions)),
                    Style::default().fg(t.text).add_modifier(BOLD),
                ),
                Span::styled(" · ", Style::default().fg(t.border)),
                Span::styled(
                    format!("{} messages", compact(history.messages)),
                    Style::default().fg(t.text),
                ),
                Span::styled(" · ", Style::default().fg(t.border)),
                Span::styled(
                    format!("{} edits", compact(history.edits)),
                    Style::default().fg(t.success),
                ),
                Span::styled(" · ", Style::default().fg(t.border)),
                Span::styled(
                    format!("{} checkpoints", compact(history.checkpoints)),
                    Style::default().fg(t.warning),
                ),
                Span::styled(" · ", Style::default().fg(t.border)),
                Span::styled(
                    format!("{} turns", compact(history.turns)),
                    Style::default().fg(t.muted),
                ),
            ])),
            inner,
        );
    }

    fn vault_panel(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("TEMPORAL VAULT", t, t.accent);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let vault = &self.snapshot.vault;
        let mut lines = Vec::new();
        if vault.present {
            let path_width = inner.width.saturating_sub(13).max(8) as usize;
            lines.push(field("path", &shorten_start(&vault.path, path_width), t));
            lines.push(field("size", &human_bytes(vault.bytes), t));
            for (label, value, color) in [
                ("entities", vault.entities.max(0) as u64, t.accent),
                ("relations", vault.relations.max(0) as u64, t.success),
                ("facts", vault.observations.max(0) as u64, t.warning),
            ] {
                lines.push(meter(label, value, inner.width, color, t));
            }
        } else {
            lines.push(Line::from(Span::styled(
                "  no vault yet",
                Style::default().fg(t.muted),
            )));
            lines.push(Line::from(Span::styled(
                "  memnoth vault init",
                Style::default().fg(t.text),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn graph_panel(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("CODE GRAPH", t, t.success);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let graph = &self.snapshot.graph;
        let mut lines = Vec::new();
        if graph.present {
            for (label, value, color) in [
                ("files", graph.files.max(0) as u64, t.success),
                ("symbols", graph.symbols.max(0) as u64, t.success),
                ("refs", graph.references.max(0) as u64, t.accent),
            ] {
                lines.push(meter(label, value, inner.width, color, t));
            }
            let freshness = if graph.stale_files > 0 {
                format!("{} stale files · /kg index", graph.stale_files)
            } else {
                "up to date".to_string()
            };
            lines.push(field("freshness", &freshness, t));
            if graph.built_at_ms > 0 {
                lines.push(field(
                    "built",
                    &ago(self.snapshot.at_ms.saturating_sub(graph.built_at_ms)),
                    t,
                ));
            }
        } else {
            lines.push(Line::from(Span::styled(
                "  not indexed yet",
                Style::default().fg(t.muted),
            )));
            lines.push(Line::from(Span::styled(
                "  /kg index",
                Style::default().fg(t.text),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    // ── MCP ───────────────────────────────────────────────────────────────

    fn mcp(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let mcp = &self.snapshot.mcp;
        if !mcp.present {
            empty_state(
                frame,
                area,
                t,
                "◌",
                "NO MCP CALLS RECORDED",
                "start a server with `memnoth mcp serve`; the ledger fills in as tools are called",
            );
            return;
        }
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(4), Constraint::Min(4)])
            .split(area);
        let cards = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Ratio(1, 4),
                Constraint::Ratio(1, 4),
                Constraint::Ratio(1, 4),
                Constraint::Ratio(1, 4),
            ])
            .split(rows[0]);
        kpi(
            frame,
            cards[0],
            t,
            mcp.calls,
            "CALLS",
            &format!(
                "{} agents · {} tools",
                mcp.top_clients.len(),
                mcp.top_tools.len()
            ),
            t.accent,
        );
        kpi_value(
            frame,
            cards[1],
            t,
            &success_label(mcp.calls, mcp.errors),
            "SUCCESS",
            &format!("{} errors", compact(mcp.errors)),
            if mcp.errors == 0 {
                t.success
            } else {
                t.warning
            },
        );
        kpi_value(
            frame,
            cards[2],
            t,
            &format!("{} ms", mcp.p95_ms),
            "P95 LATENCY",
            &format!("avg {} ms", mcp.avg_ms),
            t.warning,
        );
        kpi_value(
            frame,
            cards[3],
            t,
            &mcp.last_ms
                .map(|last| ago(self.snapshot.at_ms.saturating_sub(last)))
                .unwrap_or_else(|| "never".to_string()),
            "LAST CALL",
            &format!("{} in last 24h", mcp.hourly24.iter().sum::<u64>()),
            t.accent,
        );

        let wide = rows[1].width >= 92;
        let body = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
            .split(rows[1]);
        let left_area = if wide { body[0] } else { rows[1] };
        let left = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(4),
                Constraint::Length(4),
                Constraint::Length(4),
            ])
            .split(left_area);
        self.mcp_tools(frame, left[0], t);
        self.mcp_clients(frame, left[1], t);
        self.mcp_pulse(frame, left[2], t);
        if wide {
            self.mcp_recent(frame, body[1], t);
        }
    }

    fn mcp_tools(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("ASKED, BY TOOL", t, t.warning);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mcp = &self.snapshot.mcp;
        if mcp.top_tools.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "  no calls yet",
                    Style::default().fg(t.muted),
                ))),
                inner,
            );
            return;
        }
        let bar_width = inner.width.saturating_sub(28).max(4) as usize;
        let mut lines = Vec::new();
        for (tool, count) in mcp.top_tools.iter().take(inner.height as usize) {
            let share = if mcp.calls == 0 {
                0
            } else {
                ((*count as f64 / mcp.calls as f64) * 100.0).round() as u64
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<14}", shorten(tool, 14)),
                    Style::default().fg(t.text),
                ),
                bar(*count, bar_width, t.warning),
                Span::styled(
                    format!(" {:>4}  {share:>3}%", compact(*count)),
                    Style::default().fg(t.muted),
                ),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn mcp_clients(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("BY CALLING AGENT", t, t.accent);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mcp = &self.snapshot.mcp;
        if mcp.top_clients.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "  no callers yet",
                    Style::default().fg(t.muted),
                ))),
                inner,
            );
            return;
        }
        let mut lines = Vec::new();
        for (client, count) in mcp.top_clients.iter().take(inner.height as usize) {
            let share = if mcp.calls == 0 {
                0
            } else {
                ((*count as f64 / mcp.calls as f64) * 100.0).round() as u64
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<16}", shorten(client, 16)),
                    Style::default().fg(t.text),
                ),
                Span::styled(
                    format!("{:>4}  {share:>3}%", compact(*count)),
                    Style::default().fg(t.muted),
                ),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn mcp_pulse(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("LAST 24 HOURS", t, t.success);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mcp = &self.snapshot.mcp;
        let peak = mcp.hourly24.iter().copied().max().unwrap_or(0);
        let lines = vec![
            Line::from(vec![
                Span::styled("  ", Style::default()),
                sparkline(&mcp.hourly24, t.success),
            ]),
            Line::from(vec![
                Span::styled("  −24h", Style::default().fg(t.muted)),
                Span::styled("                      now", Style::default().fg(t.muted)),
                Span::styled(format!("     peak {peak}/h"), Style::default().fg(t.text)),
            ]),
        ];
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn mcp_recent(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("RECENT CALLS", t, t.accent);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mcp = &self.snapshot.mcp;
        if mcp.recent.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "  no calls yet",
                    Style::default().fg(t.muted),
                ))),
                inner,
            );
            return;
        }
        let mut lines = Vec::new();
        for call in mcp.recent.iter().take(inner.height as usize) {
            let (glyph, color) = if call.ok {
                ("✓", t.success)
            } else {
                ("✗", t.error)
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {} ", clock(call.at_ms)),
                    Style::default().fg(t.muted),
                ),
                Span::styled(
                    format!("{glyph} {:<16}", shorten(&call.tool, 16)),
                    Style::default().fg(color),
                ),
                Span::styled(format!("{:>5} ms", call.ms), Style::default().fg(t.muted)),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    // ── Sessions ──────────────────────────────────────────────────────────

    fn sessions(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let history = &self.snapshot.history;
        let block = panel("RECENT CONVERSATIONS", t, t.accent);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if history.recent.is_empty() {
            frame.render_widget(
                Paragraph::new(vec![
                    Line::raw(""),
                    Line::from(Span::styled(
                        "  no conversations on disk yet",
                        Style::default().fg(t.text),
                    )),
                    Line::from(Span::styled(
                        "  saved sessions appear here; nothing leaves this machine",
                        Style::default().fg(t.muted),
                    )),
                ]),
                inner,
            );
            return;
        }

        let width = inner.width as usize;
        let date_w = 7usize;
        let msgs_w = 6usize;
        let tokens_w = 8usize;
        let model_w = 18usize.min(width.saturating_sub(28));
        let title_w = width
            .saturating_sub(date_w + msgs_w + tokens_w + model_w + 4)
            .max(10);
        let mut lines = vec![Line::from(vec![
            Span::styled(
                format!("  {:<date_w$}", "WHEN", date_w = date_w),
                Style::default().fg(t.muted).add_modifier(BOLD),
            ),
            Span::styled(
                format!("{:<title_w$}", "CONVERSATION", title_w = title_w),
                Style::default().fg(t.muted).add_modifier(BOLD),
            ),
            Span::styled(
                format!("{:>msgs_w$}", "MSG", msgs_w = msgs_w),
                Style::default().fg(t.muted).add_modifier(BOLD),
            ),
            Span::styled(
                format!("{:>tokens_w$}", "TOKENS", tokens_w = tokens_w),
                Style::default().fg(t.muted).add_modifier(BOLD),
            ),
            Span::styled(
                format!("  {:<model_w$}", "MODEL", model_w = model_w),
                Style::default().fg(t.muted).add_modifier(BOLD),
            ),
        ])];
        let room = inner.height.saturating_sub(3) as usize;
        for row in history.recent.iter().take(room) {
            let when = row
                .modified_ms
                .checked_div(1_000)
                .filter(|_| row.modified_ms > 0)
                .map(|_| stats::day_label(stats::local_day(row.modified_ms)))
                .unwrap_or_else(|| "—".to_string());
            let title = if row.title.is_empty() {
                row.name.clone()
            } else {
                row.title.clone()
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<date_w$}", shorten(&when, date_w), date_w = date_w),
                    Style::default().fg(t.muted),
                ),
                Span::styled(
                    format!("{:<title_w$}", shorten(&title, title_w), title_w = title_w),
                    Style::default().fg(t.text),
                ),
                Span::styled(
                    format!("{:>msgs_w$}", compact(row.messages), msgs_w = msgs_w),
                    Style::default().fg(t.success),
                ),
                Span::styled(
                    format!("{:>tokens_w$}", compact(row.tokens), tokens_w = tokens_w),
                    Style::default().fg(t.warning),
                ),
                Span::styled(
                    format!(
                        "  {:<model_w$}",
                        shorten(&row.model, model_w),
                        model_w = model_w
                    ),
                    Style::default().fg(t.muted),
                ),
            ]));
        }
        if history.truncated && inner.height as usize > lines.len() {
            lines.push(Line::from(Span::styled(
                format!(
                    "  … {} conversations on disk · newest {} read",
                    history.found, history.scanned
                ),
                Style::default().fg(t.muted),
            )));
        }
        lines.push(Line::from(vec![Span::styled(
            format!(
                "  {} conversations · {} messages · {} tokens",
                compact(history.sessions),
                compact(history.messages),
                compact(history.tokens())
            ),
            Style::default().fg(t.muted),
        )]));
        frame.render_widget(Paragraph::new(lines), inner);
    }
}
