impl TeamSort {
    const ALL: [Self; 3] = [Self::Name, Self::Members, Self::Projects];

    fn label(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Members => "members",
            Self::Projects => "projects",
        }
    }

    fn next(self) -> Self {
        let index = Self::ALL.iter().position(|key| *key == self).unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    fn from_config(value: &str) -> Option<(Self, bool)> {
        let (key, desc) = match value.strip_suffix("-desc") {
            Some(key) => (key, true),
            None => (value, false),
        };
        let sort = match key {
            "name" => Self::Name,
            "members" => Self::Members,
            "projects" => Self::Projects,
            _ => return None,
        };
        Some((sort, desc))
    }

    fn config_value(self, desc: bool) -> String {
        format!("{}{}", self.label(), if desc { "-desc" } else { "" })
    }

    fn indicator(desc: bool) -> &'static str {
        if desc { "↓" } else { "↑" }
    }
}
impl PanelKind {
    fn title(self) -> &'static str {
        match self {
            Self::Board => "Board · shared tasks",
            Self::Presence => "Presence · local sessions",
        }
    }
}
impl TeamsOverlay {
    /// Build the tab from a `teams.list` answer the command already fetched.
    ///
    /// The CLI reads the list once; opening the directory must not ask the
    /// server the same question again. An empty list is still a valid tab.
    pub(crate) fn from_answer(data: &Value) -> Option<Self> {
        let response: TeamsResponse = serde_json::from_value(data.clone()).ok()?;
        Some(Self {
            visible: false,
            ctx: None,
            loaded: Loaded::Ready(response.teams),
            rx: None,
            demo: response.demo,
            filter: String::new(),
            filtering: false,
            selected: 0,
            sort: TeamSort::Name,
            sort_desc: false,
            sort_note: None,
            detail: None,
            detail_rx: None,
            detail_scroll: 0,
            panel: None,
            panel_body: None,
            panel_error: None,
            panel_rx: None,
            panel_scroll: 0,
            list_area: None,
            list_offset: 0,
        })
    }

    /// Give a seeded tab the session context and saved view without refetching.
    pub(crate) fn attach(&mut self, app: &App) {
        self.ctx = app.ctx.clone();
        self.apply_preferences(app);
    }

    /// A click on a row selects it; clicking the selected row opens its detail,
    /// the same thing Enter does. Returns whether the click hit a row.
    pub(crate) fn row_click(&mut self, row: u16, column: u16) -> bool {
        let Some(area) = self.list_area else {
            return false;
        };
        if row < area.y
            || row >= area.y.saturating_add(area.height)
            || column < area.x
            || column >= area.x.saturating_add(area.width)
        {
            return false;
        }
        let index = self.list_offset + usize::from(row - area.y);
        let Some(id) = self.matches().get(index).map(|team| team.id.clone()) else {
            return false;
        };
        if self.selected == index {
            self.open_detail(id);
        } else {
            self.selected = index;
        }
        true
    }

