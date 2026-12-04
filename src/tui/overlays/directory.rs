//! One shell for the cloud directory: Projects, Teams and Organization.
//!
//! The three screens are tabs of the same place, not three dialogs that happen
//! to know about each other. The active tab is bracketed, so the state is legible
//! without colour; `Tab` / `Shift+Tab` cycle and `1` / `2` / `3` jump. The
//! per-tab filter and cursor live on this overlay, so switching tabs never
//! throws away where the person was.
//!
//! Each tab keeps its own fetch and detail state. A hidden tab still drains its
//! worker reply in `on_tick`; the answer belongs to the request that started it.

use std::sync::mpsc::{self, Receiver};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use memnoth_cloud_client::ProjectsResponse;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use crate::context::AppContext;
use crate::tui::app::App;
use crate::tui::overlays::directory_actions::{ActionMenu, MenuContext};
use crate::tui::overlays::organization::OrganizationOverlay;
use crate::tui::overlays::project_browser::ProjectBrowserOverlay;
use crate::tui::overlays::teams::TeamsOverlay;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

type ProjectsReply = Result<ProjectsResponse, String>;

/// The three views of one cloud directory, in tab order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DirectoryTab {
    Projects,
    Teams,
    Organization,
}

impl DirectoryTab {
    pub(crate) const ALL: [Self; 3] = [Self::Projects, Self::Teams, Self::Organization];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Projects => "Projects",
            Self::Teams => "Teams",
            Self::Organization => "Organization",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Projects => 0,
            Self::Teams => 1,
            Self::Organization => 2,
        }
    }

    fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    fn previous(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    /// A key that changes tabs, or `None` when the key belongs to the tab.
    ///
    /// Bare letters stay free for the filter. `Ctrl+T` and `Ctrl+O` are the
    /// aliases people already have in their hands; `Ctrl+P` names the remaining
    /// sibling.
    fn from_key(key: KeyEvent, current: Self) -> Option<Self> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Tab if !ctrl && !alt => Some(current.next()),
            KeyCode::BackTab => Some(current.previous()),
            // Bare digits belong to the filter: team and project ids contain
            // them. Alt keeps a direct jump without stealing a typed character.
            KeyCode::Char('1') if alt => Some(Self::Projects),
            KeyCode::Char('2') if alt => Some(Self::Teams),
            KeyCode::Char('3') if alt => Some(Self::Organization),
            KeyCode::Char('p') if ctrl => Some(Self::Projects),
            KeyCode::Char('t') if ctrl => Some(Self::Teams),
            KeyCode::Char('o') if ctrl => Some(Self::Organization),
            _ => None,
        }
    }
}

/// Shared chrome: the breadcrumb and the tab strip. Returns the area the body
/// may use; the footer stays on the last line of `area`.
pub(crate) fn render_header(
    frame: &mut Frame,
    area: Rect,
    active: DirectoryTab,
    right: &str,
) -> Rect {
    if area.width < 24 || area.height < 7 {
        return Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1));
    }
    let x = area.x.saturating_add(2);
    let width = area.width.saturating_sub(4);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "memnoth / directory",
            Style::default().fg(tokens().muted),
        ))),
        Rect::new(x, area.y, width, 1),
    );

    let mut spans = Vec::new();
    for (index, tab) in DirectoryTab::ALL.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled("  ", Style::default()));
        }
        if *tab == active {
            spans.push(Span::styled(
                format!("[ {} ]", tab.label()),
                Style::default()
                    .fg(tokens().accent)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            spans.push(Span::styled(
                format!(" {} ", tab.label()),
                Style::default().fg(tokens().muted),
            ));
        }
    }
    let tab_width = spans
        .iter()
        .map(|span| span.content.chars().count())
        .sum::<usize>();
    let right_width = right
        .chars()
        .count()
        .min(usize::from(width).saturating_sub(tab_width + 2));
    let row = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(u16::try_from(right_width).unwrap_or(u16::MAX)),
    ])
    .split(Rect::new(x, area.y + 1, width, 1));
    frame.render_widget(Paragraph::new(Line::from(spans)), row[0]);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            right.to_string(),
            Style::default().fg(tokens().muted),
        )))
        .alignment(Alignment::Right),
        row[1],
    );

    let reserved = if area.height >= MIN_HEIGHT_WITH_CONTROLS {
        4 + ACTION_ROWS
    } else {
        4
    };
    Rect::new(x, area.y + 3, width, area.height.saturating_sub(reserved))
}

