impl App {
    pub fn notify(&mut self, message: impl Into<String>, duration: std::time::Duration) {
        self.notification = Some((message.into(), std::time::Instant::now() + duration));
    }

    /// Approximate output tokens for the turn in flight: streamed answer and
    /// reasoning characters divided by four. It is labelled with `~` where it
    /// is shown, because a character count is not a provider token count.
    pub fn live_output_tokens(&self) -> u64 {
        let chars: usize = self
            .entries
            .iter()
            .filter(|entry| {
                entry.at_ms >= self.turn_started_ms
                    && matches!(entry.role, EntryRole::Answer | EntryRole::Thinking)
            })
            .map(|entry| entry.text.chars().count())
            .sum();
        (chars.div_ceil(4)) as u64
    }

    /// One streamed reasoning piece: the turn's thinking block. It starts
    /// collapsed — the header plus a three-line tail — because a reasoning
    /// block that is fully expanded while it streams pushes the answer off
    /// the screen, and every agent's users have asked for the smaller one.
    /// `ctrl-r` opens the full reasoning block.
    pub fn append_reasoning_delta(&mut self, piece: &str) {
        let index = match self.stream_think {
            Some(index) if index < self.entries.len() => index,
            _ => {
                let entry = Entry {
                    role: EntryRole::Thinking,
                    text: String::new(),
                    at_ms: crate::session::now_ms(),
                    live: true,
                    expanded: false,
                    group_expanded: false,
                    group_touched: false,
                    agent_failed: false,
                    agent_run_id: None,
                    duration_ms: None,
                    stats: None,
                    turn_detail: None,
                    tool_call_id: None,
                    tool_detail: None,
                    tool_name: None,
                    card: None,
                    follow_ups: Vec::new(),
                };
                // If reasoning arrives after its answer delta, put it before
                // that phase's answer. Before the first tool this is the first
                // answer segment; after a tool it is the current segment, so a
                // later reasoning phase cannot jump above earlier work.
                let anchor = if let Some(boundary) = self.stream_reasoning_boundary {
                    self.stream_answer.filter(|answer| *answer >= boundary)
                } else {
                    self.stream_answer_first
                };
                let index = if let Some(anchor) = anchor.filter(|i| *i < self.entries.len()) {
                    self.entries.insert(anchor, entry);
                    for position in [&mut self.stream_answer, &mut self.stream_answer_first]
                        .into_iter()
                        .flatten()
                    {
                        if *position >= anchor {
                            *position += 1;
                        }
                    }
                    anchor
                } else {
                    self.entries.push(entry);
                    self.entries.len() - 1
                };
                self.stream_think = Some(index);
                index
            }
        };
        if let Some(entry) = self.entries.get_mut(index) {
            entry.text.push_str(piece);
        }
        self.touch_visual();
        self.note_stream(piece.chars().count());
    }

    /// Whether anything on screen is moving, so the run loop can poll at the
    /// frame cadence instead of the idle one.
    pub fn animating(&self) -> bool {
        self.busy
            || self.graph_index.live().is_some()
            || self.running_verb.is_some()
            || self.entries.iter().any(Self::finish_pulse_active)
    }

    /// Tool rows that belong to a turn's Work summary.
    pub fn is_work_role(role: EntryRole) -> bool {
        matches!(
            role,
            EntryRole::Tool
                | EntryRole::ToolDone
                | EntryRole::ToolFailed
                | EntryRole::ToolInterrupted
        )
    }

    /// Reasoning has stopped. Freeze its real duration and stop the live tail;
    /// a header that says “Thought for 4s” must not read the clock again on
    /// every later frame.
    ///
    /// It deliberately does **not** clear `expanded`. The block is born
    /// collapsed, so the default needs no enforcement — and forcing it here
    /// meant a person who opened the reasoning mid-turn had it slammed shut by
    /// the next token. A default that fights the one gesture meant to override
    /// it is not a default, it is a bug.
    pub fn finish_reasoning(&mut self) {
        if let Some(index) = self.stream_think
            && let Some(entry) = self.entries.get_mut(index)
        {
            if entry.live && entry.duration_ms.is_none() {
                entry.duration_ms = Some(crate::session::now_ms().saturating_sub(entry.at_ms));
            }
            entry.live = false;
            self.touch_visual();
        }
    }

