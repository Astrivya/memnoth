//! `/exit-ramp` — pick a code-index export in the workspace and show its
//! reconciled import receipt.
//!
//! Bare `/exit-ramp` lists workspace files through the same bounded walk the
//! `@` picker uses (`workspace_files`), filters as you type, and runs the same
//! `exit_ramp_run` answer on Enter. A line that already names a file
//! (`/exit-ramp export.json`) opens directly on its receipt. Only field names
//! of secret-shaped fields are rendered; values are never copied into the
//! report or the frame.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use serde_json::Value;
use std::path::PathBuf;

use crate::output::ellipsize;
use crate::tui::app::{App, workspace_files};
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

/// The picker never walks more than this many candidate files at once; typing a
/// query narrows the walk rather than paying for a whole-tree materialisation.
const MAX_FILES: usize = 200;

/// The selected code-index export's import receipt screen.
#[derive(Debug, Default)]
pub struct ExitRampOverlay {
    visible: bool,
    root: PathBuf,
    files: Vec<PathBuf>,
    selected: usize,
    filter: String,
    /// The path typed on the command line, if any.
    request_path: Option<PathBuf>,
    /// The receipt on screen, and the file it belongs to.
    report: Option<Value>,
    report_path: Option<PathBuf>,
    headline: Option<String>,
    note: Option<String>,
    scroll: usize,
}

impl ExitRampOverlay {
    /// An empty screen, used by the factory and the reachability test.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opened by the verb with the optional path already parsed.
    pub fn with_request(path: Option<PathBuf>) -> Self {
        Self {
            request_path: path,
            ..Self::default()
        }
    }

    fn current(&self) -> Option<&PathBuf> {
        self.files.get(self.selected)
    }

    fn read_files(&mut self, query: &str) {
        self.files = if self.root.as_os_str().is_empty() {
            Vec::new()
        } else {
            workspace_files(&self.root, query, MAX_FILES)
        };
        self.selected = 0;
    }

    fn move_by(&mut self, delta: i64) {
        if self.files.is_empty() {
            return;
        }
        let last = self.files.len() as i64 - 1;
        let next = (self.selected as i64 + delta).clamp(0, last);
        self.selected = next as usize;
    }

    fn import_selected(&mut self) {
        let Some(relative) = self.current().cloned() else {
            return;
        };
        let path = self.root.join(relative);
        self.import_path(path);
    }

    /// Run the same receipt the terminal verb produces. Secrets never enter the
    /// report; only field names travel in `secret_fields`.
    fn import_path(&mut self, path: PathBuf) {
        let resolved = if path.is_absolute() {
            path.clone()
        } else {
            self.root.join(&path)
        };
        let args = crate::cli::ExitRampArgs { path: resolved };
        match crate::commands::exit_ramp_run(&args) {
            Ok(outcome) => {
                self.report_path = Some(path);
                self.headline = Some(outcome.text);
                self.report = Some(outcome.data);
                self.note = None;
                self.scroll = 0;
            }
            Err(error) => {
                self.report = None;
                self.report_path = Some(path);
                self.headline = None;
                self.note = Some(format!("{error:#}"));
                self.scroll = 0;
            }
        }
    }