/// Rows reserved above the footer for the page's own controls. They are part of
/// the page, not a palette: every verb is visible before any key is pressed.
pub(crate) const ACTION_ROWS: u16 = 6;

/// Below this height the six-row controls strip would cost more body than the
/// page can spare. A short terminal keeps the compact footer instead.
pub(crate) const MIN_HEIGHT_WITH_CONTROLS: u16 = 24;

/// The controls a tab shows on its own page: key, label, and the exact command
/// and usage the menu registry knows. One table feeds the labels, the keyboard,
/// and the pointer, so a click cannot land on a different verb than its row.
pub(crate) fn shortcut_rows(
    tab: DirectoryTab,
) -> &'static [(&'static str, &'static str, &'static str, &'static str)] {
    match tab {
        DirectoryTab::Projects => &[
            (
                "Alt+C",
                "new project",
                "projects create",
                "create <name> [--visibility org|restricted]",
            ),
            (
                "Alt+E",
                "rename selected",
                "projects rename",
                "rename <id> <name>",
            ),
            (
                "Alt+X",
                "delete selected",
                "projects delete",
                "delete <id> --yes",
            ),
            ("Alt+U", "use selected", "projects use", "use <id>"),
            (
                "Alt+F",
                "file a session",
                "projects file",
                "file <session> [--project <id>]",
            ),
            (
                "Alt+A",
                "unassigned queue",
                "projects unassigned",
                "unassigned",
            ),
        ],
        DirectoryTab::Teams => &[
            ("Alt+C", "new team", "teams create", "create <name>"),
            (
                "Alt+J",
                "join with an invite code",
                "teams join",
                "join <code>",
            ),
            (
                "Alt+B",
                "shared board",
                "teams tasks",
                "tasks [--pending] [--in-progress] [--done]",
            ),
            (
                "Alt+P",
                "live presence",
                "teams presence",
                "presence [--stale] [--sync]",
            ),
        ],
        DirectoryTab::Organization => &[
            (
                "Alt+E",
                "rename organization",
                "org rename",
                "rename <name>",
            ),
            (
                "Alt+I",
                "invite someone",
                "org invite",
                "invite [email] [--role <role>]",
            ),
            (
                "Alt+A",
                "add a member",
                "org add-member",
                "add-member <email> [--role owner|admin|member]",
            ),
            (
                "Alt+S",
                "change a role",
                "org set-role",
                "set-role <user-id> <role>",
            ),
            (
                "Alt+X",
                "remove a member",
                "org remove-member",
                "remove-member <user-id>",
            ),
            (
                "Alt+W",
                "withdraw an invite",
                "org withdraw",
                "withdraw <id>",
            ),
            ("Alt+U", "seat usage", "org seats", "seats"),
            ("Alt+Y", "SSO status", "org sso", "sso"),
            (
                "Alt+N",
                "set the vault namespace",
                "org namespace set",
                "namespace set <name>",
            ),
        ],
    }
}

/// Draw the visible controls strip above the footer.
pub(crate) fn render_actions(frame: &mut Frame, area: Rect, tab: DirectoryTab) {
    if area.height < MIN_HEIGHT_WITH_CONTROLS {
        return;
    }
    let t = tokens();
    let top = area.bottom().saturating_sub(1 + ACTION_ROWS);
    let entries = shortcut_rows(tab);
    let per_line = if area.width >= 80 { 2 } else { 1 };
    let shown = if per_line == 1 {
        &entries[..entries.len().min(4)]
    } else {
        entries
    };
    let mut lines = vec![Line::from(Span::styled(
        "CONTROLS · alt+key or click",
        Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
    ))];
    for chunk in shown.chunks(per_line) {
        let mut spans = Vec::new();
        for (index, (key, label, _, _)) in chunk.iter().enumerate() {
            if index > 0 {
                spans.push(Span::styled("  ·  ", Style::default().fg(t.muted)));
            }
            spans.push(Span::styled(
                format!("{key} "),
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(
                (*label).to_string(),
                Style::default().fg(t.text),
            ));
        }
        lines.push(Line::from(spans));
    }
    let strip = Rect::new(area.x, top, area.width, ACTION_ROWS);
    frame.render_widget(Clear, strip);
    frame.render_widget(
        Paragraph::new(lines),
        Rect::new(
            strip.x + 1,
            strip.y,
            strip.width.saturating_sub(1),
            strip.height,
        ),
    );
}

/// The one footer grammar, so a tab never invents its own key vocabulary.
pub(crate) fn render_footer(frame: &mut Frame, area: Rect, text: &str) {
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            text.to_string(),
            Style::default().fg(tokens().muted),
        ))),
        Rect::new(
            area.x.saturating_add(2),
            area.bottom().saturating_sub(1),
            area.width.saturating_sub(4),
            1,
        ),
    );
}

