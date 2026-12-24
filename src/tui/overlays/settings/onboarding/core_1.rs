impl Stage {
    /// The five stops the hairline counts. `Answer` belongs to the proof and
    /// `Key` to the model, because they are the second half of those stories,
    /// not new topics.
    fn order(self) -> usize {
        match self {
            Stage::Trust => 0,
            Stage::Prove | Stage::Answer => 1,
            Stage::Model | Stage::Key => 2,
            Stage::Code => 3,
            Stage::Agents => 4,
            Stage::Set => 5,
        }
    }

    /// The stage's name in `[onboarding]`. `Answer` is the proof's own page and
    /// `Key` is part of the model stage, so neither invents a name.
    fn name(self) -> Option<&'static str> {
        match self {
            Stage::Trust => Some("trust"),
            Stage::Prove | Stage::Answer => Some("prove"),
            Stage::Model | Stage::Key => Some("model"),
            Stage::Code => Some("code"),
            Stage::Agents => Some("agents"),
            Stage::Set => None,
        }
    }

    fn next(self) -> Stage {
        match self {
            Stage::Trust => Stage::Prove,
            Stage::Prove => Stage::Answer,
            Stage::Answer => Stage::Model,
            Stage::Model | Stage::Key => Stage::Code,
            Stage::Code => Stage::Agents,
            Stage::Agents | Stage::Set => Stage::Set,
        }
    }

    /// The page `b` walks back to. Both halves of the proof and of the model
    /// are one stop each, so back always crosses a stage, never just a sub-page.
    fn previous(self) -> Option<Stage> {
        match self {
            Stage::Trust => None,
            Stage::Prove => Some(Stage::Trust),
            Stage::Answer => Some(Stage::Prove),
            Stage::Model => Some(Stage::Answer),
            Stage::Key => Some(Stage::Model),
            // The key page is a sub-page of the model: back from the code page
            // returns to the ladder, not to a field that was already stored.
            Stage::Code => Some(Stage::Model),
            Stage::Agents => Some(Stage::Code),
            Stage::Set => Some(Stage::Agents),
        }
    }

    /// Every stage name at or after this one, for `esc`.
    fn remaining(self) -> &'static [&'static str] {
        const NAMES: [&str; 5] = ["trust", "prove", "model", "code", "agents"];
        &NAMES[self.order().min(NAMES.len())..]
    }
}
impl LadderRow {
    fn label(&self) -> String {
        match self {
            LadderRow::Env { variable, .. } => variable.clone(),
            LadderRow::Stored { provider } => (*provider).to_string(),
            LadderRow::Preset { provider } => known_providers()
                .into_iter()
                .find(|info| info.name == *provider)
                .map(|info| info.display_name.to_string())
                .unwrap_or_else(|| provider.to_string()),
            LadderRow::Paste => "paste a key".to_string(),
            LadderRow::Skip => "skip".to_string(),
        }
    }

    fn detail(&self) -> String {
        match self {
            LadderRow::Env { .. } => "in this shell".to_string(),
            LadderRow::Stored { .. } => "already stored".to_string(),
            LadderRow::Preset { provider } => known_providers()
                .into_iter()
                .find(|info| info.name == *provider)
                .map(|info| {
                    if !info.requires_key {
                        "keyless · runs on this machine".to_string()
                    } else if info.env_var.is_empty() {
                        "paste a key".to_string()
                    } else {
                        info.env_var.to_string()
                    }
                })
                .unwrap_or_else(|| "provider".to_string()),
            LadderRow::Paste => format!("{} presets · any key", providers_for_paste().len()),
            LadderRow::Skip => "stay keyless for now".to_string(),
        }
    }
}
impl OnboardingOverlay {
    /// The automatic tour: dismissal writes the record.
    pub fn first_run() -> Self {
        Self {
            visible: false,
            stage: Stage::Trust,
            ladder: Vec::new(),
            selected: 0,
            query: String::new(),
            searching: false,
            paste: 0,
            key: None,
            key_provider: None,
            probe: Probe::Idle,
            pending_activate: None,
            answer: None,
            demo_error: None,
            code: CodeFacts::default(),
            hosts: Vec::new(),
            host_cursor: 0,
            host_note: None,
            show_rules: false,
            note: None,
            completed: Vec::new(),
            skipped: Vec::new(),
            record_on_close: true,
        }
    }

