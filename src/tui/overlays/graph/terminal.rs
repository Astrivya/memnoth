//! Live terminal view for one managed run from the Work deck.
//!
//! Work is the index; this is the screen. It streams the job's bounded output,
//! shows the exact command/status/exit, and supports stop (`x`) and restart
//! (`r`) without dumping logs into the transcript.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};

use crate::output::ellipsize;
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

#[derive(Debug)]
pub(crate) struct TerminalOverlay {
    visible: bool,
    job_id: Option<String>,
    notice: Option<String>,
}

impl TerminalOverlay {
    pub(crate) fn new() -> Self {
        Self {
            visible: false,
            job_id: None,
            notice: None,
        }
    }

    pub(crate) fn for_job(id: impl Into<String>) -> Self {
        Self {
            visible: false,
            job_id: Some(id.into()),
            notice: None,
        }
    }
}

impl Overlay for TerminalOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Terminal
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.notice = None;
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => OverlayAction::Close,
            KeyCode::Char('x') | KeyCode::Char('X') => {
                if let Some(id) = self.job_id.clone() {
                    let result = app
                        .jobs
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .cancel(&id);
                    match result {
                        Ok(true) => {
                            app.sync_jobs();
                            self.notice = Some(format!("Stopped {id}."));
                        }
                        Ok(false) => self.notice = Some(format!("{id} already finished.")),
                        Err(error) => self.notice = Some(format!("Could not stop {id}: {error}")),
                    }
                }
                OverlayAction::None
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                if let Some(id) = self.job_id.clone() {
                    let result = app
                        .jobs
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .restart(&id);
                    match result {
                        Ok(new_id) => {
                            app.sync_jobs();
                            self.notice = Some(format!("Restarted {id} as {new_id}."));
                            self.job_id = Some(new_id);
                        }
                        Err(error) => {
                            self.notice = Some(format!("Could not restart {id}: {error}"))
                        }
                    }
                }
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        let t = tokens();
        crate::tui::theme::clear_with(frame, area, t.surface);
        frame.render_widget(Block::default().style(Style::default().bg(t.surface)), area);
        if area.width < 30 || area.height < 5 {
            frame.render_widget(
                Paragraph::new("Resize the terminal to open the terminal view")
                    .style(Style::default().fg(t.muted)),
                area,
            );
            return;
        }
        let Some(id) = self.job_id.as_deref() else {
            frame.render_widget(
                Paragraph::new("No run selected. Open a run from the Work deck.")
                    .style(Style::default().fg(t.muted).bg(t.surface)),
                area,
            );
            return;
        };
        let snapshot = {
            let jobs = app.jobs.lock().unwrap_or_else(|e| e.into_inner());
            jobs.get(id).map(|job| {
                (
                    job.status.label().to_string(),
                    job.command.clone(),
                    job.exit,
                    job.pid(),
                    job.tail(120),
                )
            })
        };
        let Some((status, command, exit, pid, tail)) = snapshot else {
            frame.render_widget(
                Paragraph::new(format!("Run {id} is no longer in this session."))
                    .style(Style::default().fg(t.muted).bg(t.surface)),
                area,
            );
            return;
        };
        let width = area.width.saturating_sub(4) as usize;
        let mut lines: Vec<Line<'static>> = Vec::new();
        lines.push(Line::from(vec![
            Span::styled(id.to_string(), Style::default().fg(t.accent)),
            Span::styled(
                format!(
                    " · {status} · pid {} · exit {}",
                    pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
                    exit.map(|c| c.to_string()).unwrap_or_else(|| "-".into())
                ),
                Style::default().fg(t.muted),
            ),
        ]));
        lines.push(Line::from(Span::styled(
            format!("cmd  {}", ellipsize(&command, width.saturating_sub(5))),
            Style::default().fg(t.text),
        )));
        lines.push(Line::from(Span::styled(
            "─".repeat(width.min(120)),
            Style::default().fg(t.border),
        )));
        let body_room = area.height.saturating_sub(lines.len() as u16 + 2) as usize;
        let skip = tail.len().saturating_sub(body_room);
        for line in tail.iter().skip(skip) {
            let clean: String = line
                .chars()
                .filter(|ch| !ch.is_control() || *ch == '\t')
                .collect();
            lines.push(Line::from(Span::styled(
                ellipsize(&clean, width),
                Style::default().fg(t.text),
            )));
        }
        if tail.is_empty() {
            lines.push(Line::from(Span::styled(
                "no output yet",
                Style::default().fg(t.muted),
            )));
        }
        frame.render_widget(
            Paragraph::new(lines)
                .style(Style::default().bg(t.surface))
                .wrap(Wrap { trim: false })
                .block(Block::default().style(Style::default().bg(t.surface))),
            area.inner(ratatui::layout::Margin::new(2, 1)),
        );
        let footer = self
            .notice
            .clone()
            .unwrap_or_else(|| "x stop · r restart · esc back".to_string());
        if area.height > 1 {
            let footer_area = Rect {
                x: area.x + 2,
                y: area.y + area.height - 1,
                width: area.width.saturating_sub(4),
                height: 1,
            };
            frame.render_widget(
                Paragraph::new(ellipsize(&footer, width))
                    .style(Style::default().fg(t.accent).bg(t.surface)),
                footer_area,
            );
        }
    }
}
