/// Urgency rank: what needs a person first, then live work, then history.
/// Lower ranks sort to the top of the Work list.
fn urgency(rank: &str) -> u8 {
    match rank {
        "waiting" => 0, // needs input / approval
        "orphaned" => 1,
        "failed" => 2,
        "running" | "starting" | "queued" => 3,
        "parked" => 4,
        "done" | "completed" => 5,
        _ => 6,
    }
}
impl WorkFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Runs => "Runs",
            Self::Commands => "Commands",
        }
    }

    fn from_key(key: KeyCode) -> Option<Self> {
        match key {
            KeyCode::Char('1') => Some(Self::All),
            KeyCode::Char('2') => Some(Self::Runs),
            KeyCode::Char('3') => Some(Self::Commands),
            _ => None,
        }
    }

    fn next(self, delta: isize) -> Self {
        let i = FILTERS.iter().position(|f| *f == self).unwrap_or(0) as isize;
        FILTERS[(i + delta).rem_euclid(FILTERS.len() as isize) as usize]
    }
}
impl ActivityOverlay {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn rows(&self, app: &App) -> Vec<WorkRow> {
        self.rows_for_filter(app, self.filter)
    }

    fn rows_for_filter(&self, app: &App, filter: WorkFilter) -> Vec<WorkRow> {
        let mut rows = Vec::new();

        // Runs — delegated child agents, with their own spawn tree.
        if filter != WorkFilter::Commands {
            // Remote children mirrored from the provider's delegate tool have
            // no local parent link, but they are real runs the person can
            // inspect; only the synthetic local root is skipped.
            for agent in agents::roster(app)
                .into_iter()
                .filter(|a| a.parent_id.is_some() || a.remote)
            {
                let state = agent_status(agent.status).to_string();
                rows.push(WorkRow {
                    kind: WorkKind::Run,
                    state: state.clone(),
                    title: agent.role.clone(),
                    detail: agent.task.clone(),
                    badge: agent.model.clone().unwrap_or_default(),
                    rank: state,
                    depth: agent.depth.min(3),
                    action: RowAction::Run(agent.agent_id),
                });
            }
        }

        // Commands — background jobs plus recent model tool calls.
        if filter != WorkFilter::Runs {
            let jobs = app.jobs.lock().unwrap_or_else(|e| e.into_inner());
            for job in jobs.newest_first() {
                let state = job_status(job.status).to_string();
                let tail = job.tail(1).pop().unwrap_or_default();
                let detail = if tail.trim().is_empty() {
                    format!("#{}", job.id)
                } else {
                    format!("#{} · {}", job.id, ellipsize(tail.trim(), 40))
                };
                rows.push(WorkRow {
                    kind: WorkKind::Command,
                    state: state.clone(),
                    title: ellipsize(&job.command, 34),
                    detail,
                    badge: job.exit.map(|code| code.to_string()).unwrap_or_default(),
                    rank: state,
                    depth: 0,
                    action: RowAction::Job(job.id.clone()),
                });
            }
            for entry in app
                .entries
                .iter()
                .rev()
                .filter(|e| {
                    matches!(
                        e.role,
                        EntryRole::Tool
                            | EntryRole::ToolDone
                            | EntryRole::ToolFailed
                            | EntryRole::ToolInterrupted
                    )
                })
                .take(12)
            {
                // The row names the call, not the word "tool": `run_command
                // cargo test` is a record, `tool` is a placeholder that made
                // live work look like nothing was happening.
                let state = match entry.role {
                    EntryRole::Tool => "running",
                    EntryRole::ToolFailed => "failed",
                    EntryRole::ToolInterrupted => "orphaned",
                    _ => "done",
                };
                let text = entry.text.replace('\n', " ");
                let (title, detail) = match text.split_once(" · ") {
                    Some((head, tail)) => (head.to_string(), tail.to_string()),
                    None => (text.clone(), String::new()),
                };
                rows.push(WorkRow {
                    kind: WorkKind::Command,
                    state: state.to_string(),
                    title: ellipsize(title.trim(), 30),
                    detail: ellipsize(detail.trim(), 56),
                    badge: String::new(),
                    rank: state.to_string(),
                    depth: 0,
                    action: RowAction::Tool(entry.text.clone()),
                });
            }
        }

        // Actions are always available in the All view and sort last; the Runs
        // and Commands filters list real work only, and tab counts never count
        // these affordances as runs.
        if filter == WorkFilter::All {
            rows.push(WorkRow {
                kind: WorkKind::Action,
                state: String::new(),
                title: "delegate a run".to_string(),
                detail: "Spawn a scoped agent with its own worktree".to_string(),
                badge: String::new(),
                rank: "action".to_string(),
                depth: 0,
                action: RowAction::Delegate,
            });
            rows.push(WorkRow {
                kind: WorkKind::Action,
                state: String::new(),
                title: "open system shell".to_string(),
                detail: "Keep a shell open at the workspace root while you work".to_string(),
                badge: String::new(),
                rank: "action".to_string(),
                depth: 0,
                action: RowAction::RunCommand,
            });
        }

        // One ranked list: needs-you first, then live work, then history.
        rows.sort_by_key(|row| urgency(&row.rank));

        // Live filter narrows the same list; never a second command source.
        if !self.query.is_empty() {
            let q = self.query.to_ascii_lowercase();
            rows.retain(|row| {
                row.title.to_ascii_lowercase().contains(&q)
                    || row.detail.to_ascii_lowercase().contains(&q)
                    || row.state.contains(&q)
            });
        }
        rows
    }