    /// `/onboarding`: the same pages, current state, no writes.
    pub fn replay() -> Self {
        Self {
            record_on_close: false,
            ..Self::first_run()
        }
    }

    // ------------------------------------------------------------ the state

    fn rebuild_ladder(&mut self) {
        let stored = stored_provider_keys();
        let mut rows = Vec::new();
        let mut from_env: Vec<&'static str> = Vec::new();
        for info in known_providers() {
            if let Some((_, variable)) = info.env_key() {
                from_env.push(info.name);
                rows.push(LadderRow::Env {
                    provider: info.name,
                    variable,
                });
            }
        }
        for info in known_providers() {
            if stored.contains_key(info.name) && !from_env.contains(&info.name) {
                rows.push(LadderRow::Stored {
                    provider: info.name,
                });
            }
        }
        // The whole standard catalogue is searchable here. `custom` is left to
        // the Paste row because it needs a base URL this page cannot ask for.
        for info in known_providers() {
            if info.name == "custom"
                || from_env.contains(&info.name)
                || stored.contains_key(info.name)
            {
                continue;
            }
            rows.push(LadderRow::Preset {
                provider: info.name,
            });
        }
        rows.push(LadderRow::Paste);
        rows.push(LadderRow::Skip);
        self.ladder = rows;
        self.selected = 0;
    }

    fn refresh_code(&mut self, ctx: &AppContext) {
        let status = crate::tui::graph_state(ctx);
        self.code = CodeFacts {
            vault: ctx.vault_path.exists(),
            indexed: status.indexed,
            files: status.files,
            symbols: status.symbols,
        };
    }

    fn rebuild_hosts(&mut self, ctx: &AppContext) {
        let Some(home) = crate::mcp::clients::home_dir() else {
            self.hosts.clear();
            return;
        };
        self.hosts = crate::mcp::clients::detect(&home)
            .into_iter()
            .map(|kind| {
                let registered =
                    crate::mcp::clients::status_for_workspace(kind, &home, Some(&ctx.root), "")
                        .registered;
                HostRow {
                    name: kind.name(),
                    display: host_display(kind),
                    registered,
                    // A host that is already registered is not work; one that
                    // is installed and missing the entry is the whole point of
                    // the page, so it starts ticked.
                    ticked: !registered,
                }
            })
            .collect();
    }

    fn record(&mut self, name: &'static str) {
        if !self.completed.iter().any(|done| done == name) {
            self.completed.push(name.to_string());
        }
        self.skipped.retain(|skipped| skipped != name);
    }

    fn skip_stage(&mut self, name: &'static str) {
        if !self.completed.iter().any(|done| done == name) {
            self.skipped.push(name.to_string());
        }
    }

    /// Write the record and the mirrored flag. Best-effort: a read-only config
    /// must not trap a person on the tour.
    fn finish(&mut self, app: &mut App) {
        if !self.record_on_close {
            return;
        }
        let mut config = app.config.clone();
        config.onboarding = Some(OnboardingRecord {
            version: ONBOARDING_VERSION,
            completed: self.completed.clone(),
            skipped: self.skipped.clone(),
        });
        let ui = config.ui.get_or_insert_default();
        ui.onboarded = Some(true);
        ui.onboarding_version = Some(ONBOARDING_VERSION);
        let _ = config.save(&app.config_path);
        app.config = config;
    }

    fn close(&mut self, app: &mut App) -> OverlayAction {
        self.finish(app);
        OverlayAction::Close
    }

    /// `s`: this stage is done being looked at.
    fn skip_current(&mut self, app: &mut App) -> OverlayAction {
        if self.stage == Stage::Set {
            return self.close(app);
        }
        if let Some(name) = self.stage.name() {
            self.skip_stage(name);
        }
        self.stage = self.stage.next();
        self.note = None;
        if self.stage == Stage::Code
            && let Some(ctx) = app.ctx.as_ref()
        {
            self.refresh_code(ctx);
        }
        OverlayAction::None
    }

    /// `esc`: leave the rest, and record what was left.
    fn skip_rest(&mut self, app: &mut App) -> OverlayAction {
        for name in self.stage.remaining() {
            self.skip_stage(name);
        }
        self.close(app)
    }

