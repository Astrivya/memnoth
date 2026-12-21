//! The Vault surface: beliefs you can see, the chain that explains them, and
//! the two acts that change them.
//!
//! Reading and writing are split on purpose. The surface never writes: `c` and
//! `x` put a runnable line in the composer and close, so the correction is a
//! line the person can read, edit and submit — the same `/vault correct` a
//! shell would run, with its receipt landing in the transcript. What the
//! surface does own is the link the receipt leaves behind: every version of a
//! belief, which one replaced which, and the closed rows behind `enter`.
//!
//! Three rules from the research are load-bearing:
//!
//! * **Current view never shows history.** Closed beliefs are counted in the
//!   header, not drawn struck-through between live ones; the chain is one
//!   explicit key away.
//! * **The replacement is linked both ways.** A successor names what it
//!   superseded, and the closed row names its successor, so a chain reads the
//!   same whether you walk forwards or backwards.
//! * **Origin is a word, confidence is a chip, and unrecorded is not zero.**
//!   `agent_inference` is printed, `conf 0.7` only when a number exists.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::output::rfc3339;
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;
use crate::vault::{VaultEntry, VaultListing};

/// Every version of one entity, oldest first: what `enter` opens and what a
/// correction receipt points at.
#[derive(Debug)]
struct Chain {
    subject: String,
    versions: Vec<VaultEntry>,
}

#[derive(Debug, Default)]
pub struct VaultOverlay {
    visible: bool,
    listing: VaultListing,
    loaded: bool,
    /// What could not be read, if anything. A blank pane with no reason is the
    /// worst state a browse surface can be in.
    error: Option<String>,
    selected: usize,
    query: String,
    editing: bool,
    /// A line the surface wants written in the composer. The host drains this
    /// after the key is handled, so the correction is an editable draft rather
    /// than a write the surface performed behind the person's back.
    prompt: Option<String>,
    /// The subject this surface was opened on (`/vault <subject>`), so the rail
    /// starts at the claim instead of at the top of the vault.
    subject: Option<String>,
    chain: Option<Chain>,
}

impl VaultOverlay {
    pub fn new() -> Self {
        Self::default()
    }

    /// Opened with a subject: `/vault auth` is a question about `auth`, so the
    /// chain for it is already open when the surface paints.
    pub fn with_subject(subject: impl Into<String>) -> Self {
        Self {
            subject: Some(subject.into()),
            ..Default::default()
        }
    }

