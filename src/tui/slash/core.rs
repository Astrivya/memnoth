/// The description without the usage tail it so often repeats.
///
/// Half the registry entries read `What it does - /command <arg>`. On one line
/// the command column already says `/command`, so that tail is the first thing
/// to go: what is left is the part that explains the command.
fn tidy_description(command: &str, description: &str) -> String {
    let name = display_name(command);
    if let Some(at) = description.rfind(" - ")
        && description[at + 3..].starts_with(name)
    {
        return description[..at].trim_end().to_string();
    }
    description.to_string()
}
impl SlashMenu {
    /// A closed dropdown holding every command.
    pub fn new() -> Self {
        Self {
            open: false,
            query: String::new(),
            selected: 0,
            items: palette_items(),
            ranked_cache: Vec::new(),
            argument: None,
            subcommand_prefix: None,
            hint: None,
            values: Vec::new(),
            recent: Vec::new(),
            runs: BTreeMap::new(),
            workspace_root: std::path::PathBuf::new(),
        }
    }

    /// Point path completion at the session's current root.
    pub fn set_workspace_root(&mut self, root: &std::path::Path) {
        if self.workspace_root != root {
            self.workspace_root = root.to_path_buf();
            // Cached argument rows were read from the old root's listing.
            self.argument = None;
            self.values.clear();
        }
    }

    /// Take the history saved by an earlier session.
    pub fn adopt(&mut self, usage: Usage) {
        self.recent = usage.recent;
        self.recent.truncate(RECENT);
        self.runs = usage.runs;
    }

    /// The history as it is written to disk.
    pub fn usage(&self) -> Usage {
        Usage {
            recent: self.recent.clone(),
            runs: self.runs.clone(),
        }
    }

