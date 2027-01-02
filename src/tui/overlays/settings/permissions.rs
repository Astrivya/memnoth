//! `/permissions` — what the chat agent may and may not do.
//!
//! This screen used to be fiction: eight invented tools (`vault_read`,
//! `shell_exec`, `network_request` — none of which exist), invented "last used
//! 2m ago" columns, and toggles that moved a widget and nothing else. It sat
//! exactly where a person goes to audit the agent's power, which made it the
//! most expensive lie in the product.
//!
//! It is now three facts and one write:
//!
//! * The rows are `provider::tool_descriptions()` — the tools the model is
//!   actually offered, with the sentences it actually reads.
//! * "asks first" is `provider::requires_approval`: a write is confirmed every
//!   time, and no setting here can make it silent.
//! * Denying a tool writes `[tools] denied = […]` to `config.toml`, and
//!   `Toolbox::call` refuses that tool on its next call — it re-reads the file,
//!   so this screen works mid-session instead of next launch.
//!
//! Nothing is claimed that the code does not do, and the footer says which
//! decision belongs to whom.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::context::AppContext;
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

/// Truncate and pad to `width`, so every state starts in the same column.
fn fit(text: &str, width: usize) -> String {
    let count = text.chars().count();
    let mut out: String = if count > width {
        let mut cut: String = text.chars().take(width.saturating_sub(1)).collect();
        cut.push('…');
        cut
    } else {
        text.to_string()
    };
    out.push_str(&" ".repeat(width.saturating_sub(out.chars().count())));
    out
}

/// One tool as this screen tells it.
#[derive(Debug, Clone)]
struct ToolRow {
    name: &'static str,
    description: &'static str,
    /// A write asks the person before it runs; no setting lifts that.
    asks_first: bool,
    /// The person denied it outright.
    denied: bool,
}

impl ToolRow {
    fn state(&self) -> &'static str {
        if self.denied {
            "denied"
        } else if self.asks_first {
            "asks first"
        } else {
            "allowed"
        }
    }
}

/// The screen.
#[derive(Debug)]
pub struct PermissionsOverlay {
    visible: bool,
    rows: Vec<ToolRow>,
    selected: usize,
    scroll: usize,
    /// Where the denial is written. Copied from the app on open.
    path: Option<PathBuf>,
    ctx: Option<AppContext>,
    /// What the last save did, in the same voice as the rest of the session.
    note: Option<String>,
}

impl PermissionsOverlay {
    pub fn new() -> Self {
        Self {
            visible: false,
            rows: Vec::new(),
            selected: 0,
            scroll: 0,
            path: None,
            ctx: None,
            note: None,
        }
    }

    /// Read the tool set and the denials that are in force right now.
    fn reload(&mut self) {
        let denied = self
            .ctx
            .as_ref()
            .map(AppContext::denied_tools)
            .unwrap_or_default();
        self.rows = crate::provider::tool_descriptions()
            .into_iter()
            .map(|(name, description)| ToolRow {
                name,
                description,
                asks_first: crate::provider::requires_approval(name),
                denied: denied.iter().any(|denied| denied == name),
            })
            .collect();
        self.clamp();
    }

    fn clamp(&mut self) {
        if self.rows.is_empty() {
            self.selected = 0;
            return;
        }
        self.selected = self.selected.min(self.rows.len() - 1);
    }

    fn move_by(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() as isize - 1;
        self.selected = (self.selected as isize + delta).clamp(0, last) as usize;
    }

