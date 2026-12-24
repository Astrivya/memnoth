//! Theme picker overlay: every palette in one place, with live preview.
//!
//! Moving the cursor changes the process-wide palette immediately, so the whole
//! live UI follows the candidate before anything is committed. Nothing is
//! written to the config until Enter. Every way out that is not Enter restores
//! the palette that was active when the overlay opened.
//!
//! The row layout follows `docs/research/multi-theme-plan-2026-11-23.md`:
//!
//! ```text
//! ❯ ● Catppuccin Mocha   ██ ░░ ▓▓  Aa 123  · dark
//!   ● Dark (current)     ██ ░░ ▓▓  Aa 123  · dark
//! ```
//!
//! The `❯` selection glyph, the `●` current marker and the `(current)` word are
//! always printed, and carry BOLD, so selection and active theme survive
//! `NO_COLOR` where every token resolves to `Reset`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};

use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::{Palette, Tokens, init_palette, mode_signal, palette, tokens};

/// Selection and current-theme cues. Text, not color: they are the whole cue
/// when `NO_COLOR` strips every token to `Reset`.
const SELECTED: &str = "❯";
const CURRENT: &str = "●";

/// A colored block for one role. `color` is always a value read from a
/// semantic token set — this module never names a raw `Color` to style with.
/// Under `NO_COLOR` the block becomes a plain marker, so no cue is color-only.
fn swatch(color: Color, colored: bool) -> Span<'static> {
    if colored {
        Span::styled("██", Style::default().fg(color))
    } else {
        Span::raw("░░")
    }
}

/// Dark/light word for a palette, read from its own canvas token.
///
/// This inspects a semantic token value to *name* the mode; it does not pick a
/// colour to draw with. `Reset` is the no-colour palette, which is neither dark
/// nor light and says so.
fn mode_word(p: Palette) -> &'static str {
    match Tokens::for_palette(p).canvas {
        Color::Reset => "plain",
        Color::White => "light",
        Color::Black => "dark",
        Color::Rgb(r, g, b) => {
            // Rec. 709 luma on 0..255. The shortlist's canvases are far enough
            // apart that the threshold is not a judgement call.
            let luma = 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
            if luma >= 128.0 { "light" } else { "dark" }
        }
        _ => "dark",
    }
}

/// Popup geometry that leaves `reserved_bottom` rows free for the composer.
///
/// The desired height is still 70% of the full frame, but it is clamped to the
/// safe area and centred there, so the popup never reaches into the band it is
/// previewing.
fn popup_rect(area: Rect, reserved_bottom: u16) -> Rect {
    let safe_height = area.height.saturating_sub(reserved_bottom).max(1);
    let width = ((f32::from(area.width) * 0.8) as u16)
        .max(1)
        .min(area.width);
    let height = ((f32::from(area.height) * 0.7) as u16)
        .max(1)
        .min(safe_height)
        .min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (safe_height - height) / 2,
        width,
        height,
    )
}

/// Two-line live composer swatch rendered in the highlighted palette.
///
/// The first row uses the current mode/autonomy signal and the prompt accent
/// separately; the second shows the caution signal for Plan or raised autonomy.
/// Text stays the readable text token; colour is carried by the frame edges.
fn mode_preview_lines(app: &App, view: Tokens, colored: bool) -> Vec<Line<'static>> {
    let ink = if colored { view.text } else { Color::Reset };
    let accent = if colored { view.accent } else { Color::Reset };
    let warning = if colored { view.warning } else { Color::Reset };
    let muted = if colored { view.muted } else { Color::Reset };
    let signal = if colored {
        mode_signal(app.mode, app.autonomy, view)
    } else {
        Color::Reset
    };
    let label = if app.autonomy == crate::mode::Autonomy::Ask {
        app.mode.heading().to_string()
    } else {
        format!("{} · {}", app.mode.heading(), app.autonomy.as_str())
    };
    vec![
        Line::from(vec![
            Span::styled(" ╭─ ", Style::default().fg(signal)),
            Span::styled(label, Style::default().fg(ink).add_modifier(Modifier::BOLD)),
            Span::styled(" ─╮", Style::default().fg(signal)),
            Span::styled("  › prompt", Style::default().fg(accent)),
            Span::styled(
                "   mode border + interaction accent",
                Style::default().fg(muted),
            ),
        ]),
        Line::from(vec![
            Span::raw(" "),
            Span::styled("Plan / raised autonomy", Style::default().fg(muted)),
            Span::raw("  "),
            Span::styled("╭─ PLAN · accept-edits ─╮", Style::default().fg(warning)),
        ]),
    ]
}

