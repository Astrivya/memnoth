//! `/audit` — chain status and the tail of the trail, live.
//!
//! Bare `/audit` used to be a usage error; the subcommands still answer as
//! verbs (`show`, `verify`, `export`). This surface reads the same audit
//! destination those verbs read (`crate::audit_cmd::log_path`), verifies it
//! with the engine's `verify_log` — the verifier `mn audit verify` runs —
//! and draws the newest events as rows. A missing log is drawn as what
//! `audit_cmd` says it is: an empty trail, nothing to verify, never a
//! verified empty chain. A broken chain names its first bad sequence and
//! the verifier's reason on the status line.
//!
//! Keys: arrows/PgUp/PgDn walk the tail (newest selected at open), `r`
//! re-verifies and re-reads, Esc/q closes; Ctrl+C peels in the host. The
//! status line is words (`chain intact` / `chain broken`), so Plain mode
//! and `NO_COLOR` lose nothing to it.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::output::ellipsize;
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

#[derive(Debug, Default)]
pub struct AuditOverlay {
    visible: bool,
    /// The status sentence, composed from the verifier's own answer.
    status: Option<String>,
    broken: bool,
    events: Vec<memnoth_engine::AuditEvent>,
    selected: usize,
}

impl AuditOverlay {
    /// An empty overlay, used by the factory and the reachability test.
    pub fn new() -> Self {
        Self::default()
    }

    fn load(&mut self, app: &App) {
        let Some(ctx) = app.ctx.as_ref() else {
            self.status =
                Some("no workspace context — the audit trail lives under ~/.memnoth".to_string());
            self.broken = false;
            self.events.clear();
            return;
        };
        let path = crate::audit_cmd::log_path(ctx);
        if !path.exists() {
            self.status = Some(format!(
                "no audit log yet at {} — an empty trail, nothing to verify",
                path.display()
            ));
            self.broken = false;
            self.events.clear();
            self.selected = 0;
            return;
        }
        match memnoth_engine::verify_log(&path) {
            Ok(verification) => {
                self.broken = !verification.ok;
                self.status = Some(if verification.ok {
                    format!(
                        "chain intact · {} event(s) · {}",
                        verification.events,
                        path.display()
                    )
                } else {
                    format!(
                        "chain broken · first bad seq {} · {} · {}",
                        verification
                            .first_bad_seq
                            .map(|seq| seq.to_string())
                            .unwrap_or_else(|| "?".to_string()),
                        verification.reason.as_deref().unwrap_or("unknown"),
                        path.display()
                    )
                });
            }
            Err(error) => {
                self.broken = true;
                self.status = Some(format!("could not verify {}: {error:#}", path.display()));
            }
        }
        match crate::audit_cmd::read_events(&path) {
            Ok(events) => {
                self.events = events;
                // The tail is the news: open on the newest event.
                self.selected = self.events.len().saturating_sub(1);
            }
            Err(error) => {
                self.events.clear();
                self.selected = 0;
                let detail = format!("events could not be read: {error:#}");
                self.status = Some(match &self.status {
                    Some(status) => format!("{status} · {detail}"),
                    None => detail,
                });
            }
        }
    }

    fn move_by(&mut self, delta: i64) {
        if self.events.is_empty() {
            return;
        }
        let last = self.events.len() as i64 - 1;
        self.selected = (self.selected as i64 + delta).clamp(0, last) as usize;
    }
}

impl Overlay for AuditOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Audit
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
                self.selected = self.events.len().saturating_sub(1);
            }
            KeyCode::Char('r') => self.load(app),
            _ => {}
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        let t = tokens();
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        let title = if self.events.is_empty() {
            " Audit Trail ".to_string()
        } else {
            format!(
                " Audit Trail · {} event(s) · newest last ",
                self.events.len()
            )
        };
        frame.render_widget(Block::default().title(title).borders(Borders::ALL), area);
        let inner = area.inner(ratatui::layout::Margin {
            vertical: 1,
            horizontal: 1,
        });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2), // chain status
                Constraint::Min(0),    // tail rows
                Constraint::Length(1), // keys
            ])
            .split(inner);

        let status = self.status.clone().unwrap_or_else(|| {
            "open /audit to verify the chain and read the newest events".to_string()
        });
        let status_style = if self.broken {
            Style::default().fg(t.error).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(t.muted)
        };
        frame.render_widget(
            Paragraph::new(ellipsize(&status, chunks[0].width as usize * 2))
                .wrap(Wrap { trim: true })
                .style(status_style),
            chunks[0],
        );

        let visible = chunks[1].height as usize;
        let start = self.selected.saturating_sub(visible.saturating_sub(1));
        let lines: Vec<Line> = self
            .events
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(|(index, event)| {
                let gutter = if index == self.selected { "> " } else { "  " };
                let width = chunks[1].width.saturating_sub(2) as usize;
                let text = ellipsize(
                    &format!(
                        "{gutter}#{} {} · {} · {} · {}",
                        event.seq, event.at, event.action, event.outcome, event.target
                    ),
                    width,
                );
                let style = if index == self.selected {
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
                "  no audit events to show",
                Style::default().fg(t.muted),
            ))]
        } else {
            lines
        };
        frame.render_widget(Paragraph::new(body), chunks[1]);

        let keys = "up/down row · pgup/pgdn jump · r re-verify · esc close";
        frame.render_widget(
            Paragraph::new(ellipsize(keys, chunks[2].width as usize))
                .style(Style::default().fg(t.muted)),
            chunks[2],
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("up / down", "move row"),
            ("pgup / pgdn", "jump five rows"),
            ("r", "re-verify and re-read"),
            ("esc", "close"),
        ]
    }
}

#[cfg(test)]
mod tests;
