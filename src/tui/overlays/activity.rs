//! Work — one ranked surface for everything this session started or can start.
//!
//! Runs and commands share a single list ordered by what needs the person most:
//! waiting-on-you first, then live work, then history. `1/2/3` narrows the same
//! surface to runs or commands without changing screens — a filter, not a tab.
//! The vocabulary is Memnoth's own (`delegate`, `run`, `job`, `worktree`), not
//! a borrowed category taxonomy.

use std::path::Path;
use std::process::Command;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use crate::output::ellipsize;
use crate::tui::agents::{self, AgentStatus};
use crate::tui::app::{App, EntryRole};
use crate::tui::jobs::JobStatus;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::{Tokens, tokens};

const FILTERS: [WorkFilter; 3] = [WorkFilter::All, WorkFilter::Runs, WorkFilter::Commands];

/// Rows the Work panel takes when docked in the composer's place. The transcript
/// above keeps the rest of the frame; Up restores the composer.
pub const DOCKED_HEIGHT: u16 = 14;
/// Never dock into fewer rows: the filter row, list, detail and footer all need
/// room or the panel becomes unreadable.
pub const MIN_DOCKED_HEIGHT: u16 = 9;

/// A selected row is ink, not a fill: accent foreground plus bold, so no orange
/// band covers the text. The literal `›` pointer stays its own cue; under
/// NO_COLOR reverse video carries the meaning without asking for colour.
fn selection(t: Tokens) -> Style {
    if t.colored() {
        Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().add_modifier(Modifier::REVERSED)
    }
}

/// State words are drawn literally; colour is a redundant second cue only.
fn state_color(state: &str, t: Tokens) -> Color {
    match state {
        "waiting" | "orphaned" | "failed" | "parked" => t.error,
        "running" | "starting" | "queued" => t.text,
        "done" | "completed" => t.success,
        _ => t.muted,
    }
}

/// Compact state mark that rides beside the literal state word. Colour is
/// redundant; the glyph and the word carry the meaning in plain terminals.
fn state_glyph(state: &str) -> &'static str {
    match state {
        "waiting" => "!",
        "orphaned" => "?",
        "failed" => "×",
        "running" => "●",
        "starting" => "◐",
        "queued" => "○",
        "parked" => "‖",
        "done" | "completed" => "✓",
        "stopped" => "■",
        _ => "·",
    }
}

/// One subtle kind mark merged into the title column, never its own dead
/// column: run, shell command, or an action this surface can start.
fn kind_glyph(kind: WorkKind) -> &'static str {
    match kind {
        WorkKind::Run => "◆",
        WorkKind::Command => "❯",
        WorkKind::Action => "+",
    }
}

