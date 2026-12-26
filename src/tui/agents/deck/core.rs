impl AgentDeck {
    pub fn new() -> Self {
        Self {
            visible: false,
            children: Vec::new(),
            order: Vec::new(),
            filtered_order: Vec::new(),
            selected: 0,
            tree_view: false,
            query: String::new(),
            searching: false,
            pre_search_id: None,
            pre_search_selected: 0,
            pre_search_inbox: 0,
            inbox_query: String::new(),
            attention_filter: AttentionFilterCache::default(),
            mode: Mode::Roster,
            inbox_selected: 0,
            inbox_selected_id: None,
            peeked: None,
            detail_open: false,
            detail_run_id: None,
            detail_page: DetailPage::Overview,
            detail_scroll: 0,
            inspector_scroll: 0,
            inspector_max_scroll: 0,
            inspector_viewport: 1,
            inspector_run_id: None,
            steer: SteerComposer::default(),
            steer_open: false,
            review_notice: None,
            row_hits: Vec::new(),
        }
    }

    fn refresh(&mut self, app: &App) {
        let selected_id = self.selected_child().map(|child| child.agent_id.clone());
        self.children = crate::tui::agents::roster(app);
        self.rebuild_order();
        self.rebuild_filter();
        let selected_index = selected_id
            .as_ref()
            .and_then(|selected_id| self.visible_position(|child| child.agent_id == *selected_id));
        if let Some(index) = selected_index {
            self.selected = index;
        } else {
            self.selected = self
                .selected
                .min(self.filtered_order.len().saturating_sub(1));
        }
    }

    /// Roster rows in view order: tree view walks actual parent links; flat
    /// view keeps spawn order.
    #[cfg(test)]
    fn ordered(&self) -> Vec<&ChildInfo> {
        self.order
            .iter()
            .filter_map(|index| self.children.get(*index))
            .collect()
    }

    fn rebuild_order(&mut self) {
        if !self.tree_view {
            self.order = (0..self.children.len()).collect();
            return;
        }

        fn visit(
            root: usize,
            children: &std::collections::HashMap<Option<usize>, Vec<usize>>,
            seen: &mut std::collections::HashSet<usize>,
            ordered: &mut Vec<usize>,
        ) {
            let mut pending = vec![root];
            while let Some(node) = pending.pop() {
                if !seen.insert(node) {
                    continue;
                }
                ordered.push(node);
                if let Some(descendants) = children.get(&Some(node)) {
                    pending.extend(descendants.iter().rev().copied());
                }
            }
        }

        let ids: std::collections::HashMap<&str, usize> = self
            .children
            .iter()
            .enumerate()
            .map(|(index, child)| (child.agent_id.as_str(), index))
            .collect();
        let mut children: std::collections::HashMap<Option<usize>, Vec<usize>> =
            std::collections::HashMap::new();
        for (index, child) in self.children.iter().enumerate() {
            let parent = child
                .parent_id
                .as_deref()
                .and_then(|parent_id| ids.get(parent_id).copied());
            children.entry(parent).or_default().push(index);
        }
        for siblings in children.values_mut() {
            siblings.sort_by_key(|index| self.children[*index].spawn_seq);
        }

        let mut ordered = Vec::with_capacity(self.children.len());
        let mut seen = std::collections::HashSet::with_capacity(self.children.len());
        if let Some(roots) = children.get(&None) {
            for root in roots {
                visit(*root, &children, &mut seen, &mut ordered);
            }
        }
        // Corrupt/cyclic lineage should not hide runs. Display any unreachable
        // nodes as deterministic roots after the valid trees.
        let mut orphans: Vec<usize> = self
            .children
            .iter()
            .enumerate()
            .filter_map(|(index, _)| (!seen.contains(&index)).then_some(index))
            .collect();
        orphans.sort_by_key(|index| self.children[*index].spawn_seq);
        for orphan in orphans {
            visit(orphan, &children, &mut seen, &mut ordered);
        }
        self.order = ordered;
    }

    fn rebuild_filter(&mut self) {
        let query = self.query.trim().to_lowercase();
        self.filtered_order = self
            .order
            .iter()
            .enumerate()
            .filter_map(|(position, index)| {
                let child = self.children.get(*index)?;
                (query.is_empty()
                    || child.role.to_lowercase().contains(&query)
                    || child.task.to_lowercase().contains(&query)
                    || child.agent_id.to_lowercase().contains(&query)
                    || child
                        .model
                        .as_deref()
                        .is_some_and(|model| model.to_lowercase().contains(&query)))
                .then_some(position)
            })
            .collect();
    }

    fn child_at_visible(&self, visible_index: usize) -> Option<&ChildInfo> {
        let order_position = *self.filtered_order.get(visible_index)?;
        let child_index = *self.order.get(order_position)?;
        self.children.get(child_index)
    }

    fn visible_position(&self, predicate: impl Fn(&ChildInfo) -> bool) -> Option<usize> {
        self.filtered_order
            .iter()
            .enumerate()
            .find_map(|(visible_index, _)| {
                self.child_at_visible(visible_index)
                    .filter(|child| predicate(child))
                    .map(|_| visible_index)
            })
    }

    fn visible_window(
        &self,
        window: std::ops::Range<usize>,
    ) -> impl Iterator<Item = (usize, &ChildInfo)> {
        let start = window.start.min(self.filtered_order.len());
        let end = window.end.min(self.filtered_order.len()).max(start);
        self.filtered_order[start..end]
            .iter()
            .enumerate()
            .filter_map(move |(offset, _)| {
                let visible_index = start + offset;
                self.child_at_visible(visible_index)
                    .map(|child| (visible_index, child))
            })
    }

    #[cfg(test)]
    fn visible(&self) -> Vec<&ChildInfo> {
        self.visible_window(0..self.filtered_order.len())
            .map(|(_, child)| child)
            .collect()
    }

    fn selected_child(&self) -> Option<&ChildInfo> {
        self.child_at_visible(self.selected)
    }

    /// Snapshot the selection when `/` opens search, for its Esc to restore.
    fn snapshot_pre_search(&mut self) {
        self.pre_search_id = self.selected_child().map(|child| child.agent_id.clone());
        self.pre_search_selected = self.selected;
        self.pre_search_inbox = self.inbox_selected;
    }

    /// Clear the active filter and put the selection back where search
    /// found it — by run identity on the roster, so a filtered index that
    /// no longer means the same row cannot resurrect the wrong run.
    fn restore_pre_search(&mut self, app: &App) {
        match self.mode {
            Mode::Roster => {
                self.query.clear();
                self.rebuild_filter();
                self.selected = self
                    .pre_search_id
                    .as_deref()
                    .and_then(|id| self.visible_position(|child| child.agent_id == *id))
                    .unwrap_or_else(|| {
                        self.pre_search_selected
                            .min(self.filtered_order.len().saturating_sub(1))
                    });
            }
            Mode::Inbox => {
                self.inbox_query.clear();
                self.refresh_attention_filter(app);
                let len = self.attention_filter.source_indexes.len();
                self.inbox_selected = self.pre_search_inbox.min(len.saturating_sub(1));
            }
        }
    }

    /// Bound rendered roster rows to the available terminal height. The full
    /// selection index stays stable while only a centered viewport is built.
    fn row_window(total: usize, selected: usize, viewport: usize) -> std::ops::Range<usize> {
        let count = total.min(viewport);
        if count == 0 {
            return 0..0;
        }
        let start = selected
            .min(total.saturating_sub(1))
            .saturating_sub(count / 2)
            .min(total - count);
        start..start + count
    }

    /// Attention requests in their original inbox order, filtered by fields
    /// supplied by the delegator. Keep indices so Enter addresses the original
    /// request rather than a copied or synthesized row.
    fn refresh_attention_filter(&mut self, app: &App) {
        let delegator = app.delegator.as_ref();
        let requests = delegator
            .map(|delegator| delegator.attention())
            .unwrap_or_default();
        let revision = delegator.map(|delegator| delegator.attention_revision());
        let query = self.inbox_query.trim().to_lowercase();
        let cache = &mut self.attention_filter;
        let query_changed = cache.query != query;
        let revision_changed = cache.revision != revision;
        if query_changed || revision_changed {
            let selected_id = (!query_changed && revision_changed)
                .then(|| self.inbox_selected_id.clone())
                .flatten();
            cache.query.clone_from(&query);
            cache.revision = revision;
            cache.source_indexes.clear();
            cache
                .source_indexes
                .extend(requests.iter().enumerate().filter_map(|(index, request)| {
                    (query.is_empty()
                        || request.agent.to_lowercase().contains(&query)
                        || request.kind.to_lowercase().contains(&query)
                        || request.summary.to_lowercase().contains(&query)
                        || request.run_id.to_lowercase().contains(&query)
                        || request.id.to_lowercase().contains(&query))
                    .then_some(index)
                }));
            #[cfg(test)]
            {
                cache.rebuilds += 1;
            }
            if let Some(selected_id) = selected_id {
                self.inbox_selected = cache
                    .source_indexes
                    .iter()
                    .position(|index| requests[*index].id == selected_id)
                    .unwrap_or_else(|| {
                        self.inbox_selected
                            .min(cache.source_indexes.len().saturating_sub(1))
                    });
            } else {
                self.inbox_selected = self
                    .inbox_selected
                    .min(cache.source_indexes.len().saturating_sub(1));
            }
        }
        self.inbox_selected_id = cache
            .source_indexes
            .get(self.inbox_selected)
            .and_then(|index| requests.get(*index))
            .map(|request| request.id.clone());
    }

    /// Compact, aligned counters for the title band. Labels keep the same
    /// `Label  value` shape on a wide or narrow terminal; only the number of
    /// fields changes, so nothing is truncated mid-word to fit.
    fn deck_counters(&self, width: usize) -> String {
        let active = self
            .children
            .iter()
            .filter(|child| matches!(child.status, AgentStatus::Running | AgentStatus::Starting))
            .count();
        let waiting = self
            .children
            .iter()
            .filter(|child| child.status == AgentStatus::Waiting)
            .count();
        let done = self
            .children
            .iter()
            .filter(|child| child.status == AgentStatus::Done)
            .count();
        let tokens: u64 = self
            .children
            .iter()
            .filter_map(|child| child.usage.map(|usage| usage.tokens))
            .sum();
        let estimated = self
            .children
            .iter()
            .filter_map(|child| child.usage)
            .any(|usage| usage.estimated);
        let usage = if tokens > 0 {
            format!(
                "{}{}",
                if estimated { "~" } else { "" },
                crate::tui::app::compact_tokens(tokens)
            )
        } else {
            "—".to_string()
        };
        let runs = self.children.len();
        let run_label = if runs == 1 { "run" } else { "runs" };
        if width < 56 {
            format!("{runs} {run_label} · active {active} · done {done} · tokens {usage}")
        } else {
            format!(
                "{runs} {run_label} · active {active} · waiting {waiting} · done {done} · tokens {usage}"
            )
        }
    }

    /// The inspector is the engineering dossier for one run: identity, task,
    /// current work, spend, lineage, outputs, and recent activity. Sections are
    /// headings so the eye can jump without reading every line.
    fn inspector_lines(&self, app: &App) -> Vec<String> {
        let Some(child) = self.selected_child() else {
            return vec!["nothing selected".to_string()];
        };
        let events = app
            .delegator
            .as_ref()
            .map(|delegator| delegator.read_log(&child.agent_id));
        let usage = child.usage.or_else(|| {
            events
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .and_then(|events| Self::usage_from_events(events))
        });
        let duration = self.active_duration(child);
        let mut lines = vec![
            format!("{}  ·  {}", child.role, child.status.label()),
            format!(
                "{}  ·  #{}",
                truncate_row(&child.agent_id, 24),
                child.spawn_seq
            ),
            String::new(),
            "Task".to_string(),
            child.task.clone(),
            String::new(),
            "Current".to_string(),
            child
                .current
                .clone()
                .unwrap_or_else(|| child.status.label().to_string()),
            String::new(),
            "Usage".to_string(),
        ];
        match usage {
            Some(usage) => {
                lines.push(format!(
                    "{}{} tokens{}",
                    if usage.estimated { "~" } else { "" },
                    crate::tui::app::compact_tokens(usage.tokens),
                    if usage.estimated {
                        "  ·  estimated"
                    } else {
                        ""
                    }
                ));
                lines.push(Self::token_bar(usage.tokens, self.fleet_peak_tokens()));
                lines.push(format!(
                    "{}  ·  {} turns  ·  {} tools{}",
                    duration.as_deref().unwrap_or("—"),
                    usage.turns,
                    usage.tool_calls,
                    if usage.usd > 0.0 {
                        format!("  ·  ${:.4}", usage.usd)
                    } else {
                        String::new()
                    }
                ));
            }
            None => {
                lines.push("usage —".to_string());
                lines.push(Self::token_bar(0, self.fleet_peak_tokens()));
                lines.push(duration.unwrap_or_else(|| "—".to_string()));
            }
        }
        lines.push(String::new());
        lines.push("Lineage".to_string());
        lines.push(format!("depth {}  ·  {}", child.depth, self.lineage(child)));
        if let Some(model) = &child.model {
            lines.push(format!("model {model}"));
        }
        if let Some(worktree) = &child.worktree {
            lines.push(format!("worktree {worktree}"));
        }
        if let Some(error) = app
            .delegator
            .as_ref()
            .and_then(|delegator| delegator.registry().get(&child.agent_id))
            .and_then(|entry| entry.error.as_deref())
        {
            lines.push(String::new());
            lines.push("Failure".to_string());
            lines.push(error.to_string());
        }
        if child.status == AgentStatus::Orphaned {
            lines.push("process disappeared; revive to retry this run".to_string());
        }
        lines.push(String::new());
        lines.push("Output".to_string());
        if child.remote {
            lines.push("source: main agent · delegate tool".to_string());
        }
        lines.push(if child.worktree.is_some() {
            "isolated worktree · merge from the footer".to_string()
        } else {
            "read-only run · no workspace writes".to_string()
        });
        lines.push(String::new());
        lines.push("Recent activity".to_string());
        if child.remote {
            if child.activity.is_empty() {
                lines.push("waiting for the child's first report".to_string());
            } else {
                lines.extend(child.activity.iter().rev().take(7).rev().cloned());
            }
        } else {
            lines.extend(match events.as_ref() {
                None => vec!["no activity yet".to_string()],
                Some(Err(_)) => vec!["activity unavailable".to_string()],
                Some(Ok(events)) => Self::activity_lines(events),
            });
        }
        if let Some(peeked) = &self.peeked {
            lines.push(String::new());
            lines.push("Inspect".to_string());
            lines.extend(peeked.lines().map(str::to_string));
        }
        lines
    }

    /// Tokens across the fleet, for a comparison bar rather than a lone number.
    fn fleet_peak_tokens(&self) -> u64 {
        self.children
            .iter()
            .filter_map(|child| child.usage.map(|usage| usage.tokens))
            .max()
            .unwrap_or_default()
    }

    /// Ten-cell meter. A run with no measured usage gets an empty bar, never a
    /// fabricated percentage.
    fn token_bar(tokens: u64, peak: u64) -> String {
        if peak == 0 {
            return "░░░░░░░░░░".to_string();
        }
        let filled = ((tokens.min(peak) as f64 / peak as f64) * 10.0).round() as usize;
        format!(
            "{}{}",
            "█".repeat(filled),
            "░".repeat(10usize.saturating_sub(filled))
        )
    }

    /// Active time: finished minus started, or now minus started for a live run.
    fn active_duration(&self, child: &ChildInfo) -> Option<String> {
        let started = child.started_ms.or_else(|| {
            self.children
                .iter()
                .find(|row| row.agent_id == child.agent_id)
                .and_then(|row| row.started_ms)
        })?;
        let end = child.finished_ms.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
                .unwrap_or(started)
        });
        let ms = end.saturating_sub(started).max(0);
        Some(if ms < 1_000 {
            format!("{}ms", ms)
        } else if ms < 60_000 {
            format!("{:.1}s", ms as f64 / 1_000.0)
        } else {
            format!("{}m {:02}s", ms / 60_000, (ms / 1_000) % 60)
        })
    }

    fn usage_from_events(
        events: &[memnoth_agent::ChildEvent],
    ) -> Option<crate::provider::SubagentUsage> {
        let done = events.iter().find(|event| event.event == "run.done")?;
        let value: serde_json::Value = serde_json::from_str(&done.detail).ok()?;
        let cost = value.get("cost")?;
        let tokens = cost.get("tokens")?.as_u64()?;
        // The scripted executor reports zero because it made no provider call;
        // that is "unmeasured", not a measured zero.
        if tokens == 0 {
            return None;
        }
        Some(crate::provider::SubagentUsage {
            tokens,
            usd: cost.get("usd")?.as_f64()?,
            turns: value.get("turns")?.as_u64()? as u32,
            tool_calls: value
                .get("receipts")
                .and_then(|receipts| receipts.as_array())
                .map(|receipts| receipts.len() as u32)
                .unwrap_or_default(),
            estimated: false,
        })
    }

    /// Show recent event kinds without their payloads. Payloads can contain
    /// user text, paths, or tool output; Space remains the explicit opt-in for
    /// the existing detailed log peek.
    fn activity_lines(events: &[memnoth_agent::ChildEvent]) -> Vec<String> {
        if events.is_empty() {
            return vec!["waiting for the first event".to_string()];
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
            .unwrap_or_default();
        events
            .iter()
            .rev()
            .take(5)
            .map(|event| {
                let age_seconds = now_ms.saturating_sub(event.at_ms).max(0) / 1_000;
                let age = if age_seconds < 60 {
                    format!("{age_seconds}s ago")
                } else if age_seconds < 3_600 {
                    format!("{}m ago", age_seconds / 60)
                } else {
                    format!("{}h ago", age_seconds / 3_600)
                };
                format!("{}  ·  {age}", event.event)
            })
            .collect()
    }

    /// The root-to-child path, so a high fan-out reads as lineage rather than
    /// as a flat list of strangers.
    fn lineage(&self, child: &ChildInfo) -> String {
        let mut names = vec![child.role.clone()];
        let mut current = child.parent_id.as_deref();
        while let Some(parent) = current {
            match self.children.iter().find(|c| c.agent_id == parent) {
                Some(parent_child) => {
                    names.push(parent_child.role.clone());
                    current = parent_child.parent_id.as_deref();
                }
                None => break,
            }
        }
        names.reverse();
        names.join(" → ")
    }

    /// Receipt text (the `run.done` payload) for the peek, or a line saying
    /// there is none yet.
    fn receipt_of(&self, app: &App, child: &ChildInfo) -> String {
        let Some(delegator) = app.delegator.as_ref() else {
            return "no delegator".to_string();
        };
        match delegator.read_log(&child.agent_id) {
            Ok(events) => match events.iter().find(|e| e.event == "run.done") {
                Some(done) => match serde_json::from_str::<serde_json::Value>(&done.detail) {
                    Ok(value) => {
                        serde_json::to_string_pretty(&value).unwrap_or_else(|_| done.detail.clone())
                    }
                    Err(_) => done.detail.clone(),
                },
                None => "no receipt yet — the run has not finished".to_string(),
            },
            Err(error) => format!("cannot read log: {error}"),
        }
    }

    /// Log tail for the peek: the last five events.
    fn log_tail_of(&self, app: &App, child: &ChildInfo) -> String {
        let Some(delegator) = app.delegator.as_ref() else {
            return "no delegator".to_string();
        };
        match delegator.read_log(&child.agent_id) {
            Ok(events) if !events.is_empty() => {
                let start = events.len().saturating_sub(5);
                events[start..]
                    .iter()
                    .map(|e| format!("{:<16} {}", e.event, e.detail))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            Ok(_) => "no events yet — the run is pending".to_string(),
            Err(error) => format!("cannot read log: {error}"),
        }
    }

    /// The attention row under the cursor, resolved by source index so search
    /// and refresh can never answer a different request than the one shown.
    fn selected_attention(&self, app: &App) -> Option<memnoth_agent::delegate::AttentionRequest> {
        let index = *self
            .attention_filter
            .source_indexes
            .get(self.inbox_selected)?;
        app.delegator.as_ref()?.attention().get(index).cloned()
    }

    /// Record an allow-once or deny decision in the child's own log, then take
    /// the request out of the inbox. A decision is never a silent drop: if the
    /// write fails the request stays pending and an error is surfaced.
    fn record_attention_decision(&mut self, app: &mut App, decision: &'static str) {
        let Some(request) = self.selected_attention(app) else {
            return;
        };
        let note = format!(
            "attention decision: {decision} request {} ({}) — {}",
            request.id, request.kind, request.summary
        );
        let recorded = match app.delegator.as_mut() {
            Some(delegator) => match delegator.steer(&request.run_id, &note) {
                Ok(()) => true,
                Err(error) => {
                    self.review_notice = Some(format!("could not record {decision}: {error}"));
                    false
                }
            },
            None => {
                self.review_notice = Some("no delegator — decision not recorded".to_string());
                false
            }
        };
        if recorded {
            let removed = app
                .delegator
                .as_mut()
                .is_some_and(|delegator| delegator.take_attention(&request.id).is_some());
            let notice = format!(
                "{decision} request {} — recorded in the child log{}",
                request.id,
                if removed { "" } else { " (already closed)" }
            );
            app.push(EntryRole::Info, notice.clone());
            self.review_notice = Some(notice);
        } else {
            let error = self
                .review_notice
                .clone()
                .unwrap_or_else(|| "decision not recorded".to_string());
            app.push(EntryRole::Error, error);
        }
        self.refresh_attention_filter(app);
    }

    fn review_allow_once(&mut self, app: &mut App) {
        self.record_attention_decision(app, "allow once");
    }

    fn review_deny(&mut self, app: &mut App) {
        self.record_attention_decision(app, "deny");
    }

    /// Structured review of the selected request: the fields the delegator
    /// actually supplies, then three explicit actions. No reason or target is
    /// invented from a vague log line.
    fn attention_review_lines(&self, app: &App) -> Vec<String> {
        let Some(request) = self.selected_attention(app) else {
            return vec!["No open requests.".to_string()];
        };
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
            .unwrap_or_default();
        let seconds = now_ms.saturating_sub(request.at_ms).max(0) / 1_000;
        let age = if seconds < 60 {
            format!("{seconds}s ago")
        } else if seconds < 3_600 {
            format!("{}m ago", seconds / 60)
        } else {
            format!("{}h ago", seconds / 3_600)
        };
        let mut lines = vec![
            format!("{} needs your decision", request.agent),
            String::new(),
            format!("Request   {}", request.kind),
            format!("Summary   {}", request.summary),
            format!("Run       {}", request.run_id),
            format!("Id        {}", request.id),
            "Scope     one request on this run".to_string(),
            format!("Requested {age}"),
            String::new(),
            "Allow once [a]  ·  Deny [d]  ·  Open run [Enter]".to_string(),
            String::new(),
            "Decisions are recorded in the child log; nothing is approved silently.".to_string(),
        ];
        if let Some(notice) = &self.review_notice {
            lines.push(String::new());
            lines.push(notice.clone());
        }
        lines
    }

    /// Enter on a roster row opens the read-only detail page. It does not touch
    /// the parent draft or the attention inbox.
    fn open_detail(&mut self) {
        let Some(child) = self.selected_child().cloned() else {
            return;
        };
        self.detail_run_id = Some(child.agent_id);
        self.detail_page = DetailPage::Overview;
        self.detail_scroll = 0;
        self.detail_open = true;
    }

    /// Resolve the detailed run by id, so a refresh that reorders the roster
    /// cannot switch the page to a different child.
    fn scroll_inspector_by(&mut self, delta: isize) {
        let next = if delta >= 0 {
            self.inspector_scroll.saturating_add(delta as usize)
        } else {
            self.inspector_scroll.saturating_sub(delta.unsigned_abs())
        };
        self.inspector_scroll = next.min(self.inspector_max_scroll);
    }

    fn detail_child(&self) -> Option<ChildInfo> {
        let id = self.detail_run_id.as_ref()?;
        self.children
            .iter()
            .find(|child| &child.agent_id == id)
            .cloned()
    }

    fn detail_events(&self, app: &App) -> Vec<memnoth_agent::ChildEvent> {
        let Some(id) = self.detail_run_id.as_deref() else {
            return Vec::new();
        };
        app.delegator
            .as_ref()
            .and_then(|delegator| delegator.read_log(id).ok())
            .unwrap_or_default()
    }

    fn detail_lines(&self, app: &App) -> Vec<String> {
        let Some(child) = self.detail_child() else {
            return vec!["run is no longer in the roster".to_string()];
        };
        if child.remote {
            // The provider owns this run's log; the mirrored activity is the
            // only honest detail available on this side, and it is enough to
            // see what the child was given and what it sent back.
            let mut lines = vec![
                format!("{}  ·  {}", child.role, child.status.label()),
                child.task.clone(),
                "source: main agent · delegate tool".to_string(),
                String::new(),
                "activity".to_string(),
            ];
            if child.activity.is_empty() {
                lines.push("waiting for the child's first report".to_string());
            } else {
                lines.extend(child.activity.iter().cloned());
            }
            return lines;
        }
        let events = self.detail_events(app);
        detail_view::page_lines(self.detail_page, &child, &events)
    }

    fn open_steer(&mut self, app: &App, child: &ChildInfo) {
        self.steer.open_for(app, child);
        self.steer_open = true;
    }

    fn handle_detail_key(&mut self, key: KeyEvent, _app: &mut App) -> OverlayAction {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.detail_open = false,
            KeyCode::Tab | KeyCode::Right => {
                self.detail_page = self.detail_page.next();
                self.detail_scroll = 0;
            }
            KeyCode::BackTab | KeyCode::Left => {
                self.detail_page = self.detail_page.previous();
                self.detail_scroll = 0;
            }
            KeyCode::Char(ch @ '1'..='4') => {
                if let Some(page) = DetailPage::from_index(ch as usize - '1' as usize) {
                    self.detail_page = page;
                    self.detail_scroll = 0;
                }
            }
            KeyCode::Up | KeyCode::PageUp => {
                self.detail_scroll = self.detail_scroll.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::PageDown => self.detail_scroll += 1,
            KeyCode::Home => self.detail_scroll = 0,
            KeyCode::End => self.detail_scroll = usize::MAX,
            _ => {}
        }
        OverlayAction::None
    }

    fn handle_steer_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.steer.is_wired() {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
                self.steer_open = false;
            }
            return OverlayAction::None;
        }
        match key.code {
            KeyCode::Esc => self.steer_open = false,
            KeyCode::Enter => {
                if self.steer.submit(app) {
                    self.steer_open = false;
                }
            }
            KeyCode::Backspace => self.steer.backspace(),
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.steer.clear();
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.steer.push_char(ch);
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn render_detail_panel(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        let t = tokens();
        let child = self.detail_child();
        let status_color = match child.as_ref().map(|child| child.status) {
            Some(AgentStatus::Done) => t.success,
            Some(AgentStatus::Failed) => t.error,
            Some(AgentStatus::Running) => t.accent,
            Some(AgentStatus::Waiting) | Some(AgentStatus::Orphaned) => t.warning,
            _ => t.muted,
        };
        let mut title_spans = vec![Span::styled("Agent Deck", Style::default().fg(t.muted))];
        match &child {
            Some(child) => {
                title_spans.push(Span::styled("  ·  ", Style::default().fg(t.muted)));
                title_spans.push(Span::styled(
                    child.role.clone(),
                    Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                ));
                title_spans.push(Span::styled("  ·  ", Style::default().fg(t.muted)));
                title_spans.push(Span::styled(
                    format!("{} {}", child.status.glyph(), child.status.label()),
                    Style::default().fg(status_color),
                ));
                title_spans.push(Span::styled("  ·  ", Style::default().fg(t.muted)));
                title_spans.push(Span::styled(
                    truncate_row(&child.agent_id, 28),
                    Style::default().fg(t.muted),
                ));
            }
            None => {
                title_spans.push(Span::styled("  ·  ", Style::default().fg(t.muted)));
                title_spans.push(Span::styled(
                    "run unavailable",
                    Style::default().fg(t.muted),
                ));
            }
        }
        // The active page is accent + bold; the others stay quiet so the
        // current page reads at a glance without bracket punctuation.
        let mut tab_spans: Vec<Span<'static>> = Vec::new();
        for (index, page) in detail_view::DetailPage::ALL.iter().enumerate() {
            if index > 0 {
                tab_spans.push(Span::raw("   "));
            }
            let active = *page == self.detail_page;
            let style = if active {
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.muted)
            };
            tab_spans.push(Span::styled(page.label(), style));
        }
        let vertical = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(1),
                Constraint::Length(1),
            ])
            .split(area);
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(title_spans),
                Line::from(tab_spans),
                Line::from(""),
            ]),
            vertical[0],
        );
        let body = self.detail_lines(app);
        let height = vertical[1].height as usize;
        let max_scroll = body.len().saturating_sub(height);
        self.detail_scroll = self.detail_scroll.min(max_scroll);
        let window: Vec<Line<'static>> = body
            .iter()
            .skip(self.detail_scroll)
            .take(height)
            .map(|line| {
                if is_detail_heading(line) {
                    Line::from(Span::styled(
                        line.clone(),
                        Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
                    ))
                } else if line.is_empty() {
                    Line::from("")
                } else {
                    Line::from(Span::styled(line.clone(), Style::default().fg(t.muted)))
                }
            })
            .collect();
        frame.render_widget(
            Paragraph::new(window)
                .style(Style::default().fg(t.muted))
                .wrap(ratatui::widgets::Wrap { trim: true }),
            vertical[1],
        );
        frame.render_widget(
            Paragraph::new(truncate_row(
                "1-4 / Tab sections  ·  ↑↓ scroll  ·  Esc deck",
                vertical[2].width as usize,
            ))
            .style(Style::default().fg(t.muted)),
            vertical[2],
        );
    }

    fn render_steer_panel(&mut self, frame: &mut Frame, area: Rect) {
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        let t = tokens();
        let wired = self.steer.is_wired();
        let vertical = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Min(1),
                Constraint::Length(1),
            ])
            .split(area);
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(vec![
                    Span::styled("Agent Deck", Style::default().fg(t.muted)),
                    Span::styled("  ·  ", Style::default().fg(t.muted)),
                    Span::styled(
                        "Steer",
                        Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(Span::styled(
                    if wired {
                        "the note goes to the child's own log"
                    } else {
                        "the runtime cannot accept a steer"
                    },
                    Style::default().fg(t.muted),
                )),
            ]),
            vertical[0],
        );
        let body = self.steer.lines().join("\n");
        frame.render_widget(
            Paragraph::new(body)
                .style(Style::default().fg(t.muted))
                .wrap(ratatui::widgets::Wrap { trim: true }),
            vertical[1],
        );
        frame.render_widget(
            Paragraph::new(truncate_row(
                if wired {
                    "Enter send  ·  Ctrl+U clear  ·  Esc back"
                } else {
                    "Esc back"
                },
                vertical[2].width as usize,
            ))
            .style(Style::default().fg(t.muted)),
            vertical[2],
        );
    }
}