    fn clamp(&mut self, len: usize) {
        self.selected = if len == 0 {
            0
        } else {
            self.selected.min(len - 1)
        };
    }

    fn move_selection(&mut self, app: &App, delta: isize) {
        let len = self.rows(app).len();
        self.clamp(len);
        if len == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(len as isize) as usize;
    }

    /// The footer line, extracted so tests can hold it against `handle_key`:
    /// every key named here does something on this surface, and no key that
    /// does something is left unnamed at the width the band allows.
    /// `↑` closes Work (it is the way back to the composer), so the footer
    /// says `↓`/`k` move rather than pretending both arrows walk the list.
    fn footer_text(&self) -> String {
        if self.query.is_empty() {
            "↓/k move · enter open · shift-x stop · 1/2/3 filter · type to search".to_string()
        } else {
            "↓/k move · enter open · shift-x stop · esc clears".to_string()
        }
    }

    /// Pick the longest footer that fits without wrapping or clipping. At the
    /// minimum Work width the short form still fits exactly.
    fn footer_for_width(&self, width: usize) -> String {
        let full = self.footer_text();
        if full.chars().count() <= width {
            return full;
        }
        let candidates: &[&str] = if self.query.is_empty() {
            &[
                "↓/k move · enter open · shift-x stop · 1/2/3 filter",
                "↓/k move · enter open · shift-x stop",
            ]
        } else {
            &["enter open · shift-x stop · esc"]
        };
        for candidate in candidates {
            if candidate.chars().count() <= width {
                return (*candidate).to_string();
            }
        }
        ellipsize(candidates.last().copied().unwrap_or(""), width)
    }

    /// Title, counted filter tabs, and an inline search hint/caret when there
    /// is room; a long query that cannot share the line drops to its own quiet
    /// line instead of clipping the tabs.
    fn header_lines(&self, counts: &[usize], width: usize, t: Tokens) -> Vec<Line<'static>> {
        let plain = !t.colored();
        let mut tabs = Vec::new();
        let mut tabs_width = 0usize;
        for (index, filter) in FILTERS.iter().enumerate() {
            if index > 0 {
                tabs.push(Span::raw("  "));
                tabs_width += 2;
            }
            let active = self.filter == *filter;
            if active && plain {
                tabs.push(Span::styled(
                    "› ",
                    Style::default().add_modifier(Modifier::BOLD),
                ));
                tabs_width += 2;
            }
            let label = format!(
                "{} {}",
                filter.label(),
                counts.get(index).copied().unwrap_or(0)
            );
            let style = if active {
                if plain {
                    Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
                } else {
                    Style::default()
                        .fg(t.accent)
                        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
                }
            } else {
                Style::default().fg(t.muted)
            };
            tabs_width += label.chars().count();
            tabs.push(Span::styled(label, style));
        }

