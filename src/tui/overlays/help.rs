//! Help overlay: contextual keybinding reference and command documentation.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Tabs};

use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::{Tokens, tokens};
use memnoth_ui::keybindings::{KeyBinding, KeyBindingGroup, KeyBindingHelp, default_memnoth_help};

/// A keycap: the key name on a raised surface. The active row's key takes the
/// accent role; every other key uses muted. The key text is always printed, so
/// the legend survives `NO_COLOR` where every token resolves to Reset.
fn keycap(key: &str, active: bool, t: Tokens) -> Span<'static> {
    let fg = if active { t.accent } else { t.muted };
    Span::styled(
        format!("{}  ", key),
        Style::default()
            .bg(t.surface)
            .fg(fg)
            .add_modifier(Modifier::BOLD),
    )
}

/// The row style for a binding list: selected rows take accent ink and BOLD,
/// the rest take primary text. There is no background fill — ratatui stacks
/// `highlight_style` on top of a row's own style, so a `bg` here would paint
/// the whole band. Descriptions and group names override only the foreground
/// with muted, and the leading `›` marker plus BOLD carry the selection even
/// under NO_COLOR.
fn binding_style(selected: bool, t: Tokens) -> Style {
    if selected {
        Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.text)
    }
}

/// A `/help <command>` argument as a match needle: `/vault recall`, `vault
/// recall` and `VAULT RECALL` are the same ask.
fn normalize_command_query(query: &str) -> String {
    query.trim().trim_start_matches('/').trim().to_lowercase()
}

/// The exact text Ctrl+C puts on the clipboard for one binding row.
fn binding_copy_text(binding: &KeyBinding) -> String {
    let mut text = binding.key.clone();
    if !binding.action.is_empty() {
        text.push(' ');
        text.push_str(&binding.action);
    }
    if !binding.description.is_empty() {
        text.push_str(" — ");
        text.push_str(&binding.description);
    }
    text
}

#[derive(Debug, Default)]
pub struct HelpOverlay {
    visible: bool,
    tabs: Vec<HelpTab>,
    active_tab: usize,
    global_help: KeyBindingHelp,
    selected: usize,
    list_state: ListState,
    search_mode: bool,
    search_query: String,
    search_cursor: usize,
    filtered_bindings: Vec<(usize, usize, KeyBinding)>, // (group_idx, binding_idx, binding)
    /// A command to land on when the overlay next opens (`/help <command>`).
    /// `show` consumes it, so a later plain `/help` starts at the top again.
    pending_query: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelpTab {
    Global,
    Overlays,
    Commands,
    Shortcuts,
}

/// Every overlay kind, for the Overlays tab in `build_overlay_help`.
const OVERLAY_KINDS: &[OverlayKind] = &[
    OverlayKind::Activity,
    OverlayKind::Search,
    OverlayKind::Context,
    OverlayKind::Diff,
    OverlayKind::Rewind,
    OverlayKind::Sessions,
    OverlayKind::Models,
    OverlayKind::Mcps,
    OverlayKind::Permissions,
    OverlayKind::Questions,
    OverlayKind::Vault,
    OverlayKind::Memory,
    OverlayKind::Help,
    OverlayKind::Feedback,
    OverlayKind::Issue,
    OverlayKind::Onboarding,
    OverlayKind::Connect,
    OverlayKind::Teams,
    OverlayKind::Organization,
    OverlayKind::KeyCreate,
    OverlayKind::Invite,
    OverlayKind::Popover,
    OverlayKind::Deck,
    OverlayKind::Focus,
    OverlayKind::Trace,
    OverlayKind::Checkpoints,
    OverlayKind::Dreaming,
    OverlayKind::Inbox,
    OverlayKind::Mission,
    OverlayKind::Audit,
    OverlayKind::Goal,
    OverlayKind::Plan,
    OverlayKind::Evidence,
    OverlayKind::Dossier,
    OverlayKind::Transcript,
    OverlayKind::ThemePicker,
    OverlayKind::Stats,
    OverlayKind::ContextVerify,
    OverlayKind::ExitRamp,
];

/// The group name an overlay's help rows sit under.
fn overlay_label(kind: OverlayKind) -> &'static str {
    match kind {
        OverlayKind::Activity => "Work (Activity)",
        OverlayKind::Search => "Search Overlay",
        OverlayKind::Context => "Context Overlay",
        OverlayKind::Diff => "Diff Overlay",
        OverlayKind::Rewind => "Rewind Overlay",
        OverlayKind::Sessions => "Sessions",
        OverlayKind::Models => "Model Overlay",
        OverlayKind::Mcps => "MCPs",
        OverlayKind::Permissions => "Permissions Overlay",
        OverlayKind::Questions => "Questions",
        OverlayKind::Vault => "Vault Browser",
        OverlayKind::Memory => "Memory",
        OverlayKind::Help => "Help",
        OverlayKind::Feedback => "Feedback",
        OverlayKind::Issue => "Issue",
        OverlayKind::Onboarding => "Onboarding Tour",
        OverlayKind::Connect => "Connect",
        OverlayKind::Teams => "Teams",
        OverlayKind::Organization => "Organization",
        OverlayKind::KeyCreate => "New API Key",
        OverlayKind::Invite => "Invite",
        OverlayKind::Popover => "List Window",
        OverlayKind::Deck => "Agent Deck",
        OverlayKind::Focus => "Agent Focus",
        OverlayKind::Trace => "Agent Trace",
        OverlayKind::Checkpoints => "Checkpoints",
        OverlayKind::Dreaming => "Review · Drafts",
        OverlayKind::Inbox => "Review",
        OverlayKind::Mission => "Mission Board",
        OverlayKind::Audit => "Audit Trail",
        OverlayKind::Goal => "Goal",
        OverlayKind::Plan => "Plan",
        OverlayKind::Evidence => "Evidence",
        OverlayKind::Dossier => "Case File",
        OverlayKind::Transcript => "Transcript",
        OverlayKind::ThemePicker => "Theme Picker",
        OverlayKind::Stats => "Stats",
        OverlayKind::ContextVerify => "Context Verify",
        OverlayKind::ExitRamp => "Exit Ramp",
    }
}