/// One line for the focused filter and the actions that act on the highlighted
/// row. The filter keeps the left edge; actions are secondary and disappear
/// before the filter is squeezed on a narrow terminal.
pub(crate) fn render_command_bar(
    frame: &mut Frame,
    area: Rect,
    placeholder: &str,
    filter: &str,
    actions: &str,
) {
    if area.width < 12 {
        return;
    }
    let t = tokens();
    let mut left = area;
    if !actions.is_empty() {
        let actions_width = u16::try_from(actions.chars().count()).unwrap_or(u16::MAX);
        if area.width >= actions_width.saturating_add(24) {
            let row = Layout::horizontal([Constraint::Min(0), Constraint::Length(actions_width)])
                .split(area);
            left = row[0];
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    actions.to_string(),
                    Style::default().fg(t.muted),
                )))
                .alignment(Alignment::Right),
                row[1],
            );
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "/ ",
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if filter.is_empty() {
                    placeholder.to_string()
                } else {
                    filter.to_string()
                },
                if filter.is_empty() {
                    Style::default().fg(t.muted)
                } else {
                    Style::default().fg(t.text)
                },
            ),
        ])),
        left,
    );
}

/// The tabbed directory. The three member overlays keep their existing fetch,
/// detail and filter logic; this type owns which one is on screen and how their
/// chrome is named.
#[derive(Debug)]
pub(crate) struct DirectoryOverlay {
    visible: bool,
    tab: DirectoryTab,
    ctx: Option<AppContext>,
    projects: Option<ProjectBrowserOverlay>,
    projects_rx: Option<Receiver<ProjectsReply>>,
    projects_error: Option<String>,
    teams: Option<TeamsOverlay>,
    organization: Option<OrganizationOverlay>,
    /// The page's controls, opened with an `Alt` shortcut or a mouse click.
    commands: ActionMenu,
    /// The last frame's rectangle, so a click can be resolved against the tab
    /// strip that was actually drawn.
    area: Rect,
}

impl DirectoryOverlay {
    /// The control under a pointer position, using the same layout
    /// `render_actions` drew. A click and the label it lands on agree.
    fn control_at(&self, column: u16, row: u16) -> Option<(&'static str, &'static str)> {
        if self.area.height < MIN_HEIGHT_WITH_CONTROLS {
            return None;
        }
        let top = self.area.bottom().saturating_sub(1 + ACTION_ROWS);
        if row <= top || row >= top + ACTION_ROWS {
            return None;
        }
        let entries = shortcut_rows(self.tab);
        let per_line = if self.area.width >= 80 { 2 } else { 1 };
        let shown = if per_line == 1 {
            &entries[..entries.len().min(4)]
        } else {
            entries
        };
        let line = usize::from(row - top - 1);
        let cell = self.area.width.saturating_sub(1) / per_line as u16;
        if cell == 0 || column < self.area.x + 1 {
            return None;
        }
        let column_index = usize::from((column - self.area.x - 1) / cell).min(per_line - 1);
        shown
            .get(line * per_line + column_index)
            .map(|(_, _, command, usage)| (*command, *usage))
    }

    /// Run one of the controls printed on the page. `Alt` keeps these out of
    /// the filter, which owns every bare letter; there is no palette chord to
    /// collide with an IDE.
    fn shortcut(&mut self, key: KeyEvent, app: &mut App) -> Option<OverlayAction> {
        if !key.modifiers.contains(KeyModifiers::ALT) {
            return None;
        }
        let KeyCode::Char(ch) = key.code else {
            return None;
        };
        let entries = shortcut_rows(self.tab);
        let (command, usage) = entries.iter().find_map(|(key, _, command, usage)| {
            let alt = key.strip_prefix("Alt+")?;
            alt.chars()
                .next()
                .filter(|letter| letter.eq_ignore_ascii_case(&ch))
                .map(|_| (*command, *usage))
        })?;
        let ctx = self.menu_context();
        Some(self.commands.begin(self.tab, command, usage, &ctx, app))
    }

