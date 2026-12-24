impl App {
    /// One Work summary for a turn, followed by the call rows/cards in the
    /// order they ran when opened.
    fn push_work_group(&self, out: &mut Vec<VisualLine>, width: usize, indices: &[usize]) {
        let Some(&first) = indices.first() else {
            return;
        };
        let entries: Vec<&Entry> = indices
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .collect();
        if entries.is_empty() {
            return;
        }
        let open = self.detail_mode == DetailMode::Verbose || self.work_group_open(first);
        let live_index = indices
            .iter()
            .copied()
            .rev()
            .find(|&i| self.entries[i].role == EntryRole::Tool);
        let live = live_index.is_some();
        let representative = live_index.unwrap_or(first);
        let failed = entries
            .iter()
            .filter(|entry| entry.role == EntryRole::ToolFailed)
            .count();
        let interrupted = entries
            .iter()
            .filter(|entry| entry.role == EntryRole::ToolInterrupted)
            .count();
        let role = if live {
            EntryRole::Tool
        } else if failed > 0 {
            EntryRole::ToolFailed
        } else if interrupted > 0 {
            EntryRole::ToolInterrupted
        } else {
            EntryRole::ToolDone
        };
        let live_entry = live_index.map(|i| &self.entries[i]);
        let summary = work_group_summary(&entries, width, live_entry);
        out.push((
            role,
            ratatui::text::Line::from(summary),
            true,
            None,
            Some(representative),
            Some(DetailTarget::WorkGroup(first)),
        ));
        if !open {
            return;
        }
        let tokens = crate::tui::theme::tokens();
        let plain = self.screen_reader == ScreenReaderMode::Plain
            || tokens.accent == ratatui::style::Color::Reset;
        let mut read_count = 0usize;
        for &i in indices {
            let entry = &self.entries[i];
            if self.tool_cards
                && matches!(entry.role, EntryRole::ToolDone | EntryRole::ToolFailed)
                && let Some(card) = &entry.card
            {
                let lines: Vec<ratatui::text::Line<'static>> = match card {
                    ToolCard::Read { items } => {
                        let lines = crate::tui::tool_card::render_read_exhibits_from(
                            items, read_count, width, &tokens, plain,
                        );
                        read_count += items.len();
                        lines
                    }
                    _ => {
                        let history = card.path().map_or_else(Vec::new, |path| {
                            crate::tui::tool_card::history_before(&self.entries, i, path)
                        });
                        let expanded = self.expanded_tools.contains(&i);
                        let fold = self.fold_pos.get(&i).copied().unwrap_or(1.0);
                        crate::tui::tool_card::render_card(
                            card, width, expanded, fold, &history, &tokens, plain,
                        )
                    }
                };
                for (position, line) in lines.into_iter().enumerate() {
                    out.push((entry.role, line, position == 0, None, Some(i), None));
                }
                continue;
            }
            let text = if entry.text.is_empty() {
                live_call_label(entry)
            } else {
                entry.text.clone()
            };
            out.push((
                entry.role,
                ratatui::text::Line::from(text),
                true,
                None,
                Some(i),
                None,
            ));
            if entry.expanded
                && let Some(detail) = &entry.tool_detail
            {
                for line in crate::tui::markdown::lines(detail, width.saturating_sub(2)) {
                    out.push((entry.role, line, false, None, Some(i), None));
                }
            }
        }
    }

    fn sync_completion_flags(&mut self) {
        self.completion.active = self.mentions.is_open();
        if !self.completion.active {
            self.completion.matches.clear();
            self.completion.index = 0;
        }
    }

}