impl HelpOverlay {
    pub fn new() -> Self {
        let mut state = ListState::default();
        state.select(Some(0));
        Self {
            tabs: vec![
                HelpTab::Global,
                HelpTab::Overlays,
                HelpTab::Commands,
                HelpTab::Shortcuts,
            ],
            list_state: state,
            global_help: default_memnoth_help(),
            ..Default::default()
        }
    }

    /// An overlay that lands on the command `query` names when it opens.
    ///
    /// This is the constructor a deep-link caller hands to
    /// `crate::tui::overlays::present`: `present` calls `show`, and `show`
    /// consumes the query.
    pub fn new_with_query(query: impl Into<String>) -> Self {
        Self {
            pending_query: Some(query.into()),
            ..Self::new()
        }
    }

    /// Show the overlay with `query` pre-selected on the Commands tab.
    pub fn show_with_query(&mut self, query: &str) {
        self.pending_query = Some(query.to_string());
        self.open();
    }

    /// Opening the overlay: plain `/help` at the top, or at the pending
    /// query's row when a caller supplied one.
    fn open(&mut self) {
        self.visible = true;
        self.active_tab = 0;
        self.selected = 0;
        self.list_state.select(Some(0));
        self.search_mode = false;
        self.search_query.clear();
        self.search_cursor = 0;
        if let Some(query) = self.pending_query.take() {
            self.preselect_command(&query);
        }
    }

    /// Put the selection on the first Commands row matching `query`.
    ///
    /// The match is the `/commands` one — a case-insensitive `contains` on
    /// the command line — with one fallback: the row's key, action and
    /// description together, which is what this overlay's own search scans.
    /// A query nothing matches still opens the Commands tab at its first
    /// row, so the argument is never silently discarded. An empty query is
    /// a plain `/help`.
    fn preselect_command(&mut self, query: &str) {
        let needle = normalize_command_query(query);
        if needle.is_empty() {
            return;
        }
        if let Some(index) = self.tabs.iter().position(|tab| *tab == HelpTab::Commands) {
            self.active_tab = index;
        }
        self.selected = Self::command_match_index(&needle).unwrap_or(0);
        self.list_state.select(Some(self.selected));
    }

    /// Index into the flattened Commands bindings for `needle`, if any row
    /// matches. `needle` must already be normalized.
    fn command_match_index(needle: &str) -> Option<usize> {
        let help = Self::build_command_help();
        let bindings: Vec<&KeyBinding> = help
            .groups
            .iter()
            .flat_map(|group| group.bindings.iter())
            .collect();
        bindings
            .iter()
            .position(|binding| normalize_command_query(&binding.key).contains(needle))
            .or_else(|| {
                bindings.iter().position(|binding| {
                    format!("{} {} {}", binding.key, binding.action, binding.description)
                        .to_lowercase()
                        .contains(needle)
                })
            })
    }

    /// Every binding row on the current tab, flattened in draw order.
    fn tab_bindings(&self) -> Vec<KeyBinding> {
        match self.tab() {
            HelpTab::Global => self
                .global_help
                .groups
                .iter()
                .flat_map(|group| group.bindings.iter().cloned())
                .collect(),
            HelpTab::Overlays => Self::build_overlay_help()
                .groups
                .into_iter()
                .flat_map(|group| group.bindings)
                .collect(),
            HelpTab::Commands => Self::build_command_help()
                .groups
                .into_iter()
                .flat_map(|group| group.bindings)
                .collect(),
            HelpTab::Shortcuts => Self::build_shortcut_help()
                .groups
                .into_iter()
                .flat_map(|group| group.bindings)
                .collect(),
        }
    }

    /// The row the selection is on, in search results while searching.
    fn selected_binding(&self) -> Option<KeyBinding> {
        if self.search_mode && !self.search_query.is_empty() {
            return self
                .filtered_bindings
                .get(self.selected)
                .map(|(_, _, binding)| binding.clone());
        }
        self.tab_bindings().into_iter().nth(self.selected)
    }

    /// Ctrl+C: copy the selected row for real, and say only what happened.
    fn copy_selected(&mut self, app: &mut App) {
        let Some(binding) = self.selected_binding() else {
            app.push(
                crate::tui::app::EntryRole::Info,
                "Nothing to copy — no binding is selected",
            );
            return;
        };
        let text = binding_copy_text(&binding);
        match crate::auth::copy_to_clipboard(&text) {
            Ok(()) => app.push(
                crate::tui::app::EntryRole::Info,
                format!("Copied binding to the clipboard: {text}"),
            ),
            Err(error) => app.push(
                crate::tui::app::EntryRole::Error,
                format!("Clipboard unavailable: {error}"),
            ),
        }
    }

    fn build_overlay_help() -> KeyBindingHelp {
        // Built from each overlay's own `help_text()` — the same rows the
        // overlay itself reports — so this tab cannot drift from the keys
        // the screens actually answer. The old hand-written table promised
        // keys (search pin/copy) the overlays had already removed.
        let mut help = KeyBindingHelp::new();
        for kind in OVERLAY_KINDS {
            let rows = crate::tui::overlays::create_overlay(*kind).help_text();
            if rows.is_empty() {
                continue;
            }
            let mut group = KeyBindingGroup::new(overlay_label(*kind));
            for (key, description) in rows {
                // `help_text` pairs a key with its sentence; the binding
                // row renders key + action + description, so the action is
                // left empty and the sentence carries the row whole.
                group.add_binding(KeyBinding::new(key, "", description));
            }
            help.add_group(group);
        }
        help
    }

