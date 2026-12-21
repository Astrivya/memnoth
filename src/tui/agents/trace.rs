//! Trace overlay: `Alt+T`. Nested agent tree, active-path bullets, labels,
//! filters, phase groups, and a timeline of tool calls and model time.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};

use crate::tui::agents::{AgentStatus, ChildInfo};
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::{Tokens, tokens};

/// Timeline filter: all events, tool calls, or system events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Tool,
    System,
}

impl Filter {
    fn next(self) -> Self {
        match self {
            Filter::All => Filter::Tool,
            Filter::Tool => Filter::System,
            Filter::System => Filter::All,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Filter::All => "all",
            Filter::Tool => "tool",
            Filter::System => "system",
        }
    }

    fn matches(self, event: &str) -> bool {
        match self {
            Filter::All => true,
            Filter::Tool => event.starts_with("tool."),
            Filter::System => {
                event.starts_with("run.") || event.starts_with("attention.") || event == "steer"
            }
        }
    }
}

/// Trace: nested agent tree with active path and timeline.
#[derive(Debug)]
pub struct AgentTrace {
    visible: bool,
    children: Vec<ChildInfo>,
    selected: usize,
    list_state: ListState,
    filter: Filter,
    /// Cached timeline lines for the selected child, rebuilt on open/tick.
    timeline: Vec<String>,
    /// First visible timeline line; PgUp/PgDn move it, selection changes
    /// reset it. Clamped at render against the pane height.
    timeline_scroll: usize,
}

impl AgentTrace {
    pub fn new() -> Self {
        Self {
            visible: false,
            children: Vec::new(),
            selected: 0,
            list_state: ListState::default(),
            filter: Filter::All,
            timeline: Vec::new(),
            timeline_scroll: 0,
        }
    }

    fn refresh(&mut self, app: &App) {
        self.children = crate::tui::agents::roster(app);
        if !self.children.is_empty() && self.selected >= self.children.len() {
            self.selected = self.children.len() - 1;
        }
        self.list_state.select(Some(self.selected));
        self.rebuild_timeline(app);
    }

    /// Tree order: parents before children, indented by depth.
    fn ordered(&self) -> Vec<&ChildInfo> {
        let mut rows: Vec<&ChildInfo> = self.children.iter().collect();
        rows.sort_by(|a, b| {
            a.depth
                .cmp(&b.depth)
                .then_with(|| a.spawn_seq.cmp(&b.spawn_seq))
        });
        rows
    }

    /// The active path: the selected child and every ancestor, so the
    /// bullets show the chain the person is looking at.
    fn active_path(&self) -> std::collections::HashSet<String> {
        let mut active = std::collections::HashSet::new();
        let Some(selected) = self.ordered().into_iter().nth(self.selected) else {
            return active;
        };
        active.insert(selected.agent_id.clone());
        let mut current = selected.parent_id.as_deref();
        while let Some(parent) = current {
            active.insert(parent.to_string());
            current = self
                .children
                .iter()
                .find(|c| c.agent_id == parent)
                .and_then(|c| c.parent_id.as_deref());
        }
        active
    }

    fn rebuild_timeline(&mut self, app: &App) {
        self.timeline.clear();
        let Some(selected) = self.ordered().into_iter().nth(self.selected).cloned() else {
            return;
        };
        let Some(delegator) = app.delegator.as_ref() else {
            return;
        };
        let Ok(events) = delegator.read_log(&selected.agent_id) else {
            return;
        };
        let start = events.first().map(|e| e.at_ms).unwrap_or(0);
        let mut last_phase = String::new();
        for event in &events {
            if !self.filter.matches(&event.event) {
                continue;
            }
            // Phase groups: consecutive events under one phase share a header.
            let phase = event
                .event
                .split('.')
                .next()
                .unwrap_or(&event.event)
                .to_string();
            if phase != last_phase {
                self.timeline.push(format!("── {} ──", phase));
                last_phase = phase;
            }
            let offset = (event.at_ms - start).max(0);
            self.timeline.push(format!(
                "  +{offset:>6}ms  {:<16} {}",
                event.event, event.detail
            ));
        }
        if self.timeline.is_empty() {
            self.timeline
                .push("no events match this filter".to_string());
        }
    }