    /// Deny or allow the selected tool, in the config file the gate reads.
    ///
    /// Both directions write; a toggle that only changed the row would be the
    /// bug this screen was rewritten to remove.
    fn toggle(&mut self, app: &mut App) {
        let Some(row) = self.rows.get(self.selected) else {
            return;
        };
        let name = row.name;
        let deny = !row.denied;

        let tools = app.config.tools.get_or_insert_with(Default::default);
        if deny {
            if !tools.denied.iter().any(|denied| denied == name) {
                tools.denied.push(name.to_string());
            }
        } else {
            tools.denied.retain(|denied| denied != name);
        }
        if tools.denied.is_empty() {
            // An empty list is the default; writing it out leaves a section
            // that says nothing and a diff on a file the user did not edit.
            app.config.tools = None;
        }

        let path = self.path.clone().unwrap_or_else(|| app.config_path.clone());
        self.note = Some(match app.config.save(&path) {
            Ok(()) => {
                // The overlay's own copy has to agree with the file it just
                // wrote, or the next `r` contradicts what is on screen. The row
                // is set here as well as reloaded, because `ctx` is how `reload`
                // reads the denials and a screen opened without one would show a
                // successful save and an unchanged row.
                if let Some(row) = self.rows.iter_mut().find(|row| row.name == name) {
                    row.denied = deny;
                }
                if let Some(ctx) = self.ctx.as_mut() {
                    ctx.config = app.config.clone();
                }
                if deny {
                    format!("{name} denied — saved to {}", path.display())
                } else {
                    format!("{name} allowed again — saved to {}", path.display())
                }
            }
            Err(error) => format!("could not save {}: {error:#}", path.display()),
        });
        // Only a context that holds the file can re-derive the list; with none,
        // `reload` would read "no denials" and undo the row just set.
        if self.ctx.is_some() {
            self.reload();
        }
    }

    /// The line under the list: what the selected decision means.
    fn detail_text(&self) -> String {
        let Some(row) = self.rows.get(self.selected) else {
            return String::new();
        };
        let meaning = if row.denied {
            "the agent is refused before it runs; the model is told why, and cannot lift it"
        } else if row.asks_first {
            "every call is shown to you first; a refusal is final and no setting makes it silent"
        } else {
            "the agent may call it without asking; it reads nothing it was not given"
        };
        format!("{} — {meaning}", row.name)
    }
}

