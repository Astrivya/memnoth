//! The command menu shared by `/projects`, `/teams` and `/org`.
//!
//! Each directory lists what the org has. The verbs that *change* or inspect
//! the org live in the CLI, and used to be reachable only by remembering the
//! exact syntax. This module is the one registry of those verbs for the TUI:
//! the menu renders it, the help text reads it, and a coverage test fails when
//! a new `clap` subcommand is added without a row here.
//!
//! Running an action writes the equivalent slash line into the composer and
//! submits it, so there is exactly one implementation of every operation: the
//! one the command line already has. The menu never talks to the network.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::tui::app::App;
use crate::tui::overlays::OverlayAction;
use crate::tui::overlays::directory::DirectoryTab;
use crate::tui::theme::{Tokens, tokens};

const BOLD: Modifier = Modifier::BOLD;

/// What Enter does to the highlighted row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Input {
    /// Run it as written.
    None,
    /// Open a prompt; an empty argument is allowed (the command has a default).
    Optional(Prefill),
    /// Open a prompt and refuse to run until something is typed.
    Required(Prefill),
}

/// What the prompt starts with, when the tab already knows the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Prefill {
    None,
    /// The highlighted project or team id, depending on the open tab.
    Selected,
}

/// How much damage a command can do. Destructive rows need a second Enter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Risk {
    Normal,
    Destructive,
}

/// One CLI operation, as the menu describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Action {
    /// The group heading this row sits under.
    pub section: &'static str,
    /// The slash verb without its leading `/`, e.g. `projects rename`.
    pub command: &'static str,
    pub title: &'static str,
    /// The argument hint, rendered on the right of the row.
    pub usage: &'static str,
    pub detail: &'static str,
    pub input: Input,
    /// Extra text appended after the typed argument, e.g. ` --yes`.
    pub suffix: &'static str,
    pub risk: Risk,
}

impl Action {
    const fn input(self, input: Input) -> Self {
        Self { input, ..self }
    }

    const fn suffix(self, suffix: &'static str) -> Self {
        Self { suffix, ..self }
    }

    const fn destructive(self) -> Self {
        Self {
            risk: Risk::Destructive,
            ..self
        }
    }
}

const fn act(
    section: &'static str,
    command: &'static str,
    title: &'static str,
    usage: &'static str,
    detail: &'static str,
) -> Action {
    Action {
        section,
        command,
        title,
        usage,
        detail,
        input: Input::None,
        suffix: "",
        risk: Risk::Normal,
    }
}

/// Every `/projects` operation. Keep this in the same order as
/// `ProjectsCommand` in `cli.rs`; the coverage test compares the two.
const PROJECT_ACTIONS: &[Action] = &[
    act(
        "BROWSE",
        "projects list",
        "Refresh the project list",
        "list",
        "Read the org's projects again. Nothing is changed.",
    ),
    act(
        "BROWSE",
        "projects unassigned",
        "Sessions no project has claimed",
        "unassigned",
        "The queue the console calls \"awaiting a project\".",
    ),
    act(
        "ASSIGN",
        "projects use",
        "File this machine's sessions under a project",
        "use <id>",
        "The selected project is filled in; clear it from the command line with `use --clear`.",
    )
    .input(Input::Optional(Prefill::Selected)),
    act(
        "ASSIGN",
        "projects use",
        "Stop filing sessions under a project",
        "use --clear",
        "New sessions report as unassigned again.",
    ),
    act(
        "ASSIGN",
        "projects file",
        "File one recorded session",
        "file <session> [--project <id>]",
        "Files an already-recorded conversation; the project defaults to the current choice.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "MANAGE",
        "projects create",
        "Create a project",
        "create <name> [--visibility org|restricted]",
        "Owner or admin only. `restricted` keeps it off the org-wide list.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "MANAGE",
        "projects rename",
        "Rename the selected project",
        "rename <id> <name>",
        "The selected id is filled in; type the new name after it.",
    )
    .input(Input::Required(Prefill::Selected)),
    act(
        "MANAGE",
        "projects delete",
        "Delete the selected project",
        "delete <id> --yes",
        "Sessions are kept and become unassigned. `--yes` is supplied for you.",
    )
    .input(Input::Required(Prefill::Selected))
    .suffix(" --yes")
    .destructive(),
];

