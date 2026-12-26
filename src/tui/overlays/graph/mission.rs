//! `/mission` — the board: running, queued, and needs-you lanes.
//!
//! Two honest data sources, named on screen. Bare `/mission` partitions the
//! live session roster and background jobs through the mission-board core
//! (`crate::mission_board`): a child waiting on the person lands in
//! needs-you whatever its state says, which is the core's own rule, and
//! finished items are counted in the note rather than drawn as queued work.
//! `/mission '<json>'` (alias `/mission-board`) partitions the supplied
//! items through the same core, so the surface and the terminal verb answer
//! from one partition function and cannot disagree about a lane.
//!
//! Lane headers and their counts are always drawn, empty lanes included: a
//! needs-you lane with `(0)` is the answer to "is anything waiting on me?",
//! and hiding it would make that answer look like a missing key. Keys:
//! arrows/PgUp/PgDn walk items, `r` re-reads (the roster, or re-runs the
//! core over the supplied JSON), Esc/q closes; Ctrl+C peels in the host.
//! Lane names are words, so Plain mode and `NO_COLOR` carry everything the
//! colour does.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use serde_json::Value;
use std::collections::BTreeMap;

use crate::output::ellipsize;
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind, strip_one_quote_layer};
use crate::tui::theme::tokens;

const USAGE: &str = "usage: /mission '<json>' — an items array of {\"id\", \"state\", \"needs_human\"} \
objects; bare /mission boards the live session roster instead";

/// Lane order on screen: the lane that wants the person first.
const LANES: [(&str, &str); 3] = [
    ("needs_you", "needs you"),
    ("running", "running"),
    ("queued", "queued"),
];

/// One drawn line: a lane header (never selectable) or an item.
#[derive(Debug, Clone)]
enum BoardLine {
    Header {
        label: String,
        count: usize,
    },
    Item {
        id: String,
        state: String,
        label: String,
    },
}

#[derive(Debug, Default)]
pub struct MissionOverlay {
    visible: bool,
    input: Option<String>,
    board: Option<Value>,
    /// Live-source labels (child task, job command) by item id. The core
    /// receipt carries only id/state/needs_human; the label is display the
    /// roster already had, never a field invented for the board.
    labels: BTreeMap<String, String>,
    /// Ordinal of the selected item across all lanes, in lane order.
    selected: usize,
    note: Option<String>,
}

impl MissionOverlay {
    /// An empty overlay, used by the factory and the reachability test.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opened by the verb; `None` boards the live roster.
    pub fn with_input(input: Option<String>) -> Self {
        Self {
            input,
            ..Self::default()
        }
    }

    fn load(&mut self, app: &App) {
        self.labels.clear();
        if let Some(raw) = &self.input {
            let text = strip_one_quote_layer(raw.trim());
            let value: Value = match serde_json::from_str(text) {
                Ok(value) => value,
                Err(error) => {
                    self.board = None;
                    self.note = Some(format!("not JSON ({error}). {USAGE}"));
                    return;
                }
            };
            match crate::mission_board::run(&value) {
                Ok(board) => {
                    self.board = Some(board);
                    self.note = Some(
                        "source: supplied JSON via the mission-board core — the same \
                         partition `mn mission-board` answers with"
                            .to_string(),
                    );
                }
                Err(error) => {
                    self.board = None;
                    self.note = Some(format!("{error:#}"));
                }
            }
            return;
        }
        // Live: the session's own fleet and background jobs, fed to the
        // core as work items. Terminal items are left off the board and
        // counted in the note; the deck (`/agents`) keeps the full roster.
        let mut items: Vec<crate::mission_board::WorkItem> = Vec::new();
        let mut finished = 0usize;
        for child in crate::tui::agents::roster(app) {
            use crate::tui::agents::AgentStatus;
            match child.status {
                AgentStatus::Done
                | AgentStatus::Failed
                | AgentStatus::Killed
                | AgentStatus::Orphaned => finished += 1,
                status => {
                    self.labels
                        .insert(child.agent_id.clone(), child.task.clone());
                    items.push(crate::mission_board::WorkItem {
                        id: child.agent_id.clone(),
                        state: status.as_str().to_string(),
                        // Waiting on the person is the roster's spelling of
                        // the core's needs_human; the core then owns the
                        // lane either way.
                        needs_human: status == AgentStatus::Waiting,
                    });
                }
            }
        }
        let jobs = app.jobs.lock().unwrap_or_else(|e| e.into_inner());
        for job in jobs.iter() {
            if job.status.is_live() {
                self.labels.insert(job.id.clone(), job.command.clone());
                items.push(crate::mission_board::WorkItem {
                    id: job.id.clone(),
                    state: "running".to_string(),
                    needs_human: false,
                });
            } else {
                finished += 1;
            }
        }
        self.board = Some(crate::mission_board::board(&items));
        self.note = Some(format!(
            "source: live session roster via the mission-board core · {finished} finished \
             item(s) not shown — /agents shows the full roster"
        ));
    }

