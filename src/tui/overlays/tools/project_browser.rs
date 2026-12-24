//! Full-screen, read-only project browsing over the authorized `projects.list`
//! result. Assignment is a separate, explicit action (`u`).

use std::sync::mpsc::{self, Receiver};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use serde_json::Value;

use crate::tui::app::App;
use crate::tui::overlays::directory::{self, DirectoryTab};
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::{Tokens, tokens};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProjectSort {
    Name,
    Members,
    Repositories,
}

impl ProjectSort {
    const ALL: [Self; 3] = [Self::Name, Self::Members, Self::Repositories];

    fn label(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Members => "members",
            Self::Repositories => "repos",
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
            "repos" | "repositories" => Self::Repositories,
            _ => return None,
        };
        Some((sort, desc))
    }

    fn config_value(self, desc: bool) -> String {
        format!("{}{}", self.label(), if desc { "-desc" } else { "" })
    }

    fn indicator(self, desc: bool) -> &'static str {
        let _ = self;
        if desc { "↓" } else { "↑" }
    }
}

#[derive(Debug, Clone)]
struct Project {
    id: String,
    name: String,
    visibility: Option<String>,
    access: Option<String>,
    /// Direct/inherited provenance, when the control plane ever sends it. The
    /// current typed `ProjectInfo` has no such field, so these are `None` today.
    grant_source: Option<String>,
    grant_via: Option<String>,
    repos: Option<i64>,
    members: Option<i64>,
}

impl Project {
    fn from_value(value: &Value) -> Option<Self> {
        let id = value.get("id")?.as_str()?.to_owned();
        let name = value.get("name")?.as_str()?.to_owned();
        Some(Self {
            id,
            name,
            visibility: value
                .get("visibility")
                .and_then(Value::as_str)
                .map(str::to_owned),
            access: value
                .get("access_level")
                .and_then(Value::as_str)
                .map(str::to_owned),
            grant_source: value
                .get("grant_source")
                .and_then(Value::as_str)
                .map(str::to_owned),
            grant_via: value
                .get("grant_via")
                .and_then(Value::as_str)
                .map(str::to_owned),
            repos: value.get("repos").and_then(Value::as_i64),
            members: value.get("member_count").and_then(Value::as_i64),
        })
    }
}

/// How a grant's source is reported. The typed project API carries the
/// caller's *effective* level but no direct-vs-inherited provenance, so today
/// this always falls back to an honest "not reported by the API" line. The
/// shape is here so a future field is rendered instead of invented.
fn grant_source_text(source: Option<&str>, via: Option<&str>) -> String {
    match source {
        None => "not reported by the API".to_string(),
        Some("direct") => match via {
            Some(via) => format!("direct grant via {via}"),
            None => "direct grant".to_string(),
        },
        Some("inherited") => match via {
            Some(via) => format!("inherited grant via {via}"),
            None => "inherited grant".to_string(),
        },
        // An unrecognised source is a fact we cannot explain, not a chance to
        // guess that it was inherited.
        Some(_) => "grant could not be explained".to_string(),
    }
}

/// The `›` glyph marks the row the keys act on. The accent is only ever spent
/// on that focused actionable row; the glyph means focus never depends on the
/// accent surviving a NO_COLOR frame.
fn pointer_glyph(selected: bool) -> &'static str {
    if selected { "› " } else { "  " }
}

fn pointer_style(selected: bool, t: Tokens) -> Style {
    if selected {
        Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.muted)
    }
}

fn name_style(selected: bool, t: Tokens) -> Style {
    if selected {
        Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.muted)
    }
}