    /// Leave the reasoning of this turn open.
    ///
    /// A turn that ended without an answer — failed, stopped, cancelled — has
    /// no artifact to explain it, and the reasoning is then the only record of
    /// what the model was doing. Collapsing it would hide the one piece of
    /// evidence the person needs, which is exactly where an auditable agent
    /// differs from a chat window.
    pub fn reveal_reasoning(&mut self) {
        let from = self.turn_started_ms;
        if let Some(index) = self
            .entries
            .iter()
            .rposition(|entry| entry.role == EntryRole::Thinking && entry.at_ms >= from)
        {
            let indices = self.turn_group_indices(index, TurnGroupKind::Thinking);
            for entry_index in indices {
                if let Some(entry) = self.entries.get_mut(entry_index) {
                    entry.expanded = true;
                }
            }
            self.touch_visual();
        }
    }

    /// Fill the composer with a follow-up prompt as an editable draft.
    ///
    /// No submit: the person presses Enter when they are ready. Reaching here
    /// by click or key never sends on their behalf. The draft is recorded in
    /// history so Up still walks exactly what was offered, and the buttons are
    /// dismissed because the question they answer is now on the line.
    /// Choose a follow-up button. A suggestion fills an editable draft; a
    /// clarification option is a complete answer, so it is sent the way a typed
    /// line is sent and the person never has to type it out.
    pub fn activate_follow_up(&mut self, index: usize) -> bool {
        let Some(item) = self
            .follow_ups
            .first()
            .and_then(|(_, items)| items.get(index))
            .cloned()
        else {
            return false;
        };
        self.fill_follow_up(item.prompt.clone());
        if item.submit {
            self.pending_submit = true;
        }
        true
    }

    pub fn fill_follow_up(&mut self, prompt: String) {
        self.input = prompt;
        self.cursor = self.input.chars().count();
        self.clear_follow_ups();
        self.sync_slash();
    }

    /// Copy the prompt of the follow-up currently focused by the keyboard.
    pub fn focused_follow_up(&self) -> Option<String> {
        let index = self.follow_up_focus?;
        self.follow_ups
            .first()
            .and_then(|(_, items)| items.get(index))
            .map(|item| item.prompt.clone())
    }

    /// Move the keyboard focus among visible follow-up buttons.
    pub fn focus_follow_up_relative(&mut self, delta: isize) {
        let len = self
            .follow_ups
            .first()
            .map(|(_, items)| items.len())
            .unwrap_or(0);
        if len == 0 {
            return;
        }
        // With no focus yet, Down enters at the first button and Up wraps to
        // the last. Both are reversible with the opposite key.
        let current = self
            .follow_up_focus
            .map(|i| i as isize)
            .unwrap_or(if delta > 0 { -1 } else { 0 });
        let next = (current + delta).rem_euclid(len as isize) as usize;
        self.follow_up_focus = Some(next);
        self.touch_visual();
    }

    /// Whether the brief owns the transcript area: on an empty session, or
    /// after `/home`.
    pub fn home_showing(&self) -> bool {
        self.home.is_some() && (self.entries.is_empty() || self.home_visible)
    }

    /// Cursor positions the brief may occupy, in reading order: the team rows
    /// that open something, then the `suggested` steps that can run.
    fn home_positions(&self) -> Vec<usize> {
        let Some(home) = &self.home else {
            return Vec::new();
        };
        let base = home.team_actions();
        let mut positions: Vec<usize> = (0..base).collect();
        positions.extend(
            (0..home.steps.len())
                .filter(|index| home.steps[*index].runnable)
                .map(|index| base + index),
        );
        positions
    }

    /// Move the selection by `delta` rows, wrapping at both ends.
    ///
    /// Wrapping rather than clamping is deliberate: the list is three rows and
    /// the top row is the recommended one, so the fast way back to it is one
    /// key, not three.
    pub fn home_move(&mut self, delta: i32) {
        let positions = self.home_positions();
        if positions.is_empty() {
            return;
        }
        let Some(position) = positions
            .iter()
            .position(|index| *index == self.home_cursor)
        else {
            self.home_cursor = positions[0];
            return;
        };
        let len = positions.len() as i64;
        let next = (position as i64 + delta as i64).rem_euclid(len) as usize;
        self.home_cursor = positions[next];
    }

    /// Jump to step `index` (1-based, as it is printed) if it is runnable.
    pub fn home_jump(&mut self, index: usize) {
        if let Some(home) = &self.home {
            let step = index.saturating_sub(1);
            if home.steps.get(step).is_some_and(|step| step.runnable) {
                // Numbers keep addressing `suggested`: a team row has no chip,
                // so pressing one must never land on a row the screen did not
                // number.
                self.home_cursor = home.team_actions() + step;
            }
        }
    }

