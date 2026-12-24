impl App {
    /// Set the default transcript detail and persist it under `[ui] detail`.
    pub fn set_detail_mode(&mut self, mode: DetailMode) -> bool {
        self.detail_mode = mode;
        self.touch_visual();
        self.config.ui.get_or_insert_default().detail = Some(mode.as_str().to_string());
        self.config.save(&self.config_path).is_ok()
    }

    /// The current turn's evidence summary for the Case File rail. Only real
    /// facts from this turn's entries are printed; an absent section is omitted
    /// rather than rendered as a zero.
    pub fn dossier_lines(&self, width: usize) -> Vec<String> {
        if self.entries.is_empty() {
            return vec!["no turn yet".to_string()];
        }
        let (start, end) = self.turn_range(self.entries.len() - 1);
        let turn_entries = &self.entries[start..end];
        let thinking: Vec<&Entry> = turn_entries
            .iter()
            .filter(|entry| entry.role == EntryRole::Thinking)
            .collect();
        let work: Vec<&Entry> = turn_entries
            .iter()
            .filter(|entry| Self::is_work_role(entry.role))
            .collect();
        let live = turn_entries
            .iter()
            .any(|entry| entry.live || entry.role == EntryRole::Tool);
        let mut lines = Vec::new();
        let turn_line = if live || self.busy {
            let started = if self.turn_started_ms > 0 {
                self.turn_started_ms
            } else {
                turn_entries
                    .iter()
                    .filter(|entry| entry.at_ms > 0)
                    .map(|entry| entry.at_ms)
                    .min()
                    .unwrap_or_else(crate::session::now_ms)
            };
            let elapsed = (crate::session::now_ms() - started).max(0);
            format!("Turn · working · {}", thinking_duration(elapsed))
        } else {
            "Turn · settled".to_string()
        };
        lines.push(turn_line);
        if !thinking.is_empty() {
            let live_mark = if thinking.iter().any(|entry| entry.live) {
                " · live"
            } else {
                ""
            };
            lines.push(format!(
                "Reasoning · {} {}{live_mark}",
                thinking.len(),
                plural(thinking.len(), "phase")
            ));
        }
        if !work.is_empty() {
            let failed = work
                .iter()
                .filter(|entry| entry.role == EntryRole::ToolFailed)
                .count();
            let interrupted = work
                .iter()
                .filter(|entry| entry.role == EntryRole::ToolInterrupted)
                .count();
            let mut detail = format!("Work · {} {}", work.len(), plural(work.len(), "step"));
            if failed > 0 {
                detail.push_str(&format!(" · {failed} failed"));
            }
            if interrupted > 0 {
                detail.push_str(&format!(" · {interrupted} interrupted"));
            }
            lines.push(detail);
        }
        // Files touched in this turn, with honest added/removed line counts
        // from the payload the calls carried.
        let mut files: Vec<(String, usize, usize)> = Vec::new();
        for entry in &work {
            let Some(card) = &entry.card else { continue };
            match card {
                ToolCard::Edit { path, old, new, .. } => {
                    let added = new.lines().count();
                    let removed = old.lines().count();
                    if let Some(row) = files.iter_mut().find(|(known, _, _)| known == path) {
                        row.1 += added;
                        row.2 += removed;
                    } else {
                        files.push((path.clone(), added, removed));
                    }
                }
                ToolCard::Write { path, new, .. } => {
                    let added = new.lines().count();
                    if let Some(row) = files.iter_mut().find(|(known, _, _)| known == path) {
                        row.1 += added;
                    } else {
                        files.push((path.clone(), added, 0));
                    }
                }
                _ => {}
            }
        }
        if !files.is_empty() {
            lines.push(format!("Files · {} changed", files.len()));
            for (path, added, removed) in files.iter().take(4) {
                let shown = crate::output::ellipsize(path, width.saturating_sub(10).max(8));
                lines.push(format!("  {shown} +{added} -{removed}"));
            }
            if files.len() > 4 {
                lines.push(format!("  +{} more files", files.len() - 4));
            }
        }
        let shell: Vec<&ToolCard> = work
            .iter()
            .filter_map(|entry| match &entry.card {
                Some(card @ ToolCard::Shell { .. }) => Some(card),
                _ => None,
            })
            .collect();
        if !shell.is_empty() {
            let mut passed = 0usize;
            let mut failed = 0usize;
            for card in &shell {
                if let ToolCard::Shell { ok, .. } = card {
                    if *ok {
                        passed += 1;
                    } else {
                        failed += 1;
                    }
                }
            }
            let mut text = format!("Checks · {passed} passed");
            if failed > 0 {
                text.push_str(&format!(" · {failed} failed"));
            }
            lines.push(text);
        }
        // Vault / memory calls are named only when they happened.
        let mut memory_total = 0usize;
        let mut beliefs = 0usize;
        for entry in &work {
            let name = entry
                .tool_name
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if name.starts_with("vault_") || name.starts_with("mem_") {
                memory_total += 1;
                if name.contains("remember")
                    || name.contains("add_fact")
                    || name.contains("supersede")
                    || name.contains("forget")
                    || name.contains("correct")
                {
                    beliefs += 1;
                }
            }
        }
        if beliefs > 0 {
            lines.push(format!("Beliefs · {beliefs} updated"));
        }
        let lookups = memory_total.saturating_sub(beliefs);
        if lookups > 0 {
            lines.push(format!("Memory · {lookups} lookups"));
        }
        if let (Some(used), Some(window)) = (self.context_window_used, self.context_window_size)
            && window > 0
        {
            let pct = ((used as f64 / window as f64) * 100.0).round().min(100.0) as usize;
            lines.push(format!(
                "Context · {pct}% · {}/{}",
                compact_tokens(used),
                compact_tokens(window)
            ));
        } else if let Some(used) = self.context_window_used {
            lines.push(format!("Context · {} used", compact_tokens(used)));
        }
        lines
            .into_iter()
            .map(|line| crate::output::ellipsize(&line, width.max(1)))
            .collect()
    }

    /// The full unfurled transcript for the pager: every entry's text, tool
    /// detail, reasoning body and evidence footer, regardless of collapse.
    pub fn transcript_pager_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for entry in &self.entries {
            let marker = match entry.role {
                EntryRole::User => "›",
                EntryRole::Answer => "◆",
                EntryRole::Thinking => "◇",
                EntryRole::Error => "✗",
                EntryRole::Info => "·",
                EntryRole::Agent => "↳",
                EntryRole::Compaction => "▣",
                EntryRole::Tool
                | EntryRole::ToolDone
                | EntryRole::ToolFailed
                | EntryRole::ToolInterrupted => "•",
            };
            let mut first = true;
            for line in entry.text.lines() {
                if first {
                    out.push(format!("{marker} {line}"));
                    first = false;
                } else {
                    out.push(format!("  {line}"));
                }
            }
            if entry.text.is_empty() {
                out.push(marker.to_string());
            }
            if let Some(detail) = &entry.tool_detail {
                for line in detail.lines() {
                    out.push(format!("  │ {line}"));
                }
            }
            if let Some(stats) = &entry.stats {
                out.push(format!("  {stats}"));
            }
        }
        out
    }

    /// The present-tense label of the call the turn is waiting on, when there
    /// is one: the status row names the work, not the tool's function. This is
    /// the same producer the folded transcript row uses, so the two can never
    /// describe one call in two tenses.
    pub fn live_tool_label(&self) -> Option<String> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.live && entry.role == EntryRole::Tool)
            .map(live_call_label)
            .filter(|label| !label.is_empty())
    }

    /// Whether a settled delegation or compaction row is still playing its
    /// brief finish shimmer, so the frame clock keeps ticking for it.
    pub(crate) fn finish_pulse_active(entry: &Entry) -> bool {
        if !matches!(entry.role, EntryRole::Agent | EntryRole::Compaction) || entry.live {
            return false;
        }
        let Some(duration) = entry.duration_ms else {
            return false;
        };
        let finished = entry.at_ms.saturating_add(duration);
        let since = crate::session::now_ms().saturating_sub(finished);
        (0..=crate::motion::AGENT_FINISH_ANIMATION.as_millis() as i64).contains(&since)
    }

    /// The waveform for the live output, shifted to the present so a paused
    /// stream visibly decays instead of freezing on its last frame.
    pub fn live_wave(&self) -> String {
        if self.stream_wave_at == 0 {
            return String::new();
        }
        let now = crate::session::now_ms();
        let step = bucket_ms();
        let since = (now - self.stream_wave_at).max(0);
        let gap = (since / step).clamp(0, self.stream_wave.len() as i64);
        let mut shifted = self.stream_wave;
        for _ in 0..gap {
            shifted.rotate_left(1);
            let last = shifted.len() - 1;
            shifted[last] = 0;
        }
        // The bucket the clock is inside has already begun to age: decay is
        // continuous, so the bar falls between frames instead of stepping down
        // only when the next bucket opens.
        let newest_age = std::time::Duration::from_millis(since.rem_euclid(step) as u64);
        crate::motion::waveform_aged(&shifted, newest_age, self.motion.enabled)
    }

    /// Whether an entry has a detail body the transcript can open.
    fn is_detail(entry: &Entry) -> bool {
        entry.role == EntryRole::Thinking
            || (entry.tool_call_id.is_some()
                && entry.tool_detail.is_some()
                && matches!(
                    entry.role,
                    EntryRole::Tool
                        | EntryRole::ToolDone
                        | EntryRole::ToolFailed
                        | EntryRole::ToolInterrupted
                ))
    }

    /// Activate a click target recorded by the drawer.
    pub fn activate_detail_target(&mut self, target: DetailTarget) -> bool {
        if self.detail_mode == DetailMode::Focus {
            match target {
                DetailTarget::ThinkingGroup(index) => {
                    self.detail_mode = DetailMode::Calm;
                    for entry_index in self.turn_group_indices(index, TurnGroupKind::Thinking) {
                        if let Some(entry) = self.entries.get_mut(entry_index) {
                            entry.expanded = true;
                        }
                    }
                    self.touch_visual();
                    return true;
                }
                DetailTarget::WorkGroup(index) => {
                    self.detail_mode = DetailMode::Calm;
                    for entry_index in self.turn_group_indices(index, TurnGroupKind::Work) {
                        if let Some(entry) = self.entries.get_mut(entry_index) {
                            entry.group_expanded = true;
                            entry.group_touched = true;
                        }
                    }
                    self.touch_visual();
                    return true;
                }
                _ => {}
            }
        }
        match target {
            DetailTarget::Entry(index) => self.toggle_detail(index),
            DetailTarget::ThinkingGroup(index) => {
                self.toggle_thinking_group(index);
                true
            }
            DetailTarget::WorkGroup(index) => {
                self.toggle_work_group(index);
                true
            }
            DetailTarget::Evidence(index) => {
                let subject = self.turn_subject(index);
                let detail = self
                    .entries
                    .get(index)
                    .and_then(|entry| entry.turn_detail.clone());
                crate::tui::overlays::present(
                    self,
                    Box::new(
                        crate::tui::overlays::EvidenceOverlay::with_subject(subject)
                            .with_turn_detail(detail),
                    ),
                );
                true
            }
        }
    }

    /// Expand or collapse one row, addressed by its transcript index. This is
    /// what a click on a historical header uses; `toggle_thinking` is only the
    /// keyboard shortcut for the newest one.
    pub fn toggle_detail(&mut self, index: usize) -> bool {
        let Some(role) = self.entries.get(index).map(|entry| entry.role) else {
            return false;
        };
        if role == EntryRole::Thinking {
            self.toggle_thinking_group(index);
            return true;
        }
        if role == EntryRole::Compaction {
            if let Some(entry) = self.entries.get_mut(index) {
                entry.expanded = !entry.expanded;
            }
            self.touch_visual();
            return true;
        }
        if role == EntryRole::Agent {
            if let Some(entry) = self.entries.get_mut(index) {
                entry.expanded = !entry.expanded;
            }
            self.touch_visual();
            return true;
        }
        if Self::is_work_role(role) {
            let group = self.turn_group_indices(index, TurnGroupKind::Work);
            let Some(&first) = group.first() else {
                return false;
            };
            // A collapsed turn summary opens the whole group first; once it
            // is open, a click on a row opens that row's own detail/card.
            if !self.entries[first].group_expanded {
                self.toggle_work_group(first);
                return true;
            }
            if self.tool_cards
                && self
                    .entries
                    .get(index)
                    .is_some_and(|entry| entry.card.is_some())
            {
                self.toggle_tool_card(index);
                return true;
            }
            let Some(entry) = self
                .entries
                .get_mut(index)
                .filter(|entry| Self::is_detail(entry))
            else {
                return true;
            };
            entry.expanded = !entry.expanded;
            self.touch_visual();
            return true;
        }
        false
    }

    /// Expand every detail in the transcript, or collapse them all when at
    /// least one is already open. This is the keyboard path to history that
    /// the newest-row shortcut cannot reach.
    pub fn toggle_all_details(&mut self) {
        let open = self
            .entries
            .iter()
            .any(|entry| entry.expanded || entry.group_expanded);
        let mut changed = false;
        for entry in &mut self.entries {
            if entry.role == EntryRole::Thinking
                || Self::is_detail(entry)
                || Self::is_work_role(entry.role)
                || entry.card.is_some()
            {
                entry.expanded = !open;
                entry.group_expanded = !open;
                if Self::is_work_role(entry.role) {
                    entry.group_touched = true;
                }
                changed = true;
            }
        }
        if changed {
            self.touch_visual();
        }
    }

    /// True while a new turn is being composed: any draft is kept, but offers
    /// from the previous answer must not hijack a line the person started.
    pub fn follow_ups_visible(&self) -> bool {
        !self.follow_ups.is_empty()
            && !self.busy
            && self.input.is_empty()
            && !self.slash.is_open()
            && !self.mentions.is_open()
            && self.approval.is_none()
            && self.pending_shell.is_none()
            && self.pending_consent.is_none()
    }

    /// Ctrl+U: delete from the start of the current input line to the cursor.
    pub fn delete_to_line_start(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        let end = self.cursor.min(chars.len());
        let start = chars[..end]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        if start == end {
            return;
        }
        self.record_input_undo();
        self.delete_input_range(start, end);
        self.composer_anchor = None;
    }

    /// Ctrl+K: delete from the cursor to the end of the current input line.
    pub fn delete_to_line_end(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        let start = self.cursor.min(chars.len());
        let end = chars[start..]
            .iter()
            .position(|&ch| ch == '\n')
            .map(|index| start + index)
            .unwrap_or(chars.len());
        if start == end {
            // At a line boundary delete the newline itself so Ctrl+K keeps
            // moving through a multi-line draft.
            if start < chars.len() && chars[start] == '\n' {
                self.record_input_undo();
                self.delete_input_range(start, start + 1);
                self.composer_anchor = None;
            }
            return;
        }
        self.record_input_undo();
        self.delete_input_range(start, end);
        self.composer_anchor = None;
    }

    /// Home: start of the current composer line.
    pub fn move_line_home(&mut self) {
        self.composer_anchor = None;
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        self.cursor = chars[..cursor]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0);
    }

    /// Shift+Home: select to the start of the current line.
    pub fn move_line_home_extend(&mut self) {
        self.begin_composer_selection();
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        self.cursor = chars[..cursor]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0);
    }

    /// End: end of the current composer line.
    pub fn move_line_end(&mut self) {
        self.composer_anchor = None;
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        self.cursor = chars[cursor..]
            .iter()
            .position(|&ch| ch == '\n')
            .map(|index| cursor + index)
            .unwrap_or(chars.len());
    }

    /// Shift+End: select to the end of the current line.
    pub fn move_line_end_extend(&mut self) {
        self.begin_composer_selection();
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        self.cursor = chars[cursor..]
            .iter()
            .position(|&ch| ch == '\n')
            .map(|index| cursor + index)
            .unwrap_or(chars.len());
    }

    /// Move the cursor to the same column on the previous input line.
    ///
    /// Columns are characters from the line start, so the caret stays where
    /// the eye expects it across a newline; a shorter target line puts it at
    /// its end. Returns false on the first line, where the caller hands Up to
    /// prompt history. Never edits the text and never submits it.
    pub fn move_line_up(&mut self) -> bool {
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        let line_start = chars[..cursor]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        if line_start == 0 {
            return false;
        }
        let prev_end = line_start - 1;
        let prev_start = chars[..prev_end]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        let column = cursor - line_start;
        let prev_len = prev_end - prev_start;
        self.cursor = prev_start + column.min(prev_len);
        true
    }

    /// Move the cursor to the same column on the next input line.
    ///
    /// Returns false on the last line, where the caller hands Down to prompt
    /// history (forward through it, or back to the draft being edited). Never
    /// edits the text and never submits it.
    pub fn move_line_down(&mut self) -> bool {
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        let line_start = chars[..cursor]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        let Some(newline) = chars[cursor..]
            .iter()
            .position(|&ch| ch == '\n')
            .map(|index| cursor + index)
        else {
            return false;
        };
        let next_start = newline + 1;
        let next_len = chars[next_start..]
            .iter()
            .position(|&ch| ch == '\n')
            .unwrap_or(chars.len() - next_start);
        let column = cursor - line_start;
        self.cursor = next_start + column.min(next_len);
        true
    }

    /// Shift+Up: extend the selection to the same column on the previous line
    /// (or to the start of the draft from the first line).
    pub fn move_line_up_extend(&mut self) {
        self.begin_composer_selection();
        if !self.move_line_up() {
            self.cursor = 0;
        }
    }

    /// Shift+Down: extend the selection to the same column on the next line
    /// (or to the end of the draft from the last line).
    pub fn move_line_down_extend(&mut self) {
        self.begin_composer_selection();
        if !self.move_line_down() {
            self.cursor = self.input.chars().count();
        }
    }

    /// Resolve a terminal row to an absolute visual-line index in the current
    /// viewport. The transcript's first row is `transcript_origin_y`, not a
    /// hard-coded one: a narrow window drops the header.
    pub fn visual_line_at_pointer(&self, row: u16) -> Option<usize> {
        let offset = row.checked_sub(self.transcript_origin_y)? as usize;
        if offset >= self.view_height {
            return None;
        }
        let line = self.scroll.saturating_add(offset);
        (line < self.visual_rows_cached(self.view_width).len()).then_some(line)
    }

    /// Apply the draw-time scroll rule: following pins to the exact last page,
    /// otherwise the offset is clamped to what still exists. Every path that
    /// can change the row count or the viewport goes through this, so a resize,
    /// a new turn, `/clear`, a session switch and `/cd` cannot leave an offset
    /// pointing past the end.
    pub fn clamp_scroll(&mut self) {
        let max = self.max_scroll();
        if self.follow {
            self.scroll = max;
        } else {
            self.scroll = self.scroll.min(max);
        }
    }

    /// The last scroll offset that still shows content. Uses the cached rows,
    /// so even the footer's percentage and a wheel notch are O(1) on an idle
    /// frame rather than a full re-wrap.
    pub fn max_scroll(&self) -> usize {
        self.visual_rows_cached(self.view_width)
            .len()
            .saturating_sub(self.view_height.max(1))
    }

    /// Remember the viewport measured during the last draw.
    pub fn set_viewport(&mut self, width: usize, height: usize) {
        self.view_width = width.max(1);
        self.view_height = height.max(1);
    }

    /// The wrapped transcript, one entry possibly spanning many lines.
    ///
    /// Wrapping here rather than in the widget is what makes scrolling exact:
    /// the offset is in visual lines, so `PgUp` moves by a screen and the last
    /// page is not an estimate.
    /// One rendered transcript line: its role, its text, and whether it opens
    /// its entry (the thinking header, for instance, is the only line a
    /// collapsed block has).
    pub fn visual_lines(
        &self,
        width: usize,
    ) -> Vec<(EntryRole, ratatui::text::Line<'static>, bool, Option<usize>)> {
        self.visual_rows_cached(width)
            .iter()
            .map(|(role, line, header, follow, _entry, _target)| {
                (*role, line.clone(), *header, *follow)
            })
            .collect()
    }

    /// The wrapped transcript, cached by `(fingerprint, width)`. An idle frame
    /// gets the same `Rc` back instead of re-wrapping every row.
    pub(crate) fn visual_rows_cached(&self, width: usize) -> std::rc::Rc<Vec<VisualLine>> {
        let width = width.max(1);
        let fingerprint = self.visual_fingerprint();
        if let Some((cached_key, cached_width, rows)) = self.visual_cache.borrow().as_ref()
            && *cached_key == fingerprint
            && *cached_width == width
        {
            return std::rc::Rc::clone(rows);
        }
        let rows = std::rc::Rc::new(self.build_visual_lines(width));
        *self.visual_cache.borrow_mut() = Some((fingerprint, width, std::rc::Rc::clone(&rows)));
        rows
    }

    /// The transcript plus the entry each row came from, for hit-testing a
    /// historical header. The public four-tuple stays the stable view for
    /// tests and the drawing code that does not need the index.
    pub fn visual_lines_with_entries(&self, width: usize) -> Vec<VisualLine> {
        (*self.visual_rows_cached(width)).clone()
    }

}
