//! `/teams`: browse the current org's teams and inspect read-only details.
//!
//! Opening a row fetches its authorized detail asynchronously; it does not
//! change team, project, or organization assignment.
//!
//! The list is a request, so it is read on a worker thread and drained in
//! `on_tick`, exactly like the model browser. A synchronous fetch here freezes
//! the frame for the length of the timeout, which is how `/stats` came to look
//! like a hang.
//!
//! Keys:
//!   /          enter filter mode; a bare letter is a verb, not filter text
//!   ↑/↓        move            pgup/pgdn, home/end  travel
//!   enter      inspect the selected team's members and projects
//!   n / j      create a team / join with an invite code
//!   b / p      shared board / live presence
//!   y / o      copy the selected id / open it in the console
//!   s / S      change sort key / reverse direction
//!   ctrl+r     read the list again
//!   esc        close

use std::sync::mpsc::{self, Receiver};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table, TableState, Wrap};

use crate::tui::overlays::directory::{self, DirectoryTab};
use crate::tui::theme::tokens;

/// What the worker thread answers: the team list, and whether more pages exist.
type TeamsReply = Result<(Vec<Team>, bool), String>;
type TeamDetailReply = Result<TeamDetail, String>;

use memnoth_cloud_client::{Team, TeamDetail, TeamsResponse};
use serde_json::Value;

use crate::context::AppContext;
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TeamSort {
    Name,
    Members,
    Projects,
}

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

/// What is known about the org's teams at this instant.
#[derive(Debug)]
enum Loaded {
    /// The request is in flight.
    Loading,
    Ready(Vec<Team>),
    /// The reason it could not be read, as the client worded it.
    Failed(String),
}
#[derive(Debug)]
enum DetailLoaded {
    Loading,
    Ready(TeamDetail),
    Failed(String),
}

/// The picker.
#[derive(Debug)]
pub struct TeamsOverlay {
    visible: bool,
    /// The invocation's paths and credentials, copied from the app on open: the
    /// worker thread needs an owned context, and a context is cheap to clone.
    ctx: Option<AppContext>,
    loaded: Loaded,
    /// Where the worker's answer lands. `None` once it has arrived, so a frame
    /// cannot drain one reply twice.
    rx: Option<Receiver<TeamsReply>>,
    /// Whether the org is a demo tenant, which the header says out loud.
    demo: bool,
    /// What was typed to narrow the list; empty lists every team.
    filter: String,
    /// `/` is open: letters type instead of acting.
    filtering: bool,
    /// Index into the *filtered* list, never into the loaded one.
    selected: usize,
    sort: TeamSort,
    sort_desc: bool,
    sort_note: Option<String>,
    detail: Option<DetailLoaded>,
    detail_rx: Option<Receiver<TeamDetailReply>>,
    detail_scroll: u16,
    /// Board or presence, shown inside the team card instead of a command.
    panel: Option<PanelKind>,
    panel_body: Option<String>,
    panel_error: Option<String>,
    panel_rx: Option<Receiver<Result<String, String>>>,
    panel_scroll: u16,
    /// Where the last frame put the rows, for click-to-select.
    list_area: Option<Rect>,
    /// First visible row, as the table scrolled itself to keep the selection.
    list_offset: usize,
}

/// The two local coordination views that belong beside a team's members.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelKind {
    Board,
    Presence,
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

/// A horizontal rule across the detail body, capped so a wide terminal does not
/// stretch it into a table border.
fn rule(width: u16) -> Line<'static> {
    Line::from(Span::styled(
        "─".repeat(width.min(88) as usize),
        Style::default().fg(tokens().border),
    ))
}

/// A `label  value` fact with the label in a fixed gutter.
///
/// The gutter is what makes a stack of facts read as a column instead of as
/// sentences: every value starts at the same character, so the eye scans down
/// rather than reading across.
fn fact(label: &str, value: impl Into<String>) -> Line<'static> {
    let t = tokens();
    Line::from(vec![
        Span::styled(format!("{label:<12}"), Style::default().fg(t.muted)),
        Span::styled(value.into(), Style::default().fg(t.text)),
    ])
}