impl Default for PermissionsOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl Overlay for PermissionsOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Permissions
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
        self.ctx = app.ctx.clone();
        self.path = Some(app.config_path.clone());
        self.note = None;
        self.reload();
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => OverlayAction::Close,
            KeyCode::Up | KeyCode::Char('k') if !ctrl => {
                self.move_by(-1);
                OverlayAction::None
            }
            KeyCode::Down | KeyCode::Char('j') if !ctrl => {
                self.move_by(1);
                OverlayAction::None
            }
            KeyCode::PageUp => {
                self.move_by(-8);
                OverlayAction::None
            }
            KeyCode::PageDown => {
                self.move_by(8);
                OverlayAction::None
            }
            KeyCode::Home => {
                self.selected = 0;
                OverlayAction::None
            }
            KeyCode::End => {
                self.selected = self.rows.len().saturating_sub(1);
                OverlayAction::None
            }
            // Space and enter do the same thing, and both are named in the
            // footer: a screen about permission should not hide its own action.
            KeyCode::Char(' ') | KeyCode::Enter => {
                self.toggle(app);
                OverlayAction::None
            }
            KeyCode::Char('d') if !ctrl => {
                if let Some(row) = self.rows.get(self.selected)
                    && !row.denied
                {
                    self.selected = self
                        .rows
                        .iter()
                        .position(|candidate| candidate.name == row.name)
                        .unwrap_or(self.selected);
                    self.toggle(app);
                }
                OverlayAction::None
            }
            KeyCode::Char('a') if !ctrl => {
                if let Some(row) = self.rows.get(self.selected)
                    && row.denied
                {
                    self.toggle(app);
                }
                OverlayAction::None
            }
            KeyCode::Char('r') if !ctrl => {
                // Re-read the file: another window (or a script) may have
                // changed it, and this screen must not show a stale decision.
                if let Some(ctx) = self.ctx.as_mut() {
                    ctx.config = crate::context::Config::load(&ctx.config_path)
                        .unwrap_or_else(|_| ctx.config.clone());
                }
                self.reload();
                self.note = Some("re-read the config".to_string());
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible || area.width < 40 || area.height < 10 {
            return;
        }
        let t = tokens();
        // A popover, like the palette: the transcript behind it is context, and
        // a decision is made in a window over it rather than in a page of its
        // own.
        // Grow to a readable minimum, then shrink to the window. `clamp` panics
        // when the window is smaller than the minimum.
        let width = ((area.width as u32 * 82 / 100) as u16)
            .max(46)
            .min(area.width);
        let height = ((area.height as u32 * 78 / 100) as u16)
            .max(12)
            .min(area.height);
        let x = area.x + (area.width.saturating_sub(width)) / 2;
        let y = area.y + (area.height.saturating_sub(height)) / 2;
        let popup = Rect::new(x, y, width, height);
        crate::tui::theme::clear_with(frame, popup, crate::tui::theme::tokens().surface);

        let block = Block::default()
            .title(" permissions — what the agent may call ")
            .title_style(Style::default().fg(t.accent).add_modifier(Modifier::BOLD))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.border));
        let inner = block.inner(popup);
        frame.render_widget(block, popup);
        if inner.height < 5 || inner.width < 12 {
            return;
        }

        let header_area = Rect::new(inner.x, inner.y, inner.width, 1);
        let detail_area = Rect::new(inner.x, inner.y + inner.height - 2, inner.width, 2);
        let body_area = Rect::new(
            inner.x,
            inner.y + 1,
            inner.width,
            inner.height.saturating_sub(3),
        );

        let denied = self.rows.iter().filter(|row| row.denied).count();
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!(" {} tools", self.rows.len()),
                    Style::default().fg(t.text),
                ),
                Span::styled(
                    if denied == 0 {
                        " · nothing denied".to_string()
                    } else {
                        format!(" · {denied} denied")
                    },
                    Style::default().fg(t.muted),
                ),
                Span::styled(
                    "  · writes always ask; this screen adds denials",
                    Style::default().fg(t.muted),
                ),
            ])),
            header_area,
        );

        if self.rows.is_empty() {
            frame.render_widget(
                Paragraph::new("no tools are registered — this build offers the agent nothing")
                    .wrap(Wrap { trim: true })
                    .alignment(Alignment::Left),
                body_area,
            );
        } else {
            // Two drawn lines per tool (name + state, then what it does), so the
            // scroll is kept in drawn lines and cannot drift against the rows.
            let pages = (body_area.height as usize).max(2);
            let first = self.selected * 2;
            if first < self.scroll {
                self.scroll = first;
            } else if first + 1 >= self.scroll + pages {
                self.scroll = (first + 2).saturating_sub(pages);
            }

            let name_width = self
                .rows
                .iter()
                .map(|row| row.name.chars().count())
                .max()
                .unwrap_or(8)
                .clamp(8, 22)
                .min((inner.width as usize).saturating_sub(18).max(8));
            let mut lines: Vec<Line<'static>> = Vec::new();
            for (index, row) in self.rows.iter().enumerate() {
                let selected = index == self.selected;
                let (glyph, state_style) = if row.denied {
                    ("✗ ", Style::default().fg(t.error))
                } else if row.asks_first {
                    ("? ", Style::default().fg(t.warning))
                } else {
                    ("✓ ", Style::default().fg(t.success))
                };
                let name_style = if selected {
                    Style::default().fg(t.text).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(t.text)
                };
                lines.push(Line::from(vec![
                    Span::styled(
                        if selected { "› " } else { "  " },
                        Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(glyph, state_style),
                    Span::styled(fit(row.name, name_width), name_style),
                    Span::styled(format!("  {}", row.state()), state_style),
                ]));
                lines.push(Line::from(Span::styled(
                    format!("    {}", row.description),
                    Style::default().fg(t.muted),
                )));
            }
            frame.render_widget(
                Paragraph::new(lines).scroll((self.scroll as u16, 0)),
                body_area,
            );
        }

        let detail = self.note.clone().unwrap_or_else(|| self.detail_text());
        let detail_style = if self.note.is_some() {
            Style::default().fg(t.warning)
        } else {
            Style::default().fg(t.muted)
        };
        frame.render_widget(
            Paragraph::new(detail)
                .wrap(Wrap { trim: true })
                .style(detail_style),
            detail_area,
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("↑/↓", "choose a tool"),
            ("space", "deny or allow it"),
            ("d / a", "deny / allow"),
            ("r", "re-read config.toml"),
            ("esc", "close"),
        ]
    }
}

#[cfg(test)]
mod tests;