    /// How often each command has been run, keyed by the name the list shows.
    pub fn runs(&self) -> &BTreeMap<String, usize> {
        &self.runs
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// What the command still expects, for the hint under the prompt.
    pub fn needs(&self) -> Option<&str> {
        let argument = self.argument.as_ref()?;
        self.hint.as_deref().or(argument.needs.as_deref())
    }

    /// Whether the list is choosing a command rather than filling in its
    /// arguments. Enter runs the highlighted row in the first case and runs the
    /// line in the second.
    pub fn choosing_command(&self) -> bool {
        self.argument.is_none()
    }

    /// Close without touching the selected row, so reopening the same query
    /// lands where it was left.
    pub fn close(&mut self) {
        self.open = false;
        self.argument = None;
        self.subcommand_prefix = None;
        self.hint = None;
        self.values.clear();
        self.ranked_cache.clear();
    }

    /// Remember that a line was run, so `/` offers it first next time.
    pub fn record(&mut self, line: &str) {
        let Some(rest) = line.trim().strip_prefix('/') else {
            return;
        };
        let typed = format!("/{rest}").to_lowercase();
        let name = self
            .items
            .iter()
            .map(|item| display_name(&item.command))
            .filter(|name| {
                let name = name.to_lowercase();
                typed == name || typed.starts_with(&format!("{name} "))
            })
            .max_by_key(|name| name.len())
            .map(str::to_string);
        let Some(name) = name else {
            return;
        };
        // The count first: `/commands` reads it even for a command that is
        // about to fall out of the recent window.
        *self.runs.entry(name.clone()).or_insert(0) += 1;
        self.recent.retain(|seen| seen != &name);
        self.recent.insert(0, name);
        self.recent.truncate(RECENT);
    }

    /// Return a parent path and the partial child name when the input is
    /// navigating the command tree instead of supplying a leaf's arguments.
    fn subcommand_stage(&self, rest: &str) -> Option<(String, String)> {
        let trailing_space = rest.ends_with(' ');
        let path = rest.trim_end();
        let path_name = format!("/{path}");
        // A bare line that is itself a complete, runnable command is not a
        // prefix to drill into. `/org` opens the organization overview; the
        // dropdown must not rewrite it to the first child `/org show` on Enter
        // (which needs auth and hides the local, read-only overview). Families
        // whose root has no runnable action resolve to Usage/Unknown and keep
        // their child navigation.
        let root_resolves = !path.contains(' ')
            && matches!(
                crate::tui::app::parse_line(&path_name),
                crate::tui::app::Parsed::Run(_)
                    | crate::tui::app::Parsed::OrganizationOverlay
                    | crate::tui::app::Parsed::Help
            );
        if !trailing_space && root_resolves {
            return None;
        }
        let path_prefix = format!("{path_name} ");
        let split = path.rsplit_once(' ');
        let parent_prefix = split.map(|(parent, _)| format!("/{parent} "));
        let (mut complete_leaf, mut path_has_children, mut parent_has_children) =
            (false, false, false);
        for item in &self.items {
            let name = display_name(&item.command);
            complete_leaf |= name.eq_ignore_ascii_case(&path_name);
            path_has_children |= name.starts_with(&path_prefix);
            if let Some(prefix) = &parent_prefix {
                parent_has_children |= name.starts_with(prefix);
            }
            if complete_leaf && path_has_children && parent_has_children {
                break;
            }
        }

        // A trailing space after a complete leaf belongs to its argument
        // picker (or closes for a zero-argument leaf).
        if trailing_space && complete_leaf {
            return None;
        }

        // Typing a complete parent drills into its immediate children.
        if !trailing_space && path_has_children {
            return Some((path.to_string(), String::new()));
        }

        // A trailing space after an intermediate family enters the next
        // level. Check this before splitting the path into parent + last word;
        // otherwise `/root child ` incorrectly reopens `root` filtered by
        // the already-completed word `child`.
        if trailing_space && !complete_leaf && path_has_children {
            return Some((path.to_string(), String::new()));
        }

        // Otherwise the last token filters the children of the preceding path.
        if let Some((parent, child)) = split.filter(|_| parent_has_children) {
            return Some((parent.to_string(), child.to_string()));
        }

        // `/root ` opens the first level when root itself is not a command.
        None
    }

    /// Recompute the root, subcommand, or argument menu from the prompt line.
    /// Cheap enough to call after every keystroke.
    pub fn sync(&mut self, input: &str, cursor: usize) {
        let chars: Vec<char> = input.chars().collect();
        let cursor = cursor.min(chars.len());
        let before: String = chars[..cursor].iter().collect();

        let Some(rest) = before.strip_prefix('/') else {
            self.close();
            return;
        };
        let typed = format!("/{rest}");
        let lower = typed.to_lowercase();
        // Capture where the highlight points before the prompt edit rebuilds the
        // list. A keystroke that merely narrows the results must not drag the
        // highlight back to the top while the same command is still on offer.
        let anchor = self.selected_name();
        let anchor_mode = self.selection_mode();
        self.subcommand_prefix.take();
        // Navigate the command tree one level at a time. At `/`, only roots
        // are shown. Typing a root (or a child prefix) opens its children;
        // once a complete leaf is followed by a space, normal argument
        // completion takes over.
        if let Some((prefix, query)) = self.subcommand_stage(rest) {
            self.argument = None;
            self.values.clear();
            self.hint = None;
            self.subcommand_prefix = Some(prefix);
            self.query = query;
            self.open = true;
            self.ranked_cache = self.compute_ranked();
            self.restore_selection(anchor, anchor_mode);
            return;
        }

        // A complete command is not a prefix to narrow. `/models` opens the
        // model browser, so listing `/models list` and `/models use` under the
        // line that was just completed says the same thing twice. A row that
        // matches exactly stays listed: it is what Enter will accept.
        // Compared on the display name, not the full command string: rows
        // carry their usage tail (`/cd [directory]`), so an exact string
        // equality never fired for them and the menu closed the moment the
        // name was completed — `/cd` vanished from its own dropdown.
        let exact = self
            .items
            .iter()
            .any(|item| display_name(&item.command).eq_ignore_ascii_case(&typed));
        if !exact
            && !matches!(
                crate::tui::app::parse_line(&typed),
                crate::tui::app::Parsed::Unknown(_)
                    | crate::tui::app::Parsed::Usage(_)
                    | crate::tui::app::Parsed::Empty
            )
        {
            self.close();
            return;
        }

        // A line past a command name is that command's arguments. The longest
        // name wins, so `/vault history ` is history's argument and not
        // something vault's. Only a command whose usage string names arguments
        // qualifies: `/search how do retries work` is a line, not a form.
        let resolved = self
            .items
            .iter()
            .filter(|item| {
                let name = display_name(&item.command);
                lower
                    .get(..name.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(name))
                    && lower.as_bytes().get(name.len()) == Some(&b' ')
                    && !usage_of(item).trim().is_empty()
            })
            .max_by_key(|item| display_name(&item.command).chars().count());
        let Some(item) = resolved else {
            // Choosing a command. The filter is fuzzy, so a space is part of it:
            // `/vault s` narrows to `/vault status`.
            self.argument = None;
            self.values.clear();
            self.hint = None;
            self.query = rest.to_string();
            self.open = true;
            self.ranked_cache = self.compute_ranked();
            self.restore_selection(anchor, anchor_mode);
            return;
        };

        // Only argument entry needs a missing-value hint. Avoid scanning the
        // command projection while the user is browsing roots/subcommands.
        self.hint = crate::tui::overlays::command_rows::argument_hint(&lower);

        let name = display_name(&item.command);
        let after = &typed[name.len() + 1..];
        let (head_tail, word) = match after.rfind(' ') {
            Some(at) => (&after[..=at], &after[at + 1..]),
            None => ("", after),
        };
        let args = usage_args(&usage_of(item));

        // Which value this word is. A flag takes a value of its own, so only the
        // words that do not start with `-` move the position along.
        let position = head_tail
            .split_whitespace()
            .filter(|word| !word.starts_with('-'))
            .count();
        let placeholder = args
            .iter()
            .filter(|arg| !arg.trim_start_matches('[').starts_with('-'))
            .nth(position);

        // `sync` runs after every keystroke (and cursor move): re-listing a
        // directory for an unchanged word is pure lag. Reuse the rows built
        // for this exact word; any edit that changes the word re-lists once.
        let unchanged_word = self
            .argument
            .as_ref()
            .is_some_and(|argument| argument.word == word);
        let mut values: Vec<Row> = if unchanged_word {
            self.values.clone()
        } else {
            Vec::new()
        };
        if !unchanged_word {
            if placeholder.is_some_and(|arg| is_path(arg)) {
                values.extend(path_rows(word, &self.workspace_root));
            }
            values.extend(flag_rows(&args, word));
        }

        // Nothing to offer and nothing missing: the line is a complete command
        // with a value of its own, and the list has no business standing over
        // it.
        if values.is_empty() && placeholder.is_none() {
            self.close();
            return;
        }

        self.query = word.to_string();
        self.argument = Some(Argument {
            head: format!("{name} {head_tail}"),
            word: word.to_string(),
            needs: placeholder.map(|arg| arg.to_string()),
        });
        self.values = values;
        self.open = true;
        self.ranked_cache.clear();
        self.restore_selection(anchor, anchor_mode);
    }

    /// The filter, without the leading slash.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// How many trailing prompt characters are the active filter.
    ///
    /// `None` when there is nothing to clear. The caller owns the prompt, so it
    /// is the caller that deletes these characters when Esc is to clear the
    /// filter before it closes the list.
    pub fn filter_len(&self) -> Option<usize> {
        (self.open && !self.query.is_empty()).then(|| self.query.chars().count())
    }

    /// The rows that match the query, best first.
    pub fn matches(&self) -> Vec<&PaletteItem> {
        self.ranked_cache
            .iter()
            .map(|(index, _)| &self.items[*index])
            .collect()
    }

    /// The rows the list draws: the name, the line beside it, and where the
    /// query landed in the name so the match can be shown.
    pub fn rows(&self) -> Vec<Row> {
        if self.argument.is_some() {
            return self.values.clone();
        }
        let roots_with_children = if self.subcommand_prefix.is_none() {
            let mut roots = HashMap::new();
            for item in &self.items {
                let path = display_name(&item.command).trim_start_matches('/');
                if let Some((root, _)) = path.split_once(' ') {
                    roots.insert(root.to_string(), true);
                }
            }
            Some(roots)
        } else {
            None
        };
        self.ranked_cache
            .iter()
            .map(|(index, hits)| {
                let item = &self.items[*index];
                let root = command_root(&item.command);
                let name = if let Some(prefix) = &self.subcommand_prefix {
                    immediate_child(prefix, &item.command).unwrap_or_default()
                } else {
                    format!("/{root}")
                };
                Row {
                    name,
                    description: if self.subcommand_prefix.is_some() {
                        item.description.clone()
                    } else if roots_with_children
                        .as_ref()
                        .is_some_and(|roots| roots.contains_key(&root))
                    {
                        "Browse subcommands".to_string()
                    } else {
                        tidy_description(&item.command, &item.description)
                    },
                    hits: hits.clone(),
                }
            })
            .collect()
    }

    /// The width the command column is padded to.
    ///
    /// Taken from the current level of the command tree and capped, so a long
    /// nested path does not waste space in a short root list.
    pub fn name_column(&self) -> usize {
        if self.argument.is_some() {
            // A flag gets a column; a file path does not, because a path is as
            // long as it is and the path itself is the only thing worth
            // reading.
            return 12;
        }
        // Measure the whole level, not just the rows the filter happens to
        // leave: a column that tracks the matches shifts the descriptions
        // sideways with every keystroke, which reads as the list jittering.
        let longest = if let Some(parent) = &self.subcommand_prefix {
            self.items
                .iter()
                .filter_map(|item| immediate_child(parent, &item.command))
                .map(|name| name.chars().count())
                .max()
                .unwrap_or(0)
        } else {
            self.items
                .iter()
                .map(|item| command_root(&item.command).chars().count() + 1)
                .max()
                .unwrap_or(0)
        };
        longest.clamp(10, 22)
    }

    /// The line already spells the highlighted command out, so a one-row list
    /// would only repeat what is on the prompt.
    pub fn exact(&self) -> bool {
        if let Some(argument) = &self.argument {
            return argument.word.eq_ignore_ascii_case(&self.query);
        }
        let Some((index, _)) = self.ranked_cache.get(self.selected_index()) else {
            return false;
        };
        let (name, typed) = if let Some(parent) = &self.subcommand_prefix {
            (
                immediate_child(parent, &self.items[*index].command).unwrap_or_default(),
                self.query.as_str(),
            )
        } else {
            (
                command_root(&self.items[*index].command),
                self.query.strip_prefix('/').unwrap_or(&self.query),
            )
        };
        name.eq_ignore_ascii_case(typed)
    }

    /// The matching rows, best first, with the positions the query landed on.
    ///
    /// Matching is fuzzy — `/vhi` finds `/vault history` — because that is how a
    /// command is actually remembered: the letters, not the spelling. Ranked by
    /// where the first letter lands, then by how tightly the letters pack, so a
    /// prefix always comes before a match in the middle. Ties keep registry
    /// order, which is grouped by area already.
    ///
    /// Only the name is searched. The usage tail (`<symbol>`, `--at WHEN`) is on
    /// half the commands, so matching it would make one common word match
    /// everything and the ranking meaningless.
    fn compute_ranked(&self) -> Vec<(usize, Vec<usize>)> {
        if let Some(parent) = &self.subcommand_prefix {
            let query = self.query.to_lowercase();
            let mut grouped: Vec<(usize, Vec<usize>, String, usize)> = Vec::new();
            let mut positions: HashMap<String, usize> = HashMap::new();
            for (index, item) in self.items.iter().enumerate() {
                let Some(child) = immediate_child(parent, &item.command) else {
                    continue;
                };
                let hits = if query.is_empty() {
                    Vec::new()
                } else if let Some(hits) = fuzzy_match(&child.to_lowercase(), &query) {
                    hits
                } else {
                    continue;
                };
                let recent = self.recency(index);
                if let Some(position) = positions.get(&child).copied() {
                    grouped[position].3 = grouped[position].3.min(recent);
                } else {
                    positions.insert(child.clone(), grouped.len());
                    grouped.push((index, hits, child, recent));
                }
            }
            grouped.sort_by_key(|(_, _, _, recent)| *recent);
            return grouped
                .into_iter()
                .map(|(index, hits, _, _)| (index, hits))
                .collect();
        }

        // At the top level, collapse every command family to its root. The
        // full registry remains available as the user types into that family.
        if !self.query.contains(' ') {
            let query = self.query.to_lowercase();
            let mut roots: Vec<(usize, Vec<usize>, String, usize)> = Vec::new();
            let mut positions: HashMap<String, usize> = HashMap::new();
            for (index, item) in self.items.iter().enumerate() {
                let root = command_root(&item.command);
                let hits = if query.is_empty() {
                    Vec::new()
                } else if let Some(hits) = fuzzy_match(&format!("/{root}").to_lowercase(), &query) {
                    hits
                } else {
                    continue;
                };
                let recent = self.recency(index);
                if let Some(position) = positions.get(&root).copied() {
                    roots[position].3 = roots[position].3.min(recent);
                } else {
                    positions.insert(root.clone(), roots.len());
                    roots.push((index, hits, root, recent));
                }
            }
            // On an empty filter, the surfaces people go looking for lead the
            // list. Registry order put the session-only rows at the very end,
            // which is how a working `/mcps` became a command nobody found.
            let surface = |root: &str| {
                let root = root.to_ascii_lowercase();
                // Priority surfaces lead on an empty filter, and keep leading
                // while the typed prefix still names them: `/c` must surface
                // `/cd` inside the visible window, not below a dozen
                // never-run `c…` roots sorted purely by recency.
                if (query.is_empty() || root.starts_with(&query))
                    && matches!(
                        root.as_str(),
                        "mcps" | "models" | "stats" | "vault" | "sessions" | "home" | "cd" | "pwd"
                    )
                {
                    0
                } else {
                    1
                }
            };
            roots.sort_by_key(|(_, _, root, recent)| {
                let lower = root.to_lowercase();
                // An empty filter leads with the fixed shortlist, in its fixed
                // order, ahead of every other root; recency moves nothing on
                // an empty prompt. The remaining roots keep the ranking below.
                if query.is_empty()
                    && let Some(slot) = DEFAULT_SHORTLIST.iter().position(|head| *head == lower)
                {
                    return (0, slot, false, false, 0, *recent);
                }
                // A finished spelling highlights the command it names, ahead
                // of longer names it merely prefixes and fuzzy matches after
                // that: `/help` is `/help`, not the first `help…` row.
                let exact = lower != query;
                let prefix_match = !lower.starts_with(&query);
                (1, 0, exact, prefix_match, surface(root), *recent)
            });
            return roots
                .into_iter()
                .map(|(index, hits, _, _)| (index, hits))
                .collect();
        }

        let query = self.query.to_lowercase();
        let mut hits: Vec<(usize, Vec<usize>)> = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            let name = display_name(&item.command).to_lowercase();
            if let Some(found) = fuzzy_match(&name, &query) {
                hits.push((index, found));
            }
        }
        hits.sort_by_key(|(index, found)| {
            let first = found.first().copied().unwrap_or(0);
            let span = found.last().copied().unwrap_or(first).saturating_sub(first);
            (first, span, self.recency(*index))
        });
        hits
    }