#[derive(Debug)]
pub struct ThemePickerOverlay {
    visible: bool,
    palettes: Vec<Palette>,
    filtered: Vec<Palette>,
    /// Selection is tracked by id, not index: a filter that removes earlier
    /// rows must not silently move the highlight to a different theme.
    selected_id: &'static str,
    filter: String,
    filtering: bool,
    /// The palette in force when the picker opened. Preview changes the live
    /// palette; this is what `(current)` marks and what every cancel restores.
    original: Palette,
    /// Guards the one config write: preview never saves, Enter saves once.
    committed: bool,
    note: Option<String>,
    list_state: ListState,
}

impl Default for ThemePickerOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl ThemePickerOverlay {
    pub fn new() -> Self {
        Self::with_original(palette())
    }

    /// Build over a known original. `new` uses the live palette; tests use this
    /// so a parallel test's palette switch cannot change their starting point.
    fn with_original(original: Palette) -> Self {
        let palettes: Vec<Palette> = Palette::all().to_vec();
        let selected_id = palettes
            .iter()
            .find(|p| p.id() == original.id())
            .map_or_else(|| palettes.first().map_or("", |p| p.id()), |p| p.id());
        Self {
            visible: false,
            palettes,
            filtered: Vec::new(),
            selected_id,
            filter: String::new(),
            filtering: false,
            original,
            committed: false,
            note: None,
            list_state: ListState::default(),
        }
    }

    /// The one exit path for every dismiss: Esc, Ctrl-C, and an outside pop.
    /// Restores the exact palette that was active on open and drops the filter.
    fn cancel(&mut self) {
        init_palette(self.original);
        self.filter.clear();
        self.filtering = false;
    }

    /// Recompute the visible rows and keep the selected id if it survived.
    fn rebuild(&mut self) {
        let needle = self.filter.trim().to_ascii_lowercase();
        self.filtered = self
            .palettes
            .iter()
            .copied()
            .filter(|p| {
                needle.is_empty()
                    || p.label().to_ascii_lowercase().contains(&needle)
                    || p.id().to_ascii_lowercase().contains(&needle)
                    || mode_word(*p).contains(&needle)
            })
            .collect();
        if !self.filtered.iter().any(|p| p.id() == self.selected_id)
            && let Some(first) = self.filtered.first().copied()
        {
            self.selected_id = first.id();
        }
        self.sync_list_state();
    }

    fn sync_list_state(&mut self) {
        let index = self
            .filtered
            .iter()
            .position(|p| p.id() == self.selected_id);
        self.list_state.select(index);
    }

    fn selected(&self) -> Option<Palette> {
        self.filtered
            .iter()
            .copied()
            .find(|p| p.id() == self.selected_id)
    }

    /// Move the highlight and immediately preview the whole live UI.
    fn move_by(&mut self, forward: bool) {
        if self.filtered.is_empty() {
            return;
        }
        let index = self
            .filtered
            .iter()
            .position(|p| p.id() == self.selected_id)
            .unwrap_or(0);
        let next = if forward {
            (index + 1).min(self.filtered.len() - 1)
        } else {
            index.saturating_sub(1)
        };
        self.selected_id = self.filtered[next].id();
        self.sync_list_state();
        self.preview();
    }

    fn select_edge(&mut self, last: bool) {
        let edge = if last {
            self.filtered.last()
        } else {
            self.filtered.first()
        };
        if let Some(p) = edge.copied() {
            self.selected_id = p.id();
            self.sync_list_state();
            self.preview();
        }
    }

    fn preview(&mut self) {
        if let Some(p) = self.selected() {
            // `init_palette` is the palette switch every surface reads; preview
            // is deliberately the same call as commit, just without the save.
            init_palette(p);
        }
    }