        let title = "Work";
        let title_width = title.chars().count() + 2;
        let mut head = Vec::new();
        let mut head_width = 0usize;
        if width >= title_width + tabs_width {
            head.push(Span::styled(
                title.to_string(),
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            ));
            head.push(Span::raw("  "));
            head_width += title_width;
        }
        head.extend(tabs);
        head_width += tabs_width;

        if self.query.is_empty() {
            let hint = "type to search";
            let hint_width = hint.chars().count();
            if width >= head_width + 2 + hint_width {
                head.push(Span::raw(" ".repeat(width - head_width - hint_width)));
                head.push(Span::styled(hint.to_string(), Style::default().fg(t.muted)));
            }
            return vec![Line::from(head)];
        }

        let prefix = "/ ";
        let caret = "▏";
        let prefix_width = prefix.chars().count();
        let caret_width = caret.chars().count();
        let remaining = width.saturating_sub(head_width);
        if remaining >= 6 {
            let query_room = remaining
                .saturating_sub(2)
                .saturating_sub(prefix_width + caret_width);
            let shown = ellipsize(&self.query, query_room);
            let search_width = prefix_width + shown.chars().count() + caret_width;
            let pad = width.saturating_sub(head_width + search_width);
            head.push(Span::raw(" ".repeat(pad)));
            head.push(Span::styled(
                prefix.to_string(),
                Style::default().fg(t.muted),
            ));
            head.push(Span::styled(shown, Style::default().fg(t.text)));
            head.push(Span::styled(
                caret.to_string(),
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ));
            vec![Line::from(head)]
        } else {
            let query_room = width.saturating_sub(prefix_width + caret_width);
            let shown = ellipsize(&self.query, query_room);
            let search_line = Line::from(vec![
                Span::styled(prefix.to_string(), Style::default().fg(t.muted)),
                Span::styled(shown, Style::default().fg(t.text)),
                Span::styled(
                    caret.to_string(),
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                ),
            ]);
            vec![Line::from(head), search_line]
        }
    }

    fn activate(&mut self, app: &mut App) -> OverlayAction {
        let Some(row) = self.rows(app).get(self.selected).cloned() else {
            return OverlayAction::None;
        };
        match row.action {
            RowAction::Run(id) => {
                app.focus_agent = Some(id);
                OverlayAction::Push(OverlayKind::Focus)
            }
            RowAction::Job(id) => {
                crate::tui::overlays::present(
                    app,
                    Box::new(crate::tui::overlays::terminal::TerminalOverlay::for_job(id)),
                );
                OverlayAction::None
            }
            RowAction::Tool(text) => {
                app.push(EntryRole::Answer, text);
                OverlayAction::Close
            }
            RowAction::Delegate => {
                set_prompt(app, "/delegate ");
                OverlayAction::Close
            }
            RowAction::RunCommand => {
                let root = app
                    .ctx
                    .as_ref()
                    .map(|ctx| ctx.root.as_path())
                    .unwrap_or_else(|| Path::new("."));
                match open_system_terminal(root) {
                    Ok(()) => self.notice = Some("Opened a shell at the workspace root.".into()),
                    Err(error) => self.notice = Some(format!("Could not open a shell: {error}")),
                }
                OverlayAction::None
            }
        }
    }
}
fn agent_status(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Starting => "starting",
        AgentStatus::Running => "running",
        AgentStatus::Waiting => "waiting",
        AgentStatus::Done => "done",
        AgentStatus::Failed => "failed",
        AgentStatus::Killed => "stopped",
        AgentStatus::Orphaned => "orphaned",
        AgentStatus::Parked => "parked",
    }
}
fn job_status(status: JobStatus) -> &'static str {
    match status {
        JobStatus::Running => "running",
        JobStatus::Completed => "done",
        JobStatus::Failed => "failed",
        JobStatus::Cancelled => "stopped",
    }
}
