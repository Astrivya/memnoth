//! `/memory` — what the vault currently believes, newest first, live.
//!
//! Bare `/memory` used to print the vault status lines into the transcript
//! and ignore any argument; `/memory <args>` still does exactly that. The
//! bare word now opens this surface instead: it reads the same listing the
//! Vault browser reads (`crate::vault::listing`) through the session's own
//! context, flattens the current beliefs (`valid_to` unset) across entities,
//! and walks them newest first. A row is `claim · via <belief.kind> ·
//! <entity name>` — the kind is the only provenance the listing carries, so
//! nothing finer is invented here.
//!
//! Contradictions come from `crate::vault::contradictions(ctx, None)`: a row
//! whose entity name appears there (a `previous_name`, or a relation's
//! `source`/`target`) carries the word `contradicted` in-row, so the flag
//! survives Plain mode and `NO_COLOR` where colour alone would vanish.
//!
//! The surface never writes: Enter drafts `/evidence <subject>` and `f`
//! drafts `/vault forget <name> --reason ` into the composer (the
//! `take_prompt` pattern the Vault and review-hub surfaces use), where the
//! line can be read and edited before it sends. A missing or unreadable
//! vault is drawn as what it is — an empty state naming the vault path —
//! never as rows.

use std::collections::HashSet;
use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use serde_json::Value;

use crate::output::ellipsize;
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;
use crate::vault::VaultListing;

/// One current belief, flattened out of its entity for the walk.
#[derive(Debug, Clone, PartialEq)]
struct MemoryRow {
    /// The entity the belief hangs on: the subject `/evidence` and
    /// `/vault forget` both name.
    subject: String,
    claim: String,
    /// The belief's own kind — the only provenance the listing carries.
    kind: String,
    valid_from: i64,
    contradicted: bool,
}

impl MemoryRow {
    fn text(&self) -> String {
        let flag = if self.contradicted {
            " · contradicted"
        } else {
            ""
        };
        format!(
            "{} · via {} · {}{}",
            self.claim, self.kind, self.subject, flag
        )
    }
}

#[derive(Debug, Default)]
pub struct MemoryOverlay {
    visible: bool,
    rows: Vec<MemoryRow>,
    selected: usize,
    /// The empty/error sentence, composed at load: the vault path when there
    /// is a context to name it from, never a guess.
    status: Option<String>,
    /// A line the surface wants written in the composer (see `take_prompt`).
    prompt: Option<String>,
}

impl MemoryOverlay {
    /// An empty overlay, used by the factory and the reachability test.
    pub fn new() -> Self {
        Self::default()
    }

    /// Flatten a listing's current beliefs, newest first. Closed beliefs
    /// (`valid_to` set) are history and never become rows here.
    fn rows_from_listing(listing: &VaultListing, contradicted: &HashSet<String>) -> Vec<MemoryRow> {
        let mut rows: Vec<MemoryRow> = Vec::new();
        for entry in &listing.entries {
            let flagged = contradicted.contains(&entry.name.to_ascii_lowercase());
            for belief in &entry.beliefs {
                if belief.valid_to.is_some() {
                    continue;
                }
                rows.push(MemoryRow {
                    subject: entry.name.clone(),
                    claim: belief.content.clone(),
                    kind: belief.kind.clone(),
                    valid_from: belief.valid_from,
                    contradicted: flagged,
                });
            }
        }
        rows.sort_by(|a, b| {
            b.valid_from
                .cmp(&a.valid_from)
                .then_with(|| a.subject.cmp(&b.subject))
                .then_with(|| a.claim.cmp(&b.claim))
        });
        rows
    }

    /// The entity names a contradictions payload flags. Rows name the subject
    /// as `previous_name` (a reasoned supersession) or as a revoked relation's
    /// `source`/`target`; all three are subjects a reader should be warned
    /// about in place. Names are lowercased: entity matching is
    /// case-insensitive everywhere the vault reads it back.
    fn contradiction_subjects(data: &Value) -> HashSet<String> {
        let mut subjects = HashSet::new();
        if let Some(rows) = data["contradictions"].as_array() {
            for row in rows {
                for key in ["previous_name", "source", "target"] {
                    if let Some(name) = row[key].as_str()
                        && !name.trim().is_empty()
                    {
                        subjects.insert(name.to_ascii_lowercase());
                    }
                }
            }
        }
        subjects
    }

    /// Install a loaded listing: the rows, and — when they flatten to
    /// nothing — the empty state naming the vault they were read from.
    fn set_listing(
        &mut self,
        listing: &VaultListing,
        contradicted: &HashSet<String>,
        vault_path: &Path,
    ) {
        self.rows = Self::rows_from_listing(listing, contradicted);
        self.selected = 0;
        self.status = if self.rows.is_empty() {
            Some(format!(
                "no current beliefs in the vault at {} — beliefs arrive as the agent remembers them",
                vault_path.display()
            ))
        } else {
            None
        };
    }