    /// Open the board or presence beside the selected team, not as a command
    /// that replaces the page.
    fn open_panel(&mut self, kind: PanelKind, app: &mut App) {
        if self.detail.is_none()
            && let Some(id) = self.selected_id().map(str::to_string)
        {
            self.open_detail(id);
        }
        self.panel = Some(kind);
        self.panel_body = None;
        self.panel_error = None;
        self.panel_scroll = 0;
        let Some(ctx) = self.ctx.clone().or_else(|| app.ctx.clone()) else {
            self.panel_error = Some("No session cloud context is available.".to_string());
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.panel_rx = Some(rx);
        std::thread::spawn(move || {
            let result = match kind {
                PanelKind::Board => crate::team::tasks(
                    &ctx,
                    &crate::cli::TeamTasksArgs {
                        pending: false,
                        in_progress: false,
                        done: false,
                        json: false,
                    },
                ),
                PanelKind::Presence => crate::team::presence(
                    &ctx,
                    &crate::cli::TeamPresenceArgs {
                        stale: false,
                        sync: false,
                        json: false,
                    },
                ),
            }
            .map(|outcome| outcome.text)
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
    }

    pub fn new() -> Self {
        Self {
            visible: false,
            ctx: None,
            loaded: Loaded::Loading,
            rx: None,
            demo: false,
            filter: String::new(),
            filtering: false,
            selected: 0,
            sort: TeamSort::Name,
            sort_desc: false,
            sort_note: None,
            detail: None,
            detail_rx: None,
            detail_scroll: 0,
            panel: None,
            panel_body: None,
            panel_error: None,
            panel_rx: None,
            panel_scroll: 0,
            list_area: None,
            list_offset: 0,
        }
    }

    /// Ask for the list on a thread, so opening the picker never waits on the
    /// network — not even for the first frame.
    fn reload(&mut self) {
        let Some(ctx) = self.ctx.clone() else {
            self.loaded = Loaded::Failed(
                "no workspace context — open this from a session, not a test".to_string(),
            );
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.loaded = Loaded::Loading;
        self.selected = 0;
        std::thread::spawn(move || {
            let answer = match crate::cloud::signed_in_client(&ctx) {
                Ok(client) => client
                    .teams()
                    .map(|response| (response.teams, response.demo))
                    .map_err(|error| format!("{error:#}")),
                Err(error) => Err(format!("{error:#}")),
            };
            let _ = tx.send(answer);
        });
    }

    fn open_detail(&mut self, id: String) {
        let Some(ctx) = self.ctx.clone() else {
            self.detail = Some(DetailLoaded::Failed("no workspace context".into()));
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.detail_rx = Some(rx);
        self.detail = Some(DetailLoaded::Loading);
        self.detail_scroll = 0;
        std::thread::spawn(move || {
            let result = match crate::cloud::signed_in_client(&ctx) {
                Ok(client) => client.team(&id).map_err(|error| format!("{error:#}")),
                Err(error) => Err(format!("{error:#}")),
            };
            let _ = tx.send(result);
        });
    }

    /// The teams the filter leaves, in the order the server sent them.
    fn matches(&self) -> Vec<&Team> {
        let Loaded::Ready(teams) = &self.loaded else {
            return Vec::new();
        };
        let needle = self.filter.trim().to_lowercase();
        let mut matches = teams
            .iter()
            .filter(|team| {
                needle.is_empty()
                    || team.name.to_lowercase().contains(needle.as_str())
                    || team.id.to_lowercase().contains(needle.as_str())
            })
            .collect::<Vec<_>>();
        matches.sort_by(|left, right| {
            let ordering = match self.sort {
                TeamSort::Name => left.name.to_lowercase().cmp(&right.name.to_lowercase()),
                TeamSort::Members => left.member_count.cmp(&right.member_count),
                TeamSort::Projects => left.project_count.cmp(&right.project_count),
            };
            let ordering = if self.sort_desc {
                ordering.reverse()
            } else {
                ordering
            };
            ordering.then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
        });
        matches
    }

    /// Reapply the saved view when the directory first opens this tab.
    fn apply_preferences(&mut self, app: &App) {
        if let Some((sort, desc)) = app
            .config
            .ui
            .as_ref()
            .and_then(|ui| ui.team_sort.as_deref())
            .and_then(TeamSort::from_config)
        {
            self.sort = sort;
            self.sort_desc = desc;
        }
    }

    fn set_sort(&mut self, app: &mut App, sort: TeamSort, desc: bool) {
        let selected = self
            .matches()
            .get(self.selected)
            .map(|team| team.id.clone());
        self.sort = sort;
        self.sort_desc = desc;
        self.selected = selected
            .and_then(|id| self.matches().iter().position(|team| team.id == id))
            .unwrap_or(0);

        app.config.ui.get_or_insert_default().team_sort =
            Some(self.sort.config_value(self.sort_desc));
        self.sort_note = if app.config_path.as_os_str().is_empty() {
            None
        } else if app.config.save(&app.config_path).is_err() {
            Some("sort not saved".to_string())
        } else {
            None
        };
    }

    fn sort_context(&self) -> String {
        format!(
            "{} {}",
            self.sort.label(),
            TeamSort::indicator(self.sort_desc)
        )
    }

    /// The highlighted team's id, for the shared command menu's prefill.
    pub(crate) fn selected_id(&self) -> Option<&str> {
        self.selected_team().map(|team| team.id.as_str())
    }

    fn selected_team(&self) -> Option<&Team> {
        self.matches().get(self.selected).copied()
    }

    /// The console's team detail page, addressed by id so the link cannot open
    /// whichever team the list happened to highlight.
    fn console_link(&self) -> Option<String> {
        self.selected_team()
            .map(|team| crate::context::console_url(&format!("teams/{}", team.id)))
    }

    fn copy_selected_id(&self, app: &mut App) {
        let Some(team) = self.selected_team() else {
            return;
        };
        match crate::auth::copy_to_clipboard(&team.id) {
            Ok(()) => app.notify(
                format!("Copied team id {}", team.id),
                std::time::Duration::from_secs(3),
            ),
            Err(error) => app.notify(
                format!("Copy failed: {error:#}"),
                std::time::Duration::from_secs(4),
            ),
        }
    }

    fn open_in_console(&self, app: &mut App) {
        let Some(url) = self.console_link() else {
            return;
        };
        match crate::auth::open_browser(&url) {
            Ok(()) => app.notify(
                "Opened teams in the console".to_string(),
                std::time::Duration::from_secs(3),
            ),
            Err(error) => app.notify(
                format!("Could not open the console: {error:#}"),
                std::time::Duration::from_secs(4),
            ),
        }
    }

    /// How many rows the filter leaves.
    fn total(&self) -> usize {
        self.matches().len()
    }

    /// How many teams the server sent, before the filter: the denominator in
    /// "3 of 7".
    fn loaded_count(&self) -> usize {
        match &self.loaded {
            Loaded::Ready(teams) => teams.len(),
            _ => 0,
        }
    }

    /// Keep the highlight inside the list the filter left.
    fn clamp(&mut self) {
        self.selected = self.selected.min(self.total().saturating_sub(1));
    }

    fn select_next(&mut self) {
        let last = self.total().saturating_sub(1);
        self.selected = (self.selected + 1).min(last);
    }

    fn select_previous(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    fn page(&mut self, down: bool, rows: usize) {
        for _ in 0..rows {
            if down {
                self.select_next();
            } else {
                self.select_previous();
            }
        }
    }

    /// One team as two lines: the name, then the facts every other command
    /// needs. The marker vocabulary is `src/teams.rs`'s, so the picker and the
    /// list it replaces cannot describe the same team two ways.
    ///
    /// The selection is a glyph as well as a colour: a screen reader, and a
    /// terminal with colour turned off, still say which row Enter will take.
    /// A line explaining a screen that has no rows, and therefore needs words.
    ///
    /// `None` when there is a list to draw.
    fn state_text(&self) -> Option<String> {
        match &self.loaded {
            Loaded::Loading => Some("reading the org's teams…".to_string()),
            Loaded::Failed(message) => Some(format!("{message}\n\nctrl+r to try again")),
            Loaded::Ready(teams) if teams.is_empty() => Some(format!(
                "No teams in this org yet.\n\nCreate one with /teams create <name>, or in the \
                 console:\n{}",
                crate::context::console_url("teams")
            )),
            Loaded::Ready(_) => None,
        }
    }

    /// The always-visible side preview. It uses only the list row's own facts:
    /// opening the full detail is what fetches members and grant levels, so
    /// moving the highlight never starts a network request.
    fn preview_lines(team: &Team) -> Vec<Line<'static>> {
        let t = tokens();
        let mut lines = vec![
            Line::from(Span::styled(
                team.name.clone(),
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(vec![
                Span::styled("id  ", Style::default().fg(t.muted)),
                Span::styled(team.id.clone(), Style::default().fg(t.text)),
            ]),
            Line::from(vec![
                Span::styled("size  ", Style::default().fg(t.muted)),
                Span::styled(
                    format!(
                        "{} members · {} projects",
                        team.member_count, team.project_count
                    ),
                    Style::default().fg(t.text),
                ),
            ]),
        ];
        let mut access = Vec::new();
        if team.is_member {
            access.push("you are a member");
        }
        if team.can_manage {
            access.push("you can manage");
        }
        if access.is_empty() {
            access.push("not a member");
        }
        lines.push(Line::from(vec![
            Span::styled("access  ", Style::default().fg(t.muted)),
            Span::styled(access.join(" · "), Style::default().fg(t.text)),
        ]));
        if let Some(email) = team.created_by_email.as_deref() {
            lines.push(Line::from(vec![
                Span::styled("created by  ", Style::default().fg(t.muted)),
                Span::styled(email.to_string(), Style::default().fg(t.text)),
            ]));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Enter opens members and project grants.",
            Style::default().fg(t.muted),
        )));
        lines
    }

    /// The detail as styled rows: a title block, the facts the API reports, then
    /// one section per kind of thing it returned.
    ///
    /// This was a column of prose — every fact on its own line, nothing aligned,
    /// and the two disclaimers buried mid-sentence. The label gutter and the
    /// section headings are what make it scannable. The words are unchanged:
    /// each of them is a claim about what the API does and does not report, and
    /// they are still said once, in the same place.
    fn detail_lines(detail: &DetailLoaded, width: u16) -> Vec<Line<'static>> {
        let t = tokens();
        match detail {
            DetailLoaded::Loading => vec![Line::from(Span::styled(
                "Loading team detail…",
                Style::default().fg(t.muted),
            ))],
            DetailLoaded::Failed(error) => vec![
                Line::from(Span::styled(
                    "Team detail unavailable",
                    Style::default().fg(t.error).add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
                Line::from(Span::styled(error.clone(), Style::default().fg(t.text))),
                Line::from(""),
                Line::from(Span::styled(
                    "esc back to the list · ctrl+r reloads the teams",
                    Style::default().fg(t.muted),
                )),
            ],
            DetailLoaded::Ready(detail) => {
                let access = match (detail.team.is_member, detail.can_manage) {
                    (true, true) => "member · can manage",
                    (true, false) => "member · read only",
                    (false, true) => "not a member · can manage",
                    (false, false) => "not a member · read only",
                };
                let mut lines = vec![
                    Line::from(Span::styled(
                        detail.team.name.clone(),
                        Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        detail.team.id.clone(),
                        Style::default().fg(t.muted),
                    )),
                    Line::from(""),
                    rule(width),
                    Line::from(""),
                    fact("members", detail.team.member_count.to_string()),
                    fact("projects", detail.team.project_count.to_string()),
                    fact("access", access),
                    // Locality: these are cloud control-plane team-directory
                    // facts, not local coordination/presence data. D28 hides
                    // team screens until M8; never imply shared local data.
                    fact(
                        "source",
                        "cloud control-plane team directory (/api/v1/teams)",
                    ),
                    Line::from(""),
                    section("Members", detail.team.member_count),
                ];
                if detail.members.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "  No member details returned.",
                        Style::default().fg(t.muted),
                    )));
                } else {
                    // One name column, so the addresses line up down the page
                    // even when one person's name is far longer than another's.
                    let name_width = detail
                        .members
                        .iter()
                        .map(|member| member.name.chars().count())
                        .max()
                        .unwrap_or(0)
                        .clamp(12, 28);
                    for member in &detail.members {
                        let mut spans = vec![Span::styled("  ● ", Style::default().fg(t.accent))];
                        if member.name.is_empty() {
                            // No name: the address is the name, once.
                            spans.push(Span::styled(
                                member.email.clone(),
                                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                            ));
                        } else {
                            spans.push(Span::styled(
                                format!("{:<name_width$}  ", member.name),
                                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                            ));
                            spans.push(Span::styled(
                                member.email.clone(),
                                Style::default().fg(t.muted),
                            ));
                        }
                        if !member.org_role.is_empty() {
                            spans.push(Span::styled(
                                format!("  ·  org role {}", member.org_role),
                                Style::default().fg(t.muted),
                            ));
                        }
                        lines.push(Line::from(spans));
                    }
                }
                lines.push(Line::from(""));
                lines.push(section(
                    "Projects · team grants, read only",
                    detail.team.project_count,
                ));
                if detail.projects.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "  No project details returned.",
                        Style::default().fg(t.muted),
                    )));
                } else {
                    // `TeamProject.level` is a real reported grant level. The
                    // typed API carries no direct-vs-inherited provenance, so
                    // each row says that plainly instead of guessing.
                    for project in &detail.projects {
                        lines.push(Line::from(vec![
                            Span::styled("  ▸ ", Style::default().fg(t.accent)),
                            Span::styled(
                                project.name.clone(),
                                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(
                                format!(" · {}", project.level),
                                Style::default().fg(t.text),
                            ),
                            Span::styled(
                                " · grant source: not reported by the API",
                                Style::default().fg(t.muted),
                            ),
                        ]));
                    }
                }
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    "Local coordination (tasks, inbox, presence) is separate and is not shared \
                     here. No freshness timestamp is reported by the API.",
                    Style::default().fg(t.muted),
                )));
                lines
            }
        }
    }

    /// The same rows as plain text, for the tests that pin the exact wording.
    #[cfg(test)]
    fn detail_text(detail: &DetailLoaded) -> String {
        Self::detail_lines(detail, 80)
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }
}
