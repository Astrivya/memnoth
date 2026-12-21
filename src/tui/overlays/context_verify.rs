//! `/context-verify` — pick a saved conversation and re-derive the latest
//! settled turn's context receipt.
//!
//! Bare `/context-verify` opens the same session rows `/sessions` reads
//! (`SessionStore::list`), then runs the content-free verifier
//! (`context_verify_verb::run`) on the file under the cursor. A line that
//! already names a session (`/context-verify chat-1.jsonl`, optional
//! `--turn N`) opens directly on that report. The report carries hashes,
//! counts and reason labels only; nothing in the tape is copied to the screen.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use serde_json::Value;
use std::path::PathBuf;

use crate::output::{ellipsize, human_age};
use crate::session::{SessionStore, SessionSummary, now_ms};
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

/// The selected conversation's receipt verification screen.
#[derive(Debug, Default)]
pub struct ContextVerifyOverlay {
    visible: bool,
    rows: Vec<SessionSummary>,
    selected: usize,
    /// The session path and turn typed on the command line, if any.
    request_path: Option<PathBuf>,
    request_turn: Option<usize>,
    /// The report on screen, and the file it belongs to.
    report: Option<Value>,
    report_path: Option<PathBuf>,
    note: Option<String>,
    scroll: usize,
}

impl ContextVerifyOverlay {
    /// An empty screen, used by the factory and the reachability test.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opened by the verb with the optional session and turn already parsed.
    pub fn with_request(path: Option<PathBuf>, turn: Option<usize>) -> Self {
        Self {
            request_path: path,
            request_turn: turn,
            ..Self::default()
        }
    }

    /// Read the same list `/sessions` draws.
    fn read_sessions(&mut self, store: &SessionStore) {
        self.rows = store.list();
        self.selected = 0;
    }

    fn current(&self) -> Option<&SessionSummary> {
        self.rows.get(self.selected)
    }

