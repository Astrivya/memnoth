impl App {
    /// Open or fold every tool call in the turn containing `index`.
    pub fn toggle_work_group(&mut self, index: usize) {
        let indices = self.turn_group_indices(index, TurnGroupKind::Work);
        let Some(&first) = indices.first() else {
            return;
        };
        let open = self.entries[first].group_expanded;
        for entry_index in indices {
            if let Some(entry) = self.entries.get_mut(entry_index) {
                entry.group_expanded = !open;
                entry.group_touched = true;
            }
        }
        self.touch_visual();
    }

    /// A plain-language subject for the receipt footer: the turn's prompt,
    /// clipped to one line, or `session` when the transcript has no prompt.
    fn turn_subject(&self, index: usize) -> String {
        let (start, end) = self.turn_range(index);
        let prompt = self.entries[start..end]
            .iter()
            .find(|entry| entry.role == EntryRole::User)
            .map(|entry| entry.text.trim())
            .filter(|text| !text.is_empty())
            .or_else(|| {
                self.entries.iter().rev().find_map(|entry| {
                    (entry.role == EntryRole::User && !entry.text.trim().is_empty())
                        .then_some(entry.text.trim())
                })
            });
        match prompt {
            Some(text) => clip_plain(text.lines().next().unwrap_or(text), 64),
            None => "session".to_string(),
        }
    }

    /// Flip one tool card's opened state. Membership in `expanded_tools`
    /// is the state; there is no second flag on the entry to disagree.
    pub fn toggle_tool_card(&mut self, index: usize) {
        if !self.expanded_tools.remove(&index) {
            self.expanded_tools.insert(index);
        }
        self.touch_visual();
    }

    /// The newest entry carrying a tool card, finished or not.
    pub fn last_tool_card_index(&self) -> Option<usize> {
        self.entries.iter().rposition(|entry| entry.card.is_some())
    }

    /// Open or fold the newest tool card. This is the `o` key on an empty
    /// prompt (`ctrl-o` attaches a file by path, so it cannot be this).
    /// Returns whether a card answered.
    pub fn toggle_latest_tool_card(&mut self) -> bool {
        let card = self.last_tool_card_index();
        let compaction = self
            .entries
            .iter()
            .rposition(|entry| entry.role == EntryRole::Compaction && !entry.live);
        match (card, compaction) {
            (Some(card), Some(compaction)) if compaction > card => {
                if let Some(entry) = self.entries.get_mut(compaction) {
                    entry.expanded = !entry.expanded;
                }
                self.touch_visual();
                true
            }
            (Some(card), _) => {
                self.toggle_tool_card(card);
                true
            }
            (None, Some(compaction)) => {
                if let Some(entry) = self.entries.get_mut(compaction) {
                    entry.expanded = !entry.expanded;
                }
                self.touch_visual();
                true
            }
            (None, None) => false,
        }
    }

    /// Expand or collapse the newest reasoning block or tool detail.
    pub fn toggle_thinking(&mut self) {
        let index = self
            .entries
            .iter()
            .rposition(|entry| entry.role == EntryRole::Thinking)
            .or_else(|| self.entries.iter().rposition(Self::is_detail));
        if let Some(index) = index {
            self.toggle_detail(index);
        }
    }

    /// When the answer begins, the thinking that produced it tucks away: one
    /// row until the person asks for it. Called once per answer segment, not
    /// once per token.
    pub fn collapse_thinking(&mut self) {
        self.finish_reasoning();
    }

    /// End the turn's streaming: the live answer and thinking entries stop
    /// carrying the caret, and the next turn starts without them.
    pub fn finish_stream(&mut self) {
        if let Some(index) = self.stream_answer
            && let Some(entry) = self.entries.get_mut(index)
        {
            entry.live = false;
        }
        self.collapse_thinking();
        // A turn can open several reasoning phases around its tool calls, and
        // only the last one is `stream_think`. Settle every thinking row this
        // turn opened so none keeps a live duration ticking after the stream
        // ended — including a stream that ended without an answer.
        let now = crate::session::now_ms();
        for entry in self.entries.iter_mut() {
            if entry.at_ms >= self.turn_started_ms {
                if entry.role == EntryRole::Thinking && entry.live && entry.duration_ms.is_none() {
                    entry.duration_ms = Some(now.saturating_sub(entry.at_ms).max(0));
                }
                // Every live flag from this turn ends here, whatever role
                // carried it, so no entry can keep ticking or drawing a
                // streaming marker after the turn is over.
                entry.live = false;
            }
        }
        self.stream_answer = None;
        self.stream_answer_first = None;
        self.stream_think = None;
        self.stream_reasoning_boundary = None;
        self.stream_wave = [0; crate::motion::WAVE_BUCKETS];
        self.stream_wave_at = 0;
        self.stream_last_ms = 0;
        self.touch_visual();
        // A failed turn keeps every word of its reasoning in the entry. It is
        // no longer spilled raw under a still-live header: the compact settled
        // header is clickable, and ctrl-r / the detail path opens the block.
        // Nothing is deleted, so the turn remains auditable.
    }

    /// Attach concrete follow-ups to a finished answer, stamped to this entry.
    ///
    /// `None` clears them: a new turn, a session switch, an error or a `/clear`
    /// all make the previous offers stale. The stamp is the entry index, so a
    /// late result can only land on the answer it was derived from — if that
    /// entry moved or was removed, the buttons are gone.
    pub fn set_follow_ups(&mut self, entry: Option<usize>, items: Vec<FollowUp>) {
        self.follow_ups = match entry.filter(|index| *index < self.entries.len()) {
            Some(index) if !items.is_empty() => vec![(index, items)],
            _ => Vec::new(),
        };
        self.follow_up_focus = None;
        self.touch_visual();
    }

    /// Drop all follow-ups. Called whenever the answer they belonged to stops
    /// being the current answer, so nothing stale survives a context change.
    pub fn clear_follow_ups(&mut self) {
        self.follow_ups.clear();
        self.follow_up_focus = None;
        self.follow_up_rows.clear();
        self.touch_visual();
    }

    /// Append a child's card to the parent timeline: the delegation row a person
    /// sees where the work happened, not only in the deck.
    pub fn push_card(&mut self, card: &crate::tui::agents::cards::AgentCard) {
        self.push(EntryRole::Info, card.text());
    }

    /// Append a tool call that is running, and mark the app busy in one place.
    ///
    /// The row is rewritten by [`App::resolve_tools`] when the round lands,
    /// which is what makes a turn look like a live record instead of a scroll
    /// of past tense.
    pub fn push_tool(&mut self, text: impl Into<String>) {
        // The answer pauses while a tool runs. Closing its segment here means
        // the next text opens a fresh entry *below* the tool rows, so the
        // timeline reads in the order it happened; appending into the open
        // segment instead grew new tokens above the tools, where following
        // eyes never saw them.
        if let Some(index) = self.stream_answer.take()
            && let Some(entry) = self.entries.get_mut(index)
        {
            entry.live = false;
        }
        // A tool ends the current reasoning phase. Any provider reasoning
        // that follows gets its own block after this tool in transcript order.
        self.collapse_thinking();
        self.stream_think = None;
        self.push(EntryRole::Tool, text);
        self.stream_reasoning_boundary = Some(self.entries.len());
        // A running row is live: it carries its elapsed time until the round
        // lands, so a turn that works is a turn that reports its own pace.
        if let Some(entry) = self.entries.last_mut() {
            entry.live = true;
        }
    }

    /// Mark every running tool row at or after `from` as finished.
    ///
    /// Index-based rather than text-based: two calls to the same tool with the
    /// same argument are two rows, and only the ones this turn opened may
    /// change.
    pub fn resolve_tools(&mut self, from: usize) {
        for entry in self.entries.iter_mut().skip(from) {
            if entry.role == EntryRole::Tool {
                entry.role = EntryRole::ToolInterrupted;
                entry.text.push_str(" · interrupted (result not observed)");
                entry.live = false;
                // No outcome landed, so no card: a claim whose result was
                // never observed is not evidence, and the renderer only
                // draws cards on finished rows in any case.
                entry.card = None;
            }
        }
        self.touch_visual();
    }

    /// Start one provider-identified call. Duplicate starts do not create a
    /// second row; an empty ID belongs to an older event producer and is not
    /// safe to correlate.
    pub fn start_tool_call(&mut self, call_id: &str, name: &str) {
        if call_id.is_empty()
            || self
                .entries
                .iter()
                .any(|entry| entry.tool_call_id.as_deref() == Some(call_id))
        {
            return;
        }
        self.push_tool(name.to_string());
        if let Some(entry) = self.entries.last_mut() {
            entry.tool_call_id = Some(call_id.to_string());
            entry.tool_name = Some(name.to_string());
            self.touch_visual();
        }
    }

    /// Settle only the row identified by the provider's call ID. An orphan,
    /// duplicate, or late result cannot manufacture a successful row.
    pub fn finish_tool_call(&mut self, call_id: &str, output: &str, error: Option<&str>) {
        let Some(index) = self.entries.iter().position(|entry| {
            entry.tool_call_id.as_deref() == Some(call_id) && entry.role == EntryRole::Tool
        }) else {
            return;
        };
        let failed = error.is_some();
        let at_ms = {
            let entry = &mut self.entries[index];
            let named = entry.text.clone();
            let at_ms = entry.at_ms;
            if let Some(error) = error {
                entry.role = EntryRole::ToolFailed;
                entry.text = format!("{named} · {}", tool_result_summary(error, true));
                entry.tool_detail = Some(bounded_tool_detail(error));
            } else {
                entry.role = EntryRole::ToolDone;
                entry.text = format!("{named} · {}", tool_result_summary(output, false));
                entry.tool_detail = Some(bounded_tool_detail(output));
            }
            entry.live = false;
            at_ms
        };
        // Complete the card the input delta began. Edit/Write/Read carry
        // their payload whole from the arguments; a shell card learns its
        // tail, outcome and pace only now, from the result that landed.
        if let Some(entry) = self.entries.get_mut(index) {
            match &mut entry.card {
                Some(ToolCard::Shell { tail, ok, secs, .. }) => {
                    *tail = shell_tail(if failed {
                        error.unwrap_or_default()
                    } else {
                        output
                    });
                    *ok = !failed;
                    *secs = Some((crate::session::now_ms() - at_ms).max(0) as f64 / 1000.0);
                }
                Some(ToolCard::Write { replaced, .. }) if !failed => {
                    *replaced = output.trim_start().starts_with("edited ");
                }
                _ => {}
            }
        }
        let opens_work_group = matches!(
            self.entries
                .get(index)
                .and_then(|entry| entry.card.as_ref()),
            Some(ToolCard::Edit { .. } | ToolCard::Write { .. })
        );
        if let Some(card) = self.entries[index].card.clone()
            && card.default_expanded(failed)
        {
            self.expanded_tools.insert(index);
        }
        if opens_work_group {
            self.open_work_group_for_edit(index);
        }
        self.touch_visual();
    }

    /// Mark calls with no observed terminal event as interrupted. Used for
    /// cancellation and turn/receiver termination; a late result is ignored.
    pub fn interrupt_tool_calls(&mut self) {
        for entry in &mut self.entries {
            if entry.role == EntryRole::Tool && entry.tool_call_id.is_some() {
                entry.role = EntryRole::ToolInterrupted;
                entry.text.push_str(" · interrupted (result not observed)");
                entry.live = false;
                entry.card = None;
            }
        }
        self.touch_visual();
    }

    /// Empty the transcript, which brings the startup screen back (this is
    /// what `/clear` does).
    pub fn clear(&mut self) {
        self.entries.clear();
        // The line an edit pointed at is gone from the screen.
        self.pending_edit = None;
        self.pending_fork = None;
        self.scroll = 0;
        self.follow = true;
        self.home_visible = false;
        self.home_reset_cursor();
        self.reset_selection();
        self.clear_follow_ups();
        self.touch_visual();
    }

    /// Show the brief over an existing transcript (`/home`).
    pub fn open_home(&mut self) {
        if self.home.is_some() {
            self.home_visible = true;
            self.home_reset_cursor();
        }
    }

    /// Put the transcript back (`esc` on the brief). Leaves an empty session
    /// showing the brief, because there is nothing behind it to go back to.
    pub fn close_home(&mut self) {
        if !self.entries.is_empty() {
            self.home_visible = false;
        }
    }

    /// Ctrl+T: the task rail on demand, and the transcript back on the second
    /// press. Nothing is hidden permanently, because the transcript is home.
    pub fn toggle_tasks(&mut self) {
        if self.active_pane == 2 {
            self.focus_pane(0);
        } else {
            self.focus_pane(2);
        }
    }

    /// Reap finished jobs and mirror them into the task rail.
    ///
    /// Called once per frame tick. Mirroring rather than drawing the job list
    /// twice keeps the rail, `/tasks status` and the detail view reading from
    /// one set of facts.
    pub fn sync_jobs(&mut self) {
        let snapshot: Vec<JobSnapshot> = {
            let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
            jobs.poll();
            jobs.newest_first()
                .map(|job| JobSnapshot {
                    id: job.id.clone(),
                    command: job.command.clone(),
                    status: job.status,
                    started_at: job.started_at.clone(),
                    exit: job.exit,
                    tail: job.tail(3),
                })
                .collect()
        };
        for job in snapshot {
            let status = match job.status {
                JobStatus::Running => crate::tui::panes::tasks::TaskStatus::Running,
                JobStatus::Completed => crate::tui::panes::tasks::TaskStatus::Completed,
                JobStatus::Failed => crate::tui::panes::tasks::TaskStatus::Failed,
                JobStatus::Cancelled => crate::tui::panes::tasks::TaskStatus::Cancelled,
            };
            let detail = {
                let tail = job.tail.join("\n");
                if tail.is_empty() {
                    job.command.clone()
                } else {
                    tail
                }
            };
            if let Some(existing) = self.tasks_pane.tasks.iter_mut().find(|t| t.id == job.id) {
                existing.status = status;
                existing.result = Some(detail);
                existing.completed_at = if status == crate::tui::panes::tasks::TaskStatus::Running {
                    None
                } else {
                    existing.completed_at.clone()
                };
                existing.error = (status == crate::tui::panes::tasks::TaskStatus::Failed)
                    .then(|| format!("exit {}", job.exit.unwrap_or(-1)));
            } else {
                self.tasks_pane
                    .add_task(crate::tui::panes::tasks::BackgroundTask {
                        id: job.id.clone(),
                        name: format!("{} {}", job.id, job.status.label()),
                        description: job.command.clone(),
                        status,
                        progress: 0.0,
                        started_at: job.started_at.clone(),
                        completed_at: (status != crate::tui::panes::tasks::TaskStatus::Running)
                            .then(|| job.started_at.clone()),
                        error: (status == crate::tui::panes::tasks::TaskStatus::Failed)
                            .then(|| format!("exit {}", job.exit.unwrap_or(-1))),
                        result: Some(detail),
                    });
            }
        }
    }

    /// Try to receive a provider test result without blocking
    pub fn try_recv_provider_test_result(&mut self) -> Option<ProviderTestResult> {
        self.provider_test_rx.try_recv().ok()
    }

    /// Try to receive a minted MCP token without blocking.
    pub fn try_recv_mcp_token(&mut self) -> Option<McpTokenMinted> {
        self.mcp_token_rx.try_recv().ok()
    }

    /// Mint a hosted MCP token on a worker thread, the provider-test shape:
    /// the caller records that a mint is wanted and the answer arrives on
    /// `mcp_token_rx` for the run loop to apply. Returns whether a thread was
    /// started. No thread starts without a context, so a unit test that never
    /// filled `ctx` in (it must not open the keyring) also never networks.
    pub fn start_mcp_token_mint(&mut self) -> bool {
        if self.mcp_token_inflight {
            return false;
        }
        let Some(ctx) = self.ctx.clone() else {
            return false;
        };
        self.mcp_token_inflight = true;
        let tx = self.mcp_token_tx.clone();
        std::thread::spawn(move || {
            let result = match crate::cloud::signed_in_client(&ctx) {
                Ok(client) => client.mcp_token(),
                Err(error) => Err(memnoth_cloud_client::CloudError::ConfigError(format!(
                    "{error:#}"
                ))),
            };
            let _ = tx.send(McpTokenMinted { result });
        });
        true
    }

    /// Try to receive a provider's model list without blocking.
    pub fn try_recv_models_loaded(&mut self) -> Option<ModelsLoaded> {
        self.models_rx.try_recv().ok()
    }

    /// The last list for a provider, fresh or stale.
    pub fn cached_models(&self, provider: &str) -> Option<&CachedModels> {
        self.model_cache.get(provider)
    }

    /// Whether a provider's list is recent enough to open without a request.
    pub fn models_are_fresh(&self, provider: &str) -> bool {
        self.model_cache
            .get(provider)
            .is_some_and(|cached| cached.fetched_at.elapsed() < MODEL_LIST_TTL)
    }

    /// Forget one provider's list. Called when its key changes, because the
    /// list a keyless request could see is not the list that key can see.
    ///
    /// Any request already in flight is superseded, not merely forgotten: its
    /// answer may have been produced with the old key, so it must not land.
    pub fn invalidate_models(&mut self, provider: &str) {
        self.model_cache.remove(provider);
        self.models_inflight.remove(provider);
        self.model_request_seq = self.model_request_seq.saturating_add(1);
        self.model_latest
            .insert(provider.to_string(), self.model_request_seq);
    }

    /// Store a finished request and clear its in-flight mark. An answer older
    /// than the newest request for that provider is discarded.
    pub fn record_models(&mut self, result: &ModelsLoaded) {
        let latest = self
            .model_latest
            .get(&result.provider)
            .copied()
            .unwrap_or(0);
        if result.request_id < latest {
            return;
        }
        self.models_inflight.remove(&result.provider);
        // A failed refresh keeps the last successful list: replacing it with an
        // empty vector would turn "the endpoint is down" into "this provider
        // has no models" on the very next draw.
        let previous = self
            .model_cache
            .get(&result.provider)
            .map(|cached| cached.models.clone())
            .unwrap_or_default();
        let models = if result.error.is_some() && result.models.is_empty() {
            previous
        } else {
            result.models.clone()
        };
        self.model_cache.insert(
            result.provider.clone(),
            CachedModels {
                models,
                error: result.error.clone(),
                fetched_at: std::time::Instant::now(),
            },
        );
    }

    /// Ask one provider for its list, unless a request is already in flight or
    /// the cached answer is still fresh. Returns whether a thread was started.
    pub fn request_models(
        &mut self,
        provider: String,
        kind: crate::provider::Kind,
        base_url: String,
        key: Option<String>,
    ) -> bool {
        if self.models_inflight.contains(&provider) || self.models_are_fresh(&provider) {
            return false;
        }
        self.models_inflight.insert(provider.clone());
        self.model_request_seq = self.model_request_seq.saturating_add(1);
        let request_id = self.model_request_seq;
        self.model_latest.insert(provider.clone(), request_id);
        let tx = self.models_tx.clone();
        std::thread::spawn(move || {
            let result = crate::provider::fetch_provider_models(
                kind,
                &base_url,
                key.as_deref(),
                None,
                false,
                Some(&provider),
            );
            let (models, error) = match result {
                Ok(models) => (crate::provider::deduplicate_provider_models(models), None),
                Err(error) => (Vec::new(), Some(format!("{error:#}"))),
            };
            let _ = tx.send(ModelsLoaded {
                request_id,
                provider,
                models,
                error,
            });
        });
        true
    }

    /// Ask for a preset's list by name. Used by the rail and by the key form,
    /// where the provider being connected is not necessarily the configured one.
    /// `force` discards a fresh cache first (an explicit refresh, or a new key).
    pub fn request_provider_models(&mut self, provider: &str, force: bool) -> bool {
        let Some(info) = crate::connect::known_providers()
            .into_iter()
            .find(|info| info.name == provider)
        else {
            return false;
        };
        let configured = self
            .config
            .provider
            .as_ref()
            .filter(|section| section.name.as_deref() == Some(provider));
        let base_url = configured
            .and_then(|section| section.base_url.clone())
            .filter(|url| !url.trim().is_empty())
            .or_else(|| {
                (!info.default_base_url.is_empty()).then(|| info.default_base_url.to_string())
            });
        let Some(base_url) = base_url else {
            return false;
        };
        let key = configured
            .and_then(|_| crate::provider::Settings::load(&self.config).ok())
            .and_then(|settings| settings.api_key)
            .or_else(|| {
                crate::connect::get_provider_key(provider)
                    .ok()
                    .flatten()
                    .filter(|key| !key.trim().is_empty())
            })
            .or_else(|| crate::connect::provider_env_key(provider).map(|(key, _)| key));
        if force {
            self.invalidate_models(provider);
        }
        self.request_models(provider.to_string(), info.kind, base_url, key)
    }

    /// Try to receive a finished verb without blocking.
    pub fn try_recv_verb(&mut self) -> Option<VerbDone> {
        self.verb_rx.try_recv().ok()
    }

    /// Remember where the transcript starts on screen, for pointer hit-testing.
    pub fn set_transcript_origin(&mut self, y: u16) {
        self.transcript_origin_y = y;
    }

    /// The one-row reasoning summary for a turn: all phases share one header.
    /// Live streams show elapsed reasoning; settled turns show total duration
    /// and the opening clause of the latest block when its body is not shown.
    ///
    /// `body_shown` is what keeps the row honest: when the reasoning is already
    /// visible under it, a preview would print the same block twice and the
    /// header would be spending a line to say nothing.
    fn thinking_group_header(
        &self,
        entries: &[&Entry],
        width: usize,
        body_shown: bool,
        total_ms: i64,
        live: bool,
        phases: usize,
    ) -> String {
        let duration = thinking_duration(total_ms);
        if live {
            return if phases > 1 {
                format!("Thinking · {duration} · {phases} phases")
            } else {
                format!("Thinking · {duration}")
            };
        }
        let settled = entries.iter().any(|entry| entry.duration_ms.is_some());
        let mut head = if settled {
            format!("Thought for {duration}")
        } else {
            "Thinking".to_string()
        };
        if phases > 1 {
            head.push_str(&format!(" · {phases} phases"));
        }
        if body_shown {
            return head;
        }
        let Some(entry) = entries
            .iter()
            .rev()
            .find(|entry| !entry.text.trim().is_empty())
        else {
            return head;
        };
        let body_chars = entry.text.trim().chars().count();
        match reasoning_gist(&entry.text) {
            Some(gist) if body_chars >= gist.chars().count().saturating_mul(2) => {
                let budget = width.saturating_sub(head.chars().count() + 3);
                if budget < 16 {
                    head
                } else {
                    format!("{head} · {}", clip_plain(&gist, budget))
                }
            }
            _ => head,
        }
    }

    /// One Thinking summary for a turn, followed by its bodies when opened or
    /// when the reasoning view asks for the tail. All phases in the turn fold
    /// here even when tool calls sat between them.
    fn push_thinking_group(&self, out: &mut Vec<VisualLine>, width: usize, indices: &[usize]) {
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
        let open = self.detail_mode == DetailMode::Verbose || self.thinking_group_open(first);
        let live_index = indices
            .iter()
            .copied()
            .rev()
            .find(|&i| self.entries[i].live);
        let live = live_index.is_some();
        let representative = live_index.unwrap_or(first);
        let phases = indices.len();
        let now = crate::session::now_ms();
        let total_ms: i64 = indices
            .iter()
            .map(|&i| {
                let entry = &self.entries[i];
                entry.duration_ms.unwrap_or_else(|| {
                    if entry.live {
                        now.saturating_sub(entry.at_ms).max(0)
                    } else {
                        0
                    }
                })
            })
            .sum();
        // Auto shows the live three-line tail while thinking streams, then
        // collapses to the one-line header once the phase settles.
        let body_shown = open
            || self.thinking_view == ThinkingView::Always
            || (self.thinking_view == ThinkingView::Auto && live);
        let header =
            self.thinking_group_header(&entries, width, body_shown, total_ms, live, phases);
        out.push((
            EntryRole::Thinking,
            ratatui::text::Line::from(header),
            true,
            None,
            Some(representative),
            Some(DetailTarget::ThinkingGroup(first)),
        ));
        if !body_shown {
            return;
        }
        for &i in indices {
            let entry = &self.entries[i];
            if entry.text.trim().is_empty() {
                continue;
            }
            let wrapped = crate::tui::markdown::lines(&entry.text, width.saturating_sub(2));
            if open {
                for line in wrapped {
                    out.push((EntryRole::Thinking, line, false, None, Some(i), None));
                }
            } else {
                let tail = &wrapped[wrapped.len().saturating_sub(3)..];
                for line in tail {
                    out.push((
                        EntryRole::Thinking,
                        line.clone(),
                        false,
                        None,
                        Some(i),
                        None,
                    ));
                }
            }
        }
    }

    /// Focus mode's single activity line for a turn: counts only, with the
    /// answer left in front. Clicking it returns to the Ledger and opens the
    /// group it names.
    fn push_focus_group(&self, out: &mut Vec<VisualLine>, width: usize, index: usize) {
        let thinking = self.turn_group_indices(index, TurnGroupKind::Thinking);
        let work = self.turn_group_indices(index, TurnGroupKind::Work);
        let work_entries: Vec<&Entry> = work.iter().filter_map(|&i| self.entries.get(i)).collect();
        let live_work = work
            .iter()
            .copied()
            .rev()
            .find(|&i| self.entries[i].role == EntryRole::Tool);
        let live_think = thinking
            .iter()
            .copied()
            .rev()
            .find(|&i| self.entries[i].live);
        let failed = work_entries
            .iter()
            .filter(|entry| entry.role == EntryRole::ToolFailed)
            .count();
        let interrupted = work_entries
            .iter()
            .filter(|entry| entry.role == EntryRole::ToolInterrupted)
            .count();
        let mut text = if !work_entries.is_empty() {
            work_group_summary(&work_entries, width, live_work.map(|i| &self.entries[i]))
        } else if live_think.is_some() {
            "Working · reasoning".to_string()
        } else {
            format!(
                "Thought · {} {}",
                thinking.len().max(1),
                plural(thinking.len().max(1), "phase")
            )
        };
        if !work_entries.is_empty() && !thinking.is_empty() && live_work.is_none() {
            text.push_str(&format!(
                " · {} {}",
                thinking.len(),
                plural(thinking.len(), "thought")
            ));
        }
        let text = crate::output::ellipsize(&text, width);
        let role = if live_work.is_some() {
            EntryRole::Tool
        } else if live_think.is_some() {
            EntryRole::Thinking
        } else if failed > 0 {
            EntryRole::ToolFailed
        } else if interrupted > 0 {
            EntryRole::ToolInterrupted
        } else if !work_entries.is_empty() {
            EntryRole::ToolDone
        } else {
            EntryRole::Thinking
        };
        let representative = work
            .first()
            .copied()
            .or_else(|| thinking.first().copied())
            .unwrap_or(index);
        let target = if work.is_empty() {
            DetailTarget::ThinkingGroup(representative)
        } else {
            DetailTarget::WorkGroup(representative)
        };
        out.push((
            role,
            ratatui::text::Line::from(text),
            true,
            None,
            Some(representative),
            Some(target),
        ));
    }

}