    fn load(&mut self, app: &App) {
        let Some(ctx) = app.ctx.as_ref() else {
            self.rows.clear();
            self.selected = 0;
            self.status = Some(
                "no vault in this process — open a workspace to read what it believes".to_string(),
            );
            return;
        };
        match crate::vault::listing(ctx, 200) {
            Ok(listing) => {
                // Flagging is enrichment over the rows themselves: if the
                // contradictions read fails, the beliefs still list, unflagged.
                let contradicted = match crate::vault::contradictions(ctx, None) {
                    Ok(outcome) => Self::contradiction_subjects(&outcome.data),
                    Err(_) => HashSet::new(),
                };
                self.set_listing(&listing, &contradicted, &ctx.vault_path);
            }
            Err(error) => {
                self.rows.clear();
                self.selected = 0;
                self.status = Some(format!(
                    "could not read the vault at {}: {error:#}",
                    ctx.vault_path.display()
                ));
            }
        }
    }

    fn move_by(&mut self, delta: i64) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() as i64 - 1;
        self.selected = (self.selected as i64 + delta).clamp(0, last) as usize;
    }

    fn selected_row(&self) -> Option<&MemoryRow> {
        self.rows.get(self.selected)
    }

    /// Enter: the five-page chain for this belief's subject, as a draft.
    fn draft_evidence(&mut self) -> OverlayAction {
        let Some(row) = self.selected_row() else {
            return OverlayAction::None;
        };
        self.prompt = Some(format!("/evidence {}", row.subject));
        OverlayAction::Close
    }

    /// `f`: a retraction starts as the dry-run line, reason still to write.
    fn draft_forget(&mut self) -> OverlayAction {
        let Some(row) = self.selected_row() else {
            return OverlayAction::None;
        };
        self.prompt = Some(format!("/vault forget {} --reason ", row.subject));
        OverlayAction::Close
    }
}

impl Overlay for MemoryOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Memory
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

    fn take_prompt(&mut self) -> Option<String> {
        self.prompt.take()
    }

    fn handle_key(&mut self, key: KeyEvent, _app: &mut App) -> OverlayAction {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return OverlayAction::Close,
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-5),
            KeyCode::PageDown => self.move_by(5),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => {
                self.selected = self.rows.len().saturating_sub(1);
            }
            KeyCode::Enter => return self.draft_evidence(),
            KeyCode::Char('f') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                return self.draft_forget();
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        let t = tokens();
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        let title = if self.rows.is_empty() {
            " Memory ".to_string()
        } else {
            format!(
                " Memory · {} current belief(s) · newest first ",
                self.rows.len()
            )
        };
        frame.render_widget(
            Block::default()
                .borders(Borders::ALL)
                .border_type(ratatui::widgets::BorderType::Rounded)
                .border_style(Style::default().fg(t.border))
                .title(Span::styled(
                    title,
                    Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                )),
            area,
        );
        let inner = area.inner(ratatui::layout::Margin {
            vertical: 1,
            horizontal: 1,
        });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2), // status / source line
                Constraint::Min(0),    // belief rows
                Constraint::Length(1), // keys
            ])
            .split(inner);

        let flagged = self.rows.iter().filter(|row| row.contradicted).count();
        let status = self.status.clone().unwrap_or_else(|| {
            let flag_note = if flagged > 0 {
                format!(" · {flagged} flagged contradicted")
            } else {
                String::new()
            };
            format!(
                "current beliefs from the live vault listing · via is the belief kind{flag_note}"
            )
        });
        frame.render_widget(
            Paragraph::new(ellipsize(&status, chunks[0].width as usize * 2))
                .wrap(Wrap { trim: true })
                .style(Style::default().fg(t.muted)),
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
                let gutter = if index == self.selected { "> " } else { "  " };
                let text = ellipsize(&format!("{gutter}{}", row.text()), chunks[1].width as usize);
                let style = if index == self.selected {
                    Style::default()
                        .fg(t.accent)
                        .add_modifier(Modifier::REVERSED)
                } else if row.contradicted {
                    Style::default().fg(t.text).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(t.text)
                };
                Line::from(Span::styled(text, style))
            })
            .collect();
        let body = if lines.is_empty() {
            vec![Line::from(Span::styled(
                "  nothing believed yet — see the line above",
                Style::default().fg(t.muted),
            ))]
        } else {
            lines
        };
        frame.render_widget(Paragraph::new(body), chunks[1]);

        let keys = "up/down row · pgup/pgdn jump · enter evidence · f forget · esc close";
        frame.render_widget(
            Paragraph::new(ellipsize(keys, chunks[2].width as usize))
                .style(Style::default().fg(t.muted)),
            chunks[2],
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("up / down", "move between beliefs"),
            ("pgup / pgdn", "jump five beliefs"),
            ("home / end", "newest / oldest belief"),
            ("enter", "draft /evidence <subject> in the composer"),
            ("f", "draft /vault forget <name> --reason in the composer"),
            ("esc / q", "close"),
        ]
    }
}

#[cfg(test)]
mod tests;