/// Build one single-line row. Returns whether the inline detail was clipped so
/// the caller can show the full description as a quiet second line directly
/// beneath the selected row.
fn row_line(row: &WorkRow, selected: bool, avail: usize, t: Tokens) -> (Line<'static>, bool) {
    let pointer = if selected { "› " } else { "  " };
    let pointer_style = if selected {
        selection(t)
    } else {
        Style::default()
    };
    let indent_width = row.depth * 2;
    let base = 2 + indent_width + 2;

    let state_mark = if row.state.is_empty() {
        ""
    } else {
        state_glyph(&row.state)
    };
    let state_len = if row.state.is_empty() {
        0
    } else {
        2 + state_mark.chars().count() + 1 + row.state.chars().count()
    };

    let mut content_width = avail.saturating_sub(base);
    // The badge yields before the title/state do. Cap it so a long model name
    // cannot starve the row on a narrow pane.
    let badge_room = content_width.saturating_sub(state_len + 10).min(16);
    let badge = if row.badge.is_empty() || badge_room < 2 {
        String::new()
    } else {
        ellipsize(&row.badge, badge_room)
    };
    let badge_width = badge.chars().count();
    let badge_reserve = if badge_width > 0 { badge_width + 2 } else { 0 };
    content_width = content_width.saturating_sub(badge_reserve);

    let mut state_text = if row.state.is_empty() {
        String::new()
    } else {
        format!("  {state_mark} {}", row.state)
    };
    if !state_text.is_empty() && content_width.saturating_sub(state_text.chars().count()) == 0 {
        state_text.clear();
    }
    let state_width = state_text.chars().count();
    let title_room = content_width.saturating_sub(state_width);
    let title = ellipsize(&row.title, title_room);
    let title_used = title.chars().count();
    let title_style = if selected {
        selection(t).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.text)
    };
    let mark_style = if selected {
        selection(t).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.muted)
    };
    let kind = kind_glyph(row.kind);
    let mut spans = vec![
        Span::styled(pointer, pointer_style),
        Span::raw(" ".repeat(indent_width)),
        Span::styled(format!("{kind} "), mark_style),
        Span::styled(title, title_style),
    ];
    let mut used = base + title_used;
    if !state_text.is_empty() {
        spans.push(Span::styled(
            state_text,
            Style::default().fg(state_color(&row.state, t)),
        ));
        used += state_width;
    }

    let detail_full = row.detail.chars().count();
    let remaining = content_width.saturating_sub(title_used + state_width);
    let mut detail_truncated = false;
    if !row.detail.is_empty() {
        if remaining > 3 {
            let detail = ellipsize(&row.detail, remaining - 2);
            detail_truncated = detail.chars().count() < detail_full;
            used += 2 + detail.chars().count();
            spans.push(Span::styled(
                format!("  {detail}"),
                Style::default().fg(t.muted),
            ));
        } else {
            detail_truncated = true;
        }
    }

    if !badge.is_empty() {
        let gap = avail.saturating_sub(used + badge_width);
        if gap > 0 {
            spans.push(Span::raw(" ".repeat(gap)));
        }
        spans.push(Span::styled(badge, Style::default().fg(t.muted)));
    }

    (Line::from(spans), detail_truncated)
}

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

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum WorkFilter {
    #[default]
    All,
    Runs,
    Commands,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkKind {
    Run,
    Command,
    Action,
}

#[derive(Debug, Clone)]
enum RowAction {
    Run(String),
    Job(String),
    Tool(String),
    Delegate,
    RunCommand,
}

#[derive(Debug, Clone)]
struct WorkRow {
    kind: WorkKind,
    /// The literal state word, always drawn as text.
    state: String,
    /// Primary label (task or command).
    title: String,
    /// Supporting detail: model, cwd, exit, tail — drawn muted.
    detail: String,
    /// Optional trailing badge (unread mark, exit code).
    badge: String,
    /// Urgency key for the single ranked list.
    rank: String,
    /// Tree indentation for child runs.
    depth: usize,
    action: RowAction,
}

#[derive(Debug, Default)]
pub(crate) struct ActivityOverlay {
    visible: bool,
    filter: WorkFilter,
    selected: usize,
    query: String,
    notice: Option<String>,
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
            for job in app.jobs.newest_first() {
                let state = job_status(job.status).to_string();
                let tail = job.tail(1).pop().unwrap_or_default();
                let detail = format!(
                    "{} · {}",
                    ellipsize(&job.command, 34),
                    ellipsize(tail.trim(), 28)
                );
                rows.push(WorkRow {
                    kind: WorkKind::Command,
                    state: state.clone(),
                    title: format!("#{}", job.id),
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

        // Actions are always available and sort last.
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
                if let Some(job) = app.jobs.get(&id) {
                    let tail = job.tail(40);
                    let body = if tail.is_empty() {
                        format!("{} · {} · no output yet", id, job.status.label())
                    } else {
                        format!("{} · {}\n{}", id, job.status.label(), tail.join("\n"))
                    };
                    app.push(EntryRole::Answer, body);
                }
                OverlayAction::Close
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

impl Overlay for ActivityOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Activity
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.filter = WorkFilter::All;
        self.selected = 0;
        self.query.clear();
        self.notice = None;
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        if let Some(filter) = WorkFilter::from_key(key.code) {
            self.filter = filter;
            self.selected = 0;
            self.query.clear();
            self.notice = None;
            return OverlayAction::None;
        }
        match key.code {
            KeyCode::Tab | KeyCode::Right => {
                self.filter = self.filter.next(1);
                self.selected = 0;
                self.query.clear();
                self.notice = None;
                OverlayAction::None
            }
            KeyCode::BackTab | KeyCode::Left => {
                self.filter = self.filter.next(-1);
                self.selected = 0;
                self.query.clear();
                self.notice = None;
                OverlayAction::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.move_selection(app, 1);
                OverlayAction::None
            }
            // Up is the symmetric exit: Down on an empty composer opened Work,
            // so Up closes it and brings the composer back. `k` still walks the
            // list for anyone who expects vim keys.
            KeyCode::Up => OverlayAction::Close,
            KeyCode::Char('k') => {
                self.move_selection(app, -1);
                OverlayAction::None
            }
            // Specific chars with meaning must precede the query-append arm.
            KeyCode::Char('X') => {
                if let Some(WorkRow {
                    action: RowAction::Job(id),
                    ..
                }) = self.rows(app).get(self.selected)
                {
                    match app.jobs.cancel(id) {
                        Ok(true) => {
                            app.sync_jobs();
                            self.notice = Some(format!("Stopped job {id}."));
                        }
                        Ok(false) => self.notice = Some(format!("Job {id} already finished.")),
                        Err(error) => self.notice = Some(format!("Could not stop {id}: {error}")),
                    }
                }
                OverlayAction::None
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                if c == '/' && self.query.is_empty() {
                    return OverlayAction::None;
                }
                self.query.push(c);
                self.clamp(self.rows(app).len());
                self.selected = 0;
                OverlayAction::None
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.clamp(self.rows(app).len());
                OverlayAction::None
            }
            KeyCode::Esc => {
                if !self.query.is_empty() {
                    self.query.clear();
                    self.clamp(self.rows(app).len());
                    OverlayAction::None
                } else {
                    OverlayAction::Close
                }
            }
            KeyCode::Enter => self.activate(app),
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        let t = tokens();
        // The Work surface is docked in the composer's band, not floated over
        // the frame: it fills the rectangle it is given. Callers pass the whole
        // frame only for the legacy floating case, where we still centre a card.
        let rect = if area.height > DOCKED_HEIGHT + 4 {
            let width = area.width.saturating_sub(2).min(96);
            let height = area.height.saturating_sub(2).min(22);
            let x = area.x + (area.width - width) / 2;
            let y = area.y + (area.height - height) / 2;
            Rect::new(x, y, width, height)
        } else {
            area
        };
        if rect.width < 40 || rect.height < MIN_DOCKED_HEIGHT {
            frame.render_widget(
                Paragraph::new("Resize the terminal to open Work")
                    .style(Style::default().fg(t.muted))
                    .alignment(Alignment::Center),
                area,
            );
            return;
        }
        crate::tui::theme::clear_with(frame, rect, crate::tui::theme::tokens().surface);
        // The card owns the whole screen, not just its own rectangle: letting
        // the transcript show through above the first row is noise the eye
        // reads as part of the card.
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        frame.render_widget(Block::default().style(Style::default().bg(t.surface)), area);
        frame.render_widget(Block::default().style(Style::default().bg(t.surface)), rect);
        // One quiet gutter for everything, so the title, tabs, rows and footer
        // share the same left edge. Two columns hold the selection pointer and
        // a matching right margin keeps the pane breathable without a frame.
        let inner = Rect::new(
            rect.x + 2,
            rect.y + 1,
            rect.width.saturating_sub(4),
            rect.height.saturating_sub(2),
        );
        let rows = self.rows(app);
        self.clamp(rows.len());
        let counts: Vec<usize> = FILTERS
            .iter()
            .map(|filter| self.rows_for_filter(app, *filter).len())
            .collect();
        let header = self.header_lines(&counts, inner.width as usize, t);
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(header.len() as u16), // title, tabs, search
                Constraint::Length(1),                   // hairline rule
                Constraint::Min(1),                      // list + selected detail
                Constraint::Length(1),                   // footer
            ])
            .split(inner);
        frame.render_widget(Paragraph::new(header), chunks[0]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "─".repeat(inner.width as usize),
                Style::default().fg(t.border),
            ))),
            chunks[1],
        );

        // Single-line rows. The selected row expands in place to one quiet
        // muted line only when its inline detail had to be clipped, so the
        // description sits under the row instead of in a fixed bottom drawer.
        let body_area = chunks[2];
        let body_width = body_area.width as usize;
        let body_height = body_area.height as usize;
        let selected_row = rows.get(self.selected);
        let selected_preview = selected_row.map(|row| row_line(row, true, body_width, t));
        let reserve_detail = selected_preview
            .as_ref()
            .is_some_and(|(_, truncated)| *truncated)
            && body_height >= 2;
        let visible_rows = body_height
            .saturating_sub(usize::from(reserve_detail))
            .max(1);
        let start = self.selected.saturating_sub(visible_rows.saturating_sub(1));
        let mut lines: Vec<Line<'static>> = Vec::new();
        for (offset, row) in rows.iter().skip(start).take(visible_rows).enumerate() {
            let index = start + offset;
            let selected = index == self.selected;
            let line = if selected {
                selected_preview
                    .as_ref()
                    .map(|(line, _)| line.clone())
                    .unwrap_or_else(|| row_line(row, true, body_width, t).0)
            } else {
                row_line(row, false, body_width, t).0
            };
            lines.push(line);
            if selected && reserve_detail {
                let prefix = 4 + row.depth * 2;
                let room = body_width.saturating_sub(prefix);
                if room > 0 {
                    lines.push(Line::from(vec![
                        Span::raw(" ".repeat(prefix)),
                        Span::styled(ellipsize(&row.detail, room), Style::default().fg(t.muted)),
                    ]));
                }
            }
        }
        if rows.is_empty() {
            let message = if self.query.is_empty() {
                "No running work.".to_string()
            } else {
                format!(
                    "No work matches \"{}\".",
                    ellipsize(&self.query, body_width.saturating_sub(22).max(1))
                )
            };
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(message, Style::default().fg(t.muted)),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), body_area);

        // Footer: one line, never wrapped. Contextual keys only: Up closes Work,
        // Down/k move, enter opens, shift-x stops a job (plain x types into
        // the search), 1/2/3 filter, typing searches. A notice takes the row
        // until it clears instead of colliding with the hint.
        let footer_width = chunks[3].width as usize;
        let footer = if let Some(notice) = self.notice.as_deref() {
            Line::from(Span::styled(
                ellipsize(notice, footer_width),
                Style::default().fg(t.accent),
            ))
        } else {
            Line::from(Span::styled(
                self.footer_for_width(footer_width),
                Style::default().fg(t.muted),
            ))
        };
        frame.render_widget(Paragraph::new(footer), chunks[3]);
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