    /// Commit the highlighted palette. This is the only place that writes the
    /// config, and `committed` keeps a second Enter from writing it twice.
    fn commit(&mut self, app: &mut App) -> OverlayAction {
        let Some(chosen) = self.selected() else {
            return OverlayAction::None;
        };
        // The shared `set_palette` seam: same switch as preview, now kept.
        init_palette(chosen);
        // Sync the app theme the frame-wide strip gates on: choosing NoColor
        // here must arm that strip, not rely on the startup theme still
        // saying so. Cancel paths restore the derived theme of the original.
        app.theme = chosen.theme();
        if !self.committed {
            self.committed = true;
            let id = chosen.id().to_string();
            let mut config = app.config.clone();
            config.ui.get_or_insert_with(Default::default).theme = Some(id.clone());
            if config.save(&app.config_path).is_ok() {
                app.config = config;
            } else {
                // Stay open with the failure in the footer. Closing here set
                // the note after the last render that could show it, so the
                // person believed an unsaved theme had persisted. A second
                // Enter acknowledges and closes session-only (the committed
                // guard above skips the save); Esc still cancels.
                self.note = Some(format!("{id} set for this session; config not saved"));
                return OverlayAction::None;
            }
        }
        OverlayAction::Close
    }

    /// Spans for one row, split out so tests can inspect the non-colour cues.
    fn row_spans(&self, p: Palette, t: Tokens, colored: bool) -> Vec<Span<'static>> {
        let selected = p.id() == self.selected_id;
        let is_current = p.id() == self.original.id();
        let candidate = Tokens::for_palette(p);
        let mut spans = Vec::with_capacity(10);

        // `❯` carries selection; `●` plus the `(current)` word carry active.
        // Both are always printed and both take BOLD, so neither depends on ink.
        let selected_style = Style::default().fg(t.accent).add_modifier(Modifier::BOLD);
        spans.push(Span::styled(
            if selected { SELECTED } else { " " },
            selected_style,
        ));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            if is_current { CURRENT } else { " " },
            if is_current {
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.muted)
            },
        ));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            p.label(),
            Style::default().fg(t.text).add_modifier(if selected {
                Modifier::BOLD
            } else {
                Modifier::empty()
            }),
        ));
        spans.push(Span::raw("   "));
        spans.push(swatch(candidate.canvas, colored));
        spans.push(swatch(candidate.text, colored));
        spans.push(swatch(candidate.accent, colored));
        spans.push(Span::raw("  "));
        spans.push(Span::styled(
            "Aa 123",
            if colored {
                Style::default().fg(candidate.text)
            } else {
                Style::default().fg(t.text)
            },
        ));
        spans.push(Span::styled(
            format!("  · {}  ", mode_word(p)),
            Style::default().fg(t.muted),
        ));
        if is_current {
            spans.push(Span::styled(
                "(current)",
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ));
        }
        spans
    }

    fn row(&self, p: Palette, t: Tokens, colored: bool) -> ListItem<'static> {
        ListItem::new(Line::from(self.row_spans(p, t, colored)))
    }
}