    /// The command under the selection, ready to be put in the prompt.
    pub fn home_command(&self) -> Option<String> {
        let home = self.home.as_ref()?;
        let base = home.team_actions();
        if self.home_cursor < base {
            return home.team_at(self.home_cursor)?.command.clone();
        }
        let step = home.steps.get(self.home_cursor - base)?;
        step.runnable.then(|| step.command.clone())
    }

    /// The prompt line `tab` writes: the command and a trailing space, so an
    /// argument can be typed without reaching for the arrow keys.
    pub fn home_draft(&self) -> Option<String> {
        Some(format!("{} ", self.home_command()?))
    }

    /// Focus one rail: 0 transcript, 1 context, 2 tasks, 3 diff.
    ///
    /// `pane_layout` is 0 while no rail is focused and 1 once one is, so a key
    /// that only navigates does not silently change the frame on a narrow
    /// terminal.
    pub fn focus_pane(&mut self, pane: u8) {
        self.active_pane = pane.min(3);
        self.pane_layout = if self.active_pane == 0 { 0 } else { 1 };
    }

    /// Tab / Shift+Tab: move through transcript, context, tasks, diff and wrap.
    pub fn cycle_pane(&mut self, forward: bool) {
        let next = if forward {
            (self.active_pane + 1) % 4
        } else {
            (self.active_pane + 3) % 4
        };
        self.focus_pane(next);
    }

    /// Whether this screen knows a signed-in account. `account` is seeded
    /// from the credential store at launch and set again at the login success
    /// site, so it is the TUI's own answer and needs no keyring read here.
    pub fn signed_in(&self) -> bool {
        self.account.is_some()
    }

    /// Put a line in the composer as an editable draft. Never sends it.
    ///
    /// The Vault surface acts by handing over the command its action would run;
    /// this is where that line lands. The offers under the last answer no
    /// longer describe a draft being written, so they leave the screen.
    pub fn draft(&mut self, line: impl Into<String>) {
        self.input = line.into();
        self.cursor = self.input.chars().count();
        self.composer_anchor = None;
        self.sync_slash();
        self.clear_follow_ups();
    }

    /// Insert one character at the cursor, replacing any selection.
    pub fn insert_char(&mut self, ch: char) {
        self.record_input_undo();
        if let Some((start, end)) = self.composer_selection_range() {
            self.delete_input_range(start, end);
            self.cursor = start;
        }
        self.composer_anchor = None;
        let byte = self.cursor_byte();
        self.input.insert(byte, ch);
        self.cursor += 1;
        // Typing is the person taking over: the offers from the last answer no
        // longer describe the line being written, so they leave the screen.
        if !self.input.is_empty() && !self.follow_ups.is_empty() {
            self.clear_follow_ups();
        }
    }

    /// Delete the selection, or the character before the cursor.
    pub fn backspace(&mut self) {
        if let Some((start, end)) = self.composer_selection_range() {
            self.record_input_undo();
            self.delete_input_range(start, end);
            self.composer_anchor = None;
            return;
        }
        if self.cursor == 0 {
            return;
        }
        self.record_input_undo();
        let end = self.cursor_byte();
        let start = self
            .input
            .char_indices()
            .nth(self.cursor - 1)
            .map(|(index, _)| index)
            .unwrap_or(0);
        self.input.replace_range(start..end, "");
        self.cursor -= 1;
        self.composer_anchor = None;
    }

    /// Delete the selection, or the character at the cursor.
    pub fn delete(&mut self) {
        if let Some((start, end)) = self.composer_selection_range() {
            self.record_input_undo();
            self.delete_input_range(start, end);
            self.composer_anchor = None;
            return;
        }
        if self.cursor >= self.input.chars().count() {
            return;
        }
        self.record_input_undo();
        let start = self.cursor_byte();
        let end = self
            .input
            .char_indices()
            .nth(self.cursor + 1)
            .map(|(index, _)| index)
            .unwrap_or(self.input.len());
        self.input.replace_range(start..end, "");
        self.composer_anchor = None;
    }

    /// One character left; collapses an active selection to its start.
    pub fn move_left(&mut self) {
        if let Some((start, _)) = self.composer_selection_range() {
            self.cursor = start;
            self.composer_anchor = None;
            return;
        }
        self.cursor = self.cursor.saturating_sub(1);
        self.composer_anchor = None;
    }