    /// The (label, value) rows the answer page prints, from the same story
    /// `mn demo` renders — not a copy of its text.
    fn run_demo(&mut self, app: &mut App) -> Result<(), String> {
        let Some(ctx) = app.ctx.as_ref() else {
            return Err("no session to read the vault from".to_string());
        };
        let engine = ctx.open_vault().map_err(|error| format!("{error:#}"))?;
        let scenario = crate::demo::Scenario::bundled().map_err(|error| format!("{error:#}"))?;
        let story = crate::demo::seed(&engine, &scenario, crate::session::now_ms())
            .map_err(|error| format!("{error:#}"))?;
        self.answer = Some((story.question.clone(), answer_rows(&story)));
        self.demo_error = None;
        Ok(())
    }

    /// Point a turn at a provider, without touching its key: an environment
    /// variable or a stored key is already where a turn looks.
    fn activate(app: &mut App, preset: &ProviderInfo) -> Result<(), String> {
        let mut config = app.config.clone();
        let mut section = config.provider.clone().unwrap_or_default();
        let changed = section.name.as_deref() != Some(preset.name);
        section.kind = Some(preset.kind.name().to_string());
        section.name = Some(preset.name.to_string());
        section.base_url = Some(preset.default_base_url.to_string());
        let model_empty = section
            .model
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty();
        if changed || model_empty {
            section.model = Some(preset.default_model.to_string());
            // Rates and effort belong to the family that was active; a gateway
            // that never heard of an effort level answers 400.
            section.input_per_mtok = None;
            section.output_per_mtok = None;
            section.reasoning_effort = None;
        }
        config.provider = Some(section);
        config
            .save(&app.config_path)
            .map_err(|error| format!("cannot save the provider: {error:#}"))?;
        app.config = config;
        Ok(())
    }

    /// Open the key page with a preset already chosen.
    fn open_key_page(&mut self, preset: &ProviderInfo) {
        self.key = Some(KeyForm::new(preset.name, preset.display_name));
        self.key_provider = Some(preset.name);
        self.probe = Probe::Idle;
        self.note = None;
        self.stage = Stage::Key;
    }

    /// Enter on the ladder.
    fn take_ladder_row(&mut self, app: &mut App) -> OverlayAction {
        let Some(row) = self.ladder.get(self.selected).cloned() else {
            return OverlayAction::None;
        };
        let provider_name = match &row {
            LadderRow::Env { provider, .. }
            | LadderRow::Stored { provider }
            | LadderRow::Preset { provider } => Some(*provider),
            LadderRow::Paste | LadderRow::Skip => None,
        };
        if let Some(name) = provider_name {
            if let Some(preset) = known_providers().into_iter().find(|info| info.name == name) {
                if matches!(row, LadderRow::Preset { .. }) && preset.requires_key {
                    // A hosted preset still needs a credential; the local
                    // ones and rows with a key already present go straight in.
                    self.open_key_page(&preset);
                } else {
                    match Self::activate(app, &preset) {
                        Ok(()) => {
                            self.record("model");
                            self.stage = Stage::Code;
                            if let Some(ctx) = app.ctx.as_ref() {
                                self.refresh_code(ctx);
                            }
                            self.note = Some((
                                false,
                                format!("{} is active — nothing was copied", preset.display_name),
                            ));
                        }
                        Err(error) => self.note = Some((true, error)),
                    }
                }
            }
            return OverlayAction::None;
        }
        match row {
            LadderRow::Paste => {
                let preset = providers_for_paste()
                    .into_iter()
                    .nth(self.paste)
                    .or_else(|| providers_for_paste().into_iter().next());
                if let Some(preset) = preset {
                    self.open_key_page(&preset);
                }
            }
            LadderRow::Skip => {
                self.skip_stage("model");
                self.stage = Stage::Code;
                if let Some(ctx) = app.ctx.as_ref() {
                    self.refresh_code(ctx);
                }
            }
            _ => {}
        }
        OverlayAction::None
    }