    /// Open `/projects` on the answer already authorized by the command.
    pub(crate) fn with_projects(projects: ProjectBrowserOverlay) -> Self {
        Self {
            visible: true,
            tab: DirectoryTab::Projects,
            ctx: None,
            projects: Some(projects),
            projects_rx: None,
            projects_error: None,
            teams: None,
            organization: None,
            commands: ActionMenu::default(),
            area: Rect::default(),
        }
    }

    /// Open `/teams` on its tab; Projects and Organization load on first visit.
    pub(crate) fn teams() -> Self {
        Self::new(DirectoryTab::Teams)
    }

    /// Open `/teams` with the rows the command already fetched.
    pub(crate) fn with_teams(mut teams: TeamsOverlay) -> Self {
        teams.show();
        let mut directory = Self::new(DirectoryTab::Teams);
        directory.visible = true;
        directory.teams = Some(teams);
        directory
    }

    /// Open `/org` on its tab; Projects and Teams load on first visit.
    pub(crate) fn organization() -> Self {
        Self::new(DirectoryTab::Organization)
    }

    /// Open the directory on `tab` with no rows yet.
    ///
    /// This is the answer when the list verb itself failed: `/projects` and
    /// `/teams` used to leave a raw `network error` in the transcript and no
    /// page, while `/org` always opened the tabbed directory and reported the
    /// failure inside it. The tab fetches on open and says what went wrong with
    /// `Ctrl+R` to try again, so an unreachable plane still lands the person on
    /// the page they asked for.
    pub(crate) fn opening(tab: DirectoryTab) -> Self {
        Self::new(tab)
    }

    fn new(tab: DirectoryTab) -> Self {
        Self {
            visible: false,
            tab,
            ctx: None,
            projects: None,
            projects_rx: None,
            projects_error: None,
            teams: None,
            organization: None,
            commands: ActionMenu::default(),
            area: Rect::default(),
        }
    }

    /// The ids the open tabs already know, so a menu prompt can fill them in.
    fn menu_context(&self) -> MenuContext {
        MenuContext {
            project: self
                .projects
                .as_ref()
                .and_then(ProjectBrowserOverlay::selected_id)
                .map(str::to_string),
            team: self
                .teams
                .as_ref()
                .and_then(TeamsOverlay::selected_id)
                .map(str::to_string),
        }
    }

    /// Draw the command menu above whatever the active tab just painted.
    fn render_commands(&mut self, frame: &mut Frame, area: Rect) {
        if !self.commands.is_open() {
            return;
        }
        let ctx = self.menu_context();
        self.commands.render(frame, area, self.tab, &ctx);
    }

    fn load_projects(&mut self) {
        let Some(ctx) = self.ctx.clone() else {
            self.projects_error = Some("No session cloud context is available.".to_string());
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.projects_rx = Some(rx);
        self.projects_error = None;
        std::thread::spawn(move || {
            let answer = match crate::cloud::signed_in_client(&ctx) {
                Ok(client) => client.projects().map_err(|error| format!("{error:#}")),
                Err(error) => Err(format!("{error:#}")),
            };
            let _ = tx.send(answer);
        });
    }

    /// Make `tab` the visible one, building its overlay the first time.
    fn ensure(&mut self, tab: DirectoryTab, app: &mut App) {
        self.tab = tab;
        match tab {
            DirectoryTab::Projects => {
                if self.projects.is_none() && self.projects_rx.is_none() {
                    self.load_projects();
                }
            }
            DirectoryTab::Teams => {
                if self.teams.is_none() {
                    let mut teams = TeamsOverlay::new();
                    teams.show();
                    teams.on_open(app);
                    self.teams = Some(teams);
                }
            }
            DirectoryTab::Organization => {
                if self.organization.is_none() {
                    let mut org = OrganizationOverlay::new();
                    org.show();
                    org.on_open(app);
                    self.organization = Some(org);
                }
            }
        }
    }

    fn active_placeholder(&self) -> Option<String> {
        if self.tab != DirectoryTab::Projects || self.projects.is_some() {
            return None;
        }
        if let Some(error) = &self.projects_error {
            return Some(format!(
                "Projects unavailable\n\n{error}\n\nCtrl+R to try again"
            ));
        }
        Some("reading the org's projects…".to_string())
    }

    /// Resolve a click against the tab strip drawn on the last frame.
    fn tab_at(&self, column: u16, row: u16) -> Option<DirectoryTab> {
        if row != self.area.y.saturating_add(1) {
            return None;
        }
        let mut x = self.area.x.saturating_add(2);
        for (index, tab) in DirectoryTab::ALL.iter().enumerate() {
            if index > 0 {
                x = x.saturating_add(2);
            }
            let width = if *tab == self.tab {
                format!("[ {} ]", tab.label()).chars().count()
            } else {
                format!(" {} ", tab.label()).chars().count()
            };
            let width = u16::try_from(width).unwrap_or(u16::MAX);
            if column >= x && column < x.saturating_add(width) {
                return Some(*tab);
            }
            x = x.saturating_add(width);
        }
        None
    }
}

impl Overlay for DirectoryOverlay {
    fn kind(&self) -> OverlayKind {
        match self.tab {
            DirectoryTab::Projects => OverlayKind::Popover,
            DirectoryTab::Teams => OverlayKind::Teams,
            DirectoryTab::Organization => OverlayKind::Organization,
        }
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
    }

