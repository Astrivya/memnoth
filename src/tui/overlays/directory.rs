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
use ratatui::widgets::Paragraph;

use crate::context::AppContext;
use crate::tui::app::App;
use crate::tui::overlays::directory_actions::MenuContext;
use crate::tui::overlays::directory_chips::{self, Chip, ChipAction};
use crate::tui::overlays::directory_form::ActionForm;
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

    // Two rows of chips and one status line. Nothing else is reserved for
    // chrome; a short terminal still keeps the chips.
    let reserved = if area.height >= 12 { 6 } else { 4 };
    Rect::new(x, area.y + 3, width, area.height.saturating_sub(reserved))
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
    /// The one-line argument field used by a chip that needs a value.
    form: ActionForm,
    /// `/` is a mode. Outside it, letters are verbs; inside it, they type.
    filtering: bool,
    /// Where each chip landed on the last frame, for hover and click.
    chip_hits: Vec<(Rect, usize)>,
    hover_chip: Option<usize>,
    /// Why a key did nothing, printed on the status line.
    notice: Option<String>,
    /// The last frame's rectangle, so a click can be resolved against the tab
    /// strip that was actually drawn.
    area: Rect,
}

impl DirectoryOverlay {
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
            form: ActionForm::default(),
            filtering: false,
            chip_hits: Vec::new(),
            hover_chip: None,
            notice: None,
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
            form: ActionForm::default(),
            filtering: false,
            chip_hits: Vec::new(),
            hover_chip: None,
            notice: None,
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
            member: self
                .organization
                .as_ref()
                .and_then(OrganizationOverlay::selected_member_id)
                .map(str::to_string),
            invite: self
                .organization
                .as_ref()
                .and_then(OrganizationOverlay::selected_invite_id)
                .map(str::to_string),
        }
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

    /// Send a key to the tab that owns the screen. Only filter mode, cursor
    /// movement, and the overlay's own single-key verbs reach this path;
    /// action letters are chips on the shell.
    fn forward(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        let action = match self.tab {
            DirectoryTab::Projects => self
                .projects
                .as_mut()
                .map(|projects| projects.handle_key(key, app)),
            DirectoryTab::Teams => self.teams.as_mut().map(|teams| teams.handle_key(key, app)),
            DirectoryTab::Organization => self
                .organization
                .as_mut()
                .map(|org| org.handle_key(key, app)),
        };
        match action {
            Some(OverlayAction::Close) => OverlayAction::Close,
            Some(other) => other,
            None if key.code == KeyCode::Esc => OverlayAction::Close,
            None => OverlayAction::None,
        }
    }

    fn has_selection(&self) -> bool {
        match self.tab {
            DirectoryTab::Projects => self
                .projects
                .as_ref()
                .is_some_and(|projects| projects.selected_id().is_some()),
            DirectoryTab::Teams => self
                .teams
                .as_ref()
                .is_some_and(|teams| teams.selected_id().is_some()),
            DirectoryTab::Organization => self
                .organization
                .as_ref()
                .is_some_and(OrganizationOverlay::has_person),
        }
    }

    fn run_chip(&mut self, ch: char, app: &mut App) -> Option<OverlayAction> {
        let chip = directory_chips::chips(self.tab, self.has_selection())
            .into_iter()
            .find(|chip| chip.key == ch)?;
        if !chip.enabled {
            self.notice = Some(format!("{} — {}", chip.label, chip.disabled));
            return Some(OverlayAction::None);
        }
        self.notice = None;
        match chip.action.clone() {
            ChipAction::Command { command, usage } => {
                let ctx = self.menu_context();
                Some(self.form.begin(self.tab, command, usage, &ctx, app))
            }
            ChipAction::Forward(code) => {
                Some(self.forward(KeyEvent::new(code, KeyModifiers::NONE), app))
            }
        }
    }

    fn set_filtering(&mut self, on: bool) {
        self.filtering = on;
        match self.tab {
            DirectoryTab::Projects => {
                if let Some(projects) = self.projects.as_mut() {
                    projects.set_filtering(on);
                }
            }
            DirectoryTab::Teams => {
                if let Some(teams) = self.teams.as_mut() {
                    teams.set_filtering(on);
                }
            }
            DirectoryTab::Organization => {
                if let Some(org) = self.organization.as_mut() {
                    org.set_filtering(on);
                }
            }
        }
    }

    fn chip_at(&self, column: u16, row: u16) -> Option<usize> {
        self.chip_hits
            .iter()
            .find(|(rect, _)| {
                row == rect.y && column >= rect.x && column < rect.x.saturating_add(rect.width)
            })
            .map(|(_, index)| *index)
    }

    fn render_chrome(&mut self, frame: &mut Frame, area: Rect) {
        if self.form.is_open() {
            self.form.render(frame, area);
        } else {
            self.render_chips(frame, area);
        }
        self.render_status(frame, area);
    }

    fn render_chips(&mut self, frame: &mut Frame, area: Rect) {
        self.chip_hits.clear();
        if area.height < 10 || area.width < 30 {
            return;
        }
        let t = tokens();
        let chips: Vec<Chip> = directory_chips::chips(self.tab, self.has_selection());
        let top = area.bottom().saturating_sub(3);
        let mut column = area.x.saturating_add(1);
        let mut row = top;
        for (index, chip) in chips.iter().enumerate() {
            let width = u16::try_from(format!("[{}] {}", chip.key, chip.label).chars().count())
                .unwrap_or(u16::MAX);
            if column.saturating_add(width) > area.right().saturating_sub(1) {
                column = area.x.saturating_add(1);
                row = row.saturating_add(1);
            }
            if row >= top.saturating_add(2) {
                break;
            }
            let rect = Rect::new(column, row, width, 1);
            let hovered = self.hover_chip == Some(index) && chip.enabled;
            let key_style = if !chip.enabled {
                Style::default().fg(t.muted)
            } else if hovered {
                Style::default()
                    .fg(t.accent)
                    .bg(t.surface)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
            };
            let label_style = if !chip.enabled {
                Style::default().fg(t.muted)
            } else if hovered {
                Style::default().fg(t.text).bg(t.surface)
            } else {
                Style::default().fg(t.text)
            };
            let line = Line::from(vec![
                Span::styled(format!("[{}]", chip.key), key_style),
                Span::styled(format!(" {}", chip.label), label_style),
            ]);
            frame.render_widget(Paragraph::new(line), rect);
            self.chip_hits.push((rect, index));
            column = column.saturating_add(width).saturating_add(2);
        }
    }

    fn render_status(&self, frame: &mut Frame, area: Rect) {
        if area.width < 20 || area.height < 2 {
            return;
        }
        let t = tokens();
        let text = if self.form.is_open() {
            "esc cancels · enter runs".to_string()
        } else if self.filtering {
            "filtering · esc leaves the field · enter opens".to_string()
        } else if let Some(notice) = &self.notice {
            notice.clone()
        } else {
            "Esc chat · / filter · ? keys".to_string()
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(text, Style::default().fg(t.muted)))),
            Rect::new(
                area.x.saturating_add(1),
                area.bottom().saturating_sub(1),
                area.width.saturating_sub(2),
                1,
            ),
        );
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
        self.form.close();
        self.filtering = false;
        self.notice = None;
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
        if let Some(action) = self.form.handle_key(key, app) {
            return action;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if self.filtering {
            if key.code == KeyCode::Esc {
                self.set_filtering(false);
                return OverlayAction::None;
            }
            return self.forward(key, app);
        }
        if key.code == KeyCode::Char('/') && !ctrl && !alt {
            self.set_filtering(true);
            self.notice = None;
            return OverlayAction::None;
        }
        if key.code == KeyCode::Char('?') && !ctrl && !alt {
            return OverlayAction::Push(OverlayKind::Help);
        }
        if let KeyCode::Char(ch) = key.code
            && !ctrl
            && !alt
        {
            if let Some(action) = self.run_chip(ch, app) {
                return action;
            }
            // Outside filter mode a letter is a verb or nothing. It never
            // edits the filter behind the person's back.
            return OverlayAction::None;
        }
        if let Some(tab) = DirectoryTab::from_key(key, self.tab) {
            if tab != self.tab {
                self.set_filtering(false);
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
        match mouse.kind {
            MouseEventKind::Moved => {
                self.hover_chip = self.chip_at(mouse.column, mouse.row);
                OverlayAction::None
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(index) = self.chip_at(mouse.column, mouse.row) {
                    let key = directory_chips::chips(self.tab, self.has_selection())
                        .get(index)
                        .map(|chip| chip.key);
                    if let Some(key) = key {
                        return self.run_chip(key, app).unwrap_or(OverlayAction::None);
                    }
                }
                if let Some(tab) = self.tab_at(mouse.column, mouse.row) {
                    if tab != self.tab {
                        self.ensure(tab, app);
                    }
                    return OverlayAction::None;
                }
                match self.tab {
                    DirectoryTab::Projects => {
                        if let Some(projects) = self.projects.as_mut() {
                            projects.row_click(mouse.row, mouse.column);
                        }
                    }
                    DirectoryTab::Teams => {
                        if let Some(teams) = self.teams.as_mut() {
                            teams.row_click(mouse.row, mouse.column);
                        }
                    }
                    DirectoryTab::Organization => {
                        if let Some(org) = self.organization.as_mut() {
                            org.row_click(mouse.row, mouse.column);
                        }
                    }
                }
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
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
            self.render_chrome(frame, area);
            return;
        }

        let right = match self.tab {
            DirectoryTab::Projects if self.projects_rx.is_some() => "loading",
            DirectoryTab::Projects if self.projects_error.is_some() => "unavailable",
            _ => "read only",
        };
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        let body = render_header(frame, area, self.tab, right);
        if let Some(text) = self.active_placeholder() {
            frame.render_widget(
                Paragraph::new(text).wrap(ratatui::widgets::Wrap { trim: true }),
                body,
            );
        }
        self.render_chrome(frame, area);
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
        help.push(("ctrl+p / t / o", "jump to projects, teams, organization"));
        help.push(("/", "filter this page; esc leaves the field"));
        help.push(("?", "every key on this page"));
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
    fn letters_are_verbs_and_slash_opens_the_filter() {
        let mut app = App::new("s", false);
        let mut directory = directory();

        // Alt digits are gone; a bare letter outside filter mode is a verb or
        // nothing, never filter text.
        directory.handle_key(
            KeyEvent::new(KeyCode::Char('2'), KeyModifiers::ALT),
            &mut app,
        );
        assert_eq!(directory.tab, DirectoryTab::Projects);

        directory.handle_key(KeyEvent::from(KeyCode::Char('/')), &mut app);
        for ch in "Al".chars() {
            directory.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
        }
        let text = drawn(&mut directory);
        assert!(
            text.contains("/ Al"),
            "the filter shows what was typed: {text}"
        );
        assert_eq!(directory.tab, DirectoryTab::Projects);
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
        directory.handle_key(KeyEvent::from(KeyCode::Char('/')), &mut app);
        for ch in "Al".chars() {
            directory.handle_key(KeyEvent::from(KeyCode::Char(ch)), &mut app);
        }
        directory.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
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
        assert!(text.contains("[n] new team"), "{text}");
        assert!(text.contains("[j] join code"), "{text}");
        assert!(!text.contains("CONTROLS"), "{text}");
        assert!(!text.contains("Alt+"), "{text}");

        assert_eq!(
            directory.handle_key(KeyEvent::from(KeyCode::Char('n')), &mut app),
            OverlayAction::None
        );
        assert!(directory.form.is_open());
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
        // Chips occupy the two rows above the status line. The first chip
        // starts one cell in on row 23 of the 100x26 test terminal.
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 2,
            row: 23,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(directory.handle_mouse(click, &mut app), OverlayAction::None);
        assert!(directory.form.is_open());
        let text = drawn(&mut directory);
        assert!(text.contains("Create a team"), "{text}");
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
        // At 80 columns the chips wrap over two rows and the status line is
        // still one line; no verb is dropped for width.
        assert!(text.contains("[i] invite"), "{text}");
        assert!(text.contains("[p] projects"), "{text}");
        assert!(text.contains("/ filter"), "{text}");
        assert!(!text.contains("Alt+"), "{text}");
    }

    #[test]
    fn the_org_page_prints_every_configuration_control() {
        let mut directory = DirectoryOverlay::organization();
        directory.show();
        let text = drawn(&mut directory);
        for control in [
            "[i] invite",
            "[a] add member",
            "[s] role",
            "[x] remove",
            "[w] withdraw",
            "[r] rename org",
            "[n] namespace",
            "[u] seats",
            "[y] sso",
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