/// A full-screen list/detail view constructed from exactly the list command's
/// already-authorized response. It performs no fetch and no assignment on open.
#[derive(Debug)]
pub(crate) struct ProjectBrowserOverlay {
    visible: bool,
    projects: Vec<Project>,
    filter: String,
    /// `/` is open: letters type instead of acting.
    filtering: bool,
    selected: usize,
    scroll: usize,
    sort: ProjectSort,
    sort_desc: bool,
    sort_note: Option<String>,
    detail: bool,
    /// The result of the last in-place action, printed on the command bar.
    notice: Option<String>,
    /// Where the last frame put the rows, for click-to-select.
    list_area: Option<Rect>,
    /// A `projects file` request in flight. Filing is a network write, so it
    /// never runs on the frame thread.
    file_rx: Option<Receiver<Result<String, String>>>,
    file_session: Option<String>,
    /// What Esc returns to. "chat" when opened from `/projects`, "org" when
    /// opened in place from the organization overview. No global state: the
    /// label travels with the browser instance.
    esc_label: &'static str,
}

impl ProjectBrowserOverlay {
    pub(crate) fn from_answer(data: &Value) -> Option<Self> {
        let projects = data
            .get("projects")?
            .as_array()?
            .iter()
            .filter_map(Project::from_value)
            .collect::<Vec<_>>();
        // An empty org still belongs in the directory: the tab has an empty
        // state, and falling back to the old popover made `/projects` change
        // shape depending on how many rows the server returned.
        Some(Self {
            visible: true,
            projects,
            filter: String::new(),
            filtering: false,
            selected: 0,
            scroll: 0,
            sort: ProjectSort::Name,
            sort_desc: false,
            sort_note: None,
            detail: false,
            notice: None,
            list_area: None,
            file_rx: None,
            file_session: None,
            esc_label: "chat",
        })
    }

    /// Label the Esc hint for the screen that opened this browser. Used by the
    /// organization overview, which reuses this widget in place.
    pub(crate) fn returning_to(mut self, label: &'static str) -> Self {
        self.esc_label = label;
        self
    }