    fn on_open(&mut self, app: &mut App) {
        self.ctx = app.ctx.clone();
        self.commands.close();
        if let Some(projects) = self.projects.as_mut() {
            projects.apply_preferences(app);
        }
        // A tab opened from an answer has its rows already; attach the session
        // context (for team detail) and the saved sort without refetching.
        if let Some(teams) = self.teams.as_mut() {
            teams.attach(app);
        }
        self.ensure(self.tab, app);
    }

    fn on_tick(&mut self, app: &mut App) {
        if let Some(rx) = self.projects_rx.take() {
            match rx.try_recv() {
                Ok(Ok(response)) => {
                    let answer = serde_json::to_value(response)
                        .map_err(|error| format!("could not read the projects answer: {error:#}"));
                    match answer
                        .ok()
                        .and_then(|value| ProjectBrowserOverlay::from_answer(&value))
                    {
                        Some(mut browser) => {
                            browser.apply_preferences(app);
                            self.projects = Some(browser);
                        }
                        None => {
                            self.projects_error =
                                Some("The cloud API returned no project rows.".to_string());
                        }
                    }
                }
                Ok(Err(error)) => self.projects_error = Some(error),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.projects_error =
                        Some("The project request ended without a response.".to_string());
                }
                Err(mpsc::TryRecvError::Empty) => self.projects_rx = Some(rx),
            }
        }
        if let Some(teams) = self.teams.as_mut() {
            teams.on_tick(app);
        }
        if let Some(org) = self.organization.as_mut() {
            org.on_tick(app);
        }
    }

