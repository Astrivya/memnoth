//! Full transcript pager: every entry, reasoning body and tool output,
//! with an in-app case-insensitive search.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};

use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

#[derive(Debug, Default)]
pub struct TranscriptOverlay {
    visible: bool,
    lines: Vec<String>,
    query: String,
    filtering: bool,
    scroll: usize,
    selected_match: usize,
}

impl TranscriptOverlay {
    pub fn new() -> Self {
        Self::default()
    }

    fn matches(&self) -> Vec<&String> {
        let needle = self.query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return self.lines.iter().collect();
        }
        self.lines
            .iter()
            .filter(|line| line.to_ascii_lowercase().contains(&needle))
            .collect()
    }

    fn scroll_by(&mut self, delta: isize, visible: usize) {
        let total = self.matches().len();
        let max = total.saturating_sub(visible.max(1));
        let next = (self.scroll as isize + delta).clamp(0, max as isize) as usize;
        self.scroll = next;
    }
}

impl Overlay for TranscriptOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Transcript
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
    }

    fn on_open(&mut self, app: &mut App) {
        self.lines = app.transcript_pager_lines();
        self.query.clear();
        self.filtering = false;
        self.scroll = 0;
        self.selected_match = 0;
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, _app: &mut App) -> OverlayAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if self.filtering {
            match key.code {
                KeyCode::Esc => {
                    self.filtering = false;
                    self.query.clear();
                    self.scroll = 0;
                    self.selected_match = 0;
                }
                KeyCode::Enter => self.filtering = false,
                KeyCode::Backspace => {
                    self.query.pop();
                    self.scroll = 0;
                    self.selected_match = 0;
                }
                KeyCode::Char(ch) if !ctrl => {
                    self.query.push(ch);
                    self.scroll = 0;
                    self.selected_match = 0;
                }
                _ => {}
            }
            return OverlayAction::None;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return OverlayAction::Close,
            KeyCode::Char('/') => {
                self.filtering = true;
                self.query.clear();
                self.scroll = 0;
            }
            KeyCode::Up | KeyCode::Char('k') => self.scroll_by(-1, 20),
            KeyCode::Down | KeyCode::Char('j') => self.scroll_by(1, 20),
            KeyCode::PageUp => self.scroll_by(-18, 20),
            KeyCode::PageDown => self.scroll_by(18, 20),
            KeyCode::Home | KeyCode::Char('g') => self.scroll = 0,
            KeyCode::End | KeyCode::Char('G') => self.scroll = usize::MAX,
            KeyCode::Char('n') => {
                let count = self.matches().len();
                if count > 0 {
                    self.selected_match = (self.selected_match + 1) % count;
                    self.scroll = self.selected_match;
                }
            }
            KeyCode::Char('N') => {
                let count = self.matches().len();
                if count > 0 {
                    self.selected_match = (self.selected_match + count - 1) % count;
                    self.scroll = self.selected_match;
                }
            }
            _ => {}
        }
        if self.scroll == usize::MAX {
            let count = self.matches().len();
            self.scroll = count.saturating_sub(1);
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        let t = tokens();
        let rect = Rect::new(
            area.x + 1,
            area.y,
            area.width.saturating_sub(2),
            area.height,
        );
        crate::tui::theme::clear_with(frame, rect, crate::tui::theme::tokens().surface);
        let title = if self.filtering {
            format!(" transcript · /{} ", self.query)
        } else if self.query.trim().is_empty() {
            " transcript ".to_string()
        } else {
            format!(" transcript · /{} ", self.query)
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(t.border))
            .title(Span::styled(
                title,
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let visible = inner.height.saturating_sub(1) as usize;
        let total = self.matches().len();
        if self.scroll > total.saturating_sub(visible) {
            self.scroll = total.saturating_sub(visible);
        }
        let lines = self.matches();
        let mut rows: Vec<Line> = lines
            .iter()
            .skip(self.scroll)
            .take(visible)
            .map(|line| Line::from(Span::styled((*line).clone(), Style::default().fg(t.text))))
            .collect();
        if rows.is_empty() {
            rows.push(Line::from(Span::styled(
                "no transcript lines match",
                Style::default().fg(t.muted),
            )));
        }
        let hint = if self.filtering {
            "enter keep filter · esc clear · type to match".to_string()
        } else {
            format!(
                "{}-{} of {} · / search · j/k scroll · n/N match · esc close",
                (self.scroll + 1).min(total.max(1)),
                (self.scroll + visible).min(total),
                total
            )
        };
        rows.push(Line::from(Span::styled(hint, Style::default().fg(t.muted))));
        frame.render_widget(Paragraph::new(rows).wrap(Wrap { trim: false }), inner);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("/", "search the transcript"),
            ("j/k", "scroll one line"),
            ("n/N", "next/previous match"),
            ("esc", "close the transcript"),
        ]
    }
}
