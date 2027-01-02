impl App {
    /// Put the live index stage on the graph row, one frame at a time.
    ///
    /// The value is rebuilt rather than mutated: the spinner is chosen from
    /// the clock, so the row moves even while the indexer is between reports.
    /// While a rebuild runs, the manual `/kg index` step is not offered — it is
    /// already happening.
    pub fn sync_live(&mut self, room: usize) {
        let graph = self
            .graph_index
            .live()
            .map(|live| live.value(room, &self.motion));
        let row = self
            .verb_row
            .as_ref()
            .map(|row| (row.label(), row.value(room, &self.motion)));
        let Some(home) = &mut self.home else {
            return;
        };
        if let Some(value) = graph {
            if let Some(fact) = home.facts.iter_mut().find(|fact| fact.label == "graph") {
                fact.value = value;
                fact.state = HomeState::Working;
            }
            home.steps.retain(|step| step.command != "/kg index");
        }
        if let Some((label, value)) = row
            && let Some(fact) = home.facts.iter_mut().find(|fact| fact.label == label)
        {
            fact.value = value;
            fact.state = HomeState::Working;
        }
    }

    /// Mark the row a verb is working on, so the home says which fact is in
    /// motion instead of only the footer naming a command.
    ///
    /// Only verbs that own a row and can take measurable time are mapped; a
    /// stage that appears for a verb that finishes in a millisecond would be
    /// decoration, not information.
    pub fn note_verb(&mut self, prompt: &str) {
        use crate::tui::graph_index::VerbRow;
        let mut words = prompt.split_whitespace();
        let verb = words.next().unwrap_or_default();
        let action = words.next().unwrap_or_default();
        let row = match (verb, action) {
            ("/vault", "init") => VerbRow::new("vault", "creating vault"),
            ("/vault", "sync") => VerbRow::new("vault", "syncing beliefs"),
            ("/vault", "remember") => VerbRow::new("vault", "writing belief"),
            ("/vault", "import") => VerbRow::new("vault", "reading beliefs"),
            ("/vault", _) => VerbRow::new("vault", "opening vault"),
            ("/doctor", _) | ("/sandbox", _) => VerbRow::new("sandbox", "probing backend"),
            _ => return,
        };
        self.verb_row = Some(row);
    }

    /// Re-resolve motion after the screen-reader preference changed. The TUI
    /// always has a terminal; the environment variables and the preference are
    /// what decide whether it may animate.
    pub fn refresh_motion(&mut self) {
        self.motion = crate::motion::from_env(true, self.screen_reader != ScreenReaderMode::Off);
    }

    /// What the current turn is doing, inferred from the same entries the
    /// transcript draws. Approval outranks a tool, a live tool outranks text:
    /// the row names the thing the person is waiting on.
    pub fn turn_phase(&self) -> TurnPhase {
        if self.approval.is_some() || self.pending_shell.is_some() || self.pending_consent.is_some()
        {
            TurnPhase::WaitingForApproval
        } else if self.entries.iter().any(|entry| {
            entry.live
                && matches!(
                    entry.role,
                    EntryRole::Tool
                        | EntryRole::ToolDone
                        | EntryRole::ToolFailed
                        | EntryRole::ToolInterrupted
                )
        }) {
            TurnPhase::RunningTools
        } else if self.stream_answer.is_some() {
            TurnPhase::Streaming
        } else if self.stream_think.is_some() {
            TurnPhase::Thinking
        } else {
            TurnPhase::Waiting
        }
    }

    /// The name of the tool the turn is waiting on, when there is exactly one
    /// useful answer. The row text starts with the provider's tool name.
    pub fn live_tool_name(&self) -> Option<&str> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.live && entry.role == EntryRole::Tool)
            .and_then(|entry| entry.text.split(" · ").next())
            .map(str::trim)
            .filter(|name| !name.is_empty())
    }

    /// Set the reasoning display and persist it.
    ///
    /// One place writes the preference, so the slash command, the palette row
    /// and `mn config set ui.thinking` cannot end up with three answers. The
    /// return value says whether it outlived the session.
    pub fn set_thinking(&mut self, view: ThinkingView) -> bool {
        self.thinking_view = view;
        self.touch_visual();
        self.config.ui.get_or_insert_default().thinking = Some(view.as_str().to_string());
        self.config.save(&self.config_path).is_ok()
    }

    /// Set the case-file card rendering and persist it, like the other
    /// `[ui]` preferences (`set_thinking` is the pattern). The return
    /// value says whether it outlived the session.
    pub fn set_tool_cards(&mut self, enabled: bool) -> bool {
        self.tool_cards = enabled;
        self.touch_visual();
        self.config.ui.get_or_insert_default().tool_cards = Some(enabled);
        self.config.save(&self.config_path).is_ok()
    }

    /// Set the optional Case File rail preference under `[ui] dossier`.
    pub fn set_dossier(&mut self, enabled: bool) -> bool {
        self.dossier = enabled;
        self.touch_visual();
        self.config.ui.get_or_insert_default().dossier = Some(enabled);
        self.config.save(&self.config_path).is_ok()
    }

    /// Toggle the Case File rail: on focuses the transcript column, off
    /// returns to the ordinary context glance.
    pub fn toggle_dossier(&mut self) -> bool {
        let next = !self.dossier;
        if next {
            self.active_pane = 0;
            self.pane_layout = 0;
        }
        self.set_dossier(next)
    }

    /// Set the mode and persist it, so a restart does not silently drop the
    /// person back into Build while they believe they are in Review.
    pub fn set_mode(&mut self, mode: crate::mode::Mode) -> bool {
        self.mode = mode;
        self.config.ui.get_or_insert_default().mode = Some(mode.as_str().to_string());
        self.config.save(&self.config_path).is_ok()
    }

    /// Set the autonomy level and persist it.
    pub fn set_autonomy(&mut self, autonomy: crate::mode::Autonomy) -> bool {
        self.autonomy = autonomy;
        self.config.ui.get_or_insert_default().autonomy = Some(autonomy.as_str().to_string());
        self.config.save(&self.config_path).is_ok()
    }

    /// A fresh screen.
    pub fn new(name: &str, resumed: bool) -> Self {
        let (provider_test_tx, provider_test_rx) = mpsc::channel();
        let (mcp_token_tx, mcp_token_rx) = mpsc::channel();
        let (models_tx, models_rx) = mpsc::channel();
        let (login_tx, login_rx) = mpsc::channel();
        let (verb_tx, verb_rx) = mpsc::channel();
        let (progress_tx, progress_rx) = mpsc::channel();
        let (team_remote_tx, team_remote_rx) = mpsc::channel();
        Self {
            name: name.to_string(),
            resumed,
            resume_requested: false,
            provider_persisted: false,
            pending_session: None,
            pending_edit: None,
            pending_fork: None,
            pending_prompt: None,
            home: None,
            home_cursor: 0,
            home_visible: false,
            entries: Vec::new(),
            input: String::new(),
            cursor: 0,
            composer_anchor: None,
            input_undo: Vec::new(),
            input_redo: Vec::new(),
            composer_origin: (0, 0),
            composer_usable: 1,
            composer_first_row: 0,
            composer_visible_rows: 1,
            composer_last_click: None,
            composer_word_selected: false,
            attachments: Vec::new(),
            history: Vec::new(),
            history_pos: None,
            draft: String::new(),
            scroll: 0,
            follow: true,
            mouse_row: None,
            context_hit: None,
            transcript_origin_y: 0,
            visual_revision: 0,
            visual_cache: std::cell::RefCell::new(None),
            follow_ups: Vec::new(),
            follow_up_focus: None,
            follow_up_rows: Vec::new(),
            detail_rows: Vec::new(),
            follow_up_line_indices: Vec::new(),
            notification: None,
            selection_anchor: None,
            selection: None,
            selection_anchor_key: None,
            selection_key: None,
            home_selection_anchor: None,
            home_selection: None,
            home_selection_lines: Vec::new(),
            home_selection_origin: (0, 0),
            home_selection_width: 0,
            rail_selection_anchor: None,
            rail_selection: None,
            rail_selection_lines: Vec::new(),
            rail_selection_origin: (0, 0),
            rail_selection_width: 0,
            pending_cd: None,
            cd_picker: None,
            pending_submit: false,
            busy: false,
            stream_answer: None,
            stream_answer_first: None,
            stream_think: None,
            stream_reasoning_boundary: None,
            stream_wave: [0; crate::motion::WAVE_BUCKETS],
            stream_wave_at: 0,
            stream_last_ms: 0,
            turn_started_ms: 0,
            approval: None,
            context: String::new(),
            delegator: None,
            subagents: Vec::new(),
            delegation_root: None,
            focus_agent: None,
            focus_attention: None,
            model: String::new(),
            context_window_used: None,
            context_compaction_used: None,
            context_window_size: None,
            context_window_source: None,
            context_model: String::new(),
            context_provider: String::new(),
            context_window_override_active: false,
            context_discovery_key: None,
            context_window_cache: std::collections::HashMap::new(),
            reasoning_effort: None,
            mode: crate::mode::Mode::default(),
            turn_mode: None,
            autonomy: crate::mode::Autonomy::default(),
            graph_attention: None,
            graph_index: crate::tui::graph_index::GraphIndex::idle(),
            graph_status_rx: None,
            launch_rx: None,
            graph_status: None,
            settings_cache: None,
            verb_row: None,
            root: String::new(),
            launch_root: PathBuf::new(),
            vault: String::new(),
            view_width: 80,
            view_height: 20,
            quit: false,
            ctrl_c_armed: false,
            cancel_turn: false,
            completion: CompletionState::default(),
            mentions: MentionState::default(),
            steer_next: false,
            pending_shell: None,
            pending_consent: None,
            sandbox_notice_shown: false,
            surface: crate::tui::surface::Surface::Chat,
            surface_focus: crate::tui::surface::FocusOwner::Chat,
            surface_back: Vec::new(),
            surface_keymap: crate::tui::keymap::Keymap::new(),
            theme: Theme::Default,
            screen_reader: ScreenReaderMode::Off,
            thinking_view: ThinkingView::Auto,
            tool_cards: true,
            detail_mode: DetailMode::Calm,
            dossier: false,
            screen_width: 80,
            expanded_tools: std::collections::HashSet::new(),
            fold_pos: std::collections::HashMap::new(),
            motion: crate::motion::MotionPolicy::default(),
            transcript_pane: TranscriptPane::new(),
            tasks_pane: TasksPane::new(),
            jobs: std::sync::Arc::new(std::sync::Mutex::new(Jobs::new())),
            diff_pane: DiffPane::new(),
            pane_layout: 0,
            active_pane: 0,
            overlay_stack: crate::tui::overlays::OverlayStack::new(),
            slash: crate::tui::slash::SlashMenu::new(),
            // Read from the credential store by `tui::run`, not here: a unit
            // test must never open the keyring.
            account: None,
            project: None,
            remote_team: Vec::new(),
            team_fetch_at: None,
            team_remote_tx,
            team_remote_rx,
            login_tx,
            login_rx,
            login_busy: false,
            login_started: None,
            login_prompt: None,
            login_cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            config: crate::Config::default(),
            config_path: std::path::PathBuf::new(),
            ctx: None,
            verb_tx,
            verb_rx,
            progress_tx,
            progress_rx,
            progress_lines: VecDeque::new(),
            progress_hidden: false,
            running_verb: None,
            verb_cancel: None,
            provider_test_tx,
            provider_test_rx,
            mcp_token_tx,
            mcp_token_rx,
            mcp_token_inflight: false,
            pending_mcp_token: None,
            mint_token_after_login: false,
            models_tx,
            models_rx,
            model_cache: BTreeMap::new(),
            models_inflight: BTreeSet::new(),
            model_request_seq: 0,
            model_latest: BTreeMap::new(),
            back_stack: Vec::new(),
            focus_owner: "chat".to_string(),
            keymap: None,
        }
    }

    /// Seed the transcript from a session file, so a session that is continued
    /// continues the conversation that was actually had.
    ///
    /// The rows land behind the brief rather than on screen: whoever calls this
    /// at startup leaves `home_visible` set, and `esc` is what puts them in
    /// front of the person. Nothing is re-read later, so the transcript and the
    /// file cannot disagree about what was said.
    /// Auto-generated title from this conversation's own prompts.
    ///
    /// Derived from the visible entries so a resumed conversation and a fresh
    /// one name themselves the same way, and generated `chat-N` filenames never
    /// stand in for a title.
    pub fn session_title(&self) -> String {
        crate::session::title_from_prompts(
            self.entries
                .iter()
                .filter(|entry| entry.role == EntryRole::User)
                .map(|entry| entry.text.as_str()),
        )
    }

    pub fn seed(&mut self, session: &Session) {
        self.clear_follow_ups();
        // The Deck is part of the conversation, not the process: a resumed
        // session gets its delegated fleet back with the messages.
        self.subagents = session
            .subagents
            .iter()
            .map(crate::tui::agents::from_record)
            .collect();
        for message in &session.messages {
            let role = match message.role {
                Role::User => EntryRole::User,
                Role::Assistant => EntryRole::Answer,
                Role::System | Role::Tool => EntryRole::Info,
            };
            let mut stats = None;
            let mut text = message.content.clone();
            // A compacted session on disk opens as the same card `/compact`
            // drew when it ran: the header says what happened, the body is the
            // summary markdown, not a generic info row.
            if message.role == Role::System
                && let Some(rest) = message.content.strip_prefix("Compacted summary of ")
            {
                let (head, body) = rest.split_once(":\n\n").unwrap_or((rest, ""));
                let count = head
                    .split_whitespace()
                    .next()
                    .filter(|word| word.chars().all(|ch| ch.is_ascii_digit()))
                    .unwrap_or("past");
                stats = Some(format!("{count} messages summarised"));
                text = body.trim().to_string();
            }
            let role = if message.role == Role::System
                && message.content.starts_with("Compacted summary of ")
            {
                EntryRole::Compaction
            } else {
                role
            };
            self.entries.push(Entry {
                role,
                text,
                at_ms: message.at_ms,
                live: false,
                expanded: false,
                group_expanded: false,
                group_touched: false,
                agent_failed: false,
                agent_run_id: None,
                duration_ms: None,
                stats,
                turn_detail: None,
                tool_call_id: None,
                tool_detail: None,
                tool_name: None,
                card: None,
                follow_ups: Vec::new(),
            });
        }
        self.touch_visual();
        self.follow = true;
    }

    /// Record the two paths the header shows.
    pub fn set_paths(&mut self, root: String, vault: String) {
        self.root = root;
        self.vault = vault;
    }

    /// Fold one delegated-child event into both views: the Deck's roster and
    /// the chat transcript. The delegate tool row becomes the live child row
    /// in place, so one delegation reads as one calm block that runs, then
    /// settles with its stats instead of leaving a tool row and a report row
    /// side by side.
    pub fn apply_subagent(&mut self, event: crate::provider::SubagentEvent, session_id: &str) {
        use crate::provider::SubagentKind;
        use crate::tui::agents::{AgentStatus, ChildInfo};

        let detail = event
            .detail
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        let now = crate::session::now_ms();
        let started_at = if event.at_ms > 0 { event.at_ms } else { now };
        let known = self
            .subagents
            .iter()
            .position(|child| child.agent_id == event.run_id);
        let tracked = self.entries.iter().position(|entry| {
            entry.role == EntryRole::Agent
                && entry.agent_run_id.as_deref() == Some(event.run_id.as_str())
        });
        match event.kind {
            SubagentKind::Started => {
                if known.is_none() {
                    self.subagents.push(ChildInfo {
                        agent_id: event.run_id.clone(),
                        parent_id: None,
                        root_id: None,
                        session_id: Some(session_id.to_string()),
                        role: event.name.clone(),
                        task: event.task.clone(),
                        status: AgentStatus::Running,
                        spawn_seq: self.subagents.len() as u64 + 1,
                        depth: 1,
                        model: (!self.model.is_empty()).then(|| self.model.clone()),
                        worktree: None,
                        unread: true,
                        remote: true,
                        activity: vec![format!("delegated: {}", event.task)],
                        usage: event.usage,
                        started_ms: Some(started_at),
                        finished_ms: None,
                        current: Some("delegated".to_string()),
                    });
                }
                let target = tracked.or_else(|| {
                    self.entries.iter().rposition(|entry| {
                        entry.role == EntryRole::Tool
                            && entry.tool_name.as_deref() == Some("delegate")
                            && entry.tool_call_id.is_some()
                    })
                });
                match target {
                    Some(index) => {
                        if let Some(entry) = self.entries.get_mut(index) {
                            entry.role = EntryRole::Agent;
                            entry.live = true;
                            entry.agent_failed = false;
                            entry.agent_run_id = Some(event.run_id.clone());
                            entry.text = event.task.clone();
                            entry.tool_call_id = None;
                            entry.tool_name = Some(event.name.clone());
                            entry.tool_detail = None;
                            entry.card = None;
                            entry.at_ms = started_at;
                            entry.duration_ms = None;
                            entry.stats = None;
                            entry.expanded = false;
                        }
                    }
                    None => {
                        self.push(EntryRole::Agent, event.task.clone());
                        if let Some(entry) = self.entries.last_mut() {
                            entry.live = true;
                            entry.agent_failed = false;
                            entry.agent_run_id = Some(event.run_id.clone());
                            entry.at_ms = started_at;
                            entry.tool_name = Some(event.name.clone());
                            entry.tool_detail = None;
                        }
                    }
                }
                self.touch_visual();
            }
            SubagentKind::Progress => {
                if let Some(child) = known.and_then(|index| self.subagents.get_mut(index)) {
                    child.status = AgentStatus::Running;
                    if !detail.is_empty() {
                        child.current = Some(detail.clone());
                        child.activity.push(detail.clone());
                    }
                }
                if let Some(entry) = tracked.and_then(|index| self.entries.get_mut(index)) {
                    entry.live = true;
                    if !detail.is_empty() {
                        entry.tool_detail = Some(detail);
                    }
                }
                self.touch_visual();
            }
            SubagentKind::Returned | SubagentKind::Failed => {
                let failed = event.kind == SubagentKind::Failed;
                let (status, label) = if failed {
                    (AgentStatus::Failed, "failed")
                } else {
                    (AgentStatus::Done, "returned")
                };
                if let Some(child) = known.and_then(|index| self.subagents.get_mut(index)) {
                    child.status = status;
                    child.usage = event.usage;
                    child.finished_ms = Some(started_at);
                    child.current = None;
                    child.activity.push(format!("{label}: {detail}"));
                }
                let finished_at = started_at;
                let start_ms = tracked
                    .and_then(|index| self.entries.get(index))
                    .map(|entry| entry.at_ms)
                    .or_else(|| {
                        known
                            .and_then(|index| self.subagents.get(index))
                            .and_then(|child| child.started_ms)
                    });
                let duration = start_ms
                    .map(|start| finished_at.saturating_sub(start).max(0))
                    .unwrap_or(0);
                let stats = format_agent_stats(duration, event.usage);
                let target = tracked.or_else(|| {
                    self.entries.iter().rposition(|entry| {
                        entry.role == EntryRole::Agent && entry.live && entry.agent_run_id.is_none()
                    })
                });
                match target {
                    Some(index) => {
                        if let Some(entry) = self.entries.get_mut(index) {
                            entry.live = false;
                            entry.agent_failed = failed;
                            entry.agent_run_id = Some(event.run_id.clone());
                            entry.duration_ms = Some(duration);
                            entry.stats = Some(stats);
                            entry.text = event.task.clone();
                            entry.tool_name = Some(event.name.clone());
                            if !detail.is_empty() {
                                entry.tool_detail = Some(detail);
                            }
                        }
                    }
                    None => {
                        self.push(EntryRole::Agent, event.task.clone());
                        if let Some(entry) = self.entries.last_mut() {
                            entry.live = false;
                            entry.agent_failed = failed;
                            entry.agent_run_id = Some(event.run_id.clone());
                            entry.at_ms = finished_at.saturating_sub(duration);
                            entry.duration_ms = Some(duration);
                            entry.stats = Some(stats);
                            entry.tool_name = Some(event.name.clone());
                            if !detail.is_empty() {
                                entry.tool_detail = Some(detail);
                            }
                        }
                    }
                }
                self.touch_visual();
            }
        }
    }

    /// Write the live fleet back into the session before it is saved. This is
    /// the only bridge between the Deck's mirror and the file a resume reads.
    pub fn sync_subagents(&mut self, session: &mut Session) {
        session.subagents = self
            .subagents
            .iter()
            .map(crate::tui::agents::to_record)
            .collect();
    }

    /// The turn ended. A child that never reported cannot keep claiming to be
    /// running: the Deck says it was cut off with the turn rather than showing
    /// a live spinner forever.
    pub fn settle_subagents(&mut self) {
        let now = crate::session::now_ms();
        for child in &mut self.subagents {
            if child.remote && child.status == crate::tui::agents::AgentStatus::Running {
                child.status = crate::tui::agents::AgentStatus::Killed;
                child.finished_ms.get_or_insert(now);
                child
                    .activity
                    .push("turn ended before this child reported".to_string());
            }
        }
        for entry in &mut self.entries {
            if entry.role == EntryRole::Agent && entry.live {
                let duration = now.saturating_sub(entry.at_ms).max(0);
                entry.live = false;
                entry.agent_failed = true;
                entry.duration_ms = Some(duration);
                entry.stats = Some(format_agent_stats(duration, None));
            }
        }
        self.touch_visual();
    }

    /// Append one entry and snap the view to it.
    ///
    /// The first entry is also what takes the brief off screen: a welcome that
    /// stayed at the top of a long conversation would only push the answer
    /// down. `/home` brings it back, which is why it is a flag and not a
    /// consequence of the transcript being empty.
    pub fn push(&mut self, role: EntryRole, text: impl Into<String>) {
        let text: String = text.into();
        // `/evidence` writes a readable header as its first line. Lift the
        // subject out and open the five-page overlay, but keep the whole text:
        // the transcript and the session file must show the same honest header.
        // This detects an answer shape, never a second command list — the verb
        // and its single registry row remain the only definitions.
        if role == EntryRole::Answer
            && let Some(rest) = text.strip_prefix(crate::tui::commands::evidence::ENVELOPE_MARKER)
            && let Some((subject, _)) =
                rest.split_once(crate::tui::commands::evidence::HEADER_SUFFIX)
        {
            let subject = subject.to_string();
            crate::tui::overlays::present(
                self,
                Box::new(crate::tui::overlays::EvidenceOverlay::with_subject(subject)),
            );
        }
        self.entries.push(Entry {
            role,
            text,
            // The same clock the session file records against, so a resumed
            // transcript and a live one put the same kind of stamp on a row.
            at_ms: crate::session::now_ms(),
            live: false,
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
        });
        self.home_visible = false;
        self.home_reset_cursor();
        self.touch_visual();
        // The person's own turn is an explicit request to look at it, so it
        // snaps the view. Work the agent does afterwards (a tool row, a card,
        // an info notice) must not yank someone who scrolled up to read — that
        // is what `follow` is for.
        if role == EntryRole::User {
            self.follow = true;
        }
    }

    /// One streamed text piece: appended to the turn's live answer entry,
    /// which is created on the first piece and marked live until the turn
    /// finishes. Coalescing here means the entry count never grows with the
    /// token count.
    pub fn append_stream_delta(&mut self, piece: &str) {
        let index = match self.stream_answer {
            Some(index) if index < self.entries.len() => index,
            _ => {
                self.entries.push(Entry {
                    role: EntryRole::Answer,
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
                });
                let index = self.entries.len() - 1;
                self.stream_answer = Some(index);
                if self.stream_answer_first.is_none() {
                    self.stream_answer_first = Some(index);
                }
                index
            }
        };
        if let Some(entry) = self.entries.get_mut(index) {
            entry.text.push_str(piece);
        }
        self.touch_visual();
        self.note_stream(piece.chars().count());
        // Deliberately no `follow = true` here: a token is not a request to
        // look at it. Forcing the view back to the bottom on every delta
        // yanked the viewport out from under anyone who had scrolled up to
        // read — the stream fought the reader, and the reader lost.
        self.home_visible = false;
    }

    /// Record arrival for the waveform and the stall read.
    ///
    /// Buckets are half a second wide: fast enough to show a burst, slow
    /// enough that the waveform reads as cadence instead of as a flicker. A
    /// gap longer than the window empties it, which is the honest picture of
    /// a model that has stopped producing.
    fn note_stream(&mut self, chars: usize) {
        let now = crate::session::now_ms();
        if self.stream_wave_at == 0 {
            self.stream_wave_at = now;
        }
        let step = bucket_ms();
        let missed = ((now - self.stream_wave_at) / step).clamp(0, self.stream_wave.len() as i64);
        for _ in 0..missed {
            self.stream_wave.rotate_left(1);
            self.stream_wave[self.stream_wave.len() - 1] = 0;
            self.stream_wave_at += step;
        }
        let last = self.stream_wave.len() - 1;
        self.stream_wave[last] =
            self.stream_wave[last].saturating_add(chars.min(u32::MAX as usize) as u32);
        self.stream_last_ms = now;
    }

    /// The model has gone quiet mid-turn, long enough that "still working"
    /// would be a guess. The status row says what is actually true instead of
    /// letting a spinner imply progress that is not happening.
    pub fn stream_stalled(&self) -> bool {
        self.stream_last_ms != 0
            && (self.stream_answer.is_some() || self.stream_think.is_some())
            && crate::session::now_ms().saturating_sub(self.stream_last_ms) >= STALL_AFTER_MS
    }

    /// The half-open entry range of the turn containing `index`.
    ///
    /// A turn starts at a user prompt and runs to the next prompt. Entries
    /// before the first prompt share the opening range, which keeps ad-hoc
    /// transcripts and resumed sessions grouped without inventing a user row.
    fn turn_range(&self, index: usize) -> (usize, usize) {
        let len = self.entries.len();
        if len == 0 {
            return (0, 0);
        }
        let index = index.min(len - 1);
        let start = self.entries[..=index]
            .iter()
            .rposition(|entry| entry.role == EntryRole::User)
            .unwrap_or(0);
        let skip = usize::from(self.entries[start].role == EntryRole::User);
        let end = self.entries[start..]
            .iter()
            .enumerate()
            .skip(skip)
            .find(|(_, entry)| entry.role == EntryRole::User)
            .map(|(offset, _)| start + offset)
            .unwrap_or(len);
        (start, end)
    }

    /// Every entry of one group kind in the turn that contains `index`, in
    /// chronological order. Grouping by turn rather than by adjacency is what
    /// folds interleaved reasoning and tool calls into one summary each.
    fn turn_group_indices(&self, index: usize, kind: TurnGroupKind) -> Vec<usize> {
        let (start, end) = self.turn_range(index);
        (start..end)
            .filter(|&i| {
                let entry = &self.entries[i];
                match kind {
                    TurnGroupKind::Thinking => entry.role == EntryRole::Thinking,
                    TurnGroupKind::Work => Self::is_work_role(entry.role),
                }
            })
            .collect()
    }

    fn thinking_group_open(&self, first: usize) -> bool {
        self.entries.get(first).is_some_and(|entry| entry.expanded)
    }

    fn work_group_open(&self, first: usize) -> bool {
        self.entries
            .get(first)
            .is_some_and(|entry| entry.group_expanded)
    }

    /// Open or fold every reasoning phase in the turn containing `index`.
    pub fn toggle_thinking_group(&mut self, index: usize) {
        let indices = self.turn_group_indices(index, TurnGroupKind::Thinking);
        let Some(&first) = indices.first() else {
            return;
        };
        let open = self.entries[first].expanded;
        for entry_index in indices {
            if let Some(entry) = self.entries.get_mut(entry_index) {
                entry.expanded = !open;
            }
        }
        self.touch_visual();
    }

}