    fn hide(&mut self) {
        self.visible = false;
        if let Some(projects) = self.projects.as_mut() {
            projects.hide();
        }
        if let Some(teams) = self.teams.as_mut() {
            teams.hide();
        }
        if let Some(org) = self.organization.as_mut() {
            org.hide();
        }
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        if self.commands.is_open() {
            let ctx = self.menu_context();
            return self.commands.handle_key(key, &ctx, app);
        }
        if let Some(action) = self.shortcut(key, app) {
            return action;
        }
        if let Some(tab) = DirectoryTab::from_key(key, self.tab) {
            if tab != self.tab {
                self.ensure(tab, app);
            }
            return OverlayAction::None;
        }

        match self.tab {
            DirectoryTab::Projects => match self.projects.as_mut() {
                Some(projects) => match projects.handle_key(key, app) {
                    OverlayAction::Close => OverlayAction::Close,
                    other => other,
                },
                None => match key.code {
                    KeyCode::Esc => OverlayAction::Close,
                    KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.projects_error = None;
                        self.load_projects();
                        OverlayAction::None
                    }
                    _ => OverlayAction::None,
                },
            },
            DirectoryTab::Teams => match self.teams.as_mut() {
                Some(teams) => match teams.handle_key(key, app) {
                    OverlayAction::Close => OverlayAction::Close,
                    other => other,
                },
                None => OverlayAction::None,
            },
            DirectoryTab::Organization => match self.organization.as_mut() {
                Some(org) => match org.handle_key(key, app) {
                    OverlayAction::Close => OverlayAction::Close,
                    other => other,
                },
                None => OverlayAction::None,
            },
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            // The controls strip is part of the page, so clicking a verb is as
            // direct as clicking a tab. A pointer is also the way to use this
            // page when a terminal reserves Alt chords for the host.
            if let Some((command, usage)) = self.control_at(mouse.column, mouse.row) {
                let ctx = self.menu_context();
                return self.commands.begin(self.tab, command, usage, &ctx, app);
            }
            if let Some(tab) = self.tab_at(mouse.column, mouse.row)
                && tab != self.tab
            {
                self.ensure(tab, app);
            }
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        if !self.visible || area.width < 24 || area.height < 7 {
            return;
        }
        self.area = area;
        let active = match self.tab {
            DirectoryTab::Projects => self.projects.as_mut().map(|projects| {
                projects.render(frame, area, app);
            }),
            DirectoryTab::Teams => self.teams.as_mut().map(|teams| {
                teams.render(frame, area, app);
            }),
            DirectoryTab::Organization => self.organization.as_mut().map(|org| {
                org.render(frame, area, app);
            }),
        };
        if active.is_some() {
            render_actions(frame, area, self.tab);
            self.render_commands(frame, area);
            return;
        }

        let right = match self.tab {
            DirectoryTab::Projects if self.projects_rx.is_some() => "loading",
            DirectoryTab::Projects if self.projects_error.is_some() => "unavailable",
            _ => "read only",
        };
        frame.render_widget(Clear, area);
        let body = render_header(frame, area, self.tab, right);
        if let Some(text) = self.active_placeholder() {
            frame.render_widget(
                Paragraph::new(text).wrap(ratatui::widgets::Wrap { trim: true }),
                body,
            );
        }
        render_footer(
            frame,
            area,
            "Alt shortcuts above · Ctrl+R retry · Tab switch tabs · Esc chat",
        );
        render_actions(frame, area, self.tab);
        self.render_commands(frame, area);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        let mut help = match self.tab {
            DirectoryTab::Projects => self
                .projects
                .as_ref()
                .map(|projects| projects.help_text())
                .unwrap_or_default(),
            DirectoryTab::Teams => self
                .teams
                .as_ref()
                .map(|teams| teams.help_text())
                .unwrap_or_default(),
            DirectoryTab::Organization => self
                .organization
                .as_ref()
                .map(|org| org.help_text())
                .unwrap_or_default(),
        };
        help.push(("tab / shift-tab", "switch directory tab"));
        help.push(("alt+1 / 2 / 3", "jump to projects, teams, organization"));
        help.push(("ctrl+p / t / o", "jump to projects, teams, organization"));
        help.push(("alt+key", "run a control printed on this page"));
        help.extend(self.commands.help_text());
        help
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use memnoth_cloud_client::ProjectInfo;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use serde_json::json;
    use std::sync::mpsc;

    fn directory() -> DirectoryOverlay {
        let browser = ProjectBrowserOverlay::from_answer(&json!({"projects": [
            {"id": "p-1", "name": "Alpha", "visibility": "org", "access_level": "read", "repos": 2, "member_count": 5}
        ]}))
        .expect("project list");
        DirectoryOverlay::with_projects(browser)
    }

    fn drawn(directory: &mut DirectoryOverlay) -> String {
        let mut terminal = Terminal::new(TestBackend::new(100, 26)).expect("terminal");
        terminal
            .draw(|frame| directory.render(frame, frame.area(), &App::new("s", false)))
            .expect("draw directory");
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
    fn tab_and_shift_tab_cycle_the_three_tabs_and_wrap() {
        let mut app = App::new("s", false);
        let mut directory = directory();

        assert_eq!(directory.tab, DirectoryTab::Projects);
        assert_eq!(
            directory.handle_key(KeyEvent::from(KeyCode::Tab), &mut app),
            OverlayAction::None
        );
        assert_eq!(directory.tab, DirectoryTab::Teams);
        directory.handle_key(KeyEvent::from(KeyCode::Tab), &mut app);
        assert_eq!(directory.tab, DirectoryTab::Organization);
        directory.handle_key(KeyEvent::from(KeyCode::Tab), &mut app);
        assert_eq!(directory.tab, DirectoryTab::Projects);
        directory.handle_key(KeyEvent::from(KeyCode::BackTab), &mut app);
        assert_eq!(directory.tab, DirectoryTab::Organization);

        // The old Ctrl chords are aliases for the same tabs, not stack pushes.
        directory.handle_key(
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
            &mut app,
        );
        assert_eq!(directory.tab, DirectoryTab::Teams);
        directory.handle_key(
            KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL),
            &mut app,
        );
        assert_eq!(directory.tab, DirectoryTab::Projects);
    }

    #[test]
    fn digits_stay_in_the_filter_and_alt_letters_do_not() {
        let mut app = App::new("s", false);
        let mut directory = directory();

        for ch in "1p-1".chars() {
            directory.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
        }
        assert_eq!(
            directory.tab,
            DirectoryTab::Projects,
            "a typed id must never switch tabs"
        );

        assert_eq!(
            directory.handle_key(
                KeyEvent::new(KeyCode::Char('2'), KeyModifiers::ALT),
                &mut app
            ),
            OverlayAction::None
        );
        assert_eq!(directory.tab, DirectoryTab::Teams);
    }

    #[test]
    fn hidden_projects_reply_keeps_the_visible_tab_and_is_cached() {
        let mut app = App::new("s", false);
        let mut directory = directory();
        directory.projects = None;
        let (tx, rx) = mpsc::channel();
        directory.projects_rx = Some(rx);
        directory.tab = DirectoryTab::Teams;

        tx.send(Ok(ProjectsResponse {
            projects: vec![ProjectInfo {
                id: "p-2".into(),
                name: "Beta".into(),
                visibility: "org".into(),
                access_level: "read".into(),
                member_count: 3,
                repos: 1,
                created_at: "2026-01-01T00:00:00Z".into(),
            }],
        }))
        .expect("send the hidden reply");
        directory.on_tick(&mut app);

        assert_eq!(
            directory.tab,
            DirectoryTab::Teams,
            "the reply belongs to Projects, not the visible tab"
        );
        assert!(directory.projects.is_some());
        assert!(
            directory.projects_rx.is_none(),
            "the hidden reply was drained exactly once"
        );

        // Visiting Projects later uses the cached rows instead of fetching again.
        directory.handle_key(KeyEvent::from(KeyCode::BackTab), &mut app);
        assert_eq!(directory.tab, DirectoryTab::Projects);
        assert!(directory.projects_rx.is_none(), "no second request");
        assert!(drawn(&mut directory).contains("Beta"));
    }

    #[test]
    fn hidden_projects_failure_does_not_switch_the_visible_tab() {
        let mut app = App::new("s", false);
        let mut directory = directory();
        directory.projects = None;
        let (tx, rx) = mpsc::channel();
        directory.projects_rx = Some(rx);
        directory.tab = DirectoryTab::Teams;

        tx.send(Err("offline while reading projects".to_string()))
            .expect("send the hidden failure");
        directory.on_tick(&mut app);

        assert_eq!(directory.tab, DirectoryTab::Teams);
        assert!(directory.projects.is_none());
        assert_eq!(
            directory.projects_error.as_deref(),
            Some("offline while reading projects")
        );
    }

    #[test]
    fn switching_tabs_keeps_each_tabs_filter_and_cursor() {
        let mut app = App::new("s", false);
        let mut directory = directory();
        for ch in "Al".chars() {
            directory.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
        }
        let before = drawn(&mut directory);

        directory.handle_key(KeyEvent::from(KeyCode::Tab), &mut app);
        directory.handle_key(KeyEvent::from(KeyCode::BackTab), &mut app);
        let after = drawn(&mut directory);

        assert_eq!(before, after, "the projects tab kept its filter and rows");
    }

    #[test]
    fn a_seeded_team_list_opens_on_teams_without_a_second_request() {
        let teams = TeamsOverlay::from_answer(&json!({
            "teams": [
                { "id": "t-1", "name": "Platform", "member_count": 2, "project_count": 1 }
            ]
        }))
        .expect("team list");
        let mut directory = DirectoryOverlay::with_teams(teams);
        assert_eq!(directory.tab, DirectoryTab::Teams);
        assert!(directory.teams.is_some());
        let text = drawn(&mut directory);
        assert!(text.contains("[ Teams ]"), "{text}");
        assert!(text.contains("Platform"), "{text}");
    }

    #[test]
    fn clicking_a_tab_switches_the_directory() {
        let mut app = App::new("s", false);
        let mut directory = directory();
        // Rendering records where the strip was drawn; the click below lands on
        // the Teams label in the same row.
        let _ = drawn(&mut directory);
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 17,
            row: 1,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(directory.handle_mouse(click, &mut app), OverlayAction::None);
        assert_eq!(directory.tab, DirectoryTab::Teams);
    }

    #[test]
    fn every_tab_names_itself_in_the_strip_without_colour() {
        let mut directory = directory();
        let text = drawn(&mut directory);
        assert!(text.contains("memnoth / directory"), "{text}");
        assert!(text.contains("[ Projects ]"), "{text}");
        assert!(text.contains("Teams"), "{text}");
        assert!(text.contains("Organization"), "{text}");
        assert!(text.contains("Alpha"), "{text}");
    }

    #[test]
    fn the_teams_page_prints_its_controls_and_create_opens_from_them() {
        let teams = TeamsOverlay::from_answer(&json!({
            "teams": [
                { "id": "t-1", "name": "Platform", "member_count": 2, "project_count": 1 }
            ]
        }))
        .expect("team list");
        let mut app = App::new("s", false);
        let mut directory = DirectoryOverlay::with_teams(teams);

        let text = drawn(&mut directory);
        assert!(text.contains("CONTROLS"), "{text}");
        assert!(text.contains("Alt+C new team"), "{text}");
        assert!(text.contains("Alt+J join with an invite code"), "{text}");

        assert_eq!(
            directory.handle_key(
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT),
                &mut app,
            ),
            OverlayAction::None
        );
        assert!(directory.commands.is_open());
        for ch in "Platform Team".chars() {
            directory.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
        }
        assert_eq!(
            directory.handle_key(KeyEvent::from(KeyCode::Enter), &mut app),
            OverlayAction::Close
        );
        assert_eq!(app.input, "/teams create Platform Team");
        assert!(app.pending_submit);
    }