    fn matches(&self) -> Vec<usize> {
        let query = self.filter.to_lowercase();
        let mut matches = self
            .projects
            .iter()
            .enumerate()
            .filter(|(_, project)| {
                query.is_empty()
                    || project.name.to_lowercase().contains(&query)
                    || project.id.to_lowercase().contains(&query)
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        matches.sort_by(|left, right| {
            let left = &self.projects[*left];
            let right = &self.projects[*right];
            let ordering = match self.sort {
                ProjectSort::Name => left.name.to_lowercase().cmp(&right.name.to_lowercase()),
                ProjectSort::Members => {
                    left.members.unwrap_or(-1).cmp(&right.members.unwrap_or(-1))
                }
                ProjectSort::Repositories => {
                    left.repos.unwrap_or(-1).cmp(&right.repos.unwrap_or(-1))
                }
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

    /// Reapply a saved view when the directory opens.
    pub(crate) fn apply_preferences(&mut self, app: &App) {
        if let Some(raw) = app
            .config
            .ui
            .as_ref()
            .and_then(|ui| ui.project_sort.as_deref())
            .and_then(ProjectSort::from_config)
        {
            self.sort = raw.0;
            self.sort_desc = raw.1;
        }
    }

    /// Change the order, keep the selected project selected when it is still
    /// in the list, and save the choice. A read-only config leaves the order in
    /// force for this session and says so in the footer.
    fn set_sort(&mut self, app: &mut App, sort: ProjectSort, desc: bool) {
        let selected = self.selected_project().map(|project| project.id.clone());
        self.sort = sort;
        self.sort_desc = desc;
        self.selected = selected
            .and_then(|id| {
                self.matches()
                    .iter()
                    .position(|index| self.projects[*index].id == id)
            })
            .unwrap_or(0);
        self.scroll = 0;

        app.config.ui.get_or_insert_default().project_sort =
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
            self.sort.indicator(self.sort_desc)
        )
    }

    /// The console page for the highlighted project, addressed by id so the
    /// link cannot silently open whatever project the sidebar was scoped to.
    fn console_link(&self) -> Option<String> {
        self.selected_project()
            .map(|project| crate::context::console_url(&format!("projects/{}", project.id)))
    }

    fn copy_selected_id(&self, app: &mut App) {
        let Some(project) = self.selected_project() else {
            return;
        };
        match crate::auth::copy_to_clipboard(&project.id) {
            Ok(()) => app.notify(
                format!("Copied project id {}", project.id),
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
                "Opened project in the console".to_string(),
                std::time::Duration::from_secs(3),
            ),
            Err(error) => app.notify(
                format!("Could not open the console: {error:#}"),
                std::time::Duration::from_secs(4),
            ),
        }
    }

    /// The highlighted project's id, for the shared command menu's prefill.
    pub(crate) fn selected_id(&self) -> Option<&str> {
        self.selected_project().map(|project| project.id.as_str())
    }

    fn selected_project(&self) -> Option<&Project> {
        self.matches()
            .get(self.selected)
            .and_then(|index| self.projects.get(*index))
    }

    fn select(&mut self, next: usize, viewport: usize) {
        let count = self.matches().len();
        self.selected = next.min(count.saturating_sub(1));
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if viewport > 0 && self.selected >= self.scroll + viewport {
            self.scroll = self.selected + 1 - viewport;
        }
    }

    /// Assign this machine's sessions to the selected project without leaving
    /// the page.
    ///
    /// The list was read from the same org the write targets, so the id is
    /// already authorized. The old path wrote `/projects use <id>` into the
    /// composer and closed the page, which turned a selection into a command
    /// the person did not type.
    /// File the chat that is open right now under the selected project.
    ///
    /// This is the `projects file <current session>` case with both arguments
    /// already known: the selected row is the project and `app.name` is the
    /// session. It stays on the page and reports the server's answer.
    fn file_selected(&mut self, app: &mut App) {
        let Some(project) = self.selected_project() else {
            return;
        };
        let project_id = project.id.clone();
        let project_name = project.name.clone();
        let session = app.name.clone();
        if session.trim().is_empty() {
            self.notice = Some("this chat has no session id yet".to_string());
            return;
        }
        let Some(ctx) = app.ctx.clone() else {
            self.notice = Some("No session cloud context is available.".to_string());
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.file_rx = Some(rx);
        self.file_session = Some(session.clone());
        self.notice = Some(format!("filing {session} under {project_name}…"));
        std::thread::spawn(move || {
            let result = match crate::cloud::signed_in_client(&ctx) {
                Ok(client) => client
                    .assign_session(&session, Some(&project_id))
                    .map(|_| session.clone())
                    .map_err(|error| format!("{error:#}")),
                Err(error) => Err(format!("{error:#}")),
            };
            let _ = tx.send(result);
        });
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
        let index = self.scroll + usize::from(row - area.y);
        if index >= self.matches().len() {
            return false;
        }
        if self.selected == index {
            self.detail = true;
        } else {
            self.selected = index;
            self.detail = false;
        }
        true
    }

    fn use_selected(&mut self, app: &mut App) -> OverlayAction {
        let Some(project) = self.selected_project() else {
            return OverlayAction::None;
        };
        let id = project.id.clone();
        let name = project.name.clone();
        let Some(ctx) = app.ctx.as_ref() else {
            self.notice = Some("No session cloud context is available.".to_string());
            return OverlayAction::None;
        };
        match crate::projects::set_project(ctx, Some(id.clone())) {
            Ok(_) => {
                self.notice = Some(format!("filing under {name}"));
                app.notify(
                    format!("Sessions from this machine are now filed under {name} ({id})"),
                    std::time::Duration::from_secs(5),
                );
            }
            Err(error) => {
                self.notice = Some(format!("could not set the project: {error:#}"));
            }
        }
        OverlayAction::None
    }

    fn detail_lines(project: &Project) -> Vec<Line<'static>> {
        let t = tokens();
        let mut lines = vec![Line::from(Span::styled(
            project.name.clone(),
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        ))];
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled("id  ", Style::default().fg(t.muted)),
            Span::styled(project.id.clone(), Style::default().fg(t.text)),
        ]));
        for (label, value) in [
            ("visibility", project.visibility.clone()),
            ("repositories", project.repos.map(|n| n.to_string())),
            ("members", project.members.map(|n| n.to_string())),
        ] {
            if let Some(value) = value {
                lines.push(Line::from(vec![
                    Span::styled(format!("{label}  "), Style::default().fg(t.muted)),
                    Span::styled(value, Style::default().fg(t.text)),
                ]));
            }
        }
        // Read-only effective access. `access_level` is returned by the API and
        // is the caller's effective level; direct-vs-inherited provenance is
        // not, so it gets an honest fallback rather than a guess.
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled("effective access   ", Style::default().fg(t.muted)),
            Span::styled(
                project
                    .access
                    .clone()
                    .unwrap_or_else(|| "not reported by the API".to_string()),
                Style::default().fg(t.text),
            ),
        ]));
        lines.push(Line::from(vec![
            Span::styled("grant source  ", Style::default().fg(t.muted)),
            Span::styled(
                grant_source_text(
                    project.grant_source.as_deref(),
                    project.grant_via.as_deref(),
                ),
                Style::default().fg(t.text),
            ),
        ]));
        lines
    }
}