    /// How recently a command was run: `0` is the last one, `usize::MAX` never.
    fn recency(&self, index: usize) -> usize {
        let name = display_name(&self.items[index].command);
        self.recent
            .iter()
            .position(|seen| seen == name)
            .unwrap_or(usize::MAX)
    }

    /// The highlighted row, clamped to the current matches.
    pub fn selected_index(&self) -> usize {
        self.selected.min(self.total().saturating_sub(1))
    }

    /// How many rows are on offer: commands, or the values an argument takes.
    pub fn total(&self) -> usize {
        if self.argument.is_some() {
            self.values.len()
        } else {
            self.ranked_cache.len()
        }
    }

    /// One row up, wrapping to the bottom: a list this short has no reason to
    /// make a person hit End before they can come back down the other side.
    pub fn select_previous(&mut self) {
        let last = self.total().saturating_sub(1);
        self.selected = match self.selected_index().checked_sub(1) {
            Some(index) => index,
            None => last,
        };
    }

    /// One row down, wrapping to the top.
    pub fn select_next(&mut self) {
        let last = self.total().saturating_sub(1);
        self.selected = if self.selected_index() >= last {
            0
        } else {
            self.selected_index() + 1
        };
    }

    pub fn page_up(&mut self) {
        self.selected = self.selected_index().saturating_sub(PAGE);
    }