/// Every `/teams` operation, plus the local `/team` verbs that need no
/// account. Keep the cloud rows in `TeamsCommand` order.
const TEAM_ACTIONS: &[Action] = &[
    act(
        "BROWSE",
        "teams list",
        "Refresh the team list",
        "list",
        "Read the org's teams again. Nothing is changed.",
    ),
    act(
        "BROWSE",
        "teams members",
        "Open a team's people and projects",
        "members <id>",
        "The selected team is filled in; an empty argument opens the team picker.",
    )
    .input(Input::Optional(Prefill::Selected)),
    act(
        "BROWSE",
        "teams presence",
        "Who is active right now",
        "presence [--stale] [--sync]",
        "Live sessions for the team. `--sync` publishes this machine's presence.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "JOIN & CREATE",
        "teams join",
        "Join an organization",
        "join <code>",
        "Accepts the invite code from your email; hyphens are optional.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "JOIN & CREATE",
        "teams create",
        "Create a team",
        "create <name>",
        "Creates a team inside the authenticated org.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "BOARD",
        "teams tasks",
        "The shared board",
        "tasks [--pending] [--in-progress] [--done]",
        "Lists tasks; add a flag to filter by state.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "BOARD",
        "teams claim",
        "Claim a task",
        "claim <task-id>",
        "Takes ownership of a task so two people do not work the same one.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "BOARD",
        "teams release",
        "Release a claimed task",
        "release <task-id>",
        "Puts the task back on the board without completing it.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "BOARD",
        "teams handoff",
        "Hand a task to someone",
        "handoff <task-id> <target> [message]",
        "Transfers the task and records why it moved.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "BOARD",
        "teams review",
        "Request a review",
        "review <task-id> <reviewer> [message]",
        "Asks a named teammate to review the task.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "SHARED WORK",
        "teams lock",
        "Lock a path for exclusive editing",
        "lock <path> [--ttl <seconds>]",
        "Stops two sessions editing the same file. The lock expires; it never blocks forever.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "SHARED WORK",
        "teams inbox",
        "Your team inbox",
        "inbox [--broadcast] [--ack]",
        "Messages addressed to you. `--ack` acknowledges what is shown.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "SHARED WORK",
        "teams audit",
        "Audit team activity",
        "audit [--range 7d] [--session <id>]",
        "Reads the recorded activity feed; nothing is sent to a model.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "MEMORY",
        "teams namespace",
        "Show or set the team namespace",
        "namespace [name]",
        "No argument shows the current namespace; a name sets it.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "MEMORY",
        "teams provenance",
        "Where team memories came from",
        "provenance [--limit <n>]",
        "A read-only attribution list for shared facts.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "MEMORY",
        "teams disputed",
        "Disputed team memories",
        "disputed",
        "Facts two sources disagree about, so they can be settled instead of trusted blindly.",
    ),
    act(
        "MEMORY",
        "teams enforce",
        "Enforce team quotas",
        "enforce",
        "Applies the org's storage and namespace limits; reports what it refused.",
    ),
    act(
        "TRANSFER",
        "teams import-export",
        "Import or export a transcript",
        "import-export --from-claude <path> | --export <path>",
        "Moves a session between this machine and another agent's format.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "LOCAL · NO ACCOUNT",
        "team namespace",
        "Local vault namespaces",
        "namespace",
        "Namespaces that exist on this machine; no org or account involved.",
    ),
    act(
        "LOCAL · NO ACCOUNT",
        "team inbox",
        "Local proposal review inbox",
        "inbox",
        "Proposals waiting for a decision on this machine.",
    ),
    act(
        "LOCAL · NO ACCOUNT",
        "team attribution",
        "Local attribution",
        "attribution",
        "Who wrote what, as recorded here.",
    ),
    act(
        "LOCAL · NO ACCOUNT",
        "team memory",
        "Local team-memory availability",
        "memory",
        "Says plainly what local team memory can and cannot do.",
    ),
];