    fn move_by(&mut self, delta: i64) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() as i64 - 1;
        let next = (self.selected as i64 + delta).clamp(0, last);
        self.selected = next as usize;
    }

    /// Run the verifier for one file. A verification outcome (including no
    /// settled turn) is a report; only an unreadable file or a redaction
    /// breach becomes a note.
    fn verify(&mut self, path: PathBuf, turn: Option<usize>) {
        let args = crate::context_verify_verb::VerifyArgs {
            session: path.clone(),
            turn,
        };
        match crate::context_verify_verb::run(&args) {
            Ok(report) => {
                self.report_path = Some(path);
                self.report = Some(report);
                self.note = None;
                self.scroll = 0;
            }
            Err(error) => {
                self.report = None;
                self.report_path = Some(path);
                self.note = Some(error.to_string());
                self.scroll = 0;
            }
        }
    }

    fn verify_selected(&mut self) {
        let Some(path) = self.current().map(|row| PathBuf::from(&row.path)) else {
            return;
        };
        self.verify(path, self.request_turn);
    }

    /// The file name as the title shows it.
    fn title_path(&self) -> String {
        self.report_path
            .as_ref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .map(str::to_string)
            .or_else(|| {
                self.report_path
                    .as_ref()
                    .map(|path| path.display().to_string())
            })
            .unwrap_or_else(|| "session".to_string())
    }

    /// Summary of a session row: title, else the name it is resumed by.
    fn row_label(row: &SessionSummary) -> String {
        if !row.title.trim().is_empty() {
            row.title.clone()
        } else if row.messages > 0 {
            row.name.clone()
        } else {
            format!("{} (no messages yet)", row.name)
        }
    }

    fn footer(&self) -> &'static str {
        if self.report.is_some() {
            "↑↓ scroll · b sessions · esc close"
        } else {
            "↑↓ session · enter verify · esc close"
        }
    }

    fn render_picker(&mut self, frame: &mut Frame, area: Rect) {
        let t = tokens();
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(area);
        let note = self.note.clone().unwrap_or_else(|| {
            if self.rows.is_empty() {
                "no saved conversations — type /context-verify <session.jsonl>".to_string()
            } else {
                "pick a conversation to re-derive its latest settled turn".to_string()
            }
        });
        frame.render_widget(
            Paragraph::new(ellipsize(&note, chunks[0].width as usize * 2))
                .wrap(Wrap { trim: true })
                .style(Style::default().fg(if self.note.is_some() {
                    t.warning
                } else {
                    t.muted
                })),
            chunks[0],
        );

        let visible = chunks[1].height as usize;
        let start = self.selected.saturating_sub(visible.saturating_sub(1));
        let lines: Vec<Line> = self
            .rows
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(|(index, row)| {
                let selected = index == self.selected;
                let gutter = if selected { "> " } else { "  " };
                let tail = if row.messages == 0 {
                    "new".to_string()
                } else {
                    format!(
                        "{} msgs · {}",
                        row.messages,
                        human_age(row.modified_ms, now_ms())
                    )
                };
                let room = (chunks[1].width as usize).saturating_sub(4 + tail.chars().count() + 1);
                let label = ellipsize(&Self::row_label(row), room.max(8));
                let text = format!("{gutter}{label}  {tail}");
                let style = if selected {
                    Style::default()
                        .fg(t.accent)
                        .add_modifier(Modifier::REVERSED)
                } else {
                    Style::default().fg(t.text)
                };
                Line::from(Span::styled(text, style))
            })
            .collect();
        let body = if lines.is_empty() {
            vec![Line::from(Span::styled(
                "  nothing to list — no saved conversations",
                Style::default().fg(t.muted),
            ))]
        } else {
            lines
        };
        frame.render_widget(Paragraph::new(body), chunks[1]);
        frame.render_widget(
            Paragraph::new(ellipsize(self.footer(), chunks[2].width as usize))
                .style(Style::default().fg(t.muted)),
            chunks[2],
        );
    }

    fn render_report(&mut self, frame: &mut Frame, area: Rect) {
        let t = tokens();
        let Some(report) = self.report.clone() else {
            return;
        };
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(area);
        let summary = crate::context_verify_verb::render(&report);
        let verdict = report["verdict"].as_str().unwrap_or("unknown");
        let verdict_style = match report["match"].as_str().unwrap_or("") {
            "exact" => Style::default().fg(t.success).add_modifier(Modifier::BOLD),
            "named-mismatch" => Style::default().fg(t.error).add_modifier(Modifier::BOLD),
            _ => Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
        };
        let header = vec![
            Line::from(vec![
                Span::styled(format!(" {verdict} "), verdict_style),
                Span::raw(" "),
                Span::styled(
                    ellipsize(&summary, chunks[0].width.saturating_sub(4) as usize),
                    Style::default().fg(t.text),
                ),
            ]),
            Line::from(Span::styled(
                format!("session: {}", self.title_path()),
                Style::default().fg(t.muted),
            )),
        ];
        frame.render_widget(Paragraph::new(header).wrap(Wrap { trim: true }), chunks[0]);
        let pretty = serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string());
        let all: Vec<&str> = pretty.lines().collect();
        let height = chunks[1].height as usize;
        let max_scroll = all.len().saturating_sub(height);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
        let lines: Vec<Line> = all
            .iter()
            .copied()
            .skip(self.scroll)
            .take(height)
            .map(|line| {
                Line::from(Span::styled(
                    ellipsize(line, chunks[1].width as usize),
                    Style::default().fg(t.text),
                ))
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), chunks[1]);
        frame.render_widget(
            Paragraph::new(ellipsize(self.footer(), chunks[2].width as usize))
                .style(Style::default().fg(t.muted)),
            chunks[2],
        );
    }
}