    fn rows(&self, t: Tokens) -> Vec<ListItem<'static>> {
        let active = self.active_path();
        self.ordered()
            .iter()
            .enumerate()
            .map(|(i, child)| {
                let glyph = child.status.glyph();
                let selected = i == self.selected;
                let status_color = match child.status {
                    AgentStatus::Starting | AgentStatus::Running => t.accent,
                    AgentStatus::Waiting | AgentStatus::Parked => t.warning,
                    AgentStatus::Done => t.success,
                    AgentStatus::Failed | AgentStatus::Killed | AgentStatus::Orphaned => t.error,
                };
                let bullet = if active.contains(&child.agent_id) {
                    "● "
                } else {
                    "○ "
                };
                let indent = "  ".repeat(child.depth);
                // Selection is the `›` marker plus BOLD text — never a
                // selected_bg fill behind the row. The bullet stays its own
                // column (active path), the status glyph its own (state).
                let marker = if selected { "› " } else { "  " };
                let marker_style = if selected {
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                let name_style = if selected {
                    Style::default().fg(t.text).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(t.text)
                };
                ListItem::new(Line::from(vec![
                    Span::styled(marker, marker_style),
                    Span::styled(
                        format!("{}{}", indent, bullet),
                        Style::default().fg(t.muted),
                    ),
                    Span::styled(
                        format!(" {} ", glyph),
                        Style::default()
                            .fg(status_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("{} — {}", child.role, child.task), name_style),
                ]))
            })
            .collect()
    }
}

impl Default for AgentTrace {
    fn default() -> Self {
        Self::new()
    }
}

impl Overlay for AgentTrace {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Trace
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.timeline_scroll = 0;
        self.list_state.select(Some(0));
    }

    fn on_open(&mut self, app: &mut App) {
        self.refresh(app);
        self.selected = 0;
        self.timeline_scroll = 0;
        self.list_state.select(Some(0));
    }