    /// After a key is stored: one real 10-token completion, on a thread, so the
    /// page keeps drawing while the provider thinks.
    fn start_probe(&mut self, app: &mut App) {
        let Some(name) = self.key_provider else {
            return;
        };
        let Some(preset) = known_providers().into_iter().find(|info| info.name == name) else {
            return;
        };
        let key = match get_provider_key(name).ok().flatten() {
            Some(key) if !key.trim().is_empty() => key,
            _ => {
                self.probe = Probe::Failed {
                    detail: "the key was stored but could not be read back".to_string(),
                };
                return;
            }
        };
        self.probe = Probe::Testing;
        let tx = app.provider_test_tx.clone();
        let provider = name.to_string();
        std::thread::spawn(move || {
            let (success, message, count) = match probe_provider(
                preset.kind,
                preset.default_base_url,
                preset.default_model,
                &key,
                Some(preset.name),
            ) {
                Ok(probe) => (
                    true,
                    format!("{} ms · {} models", probe.latency_ms, probe.model_count),
                    probe.model_count,
                ),
                Err(error) => (false, format!("{error:#}"), 0),
            };
            let _ = tx.send(ProviderTestResult {
                index: 0,
                provider,
                success,
                message,
                model_count: count,
                timestamp: String::new(),
            });
        });
    }

    /// Enter on the agents page: register what is ticked, through the same
    /// `mcp::add` the `mn mcp add` verb and the setup wizard use.
    fn register_hosts(&mut self, app: &mut App) {
        let ticked: Vec<HostRow> = self
            .hosts
            .iter()
            .filter(|host| host.ticked)
            .cloned()
            .collect();
        if ticked.is_empty() {
            self.host_note = Some("nothing ticked — no host was changed".to_string());
            return;
        }
        let Some(ctx) = app.ctx.clone() else {
            self.host_note = Some("no session context to register from".to_string());
            return;
        };
        let names: Vec<String> = ticked.iter().map(|host| host.name.to_string()).collect();
        let profile = memnoth_capability::Profile::from_name(&ctx.profile())
            .unwrap_or(memnoth_capability::Profile::Full);
        let options = crate::mcp::AddOptions {
            client_names: &names,
            profile: Some(profile),
            url: None,
            token: None,
            token_env: None,
            db: Some(ctx.vault_path.clone()),
            team: None,
            local: true,
            allow_writes: false,
            dry_run: false,
            home: None,
        };
        match crate::mcp::add(&ctx, options) {
            Ok(report) => {
                let registered = report
                    .results
                    .iter()
                    .filter(|status| status.registered)
                    .count();
                for host in &mut self.hosts {
                    if let Some(status) = report
                        .results
                        .iter()
                        .find(|status| status.client == host.name)
                    {
                        host.registered = status.registered;
                        host.ticked = false;
                    }
                }
                self.host_note = Some(format!(
                    "{registered} registered — restart the host to load it"
                ));
            }
            Err(error) => self.host_note = Some(format!("registration failed: {error:#}")),
        }
    }

    /// Ladder positions that match the current search. The selection is always
    /// one of these, so Enter cannot act on a row the person cannot see.
    fn visible_indices(&self) -> Vec<usize> {
        let query = self.query.trim().to_ascii_lowercase();
        self.ladder
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                query.is_empty()
                    || row.label().to_ascii_lowercase().contains(&query)
                    || row.detail().to_ascii_lowercase().contains(&query)
            })
            .map(|(index, _)| index)
            .collect()
    }

    fn move_ladder(&mut self, delta: isize) {
        let visible = self.visible_indices();
        if visible.is_empty() {
            return;
        }
        let at = visible
            .iter()
            .position(|index| *index == self.selected)
            .unwrap_or(0);
        let next = (at as isize + delta).rem_euclid(visible.len() as isize) as usize;
        self.selected = visible[next];
    }

    /// `←→` on the key page: which provider the paste is for.
    fn cycle_paste_provider(&mut self, delta: isize) {
        let presets = providers_for_paste();
        if presets.is_empty() {
            return;
        }
        let count = presets.len() as isize;
        self.paste = ((self.paste as isize + delta).rem_euclid(count)) as usize;
        let preset = &presets[self.paste];
        self.key = Some(KeyForm::new(preset.name, preset.display_name));
        self.key_provider = Some(preset.name);
        self.probe = Probe::Idle;
    }
}
