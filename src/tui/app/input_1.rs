impl App {
    /// A finished edit or write is the point of the turn, so open its Work
    /// group instead of hiding the diff behind the summary. A manual collapse
    /// in the same turn sets `group_touched` and wins over this default.
    fn open_work_group_for_edit(&mut self, index: usize) {
        if !self.tool_cards {
            return;
        }
        let indices = self.turn_group_indices(index, TurnGroupKind::Work);
        let Some(&first) = indices.first() else {
            return;
        };
        if self
            .entries
            .get(first)
            .is_some_and(|entry| entry.group_touched)
        {
            return;
        }
        for entry_index in indices {
            if let Some(entry) = self.entries.get_mut(entry_index) {
                entry.group_expanded = true;
            }
        }
    }

    /// Scrub the newest edit card's Time-Fold by `delta` (←/→ on an empty
    /// prompt), clamped to 0.0..=1.0. Returns whether an edit card
    /// answered; with none standing, the arrows keep their cursor meaning.
    pub fn adjust_latest_edit_fold(&mut self, delta: f32) -> bool {
        let Some(index) = self
            .entries
            .iter()
            .rposition(|entry| matches!(entry.card, Some(ToolCard::Edit { .. })))
        else {
            return false;
        };
        let fold = self.fold_pos.get(&index).copied().unwrap_or(1.0);
        self.fold_pos.insert(index, (fold + delta).clamp(0.0, 1.0));
        self.touch_visual();
        true
    }

    /// Name the call's target once its input arrives. Providers stream the
    /// arguments after the start event; until then the row is the bare name.
    pub fn append_tool_input(&mut self, call_id: &str, delta: &str) {
        let Some(entry) = self.entries.iter_mut().find(|entry| {
            entry.tool_call_id.as_deref() == Some(call_id) && entry.role == EntryRole::Tool
        }) else {
            return;
        };
        let Some(name) = entry.tool_name.clone() else {
            return;
        };
        let Ok(input) = serde_json::from_str::<serde_json::Value>(delta) else {
            return;
        };
        entry.text = tool_label(&name, &input);
        // The validated arguments are on screen exactly once — here — so
        // the card payload is taken now, while `path`/`old`/`new` still
        // exist as fields rather than as a clipped label.
        let at_ms = entry.at_ms;
        entry.card = tool_card_from_input(&name, &input, at_ms);
        self.touch_visual();
    }

    /// Point the brief at the next workspace step, not at a team row: the
    /// highlighted row is the one Enter opens, and indexing a fresh workspace
    /// outranks reading the board. A brief with only team rows selects one.
    pub fn home_reset_cursor(&mut self) {
        let Some(home) = &self.home else {
            self.home_cursor = 0;
            return;
        };
        let base = home.team_actions();
        let first_step = (0..home.steps.len()).find(|index| home.steps[*index].runnable);
        self.home_cursor = first_step.map(|index| base + index).unwrap_or(0); // 0 is a team row or nothing
    }

    /// Take the submitted line: trims it, resets the editor and history
    /// navigation, and leaves the transcript untouched.
    ///
    /// Enter while the `@` picker is open accepts the highlight instead of
    /// sending the half-written mention. The composer sets `pending_submit`
    /// directly, so this is the single point where that key can be redirected
    /// without a second key map.
    pub fn take_input(&mut self) -> String {
        if self.mentions.is_open() {
            self.accept_mention();
            return String::new();
        }
        let line = self.input.trim().to_string();
        self.input.clear();
        self.cursor = 0;
        self.composer_anchor = None;
        self.input_undo.clear();
        self.input_redo.clear();
        self.history_pos = None;
        self.draft.clear();
        line
    }

    /// Record a submitted line. Consecutive duplicates are collapsed: pressing
    /// enter twice should not mean "history up" twice.
    pub fn remember_history(&mut self, line: &str) {
        if line.is_empty() {
            return;
        }
        if self.history.last().map(String::as_str) != Some(line) {
            self.history.push(line.to_string());
        }
        self.history_pos = None;
    }

    /// Up: walk the open `@` picker, else the previous submitted line.
    ///
    /// The composer's key handler calls `cancel_completion()` before history;
    /// that method deliberately leaves the picker alone, so this is the point
    /// where Up becomes a mention-row key instead of a history key.
    pub fn history_prev(&mut self) {
        if self.mentions.is_open() {
            self.mentions.select_relative(-1);
            return;
        }
        if self.history.is_empty() {
            return;
        }
        match self.history_pos {
            None => {
                self.draft = self.input.clone();
                self.history_pos = Some(self.history.len() - 1);
            }
            Some(0) => {}
            Some(index) => self.history_pos = Some(index - 1),
        }
        if let Some(index) = self.history_pos {
            self.input = self.history[index].clone();
            self.cursor = self.input.chars().count();
        }
    }

    /// Down: walk the open `@` picker, else toward the drafted line.
    pub fn history_next(&mut self) {
        if self.mentions.is_open() {
            self.mentions.select_relative(1);
            return;
        }
        let Some(index) = self.history_pos else {
            return;
        };
        if index + 1 < self.history.len() {
            self.history_pos = Some(index + 1);
            self.input = self.history[index + 1].clone();
        } else {
            self.history_pos = None;
            self.input = self.draft.clone();
        }
        self.cursor = self.input.chars().count();
    }

    /// Save the current composer state before an edit, dropping redo.
    fn record_input_undo(&mut self) {
        if self
            .input_undo
            .last()
            .is_some_and(|(text, cursor)| text == &self.input && *cursor == self.cursor)
        {
            return;
        }
        self.input_undo.push((self.input.clone(), self.cursor));
        if self.input_undo.len() > 100 {
            self.input_undo.remove(0);
        }
        self.input_redo.clear();
    }

    /// Ctrl+Z: restore the previous composer snapshot.
    pub fn undo_input(&mut self) -> bool {
        let Some((input, cursor)) = self.input_undo.pop() else {
            return false;
        };
        self.input_redo
            .push((std::mem::replace(&mut self.input, input), self.cursor));
        self.cursor = cursor.min(self.input.chars().count());
        self.composer_anchor = None;
        true
    }

    /// Ctrl+Shift+Z / Ctrl+Y: reapply an undone composer edit.
    pub fn redo_input(&mut self) -> bool {
        let Some((input, cursor)) = self.input_redo.pop() else {
            return false;
        };
        self.input_undo
            .push((std::mem::replace(&mut self.input, input), self.cursor));
        self.cursor = cursor.min(self.input.chars().count());
        self.composer_anchor = None;
        true
    }

    /// The selected composer character range as sorted `(start, end)`.
    pub fn composer_selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.composer_anchor?;
        let len = self.input.chars().count();
        let cursor = self.cursor.min(len);
        let anchor = anchor.min(len);
        (anchor != cursor).then_some((anchor.min(cursor), anchor.max(cursor)))
    }

    /// The selected composer text, cloned for clipboard copy.
    pub fn selected_input(&self) -> Option<String> {
        let (start, end) = self.composer_selection_range()?;
        Some(self.input.chars().skip(start).take(end - start).collect())
    }

    /// Drop the composer selection range without changing the text.
    pub fn clear_composer_selection(&mut self) {
        self.composer_anchor = None;
    }

    /// Ctrl+Shift+A: select the whole draft.
    pub fn select_all_input(&mut self) {
        let len = self.input.chars().count();
        self.composer_anchor = Some(0);
        self.cursor = len;
    }

    fn begin_composer_selection(&mut self) {
        if self.composer_anchor.is_none() {
            self.composer_anchor = Some(self.cursor.min(self.input.chars().count()));
        }
    }

    fn delete_input_range(&mut self, start: usize, end: usize) {
        let start = start.min(self.input.chars().count());
        let end = end.min(self.input.chars().count());
        if start >= end {
            return;
        }
        let byte_start = char_index_to_byte(&self.input, start);
        let byte_end = char_index_to_byte(&self.input, end);
        self.input.replace_range(byte_start..byte_end, "");
        self.cursor = start;
    }

    /// Insert a whole paste at the cursor, replacing any selection.
    ///
    /// Line endings are normalised, and the single trailing newline a copied
    /// line carries is dropped. A paste is an edit, never a submit: the
    /// newline that says "copy ended here" must not become the Enter that
    /// sends the message. Newlines inside the pasted block stay.
    pub fn insert_paste(&mut self, text: &str) {
        let normalised = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = normalised.strip_suffix('\n').unwrap_or(&normalised);
        if text.is_empty() {
            return;
        }
        self.record_input_undo();
        if let Some((start, end)) = self.composer_selection_range() {
            self.delete_input_range(start, end);
            self.cursor = start;
        }
        self.composer_anchor = None;
        let byte = self.cursor_byte();
        self.input.insert_str(byte, text);
        self.cursor += text.chars().count();
        if !self.input.is_empty() && !self.follow_ups.is_empty() {
            self.clear_follow_ups();
        }
    }

    /// Ctrl+Backspace / Ctrl+W / Alt+Backspace: delete the previous word.
    pub fn delete_word_back(&mut self) {
        if let Some((start, end)) = self.composer_selection_range() {
            self.record_input_undo();
            self.delete_input_range(start, end);
            self.composer_anchor = None;
            return;
        }
        let chars: Vec<char> = self.input.chars().collect();
        let end = self.cursor.min(chars.len());
        let mut start = end;
        while start > 0 && chars[start - 1].is_whitespace() {
            start -= 1;
        }
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        if start == end {
            return;
        }
        self.record_input_undo();
        self.delete_input_range(start, end);
        self.composer_anchor = None;
    }

    /// Ctrl+Delete / Alt+Delete: delete the next word.
    pub fn delete_word_forward(&mut self) {
        if let Some((start, end)) = self.composer_selection_range() {
            self.record_input_undo();
            self.delete_input_range(start, end);
            self.composer_anchor = None;
            return;
        }
        let chars: Vec<char> = self.input.chars().collect();
        let start = self.cursor.min(chars.len());
        let mut end = start;
        while end < chars.len() && chars[end].is_whitespace() {
            end += 1;
        }
        while end < chars.len() && !chars[end].is_whitespace() {
            end += 1;
        }
        if start == end {
            return;
        }
        self.record_input_undo();
        self.delete_input_range(start, end);
        self.composer_anchor = None;
    }

    /// Ctrl+X: cut the selected composer text to the clipboard.
    pub fn cut_input_selection(&mut self) -> Option<String> {
        let (start, end) = self.composer_selection_range()?;
        let text: String = self.input.chars().skip(start).take(end - start).collect();
        self.record_input_undo();
        self.delete_input_range(start, end);
        self.cursor = start;
        self.composer_anchor = None;
        Some(text)
    }

    /// Ctrl+Left / Alt+Left: move one word left, clearing the selection.
    pub fn move_word_left(&mut self) {
        self.composer_anchor = None;
        self.cursor = word_left_index(&self.input, self.cursor);
    }

    /// Ctrl+Shift+Left: extend the selection one word left.
    pub fn move_word_left_extend(&mut self) {
        self.begin_composer_selection();
        self.cursor = word_left_index(&self.input, self.cursor);
    }

    /// Ctrl+Right / Alt+Right: move one word right, clearing the selection.
    pub fn move_word_right(&mut self) {
        self.composer_anchor = None;
        self.cursor = word_right_index(&self.input, self.cursor);
    }

    /// Ctrl+Shift+Right: extend the selection one word right.
    pub fn move_word_right_extend(&mut self) {
        self.begin_composer_selection();
        self.cursor = word_right_index(&self.input, self.cursor);
    }

    /// Cache the composer's rendered text origin and wrapping for pointer
    /// selection/copy, refreshed on every draw.
    pub fn set_composer_geometry(
        &mut self,
        origin_x: u16,
        origin_y: u16,
        usable: usize,
        first_row: usize,
        visible_rows: usize,
    ) {
        self.composer_origin = (origin_x, origin_y);
        self.composer_usable = usable.max(1);
        self.composer_first_row = first_row;
        self.composer_visible_rows = visible_rows.max(1);
    }

    /// Map a screen cell over the composer to a character index in the draft.
    ///
    /// Every cell of the editor box belongs to the draft, not just the cells
    /// that hold letters: the prompt gutter maps to the start of its row, the
    /// empty tail after a short row maps to the end of that row, and the blank
    /// rows under the last line map to the end of the draft. A click anywhere
    /// in the input therefore places the cursor instead of falling through to
    /// the transcript behind it.
    pub fn composer_char_at_pointer(&self, x: u16, y: u16) -> Option<usize> {
        let (origin_x, origin_y) = self.composer_origin;
        let row = y.checked_sub(origin_y)? as usize;
        if row >= self.composer_visible_rows {
            return None;
        }
        let len = self.input.chars().count();
        let rows = composer_rows(&self.input, self.composer_usable);
        let absolute = self.composer_first_row + row;
        let Some((start, text)) = rows.get(absolute) else {
            // Below the last row: the nearest character is the draft's end.
            return Some(len);
        };
        let col = x.saturating_sub(origin_x) as usize;
        Some((start + col.min(text.chars().count())).min(len))
    }

    pub fn begin_composer_mouse_selection(&mut self, x: u16, y: u16) -> bool {
        let Some(pos) = self.composer_char_at_pointer(x, y) else {
            return false;
        };
        self.composer_anchor = Some(pos);
        self.cursor = pos;
        true
    }

    /// A press in the composer: place the cursor, or select the word under it
    /// when the same cell was pressed twice in a row quickly.
    ///
    /// Returns `false` when the press is outside the editor box, so the caller
    /// can hand it to the transcript behind it.
    pub fn click_composer_mouse(&mut self, x: u16, y: u16, now_ms: i64) -> bool {
        let Some(pos) = self.composer_char_at_pointer(x, y) else {
            return false;
        };
        let double = matches!(
            self.composer_last_click,
            Some((last_x, last_y, last_ms))
                if (last_x, last_y) == (x, y) && now_ms.saturating_sub(last_ms) <= DOUBLE_CLICK_MS
        );
        if double {
            let (start, end) = word_bounds(&self.input, pos);
            self.composer_anchor = Some(start);
            self.cursor = end;
            self.composer_word_selected = true;
            self.composer_last_click = None;
        } else {
            self.composer_last_click = Some((x, y, now_ms));
            self.composer_anchor = Some(pos);
            self.cursor = pos;
            self.composer_word_selected = false;
        }
        true
    }

    pub fn extend_composer_mouse_selection(&mut self, x: u16, y: u16) {
        if self.composer_anchor.is_none() {
            return;
        }
        if let Some(pos) = self.composer_char_at_pointer(x, y) {
            self.cursor = pos;
        } else if y < self.composer_origin.1 {
            self.cursor = 0;
        } else if y
            >= self
                .composer_origin
                .1
                .saturating_add(self.composer_visible_rows as u16)
        {
            self.cursor = self.input.chars().count();
        } else if x < self.composer_origin.0 {
            if let Some(pos) = self.composer_char_at_pointer(self.composer_origin.0, y) {
                self.cursor = pos;
            }
        } else if let Some(pos) = self.composer_char_at_pointer(
            self.composer_origin
                .0
                .saturating_add(self.composer_usable as u16),
            y,
        ) {
            self.cursor = pos;
        }
    }

    pub fn finish_composer_mouse_selection(&mut self) -> Option<String> {
        self.composer_anchor?;
        let text = self.selected_input();
        self.composer_anchor = None;
        self.composer_word_selected = false;
        text
    }

    /// Where a visual row lives in the content, independent of wrapping.
    /// Padding rows have no entry, so they cannot start a drag; an extension
    /// onto one resolves to the nearest text row above it.
    fn visual_key(rows: &[VisualLine], index: usize) -> Option<(usize, usize)> {
        let entry = rows.get(index)?.4?;
        let offset = rows[..index]
            .iter()
            .rev()
            .take_while(|row| row.4 == Some(entry))
            .count();
        Some((entry, offset))
    }

    fn visual_index_for_key(rows: &[VisualLine], key: (usize, usize)) -> Option<usize> {
        let mut found = None;
        let mut offset = 0;
        for (index, row) in rows.iter().enumerate() {
            if row.4 == Some(key.0) {
                if offset == key.1 {
                    return Some(index);
                }
                found = Some(index);
                offset += 1;
            }
        }
        // The entry may have lost rows (a tool run folded). Keep the selection
        // on its last surviving line rather than dropping the whole drag.
        found
    }

    /// Recompute the screen coordinates of a drag after the transcript or the
    /// wrapping changed. Called from the drawer, so the highlight follows the
    /// same passage even through a resize.
    pub(crate) fn sync_selection(&mut self, rows: &[VisualLine]) {
        self.selection_anchor = self
            .selection_anchor_key
            .and_then(|key| Self::visual_index_for_key(rows, key));
        let Some((first, last)) = self.selection_key else {
            // A click that never became a drag must not copy a single line.
            self.selection = None;
            return;
        };
        let (Some(first), Some(last)) = (
            Self::visual_index_for_key(rows, first),
            Self::visual_index_for_key(rows, last),
        ) else {
            self.reset_selection();
            return;
        };
        self.selection = Some((first.min(last), first.max(last)));
    }

    /// Start a drag on a visual line. The anchor is recorded by content so it
    /// survives a re-wrap; the screen index is kept for immediate highlighting.
    pub fn begin_selection(&mut self, line: usize) {
        let Some(key) = Self::visual_key(&self.visual_rows_cached(self.view_width), line) else {
            self.reset_selection();
            return;
        };
        self.selection_anchor_key = Some(key);
        // The drag has not covered anything yet: only an anchor exists. A
        // click without movement still ends with no selection to copy.
        self.selection_key = None;
        self.selection_anchor = Some(line);
        self.selection = None;
    }

    /// Extend the active selection to another visual line.
    pub fn extend_selection(&mut self, line: usize) {
        let Some(anchor) = self.selection_anchor_key else {
            return;
        };
        let rows = self.visual_rows_cached(self.view_width);
        // A padding row carries no entry; fall back to the closest text row.
        let key = Self::visual_key(&rows, line).or_else(|| {
            (0..line)
                .rev()
                .find_map(|index| Self::visual_key(&rows, index))
        });
        let Some(key) = key else {
            return;
        };
        self.selection_key = Some((anchor.min(key), anchor.max(key)));
        self.sync_selection(&rows);
    }

    /// Drop the drag state. Called by `/clear`, a session switch and a `/cd`
    /// retarget, where the old rows no longer exist.
    pub fn reset_selection(&mut self) {
        self.selection_anchor = None;
        self.selection = None;
        self.selection_anchor_key = None;
        self.selection_key = None;
    }

    /// Finish the drag and return selected transcript text for clipboard copy.
    pub fn finish_selection(&mut self) -> Option<String> {
        self.selection_anchor_key = None;
        let keys = self.selection_key.take()?;
        let rows = self.visual_rows_cached(self.view_width);
        let first = Self::visual_index_for_key(&rows, keys.0)?;
        let last = Self::visual_index_for_key(&rows, keys.1)?;
        self.selection = None;
        self.selection_anchor = None;
        let text = rows[first.min(last)..=first.max(last)]
            .iter()
            .map(|(_, line, _, _, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string();
        (!text.is_empty()).then_some(text)
    }

    /// Cache the home screen's visible text so mouse selection copies exactly
    /// the rows the current layout rendered, including its compact variants.
    pub fn set_home_selection_rows(&mut self, x: u16, y: u16, width: u16, rows: Vec<String>) {
        self.home_selection_origin = (x, y);
        self.home_selection_width = width;
        self.home_selection_lines = rows;
        if let Some((first, last)) = self.home_selection {
            let end = self.home_selection_lines.len().saturating_sub(1);
            if self.home_selection_lines.is_empty() {
                self.home_selection = None;
                self.home_selection_anchor = None;
            } else {
                self.home_selection = Some((first.min(end), last.min(end)));
            }
        }
    }

    /// Map a pointer within the home content pane to its rendered row.
    pub fn home_selection_line_at(&self, x: u16, y: u16) -> Option<usize> {
        let (origin_x, origin_y) = self.home_selection_origin;
        let row = y.checked_sub(origin_y)? as usize;
        (x >= origin_x
            && x < origin_x.saturating_add(self.home_selection_width)
            && row < self.home_selection_lines.len())
        .then_some(row)
    }

    pub fn extend_home_selection(&mut self, row: usize) {
        if let Some(anchor) = self.home_selection_anchor {
            let end = self.home_selection_lines.len().saturating_sub(1);
            if !self.home_selection_lines.is_empty() {
                let row = row.min(end);
                self.home_selection = Some((anchor.min(row), anchor.max(row)));
            }
        }
    }

    pub fn finish_home_selection(&mut self) -> Option<String> {
        self.home_selection_anchor = None;
        let (first, last) = self.home_selection?;
        let text = self
            .home_selection_lines
            .iter()
            .skip(first)
            .take(last.saturating_sub(first) + 1)
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        (!text.is_empty()).then_some(text)
    }

    pub fn set_rail_selection_rows(&mut self, x: u16, y: u16, width: u16, rows: Vec<String>) {
        self.rail_selection_origin = (x, y);
        self.rail_selection_width = width;
        self.rail_selection_lines = rows;
        if let Some((first, last)) = self.rail_selection {
            let end = self.rail_selection_lines.len().saturating_sub(1);
            if self.rail_selection_lines.is_empty() {
                self.rail_selection = None;
                self.rail_selection_anchor = None;
            } else {
                self.rail_selection = Some((first.min(end), last.min(end)));
            }
        }
    }

    pub fn rail_selection_line_at(&self, x: u16, y: u16) -> Option<usize> {
        let (origin_x, origin_y) = self.rail_selection_origin;
        let row = y.checked_sub(origin_y)? as usize;
        (x >= origin_x
            && x < origin_x.saturating_add(self.rail_selection_width)
            && row < self.rail_selection_lines.len())
        .then_some(row)
    }

    pub fn extend_rail_selection(&mut self, row: usize) {
        if let Some(anchor) = self.rail_selection_anchor {
            let end = self.rail_selection_lines.len().saturating_sub(1);
            if !self.rail_selection_lines.is_empty() {
                let row = row.min(end);
                self.rail_selection = Some((anchor.min(row), anchor.max(row)));
            }
        }
    }

    pub fn finish_rail_selection(&mut self) -> Option<String> {
        self.rail_selection_anchor = None;
        let (first, last) = self.rail_selection?;
        let text = self
            .rail_selection_lines
            .iter()
            .skip(first)
            .take(last.saturating_sub(first) + 1)
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        (!text.is_empty()).then_some(text)
    }

    fn cursor_byte(&self) -> usize {
        self.input
            .char_indices()
            .nth(self.cursor)
            .map(|(index, _)| index)
            .unwrap_or(self.input.len())
    }

    /// The `@…` slice before the cursor, with character indices.
    ///
    /// A `/` command owns the dropdown, so an `@` inside one is not a mention.
    /// Whitespace inside the token ends it: `@foo bar@` has no live mention at
    /// the cursor, and treating the second `@` as one would swallow the prose.
    fn mention_prefix(&self) -> Option<(usize, String, usize)> {
        let chars: Vec<char> = self.input.chars().collect();
        let end = self.cursor.min(chars.len());
        if chars.first() == Some(&'/') {
            return None;
        }
        let start = (0..end).rev().find(|index| chars[*index] == '@')?;
        let prefix: String = chars[start..end].iter().collect();
        if prefix.chars().skip(1).any(char::is_whitespace) {
            return None;
        }
        Some((start, prefix, end))
    }

    /// Re-derive the unified `@` picker from the prompt and the cursor.
    ///
    /// Called from `sync_slash`, which the composer runs after every edit, so
    /// typing `@` opens the list and each further character filters all three
    /// groups. An unchanged prefix keeps the current highlight: typing a letter
    /// is not a request to jump back to the first row of a filtered list.
    pub fn sync_mentions(&mut self, workspace_root: &Path) {
        let Some((start, prefix, end)) = self.mention_prefix() else {
            self.mentions.close();
            self.mentions.suppressed = None;
            self.sync_completion_flags();
            return;
        };

        // Once a mention has been inserted, keep the list shut until the person
        // starts a genuinely new token. Otherwise accepting `@ski` would leave
        // `@skill:agent-reach` on the line and re-open the picker over it.
        if let Some(accepted) = self.mentions.suppressed.clone() {
            if prefix.starts_with(&accepted) {
                self.mentions.active = false;
                self.mentions.rows.clear();
                self.sync_completion_flags();
                return;
            }
            self.mentions.suppressed = None;
        }

        let root_changed = self.completion.workspace_root != workspace_root;
        if self.mentions.active
            && self.mentions.prefix == prefix
            && self.mentions.end == end
            && !root_changed
        {
            self.sync_completion_flags();
            return;
        }

        let query = prefix.strip_prefix('@').unwrap_or(&prefix);
        let rows = build_mention_rows(self, workspace_root, query);
        self.mentions.active = true;
        self.mentions.prefix = prefix.clone();
        self.mentions.start = start;
        self.mentions.end = end;
        self.mentions.rows = rows;
        self.mentions.selected = 0;
        self.mentions.cycled = false;

        // The older path-completion state stays a truthful projection of the
        // file rows, so callers that still read it see the same matches.
        self.completion.prefix = prefix;
        self.completion.cursor_at_start = end;
        self.completion.workspace_root = workspace_root.to_path_buf();
        self.completion.matches = self
            .mentions
            .rows
            .iter()
            .filter(|row| row.enabled && row.kind == MentionKind::File)
            .filter_map(|row| row.name.strip_prefix('@').map(PathBuf::from))
            .collect();
        self.sync_completion_flags();
    }

    /// Tab on an `@` prefix walks the picker. The picked token goes in on
    /// Enter (or `take_input`), never on the completion key itself.
    pub fn complete_path(&mut self, workspace_root: &Path) {
        self.completion.workspace_root = workspace_root.to_path_buf();
        self.sync_mentions(workspace_root);
        if self.mentions.is_open() {
            self.mentions.select_relative(1);
        }
    }

}
