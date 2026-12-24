//! `/org`: a read-only overview of the authenticated organization.
//!
//! Opening this page only reads the existing typed `GET /api/v1/org` response.
//! It does not alter the chat scope, transcript, or server-side organization.

use std::sync::mpsc::{self, Receiver, Sender};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use memnoth_cloud_client::{CloudError, Invite, InvitesResponse, MembersResponse, OrgInfo};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use serde_json::Value;

use crate::context::AppContext;
use crate::tui::app::App;
use crate::tui::overlays::directory::{self, DirectoryTab};
use crate::tui::overlays::project_browser::ProjectBrowserOverlay;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

type OrgReply = Result<OrgInfo, OrgFailure>;
type ProjectsReply = Result<Value, OrgFailure>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct OrgFailure {
    title: &'static str,
    detail: String,
}

impl OrgFailure {
    fn from_cloud(error: CloudError) -> Self {
        let (title, detail) = match error {
            CloudError::AuthError(detail) => (
                "Sign-in required",
                format!("{detail}\nRun /login to reconnect."),
            ),
            CloudError::ClientError {
                status: 403,
                message,
            } => ("Access denied", message),
            CloudError::ClientError { status, message } => {
                ("Request denied", format!("HTTP {status}: {message}"))
            }
            CloudError::NetworkError(detail) => ("Offline", detail),
            CloudError::Transient { status, message } => {
                ("Cloud unavailable", format!("HTTP {status}: {message}"))
            }
            CloudError::NotFound(detail) => ("Organization unavailable", detail),
            other => ("Could not load organization", other.to_string()),
        };
        Self { title, detail }
    }

    fn from_setup(detail: String) -> Self {
        Self {
            title: "Cloud unavailable",
            detail,
        }
    }
}

#[derive(Debug)]
enum OrgState {
    Loading,
    Ready(OrgInfo),
    Failed(OrgFailure),
}