/// Every `/org` operation. Keep this in `OrgCommand` order; the coverage test
/// is what keeps a new verb from being invisible here.
const ORG_ACTIONS: &[Action] = &[
    act(
        "ORGANIZATION",
        "org show",
        "Refresh the organization facts",
        "show",
        "Name, plan, your role and the org's counts. Read only.",
    ),
    act(
        "ORGANIZATION",
        "org rename",
        "Rename the organization",
        "rename <name>",
        "Owner or admin only.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "ORGANIZATION",
        "org seats",
        "Seat usage",
        "seats",
        "How many seats are used and how many the plan allows.",
    ),
    act(
        "ORGANIZATION",
        "org sso",
        "Show SSO configuration",
        "sso",
        "The identity provider and its status, as the control plane reports it.",
    ),
    act(
        "MEMBERS",
        "org members",
        "The member roster",
        "members",
        "Everyone in the org with their role.",
    ),
    act(
        "MEMBERS",
        "org add-member",
        "Add an existing account",
        "add-member <email> [--role owner|admin|member]",
        "The account must already exist. For a new person, send an invite.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "MEMBERS",
        "org set-role",
        "Change a member's role",
        "set-role <user-id> <role>",
        "`owner`, `admin` or `member`. Copy the user id from the roster.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "MEMBERS",
        "org remove-member",
        "Remove a member",
        "remove-member <user-id>",
        "Also removes their project grants and API keys. Asks again before it runs.",
    )
    .input(Input::Required(Prefill::None))
    .destructive(),
    act(
        "INVITES",
        "org invites",
        "Pending invites",
        "invites",
        "Every invite that has not been accepted or withdrawn.",
    ),
    act(
        "INVITES",
        "org invite",
        "Invite someone by email",
        "invite [email] [--role <role>]",
        "Opens the invite form. The link and code are shown once and never written to a session.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "INVITES",
        "org withdraw",
        "Withdraw an invite",
        "withdraw <id>",
        "The invite link stops working immediately. Asks again before it runs.",
    )
    .input(Input::Required(Prefill::None))
    .destructive(),
    act(
        "COMPLIANCE",
        "org ip-clause",
        "Show the IP clause",
        "ip-clause",
        "The org's current intellectual-property clause, verbatim.",
    ),
    act(
        "COMPLIANCE",
        "org dpa-clause",
        "Show the DPA clause",
        "dpa-clause",
        "The org's current data-processing agreement, verbatim.",
    ),
    act(
        "EXTENSIONS",
        "org extension-install",
        "Install an org extension",
        "extension-install <spec>",
        "Installs for the whole org, not just this machine.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "EXTENSIONS",
        "org extension-uninstall",
        "Uninstall an org extension",
        "extension-uninstall <name>",
        "Affects everyone in the org. Asks again before it runs.",
    )
    .input(Input::Required(Prefill::None))
    .destructive(),
    act(
        "NAMESPACE",
        "org namespace",
        "Show the vault namespace",
        "namespace",
        "The namespace org-shared memories are written under.",
    ),
    act(
        "NAMESPACE",
        "org namespace set",
        "Set the vault namespace",
        "namespace set <name>",
        "Changes where new org-shared facts land; existing facts stay where they are.",
    )
    .input(Input::Required(Prefill::None)),
];

/// The open tab already knows which id the next command should act on.
#[derive(Debug, Clone, Default)]
pub(crate) struct MenuContext {
    pub project: Option<String>,
    pub team: Option<String>,
}

#[derive(Debug)]
struct Prompt {
    action: &'static Action,
    text: String,
}

/// The modal. One instance lives on the directory overlay, so opening it from
/// any tab keeps its filter and position until it is closed.
#[derive(Debug, Default)]
pub(crate) struct ActionMenu {
    open_for: Option<DirectoryTab>,
    filter: String,
    /// Index into the filtered actions, never into a table.
    selected: usize,
    /// First display row drawn, including section headings.
    scroll: usize,
    prompt: Option<Prompt>,
    confirm: Option<&'static Action>,
    notice: Option<String>,
}

impl ActionMenu {
    pub(crate) fn is_open(&self) -> bool {
        self.open_for.is_some()
    }

    pub(crate) fn close(&mut self) {
        self.open_for = None;
        self.prompt = None;
        self.confirm = None;
        self.notice = None;
    }

    /// Open on `tab`, or close when it is already open on the same tab.
    #[cfg(test)]
    pub(crate) fn toggle(&mut self, tab: DirectoryTab) {
        if self.open_for == Some(tab) {
            self.close();
            return;
        }
        self.open_for = Some(tab);
        self.filter.clear();
        self.selected = 0;
        self.scroll = 0;
        self.prompt = None;
        self.confirm = None;
        self.notice = None;
    }