    /// Shift+Left: extend the selection one character left.
    pub fn move_left_extend(&mut self) {
        self.begin_composer_selection();
        self.cursor = self.cursor.saturating_sub(1);
    }

    /// One character right; collapses an active selection to its end.
    pub fn move_right(&mut self) {
        if let Some((_, end)) = self.composer_selection_range() {
            self.cursor = end;
            self.composer_anchor = None;
            return;
        }
        if self.cursor < self.input.chars().count() {
            self.cursor += 1;
        }
        self.composer_anchor = None;
    }

    /// Shift+Right: extend the selection one character right.
    pub fn move_right_extend(&mut self) {
        self.begin_composer_selection();
        if self.cursor < self.input.chars().count() {
            self.cursor += 1;
        }
    }

    /// Start of the input.
    pub fn move_home(&mut self) {
        self.cursor = 0;
        self.composer_anchor = None;
    }

    /// Shift+Home: select from the cursor to the start.
    pub fn move_home_extend(&mut self) {
        self.begin_composer_selection();
        self.cursor = 0;
    }

    /// End of the input.
    pub fn move_end(&mut self) {
        self.cursor = self.input.chars().count();
        self.composer_anchor = None;
    }

    /// Shift+End: select from the cursor to the end.
    pub fn move_end_extend(&mut self) {
        self.begin_composer_selection();
        self.cursor = self.input.chars().count();
    }

    /// Scroll up one page and stop following.
    pub fn page_up(&mut self) {
        self.follow = false;
        self.scroll = self.scroll.saturating_sub(self.view_height.max(1));
    }

    /// Scroll to the oldest line. Plain `Home` owns the transcript; `ctrl-a`
    /// still moves the composer cursor to the start of its line.
    pub fn to_top(&mut self) {
        self.scroll = 0;
        self.follow = false;
    }

    /// Move the transcript by one wheel notch.
    ///
    /// A touchpad sends a stream of these, so the step is small enough that one
    /// flick is not a page. Scrolling up stops following — a view that jumps
    /// back to the newest line the moment an answer lands cannot be read — and
    /// scrolling to the end resumes it, exactly as `page_down` does.
    pub fn wheel(&mut self, lines: usize, up: bool) {
        let step = lines.max(1);
        if up {
            self.follow = false;
            self.scroll = self.scroll.saturating_sub(step);
            return;
        }
        self.scroll = self.scroll.saturating_add(step);
        if self.scroll >= self.max_scroll() {
            self.to_bottom();
        }
    }

    /// Scroll down one page; reaching the end resumes following.
    pub fn page_down(&mut self) {
        self.scroll = self.scroll.saturating_add(self.view_height.max(1));
        if self.scroll >= self.max_scroll() {
            self.to_bottom();
        }
    }

    /// Snap to the newest line.
    pub fn to_bottom(&mut self) {
        self.scroll = self.max_scroll();
        self.follow = true;
    }

    /// Mark the rendered transcript as changed. Every writer of visual state
    /// calls this; the cache key also folds in a cheap fingerprint, so a direct
    /// field write cannot leave a stale frame on screen.
    pub(crate) fn touch_visual(&mut self) {
        self.visual_revision = self.visual_revision.wrapping_add(1);
    }