    #[test]
    fn clicking_a_printed_control_opens_it() {
        let teams = TeamsOverlay::from_answer(&json!({
            "teams": [
                { "id": "t-1", "name": "Platform", "member_count": 2, "project_count": 1 }
            ]
        }))
        .expect("team list");
        let mut app = App::new("s", false);
        let mut directory = DirectoryOverlay::with_teams(teams);
        let _ = drawn(&mut directory);
        // The strip starts at row 19 in the 100x26 test terminal: header on 19,
        // first control on 20. Column 1 is the first cell.
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 1,
            row: 20,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(directory.handle_mouse(click, &mut app), OverlayAction::None);
        assert!(directory.commands.is_open());
        let text = drawn(&mut directory);
        assert!(text.contains("/teams create"), "{text}");
    }

    #[test]
    fn the_org_controls_and_footer_fit_eighty_columns() {
        let mut directory = DirectoryOverlay::organization();
        directory.show();
        // Production opens through `on_open`, which builds the organization
        // overlay on first visit. `show` alone leaves the tab's fallback footer.
        directory.on_open(&mut App::new("s", false));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal
            .draw(|frame| directory.render(frame, frame.area(), &App::new("s", false)))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        let text = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        // Adding `p projects` to this footer pushed `Esc chat` off an 80-column
        // terminal. The read-only chrome the PTY test checks is these two words
        // on the same line, so pin the exact width that regressed.
        assert!(text.contains("Ctrl+R refresh"), "{text}");
        assert!(text.contains("Esc chat"), "{text}");
        assert!(text.contains("Alt+E rename organization"), "{text}");
        assert!(text.contains("Alt+N set the vault namespace"), "{text}");
    }

    #[test]
    fn the_org_page_prints_every_configuration_control() {
        let mut directory = DirectoryOverlay::organization();
        directory.show();
        let text = drawn(&mut directory);
        for control in [
            "Alt+E rename organization",
            "Alt+I invite someone",
            "Alt+A add a member",
            "Alt+S change a role",
            "Alt+X remove a member",
            "Alt+W withdraw an invite",
            "Alt+U seat usage",
            "Alt+Y SSO status",
            "Alt+N set the vault namespace",
        ] {
            assert!(text.contains(control), "missing {control}: {text}");
        }
    }

    #[test]
    fn escape_closes_the_directory_without_touching_the_chat_draft() {
        let mut app = App::new("s", false);
        app.input = "keep me".into();
        let mut directory = directory();
        assert_eq!(
            directory.handle_key(KeyEvent::from(KeyCode::Esc), &mut app),
            OverlayAction::Close
        );
        assert_eq!(app.input, "keep me");
    }
}