    fn build_command_help() -> KeyBindingHelp {
        // One projection: the same rows the palette and the dropdown draw.
        // Help keeps no second table of command names.
        let mut help = KeyBindingHelp::new();
        let mut group = KeyBindingGroup::new("Slash Commands");
        for row in crate::tui::overlays::command_rows::rows() {
            let chip = row.chip();
            group.add_binding(KeyBinding::new(row.command, chip, row.description));
        }
        help.add_group(group);
        help
    }

    fn build_shortcut_help() -> KeyBindingHelp {
        let mut help = KeyBindingHelp::new();

        let mut global = KeyBindingGroup::new("Global Keys");
        global.add_binding(KeyBinding::new(
            "Ctrl+C",
            "Copy / cancel",
            "Copy selected draft; otherwise clear, cancel or quit",
        ));
        global.add_binding(KeyBinding::new("Ctrl+D", "Quit", "Exit the session"));
        global.add_binding(KeyBinding::new("Ctrl+L", "Clear", "Clear the transcript"));
        global.add_binding(KeyBinding::new(
            "Alt+A",
            "Agent Deck",
            "Inspect delegated runs and requests",
        ));
        global.add_binding(KeyBinding::new(
            "Alt+T",
            "Run trace",
            "Inspect tool-call and agent activity",
        ));
        global.add_binding(KeyBinding::new(
            "↑/↓",
            "History",
            "Navigate command history",
        ));
        global.add_binding(KeyBinding::new(
            "/",
            "Commands",
            "Type a slash to list commands under the prompt",
        ));
        global.add_binding(KeyBinding::new(
            "Ctrl+K",
            "Commands",
            "Open the command dropdown, like typing /",
        ));
        global.add_binding(KeyBinding::new(
            "PgUp/PgDn",
            "Scroll",
            "Scroll transcript by page",
        ));
        global.add_binding(KeyBinding::new("End", "Bottom", "Jump to newest output"));
        global.add_binding(KeyBinding::new("←/→", "Edit", "Move cursor in input line"));
        global.add_binding(KeyBinding::new(
            "Home/Ctrl+A",
            "Line start",
            "Move to start of input",
        ));
        global.add_binding(KeyBinding::new(
            "End/Ctrl+E",
            "Line end",
            "Move to end of input",
        ));
        global.add_binding(KeyBinding::new(
            "Esc",
            "Clear input",
            "Clear the input line",
        ));
        help.add_group(global);

        let mut composer = KeyBindingGroup::new("Composer Editing");
        composer.add_binding(KeyBinding::new(
            "Shift+←/→/↑/↓",
            "Select",
            "Extend selection by character or line",
        ));
        composer.add_binding(KeyBinding::new(
            "Ctrl+Shift+←/→",
            "Select word",
            "Extend selection by word",
        ));
        composer.add_binding(KeyBinding::new(
            "Shift+Home/End",
            "Select line",
            "Select to line start or end",
        ));
        composer.add_binding(KeyBinding::new(
            "Ctrl+Shift+A",
            "Select all",
            "Select the whole draft",
        ));
        composer.add_binding(KeyBinding::new(
            "Ctrl+C / Ctrl+Shift+C",
            "Copy selection",
            "Copy selected draft; Ctrl+C without one clears or cancels",
        ));
        composer.add_binding(KeyBinding::new(
            "Ctrl+X",
            "Cut selection",
            "Cut selected draft, else remove last attachment",
        ));
        composer.add_binding(KeyBinding::new(
            "Ctrl+Shift+V",
            "Paste text",
            "Paste clipboard text; Ctrl+V also accepts images",
        ));
        composer.add_binding(KeyBinding::new(
            "Ctrl+Backspace/Ctrl+W",
            "Delete word",
            "Delete the word before the cursor",
        ));
        composer.add_binding(KeyBinding::new(
            "Ctrl+U/Ctrl+Shift+K",
            "Kill line",
            "Delete to line start or end",
        ));
        composer.add_binding(KeyBinding::new(
            "Ctrl+Z / Ctrl+Y",
            "Undo / redo",
            "Step through edits (Ctrl+Shift+Z also redoes)",
        ));
        composer.add_binding(KeyBinding::new(
            "Ctrl+←/→",
            "Word move",
            "Move the cursor by word",
        ));

        let mut chat = KeyBindingGroup::new("Chat Controls");
        // Two axes, two keys: what the turn is for, and how much it may do
        // unasked. Naming them separately is the whole point of the split.
        // One famous key for every mode. Nothing else has to be learned to
        // reach all five, and trust is learned where it matters.
        chat.add_binding(KeyBinding::new(
            "Shift+Tab",
            "Mode",
            "Cycle Ask / Plan / Build / Debug / Review",
        ));
        chat.add_binding(KeyBinding::new(
            "Ctrl+.",
            "Autonomy",
            "Cycle ask / accept-edits / auto",
        ));
        chat.add_binding(KeyBinding::new(
            "Alt+M",
            "Model / effort",
            "Ctrl+M also works; ←/→ cycles effort in the model browser",
        ));
        chat.add_binding(KeyBinding::new(
            "Shift+Enter",
            "New line",
            "Add a line to the composer",
        ));
        help.add_group(chat);

        let mut overlay_nav = KeyBindingGroup::new("Overlay Navigation");
        overlay_nav.add_binding(KeyBinding::new("Esc", "Close", "Close current overlay"));
        overlay_nav.add_binding(KeyBinding::new("Tab", "Next", "Next overlay / next tab"));
        overlay_nav.add_binding(KeyBinding::new("Shift+Tab", "Prev", "Previous tab"));
        overlay_nav.add_binding(KeyBinding::new(
            "Enter",
            "Action",
            "Primary action (varies by overlay)",
        ));
        overlay_nav.add_binding(KeyBinding::new("?", "Help", "Show overlay-specific help"));
        help.add_group(overlay_nav);
        help.add_group(composer);

        help
    }