impl Overlay for ContextVerifyOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::ContextVerify
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.selected = 0;
        self.scroll = 0;
    }

    fn on_open(&mut self, app: &mut App) {
        let Some(ctx) = app.ctx.as_ref() else {
            self.note = Some(
                "no workspace context — conversations live under the workspace's sessions \
                 directory"
                    .to_string(),
            );
            return;
        };
        let store = SessionStore::new(&ctx.sessions_dir);
        self.read_sessions(&store);
        if let Some(path) = self.request_path.clone() {
            self.verify(path, self.request_turn);
        }
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, _app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if self.report.is_some() {
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => return OverlayAction::Close,
                KeyCode::Up => self.scroll = self.scroll.saturating_sub(1),
                KeyCode::Down => self.scroll += 1,
                KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(10),
                KeyCode::PageDown => self.scroll += 10,
                KeyCode::Char('b') if !ctrl => {
                    self.report = None;
                    self.report_path = None;
                    self.note = None;
                    self.scroll = 0;
                }
                _ => {}
            }
            return OverlayAction::None;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return OverlayAction::Close,
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-10),
            KeyCode::PageDown => self.move_by(10),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = self.rows.len().saturating_sub(1),
            KeyCode::Enter => self.verify_selected(),
            _ => {}
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible {
            return;
        }
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        let t = tokens();
        let title = if self.report.is_some() || self.report_path.is_some() {
            format!(" context-verify · {} ", self.title_path())
        } else {
            format!(" context-verify · {} sessions ", self.rows.len())
        };
        let outer = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.border))
            .title(Span::styled(
                title,
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            ));
        let inner = outer.inner(area);
        frame.render_widget(outer, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        if self.report.is_some() {
            self.render_report(frame, inner);
        } else {
            self.render_picker(frame, inner);
        }
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        if self.report.is_some() {
            vec![
                ("↑ / ↓", "scroll report"),
                ("b", "back to sessions"),
                ("esc", "close"),
            ]
        } else {
            vec![
                ("↑ / ↓", "move session"),
                ("enter", "verify selected session"),
                ("esc", "close"),
            ]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn draw(overlay: &mut ContextVerifyOverlay) -> String {
        overlay.visible = true;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
        let app = App::new("s", false);
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &app))
            .expect("render");
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    #[test]
    fn bare_screen_lists_sessions_and_enter_verifies_the_selected_one() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("empty.jsonl"), "").unwrap();
        let store = SessionStore::new(dir.path());
        let mut overlay = ContextVerifyOverlay::new();
        overlay.read_sessions(&store);
        assert_eq!(overlay.rows.len(), 1);
        assert!(overlay.rows[0].path.ends_with("empty.jsonl"));

        let text = draw(&mut overlay);
        assert!(text.contains("empty"), "{text}");
        assert!(text.contains("enter verify"), "{text}");

        overlay.handle_key(key(KeyCode::Enter), &mut App::new("s", false));
        let report = overlay
            .report
            .as_ref()
            .expect("an empty session still yields a report");
        assert_eq!(report["verdict"], "unreconstructable:turn-not-recorded");
        let text = draw(&mut overlay);
        assert!(text.contains("no settled turn"), "{text}");
        assert!(text.contains("esc close"), "{text}");
    }

    #[test]
    fn a_missing_session_is_a_note_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gone.jsonl");
        let mut overlay = ContextVerifyOverlay::with_request(Some(path.clone()), None);
        overlay.show();
        overlay.verify(path, None);
        assert!(overlay.report.is_none());
        let note = overlay.note.as_deref().unwrap_or("");
        assert!(note.contains("cannot read session"), "{note}");
    }

    #[test]
    fn b_returns_to_the_picker_after_a_report_and_esc_closes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.jsonl");
        std::fs::write(&path, "").unwrap();
        let mut overlay = ContextVerifyOverlay::with_request(Some(path.clone()), None);
        overlay.show();
        overlay.verify(path, None);
        assert!(overlay.report.is_some());
        let mut app = App::new("s", false);
        assert_eq!(
            overlay.handle_key(key(KeyCode::Char('b')), &mut app),
            OverlayAction::None
        );
        assert!(overlay.report.is_none());
        assert_eq!(
            overlay.handle_key(key(KeyCode::Esc), &mut app),
            OverlayAction::Close
        );
    }
}