    pub fn page_down(&mut self) {
        let last = self.total().saturating_sub(1);
        self.selected = (self.selected_index() + PAGE).min(last);
    }

    pub fn first(&mut self) {
        self.selected = 0;
    }

    pub fn last(&mut self) {
        self.selected = self.total().saturating_sub(1);
    }

    /// The first row to draw so the highlight stays inside `height` rows.
    ///
    /// The highlight is kept at the bottom of the window once it walks off it,
    /// which is what a list does: the row you are moving to arrives from below
    /// instead of the list jumping a page.
    pub fn window_start(&self, height: usize) -> usize {
        let height = height.max(1);
        let total = self.total();
        if total <= height {
            return 0;
        }
        let selected = self.selected_index();
        selected
            .saturating_sub(height - 1)
            .min(total.saturating_sub(height))
    }

    /// Take the highlighted command.
    ///
    /// `None` when nothing matches: the caller then treats Enter as it always
    /// did, so a half-remembered spelling is still submitted and still gets an
    /// answer. A command that takes an argument is inserted unsent, with room
    /// for the argument, instead of being rejected for the one it is missing.
    pub fn accept(&mut self) -> Option<(String, bool)> {
        if let Some(argument) = self.argument.clone() {
            let row = self.values.get(self.selected_index())?.clone();
            self.close();
            // A directory is half a path, so the line stays open on it. Anything
            // else is a whole value, and a space follows for the next one.
            let line = if row.name.ends_with('/') {
                format!("{}{}", argument.head, row.name)
            } else {
                format!("{}{} ", argument.head, row.name)
            };
            return Some((line, false));
        }
        let item = self
            .matches()
            .get(self.selected_index())
            .map(|item| (**item).clone())?;
        if let Some(parent) = &self.subcommand_prefix {
            let child = immediate_child(parent, &item.command)?;
            let path = format!("{parent} {child}");
            if has_children(&self.items, &path) {
                self.close();
                return Some((format!("/{path} "), false));
            }
        } else {
            let root = command_root(&item.command);
            if has_children(&self.items, &root) {
                self.close();
                return Some((format!("/{root} "), false));
            }
        }
        let (command, needs_more) = (insertable(&item.command), needs_arguments(&item));
        self.close();
        // The space that leaves room for the argument is part of the pick, so
        // every caller gets the same line.
        if needs_more {
            Some((format!("{command} "), false))
        } else {
            Some((command, true))
        }
    }

