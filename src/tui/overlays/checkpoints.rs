//! `/checkpoints`: the snapshots `/checkpoint` wrote, and the one to restore.
//!
//! Every row is a file on disk: the label, the message count, the commit the
//! workspace was on. Enter writes the selected snapshot to
//! `<session>-rewind.jsonl`; nothing here invents a checkpoint or restores one
//! that is not in the store.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table, TableState, Wrap};

use crate::checkpoint::{Checkpoint, CheckpointStore, latest_session};
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

/// The checkpoint rows for the newest conversation.
#[derive(Debug, Default)]
pub struct CheckpointsOverlay {
    visible: bool,
    session: String,
    rows: Vec<Checkpoint>,
    selected: usize,
    table_state: TableState,
    note: Option<String>,
}

impl CheckpointsOverlay {
    pub fn new() -> Self {
        let mut table_state = TableState::default();
        table_state.select(Some(0));
        Self {
            table_state,
            ..Default::default()
        }
    }

    fn load(&mut self, app: &App) {
        let Some(ctx) = app.ctx.as_ref() else {
            self.note = Some("no workspace context — checkpoints live under ~/.memnoth".into());
            return;
        };
        let Ok(session) = latest_session(&ctx.sessions_dir) else {
            self.note = Some(format!(
                "no conversations in {} yet — /checkpoint writes one",
                ctx.sessions_dir.display()
            ));
            return;
        };
        let store = CheckpointStore::new(&ctx.home);
        self.rows = store.list(&session).unwrap_or_default();
        self.session = session.clone();
        self.selected = 0;
        self.table_state.select(Some(0));
        if self.rows.is_empty() {
            self.note = Some(format!(
                "no checkpoints for {session} — /checkpoint writes one"
            ));
        }
    }

    fn restore_selected(&mut self, app: &App) {
        let Some(row) = self.rows.get(self.selected).cloned() else {
            return;
        };
        let Some(ctx) = app.ctx.as_ref() else {
            self.note = Some("no workspace context".into());
            return;
        };
        let store = CheckpointStore::new(&ctx.home);
        match store.restore(&ctx.sessions_dir, &self.session, &row) {
            Ok(path) => {
                let _ = store.set_cursor(&self.session, row.seq);
                self.note = Some(format!(
                    "restored checkpoint {} \"{}\" to {} — resume with mn --resume {}-rewind",
                    row.seq,
                    row.name,
                    path.display(),
                    self.session
                ));
            }
            Err(error) => self.note = Some(format!("{error}")),
        }
    }
}

impl Overlay for CheckpointsOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Checkpoints
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.table_state.select(Some(0));
    }

    fn on_open(&mut self, app: &mut App) {
        self.load(app);
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => OverlayAction::Close,
            KeyCode::Up => {
                if !self.rows.is_empty() {
                    self.selected = self.selected.saturating_sub(1);
                    self.table_state.select(Some(self.selected));
                }
                OverlayAction::None
            }
            KeyCode::Down => {
                if !self.rows.is_empty() {
                    self.selected = (self.selected + 1).min(self.rows.len() - 1);
                    self.table_state.select(Some(self.selected));
                }
                OverlayAction::None
            }
            KeyCode::Enter => {
                self.restore_selected(app);
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        let t = tokens();
        let block = Block::default()
            .title(format!("Checkpoints — {}", self.session))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.border));
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        frame.render_widget(block, area);

        let inner = area.inner(ratatui::layout::Margin {
            vertical: 1,
            horizontal: 1,
        });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(2), Constraint::Min(0)])
            .split(inner);

        let note = self
            .note
            .clone()
            .unwrap_or_else(|| "Enter restores the selected snapshot".to_string());
        frame.render_widget(
            Paragraph::new(note)
                .wrap(Wrap { trim: true })
                .style(Style::default().fg(t.warning)),
            chunks[0],
        );

        let header = Row::new(vec![
            Cell::from(format!("{:>3}", "#")),
            Cell::from("Name"),
            Cell::from(format!("{:>6}", "Msgs")),
            Cell::from("Head"),
        ])
        .style(Style::default().fg(t.muted).add_modifier(Modifier::BOLD));

        let rows: Vec<Row> = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let style = if index == self.selected {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default().fg(t.text)
                };
                let head = row
                    .git_head
                    .as_deref()
                    .map(|head| head[..head.len().min(8)].to_string())
                    .unwrap_or_else(|| "no git".to_string());
                Row::new(vec![
                    Cell::from(format!("{:>3}", row.seq)),
                    Cell::from(row.name.clone()),
                    Cell::from(format!("{:>6}", row.messages)),
                    Cell::from(head).style(Style::default().fg(t.muted)),
                ])
                .style(style)
            })
            .collect();

        self.table_state.select(if self.rows.is_empty() {
            None
        } else {
            Some(self.selected)
        });
        let table = Table::new(
            rows,
            [
                Constraint::Length(3),
                Constraint::Min(16),
                Constraint::Length(6),
                Constraint::Length(9),
            ],
        )
        .header(header)
        .column_spacing(2);
        frame.render_stateful_widget(table, chunks[1], &mut self.table_state);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![("↑↓", "navigate"), ("Enter", "restore"), ("Esc/q", "close")]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn row(seq: usize, name: &str, messages: usize) -> Checkpoint {
        Checkpoint {
            seq,
            name: name.to_string(),
            created_ms: 0,
            messages,
            snapshot: format!("{seq}.jsonl"),
            git_head: Some("abcdef1234567890".to_string()),
        }
    }

    #[test]
    fn the_header_names_bare_numeric_columns() {
        let mut overlay = CheckpointsOverlay {
            visible: true,
            session: "s".into(),
            rows: vec![row(1, "before refactor", 12), row(2, "after", 3)],
            ..Default::default()
        };
        let backend = TestBackend::new(80, 14);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
            .expect("draw checkpoints");
        let buffer = terminal.backend().buffer();
        let text = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");

        assert!(text.contains("Msgs"), "{text}");
        assert!(text.contains("Head"), "{text}");
        assert!(
            !text.contains("msgs ·"),
            "the unit belongs in the header, not on every row: {text}"
        );
        assert!(text.contains("before refactor"), "{text}");
        assert!(text.contains("abcdef12"), "{text}");
    }
}