/// One row in the people list: a member or a pending invite.
enum Person<'a> {
    Member(&'a memnoth_cloud_client::Member),
    Invite(&'a Invite),
}

/// Full-screen organization facts, independent of the active chat assignment.
#[derive(Debug)]
pub(crate) struct OrganizationOverlay {
    visible: bool,
    ctx: Option<AppContext>,
    state: OrgState,
    rx: Option<Receiver<OrgReply>>,
    /// Projects opened in place from this overview. The overlay factory has no
    /// Projects kind, so the overview reuses the project browser directly
    /// instead of pushing a second stack entry; Esc returns here. No global
    /// state is involved — the browser lives on this overlay instance.
    projects: Option<ProjectBrowserOverlay>,
    projects_rx: Option<Receiver<ProjectsReply>>,
    projects_error: Option<String>,
    /// The people the org page is actually for. Read on the same worker
    /// pattern as the org facts; the client already exposes the call.
    members: Option<MembersResponse>,
    members_rx: Option<Receiver<Result<MembersResponse, OrgFailure>>>,
    members_error: Option<String>,
    /// Pending invitations. They share the people list with members because
    /// "who is in this org" and "who was asked" are one question.
    invites: Option<InvitesResponse>,
    invites_rx: Option<Receiver<Result<InvitesResponse, OrgFailure>>>,
    invites_error: Option<String>,
    /// Index into the filtered member list, not into the org facts.
    selected: usize,
    filtering: bool,
    /// What was typed to narrow the people list.
    filter: String,
    /// Where the last frame put the people rows, for click-to-select.
    list_area: Option<Rect>,
}

impl OrganizationOverlay {
    /// The member under the cursor. Chips that change a person prefill this.
    pub(crate) fn selected_member_id(&self) -> Option<&str> {
        match self.people().get(self.selected) {
            Some(Person::Member(member)) => Some(member.user_id.as_str()),
            _ => None,
        }
    }

    pub(crate) fn selected_invite_id(&self) -> Option<&str> {
        match self.people().get(self.selected) {
            Some(Person::Invite(invite)) => Some(invite.id.as_str()),
            _ => None,
        }
    }

    pub(crate) fn has_person(&self) -> bool {
        !self.people().is_empty()
    }

    /// Members first, then invites that are still pending, both narrowed by
    /// the same filter. One list answers "who is in this org".
    fn people(&self) -> Vec<Person<'_>> {
        let needle = self.filter.trim().to_lowercase();
        let matches = |name: &str, email: &str| {
            needle.is_empty()
                || name.to_lowercase().contains(&needle)
                || email.to_lowercase().contains(&needle)
        };
        let mut rows = Vec::new();
        if let Some(response) = &self.members {
            rows.extend(
                response
                    .members
                    .iter()
                    .filter(|member| matches(&member.name, &member.email))
                    .map(Person::Member),
            );
        }
        if let Some(response) = &self.invites {
            rows.extend(
                response
                    .invites
                    .iter()
                    .filter(|invite| matches("", &invite.email))
                    .map(Person::Invite),
            );
        }
        rows
    }

    pub(crate) fn new() -> Self {
        Self {
            visible: false,
            ctx: None,
            state: OrgState::Loading,
            rx: None,
            projects: None,
            projects_rx: None,
            projects_error: None,
            members: None,
            members_rx: None,
            members_error: None,
            invites: None,
            invites_rx: None,
            invites_error: None,
            selected: 0,
            filtering: false,
            filter: String::new(),
            list_area: None,
        }
    }

    /// A click on a person row selects it. Returns whether the click hit one.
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
        let index = usize::from(row - area.y);
        if index >= self.people().len() {
            return false;
        }
        self.selected = index;
        true
    }

    /// Fetch the credential-authorized project list for the in-place browser.
    /// The read is on a worker thread so opening a page never blocks a frame.
    fn load_projects(&mut self) {
        let Some(ctx) = self.ctx.clone() else {
            self.projects_error = Some("No session cloud context is available.".to_string());
            return;
        };
        let (tx, rx): (Sender<ProjectsReply>, _) = mpsc::channel();
        self.projects_rx = Some(rx);
        self.projects_error = None;
        std::thread::spawn(move || {
            let result = match crate::cloud::signed_in_client(&ctx) {
                Ok(client) => {
                    client
                        .projects()
                        .map_err(OrgFailure::from_cloud)
                        .and_then(|response| {
                            serde_json::to_value(response)
                                .map_err(|error| OrgFailure::from_setup(format!("{error:#}")))
                        })
                }
                Err(error) => Err(OrgFailure::from_setup(format!("{error:#}"))),
            };
            let _ = tx.send(result);
        });
    }

    /// Read the member list. This is the page's primary content, not an
    /// optional detail: the person verbs need a real user id.
    fn load_members(&mut self) {
        let Some(ctx) = self.ctx.clone() else {
            self.members_error = Some("No session cloud context is available.".to_string());
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.members_rx = Some(rx);
        self.members_error = None;
        std::thread::spawn(move || {
            let result = match crate::cloud::signed_in_client(&ctx) {
                Ok(client) => client.members().map_err(OrgFailure::from_cloud),
                Err(error) => Err(OrgFailure::from_setup(format!("{error:#}"))),
            };
            let _ = tx.send(result);
        });
    }

    fn load_invites(&mut self) {
        let Some(ctx) = self.ctx.clone() else {
            self.invites_error = Some("No session cloud context is available.".to_string());
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.invites_rx = Some(rx);
        self.invites_error = None;
        std::thread::spawn(move || {
            let result = match crate::cloud::signed_in_client(&ctx) {
                Ok(client) => client.invites().map_err(OrgFailure::from_cloud),
                Err(error) => Err(OrgFailure::from_setup(format!("{error:#}"))),
            };
            let _ = tx.send(result);
        });
    }

    fn reload(&mut self) {
        let Some(ctx) = self.ctx.clone() else {
            self.state = OrgState::Failed(OrgFailure::from_setup(
                "No session cloud context is available.".to_string(),
            ));
            self.rx = None;
            return;
        };

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.state = OrgState::Loading;
        std::thread::spawn(move || {
            let result = match crate::cloud::signed_in_client(&ctx) {
                Ok(client) => client.org().map_err(OrgFailure::from_cloud),
                Err(error) => Err(OrgFailure::from_setup(format!("{error:#}"))),
            };
            let _ = tx.send(result);
        });
    }

    fn fact(label: &'static str, value: impl Into<String>) -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("{label:<18}"), Style::default().fg(tokens().muted)),
            Span::styled(value.into(), Style::default().fg(tokens().text)),
        ])
    }

    fn overview_lines(org: &OrgInfo) -> Vec<Line<'static>> {
        let mut lines = vec![
            Line::from(Span::styled(
                org.name.clone(),
                Style::default()
                    .fg(tokens().accent)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Self::fact("organization", org.slug.clone()),
            Self::fact("your role", org.role.clone()),
            Self::fact("plan", org.plan.clone()),
            Self::fact("seats", format!("{} of {} used", org.seats_used, org.seats)),
            Self::fact("members", org.member_count.to_string()),
            Self::fact("teams", org.team_count.to_string()),
            Self::fact("projects", org.project_count.to_string()),
        ];
        if org.unassigned_sessions > 0 {
            lines.push(Self::fact(
                "unassigned chats",
                org.unassigned_sessions.to_string(),
            ));
        }

        if org.member_count == 0 && org.team_count == 0 && org.project_count == 0 {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "This organization has no members, teams, or projects reported yet.",
                Style::default().fg(tokens().muted),
            )));
        }
        lines
    }
}