    fn lines(&self) -> Vec<BoardLine> {
        let Some(board) = &self.board else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        for (key, label) in LANES {
            let items = board[key].as_array().cloned().unwrap_or_default();
            lines.push(BoardLine::Header {
                label: label.to_string(),
                count: items.len(),
            });
            for item in &items {
                let id = item["id"].as_str().unwrap_or("?").to_string();
                let item_label = self.labels.get(&id).cloned().unwrap_or_default();
                lines.push(BoardLine::Item {
                    id,
                    state: item["state"].as_str().unwrap_or("?").to_string(),
                    label: item_label,
                });
            }
        }
        lines
    }

    fn item_count(&self) -> usize {
        self.lines()
            .iter()
            .filter(|line| matches!(line, BoardLine::Item { .. }))
            .count()
    }

    fn move_by(&mut self, delta: i64) {
        let count = self.item_count();
        if count == 0 {
            return;
        }
        let last = count as i64 - 1;
        self.selected = (self.selected as i64 + delta).clamp(0, last) as usize;
    }
}

impl Overlay for MissionOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Mission
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
    }

    fn on_open(&mut self, app: &mut App) {
        self.load(app);
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return OverlayAction::Close,
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-5),
            KeyCode::PageDown => self.move_by(5),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => {
                self.selected = self.item_count().saturating_sub(1);
            }
            KeyCode::Char('r') => {
                self.load(app);
                self.selected = self.selected.min(self.item_count().saturating_sub(1));
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        let t = tokens();
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        frame.render_widget(
            Block::default()
                .title(" Mission Board ")
                .borders(Borders::ALL),
            area,
        );
        let inner = area.inner(ratatui::layout::Margin {
            vertical: 1,
            horizontal: 1,
        });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // lane counts
                Constraint::Length(2), // source note
                Constraint::Min(0),    // lanes
                Constraint::Length(1), // keys
            ])
            .split(inner);

        let (running, queued, needs_you, total) = self
            .board
            .as_ref()
            .map(|board| {
                (
                    board["counts"]["running"].as_u64().unwrap_or(0),
                    board["counts"]["queued"].as_u64().unwrap_or(0),
                    board["counts"]["needs_you"].as_u64().unwrap_or(0),
                    board["counts"]["total"].as_u64().unwrap_or(0),
                )
            })
            .unwrap_or((0, 0, 0, 0));
        let counts =
            format!("total {total} · running {running} · queued {queued} · needs you {needs_you}");
        frame.render_widget(
            Paragraph::new(ellipsize(&counts, chunks[0].width as usize))
                .style(Style::default().fg(t.text).add_modifier(Modifier::BOLD)),
            chunks[0],
        );

        let note = self.note.clone().unwrap_or_else(|| {
            "bare /mission boards the live roster; /mission '<json>' partitions supplied items"
                .to_string()
        });
        frame.render_widget(
            Paragraph::new(ellipsize(&note, chunks[1].width as usize * 2))
                .wrap(Wrap { trim: true })
                .style(Style::default().fg(t.muted)),
            chunks[1],
        );

        let lines = self.lines();
        // Where the selected item sits among the drawn lines, so the
        // window can follow the selection without losing the headers.
        let mut ordinal = 0usize;
        let mut selected_line = 0usize;
        for (index, line) in lines.iter().enumerate() {
            if let BoardLine::Item { .. } = line {
                if ordinal == self.selected {
                    selected_line = index;
                }
                ordinal += 1;
            }
        }
        let visible = chunks[2].height as usize;
        let start = selected_line.saturating_sub(visible.saturating_sub(1));
        let mut ordinal = 0usize;
        let drawn: Vec<Line> = lines
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(|(_, line)| match line {
                BoardLine::Header { label, count } => Line::from(Span::styled(
                    format!("{label} ({count})"),
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                )),
                BoardLine::Item { id, state, label } => {
                    let selected = ordinal == self.selected;
                    ordinal += 1;
                    let gutter = if selected { "> " } else { "  " };
                    let width = chunks[2].width.saturating_sub(28) as usize;
                    let suffix = if label.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", ellipsize(label, width))
                    };
                    let needs_you_item = state == "waiting";
                    let mut text = format!("{gutter}{id} · {state}{suffix}");
                    if needs_you_item {
                        text = format!("{text} · needs you");
                    }
                    let style = if selected {
                        Style::default()
                            .fg(t.accent)
                            .add_modifier(Modifier::REVERSED)
                    } else if needs_you_item {
                        Style::default().fg(t.warning)
                    } else {
                        Style::default().fg(t.text)
                    };
                    Line::from(Span::styled(text, style))
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(drawn), chunks[2]);

        let keys = "up/down row · pgup/pgdn jump · r refresh · esc close";
        frame.render_widget(
            Paragraph::new(ellipsize(keys, chunks[3].width as usize))
                .style(Style::default().fg(t.muted)),
            chunks[3],
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("up / down", "move row"),
            ("pgup / pgdn", "jump five rows"),
            ("r", "refresh the board"),
            ("esc", "close"),
        ]
    }
}

#[cfg(test)]
mod tests;
