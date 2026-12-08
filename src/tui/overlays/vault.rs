//! The Vault surface: beliefs you can see, and the chain that explains them.
//!
//! The vault had operations but nowhere to look at them, which is why it felt
//! like a database rather than a memory. This is the browse half: an entity
//! rail, the beliefs under the selected entity with their windows and origin,
//! and a search box. Nothing here writes — correcting and retracting ask for a
//! receipt in the composer, and those come after the reading surface is right.
//!
//! Two rules from the research are load-bearing:
//!
//! * **Current view never shows history.** Closed beliefs are counted in the
//!   header, not drawn struck-through between live ones; history belongs behind
//!   an explicit act.
//! * **Origin is a word, confidence is a chip, and unrecorded is not zero.**
//!   `agent_inference` is printed, `conf 0.7` only when a number exists.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

#[derive(Debug, Default)]
pub struct VaultOverlay {
    visible: bool,
    listing: crate::vault::VaultListing,
    loaded: bool,
    /// What could not be read, if anything. A blank pane with no reason is the
    /// worst state a browse surface can be in.
    error: Option<String>,
    selected: usize,
    query: String,
    editing: bool,
}

impl VaultOverlay {
    pub fn new() -> Self {
        Self::default()
    }

    fn load(&mut self, app: &App) {
        let Some(ctx) = app.ctx.as_ref() else {
            self.error = Some("no vault in this process".to_string());
            return;
        };
        match crate::vault::listing(ctx, 200) {
            Ok(listing) => self.listing = listing,
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    /// Entities that match the search box. Name and kind both match, because
    /// people look for `file` as often as for a filename.
    fn visible_entities(&self) -> Vec<&crate::vault::VaultEntry> {
        let query = self.query.to_ascii_lowercase();
        self.listing
            .entries
            .iter()
            .filter(|entry| {
                query.is_empty()
                    || entry.name.to_ascii_lowercase().contains(&query)
                    || entry.kind.to_ascii_lowercase().contains(&query)
                    || entry
                        .beliefs
                        .iter()
                        .any(|belief| belief.content.to_ascii_lowercase().contains(&query))
            })
            .collect()
    }

    fn clamp(&mut self) {
        let count = self.visible_entities().len();
        if count == 0 {
            self.selected = 0;
        } else if self.selected >= count {
            self.selected = count - 1;
        }
    }
}

impl Overlay for VaultOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Vault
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
        if !self.visible {
            return OverlayAction::None;
        }
        if self.editing {
            match key.code {
                KeyCode::Enter | KeyCode::Esc => self.editing = false,
                KeyCode::Backspace => {
                    self.query.pop();
                }
                KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.query.push(ch);
                }
                _ => {}
            }
            self.clamp();
            return OverlayAction::None;
        }
        match key.code {
            KeyCode::Esc => OverlayAction::Close,
            KeyCode::Char('/') => {
                self.editing = true;
                OverlayAction::None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
                OverlayAction::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.selected + 1 < self.visible_entities().len() {
                    self.selected += 1;
                }
                OverlayAction::None
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.clamp();
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        if !self.visible {
            return;
        }
        if !self.loaded {
            self.load(app);
            self.loaded = true;
        }
        let t = tokens();
        frame.render_widget(Clear, area);
        frame.render_widget(Block::default().style(Style::default().bg(t.canvas)), area);

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::default().fg(t.border))
            .title(Span::styled(
                format!(
                    " vault · {} entities · {} beliefs · {} closed ",
                    self.listing.entities, self.listing.total_beliefs, self.listing.superseded
                ),
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            ));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.height < 4 || inner.width < 20 {
            return;
        }

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(3), Constraint::Length(1)])
            .split(inner);
        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(34), Constraint::Min(10)])
            .split(rows[0]);

        // ── Entities ────────────────────────────────────────────────────────
        let entities = self.visible_entities();
        if let Some(error) = &self.error {
            frame.render_widget(
                Paragraph::new(error.as_str())
                    .wrap(Wrap { trim: true })
                    .style(Style::default().fg(t.error)),
                panes[0],
            );
        } else if entities.is_empty() {
            frame.render_widget(
                Paragraph::new(if self.query.is_empty() {
                    "The vault is empty. Beliefs arrive as the agent remembers them."
                } else {
                    "No entity matches that search."
                })
                .wrap(Wrap { trim: true })
                .style(Style::default().fg(t.muted)),
                panes[0],
            );
        } else {
            let mut lines = Vec::new();
            for (at, entry) in entities.iter().enumerate() {
                let here = at == self.selected;
                lines.push(Line::from(vec![
                    Span::styled(
                        if here { "▸ " } else { "  " },
                        Style::default().fg(t.accent),
                    ),
                    Span::styled(
                        entry.name.clone(),
                        Style::default()
                            .fg(if here { t.accent } else { t.text })
                            .add_modifier(if here {
                                Modifier::BOLD
                            } else {
                                Modifier::empty()
                            }),
                    ),
                    Span::styled(format!("  {}", entry.kind), Style::default().fg(t.muted)),
                ]));
            }
            frame.render_widget(Paragraph::new(lines), panes[0]);
        }

        // ── Beliefs of the selected entity ──────────────────────────────────
        let chosen = entities.get(self.selected);
        let mut lines: Vec<Line> = Vec::new();
        if let Some(entry) = chosen {
            if !entry.summary.is_empty() {
                lines.push(Line::from(Span::styled(
                    entry.summary.clone(),
                    Style::default().fg(t.muted),
                )));
                lines.push(Line::from(""));
            }
            if entry.beliefs.is_empty() {
                lines.push(Line::from(Span::styled(
                    "No beliefs recorded under this entity.",
                    Style::default().fg(t.muted),
                )));
            }
            for belief in &entry.beliefs {
                if belief.valid_to.is_some() {
                    continue; // history is behind an explicit act, never here
                }
                let mut spans = vec![
                    Span::styled("◉ ", Style::default().fg(t.success)),
                    Span::styled(belief.content.clone(), Style::default().fg(t.text)),
                ];
                if let Some(confidence) = belief.confidence {
                    spans.push(Span::styled(
                        format!("  conf {confidence:.1}"),
                        Style::default().fg(t.muted),
                    ));
                }
                lines.push(Line::from(spans));
                lines.push(Line::from(Span::styled(
                    format!(
                        "   {} · valid from {}",
                        belief.kind,
                        crate::auth::human_duration(std::time::Duration::from_millis(
                            belief.valid_from.max(0) as u64
                        ))
                    ),
                    Style::default().fg(t.muted),
                )));
            }
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), panes[1]);

        // ── Keys ────────────────────────────────────────────────────────────
        let footer = if self.editing {
            format!("/{}▏ · enter keep · esc done", self.query)
        } else {
            "↑↓ entity · / search · esc close".to_string()
        };
        frame.render_widget(
            Paragraph::new(footer).style(Style::default().fg(t.muted)),
            rows[1],
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("↑↓ / j k", "Move between entities"),
            ("/", "Search names, kinds and beliefs"),
            ("esc", "Close"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_narrows_the_rail_and_escape_closes() {
        let mut overlay = VaultOverlay::new();
        let mut app = App::new("s", false);
        overlay.show();
        overlay.listing = crate::vault::VaultListing {
            entities: 2,
            total_beliefs: 1,
            superseded: 0,
            entries: vec![
                crate::vault::VaultEntry {
                    id: 1,
                    kind: "concept".into(),
                    name: "alpha".into(),
                    summary: String::new(),
                    beliefs: vec![crate::vault::VaultBelief {
                        id: 9,
                        kind: "fact".into(),
                        content: "builds go to the D cache".into(),
                        confidence: Some(0.7),
                        valid_from: 0,
                        valid_to: None,
                    }],
                },
                crate::vault::VaultEntry {
                    id: 2,
                    kind: "file".into(),
                    name: "beta".into(),
                    summary: String::new(),
                    beliefs: Vec::new(),
                },
            ],
        };
        assert_eq!(overlay.visible_entities().len(), 2);

        for ch in "beta".chars() {
            overlay.handle_key(
                KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                &mut app,
            );
        }
        // Typing outside the search box is movement, not text; `/` owns text.
        assert_eq!(overlay.query, "");

        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
            &mut app,
        );
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE),
            &mut app,
        );
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
            &mut app,
        );
        overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
        assert_eq!(overlay.query, "be");
        let narrowed = overlay.visible_entities();
        assert_eq!(narrowed.len(), 1);
        assert_eq!(narrowed[0].name, "beta");

        let action = overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
        assert!(matches!(action, OverlayAction::Close));
    }

    #[test]
    fn a_closed_belief_is_counted_but_not_drawn() {
        let backend = ratatui::backend::TestBackend::new(100, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        let mut overlay = VaultOverlay::new();
        overlay.loaded = true;
        overlay.visible = true;
        overlay.listing = crate::vault::VaultListing {
            entities: 1,
            total_beliefs: 2,
            superseded: 1,
            entries: vec![crate::vault::VaultEntry {
                id: 1,
                kind: "concept".into(),
                name: "alpha".into(),
                summary: String::new(),
                beliefs: vec![
                    crate::vault::VaultBelief {
                        id: 1,
                        kind: "fact".into(),
                        content: "the current belief".into(),
                        confidence: None,
                        valid_from: 0,
                        valid_to: None,
                    },
                    crate::vault::VaultBelief {
                        id: 2,
                        kind: "fact".into(),
                        content: "the withdrawn belief".into(),
                        confidence: Some(0.4),
                        valid_from: 0,
                        valid_to: Some(10),
                    },
                ],
            }],
        };
        let app = App::new("s", false);
        terminal
            .draw(|frame| {
                let area = frame.area();
                overlay.render(frame, area, &app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(text.contains("the current belief"), "{text}");
        assert!(
            !text.contains("the withdrawn belief"),
            "history stays behind an explicit act: {text}"
        );
        assert!(
            text.contains("1 closed"),
            "the count is the header's job: {text}"
        );
    }
}