impl Overlay for ThemePickerOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::ThemePicker
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.filter.clear();
        self.filtering = false;
        self.committed = false;
        self.note = None;
        self.rebuild();
    }

    fn on_open(&mut self, app: &mut App) {
        // Snapshot before any preview. `present` calls this right after `show`,
        // before the first key can move the cursor.
        self.original = palette();
        // Re-derive the gated app theme from the snapshot, so a palette an
        // earlier cancel restored cannot leave the two disagreeing.
        app.theme = self.original.theme();
        if Palette::parse_id(self.original.id()).is_some() {
            self.selected_id = self.original.id();
        }
        self.rebuild();
    }

    fn hide(&mut self) {
        self.visible = false;
        // An outside pop (CloseAll, a replaced stack) is a dismiss too. Enter
        // has already set the chosen palette, so it must not be undone.
        if !self.committed {
            self.cancel();
        }
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        // A control chord is a command, never filter text.
        if ctrl && matches!(key.code, KeyCode::Char('c' | 'C')) {
            self.cancel();
            app.theme = self.original.theme();
            return OverlayAction::Close;
        }

        match key.code {
            KeyCode::Esc => {
                // Esc clears the filter first, then closes. Closing restores
                // the original palette through the same `cancel` as Ctrl-C.
                if self.filtering || !self.filter.is_empty() {
                    self.filter.clear();
                    self.filtering = false;
                    self.rebuild();
                    OverlayAction::None
                } else {
                    self.cancel();
                    app.theme = self.original.theme();
                    OverlayAction::Close
                }
            }
            KeyCode::Up => {
                self.move_by(false);
                OverlayAction::None
            }
            KeyCode::Down => {
                self.move_by(true);
                OverlayAction::None
            }
            KeyCode::PageUp => {
                for _ in 0..5 {
                    self.move_by(false);
                }
                OverlayAction::None
            }
            KeyCode::PageDown => {
                for _ in 0..5 {
                    self.move_by(true);
                }
                OverlayAction::None
            }
            KeyCode::Home => {
                self.select_edge(false);
                OverlayAction::None
            }
            KeyCode::End => {
                self.select_edge(true);
                OverlayAction::None
            }
            KeyCode::Enter => self.commit(app),
            KeyCode::Char('/') if !ctrl && !alt => {
                self.filtering = true;
                self.filter.clear();
                self.rebuild();
                OverlayAction::None
            }
            KeyCode::Backspace if self.filtering => {
                self.filter.pop();
                self.rebuild();
                OverlayAction::None
            }
            KeyCode::Char(ch) if self.filtering && !ctrl && !alt => {
                self.filter.push(ch);
                self.rebuild();
                OverlayAction::None
            }
            KeyCode::Char('k') if !ctrl && !alt => {
                self.move_by(false);
                OverlayAction::None
            }
            KeyCode::Char('j') if !ctrl && !alt => {
                self.move_by(true);
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        if !self.visible {
            return;
        }
        let t = tokens();
        let colored = t.colored();

        // Keep the composer band visible: the picker is previewing the mode
        // colours it changes, so covering the mode title made the preview
        // impossible to judge. The bottom band stays reserved and the popup is
        // centred in the space above it.
        let reserved = crate::tui::ui::footer_band_height(app, area.width, area.height);
        let popup = popup_rect(area, reserved);
        if popup.width == 0 || popup.height == 0 {
            return;
        }
        crate::tui::theme::clear_with(frame, popup, t.surface);

        let block = Block::default()
            .title(" Theme ")
            .title_style(Style::default().fg(t.text).add_modifier(Modifier::BOLD))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.border))
            .style(Style::default().bg(t.surface));
        let inner = block.inner(popup);
        frame.render_widget(block, popup);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(2),
                Constraint::Length(2),
            ])
            .split(inner);

        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Pick a palette — the whole UI previews as you move",
                Style::default().fg(t.muted),
            ))),
            chunks[0],
        );

        let count = if self.filter.is_empty() {
            format!("{} themes", self.filtered.len())
        } else {
            format!("{} of {}", self.filtered.len(), self.palettes.len())
        };
        let filter_line = Line::from(vec![
            Span::styled(
                " > ",
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if self.filter.is_empty() {
                    "press / to filter by name, id or mode".to_string()
                } else {
                    self.filter.clone()
                },
                if self.filter.is_empty() {
                    Style::default().fg(t.muted)
                } else {
                    Style::default().fg(t.text)
                },
            ),
            Span::styled(format!("   {count}"), Style::default().fg(t.muted)),
        ]);
        frame.render_widget(Paragraph::new(filter_line), chunks[1]);

        if self.filtered.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    " no theme matches — esc clears the filter",
                    Style::default().fg(t.warning),
                ))),
                chunks[2],
            );
        } else {
            let items: Vec<ListItem<'static>> = self
                .filtered
                .iter()
                .copied()
                .map(|p| self.row(p, t, colored))
                .collect();
            frame.render_stateful_widget(List::new(items), chunks[2], &mut self.list_state);
        }

        let preview_tokens = self.selected().map(Tokens::for_palette).unwrap_or(t);
        frame.render_widget(
            Paragraph::new(mode_preview_lines(app, preview_tokens, colored)),
            chunks[3],
        );

        let mut footer = vec![Line::from(Span::styled(
            " ↑↓ preview · / filter · ⏎ apply · esc cancel ",
            Style::default().fg(t.muted),
        ))];
        if let Some(note) = &self.note {
            footer.push(Line::from(Span::styled(
                format!(" {note} "),
                Style::default().fg(t.warning),
            )));
        }
        frame.render_widget(
            Paragraph::new(footer).alignment(Alignment::Center),
            chunks[4],
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("↑↓ / j k", "preview theme"),
            ("/", "filter themes"),
            ("⏎", "apply and save"),
            ("esc", "clear filter / cancel"),
        ]
    }
}

#[cfg(test)]
mod tests;