impl Overlay for ProjectBrowserOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Popover
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn set_filtering(&mut self, on: bool) {
        self.filtering = on;
    }

    fn on_tick(&mut self, app: &mut App) {
        let Some(rx) = self.file_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(session)) => {
                let under = self
                    .selected_project()
                    .map(|project| project.name.clone())
                    .unwrap_or_else(|| "the selected project".to_string());
                self.notice = Some(format!("filed {session}"));
                self.file_session = None;
                app.notify(
                    format!("Filed {session} under {under}"),
                    std::time::Duration::from_secs(5),
                );
            }
            Ok(Err(error)) => {
                self.notice = Some(format!("could not file the chat: {error}"));
                self.file_session = None;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.notice = Some("the file request ended without an answer".to_string());
                self.file_session = None;
            }
            Err(mpsc::TryRecvError::Empty) => self.file_rx = Some(rx),
        }
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        // One letter, one verb. The directory only forwards letters while `/`
        // is filtering, so these never steal a typed character.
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
                KeyCode::Char('u') => return self.use_selected(app),
                KeyCode::Char('f') => {
                    self.file_selected(app);
                    return OverlayAction::None;
                }
                _ => {}
            }
        }
        if self.detail {
            return match key.code {
                KeyCode::Esc | KeyCode::Backspace => {
                    self.detail = false;
                    OverlayAction::None
                }
                _ => OverlayAction::None,
            };
        }

        match key.code {
            KeyCode::Esc => OverlayAction::Close,
            KeyCode::Enter => {
                if self.selected_project().is_some() {
                    self.detail = true;
                }
                OverlayAction::None
            }
            KeyCode::Up => {
                self.select(self.selected.saturating_sub(1), 0);
                OverlayAction::None
            }
            KeyCode::Down => {
                self.select(self.selected.saturating_add(1), 0);
                OverlayAction::None
            }
            KeyCode::PageUp => {
                self.select(self.selected.saturating_sub(10), 0);
                OverlayAction::None
            }
            KeyCode::PageDown => {
                self.select(self.selected.saturating_add(10), 0);
                OverlayAction::None
            }
            KeyCode::Home => {
                self.selected = 0;
                self.scroll = 0;
                OverlayAction::None
            }
            KeyCode::End => {
                self.selected = self.matches().len().saturating_sub(1);
                OverlayAction::None
            }
            KeyCode::Backspace => {
                self.filter.pop();
                self.selected = 0;
                self.scroll = 0;
                OverlayAction::None
            }
            KeyCode::Char(ch) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.filter.push(ch);
                self.selected = 0;
                self.scroll = 0;
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible || area.width < 24 || area.height < 7 {
            return;
        }
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        frame.render_widget(Block::default().borders(Borders::NONE), area);
        let t = tokens();
        let shown = self.matches().len();
        let position = if shown == 0 {
            0
        } else {
            self.selected.min(shown - 1) + 1
        };
        let context = if self.filter.is_empty() {
            format!(
                "{position}/{} listed · {}",
                self.projects.len(),
                self.sort_context()
            )
        } else {
            format!(
                "{position}/{shown} of {} listed · {}",
                self.projects.len(),
                self.sort_context()
            )
        };
        let body = directory::render_header(frame, area, DirectoryTab::Projects, &context);

        if self.detail {
            if let Some(project) = self.selected_project() {
                frame.render_widget(
                    Paragraph::new(Self::detail_lines(project)).wrap(Wrap { trim: true }),
                    body,
                );
            }
            return;
        }

        directory::render_command_bar(
            frame,
            Rect::new(body.x, body.y, body.width, 1),
            "filter projects… (press /)",
            &self.filter,
            self.notice.as_deref().unwrap_or(""),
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
        let body_area = Rect::new(
            body.x,
            body.y + 2,
            body.width,
            body.height.saturating_sub(2),
        );
        // Research on master-detail layouts: a side preview is the highest
        // leverage when the list has five or fewer important columns and the
        // detail is small. Below the breakpoint, Enter keeps the drill-down.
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
        self.list_area = Some(list_area);
        let matches = self.matches();
        let visible = list_area.height as usize;
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if visible > 0 && self.selected >= self.scroll + visible {
            self.scroll = self.selected + 1 - visible;
        }
        if matches.is_empty() {
            frame.render_widget(
                Paragraph::new(if self.filter.is_empty() {
                    "No project rows were returned."
                } else {
                    "No projects match this filter. Clear the search with Backspace."
                })
                .style(Style::default().fg(t.muted)),
                list_area,
            );
            if let Some(preview) = preview_area {
                frame.render_widget(
                    Paragraph::new("No project selected.").style(Style::default().fg(t.muted)),
                    preview,
                );
            }
            return;
        }
        let lines = matches
            .iter()
            .enumerate()
            .skip(self.scroll)
            .take(visible)
            .map(|(visible_index, index)| {
                let project = &self.projects[*index];
                let selected = visible_index + self.scroll == self.selected;
                let mut facts = Vec::new();
                if let Some(visibility) = &project.visibility {
                    facts.push(visibility.clone());
                }
                if let Some(access) = &project.access {
                    facts.push(access.clone());
                }
                if let Some(repos) = project.repos {
                    facts.push(format!("{repos} repos"));
                }
                if let Some(members) = project.members {
                    facts.push(format!("{members} members"));
                }
                let detail = facts.join(" · ");
                let mut spans = vec![
                    Span::styled(pointer_glyph(selected), pointer_style(selected, t)),
                    Span::styled(project.name.clone(), name_style(selected, t)),
                ];
                if !detail.is_empty() {
                    spans.push(Span::styled(
                        format!("   {detail}"),
                        Style::default().fg(t.muted),
                    ));
                }
                Line::from(spans)
            })
            .collect::<Vec<_>>();
        // One screen line per row, clipped rather than wrapped: a wrapped row
        // would move every click target below it and the hit test would lie.
        frame.render_widget(Paragraph::new(lines), list_area);
        if let (Some(preview), Some(project)) = (preview_area, self.selected_project()) {
            frame.render_widget(
                Paragraph::new(Self::detail_lines(project)).wrap(Wrap { trim: true }),
                preview,
            );
        }
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("/", "filter projects by name or id"),
            (
                "enter",
                "inspect the selected project; does not change assignment",
            ),
            ("n", "create a project"),
            ("r / x", "rename / delete the selected project"),
            ("u / f", "use the selected project / file a session"),
            ("a", "sessions no project has claimed yet"),
            ("y", "copy the selected project id"),
            ("o", "open the selected project in the console"),
            ("s / shift+s", "change sort key / reverse direction"),
            ("tab", "switch directory tab"),
            ("esc", "return to chat"),
        ]
    }
}

#[cfg(test)]
mod tests;