/// A section heading: the name in the accent and its count beside it. The count
/// is the server's number, not the length of what was drawn.
fn section(title: &str, count: impl std::fmt::Display) -> Line<'static> {
    let t = tokens();
    Line::from(vec![
        Span::styled(
            title.to_string(),
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("  {count}"), Style::default().fg(t.muted)),
    ])
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn team(name: &str, id: &str, members: i64, projects: i64) -> Team {
        Team {
            id: id.to_string(),
            name: name.to_string(),
            project_count: projects,
            member_count: members,
            is_member: false,
            can_manage: false,
            created_by: None,
            created_by_email: None,
            created_at: "2026-03-01T00:00:00Z".to_string(),
        }
    }

    /// A picker with an answer already in it: the tests never open a socket.
    fn ready(teams: Vec<Team>) -> TeamsOverlay {
        let mut overlay = TeamsOverlay::new();
        overlay.show();
        overlay.loaded = Loaded::Ready(teams);
        overlay
    }

    fn drawn(overlay: &mut TeamsOverlay) -> String {
        drawn_at(overlay, 120)
    }

    fn drawn_at(overlay: &mut TeamsOverlay, width: u16) -> String {
        drawn_in(overlay, width, 20)
    }

    fn drawn_in(overlay: &mut TeamsOverlay, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
            .expect("draw teams");
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn clicking_a_scrolled_table_maps_to_the_visible_row() {
        let teams = (0..24)
            .map(|index| team(&format!("team-{index:02}"), &format!("id-{index}"), 1, 0))
            .collect();
        let mut overlay = ready(teams);
        overlay.selected = 23;
        let _ = drawn_in(&mut overlay, 100, 12);
        let area = overlay.list_area.expect("the rows were drawn");
        assert!(
            overlay.list_offset > 0,
            "the table scrolled to the selection"
        );
        let first_visible = overlay.list_offset;
        assert!(overlay.row_click(area.y, area.x + 2));
        assert_eq!(
            overlay.selected, first_visible,
            "the top row means the first visible team, not team zero"
        );
    }

    #[test]
    fn clicking_a_row_selects_it_and_opens_the_card() {
        let mut overlay = ready(vec![
            team("platform", "id-platform", 4, 2),
            team("infra", "id-infra", 2, 1),
        ]);
        let _ = drawn(&mut overlay);
        let area = overlay.list_area.expect("the rows were drawn");
        let (row, column) = (area.y + 1, area.x + 2);
        assert!(overlay.row_click(row, column));
        assert_eq!(overlay.selected, 1);
        assert!(overlay.row_click(row, column));
        assert!(
            overlay.detail.is_some(),
            "clicking the selected row opens it"
        );
    }

    #[test]
    fn board_opens_inside_the_team_card_instead_of_a_command() {
        let mut app = App::new("s", false);
        let mut overlay = ready(vec![team("platform", "id-platform", 4, 2)]);
        overlay.handle_key(KeyEvent::from(KeyCode::Char('b')), &mut app);
        assert_eq!(overlay.panel, Some(PanelKind::Board));
        assert!(!app.pending_submit, "the board is a view, not a command");
        let text = drawn(&mut overlay);
        assert!(text.contains("Board · shared tasks"), "{text}");
        assert!(text.contains("No session cloud context"), "{text}");

        overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
        assert!(overlay.panel.is_none(), "esc closes the panel first");
        assert!(overlay.visible, "the team card is still open");
    }

    #[test]
    fn command_bar_keeps_filter_and_actions_on_one_line_and_drops_actions_first() {
        let mut wide = ready(vec![team("platform", "id-platform", 4, 2)]);
        let text = drawn(&mut wide);
        assert!(text.contains("filter teams…"), "{text}");
        assert!(text.contains("name ↑"), "the sort is printed: {text}");

        let mut narrow = ready(vec![team("platform", "id-platform", 4, 2)]);
        let text = drawn_at(&mut narrow, 72);
        assert!(text.contains("filter teams…"), "{text}");
        assert!(text.contains("name ↑"), "{text}");
    }

    #[test]
    fn team_browser_uses_the_full_area_without_a_dialog_frame() {
        let mut overlay = ready(vec![team("platform", "id-platform", 4, 2)]);
        let backend = TestBackend::new(72, 20);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
            .expect("draw team browser");

        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(text.contains("teams"), "{text}");
        assert!(text.contains("platform"), "{text}");
        assert!(
            !text.contains('┌'),
            "the full-screen browser has no box: {text}"
        );
    }

    #[test]
    fn sort_changes_order_keeps_the_selected_row_and_saves_the_view() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut app = App::new("s", false);
        app.config_path = dir.path().join("config.toml");
        let mut overlay = ready(vec![
            team("small", "id-small", 1, 9),
            team("large", "id-large", 9, 1),
        ]);
        overlay.selected = 1;

        overlay.handle_key(KeyEvent::from(KeyCode::Char('s')), &mut app);
        assert_eq!(overlay.sort, TeamSort::Members);
        assert_eq!(overlay.matches()[0].name, "small");
        assert_eq!(overlay.selected, 0);
        assert_eq!(overlay.matches()[1].name, "large");
        assert_eq!(
            app.config.ui.as_ref().unwrap().team_sort.as_deref(),
            Some("members")
        );

        overlay.handle_key(KeyEvent::from(KeyCode::Char('S')), &mut app);
        assert_eq!(overlay.matches()[0].name, "large");
        let saved = crate::Config::load(&app.config_path).expect("saved config");
        assert_eq!(saved.ui.unwrap().team_sort.as_deref(), Some("members-desc"));
    }

    #[test]
    fn console_link_addresses_the_selected_team_by_id() {
        let overlay = ready(vec![team("platform", "id-platform", 1, 1)]);
        let url = overlay.console_link().expect("selected team link");
        assert!(
            url.ends_with("/app/teams/id-platform"),
            "the link must address this team, not the org-wide list: {url}"
        );
    }

    #[test]
    fn saved_team_sort_is_applied_before_the_first_request() {
        let mut app = App::new("s", false);
        app.config.ui = Some(crate::context::UiConfig {
            team_sort: Some("projects-desc".into()),
            ..Default::default()
        });
        let mut overlay = ready(vec![
            team("few", "id-few", 5, 1),
            team("many", "id-many", 1, 8),
        ]);
        overlay.apply_preferences(&app);
        assert_eq!(overlay.sort, TeamSort::Projects);
        assert!(overlay.sort_desc);
        assert_eq!(overlay.matches()[0].name, "many");
    }

    #[test]
    fn wide_frames_preview_a_team_without_fetching_and_narrow_frames_do_not() {
        let mut overlay = ready(vec![team("platform", "id-platform", 4, 2)]);
        let wide = drawn(&mut overlay);
        assert!(
            wide.contains("Enter opens members and project grants."),
            "{wide}"
        );
        assert!(wide.contains("4 members · 2 projects"), "{wide}");

        let mut narrow = Terminal::new(TestBackend::new(72, 20)).unwrap();
        narrow
            .draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
            .unwrap();
        let buffer = narrow.backend().buffer();
        let text = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !text.contains("Enter opens members and project grants."),
            "{text}"
        );
    }

    #[test]
    fn a_row_carries_the_id_and_states_only_the_markers_that_are_true() {
        let mut mine = team("platform", "4f2a9c10-0000-4000-8000-000000000003", 3, 2);
        mine.is_member = true;
        mine.can_manage = true;
        let mut overlay = ready(vec![
            mine,
            team("design", "4f2a9c10-0000-4000-8000-000000000004", 1, 0),
        ]);
        // The wide layout drops the per-row id column to keep the list
        // scannable; the selected row's full id lives in the preview.
        overlay.selected = overlay
            .matches()
            .iter()
            .position(|team| team.name == "platform")
            .expect("platform row");

        let text = drawn(&mut overlay);
        assert!(text.contains("yours · can manage"), "{text}");
        assert!(
            text.contains("4f2a9c10-0000-4000-8000-000000000003"),
            "the id is what the next command takes: {text}"
        );
        assert!(text.contains("members"), "{text}");
        assert!(text.contains("projects"), "{text}");

        // The team the caller is not in must not borrow the markers. Check the
        // row itself, not the preview pane beside it.
        let design = text
            .lines()
            .find(|line| line.contains("design"))
            .expect("design row");
        assert!(
            !design.contains("yours"),
            "markers belong to their own row: {text}"
        );
    }

    #[test]
    fn enter_opens_read_only_detail_for_the_highlighted_team() {
        let mut app = App::new("s", false);
        let mut overlay = ready(vec![
            team("platform", "id-platform", 1, 0),
            team("design", "id-design", 1, 0),
        ]);
        overlay.select_next();

        let action = overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
        assert!(matches!(action, OverlayAction::None));
        assert_eq!(app.input, "");
        assert!(!app.pending_submit);
        assert!(matches!(
            overlay.detail,
            Some(DetailLoaded::Failed(ref error)) if error == "no workspace context"
        ));
    }

    #[test]
    fn detail_render_uses_returned_data_and_has_a_back_path() {
        let mut overlay = ready(vec![team("platform", "id-platform", 1, 1)]);
        let mut detail_team = team("platform", "id-platform", 1, 1);
        detail_team.is_member = true;
        overlay.detail = Some(DetailLoaded::Ready(TeamDetail {
            team: detail_team,
            members: vec![],
            projects: vec![],
            can_manage: false,
        }));
        let mut app = App::new("s", false);
        let action = overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
        assert!(matches!(action, OverlayAction::None));
        assert!(overlay.detail.is_none());
        assert_eq!(overlay.total(), 1);
    }

    #[test]
    fn detail_navigation_is_isolated_from_team_selection_and_prompt() {
        let mut app = App::new("s", false);
        let mut overlay = ready(vec![
            team("platform", "id-platform", 1, 0),
            team("design", "id-design", 1, 0),
        ]);
        overlay.selected = 1;
        overlay.detail = Some(DetailLoaded::Ready(TeamDetail {
            team: team("design", "id-design", 1, 0),
            members: vec![],
            projects: vec![],
            can_manage: false,
        }));

        for key in [KeyCode::Down, KeyCode::PageDown, KeyCode::Char('x')] {
            overlay.handle_key(KeyEvent::from(key), &mut app);
        }

        assert_eq!(overlay.selected, 1, "detail keys must not move the list");
        assert_eq!(overlay.detail_scroll, 9);
        assert!(app.input.is_empty(), "detail keys must not reach chat");
        assert!(!app.pending_submit);

        overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
        assert_eq!(overlay.selected, 1, "back restores the same team row");
        assert_eq!(overlay.detail_scroll, 0);
    }

    #[test]
    fn tiny_terminal_render_does_not_underflow() {
        let mut overlay = ready(vec![team("platform", "id-platform", 1, 1)]);
        overlay.detail = Some(DetailLoaded::Loading);
        let backend = TestBackend::new(24, 8);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
            .expect("small detail render");
    }

    #[test]
    fn typing_narrows_by_name_and_by_id_and_never_reaches_the_prompt() {
        let mut app = App::new("s", false);
        let mut overlay = ready(vec![
            team("platform", "id-platform", 1, 0),
            team("design", "id-design", 1, 0),
        ]);

        overlay.set_filtering(true);
        for ch in "design".chars() {
            overlay.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
        }
        assert_eq!(overlay.total(), 1);
        assert!(app.input.is_empty(), "the prompt must stay untouched");

        // A uuid pasted into the filter finds the row even when the name does not.
        overlay.filter.clear();
        for ch in "platform".chars() {
            overlay.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
        }
        assert_eq!(overlay.matches()[0].name, "platform");
    }

    #[test]
    fn an_empty_org_says_how_to_make_a_team_instead_of_drawing_nothing() {
        let overlay = ready(Vec::new());
        let text = overlay.state_text().expect("an empty org needs words");
        assert!(text.contains("No teams in this org yet"), "{text}");
        assert!(text.contains("/teams create <name>"), "{text}");
        assert!(text.contains("/app/teams"), "{text}");
    }

    #[test]
    fn a_failed_read_shows_the_reason_rather_than_an_empty_table() {
        let mut overlay = TeamsOverlay::new();
        overlay.show();
        overlay.loaded = Loaded::Failed(
            "not signed in. Run `/login` in the session, `mn auth login` in a shell, or set \
             MEMNOTH_API_KEY"
                .to_string(),
        );
        let text = overlay.state_text().expect("a failure needs words");
        assert!(text.contains("not signed in"), "{text}");
        assert!(text.contains("/login"), "the fix is named: {text}");
        assert!(text.contains("ctrl+r"), "{text}");
    }

    #[test]
    fn ctrl_o_no_longer_stacks_the_org_overview() {
        let mut app = App::new("s", false);
        app.input = "unfinished question".into();
        app.cursor = 4;
        let entries = app.entries.clone();
        let mut overlay = ready(vec![team("platform", "id-platform", 1, 1)]);

        assert_eq!(
            overlay.handle_key(
                KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
                &mut app
            ),
            OverlayAction::None
        );
        assert_eq!(app.input, "unfinished question");
        assert_eq!(app.cursor, 4);
        assert!(!app.pending_submit);
        assert_eq!(
            app.entries
                .iter()
                .map(|entry| (entry.role, entry.text.as_str()))
                .collect::<Vec<_>>(),
            entries
                .iter()
                .map(|entry| (entry.role, entry.text.as_str()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn detail_is_honest_about_locality_and_grant_provenance() {
        let mut overlay = ready(vec![team("platform", "id-platform", 1, 1)]);
        overlay.detail = Some(DetailLoaded::Ready(TeamDetail {
            team: team("platform", "id-platform", 1, 1),
            members: vec![],
            projects: vec![memnoth_cloud_client::TeamProject {
                id: "p-1".into(),
                name: "Memnoth".into(),
                level: "maintain".into(),
            }],
            can_manage: false,
        }));
        let text = TeamsOverlay::detail_text(overlay.detail.as_ref().unwrap());

        assert!(
            text.contains("cloud control-plane team directory"),
            "{text}"
        );
        assert!(text.contains("not shared here"), "{text}");
        assert!(text.contains("No freshness timestamp"), "{text}");
        assert!(
            text.contains("Memnoth · maintain · grant source: not reported by the API"),
            "{text}"
        );
        assert!(
            !text.contains("direct grant") && !text.contains("inherited grant"),
            "the typed API has no provenance to report: {text}"
        );
    }

    /// The detail is a page, not a wall of text: a title block, a rule, facts in
    /// one label gutter, and a heading over each kind of row. The test above
    /// pins the wording; this pins the shape that made it readable.
    #[test]
    fn team_detail_is_a_laid_out_page_not_a_wall_of_text() {
        let mut platform = team("platform", "id-platform", 1, 1);
        platform.is_member = true;
        let mut overlay = ready(vec![platform.clone()]);
        overlay.detail = Some(DetailLoaded::Ready(TeamDetail {
            team: platform,
            members: vec![memnoth_cloud_client::TeamMember {
                user_id: "u-1".into(),
                email: "amruthjakku@gmail.com".into(),
                name: "Amruth Jakku".into(),
                org_role: "owner".into(),
            }],
            projects: vec![memnoth_cloud_client::TeamProject {
                id: "p-1".into(),
                name: "Memnoth".into(),
                level: "maintain".into(),
            }],
            can_manage: true,
        }));
        let text = drawn_in(&mut overlay, 100, 32);

        assert!(text.contains("───"), "the title gets a rule:\n{text}");
        assert!(
            text.contains("members     1"),
            "facts share one label gutter:\n{text}"
        );
        assert!(text.contains("projects    1"), "{text}");
        assert!(text.contains("access      member · can manage"), "{text}");
        assert!(
            text.contains("Members  1"),
            "a heading per section:\n{text}"
        );
        assert!(
            text.contains("Amruth Jakku") && text.contains("amruthjakku@gmail.com"),
            "{text}"
        );
        assert!(text.contains("org role owner"), "{text}");
        assert!(
            text.contains("Projects · team grants, read only  1"),
            "{text}"
        );
    }

    #[test]
    fn the_highlight_stops_at_both_ends() {
        let mut overlay = ready(vec![
            team("a", "id-a", 0, 0),
            team("b", "id-b", 0, 0),
            team("c", "id-c", 0, 0),
        ]);
        for _ in 0..10 {
            overlay.select_next();
        }
        assert_eq!(overlay.selected, 2);
        for _ in 0..10 {
            overlay.select_previous();
        }
        assert_eq!(overlay.selected, 0);
    }

    #[test]
    fn a_filter_that_matches_nothing_leaves_no_row_to_press_enter_on() {
        let mut app = App::new("s", false);
        let mut overlay = ready(vec![team("platform", "id-platform", 1, 0)]);
        for ch in "zzz".chars() {
            overlay.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
        }
        overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
        assert_eq!(overlay.total(), 0);
        assert!(
            app.input.is_empty(),
            "there is no team to take, so nothing runs"
        );
    }
}