    fn table(tab: DirectoryTab) -> &'static [Action] {
        match tab {
            DirectoryTab::Projects => PROJECT_ACTIONS,
            DirectoryTab::Teams => TEAM_ACTIONS,
            DirectoryTab::Organization => ORG_ACTIONS,
        }
    }

    fn items(&self) -> &'static [Action] {
        self.open_for.map(Self::table).unwrap_or(&[])
    }

    /// Start one verb from the page's visible controls. The shortcut names the
    /// command outright, so the list is skipped; a destructive verb still asks
    /// for its confirmation, and a verb with arguments opens its prompt.
    pub(crate) fn begin(
        &mut self,
        tab: DirectoryTab,
        command: &str,
        usage: &str,
        ctx: &MenuContext,
        app: &mut App,
    ) -> OverlayAction {
        let Some(action) = Self::table(tab)
            .iter()
            .find(|action| action.command == command && action.usage == usage)
        else {
            return OverlayAction::None;
        };
        self.open_for = Some(tab);
        self.filter.clear();
        self.selected = 0;
        self.scroll = 0;
        self.notice = None;
        self.confirm = None;
        if action.risk == Risk::Destructive {
            self.confirm = Some(action);
            return OverlayAction::None;
        }
        match action.input {
            Input::None => self.submit(action, "", app),
            Input::Optional(prefill) | Input::Required(prefill) => {
                let text = self.prefill(prefill, ctx);
                self.prompt = Some(Prompt { action, text });
                OverlayAction::None
            }
        }
    }

    fn filtered(&self) -> Vec<&'static Action> {
        let needle = self.filter.trim().to_lowercase();
        self.items()
            .iter()
            .filter(|action| {
                needle.is_empty()
                    || action.title.to_lowercase().contains(&needle)
                    || action.command.contains(&needle)
                    || action.usage.to_lowercase().contains(&needle)
            })
            .collect()
    }

    fn reset_selection(&mut self) {
        self.selected = 0;
        self.scroll = 0;
        self.confirm = None;
        self.notice = None;
    }

    fn move_by(&mut self, delta: isize) {
        let count = self.filtered().len();
        if count == 0 {
            self.selected = 0;
            return;
        }
        let next = self.selected as isize + delta;
        self.selected = next.clamp(0, (count - 1) as isize) as usize;
        self.confirm = None;
        self.notice = None;
    }

    fn prefill(&self, prefill: Prefill, ctx: &MenuContext) -> String {
        match prefill {
            Prefill::None => String::new(),
            Prefill::Selected => {
                let id = match self.open_for {
                    Some(DirectoryTab::Projects) => ctx.project.as_deref(),
                    Some(DirectoryTab::Teams) => ctx.team.as_deref(),
                    _ => None,
                };
                id.map(|id| format!("{id} ")).unwrap_or_default()
            }
        }
    }

    /// Write the command into the composer and submit it. Everything the menu
    /// can do is a slash line the session already understands.
    fn submit(&self, action: &Action, argument: &str, app: &mut App) -> OverlayAction {
        let mut line = format!("/{}", action.command);
        let argument = argument.trim();
        if !argument.is_empty() {
            line.push(' ');
            line.push_str(argument);
        }
        line.push_str(action.suffix);
        app.input = line;
        app.cursor = app.input.chars().count();
        app.pending_submit = true;
        OverlayAction::Close
    }

    pub(crate) fn handle_key(
        &mut self,
        key: KeyEvent,
        ctx: &MenuContext,
        app: &mut App,
    ) -> OverlayAction {
        if !self.is_open() {
            return OverlayAction::None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if key.code == KeyCode::Esc {
            if self.prompt.is_some() {
                self.prompt = None;
                self.notice = None;
                return OverlayAction::None;
            }
            self.close();
            return OverlayAction::None;
        }

        if let Some(mut prompt) = self.prompt.take() {
            match key.code {
                KeyCode::Enter => {
                    if prompt.text.trim().is_empty()
                        && matches!(prompt.action.input, Input::Required(_))
                    {
                        self.notice = Some("this command needs an argument".to_string());
                        self.prompt = Some(prompt);
                        return OverlayAction::None;
                    }
                    return self.submit(prompt.action, &prompt.text, app);
                }
                KeyCode::Backspace => {
                    prompt.text.pop();
                }
                KeyCode::Char('u') if ctrl => prompt.text.clear(),
                KeyCode::Char(ch) if !ctrl => prompt.text.push(ch),
                _ => {}
            }
            self.prompt = Some(prompt);
            return OverlayAction::None;
        }

        match key.code {
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-8),
            KeyCode::PageDown => self.move_by(8),
            KeyCode::Home => {
                self.selected = 0;
                self.confirm = None;
            }
            KeyCode::End => {
                self.selected = self.filtered().len().saturating_sub(1);
                self.confirm = None;
            }
            KeyCode::Enter => {
                let filtered = self.filtered();
                let Some(action) = filtered.get(self.selected).copied() else {
                    return OverlayAction::None;
                };
                if action.risk == Risk::Destructive && self.confirm != Some(action) {
                    self.confirm = Some(action);
                    self.notice = None;
                    return OverlayAction::None;
                }
                match action.input {
                    Input::None => return self.submit(action, "", app),
                    Input::Optional(prefill) | Input::Required(prefill) => {
                        self.prompt = Some(Prompt {
                            action,
                            text: self.prefill(prefill, ctx),
                        });
                        self.confirm = None;
                        self.notice = None;
                    }
                }
            }
            KeyCode::Backspace => {
                self.filter.pop();
                self.reset_selection();
            }
            KeyCode::Char(ch) if !ctrl => {
                self.filter.push(ch);
                self.reset_selection();
            }
            _ => {}
        }
        OverlayAction::None
    }

    pub(crate) fn render(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        tab: DirectoryTab,
        ctx: &MenuContext,
    ) {
        if !self.is_open() || area.width < 20 || area.height < 8 {
            return;
        }
        let t = tokens();
        let width = area.width.saturating_sub(6).clamp(44, 92);
        let height = area.height.saturating_sub(4).clamp(10, 26);
        let x = area.x + (area.width.saturating_sub(width)) / 2;
        let y = area.y + (area.height.saturating_sub(height)) / 2;
        let modal = Rect::new(x, y, width, height);

        frame.render_widget(Clear, modal);
        let filtered = self.filtered();
        let block = Block::default()
            .title(Line::from(vec![
                Span::styled(
                    format!(" COMMANDS · {} ", tab.label().to_uppercase()),
                    Style::default().fg(t.accent).add_modifier(BOLD),
                ),
                Span::styled(
                    format!(
                        "{} {}",
                        filtered.len(),
                        plural(filtered.len(), "verb", "verbs")
                    ),
                    Style::default().fg(t.muted),
                ),
            ]))
            .title_alignment(Alignment::Left)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(blend(t.canvas, t.accent, 65)))
            .style(Style::default().bg(modal_ground(t)));
        let inner = block.inner(modal);
        frame.render_widget(block, modal);
        if inner.height < 5 {
            return;
        }

        // Filter line.
        let filter_line = Line::from(vec![
            Span::styled(" / ", Style::default().fg(t.accent).add_modifier(BOLD)),
            Span::styled(
                if self.filter.is_empty() {
                    "type to filter commands".to_string()
                } else {
                    self.filter.clone()
                },
                Style::default().fg(if self.filter.is_empty() {
                    t.muted
                } else {
                    t.text
                }),
            ),
        ]);
        frame.render_widget(
            Paragraph::new(filter_line),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );

        // Three rows are reserved below the list: the argument line (or the
        // selected command's detail), and the key hints.
        let list_top = inner.y.saturating_add(2);
        let list_height = inner.height.saturating_sub(5) as usize;
        let rows = self.display_rows(&filtered);
        let selected_row = rows
            .iter()
            .position(|row| matches!(row, Row::Action(index) if *index == self.selected))
            .unwrap_or(0);
        if selected_row < self.scroll {
            self.scroll = selected_row;
        } else if list_height > 0 && selected_row >= self.scroll + list_height {
            self.scroll = selected_row + 1 - list_height;
        }
        self.scroll = self
            .scroll
            .min(rows.len().saturating_sub(list_height.max(1)));

        let mut lines = Vec::new();
        for row in rows.iter().skip(self.scroll).take(list_height) {
            match row {
                Row::Section(section) => lines.push(Line::from(Span::styled(
                    format!(" {section}"),
                    Style::default().fg(t.muted).add_modifier(BOLD),
                ))),
                Row::Action(index) => {
                    let action = filtered[*index];
                    lines.push(self.action_line(action, *index == self.selected, inner.width, t));
                }
            }
        }
        if lines.is_empty() {
            lines.push(Line::from(Span::styled(
                "  no command matches this filter",
                Style::default().fg(t.muted),
            )));
        }
        frame.render_widget(
            Paragraph::new(lines),
            Rect::new(inner.x, list_top, inner.width, list_height as u16),
        );

        // Detail, prompt or confirmation, one row above the hints.
        let detail_y = inner.bottom().saturating_sub(3);
        let detail = self.detail_line(&filtered, ctx, t, inner.width);
        frame.render_widget(
            Paragraph::new(detail),
            Rect::new(inner.x, detail_y, inner.width, 1),
        );
        let keys = if self.prompt.is_some() {
            "enter run · esc back · ctrl+u clear"
        } else if self.confirm.is_some() {
            "enter again to confirm · esc cancel"
        } else {
            "↑↓ move · type filter · enter run · esc close"
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" {keys}"),
                Style::default().fg(t.muted),
            ))),
            Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 1),
        );
    }

    fn action_line(
        &self,
        action: &'static Action,
        selected: bool,
        width: u16,
        t: Tokens,
    ) -> Line<'static> {
        let width = width as usize;
        let usage_width = (width / 3).clamp(10, 34);
        let title_width = width.saturating_sub(usage_width + 4).max(8);
        let (title_style, hint_style) = if selected {
            (
                Style::default()
                    .fg(t.canvas)
                    .bg(t.accent)
                    .add_modifier(BOLD),
                Style::default().fg(t.canvas).bg(t.accent),
            )
        } else {
            (Style::default().fg(t.text), Style::default().fg(t.muted))
        };
        let mut text = format!(
            " {}{:<title_width$}{:>usage_width$}",
            if selected { "› " } else { "  " },
            shorten(action.title, title_width),
            shorten(action.usage, usage_width),
            title_width = title_width,
            usage_width = usage_width,
        );
        if action.risk == Risk::Destructive {
            text.push('!');
        } else {
            text.push(' ');
        }
        if selected {
            // Pad the fill so the highlight reaches the right border.
            let pad = width.saturating_sub(text.chars().count());
            text.push_str(&" ".repeat(pad));
        }
        let style = if selected { hint_style } else { title_style };
        Line::from(Span::styled(text, style))
    }

    fn detail_line(
        &self,
        filtered: &[&'static Action],
        _ctx: &MenuContext,
        t: Tokens,
        _width: u16,
    ) -> Line<'static> {
        if let Some(prompt) = &self.prompt {
            let mut spans = vec![
                Span::styled(
                    format!(" /{} ", prompt.action.command),
                    Style::default().fg(t.accent).add_modifier(BOLD),
                ),
                Span::styled(prompt.text.clone(), Style::default().fg(t.text)),
                Span::styled("▌", Style::default().fg(t.accent)),
            ];
            if let Some(notice) = &self.notice {
                spans.push(Span::styled(
                    format!("  {notice}"),
                    Style::default().fg(t.warning),
                ));
            }
            return Line::from(spans);
        }
        if let Some(action) = self.confirm {
            return Line::from(Span::styled(
                format!(
                    " ! {} cannot be undone — enter again to run it",
                    action.title
                ),
                Style::default().fg(t.warning).add_modifier(BOLD),
            ));
        }
        match filtered.get(self.selected) {
            Some(action) => Line::from(vec![
                Span::styled(format!(" {}  ", action.usage), Style::default().fg(t.muted)),
                Span::styled(action.detail.to_string(), Style::default().fg(t.text)),
            ]),
            None => Line::from(Span::styled(
                " clear the filter with backspace to see every command",
                Style::default().fg(t.muted),
            )),
        }
    }

    fn display_rows(&self, filtered: &[&'static Action]) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut section = "";
        for (index, action) in filtered.iter().enumerate() {
            if action.section != section {
                section = action.section;
                rows.push(Row::Section(section));
            }
            rows.push(Row::Action(index));
        }
        rows
    }

    pub(crate) fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        if !self.is_open() {
            return Vec::new();
        }
        vec![
            ("esc", "close the command menu"),
            ("type", "filter the commands"),
            ("enter", "run the highlighted command"),
            ("esc", "close the menu"),
        ]
    }
}

