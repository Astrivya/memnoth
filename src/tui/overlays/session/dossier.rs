//! Case File overlay: the compact evidence rail as a modal on narrow terminals.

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
pub struct DossierOverlay {
    visible: bool,
}

impl DossierOverlay {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Overlay for DossierOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Dossier
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, _app: &mut App) -> OverlayAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => OverlayAction::Close,
            KeyCode::Char('b') if ctrl => OverlayAction::Close,
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        let t = tokens();
        let width = area.width.saturating_sub(4).clamp(24, 48);
        let height = area.height.saturating_sub(4).max(6);
        let x = area.x + (area.width.saturating_sub(width)) / 2;
        let y = area.y + (area.height.saturating_sub(height)) / 2;
        let rect = Rect::new(x, y, width, height);
        crate::tui::theme::clear_with(frame, rect, crate::tui::theme::tokens().surface);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(t.border))
            .title(Span::styled(
                " case file ",
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let mut lines = vec![Line::from(Span::styled(
            app.dossier_lines(inner.width as usize)
                .first()
                .cloned()
                .unwrap_or_else(|| "no turn yet".to_string()),
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        ))];
        for row in app.dossier_lines(inner.width as usize).into_iter().skip(1) {
            lines.push(Line::from(Span::styled(row, Style::default().fg(t.muted))));
        }
        lines.push(Line::from(Span::styled(
            "ctrl+b closes · esc closes",
            Style::default().fg(t.muted),
        )));
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![("esc", "close the case file")]
    }
}