    /// The tab the cursor is on. `active_tab` stays an index because `Tabs`
    /// takes one; this is where that index becomes a variant.
    fn tab(&self) -> HelpTab {
        self.tabs
            .get(self.active_tab)
            .copied()
            .unwrap_or(HelpTab::Global)
    }

    fn update_filtered(&mut self) {
        self.filtered_bindings.clear();
        if self.search_query.is_empty() {
            return;
        }
        let query = self.search_query.to_lowercase();

        // Search global help
        for (gi, group) in self.global_help.groups.iter().enumerate() {
            for (bi, binding) in group.bindings.iter().enumerate() {
                let text = format!("{} {} {}", binding.key, binding.action, binding.description)
                    .to_lowercase();
                if text.contains(&query) {
                    self.filtered_bindings.push((gi, bi, binding.clone()));
                }
            }
        }

        // Search overlay help
        let overlay_help = Self::build_overlay_help();
        for (gi, group) in overlay_help.groups.iter().enumerate() {
            for (bi, binding) in group.bindings.iter().enumerate() {
                let text = format!("{} {} {}", binding.key, binding.action, binding.description)
                    .to_lowercase();
                if text.contains(&query) {
                    self.filtered_bindings.push((gi + 100, bi, binding.clone()));
                }
            }
        }

        // Search command help
        let command_help = Self::build_command_help();
        for (gi, group) in command_help.groups.iter().enumerate() {
            for (bi, binding) in group.bindings.iter().enumerate() {
                let text = format!("{} {} {}", binding.key, binding.action, binding.description)
                    .to_lowercase();
                if text.contains(&query) {
                    self.filtered_bindings.push((gi + 200, bi, binding.clone()));
                }
            }
        }

        // Search shortcut help
        let shortcut_help = Self::build_shortcut_help();
        for (gi, group) in shortcut_help.groups.iter().enumerate() {
            for (bi, binding) in group.bindings.iter().enumerate() {
                let text = format!("{} {} {}", binding.key, binding.action, binding.description)
                    .to_lowercase();
                if text.contains(&query) {
                    self.filtered_bindings.push((gi + 300, bi, binding.clone()));
                }
            }
        }

        self.list_state
            .select(if self.filtered_bindings.is_empty() {
                None
            } else {
                Some(0)
            });
        self.selected = 0;
    }