    fn report_title(&self) -> String {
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
            .unwrap_or_else(|| "export".to_string())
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
        let header = if let Some(note) = &self.note {
            note.clone()
        } else if self.filter.is_empty() {
            "pick a file to receipt — type to filter".to_string()
        } else {
            format!("filter: {} · {} match(es)", self.filter, self.files.len())
        };
        frame.render_widget(
            Paragraph::new(ellipsize(&header, chunks[0].width as usize * 2))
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
            .files
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(|(index, path)| {
                let selected = index == self.selected;
                let text = format!("{}{}", if selected { "> " } else { "  " }, path.display());
                let style = if selected {
                    Style::default()
                        .fg(t.accent)
                        .add_modifier(Modifier::REVERSED)
                } else {
                    Style::default().fg(t.text)
                };
                Line::from(Span::styled(
                    ellipsize(&text, chunks[1].width as usize),
                    style,
                ))
            })
            .collect();
        let body = if lines.is_empty() {
            let empty = if self.filter.is_empty() {
                "  no files in this workspace — type a path: /exit-ramp <path>".to_string()
            } else {
                format!("  no files match \"{}\"", self.filter)
            };
            vec![Line::from(Span::styled(
                ellipsize(&empty, chunks[1].width as usize),
                Style::default().fg(t.muted),
            ))]
        } else {
            lines
        };
        frame.render_widget(Paragraph::new(body), chunks[1]);
        frame.render_widget(
            Paragraph::new(ellipsize(
                "type to filter · ↑↓ move · enter receipt · esc close",
                chunks[2].width as usize,
            ))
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
        let headline = self
            .headline
            .clone()
            .unwrap_or_else(|| "code-index exit ramp".to_string());
        let reconciles = report["reconciles"].as_bool().unwrap_or(false);
        let header = vec![
            Line::from(Span::styled(
                ellipsize(&headline, chunks[0].width.saturating_sub(2) as usize),
                Style::default()
                    .fg(if reconciles { t.success } else { t.warning })
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                format!("source: {}", self.report_title()),
                Style::default().fg(t.muted),
            )),
        ];
        frame.render_widget(Paragraph::new(header).wrap(Wrap { trim: true }), chunks[0]);

        let items = report["items"].as_array().cloned().unwrap_or_default();
        let mut all: Vec<(String, Style)> = Vec::with_capacity(items.len());
        for item in &items {
            let disposition = item["disposition"].as_str().unwrap_or("unknown");
            let id = item["id"].as_str().unwrap_or("(no id)");
            let mut text = format!("[{disposition}] {id}");
            if let Some(kind) = item["kind"].as_str().filter(|kind| !kind.trim().is_empty()) {
                text.push_str(&format!(" · kind {kind}"));
            }
            if let Some(reason) = item["reason"].as_str() {
                text.push_str(&format!(" · reason {reason}"));
            }
            if let Some(secrets) = item["secret_fields"].as_array() {
                let names: Vec<&str> = secrets.iter().filter_map(Value::as_str).collect();
                if !names.is_empty() {
                    text.push_str(&format!(" · secret fields: {}", names.join(", ")));
                }
            }
            let style = match disposition {
                "imported" => Style::default().fg(t.success),
                "quarantined" => Style::default().fg(t.warning),
                _ => Style::default().fg(t.muted),
            };
            all.push((text, style));
        }
        let height = chunks[1].height as usize;
        let max_scroll = all.len().saturating_sub(height);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
        let lines: Vec<Line> = if all.is_empty() {
            vec![Line::from(Span::styled(
                "  no records found in this export",
                Style::default().fg(t.muted),
            ))]
        } else {
            all.iter()
                .skip(self.scroll)
                .take(height)
                .map(|(text, style)| {
                    Line::from(Span::styled(
                        ellipsize(text, chunks[1].width as usize),
                        *style,
                    ))
                })
                .collect()
        };
        frame.render_widget(Paragraph::new(lines), chunks[1]);
        frame.render_widget(
            Paragraph::new(ellipsize(
                "↑↓ scroll · b pick another · esc close",
                chunks[2].width as usize,
            ))
            .style(Style::default().fg(t.muted)),
            chunks[2],
        );
    }
}

impl Overlay for ExitRampOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::ExitRamp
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
            self.note =
                Some("no workspace context — use /exit-ramp <path> with a file path".to_string());
            return;
        };
        self.root = ctx.root.clone();
        if let Some(path) = self.request_path.clone() {
            self.import_path(path);
            return;
        }
        self.read_files("");
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, _app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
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
                    self.headline = None;
                    self.note = None;
                    self.scroll = 0;
                    self.filter.clear();
                    self.read_files("");
                }
                _ => {}
            }
            return OverlayAction::None;
        }
        match key.code {
            KeyCode::Esc => {
                if self.filter.is_empty() {
                    return OverlayAction::Close;
                }
                self.filter.clear();
                self.note = None;
                self.read_files("");
            }
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-10),
            KeyCode::PageDown => self.move_by(10),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = self.files.len().saturating_sub(1),
            KeyCode::Enter => self.import_selected(),
            KeyCode::Backspace => {
                self.filter.pop();
                self.note = None;
                let query = self.filter.clone();
                self.read_files(&query);
            }
            KeyCode::Char(ch) if !ctrl && !alt && !ch.is_control() => {
                self.filter.push(ch);
                self.note = None;
                let query = self.filter.clone();
                self.read_files(&query);
            }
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
            format!(" exit-ramp · {} ", self.report_title())
        } else {
            format!(" exit-ramp · {} files ", self.files.len())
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
                ("↑ / ↓", "scroll receipt"),
                ("b", "pick another file"),
                ("esc", "close"),
            ]
        } else {
            vec![
                ("type", "filter workspace files"),
                ("↑ / ↓", "move"),
                ("enter", "receipt selected export"),
                ("esc", "clear filter, then close"),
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

    fn draw(overlay: &mut ExitRampOverlay) -> String {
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
    fn the_picker_imports_an_export_without_leaking_secret_values() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("export.json"),
            r#"{"items":[{"id":"n1","kind":"symbol"},{"id":"n2","api_key":"sk-do-not-display"}]}"#,
        )
        .unwrap();
        let mut overlay = ExitRampOverlay::new();
        overlay.root = dir.path().to_path_buf();
        overlay.read_files("");
        let index = overlay
            .files
            .iter()
            .position(|path| path.ends_with("export.json"))
            .expect("export.json should be listed");
        overlay.selected = index;

        overlay.import_selected();
        let report = overlay.report.as_ref().expect("an import receipt");
        assert_eq!(report["counts"]["imported"], 1);
        assert_eq!(report["counts"]["quarantined"], 1);
        let text = draw(&mut overlay);
        assert!(text.contains("n1"), "{text}");
        assert!(text.contains("secret fields: api_key"), "{text}");
        assert!(
            !text.contains("sk-do-not-display"),
            "secret value leaked to the frame: {text}"
        );
        assert!(text.contains("esc close"), "{text}");
    }

    #[test]
    fn a_missing_export_is_a_note_and_esc_still_closes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.json");
        let mut overlay = ExitRampOverlay::with_request(Some(path.clone()));
        overlay.show();
        overlay.import_path(path);
        assert!(overlay.report.is_none());
        let note = overlay.note.as_deref().unwrap_or("");
        assert!(
            note.contains("could not read the code-index export"),
            "{note}"
        );
        let mut app = App::new("s", false);
        assert_eq!(
            overlay.handle_key(key(KeyCode::Esc), &mut app),
            OverlayAction::Close
        );
    }

    #[test]
    fn typing_filters_and_b_returns_to_the_picker_from_a_receipt() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("alpha.json"), r#"[{"id":"a1"}]"#).unwrap();
        std::fs::write(dir.path().join("beta.json"), r#"[{"id":"b1"}]"#).unwrap();
        let mut overlay = ExitRampOverlay::new();
        overlay.visible = true;
        overlay.root = dir.path().to_path_buf();
        overlay.read_files("");
        let mut app = App::new("s", false);
        for ch in "beta".chars() {
            overlay.handle_key(key(KeyCode::Char(ch)), &mut app);
        }
        assert_eq!(overlay.filter, "beta");
        assert_eq!(overlay.files, vec![PathBuf::from("beta.json")]);
        overlay.handle_key(key(KeyCode::Enter), &mut app);
        assert!(overlay.report.is_some());
        assert_eq!(
            overlay.handle_key(key(KeyCode::Char('b')), &mut app),
            OverlayAction::None
        );
        assert!(overlay.report.is_none());
        assert!(overlay.filter.is_empty());
        assert_eq!(overlay.files.len(), 2);
    }
}