    fn load(&mut self, app: &App) {
        let Some(ctx) = app.ctx.as_ref() else {
            self.error = Some("no vault in this process".to_string());
            return;
        };
        match crate::vault::listing(ctx, 200) {
            Ok(listing) => {
                if let Some(subject) = &self.subject {
                    let wanted = subject.to_ascii_lowercase();
                    if let Some(at) = listing
                        .entries
                        .iter()
                        .position(|entry| entry.name.to_ascii_lowercase() == wanted)
                    {
                        self.selected = at;
                    }
                }
                self.listing = listing;
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
        if self.subject.is_some() && self.chain.is_none() {
            self.open_chain(app);
        }
    }

    /// Entities that match the search box. Name and kind both match, because
    /// people look for `file` as often as for a filename.
    fn visible_entities(&self) -> Vec<&VaultEntry> {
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

    /// The entity the surface is pointed at: the chain being shown, the subject
    /// it was opened on, else the highlighted row.
    fn subject(&self) -> Option<String> {
        if let Some(chain) = &self.chain {
            return Some(chain.subject.clone());
        }
        if let Some(subject) = &self.subject {
            return Some(subject.clone());
        }
        self.visible_entities()
            .get(self.selected)
            .map(|entry| entry.name.clone())
    }

    /// Read every version of the subject. This is the chain the surface exists
    /// to show: `correct` closes one row and opens its successor, and the two
    /// name each other.
    fn open_chain(&mut self, app: &App) {
        let Some(name) = self.subject() else {
            return;
        };
        let Some(ctx) = app.ctx.as_ref() else {
            self.error = Some("no vault in this process".to_string());
            return;
        };
        match crate::vault::chain(ctx, &name) {
            Ok(versions) if !versions.is_empty() => {
                self.chain = Some(Chain {
                    subject: name,
                    versions,
                });
                self.error = None;
            }
            Ok(_) => self.error = Some(format!("no entity named {name:?} in the vault")),
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    /// `c`: the correction waits in the composer, not in a hidden write.
    fn correct(&mut self) -> OverlayAction {
        let Some(name) = self.subject() else {
            return OverlayAction::None;
        };
        self.prompt = Some(format!("/vault correct {name} --summary "));
        OverlayAction::Close
    }

    /// `x`: a retraction is a dry run first. The receipt names the entity and
    /// prints the `--apply` line; nothing is revoked from a single key.
    fn retract(&mut self) -> OverlayAction {
        let Some(name) = self.subject() else {
            return OverlayAction::None;
        };
        self.prompt = Some(format!("/vault forget {name} --reason "));
        OverlayAction::Close
    }
}

/// `2026-12-09` — a date, because a validity window is read as one.
fn valid_date(ms: i64) -> String {
    let stamp = rfc3339(ms.max(0));
    stamp.get(..10).unwrap_or(&stamp).to_string()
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

    fn take_prompt(&mut self) -> Option<String> {
        self.prompt.take()
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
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
            // Esc backs out of the chain first: the chain is a place inside the
            // surface, and the key that walked in is the key that walks out.
            KeyCode::Esc => {
                if self.chain.is_some() {
                    self.chain = None;
                    OverlayAction::None
                } else {
                    OverlayAction::Close
                }
            }
            KeyCode::Char('c') if !key.modifiers.contains(KeyModifiers::CONTROL) => self.correct(),
            KeyCode::Char('x') if !key.modifiers.contains(KeyModifiers::CONTROL) => self.retract(),
            KeyCode::Enter => {
                self.open_chain(app);
                OverlayAction::None
            }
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
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        frame.render_widget(Block::default().style(Style::default().bg(t.canvas)), area);

        let title = match &self.chain {
            Some(chain) => format!(
                " vault · chain · {} · {} versions ",
                chain.subject,
                chain.versions.len()
            ),
            None => format!(
                " vault · {} entities · {} beliefs · {} closed ",
                self.listing.entities, self.listing.total_beliefs, self.listing.superseded
            ),
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::default().fg(t.border))
            .title(Span::styled(
                title,
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            ));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.height < 4 || inner.width < 20 {
            // Below the floor: a resize note inside the frame, never a
            // blank bordered box that reads as an empty vault.
            frame.render_widget(
                Paragraph::new("resize to at least 24×8 to browse the vault")
                    .style(Style::default().fg(t.muted))
                    .wrap(Wrap { trim: true }),
                inner,
            );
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

        // ── The chain, or the beliefs of the selected entity ────────────────
        let mut lines: Vec<Line> = Vec::new();
        if let Some(chain) = &self.chain {
            for version in &chain.versions {
                let live = version.valid_to.is_none();
                let mut head = vec![
                    Span::styled(format!("#{} ", version.id), Style::default().fg(t.muted)),
                    Span::styled(
                        if live {
                            "current".to_string()
                        } else {
                            format!(
                                "closed {}",
                                valid_date(version.valid_to.unwrap_or_default())
                            )
                        },
                        Style::default()
                            .fg(if live { t.success } else { t.muted })
                            .add_modifier(Modifier::BOLD),
                    ),
                ];
                // The link, in both directions: a successor names the row it
                // replaced, and the closed row names the row that replaced it.
                if let Some(next) = version.superseded_by {
                    head.push(Span::styled(
                        format!(" · superseded by #{next}"),
                        Style::default().fg(t.accent),
                    ));
                } else if let Some(previous) = version.supersedes {
                    head.push(Span::styled(
                        format!(" · supersedes #{previous}"),
                        Style::default().fg(t.accent),
                    ));
                }
                head.push(Span::styled(
                    format!(" · from {}", valid_date(version.valid_from)),
                    Style::default().fg(t.muted),
                ));
                lines.push(Line::from(head));
                if !version.summary.is_empty() {
                    lines.push(Line::from(Span::styled(
                        format!("   {}", version.summary),
                        Style::default().fg(t.text),
                    )));
                }
                if version.beliefs.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "   no beliefs recorded",
                        Style::default().fg(t.muted),
                    )));
                }
                for belief in &version.beliefs {
                    let open = belief.valid_to.is_none();
                    let mut spans = vec![
                        Span::styled(
                            if open { "   ◉ " } else { "   ○ " },
                            Style::default().fg(if open { t.success } else { t.muted }),
                        ),
                        Span::styled(
                            belief.content.clone(),
                            Style::default().fg(if open { t.text } else { t.muted }),
                        ),
                    ];
                    if let Some(confidence) = belief.confidence {
                        spans.push(Span::styled(
                            format!("  conf {confidence:.1}"),
                            Style::default().fg(t.muted),
                        ));
                    }
                    if let Some(until) = belief.valid_to {
                        spans.push(Span::styled(
                            format!("  until {}", valid_date(until)),
                            Style::default().fg(t.muted),
                        ));
                    }
                    lines.push(Line::from(spans));
                }
                lines.push(Line::from(""));
            }
        } else if let Some(entry) = entities.get(self.selected) {
            if !entry.summary.is_empty() {
                lines.push(Line::from(Span::styled(
                    entry.summary.clone(),
                    Style::default().fg(t.muted),
                )));
                lines.push(Line::from(""));
            }
            // A version is not a belief list: say which one this is and, when
            // it replaced something, name it — the link the receipt carried.
            let mut lineage = vec![Span::styled(
                format!("#{} · from {}", entry.id, valid_date(entry.valid_from)),
                Style::default().fg(t.muted),
            )];
            if let Some(previous) = entry.supersedes {
                lineage.push(Span::styled(
                    format!(" · supersedes #{previous}"),
                    Style::default().fg(t.accent),
                ));
            }
            if let Some(next) = entry.superseded_by {
                lineage.push(Span::styled(
                    format!(" · superseded by #{next}"),
                    Style::default().fg(t.accent),
                ));
            }
            lines.push(Line::from(lineage));
            lines.push(Line::from(""));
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
                        valid_date(belief.valid_from)
                    ),
                    Style::default().fg(t.muted),
                )));
            }
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), panes[1]);

        // ── Keys ────────────────────────────────────────────────────────────
        let footer = if self.editing {
            format!("/{}▏ · enter keep · esc done", self.query)
        } else if self.chain.is_some() {
            "↑↓ entity · esc back · c correct · x retract".to_string()
        } else {
            "↑↓ entity · enter chain · c correct · x retract · / search · esc close".to_string()
        };
        frame.render_widget(
            Paragraph::new(footer).style(Style::default().fg(t.muted)),
            rows[1],
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("↑↓ / j k", "Move between entities"),
            ("enter", "Every version of this belief, with both links"),
            ("c", "Correct it — the line waits in the composer"),
            ("x", "Retract it — a dry run first, then the apply line"),
            ("/", "Search names, kinds and beliefs"),
            ("esc", "Close, or back out of a chain"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str) -> VaultEntry {
        VaultEntry {
            id: 1,
            kind: "concept".into(),
            name: name.into(),
            summary: String::new(),
            valid_from: 0,
            valid_to: None,
            supersedes: None,
            superseded_by: None,
            beliefs: Vec::new(),
        }
    }

    fn rendered(overlay: &mut VaultOverlay) -> String {
        let backend = ratatui::backend::TestBackend::new(110, 26);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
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
        text
    }

    /// D13: below the pane floor the vault draws a resize note, not a
    /// blank bordered box.
    #[test]
    fn below_the_floor_the_vault_draws_a_resize_note() {
        let mut overlay = VaultOverlay::new();
        overlay.show();
        let app = App::new("s", false);
        let backend = ratatui::backend::TestBackend::new(20, 6);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(text.contains("resize"), "{text}");
    }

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
                    beliefs: vec![crate::vault::VaultBelief {
                        id: 9,
                        kind: "fact".into(),
                        content: "builds go to the D cache".into(),
                        confidence: Some(0.7),
                        valid_from: 0,
                        valid_to: None,
                    }],
                    ..entry("alpha")
                },
                VaultEntry {
                    id: 2,
                    kind: "file".into(),
                    ..entry("beta")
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
        let mut overlay = VaultOverlay::new();
        overlay.loaded = true;
        overlay.visible = true;
        overlay.listing = crate::vault::VaultListing {
            entities: 1,
            total_beliefs: 2,
            superseded: 1,
            entries: vec![crate::vault::VaultEntry {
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
                ..entry("alpha")
            }],
        };
        let text = rendered(&mut overlay);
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

    #[test]
    fn correct_and_retract_hand_a_line_to_the_composer() {
        let mut overlay = VaultOverlay::new();
        overlay.loaded = true;
        overlay.visible = true;
        overlay.listing = VaultListing {
            entities: 1,
            total_beliefs: 0,
            superseded: 0,
            entries: vec![entry("alpha")],
        };
        let mut app = App::new("s", false);

        let action = overlay.handle_key(
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
            &mut app,
        );
        assert!(matches!(action, OverlayAction::Close), "correct closes");
        assert_eq!(
            overlay.take_prompt().as_deref(),
            Some("/vault correct alpha --summary "),
            "the surface never writes: it writes a line for the composer"
        );
        assert_eq!(overlay.take_prompt(), None, "a prompt is handed over once");

        let action = overlay.handle_key(
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
            &mut app,
        );
        assert!(matches!(action, OverlayAction::Close), "retract closes");
        assert_eq!(
            overlay.take_prompt().as_deref(),
            Some("/vault forget alpha --reason "),
            "retraction starts as a dry run; --apply is the receipt's line"
        );
    }

    #[test]
    fn a_chain_names_the_replacement_in_both_directions() {
        let mut overlay = VaultOverlay::new();
        overlay.loaded = true;
        overlay.visible = true;
        overlay.chain = Some(Chain {
            subject: "alpha".into(),
            versions: vec![
                VaultEntry {
                    id: 1,
                    valid_to: Some(10),
                    superseded_by: Some(2),
                    beliefs: vec![crate::vault::VaultBelief {
                        id: 4,
                        kind: "fact".into(),
                        content: "the old belief".into(),
                        confidence: None,
                        valid_from: 0,
                        valid_to: None,
                    }],
                    ..entry("alpha")
                },
                VaultEntry {
                    id: 2,
                    supersedes: Some(1),
                    summary: "the corrected belief".into(),
                    ..entry("alpha")
                },
            ],
        });
        let text = rendered(&mut overlay);
        assert!(text.contains("vault · chain · alpha"), "{text}");
        assert!(text.contains("superseded by #2"), "{text}");
        assert!(text.contains("supersedes #1"), "{text}");
        assert!(
            text.contains("the old belief"),
            "the chain is where history is allowed: {text}"
        );

        let mut app = App::new("s", false);
        let action = overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
        assert!(
            matches!(action, OverlayAction::None),
            "esc backs out of the chain before it closes the surface"
        );
        assert!(overlay.chain.is_none());
        let action = overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
        assert!(matches!(action, OverlayAction::Close));
    }
}