    fn render_global_help(&mut self, frame: &mut Frame, area: Rect) {
        let t = tokens();
        let mut all_bindings = Vec::new();
        for group in &self.global_help.groups {
            for binding in &group.bindings {
                all_bindings.push((group.name.clone(), binding.clone()));
            }
        }

        let items: Vec<ListItem> = all_bindings
            .iter()
            .enumerate()
            .map(|(i, (group_name, binding))| {
                let selected = i == self.selected;
                let style = binding_style(selected, t);

                let key = keycap(&binding.key, selected, t);
                let action = Span::styled(binding.action.clone(), style);
                let description =
                    Span::styled(format!("  — {}", binding.description), style.fg(t.muted));
                let group = Span::styled(format!("  [{}]", group_name), style.fg(t.muted));
                // One row per binding only when the terminal can show the
                // description whole. A `List` clips, so at 80 columns the tail of
                // every long binding used to vanish mid-word; the second line
                // keeps the words and costs one row.
                let width = binding.key.chars().count()
                    + 2
                    + binding.action.chars().count()
                    + 2
                    + binding.description.chars().count()
                    + 3
                    + group_name.chars().count()
                    + 2;
                // The block's borders and padding eat two columns, so a line
                // that fits the outer rect still clips inside it.
                let usable = area.width.saturating_sub(2) as usize;
                // Four columns of slack: a row that recomputes to exactly the
                // usable width still loses its last glyph to the border.
                let lines = if width.saturating_add(4) > usable {
                    vec![
                        Line::from(vec![key, action]),
                        Line::from(vec![
                            Span::styled("    ", Style::default()),
                            description,
                            group,
                        ]),
                    ]
                } else {
                    vec![Line::from(vec![key, action, description, group])]
                };
                ListItem::new(lines).style(style)
            })
            .collect();

        let list = List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Global Keybindings "),
            )
            .highlight_style(Style::default().fg(t.accent).add_modifier(Modifier::BOLD))
            .highlight_symbol("› ");
        frame.render_stateful_widget(list, area, &mut self.list_state);
    }

    fn render_overlay_help(&mut self, frame: &mut Frame, area: Rect) {
        let overlay_help = Self::build_overlay_help();
        let t = tokens();
        let mut all_bindings = Vec::new();
        for group in &overlay_help.groups {
            for binding in &group.bindings {
                all_bindings.push((group.name.clone(), binding.clone()));
            }
        }

        let items: Vec<ListItem> = all_bindings
            .iter()
            .enumerate()
            .map(|(i, (group_name, binding))| {
                let selected = i == self.selected;
                let style = binding_style(selected, t);

                let key = keycap(&binding.key, selected, t);
                let action = Span::styled(binding.action.clone(), style);
                let description =
                    Span::styled(format!("  — {}", binding.description), style.fg(t.muted));
                let group = Span::styled(format!("  [{}]", group_name), style.fg(t.muted));
                // One row per binding only when the terminal can show the
                // description whole. A `List` clips, so at 80 columns the tail of
                // every long binding used to vanish mid-word; the second line
                // keeps the words and costs one row.
                let width = binding.key.chars().count()
                    + 2
                    + binding.action.chars().count()
                    + 2
                    + binding.description.chars().count()
                    + 3
                    + group_name.chars().count()
                    + 2;
                let lines = if width > area.width as usize {
                    vec![
                        Line::from(vec![key, action]),
                        Line::from(vec![
                            Span::styled("    ", Style::default()),
                            description,
                            group,
                        ]),
                    ]
                } else {
                    vec![Line::from(vec![key, action, description, group])]
                };
                ListItem::new(lines).style(style)
            })
            .collect();

        let list = List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Overlay Keybindings "),
            )
            .highlight_style(Style::default().fg(t.accent).add_modifier(Modifier::BOLD))
            .highlight_symbol("› ");
        frame.render_stateful_widget(list, area, &mut self.list_state);
    }

    fn render_command_help(&mut self, frame: &mut Frame, area: Rect) {
        let command_help = Self::build_command_help();
        let t = tokens();
        let mut all_bindings = Vec::new();
        for group in &command_help.groups {
            for binding in &group.bindings {
                all_bindings.push((group.name.clone(), binding.clone()));
            }
        }

        let items: Vec<ListItem> = all_bindings
            .iter()
            .enumerate()
            .map(|(i, (group_name, binding))| {
                let selected = i == self.selected;
                let style = binding_style(selected, t);

                let key = keycap(&binding.key, selected, t);
                let action = Span::styled(binding.action.clone(), style);
                let description =
                    Span::styled(format!("  — {}", binding.description), style.fg(t.muted));
                let group = Span::styled(format!("  [{}]", group_name), style.fg(t.muted));
                // One row per binding only when the terminal can show the
                // description whole. A `List` clips, so at 80 columns the tail of
                // every long binding used to vanish mid-word; the second line
                // keeps the words and costs one row.
                let width = binding.key.chars().count()
                    + 2
                    + binding.action.chars().count()
                    + 2
                    + binding.description.chars().count()
                    + 3
                    + group_name.chars().count()
                    + 2;
                let lines = if width > area.width as usize {
                    vec![
                        Line::from(vec![key, action]),
                        Line::from(vec![
                            Span::styled("    ", Style::default()),
                            description,
                            group,
                        ]),
                    ]
                } else {
                    vec![Line::from(vec![key, action, description, group])]
                };
                ListItem::new(lines).style(style)
            })
            .collect();

        let list = List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Slash Commands "),
            )
            .highlight_style(Style::default().fg(t.accent).add_modifier(Modifier::BOLD))
            .highlight_symbol("› ");
        frame.render_stateful_widget(list, area, &mut self.list_state);
    }

    fn render_shortcut_help(&mut self, frame: &mut Frame, area: Rect) {
        let shortcut_help = Self::build_shortcut_help();
        let t = tokens();
        let mut all_bindings = Vec::new();
        for group in &shortcut_help.groups {
            for binding in &group.bindings {
                all_bindings.push((group.name.clone(), binding.clone()));
            }
        }

        let items: Vec<ListItem> = all_bindings
            .iter()
            .enumerate()
            .map(|(i, (group_name, binding))| {
                let selected = i == self.selected;
                let style = binding_style(selected, t);

                let key = keycap(&binding.key, selected, t);
                let action = Span::styled(binding.action.clone(), style);
                let description =
                    Span::styled(format!("  — {}", binding.description), style.fg(t.muted));
                let group = Span::styled(format!("  [{}]", group_name), style.fg(t.muted));
                // One row per binding only when the terminal can show the
                // description whole. A `List` clips, so at 80 columns the tail of
                // every long binding used to vanish mid-word; the second line
                // keeps the words and costs one row.
                let width = binding.key.chars().count()
                    + 2
                    + binding.action.chars().count()
                    + 2
                    + binding.description.chars().count()
                    + 3
                    + group_name.chars().count()
                    + 2;
                let lines = if width > area.width as usize {
                    vec![
                        Line::from(vec![key, action]),
                        Line::from(vec![
                            Span::styled("    ", Style::default()),
                            description,
                            group,
                        ]),
                    ]
                } else {
                    vec![Line::from(vec![key, action, description, group])]
                };
                ListItem::new(lines).style(style)
            })
            .collect();

        let list = List::new(items)
            .block(Block::default().borders(Borders::ALL).title(" Shortcuts "))
            .highlight_style(Style::default().fg(t.accent).add_modifier(Modifier::BOLD))
            .highlight_symbol("› ");
        frame.render_stateful_widget(list, area, &mut self.list_state);
    }

    fn render_search_results(&mut self, frame: &mut Frame, area: Rect) {
        let t = tokens();
        if self.filtered_bindings.is_empty() {
            let empty = Paragraph::new("No matches found")
                .style(Style::default().fg(t.muted))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(" Search Results "),
                );
            frame.render_widget(empty, area);
            return;
        }

        let items: Vec<ListItem> = self
            .filtered_bindings
            .iter()
            .enumerate()
            .map(|(i, (gi, _bi, binding))| {
                let selected = i == self.selected;
                let style = binding_style(selected, t);

                let group_name = if *gi < 100 {
                    "Global"
                } else if *gi < 200 {
                    "Overlays"
                } else if *gi < 300 {
                    "Commands"
                } else {
                    "Shortcuts"
                };

                let key = keycap(&binding.key, selected, t);
                let action = Span::styled(binding.action.clone(), style);
                let description =
                    Span::styled(format!("  — {}", binding.description), style.fg(t.muted));
                let group = Span::styled(format!("  [{}]", group_name), style.fg(t.muted));
                // One row per binding only when the terminal can show the
                // description whole. A `List` clips, so at 80 columns the tail of
                // every long binding used to vanish mid-word; the second line
                // keeps the words and costs one row.
                let width = binding.key.chars().count()
                    + 2
                    + binding.action.chars().count()
                    + 2
                    + binding.description.chars().count()
                    + 3
                    + group_name.chars().count()
                    + 2;
                let lines = if width > area.width as usize {
                    vec![
                        Line::from(vec![key, action]),
                        Line::from(vec![
                            Span::styled("    ", Style::default()),
                            description,
                            group,
                        ]),
                    ]
                } else {
                    vec![Line::from(vec![key, action, description, group])]
                };
                ListItem::new(lines).style(style)
            })
            .collect();

        let list = List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Search Results "),
            )
            .highlight_style(Style::default().fg(t.accent).add_modifier(Modifier::BOLD))
            .highlight_symbol("› ");
        frame.render_stateful_widget(list, area, &mut self.list_state);
    }
}