impl Default for OrganizationOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl Overlay for OrganizationOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Organization
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
    }

    fn on_open(&mut self, app: &mut App) {
        self.ctx = app.ctx.clone();
        self.projects = None;
        self.projects_rx = None;
        self.projects_error = None;
        self.selected = 0;
        self.reload();
        self.load_members();
        self.load_invites();
    }

    fn on_tick(&mut self, app: &mut App) {
        if let Some(rx) = self.rx.take() {
            match rx.try_recv() {
                Ok(Ok(org)) => self.state = OrgState::Ready(org),
                Ok(Err(error)) => self.state = OrgState::Failed(error),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.state = OrgState::Failed(OrgFailure::from_setup(
                        "The organization request ended without a response.".to_string(),
                    ));
                }
                Err(mpsc::TryRecvError::Empty) => self.rx = Some(rx),
            }
        }

        if let Some(rx) = self.members_rx.take() {
            match rx.try_recv() {
                Ok(Ok(members)) => self.members = Some(members),
                Ok(Err(error)) => {
                    self.members_error = Some(format!("{}: {}", error.title, error.detail));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.members_error =
                        Some("The member request ended without a response.".to_string());
                }
                Err(mpsc::TryRecvError::Empty) => self.members_rx = Some(rx),
            }
        }

        if let Some(rx) = self.invites_rx.take() {
            match rx.try_recv() {
                Ok(Ok(invites)) => self.invites = Some(invites),
                Ok(Err(error)) => {
                    self.invites_error = Some(format!("{}: {}", error.title, error.detail));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.invites_error =
                        Some("The invite request ended without a response.".to_string());
                }
                Err(mpsc::TryRecvError::Empty) => self.invites_rx = Some(rx),
            }
        }

        if let Some(rx) = self.projects_rx.take() {
            match rx.try_recv() {
                Ok(Ok(value)) => {
                    let mut browser = ProjectBrowserOverlay::from_answer(&value)
                        .map(|browser| browser.returning_to("org"));
                    if let Some(browser) = browser.as_mut() {
                        browser.apply_preferences(app);
                    }
                    self.projects = browser;
                    if self.projects.is_none() {
                        self.projects_error =
                            Some("The cloud API returned no project rows.".to_string());
                    }
                }
                Ok(Err(error)) => {
                    self.projects_error = Some(format!("{}: {}", error.title, error.detail));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.projects_error =
                        Some("The project request ended without a response.".to_string());
                }
                Err(mpsc::TryRecvError::Empty) => self.projects_rx = Some(rx),
            }
        }
    }

    fn hide(&mut self) {
        self.visible = false;
        self.rx = None;
        self.projects = None;
        self.projects_rx = None;
    }

    fn set_filtering(&mut self, on: bool) {
        self.filtering = on;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        // The in-place projects view owns the keys while it is open. Embed it
        // here rather than writing a second key loop: its own list/detail and
        // explicit Ctrl+Enter behaviour stays the single source of truth.
        if let Some(projects) = self.projects.as_mut() {
            return match projects.handle_key(key, app) {
                OverlayAction::Close => {
                    self.projects = None;
                    OverlayAction::None
                }
                other => other,
            };
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char(ch) if !ctrl && self.filtering => {
                self.filter.push(ch);
                self.selected = 0;
                OverlayAction::None
            }
            KeyCode::Backspace if self.filtering => {
                self.filter.pop();
                self.selected = 0;
                OverlayAction::None
            }
            KeyCode::Esc | KeyCode::Backspace => OverlayAction::Close,
            KeyCode::Char('r') if ctrl => {
                self.reload();
                self.load_members();
                OverlayAction::None
            }
            KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
                OverlayAction::None
            }
            KeyCode::Down => {
                let last = self.people().len().saturating_sub(1);
                self.selected = self.selected.saturating_add(1).min(last);
                OverlayAction::None
            }
            KeyCode::Home => {
                self.selected = 0;
                OverlayAction::None
            }
            KeyCode::End => {
                self.selected = self.people().len().saturating_sub(1);
                OverlayAction::None
            }
            // Teams is a sibling tab; the directory chrome owns that move.
            KeyCode::Char('p') if !ctrl && !self.filtering => {
                self.load_projects();
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        if !self.visible || area.width < 24 || area.height < 7 {
            return;
        }
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);

        // Reuse the project browser's own renderer while its view is open.
        if let Some(projects) = self.projects.as_mut() {
            projects.render(frame, area, app);
            return;
        }

        let right = match &self.state {
            OrgState::Loading => "loading".to_string(),
            OrgState::Ready(org) => {
                format!("{} · {} of {} seats", org.role, org.seats_used, org.seats)
            }
            OrgState::Failed(_) => "unavailable".to_string(),
        };
        let body_area = directory::render_header(frame, area, DirectoryTab::Organization, &right);

        let body = if self.projects_rx.is_some() {
            vec![Line::from(Span::styled(
                "Loading projects…",
                Style::default().fg(tokens().muted),
            ))]
        } else if let Some(error) = &self.projects_error {
            vec![
                Line::from(Span::styled(
                    "Projects unavailable",
                    Style::default()
                        .fg(tokens().warning)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
                Line::from(error.clone()),
                Line::from(""),
                Line::from("Ctrl+R retries this read."),
            ]
        } else {
            match &self.state {
                OrgState::Loading => vec![Line::from(Span::styled(
                    "Loading organization details…",
                    Style::default().fg(tokens().muted),
                ))],
                OrgState::Ready(org) => Self::overview_lines(org),
                OrgState::Failed(failure) => vec![
                    Line::from(Span::styled(
                        failure.title,
                        Style::default()
                            .fg(tokens().warning)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(""),
                    Line::from(failure.detail.clone()),
                    Line::from(""),
                    Line::from("Ctrl+R retries this read."),
                ],
            }
        };
        // The people list is the page: the member verbs need a row to act on.
        let mut body = body;
        body.push(Line::from(""));
        body.push(Line::from(Span::styled(
            "PEOPLE",
            Style::default()
                .fg(tokens().muted)
                .add_modifier(Modifier::BOLD),
        )));
        let people = self.people();
        let people_count = people.len();
        let people_origin = body_area.y.saturating_add(body.len() as u16);
        if people_count > 0 {
            for (index, person) in people.iter().enumerate() {
                let selected = index == self.selected;
                let (label, meta, pending) = match person {
                    Person::Member(member) => (
                        if member.name.trim().is_empty() {
                            member.email.clone()
                        } else {
                            format!("{} · {}", member.name, member.email)
                        },
                        member.role.clone(),
                        false,
                    ),
                    Person::Invite(invite) => (
                        invite.email.clone(),
                        format!(
                            "invited · pending until {}",
                            invite.expires_at.chars().take(10).collect::<String>()
                        ),
                        true,
                    ),
                };
                let style = if selected {
                    Style::default()
                        .fg(tokens().accent)
                        .add_modifier(Modifier::BOLD)
                } else if pending {
                    Style::default().fg(tokens().warning)
                } else {
                    Style::default().fg(tokens().text)
                };
                body.push(Line::from(vec![
                    Span::styled(
                        if selected { "▸ " } else { "  " },
                        Style::default().fg(tokens().muted),
                    ),
                    Span::styled(label, style),
                    Span::styled(format!("   {meta}"), Style::default().fg(tokens().muted)),
                ]));
            }
            if let Some(error) = &self.invites_error {
                body.push(Line::from(Span::styled(
                    format!("Invites unavailable: {error}"),
                    Style::default().fg(tokens().warning),
                )));
            }
        } else if let Some(error) = &self.members_error {
            body.push(Line::from(Span::styled(
                error.clone(),
                Style::default().fg(tokens().warning),
            )));
        } else if !self.filter.is_empty() {
            body.push(Line::from(Span::styled(
                format!("No person matches \"{}\".", self.filter),
                Style::default().fg(tokens().muted),
            )));
        } else if self.members.is_some() {
            body.push(Line::from(Span::styled(
                "No members reported.",
                Style::default().fg(tokens().muted),
            )));
        } else {
            body.push(Line::from(Span::styled(
                "Reading members…",
                Style::default().fg(tokens().muted),
            )));
        }
        self.list_area = if people_count == 0 {
            None
        } else {
            Some(Rect::new(
                body_area.x,
                people_origin,
                body_area.width,
                people_count as u16,
            ))
        };
        // No wrapping: one line is one screen row, so `people_origin` and the
        // click mapping stay true. Long rows clip instead of shifting the list.
        frame.render_widget(Paragraph::new(body).scroll((0, 0)), body_area);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        if self.projects.is_some() {
            return vec![
                ("enter", "inspect the project (read only)"),
                ("tab / shift-tab", "switch directory tab"),
                ("esc", "back to the organization overview"),
            ];
        }
        vec![
            ("up/down", "move between people"),
            ("i / a", "invite someone / add an existing account"),
            ("s / x", "change the selected person's role / remove them"),
            ("w", "withdraw a pending invite"),
            ("r", "rename the organization"),
            ("n", "set the vault namespace"),
            ("u / y", "seat usage / SSO configuration"),
            ("p", "browse the organization's projects"),
            ("ctrl+r", "refresh organization facts and people"),
            ("tab / shift-tab", "switch directory tab"),
            ("esc", "return to chat"),
        ]
    }
}

#[cfg(test)]
mod tests;
