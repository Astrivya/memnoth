//! Command palette overlay: beautiful dropdown of all slash commands with fuzzy search.

use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph};

use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::{Tokens, tokens};
use memnoth_ui::palette::{Palette, PaletteConfig, PaletteItem, PaletteRow};

/// A command name is the row's keycap: raised surface, muted text, and the
/// accent role only on the active row. The command text is always printed, so
/// the legend survives NO_COLOR where every token resolves to Reset.
fn command_keycap(command: &str, active: bool, t: Tokens) -> Span<'static> {
    let fg = if active { t.accent } else { t.muted };
    Span::styled(
        format!(" {:<25} ", command),
        Style::default()
            .bg(t.surface)
            .fg(fg)
            .add_modifier(Modifier::BOLD),
    )
}

/// Row ink for the palette list. The selected row takes accent ink and BOLD,
/// never a background fill: ratatui stacks `highlight_style` on top of a row's
/// own style, so any `bg` here would paint the whole band. The leading
/// highlight marker plus BOLD are the selection cue, both of which survive
/// `NO_COLOR` where every token resolves to Reset.
fn row_style(selected: bool, t: Tokens) -> Style {
    if selected {
        Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.text)
    }
}

#[derive(Debug, Default)]
pub struct PaletteOverlay {
    visible: bool,
    palette: Palette,
    selected: usize,
    list_state: ListState,
    /// The list rect the last render drew, so a click can name its row.
    /// Empty until the first frame, like the areas the models overlay keeps.
    list_area: Rect,
}

impl PaletteOverlay {
    pub fn new() -> Self {
        let config = build_palette_config();
        let mut palette = Palette::with_config(config);
        palette.set_filter(String::new());
        Self {
            visible: false,
            palette,
            selected: 0,
            list_state: ListState::default(),
            list_area: Rect::default(),
        }
    }

    /// Put the selected command on the prompt line. `submit` is Enter's
    /// privilege only: Tab completes (`submit == false`) and never runs.
    /// The palette fills the line and lets the session submit it; it never
    /// runs a command itself, so the transcript shows the same line as if
    /// it had been typed. Only a command with a required argument stops at
    /// the prompt even on Enter; `/kg status` runs instead of looking stuck.
    fn complete_selected(&self, app: &mut App, submit: bool) {
        let chosen = {
            let items = self.palette.filtered_items();
            items
                .get(self.palette.selected_index())
                .map(|item| (item.command.clone(), needs_arguments(item)))
        };
        match chosen {
            Some((command, needs_more)) => {
                app.input = if command == "!cmd" {
                    "!".to_string()
                } else if command == "@file" {
                    "@".to_string()
                } else {
                    let line = insertable(&command);
                    if needs_more { format!("{line} ") } else { line }
                };
                app.cursor = app.input.chars().count();
                app.pending_submit =
                    submit && !needs_more && !matches!(app.input.as_str(), "!" | "@");
            }
            None => {
                // Nothing matched (Enter only; Tab stays open): the words
                // that were typed are the command, kept editable because a
                // spelling the palette could not resolve is exactly the one
                // a person wants to finish or fix.
                if submit {
                    let typed = self.palette.filter().trim().to_string();
                    app.input = format!("/{typed}");
                    app.cursor = app.input.chars().count();
                    app.pending_submit = false;
                }
            }
        }
    }
}

/// Every slash command, in one list.
///
/// The modal palette and the inline dropdown both read this: a command that
/// exists in one surface but not the other is a command people stop finding.
///
/// Rows registered in the command registry are merged in, so a command that
/// gains a `palette` line in `memnoth-command` appears in the session without
/// editing this file. The local rows below cover the session-only verbs that
/// have no CLI counterpart yet.
pub(crate) fn commands() -> Vec<PaletteItem> {
    super::command_rows::palette_items()
}

/// Whether a command needs an argument before it can run.
///
/// The usage string carries the answer: `<...>` is required, `[...]` is
/// optional. That keeps one source of truth for the palette, the inline
/// dropdown and the tests, instead of a second hand-maintained list that drifts.
pub(crate) fn needs_arguments(item: &PaletteItem) -> bool {
    item.command.contains('<') || item.description.contains('<')
}