#[derive(Debug)]
enum Row {
    Section(&'static str),
    Action(usize),
}

fn plural(count: usize, one: &'static str, many: &'static str) -> &'static str {
    if count == 1 { one } else { many }
}

fn modal_ground(t: Tokens) -> Color {
    match t.canvas {
        Color::Rgb(r, g, b) if (r as u16 + g as u16 + b as u16) < 384 => Color::Rgb(0, 0, 0),
        _ => t.surface,
    }
}

fn blend(base: Color, tint: Color, percent: u8) -> Color {
    let (Color::Rgb(br, bg, bb), Color::Rgb(tr, tg, tb)) = (base, tint) else {
        return base;
    };
    let p = percent.min(100) as u32;
    let mix = |b: u8, t: u8| ((b as u32 * (100 - p) + t as u32 * p) / 100) as u8;
    Color::Rgb(mix(br, tr), mix(bg, tg), mix(bb, tb))
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let keep = max.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(tab: DirectoryTab) -> ActionMenu {
        let mut menu = ActionMenu::default();
        menu.toggle(tab);
        menu
    }

    fn app() -> App {
        App::new("s", false)
    }

    fn context() -> MenuContext {
        MenuContext {
            project: Some("p-1".into()),
            team: Some("t-1".into()),
        }
    }

    #[test]
    fn the_tables_cover_every_cli_verb() {
        let source = include_str!("../../cli.rs");
        for (header, verb, table) in [
            ("pub enum ProjectsCommand {", "projects", PROJECT_ACTIONS),
            ("pub enum TeamsCommand {", "teams", TEAM_ACTIONS),
            ("pub enum OrgCommand {", "org", ORG_ACTIONS),
        ] {
            let names = variants(enum_body(source, header));
            assert!(!names.is_empty(), "{header} parsed no variants");
            for name in names {
                assert!(
                    table
                        .iter()
                        .any(|action| action.command == format!("{verb} {name}")),
                    "{verb} {name} exists in cli.rs but is missing from the command menu"
                );
            }
        }
    }

    #[test]
    fn every_table_row_names_a_real_verb_and_has_a_unique_line() {
        let mut seen = std::collections::HashSet::new();
        for table in [PROJECT_ACTIONS, TEAM_ACTIONS, ORG_ACTIONS] {
            for action in table {
                assert!(
                    action.command.starts_with("projects ")
                        || action.command.starts_with("teams ")
                        || action.command.starts_with("team ")
                        || action.command.starts_with("org "),
                    "{} is not a directory verb",
                    action.command
                );
                assert!(!action.title.is_empty(), "{}", action.command);
                assert!(!action.detail.is_empty(), "{}", action.command);
                let key = format!("{}{}{}", action.command, action.usage, action.suffix);
                assert!(
                    seen.insert(key),
                    "duplicate menu row for {}",
                    action.command
                );
            }
        }
    }

    #[test]
    fn pressing_enter_on_a_plain_command_runs_the_slash_line() {
        let mut menu = menu(DirectoryTab::Projects);
        let mut app = app();
        menu.filter = "refresh the project list".into();
        assert_eq!(menu.selected, 0);
        assert_eq!(
            menu.handle_key(KeyEvent::from(KeyCode::Enter), &context(), &mut app),
            OverlayAction::Close
        );
        assert_eq!(app.input, "/projects list");
        assert!(app.pending_submit);
    }

    #[test]
    fn an_argument_prompt_prefills_the_selected_project_and_appends_the_suffix() {
        let mut menu = menu(DirectoryTab::Projects);
        menu.filter = "Delete the selected project".into();
        let mut app = app();
        menu.handle_key(KeyEvent::from(KeyCode::Enter), &context(), &mut app);
        assert!(menu.confirm.is_some(), "the first Enter asks again");
        assert_eq!(
            menu.handle_key(KeyEvent::from(KeyCode::Enter), &context(), &mut app),
            OverlayAction::None
        );
        let prompt = menu.prompt.as_ref().expect("a prompt for the argument");
        assert_eq!(prompt.text, "p-1 ");
        assert_eq!(
            menu.handle_key(KeyEvent::from(KeyCode::Enter), &context(), &mut app),
            OverlayAction::Close
        );
        assert_eq!(app.input, "/projects delete p-1 --yes");
        assert!(app.pending_submit);
    }

    #[test]
    fn a_required_argument_is_not_sent_empty() {
        let mut menu = menu(DirectoryTab::Teams);
        menu.filter = "Join an organization".into();
        let mut app = app();
        menu.handle_key(KeyEvent::from(KeyCode::Enter), &context(), &mut app);
        assert!(menu.prompt.is_some());
        assert_eq!(
            menu.handle_key(KeyEvent::from(KeyCode::Enter), &context(), &mut app),
            OverlayAction::None
        );
        assert!(app.input.is_empty());
        assert!(
            menu.notice
                .as_deref()
                .unwrap_or("")
                .contains("needs an argument"),
            "a refusal must say why"
        );
    }

    #[test]
    fn typing_filters_without_running_anything() {
        let mut menu = menu(DirectoryTab::Organization);
        let mut app = app();
        for ch in "invite".chars() {
            menu.handle_key(KeyEvent::from(KeyCode::Char(ch)), &context(), &mut app);
        }
        let names: Vec<&str> = menu.filtered().iter().map(|action| action.title).collect();
        assert!(names.iter().any(|title| title.contains("Invite")));
        assert!(!names.iter().any(|title| title.contains("Seat usage")));
        assert!(app.input.is_empty(), "typing never runs a command");
        assert!(!app.pending_submit);
    }

    #[test]
    fn esc_closes_the_prompt_first_then_the_menu() {
        let mut menu = menu(DirectoryTab::Teams);
        let mut app = app();
        menu.filter = "Create a team".into();
        menu.handle_key(KeyEvent::from(KeyCode::Enter), &context(), &mut app);
        assert!(menu.prompt.is_some());
        menu.handle_key(KeyEvent::from(KeyCode::Esc), &context(), &mut app);
        assert!(menu.prompt.is_none());
        assert!(menu.is_open());
        menu.handle_key(KeyEvent::from(KeyCode::Esc), &context(), &mut app);
        assert!(!menu.is_open());
    }

    #[test]
    fn toggling_closes_the_same_tab_and_reopens_elsewhere_fresh() {
        let mut menu = menu(DirectoryTab::Teams);
        menu.filter = "claim".into();
        menu.toggle(DirectoryTab::Teams);
        assert!(!menu.is_open());
        menu.toggle(DirectoryTab::Organization);
        assert!(menu.is_open());
        assert!(menu.filter.is_empty(), "a new tab starts unfiltered");
    }

    /// The body of an enum, from its header to the closing brace at column 0.
    fn enum_body<'a>(source: &'a str, header: &str) -> &'a str {
        let start = source
            .find(header)
            .unwrap_or_else(|| panic!("{header} is not in cli.rs"))
            + header.len();
        let rest = &source[start..];
        let end = rest.find("\n}").unwrap_or(rest.len());
        &rest[..end]
    }

    /// Variant names, with `#[command(name = "…")]` honoured and PascalCase
    /// folded to the kebab-case clap name.
    fn variants(body: &str) -> Vec<String> {
        let mut names = Vec::new();
        for raw in body.lines() {
            let line = raw.trim();
            if let Some(rest) = line.strip_prefix("#[command(name = \"") {
                if let Some(name) = rest.split('"').next() {
                    names.push(name.to_string());
                }
                continue;
            }
            if line.is_empty()
                || line.starts_with("//")
                || line.starts_with('#')
                || line.starts_with('}')
            {
                continue;
            }
            let head = line.split(['(', ',', '{']).next().unwrap_or("").trim();
            if head.is_empty()
                || !head
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_uppercase())
                || !head
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            {
                continue;
            }
            names.push(kebab(head));
        }
        names.sort();
        names.dedup();
        names
    }

    fn kebab(pascal: &str) -> String {
        let mut out = String::new();
        for (index, ch) in pascal.chars().enumerate() {
            if ch.is_ascii_uppercase() && index > 0 {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
        }
        out
    }

    #[test]
    fn the_variant_reader_handles_the_three_shapes_in_cli_rs() {
        let body = r#"
    /// doc
    Join(TeamsJoinArgs),
    #[command(name = "list")]
    List(TeamsListArgs),
    Seats,
    Namespace(OrgNamespaceArgs),
    #[command(name = "import-export")]
    ImportExport(TeamsImportExportArgs),
"#;
        assert_eq!(
            variants(body),
            vec!["import-export", "join", "list", "namespace", "seats"]
        );
    }
}