    fn on_tick(&mut self, app: &mut App) {
        // A run that advances while the trace is open lands without a keypress.
        self.refresh(app);
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        match key.code {
            KeyCode::Esc => OverlayAction::Close,
            KeyCode::Char('q') => OverlayAction::Close,
            KeyCode::Up => {
                if !self.children.is_empty() {
                    self.selected = self.selected.saturating_sub(1);
                    self.list_state.select(Some(self.selected));
                    self.timeline_scroll = 0;
                    self.rebuild_timeline(app);
                }
                OverlayAction::None
            }
            KeyCode::Down => {
                if !self.children.is_empty() {
                    self.selected = (self.selected + 1).min(self.children.len() - 1);
                    self.list_state.select(Some(self.selected));
                    self.timeline_scroll = 0;
                    self.rebuild_timeline(app);
                }
                OverlayAction::None
            }
            KeyCode::PageUp => {
                self.timeline_scroll = self.timeline_scroll.saturating_sub(10);
                OverlayAction::None
            }
            KeyCode::PageDown => {
                self.timeline_scroll = self.timeline_scroll.saturating_add(10);
                OverlayAction::None
            }
            KeyCode::Char('f') => {
                self.filter = self.filter.next();
                self.timeline_scroll = 0;
                self.rebuild_timeline(app);
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        let t = tokens();
        let block_style = Style::default().bg(t.surface).fg(t.text);
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);

        if self.children.is_empty() {
            let block = Block::default()
                .title("Agent Trace")
                .title_style(Style::default().fg(t.text).add_modifier(Modifier::BOLD))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(t.border))
                .style(Style::default().bg(t.surface));
            let inner = block.inner(area);
            frame.render_widget(block, area);
            let body = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(0), Constraint::Length(1)])
                .split(inner);
            frame.render_widget(
                Paragraph::new("no child runs — /delegate <agent> <task> spawns one")
                    .style(Style::default().fg(t.muted)),
                body[0],
            );
            frame.render_widget(
                Paragraph::new("↑↓ navigate · f filter · esc/q close")
                    .style(Style::default().fg(t.muted)),
                body[1],
            );
            return;
        }

        let block = Block::default()
            .title(format!("Agent Trace — filter: {}", self.filter.label()))
            .title_style(Style::default().fg(t.text).add_modifier(Modifier::BOLD))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.border))
            .style(Style::default().bg(t.surface));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let chunks: Vec<Rect> = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(3),
                Constraint::Min(3),
                Constraint::Length(1),
            ])
            .split(inner)
            .to_vec();

        let list = List::new(self.rows(t)).block(
            Block::default()
                .title("tree")
                .title_style(Style::default().fg(t.muted))
                .borders(Borders::ALL)
                .style(block_style),
        );
        frame.render_stateful_widget(list, chunks[0], &mut self.list_state);

        // Timeline window: `timeline_scroll` is clamped against the pane
        // height here (the only place that knows it), and a run of lines
        // past the window ends in a "more" row instead of clipping silently.
        let height = chunks[1].height.saturating_sub(2) as usize;
        let max_scroll = self.timeline.len().saturating_sub(height.max(1));
        self.timeline_scroll = self.timeline_scroll.min(max_scroll);
        let start = self.timeline_scroll;
        let end = (start + height).min(self.timeline.len());
        let mut visible: Vec<Line> = self.timeline[start..end]
            .iter()
            .map(|line| Line::from(Span::styled(line.clone(), Style::default().fg(t.text))))
            .collect();
        let more_below = end < self.timeline.len();
        if more_below && !visible.is_empty() {
            let extra = self.timeline.len() - end;
            *visible.last_mut().expect("window is non-empty") = Line::from(Span::styled(
                format!("… more timeline ({extra} lines, pgdn)"),
                Style::default().fg(t.muted),
            ));
        }
        let timeline_title = if self.timeline.is_empty() {
            "timeline".to_string()
        } else {
            format!(
                "timeline · {}–{} of {}",
                start + 1,
                end.max(start + 1),
                self.timeline.len()
            )
        };
        let timeline = Paragraph::new(visible)
            .style(Style::default().fg(t.text))
            .block(
                Block::default()
                    .title(timeline_title)
                    .title_style(Style::default().fg(t.muted))
                    .borders(Borders::ALL)
                    .style(block_style),
            );
        frame.render_widget(timeline, chunks[1]);

        // Status + keys footer: who is selected and how it is doing, then
        // every key this screen answers — `pgdn` only when there is more.
        let status = self
            .ordered()
            .into_iter()
            .nth(self.selected)
            .map(|child| format!("{} {}", child.status.glyph(), child.status.label()))
            .unwrap_or_default();
        let mut footer = format!(
            "{status}  ·  ↑↓ navigate · f filter: {} · esc/q close",
            self.filter.label()
        );
        if more_below || self.timeline_scroll > 0 {
            footer.push_str(" · pgup/pgdn timeline");
        }
        frame.render_widget(
            Paragraph::new(Span::styled(footer, Style::default().fg(t.muted))),
            chunks[2],
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("↑↓", "navigate tree"),
            ("f", "filter timeline (all/tool/system)"),
            ("PgUp/PgDn", "scroll the timeline"),
            ("Esc/q", "close"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn child(id: &str, status: AgentStatus) -> ChildInfo {
        ChildInfo {
            agent_id: id.to_string(),
            parent_id: None,
            root_id: None,
            session_id: None,
            role: "worker".to_string(),
            task: "task".to_string(),
            status,
            spawn_seq: 0,
            depth: 0,
            model: None,
            worktree: None,
            unread: false,
            remote: false,
            activity: Vec::new(),
            usage: None,
            started_ms: None,
            finished_ms: None,
            current: None,
        }
    }

    /// D11: the selected trace row is marker + BOLD, never a fill.
    #[test]
    fn the_selected_row_is_a_marker_and_bold_never_a_fill() {
        let t = tokens();
        let mut trace = AgentTrace::new();
        trace.children = vec![
            child("a", AgentStatus::Running),
            child("b", AgentStatus::Done),
        ];
        trace.selected = 0;
        trace.show();
        let app = App::new("s", false);
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| trace.render(frame, frame.area(), &app))
            .expect("draw must not fail");
        let buffer = terminal.backend().buffer();
        let mut saw_marker = false;
        let mut saw_bold_name = false;
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                let cell = &buffer[(x, y)];
                assert_ne!(cell.bg, t.selected_bg, "no fill at ({x},{y})");
                if cell.symbol() == "›" {
                    saw_marker = true;
                    assert!(
                        cell.modifier.contains(Modifier::BOLD),
                        "the marker is bold at ({x},{y})"
                    );
                }
                if cell.symbol() == "w" && cell.modifier.contains(Modifier::BOLD) {
                    saw_bold_name = true;
                }
            }
        }
        assert!(saw_marker, "the › marker names the selected row");
        assert!(saw_bold_name, "the selected row's name is bold");
    }

    /// D13: PgDn moves the timeline window; changing the tree selection
    /// resets it to the top of the new child's timeline.
    #[test]
    fn paging_scrolls_the_timeline_and_navigation_resets_it() {
        let mut trace = AgentTrace::new();
        trace.children = vec![
            child("a", AgentStatus::Running),
            child("b", AgentStatus::Done),
        ];
        trace.timeline = (0..40).map(|i| format!("line {i}")).collect();
        let mut app = App::new("s", false);
        trace.handle_key(
            KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
            &mut app,
        );
        assert_eq!(trace.timeline_scroll, 10);
        trace.handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE), &mut app);
        assert_eq!(trace.timeline_scroll, 0);
        trace.handle_key(
            KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
            &mut app,
        );
        trace.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &mut app);
        assert_eq!(
            trace.timeline_scroll, 0,
            "a new selection starts at the top"
        );

        // The footer row names the selected run's state and the keys.
        trace.timeline = (0..40).map(|i| format!("line {i}")).collect();
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| trace.render(frame, frame.area(), &app))
            .expect("draw must not fail");
        let buffer = terminal.backend().buffer();
        let text: String = (0..buffer.area.height)
            .flat_map(|y| (0..buffer.area.width).map(move |x| buffer[(x, y)].symbol().to_string()))
            .collect::<Vec<_>>()
            .join("");
        assert!(text.contains("esc/q close"), "{text}");
        assert!(text.contains("f filter"), "{text}");
    }
}
