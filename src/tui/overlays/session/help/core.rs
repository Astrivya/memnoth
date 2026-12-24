/// A `/help <command>` argument as a match needle: `/vault recall`, `vault
/// recall` and `VAULT RECALL` are the same ask.
fn normalize_command_query(query: &str) -> String {
    query.trim().trim_start_matches('/').trim().to_lowercase()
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