impl Overlay for HelpOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Help
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.open();
    }

    fn hide(&mut self) {
        self.visible = false;
        self.search_mode = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        // Handle search mode
        if self.search_mode {
            match key.code {
                KeyCode::Esc => {
                    self.search_mode = false;
                    self.search_query.clear();
                    self.search_cursor = 0;
                    self.update_filtered();
                }
                KeyCode::Enter => {
                    self.search_mode = false;
                }
                KeyCode::Char('c') if ctrl => {
                    self.copy_selected(app);
                }
                KeyCode::Char(ch) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                    self.search_query.insert(self.search_cursor, ch);
                    self.search_cursor += 1;
                    self.update_filtered();
                }
                KeyCode::Backspace => {
                    if self.search_cursor > 0 {
                        self.search_cursor -= 1;
                        self.search_query.remove(self.search_cursor);
                        self.update_filtered();
                    }
                }
                KeyCode::Delete => {
                    if self.search_cursor < self.search_query.len() {
                        self.search_query.remove(self.search_cursor);
                        self.update_filtered();
                    }
                }
                KeyCode::Left => {
                    if self.search_cursor > 0 {
                        self.search_cursor -= 1;
                    }
                }
                KeyCode::Right => {
                    if self.search_cursor < self.search_query.len() {
                        self.search_cursor += 1;
                    }
                }
                KeyCode::Up => {
                    if self.selected > 0 {
                        self.selected -= 1;
                        self.list_state.select(Some(self.selected));
                    }
                }
                KeyCode::Down if self.selected + 1 < self.filtered_bindings.len() => {
                    self.selected += 1;
                    self.list_state.select(Some(self.selected));
                }
                _ => {}
            }
            return OverlayAction::None;
        }

        match key.code {
            KeyCode::Esc => return OverlayAction::Close,
            KeyCode::Char('q') => return OverlayAction::Close,
            KeyCode::Char('/') => {
                self.search_mode = true;
                self.search_query.clear();
                self.search_cursor = 0;
            }
            KeyCode::Tab => {
                self.active_tab = (self.active_tab + 1) % self.tabs.len();
                self.selected = 0;
                self.list_state.select(Some(0));
            }
            KeyCode::BackTab => {
                self.active_tab = (self.active_tab + self.tabs.len() - 1) % self.tabs.len();
                self.selected = 0;
                self.list_state.select(Some(0));
            }
            KeyCode::Up => {
                let _len = match self.tab() {
                    HelpTab::Global => self
                        .global_help
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Overlays => Self::build_overlay_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Commands => Self::build_command_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Shortcuts => Self::build_shortcut_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                };
                if self.selected > 0 {
                    self.selected -= 1;
                    self.list_state.select(Some(self.selected));
                }
            }
            KeyCode::Down => {
                let len = match self.tab() {
                    HelpTab::Global => self
                        .global_help
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Overlays => Self::build_overlay_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Commands => Self::build_command_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Shortcuts => Self::build_shortcut_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                };
                if self.selected + 1 < len {
                    self.selected += 1;
                    self.list_state.select(Some(self.selected));
                }
            }
            KeyCode::PageUp => {
                self.selected = self.selected.saturating_sub(10);
                self.list_state.select(Some(self.selected));
            }
            KeyCode::PageDown => {
                let len = match self.tab() {
                    HelpTab::Global => self
                        .global_help
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Overlays => Self::build_overlay_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Commands => Self::build_command_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Shortcuts => Self::build_shortcut_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                };
                self.selected = (self.selected + 10).min(len.saturating_sub(1));
                self.list_state.select(Some(self.selected));
            }
            KeyCode::Home => {
                self.selected = 0;
                self.list_state.select(Some(0));
            }
            KeyCode::End => {
                let len = match self.tab() {
                    HelpTab::Global => self
                        .global_help
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Overlays => Self::build_overlay_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Commands => Self::build_command_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                    HelpTab::Shortcuts => Self::build_shortcut_help()
                        .groups
                        .iter()
                        .flat_map(|g| &g.bindings)
                        .count(),
                };
                self.selected = len.saturating_sub(1);
                self.list_state.select(Some(self.selected));
            }
            KeyCode::Char('c') if ctrl => {
                self.copy_selected(app);
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible {
            return;
        }
        let t = tokens();

        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),                                    // Tabs
                Constraint::Length(if self.search_mode { 3 } else { 0 }), // Search bar
                Constraint::Min(0),                                       // Content
                // Three rows, not two: a bordered block in a two-row chunk
                // has no interior row, so the footer text never drew at all.
                Constraint::Length(3), // Help footer
            ])
            .split(area);

        // Tabs
        let tab_titles: Vec<&str> = self
            .tabs
            .iter()
            .map(|tab| match tab {
                HelpTab::Global => "Global",
                HelpTab::Overlays => "Overlays",
                HelpTab::Commands => "Commands",
                HelpTab::Shortcuts => "Shortcuts",
            })
            .collect();
        let tabs = Tabs::new(tab_titles)
            .block(Block::default().borders(Borders::ALL).title(" Help "))
            .select(self.active_tab)
            .style(Style::default().fg(t.muted))
            .highlight_style(Style::default().fg(t.accent).add_modifier(Modifier::BOLD));
        frame.render_widget(tabs, chunks[0]);

        // Content is always the third chunk. The search bar is chunks[1] and
        // collapses to zero height when it is closed, so using it here drew the
        // whole list into a zero-height rect and the overlay looked empty.
        let content_area = chunks[2];

        // Search bar
        if self.search_mode {
            let search_text = format!("/{}_", self.search_query);
            let search = Paragraph::new(search_text)
                .style(Style::default().fg(t.accent))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(" Search (Esc to cancel) "),
                );
            frame.render_widget(search, chunks[1]);

            // Show cursor
            frame.set_cursor_position((
                chunks[1].x + 2 + self.search_cursor as u16,
                chunks[1].y + 1,
            ));
        }

        // Content
        if self.search_mode && !self.search_query.is_empty() {
            self.render_search_results(frame, content_area);
        } else {
            match self.tab() {
                HelpTab::Global => self.render_global_help(frame, content_area),
                HelpTab::Overlays => self.render_overlay_help(frame, content_area),
                HelpTab::Commands => self.render_command_help(frame, content_area),
                HelpTab::Shortcuts => self.render_shortcut_help(frame, content_area),
            }
        }

        // Help footer
        let help_text = if self.search_mode {
            "type to filter · ↑↓: navigate · enter: exit search · ctrl+c: copy selected · esc: clear search"
        } else {
            "↑↓: navigate · pgup/pgdn: page · home/end: top/bottom · /: search · tab: next tab · ctrl+c: copy selected · esc: close"
        };
        let help = Paragraph::new(help_text)
            .style(Style::default().fg(t.muted))
            .block(Block::default().borders(Borders::ALL));
        frame.render_widget(help, chunks[chunks.len() - 1]);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("/help", "Open help overlay"),
            ("Tab", "Switch tabs (Global/Overlays/Commands/Shortcuts)"),
            ("↑/↓", "Navigate"),
            ("PgUp/PgDn", "Page up/down"),
            ("Home/End", "First/last"),
            ("/", "Search/filter"),
            ("Ctrl+C", "Copy selected binding to the clipboard"),
            ("Esc", "Close overlay"),
        ]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn screen(help: &mut HelpOverlay) -> String {
        screen_at(help, 100, 30)
    }

    fn screen_at(help: &mut HelpOverlay, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        let app = App::new("s", false);
        terminal
            .draw(|frame| help.render(frame, frame.area(), &app))
            .expect("draw must not fail");
        let buffer = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn every_tab_draws_its_bindings_and_not_just_its_title() {
        let mut help = HelpOverlay::new();
        help.show();

        // The list used to be drawn into the collapsed search-bar chunk, so the
        // overlay showed its tabs over an empty panel.
        let text = screen(&mut help);
        assert!(text.contains("previous/next input"), "{text}");

        help.handle_key(
            KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
            &mut App::new("s", false),
        );
        let text = screen(&mut help);
        assert!(text.contains("Search Overlay"), "{text}");

        help.handle_key(
            KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
            &mut App::new("s", false),
        );
        let text = screen(&mut help);
        assert!(text.contains("/vault remember"), "{text}");

        help.handle_key(
            KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
            &mut App::new("s", false),
        );
        let text = screen(&mut help);
        assert!(text.contains("Ctrl+L"), "{text}");
        assert!(text.contains("Shift+Tab"), "{text}");
        assert!(text.contains("Shift+Tab"), "{text}");
        assert!(text.contains("Model / effort"), "{text}");
        assert!(text.contains("Shift+Enter"), "{text}");
        assert!(text.contains("Alt+A"), "{text}");
        assert!(text.contains("Alt+T"), "{text}");
    }

    #[test]
    fn escape_closes_the_overlay() {
        let mut help = HelpOverlay::new();
        help.show();
        let action = help.handle_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &mut App::new("s", false),
        );
        assert!(matches!(action, OverlayAction::Close));
    }

    /// Keycaps take surface/muted, the active row's key takes accent, and the
    /// legend itself is plain text so it survives NO_COLOR.
    #[test]
    fn keycaps_use_surface_and_muted_with_accent_for_the_active_row() {
        let t = tokens();
        let idle = keycap("Enter", false, t);
        assert_eq!(idle.content, "Enter  ");
        assert_eq!(idle.style.bg, Some(t.surface));
        assert_eq!(idle.style.fg, Some(t.muted));

        let active = keycap("Enter", true, t);
        assert_eq!(active.content, "Enter  ");
        assert_eq!(active.style.bg, Some(t.surface));
        assert_eq!(active.style.fg, Some(t.accent));

        let selected = binding_style(true, t);
        assert_eq!(selected.bg, None, "a selected row must not paint a fill");
        assert_eq!(selected.fg, Some(t.accent));
        assert!(selected.add_modifier.contains(Modifier::BOLD));
        let idle_row = binding_style(false, t);
        assert_eq!(idle_row.bg, None);
        assert_eq!(idle_row.fg, Some(t.text));
    }

    /// D6: the Overlays tab is built from each overlay's own `help_text()`,
    /// so a key an overlay stops answering disappears from Help with it.
    #[test]
    fn overlay_help_is_built_from_each_overlays_help_text() {
        let help = HelpOverlay::build_overlay_help();
        let search_group = help
            .groups
            .iter()
            .find(|group| group.name == "Search Overlay")
            .expect("the search overlay reports its keys");
        let expected = crate::tui::overlays::create_overlay(OverlayKind::Search).help_text();
        assert_eq!(search_group.bindings.len(), expected.len());
        for (binding, (key, description)) in search_group.bindings.iter().zip(expected.iter()) {
            assert_eq!(binding.key, *key);
            assert_eq!(binding.description, *description);
        }
        // The hand table's invented search keys are gone with it.
        let all: Vec<String> = help
            .groups
            .iter()
            .flat_map(|group| group.bindings.iter().map(|b| b.description.clone()))
            .collect();
        assert!(
            !all.iter().any(|d| d.contains("Pin selected result")),
            "{all:?}"
        );
    }

    /// The Commands tab is a projection of the one command registry, not a
    /// second hand-maintained list of verbs.
    #[test]
    fn command_legends_are_the_registry_rows() {
        let rows = crate::tui::overlays::command_rows::rows();
        let help = HelpOverlay::build_command_help();
        assert_eq!(help.groups.len(), 1);
        let group = &help.groups[0];
        assert_eq!(group.bindings.len(), rows.len());
        for (binding, row) in group.bindings.iter().zip(rows.iter()) {
            assert_eq!(binding.key, row.command);
        }
    }

    /// Index of the first `/vault remember` row in the Commands tab, derived
    /// from the projection so a registry reorder does not break the test.
    fn vault_remember_index() -> usize {
        crate::tui::overlays::command_rows::rows()
            .iter()
            .position(|row| row.command.contains("vault remember"))
            .expect("the registry carries a vault remember row")
    }

    /// `/help <command>` must not discard its argument: the overlay opens on
    /// the Commands tab with the matching row selected and drawn.
    #[test]
    fn help_with_a_query_preselects_the_matching_command_row() {
        let mut help = HelpOverlay::new();
        help.show_with_query("vault remember");
        assert!(help.is_visible());
        assert_eq!(help.tab(), HelpTab::Commands);
        assert_eq!(help.selected, vault_remember_index());
        assert_eq!(help.list_state.selected(), Some(help.selected));

        let text = screen(&mut help);
        let marked = text
            .lines()
            .find(|line| line.contains('›'))
            .expect("the selected row carries the marker");
        assert!(marked.contains("/vault remember"), "{text}");
    }

    /// The deep-link match is the `/commands` contains match: a leading
    /// slash and letter case do not change where it lands.
    #[test]
    fn help_query_matching_is_slash_and_case_insensitive() {
        for query in ["vault remember", "/vault remember", "VAULT REMEMBER"] {
            let mut help = HelpOverlay::new();
            help.show_with_query(query);
            assert_eq!(help.tab(), HelpTab::Commands, "{query}");
            assert_eq!(help.selected, vault_remember_index(), "{query}");
        }
    }

    /// A constructor-supplied query survives `present`'s `show` call.
    #[test]
    fn new_with_query_lands_on_the_match_when_shown() {
        let mut help = HelpOverlay::new_with_query("vault remember");
        help.show();
        assert_eq!(help.tab(), HelpTab::Commands);
        assert_eq!(help.selected, vault_remember_index());
    }

    /// The query is consumed by opening: the next plain `/help` starts at
    /// the top of the Global tab again, and an empty query never moves.
    #[test]
    fn plain_show_after_a_deep_link_starts_at_the_top() {
        let mut help = HelpOverlay::new();
        help.show_with_query("vault remember");
        help.show();
        assert_eq!(help.tab(), HelpTab::Global);
        assert_eq!(help.selected, 0);

        help.show_with_query("   ");
        assert_eq!(help.tab(), HelpTab::Global);
        assert_eq!(help.selected, 0);
    }

    /// A query nothing matches still opens the Commands tab (at its first
    /// row) instead of vanishing.
    #[test]
    fn help_with_an_unknown_query_opens_commands_at_the_top() {
        let mut help = HelpOverlay::new();
        help.show_with_query("zzz-no-such-command-zzz");
        assert_eq!(help.tab(), HelpTab::Commands);
        assert_eq!(help.selected, 0);
        assert_eq!(help.list_state.selected(), Some(0));
    }

    /// Ctrl+C copies the selected row through the real clipboard helper, so
    /// the transcript may claim a copy only together with the copied text —
    /// and a clipboard failure is reported as one, never as a copy. Which
    /// branch fires depends on the test machine's clipboard tool.
    #[test]
    fn ctrl_c_reports_only_the_copy_that_happened() {
        let mut help = HelpOverlay::new();
        help.show();
        let first = help
            .global_help
            .groups
            .iter()
            .flat_map(|group| group.bindings.iter())
            .next()
            .expect("the Global tab has bindings")
            .clone();
        let expected = binding_copy_text(&first);

        let mut app = App::new("s", false);
        help.handle_key(
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            &mut app,
        );
        let text = app
            .entries
            .last()
            .map(|entry| entry.text.clone())
            .expect("copying writes a transcript entry");
        if let Some(copied) = text.strip_prefix("Copied binding to the clipboard: ") {
            assert_eq!(copied, expected);
        } else {
            assert!(
                text.starts_with("Clipboard unavailable:"),
                "an uncopied binding must not be reported as copied: {text}"
            );
        }
    }

    /// The footer used to advertise a bare `c`, which copies nothing: only
    /// the Ctrl chord the handler checks may be named, as a copy promise.
    #[test]
    fn plain_c_does_not_copy_and_the_help_names_ctrl_c() {
        let mut help = HelpOverlay::new();
        help.show();
        let mut app = App::new("s", false);
        let before = app.entries.len();
        help.handle_key(
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
            &mut app,
        );
        assert_eq!(app.entries.len(), before, "plain c must not copy");

        let text = screen_at(&mut help, 160, 30);
        assert!(text.contains("ctrl+c: copy selected"), "{text}");
        assert!(
            help.help_text()
                .iter()
                .any(|(key, description)| *key == "Ctrl+C" && description.contains("clipboard")),
            "{:?}",
            help.help_text()
        );
    }
}