fn set_prompt(app: &mut App, value: &str) {
    app.input = value.to_string();
    app.cursor = app.input.chars().count();
    app.sync_slash();
}

fn open_system_terminal(root: &Path) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        if Command::new("wt.exe")
            .args([
                "-w",
                "0",
                "new-tab",
                "--title",
                "Memnoth shell",
                "--startingDirectory",
            ])
            .arg(root)
            .current_dir(root)
            .spawn()
            .is_ok()
        {
            return Ok(());
        }
        Command::new("cmd.exe")
            .args(["/C", "start", "", "powershell.exe", "-NoExit", "-NoLogo"])
            .current_dir(root)
            .spawn()?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        let shell_path = root.to_string_lossy().replace('\'', "'\\''");
        let script = format!(
            "tell application \"Terminal\" to do script \"cd -- '{shell_path}'; exec $SHELL -l\""
        )
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
        Command::new("osascript").args(["-e", &script]).spawn()?;
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        let candidates: [(&str, &[&str]); 4] = [
            ("x-terminal-emulator", &[]),
            ("gnome-terminal", &["--"]),
            ("konsole", &["--separate"]),
            ("xterm", &["-e", "sh", "-l"]),
        ];
        for (program, args) in candidates {
            if Command::new(program)
                .args(args)
                .current_dir(root)
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
        anyhow::bail!("no supported terminal emulator was found")
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = root;
        anyhow::bail!("opening a system shell is not supported on this platform")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::theme::Palette;

    #[test]
    fn selection_stays_visible_without_colour() {
        let plain = selection(Tokens::for_palette(Palette::NoColor));
        assert_eq!(plain.fg, None);
        assert_eq!(plain.bg, None);
        assert!(
            plain.add_modifier.contains(Modifier::REVERSED),
            "reverse video is the only thing marking the row when colour is gone"
        );

        let t = Tokens::for_palette(Palette::Dark);
        let themed = selection(t);
        // Ink-only: accent foreground + bold, never a selected_bg band.
        assert_eq!(
            themed.fg,
            Some(t.accent),
            "selection is accent ink, not near-black selected_fg"
        );
        assert_eq!(themed.bg, None, "a selected row must have no fill");
        assert!(
            themed.add_modifier.contains(Modifier::BOLD),
            "bold carries the selection in ink"
        );
    }

    #[test]
    fn state_colours_are_semantic_and_never_the_only_signal() {
        let plain = Tokens::for_palette(Palette::NoColor);
        for state in [
            "starting",
            "running",
            "waiting",
            "done",
            "completed",
            "failed",
            "stopped",
            "orphaned",
            "parked",
            "queued",
        ] {
            assert_eq!(
                state_color(state, plain),
                Color::Reset,
                "{state} must have no colour under NO_COLOR"
            );
        }

        let t = Tokens::for_palette(Palette::Dark);
        assert_eq!(state_color("failed", t), t.error);
        assert_eq!(state_color("orphaned", t), t.error);
        assert_eq!(state_color("done", t), t.success);
        assert_eq!(state_color("running", t), t.text);
    }

    #[test]
    fn up_restores_the_composer_while_k_still_walks_the_list() {
        let mut overlay = ActivityOverlay::new();
        // Down on an empty composer opened Work; Up must hand control back.
        overlay.show();
        let up = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Up,
            crossterm::event::KeyModifiers::NONE,
        );
        assert_eq!(
            overlay.handle_key(up, &mut App::new("s", false)),
            OverlayAction::Close,
            "Up closes Work so the chatbox comes back"
        );
        // Vim navigation stays available for people who expect k to move.
        let k = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('k'),
            crossterm::event::KeyModifiers::NONE,
        );
        assert_eq!(
            overlay.handle_key(k, &mut App::new("s", false)),
            OverlayAction::None,
            "k must stay a list move, not an exit"
        );
    }

    #[test]
    fn urgency_puts_needs_you_first_and_history_last() {
        assert!(urgency("waiting") < urgency("running"));
        assert!(urgency("running") < urgency("done"));
        assert!(urgency("failed") < urgency("done"));
        assert!(urgency("parked") < urgency("done"));
        assert!(urgency("done") < urgency("action"));
    }

    #[test]
    fn filter_keys_and_cycling_are_stable() {
        assert_eq!(
            WorkFilter::from_key(KeyCode::Char('1')),
            Some(WorkFilter::All)
        );
        assert_eq!(
            WorkFilter::from_key(KeyCode::Char('2')),
            Some(WorkFilter::Runs)
        );
        assert_eq!(
            WorkFilter::from_key(KeyCode::Char('3')),
            Some(WorkFilter::Commands)
        );
        assert_eq!(WorkFilter::All.next(1), WorkFilter::Runs);

        // The panel's Commands list is fed by the turn's own tool events, not a
        // second command log: a `run_command` the agent starts and finishes must
        // be visible here while it is still the current turn.
        let mut app = App::new("s", false);
        app.start_tool_call("t:1", "run_command");
        app.finish_tool_call("t:1", "exit 0\nhello", None);
        let overlay = ActivityOverlay::new();
        let rows = overlay.rows(&app);
        assert!(
            rows.iter().any(|row| row.kind == WorkKind::Command),
            "a tool call must appear as a command row, got {:?}",
            rows.iter().map(|row| row.title.clone()).collect::<Vec<_>>()
        );
        assert!(
            rows.iter().any(|row| row.title.contains("run_command")),
            "the row must name the tool"
        );
        assert_eq!(WorkFilter::Commands.next(1), WorkFilter::All);
        assert_eq!(WorkFilter::All.next(-1), WorkFilter::Commands);
    }

    #[test]
    fn status_labels_remain_literal_words() {
        assert_eq!(agent_status(AgentStatus::Failed), "failed");
        assert_eq!(agent_status(AgentStatus::Done), "done");
        assert_eq!(agent_status(AgentStatus::Orphaned), "orphaned");
        assert_eq!(JobStatus::Running.label(), "running");
        assert_eq!(JobStatus::Completed.label(), "done");
        assert_eq!(JobStatus::Failed.label(), "failed");
        assert_eq!(job_status(JobStatus::Cancelled), "stopped");
    }

    /// D7: the footer names the keys that exist (`shift-x` stops, typing
    /// searches) and none that do not (`n` new, `x` stop, `?` help).
    #[test]
    fn the_footer_names_only_keys_that_do_something() {
        let overlay = ActivityOverlay::new();
        let footer = overlay.footer_text();
        assert!(footer.contains("shift-x stop"), "{footer}");
        assert!(footer.contains("enter open"), "{footer}");
        assert!(!footer.contains("n new"), "{footer}");
        assert!(!footer.contains("? help"), "{footer}");
        assert!(!footer.contains("· x stop"), "{footer}");
    }

    #[test]
    fn filter_row_uses_native_vocabulary() {
        assert_eq!(WorkFilter::All.label(), "All");
        assert_eq!(WorkFilter::Runs.label(), "Runs");
        assert_eq!(WorkFilter::Commands.label(), "Commands");
    }
    #[test]
    fn delegated_provider_children_appear_as_runs_with_their_model() {
        let mut app = App::new("s", false);
        app.model = "claude-sonnet-4.5".to_string();
        app.apply_subagent(
            crate::provider::SubagentEvent {
                run_id: "run-1".into(),
                name: "scout".into(),
                task: "map the session endpoints".into(),
                kind: crate::provider::SubagentKind::Started,
                detail: "delegated".into(),
                usage: None,
                at_ms: 1,
            },
            "session-1",
        );
        let overlay = ActivityOverlay::new();
        let rows = overlay.rows(&app);
        let run = rows
            .iter()
            .find(|row| row.kind == WorkKind::Run)
            .expect("a delegated child is a run even without a local parent link");
        assert_eq!(run.title, "scout");
        assert_eq!(run.detail, "map the session endpoints");
        assert_eq!(run.badge, "claude-sonnet-4.5");
        assert!(matches!(&run.action, RowAction::Run(id) if id == "run-1"));
    }
}