/// The line a pick puts in the prompt.
///
/// The usage names the argument (`/vault recall <query>`), but typing that
/// placeholder would leave `<query>` in the line for the person to delete. The
/// verb goes in; the argument stays theirs to type.
pub(crate) fn insertable(command: &str) -> String {
    let end = command
        .find('<')
        .or_else(|| command.find('['))
        .unwrap_or(command.len());
    command[..end].trim_end().to_string()
}

fn build_palette_config() -> PaletteConfig {
    let items = commands();

    let rows = vec![PaletteRow {
        label: "Version".into(),
        value: env!("CARGO_PKG_VERSION").into(),
        note: "memnoth".into(),
    }];

    PaletteConfig {
        title: "memnoth".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        subtitle: "Command Palette - type to filter, Up/Down navigate, Enter to run, Esc to close"
            .into(),
        rows,
        items,
        footer_hint: "Type to filter  |  ↑↓ navigate  |  Enter run  |  Tab complete  |  Esc clears, then closes"
            .into(),
    }
}

impl Overlay for PaletteOverlay {
    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.palette.set_filter(String::new());
        self.selected = 0;
        self.list_state.select(Some(0));
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    /// The way back to the tour, in the palette, once the tour has been through.
    ///
    /// Before that, naming `/onboarding` would duplicate a screen that opens by
    /// itself on every launch; after it, this is the one place that says the
    /// tour can be seen again without knowing the command by heart.
    fn on_open(&mut self, app: &mut App) {
        // The reasoning display is a preference, not a verb with arguments, so
        // the palette is where it is found without knowing the word. The note
        // carries the mode it is on now, so the row answers "what is it set
        // to" before anyone cycles it.
        if !self
            .palette
            .config
            .rows
            .iter()
            .any(|row| row.label == "Thinking")
        {
            self.palette.config.rows.push(PaletteRow {
                label: "Thinking".into(),
                value: "/thinking".into(),
                note: format!("{} · cycle", app.thinking_view.as_str()),
            });
        }
        if app.config.onboarding.is_some()
            && !self
                .palette
                .config
                .rows
                .iter()
                .any(|row| row.label == "Tour")
        {
            self.palette.config.rows.push(PaletteRow {
                label: "Tour".into(),
                value: "/onboarding".into(),
                note: "replay".into(),
            });
        }
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }

        match key.code {
            // Esc ladder, like the slash dropdown: first press clears the
            // filter and keeps the list, second press closes.
            KeyCode::Esc => {
                if self.palette.filter().is_empty() {
                    OverlayAction::Close
                } else {
                    self.palette.set_filter(String::new());
                    self.list_state.select(Some(0));
                    OverlayAction::None
                }
            }
            KeyCode::Up => {
                self.palette.select_previous();
                self.list_state.select(Some(self.palette.selected_index()));
                OverlayAction::None
            }
            KeyCode::Down => {
                self.palette.select_next();
                self.list_state.select(Some(self.palette.selected_index()));
                OverlayAction::None
            }
            KeyCode::PageUp => {
                for _ in 0..10 {
                    self.palette.select_previous();
                }
                self.list_state.select(Some(self.palette.selected_index()));
                OverlayAction::None
            }
            KeyCode::PageDown => {
                for _ in 0..10 {
                    self.palette.select_next();
                }
                self.list_state.select(Some(self.palette.selected_index()));
                OverlayAction::None
            }
            // Home and End mean the ends of the list, not one row: a key that
            // moves one row is indistinguishable from the arrow it duplicates.
            KeyCode::Home => {
                self.palette.select_first();
                self.list_state.select(Some(self.palette.selected_index()));
                OverlayAction::None
            }
            KeyCode::End => {
                self.palette.select_last();
                self.list_state.select(Some(self.palette.selected_index()));
                OverlayAction::None
            }
            KeyCode::Enter => {
                self.complete_selected(app, true);
                OverlayAction::Close
            }
            // A control chord is a command, never text: ctrl-t inside the
            // palette used to append `t` to the filter, which looks like a
            // stuck key. Modified keys fall through to the session.
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .contains(crossterm::event::KeyModifiers::CONTROL)
                    && !key.modifiers.contains(crossterm::event::KeyModifiers::ALT) =>
            {
                let mut filter = self.palette.filter().to_string();
                filter.push(ch);
                self.palette.set_filter(filter);
                self.list_state.select(Some(0));
                OverlayAction::None
            }
            KeyCode::Backspace => {
                let mut filter = self.palette.filter().to_string();
                if !filter.is_empty() {
                    filter.pop();
                    self.palette.set_filter(filter);
                    self.list_state.select(Some(0));
                }
                OverlayAction::None
            }
            // Tab completes into the prompt, exactly like the slash dropdown:
            // the pick lands on the line to be read or extended, and closes
            // the palette without running anything.
            KeyCode::Tab => {
                let has_pick = self
                    .palette
                    .filtered_items()
                    .get(self.palette.selected_index())
                    .is_some();
                if has_pick {
                    self.complete_selected(app, false);
                    OverlayAction::Close
                } else {
                    OverlayAction::None
                }
            }
            KeyCode::Delete => {
                let mut filter = self.palette.filter().to_string();
                if !filter.is_empty() {
                    filter.pop();
                    self.palette.set_filter(filter);
                    self.list_state.select(Some(0));
                }
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    /// A pasted query is filter text, not a set of key presses: control
    /// characters are stripped and the selection restarts at the first
    /// match, exactly as typing the same words would leave it. The host
    /// offers the paste only to the top overlay, so nothing reaches the
    /// prompt behind it.
    fn handle_paste(&mut self, text: &str) -> bool {
        if !self.visible {
            return false;
        }
        let mut filter = self.palette.filter().to_string();
        filter.extend(text.chars().filter(|ch| !ch.is_control()));
        self.palette.set_filter(filter);
        self.list_state.select(Some(0));
        true
    }

    /// The wheel moves the selection three rows, like a flick; a click on
    /// a row selects it and a click on the selected row runs it, which is
    /// Enter's job done with the pointer. Rows are counted from the list
    /// the last frame drew (`list_area` plus the list state's scroll
    /// offset), so a click below the last row selects nothing.
    fn handle_mouse(&mut self, mouse: MouseEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                for _ in 0..3 {
                    self.palette.select_previous();
                }
                self.list_state.select(Some(self.palette.selected_index()));
                OverlayAction::None
            }
            MouseEventKind::ScrollDown => {
                for _ in 0..3 {
                    self.palette.select_next();
                }
                self.list_state.select(Some(self.palette.selected_index()));
                OverlayAction::None
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if !self
                    .list_area
                    .contains(Position::new(mouse.column, mouse.row))
                {
                    return OverlayAction::None;
                }
                let target = self.list_state.offset() + (mouse.row - self.list_area.y) as usize;
                if target >= self.palette.filtered_items().len() {
                    return OverlayAction::None;
                }
                if target == self.palette.selected_index() {
                    self.complete_selected(app, true);
                    OverlayAction::Close
                } else {
                    self.palette.select(target);
                    self.list_state.select(Some(self.palette.selected_index()));
                    OverlayAction::None
                }
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible {
            return;
        }
        let t = tokens();

        let items = self.palette.filtered_items();

        // Centered popup: 70% width, 60% height — but never shorter than
        // the fixed bands (title, rows, query, footer) plus a few item
        // rows, or the layout solver squeezes the footer away entirely.
        let width = ((area.width as f32 * 0.7) as u16).clamp(1, area.width.max(1));
        let wanted = (area.height as f32 * 0.6) as u16;
        let height = wanted
            .clamp(0, area.height)
            .max((area.height).min(14).min(area.height));
        let x = (area.width.saturating_sub(width)) / 2;
        let y = (area.height.saturating_sub(height)) / 2;
        let popup_area = Rect::new(x, y, width, height);

        // Clear background
        frame.render_widget(Clear, popup_area);

        let block = Block::default()
            .title(format!(
                " {} v{} ",
                self.palette.config.title, self.palette.config.version
            ))
            .title_style(Style::default().fg(t.text).add_modifier(Modifier::BOLD))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.border));

        let inner = block.inner(popup_area);
        frame.render_widget(block, popup_area);

        // Layout: title + rows + the filter being typed + items + footer.
        // The filter line is not optional: a list that changes while nothing
        // echoes the keystrokes reads as a list that changed on its own.
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // title + subtitle
                Constraint::Length(2), // metadata rows
                Constraint::Length(1), // the query
                Constraint::Min(2),    // items list (defensive: see height clamp)
                Constraint::Length(2), // footer
            ])
            .split(inner);

        // Title + subtitle
        let title_area = chunks[0];
        let title_block = Paragraph::new(vec![
            Line::from(Span::styled(
                self.palette.config.title.as_str(),
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                self.palette.config.subtitle.as_str(),
                Style::default().fg(t.muted),
            )),
        ]);
        frame.render_widget(title_block, title_area);

        // Metadata rows
        let rows_area = chunks[1];
        let rows_text = self
            .palette
            .config
            .rows
            .iter()
            .map(|r| {
                Line::from(vec![
                    Span::styled(&r.label, Style::default().fg(t.text)),
                    Span::raw(": "),
                    Span::raw(&r.value),
                    Span::raw("  "),
                    Span::styled(&r.note, Style::default().fg(t.muted)),
                ])
            })
            .collect::<Vec<_>>();
        let rows_para = Paragraph::new(rows_text);
        frame.render_widget(rows_para, rows_area);

        // The query, in the line it is typed on, with how many rows it matched.
        let filter = self.palette.filter();
        let count = if filter.is_empty() {
            format!("{} commands", items.len())
        } else {
            format!("{} of {}", items.len(), self.palette.total())
        };
        let filter_line = Line::from(vec![
            Span::styled(
                " > ",
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if filter.is_empty() {
                    "type to filter".to_string()
                } else {
                    filter.to_string()
                },
                if filter.is_empty() {
                    Style::default().fg(t.muted)
                } else {
                    Style::default().fg(t.text)
                },
            ),
            Span::styled(format!("   {count}"), Style::default().fg(t.muted)),
        ]);
        frame.render_widget(Paragraph::new(filter_line), chunks[2]);

        // Items list
        let list_area = chunks[3];
        self.list_area = list_area;
        // An empty filter is an answer, not a blank panel: the palette stays on
        // screen and says so, so a keystroke is never swallowed by an invisible
        // modal. The remedy line states what Enter actually does with no
        // match (`complete_selected` keeps `/{typed}` editable and does not
        // submit), so the screen cannot promise a run the code refuses.
        if items.is_empty() {
            let empty = Paragraph::new(vec![
                Line::from(Span::styled(
                    " no matching command",
                    Style::default().fg(t.warning),
                )),
                Line::from(Span::styled(
                    format!(
                        " \"{}\" · enter puts it in the prompt to fix",
                        self.palette.filter()
                    ),
                    Style::default().fg(t.muted),
                )),
            ]);
            frame.render_widget(empty, list_area);
        }
        let list_items: Vec<ListItem> = items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let is_selected = i == self.palette.selected_index();
                let style = row_style(is_selected, t);
                ListItem::new(Line::from(vec![
                    command_keycap(&item.command, is_selected, t),
                    Span::styled(item.description.as_str(), Style::default().fg(t.muted)),
                ]))
                .style(style)
            })
            .collect();

        let list = List::new(list_items)
            .highlight_style(Style::default().fg(t.accent).add_modifier(Modifier::BOLD))
            .highlight_symbol("› ");
        frame.render_stateful_widget(list, list_area, &mut self.list_state);

        // Footer hint
        let footer_area = chunks[4];
        let footer = Paragraph::new(Line::from(Span::styled(
            self.palette.config.footer_hint.as_str(),
            Style::default().fg(t.muted),
        )))
        .alignment(ratatui::layout::Alignment::Center);
        frame.render_widget(footer, footer_area);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("/palette", "Every command, filtered as you type"),
            ("type", "filter the list"),
            ("paste", "append to the filter"),
            ("↑↓", "move through commands"),
            ("PgUp/PgDn", "move ten at a time"),
            ("Home/End", "first or last command"),
            (
                "Enter",
                "run the selected command; with no match, put the typed text in the prompt to fix",
            ),
            (
                "Tab",
                "put the selected command in the prompt without running it",
            ),
            (
                "wheel / click",
                "scroll, pick a row, click the selected row to run it",
            ),
            ("esc", "clear the filter, then close"),
        ]
    }

    fn kind(&self) -> OverlayKind {
        OverlayKind::Palette
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn typing_into_the_palette_filters_instead_of_reaching_the_prompt() {
        let mut app = App::new("s", false);
        let mut palette = PaletteOverlay::new();
        palette.show();

        for ch in "vault".chars() {
            let action = palette.handle_key(key(KeyCode::Char(ch)), &mut app);
            assert!(matches!(action, OverlayAction::None));
        }

        assert_eq!(palette.palette.filter(), "vault");
        assert!(app.input.is_empty(), "the prompt must stay untouched");
        let items = palette.palette.filtered_items();
        assert!(!palette.palette.config.items.is_empty());
        assert!(!items.is_empty(), "the filter must narrow the list");
        assert!(
            items.len() < palette.palette.config.items.len(),
            "the list is narrowed, not just reordered"
        );
    }

    /// Esc ladder: the first press clears the filter and keeps the palette
    /// open; the second closes it.
    #[test]
    fn esc_clears_the_filter_before_it_closes() {
        let mut app = App::new("s", false);
        let mut palette = PaletteOverlay::new();
        palette.show();
        for ch in "vault".chars() {
            palette.handle_key(key(KeyCode::Char(ch)), &mut app);
        }
        let action = palette.handle_key(key(KeyCode::Esc), &mut app);
        assert!(
            matches!(action, OverlayAction::None),
            "first esc stays open"
        );
        assert!(palette.palette.filter().is_empty(), "filter cleared");
        assert!(!palette.palette.filtered_items().is_empty());
        let action = palette.handle_key(key(KeyCode::Esc), &mut app);
        assert!(matches!(action, OverlayAction::Close), "second esc closes");
    }

    /// Tab grammar, same as the slash dropdown: complete into the prompt and
    /// stop there — never run, and close the palette.
    #[test]
    fn tab_completes_into_the_prompt_without_running() {
        let mut app = App::new("s", false);
        let mut palette = PaletteOverlay::new();
        palette.show();
        for ch in "help".chars() {
            palette.handle_key(key(KeyCode::Char(ch)), &mut app);
        }
        let action = palette.handle_key(key(KeyCode::Tab), &mut app);
        assert!(matches!(action, OverlayAction::Close));
        assert_eq!(app.input, "/help");
        assert!(!app.pending_submit, "a completion key never runs");
    }

    #[test]
    fn a_subcommand_with_arguments_is_inserted_and_left_editable() {
        let mut app = App::new("s", false);
        let mut palette = PaletteOverlay::new();
        palette.show();
        for ch in "vault recall".chars() {
            palette.handle_key(key(KeyCode::Char(ch)), &mut app);
        }

        let action = palette.handle_key(key(KeyCode::Enter), &mut app);
        assert!(matches!(action, OverlayAction::Close));
        assert_eq!(app.input, "/vault recall ");
        assert!(!app.pending_submit, "an argument is still missing");
    }

    #[test]
    fn the_selected_command_without_arguments_runs_on_enter() {
        let mut app = App::new("s", false);
        let mut palette = PaletteOverlay::new();
        palette.show();
        for ch in "help".chars() {
            palette.handle_key(key(KeyCode::Char(ch)), &mut app);
        }

        palette.handle_key(key(KeyCode::Enter), &mut app);
        assert_eq!(app.input, "/help");
        assert!(app.pending_submit);
    }

    #[test]
    fn an_unmatched_query_is_kept_as_the_command_to_run() {
        let mut app = App::new("s", false);
        let mut palette = PaletteOverlay::new();
        palette.show();
        for ch in "zzz".chars() {
            palette.handle_key(key(KeyCode::Char(ch)), &mut app);
        }

        palette.handle_key(key(KeyCode::Enter), &mut app);
        assert_eq!(app.input, "/zzz");
        assert!(!app.pending_submit, "the text stays editable");
        assert!(palette.palette.filtered_items().is_empty());
    }

    /// The projection's dedupe key: first two words.
    fn command_key(command: &str) -> String {
        command
            .split_whitespace()
            .take(2)
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    }

    #[test]
    fn the_palette_offers_each_verb_once_and_every_row_runs() {
        let items = commands();
        let keys: Vec<String> = items
            .iter()
            .map(|item| command_key(&item.command))
            .collect();
        let unique: std::collections::HashSet<&String> = keys.iter().collect();
        assert_eq!(keys.len(), unique.len(), "the palette offers a verb twice");
        assert!(!items.is_empty(), "the palette is empty");

        for item in &items {
            assert!(
                !matches!(
                    crate::tui::app::parse_line(&item.command),
                    crate::tui::app::Parsed::Unknown(_)
                ),
                "{} is offered but cannot be parsed",
                item.command
            );
        }
    }

    #[test]
    fn a_required_argument_is_read_from_the_command_line() {
        let item = PaletteItem {
            command: "/vault asof [--at WHEN]".into(),
            description: "What was believed at an instant".into(),
        };
        assert!(!needs_arguments(&item), "brackets are optional");
        let required = PaletteItem {
            command: "/vault explain <name>".into(),
            description: "Everything known about an entity".into(),
        };
        assert!(needs_arguments(&required));
    }

    /// Command keycaps take surface/muted; only the active row's key takes
    /// accent. The command text is always printed, so it survives NO_COLOR.
    #[test]
    fn command_keycaps_use_surface_and_muted_with_accent_for_the_active_row() {
        let t = tokens();
        let idle = command_keycap("/help", false, t);
        assert!(idle.content.contains("/help"));
        assert_eq!(idle.style.bg, Some(t.surface));
        assert_eq!(idle.style.fg, Some(t.muted));

        let active = command_keycap("/help", true, t);
        assert!(active.content.contains("/help"));
        assert_eq!(active.style.bg, Some(t.surface));
        assert_eq!(active.style.fg, Some(t.accent));
    }

    /// The selected row is ink, not a fill: no `bg`, accent ink, BOLD. The
    /// leading `›` highlight marker is plain text, so the cue survives NO_COLOR.
    #[test]
    fn selected_rows_use_ink_only_and_no_background_fill() {
        let t = tokens();
        let selected = row_style(true, t);
        assert_eq!(selected.bg, None, "a selected row must not paint a fill");
        assert_eq!(selected.fg, Some(t.accent));
        assert!(selected.add_modifier.contains(Modifier::BOLD));

        let idle = row_style(false, t);
        assert_eq!(idle.bg, None);
        assert_eq!(idle.fg, Some(t.text));
    }

    /// The palette keeps no second list of verbs: its items are the one command
    /// projection shared with the help overlay and the inline dropdown.
    #[test]
    fn the_palette_uses_the_single_command_projection() {
        let overlay = PaletteOverlay::new();
        let projected = commands();
        assert_eq!(overlay.palette.config.items.len(), projected.len());
        for (item, row) in overlay.palette.config.items.iter().zip(projected.iter()) {
            assert_eq!(item.command, row.command);
        }
    }

    /// After the tour has been finished or skipped, the palette names the way
    /// back to it. Before that it stays out of the rows: the tour opens by
    /// itself, and a second door to the screen in front of you is noise.
    #[test]
    fn the_palette_names_the_way_back_to_the_tour_once_it_is_done() {
        let mut app = App::new("s", false);
        let mut palette = PaletteOverlay::new();
        palette.show();
        palette.on_open(&mut app);
        assert!(
            !palette
                .palette
                .config
                .rows
                .iter()
                .any(|row| row.value == "/onboarding"),
            "a first-run machine has no tour to replay yet"
        );

        app.config.onboarding = Some(crate::context::OnboardingRecord {
            version: 2,
            completed: vec!["trust".to_string()],
            skipped: Vec::new(),
        });
        let mut palette = PaletteOverlay::new();
        palette.show();
        palette.on_open(&mut app);
        let row = palette
            .palette
            .config
            .rows
            .iter()
            .find(|row| row.value == "/onboarding");
        assert!(row.is_some(), "the palette does not name the tour");
        assert_eq!(row.unwrap().label, "Tour");

        // Opening again does not stack a second row.
        palette.on_open(&mut app);
        assert_eq!(
            palette
                .palette
                .config
                .rows
                .iter()
                .filter(|row| row.value == "/onboarding")
                .count(),
            1
        );
    }

    /// Help's Overlays tab skips overlays whose `help_text()` is empty, so
    /// the palette must report its own keys or stay invisible there.
    #[test]
    fn the_palette_reports_its_keys_for_help() {
        let rows = PaletteOverlay::new().help_text();
        assert!(!rows.is_empty(), "help must list the palette");
        for key in ["Enter", "Tab", "esc"] {
            assert!(
                rows.iter().any(|(row_key, _)| *row_key == key),
                "help row for {key} is missing"
            );
        }
        let enter = rows
            .iter()
            .find(|(row_key, _)| *row_key == "Enter")
            .map(|(_, text)| *text)
            .unwrap();
        assert!(
            enter.contains("put the typed text in the prompt to fix"),
            "the Enter row must state the no-match behaviour: {enter}"
        );
    }

    /// The empty state must not promise a run: with no match, Enter leaves
    /// the typed text editable in the prompt (`pending_submit == false`).
    #[test]
    fn the_empty_state_says_enter_puts_the_text_in_the_prompt() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let app = App::new("s", false);
        let mut palette = PaletteOverlay::new();
        palette.show();
        palette.palette.set_filter("zzz".to_string());
        assert!(palette.palette.filtered_items().is_empty());

        let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("test terminal");
        terminal
            .draw(|frame| palette.render(frame, frame.area(), &app))
            .expect("draw must not fail");
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(
            text.contains("enter puts it in the prompt to fix"),
            "the empty state must state what Enter does:\n{text}"
        );
        assert!(
            !text.contains("enter runs it"),
            "the empty state must not promise a run:\n{text}"
        );
    }

    #[test]
    fn paste_appends_to_the_filter_without_touching_the_prompt() {
        let app = App::new("s", false);
        let mut palette = PaletteOverlay::new();
        // A paste offered while hidden is not the palette's to take.
        assert!(
            !palette.handle_paste("vault"),
            "a hidden palette takes nothing"
        );

        palette.show();
        assert!(
            palette.handle_paste("vault\r\n"),
            "the open palette takes the paste"
        );
        assert_eq!(
            palette.palette.filter(),
            "vault",
            "control chars are stripped"
        );
        assert!(app.input.is_empty(), "the prompt must stay untouched");
        assert!(!palette.palette.filtered_items().is_empty());
    }

    #[test]
    fn wheel_and_click_reach_the_list() {
        let mut app = App::new("s", false);
        let mut palette = PaletteOverlay::new();
        palette.show();
        // Pretend a frame was drawn at a known rect.
        palette.list_area = Rect::new(0, 0, 80, 10);

        let action = palette.handle_mouse(mouse(MouseEventKind::ScrollDown, 5, 5), &mut app);
        assert!(matches!(action, OverlayAction::None));
        assert_eq!(
            palette.palette.selected_index(),
            3,
            "the wheel moves three rows"
        );

        let action = palette.handle_mouse(
            mouse(MouseEventKind::Down(MouseButton::Left), 5, 1),
            &mut app,
        );
        assert!(matches!(action, OverlayAction::None));
        assert_eq!(
            palette.palette.selected_index(),
            1,
            "a click selects its row"
        );

        // A click below the last row selects nothing: with one item in the
        // list, row 5 of the drawn area has no row under it.
        palette.palette.set_items(vec![PaletteItem {
            command: "/help".to_string(),
            description: "show help".to_string(),
        }]);
        let action = palette.handle_mouse(
            mouse(MouseEventKind::Down(MouseButton::Left), 5, 5),
            &mut app,
        );
        assert!(matches!(action, OverlayAction::None));
        assert_eq!(palette.palette.selected_index(), 0);
        assert!(app.input.is_empty(), "a click below the list runs nothing");
    }

    /// A click on the row already selected is Enter with the pointer: the
    /// command lands in the prompt and runs, and the palette closes.
    #[test]
    fn clicking_the_selected_row_runs_it() {
        let mut app = App::new("s", false);
        let mut palette = PaletteOverlay::new();
        palette.show();
        palette.palette.set_filter("help".to_string());
        palette.list_area = Rect::new(0, 0, 80, 10);

        let action = palette.handle_mouse(
            mouse(MouseEventKind::Down(MouseButton::Left), 5, 0),
            &mut app,
        );
        assert!(matches!(action, OverlayAction::Close));
        assert_eq!(app.input, "/help");
        assert!(app.pending_submit);
    }
}