    fn clamp(&mut self) {
        let last = self.total().saturating_sub(1);
        if self.selected > last {
            self.selected = last;
        }
    }

    /// The displayed name of the highlighted row, before a re-filter rebuilds
    /// the list. Rows are named the same way at every level (`/vault`, `status`,
    /// or a value), so the name is a stable identity even when the representative
    /// registry item behind a collapsed root changes with recency.
    fn selected_name(&self) -> Option<String> {
        self.rows()
            .get(self.selected_index())
            .map(|row| row.name.clone())
    }

    /// Which list the highlight belongs to. Moving between roots, children and
    /// argument values is a change of list, not a re-filter: there is nothing
    /// to preserve across it, so the selection starts at the top.
    fn selection_mode(&self) -> (bool, Option<String>, Option<String>) {
        (
            self.argument.is_some(),
            self.subcommand_prefix.clone(),
            self.argument.as_ref().map(|argument| argument.head.clone()),
        )
    }

    /// Put the highlight back on the row it was on when the filter still
    /// matches it; fall back to a clamped index when that row is gone.
    fn restore_selection(
        &mut self,
        anchor: Option<String>,
        anchor_mode: (bool, Option<String>, Option<String>),
    ) {
        if anchor_mode != self.selection_mode() {
            let query = self.query.strip_prefix('/').unwrap_or(&self.query);
            self.selected = if self.argument.is_none() && !query.is_empty() {
                self.rows()
                    .iter()
                    .position(|row| {
                        row.name
                            .trim_start_matches('/')
                            .eq_ignore_ascii_case(query)
                    })
                    .unwrap_or(0)
            } else {
                0
            };
            return;
        }
        // Completing a command's exact spelling highlights that command,
        // even when the anchor row still fuzzy-matches the longer query:
        // the highlight must not stay parked on a row the typed name has
        // already passed. This applies at each subcommand level too, so
        // `/org invite` selects `invite` rather than the longer `invites`.
        if self.argument.is_none() && !self.query.is_empty() {
            let query = self.query.strip_prefix('/').unwrap_or(&self.query);
            if let Some(position) = self.rows().iter().position(|row| {
                row.name
                    .trim_start_matches('/')
                    .eq_ignore_ascii_case(query)
            }) {
                self.selected = position;
                return;
            }
        }
        if let Some(name) = anchor
            && let Some(position) = self.rows().iter().position(|row| row.name == name)
        {
            self.selected = position;
            return;
        }
        self.clamp();
    }
}
/// The first command token, without its leading slash.
fn command_root(command: &str) -> String {
    display_name(command)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_start_matches('/')
        .to_string()
}
/// The next command token after `parent`, when this item belongs under it.
fn immediate_child(parent: &str, command: &str) -> Option<String> {
    let parent = format!("/{} ", parent.trim_start_matches('/'));
    display_name(command)
        .strip_prefix(&parent)
        .and_then(|tail| tail.split_whitespace().next())
        .map(str::to_string)
}
/// The arguments a usage string names, in order: `<name>`, `[name]`, `--flag`,
/// and `[--flag VALUE]` as one argument.
fn usage_args(usage: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut open: Option<String> = None;
    for token in usage.split_whitespace() {
        match &mut open {
            Some(group) => {
                group.push(' ');
                group.push_str(token);
                if token.ends_with(']') {
                    args.push(group.clone());
                    open = None;
                }
            }
            None if token.starts_with('[') && !token.ends_with(']') => {
                open = Some(token.to_string())
            }
            None => args.push(token.to_string()),
        }
    }
    if let Some(group) = open {
        args.push(group);
    }
    args
}
/// Whether this placeholder names something on disk, where there is a list to
/// offer instead of a placeholder to read.
fn is_path(arg: &str) -> bool {
    let name = arg.trim_matches(['<', '>', '[', ']']).to_lowercase();
    matches!(
        name.as_str(),
        "file" | "files" | "path" | "dir" | "directory" | "folder" | "snapshot" | "out" | "output"
    )
}