    /// Cheap cache key. The revision is the primary signal; the fingerprint is
    /// a safety net for state that is written directly (a config load, a test,
    /// an overlay) and deliberately bypasses `touch_visual`. It reads only
    /// lengths and flags — no allocation, no wrapping, no formatting.
    fn visual_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.visual_revision.hash(&mut hash);
        (self.thinking_view as u8).hash(&mut hash);
        (self.detail_mode as u8).hash(&mut hash);
        self.tool_cards.hash(&mut hash);
        // Set/map iteration order is not stable, so fold contents in as a
        // xor of per-item hashes: order-free, and a changed card state
        // still changes the key.
        let mut folded = 0u64;
        for index in &self.expanded_tools {
            folded ^= (*index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        folded.hash(&mut hash);
        let mut folded = 0u64;
        for (index, fold) in &self.fold_pos {
            folded ^=
                (*index as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9) ^ u64::from(fold.to_bits());
        }
        folded.hash(&mut hash);
        self.follow_ups.len().hash(&mut hash);
        self.follow_up_focus.hash(&mut hash);
        let mut has_live = false;
        for entry in &self.entries {
            (entry.role as u8).hash(&mut hash);
            entry.text.len().hash(&mut hash);
            has_live |= entry.live;
            entry.live.hash(&mut hash);
            entry.agent_failed.hash(&mut hash);
            entry.expanded.hash(&mut hash);
            entry.group_expanded.hash(&mut hash);
            entry.duration_ms.is_some().hash(&mut hash);
            entry.at_ms.hash(&mut hash);
            entry.stats.as_ref().map_or(0, String::len).hash(&mut hash);
            entry
                .tool_detail
                .as_ref()
                .map_or(0, String::len)
                .hash(&mut hash);
            entry
                .follow_ups
                .iter()
                .fold(0usize, |sum, item| {
                    sum.wrapping_add(item.label.len())
                        .wrapping_add(item.prompt.len())
                })
                .hash(&mut hash);
            // A card's content is part of what the row says; lengths are
            // enough here because a changed payload also arrives with a
            // role or detail change the hashes above already see.
            match &entry.card {
                Some(ToolCard::Edit {
                    path,
                    old,
                    new,
                    at_ms,
                }) => {
                    1u8.hash(&mut hash);
                    path.len().hash(&mut hash);
                    old.len().hash(&mut hash);
                    new.len().hash(&mut hash);
                    at_ms.hash(&mut hash);
                }
                Some(ToolCard::Write {
                    path,
                    new,
                    replaced,
                }) => {
                    2u8.hash(&mut hash);
                    path.len().hash(&mut hash);
                    new.len().hash(&mut hash);
                    replaced.hash(&mut hash);
                }
                Some(ToolCard::Read { items }) => {
                    3u8.hash(&mut hash);
                    items.len().hash(&mut hash);
                    for (path, range) in items {
                        path.len().hash(&mut hash);
                        range.hash(&mut hash);
                    }
                }
                Some(ToolCard::Shell {
                    cmd,
                    tail,
                    ok,
                    secs,
                }) => {
                    4u8.hash(&mut hash);
                    cmd.len().hash(&mut hash);
                    tail.len().hash(&mut hash);
                    ok.hash(&mut hash);
                    secs.map_or(0, |secs| secs.to_bits()).hash(&mut hash);
                }
                None => 0u8.hash(&mut hash),
            }
        }
        // A live reasoning header reads the clock. Refresh it on a coarse
        // bucket instead of freezing the timer or re-wrapping every frame.
        if has_live {
            let now = crate::session::now_ms();
            let fine = self.entries.iter().any(|entry| {
                entry.live && matches!(entry.role, EntryRole::Agent | EntryRole::Compaction)
            });
            (if fine { now / 100 } else { now / 1000 }).hash(&mut hash);
        }
        hash.finish()
    }

    /// Cancel completion (e.g., on Esc or other key).
    /// Whether esc belongs to the pending sign-in rather than the prompt.
    ///
    /// esc already means "cancel what is in front of me" everywhere in this
    /// screen, so a wait for approval is its case too — but only where nothing
    /// else claims it. A running turn, a half-typed line, an open brief or a
    /// completion all answer to esc first; while any of them is in play the
    /// footer names `/login` instead, which cancels in every one of those states.
    pub fn esc_cancels_signin(&self) -> bool {
        self.login_busy
            && !self.busy
            && self.input.is_empty()
            && !self.home_showing()
            && !self.completion.active
            && !self.slash.is_open()
    }

    pub fn cancel_completion(&mut self) {
        if self.completion.active {
            // The picker never edits the line while it is open, so this only
            // rewrites the prefix the person already typed. Keep the workspace
            // root: the next `sync_slash` still needs it to find files.
            let input_chars: Vec<char> = self.input.chars().collect();
            let start = self.completion.cursor_at_start - self.completion.prefix.chars().count();
            let end = self.completion.cursor_at_start;
            if start <= end && end <= input_chars.len() {
                let mut new_input: String = input_chars[..start].iter().collect();
                new_input.push_str(&self.completion.prefix);
                new_input.extend(input_chars[end..].iter());
                self.input = new_input;
                self.cursor = self.completion.cursor_at_start;
            }
            self.completion.active = false;
            self.completion.matches.clear();
            self.completion.index = 0;
        }
        // The @ picker is deliberately not closed here. The composer calls this
        // before Up/Down (which move its highlight) and before backspace/cursor
        // moves (where the next `sync_slash` re-derives it from the new line).
    }

}
