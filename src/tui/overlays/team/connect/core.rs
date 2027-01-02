impl Tone {
    fn marker(self) -> &'static str {
        match self {
            Tone::Info => "›",
            Tone::Good => "✓",
            Tone::Bad => "✗",
        }
    }

    fn color(self) -> Color {
        let t = tokens();
        match self {
            Tone::Info => t.muted,
            Tone::Good => t.success,
            Tone::Bad => t.error,
        }
    }
}
impl ProviderRow {
    /// The label is a literal contract (key-source wording included); only the
    /// semantic role behind it changes with the palette.
    fn status(&self) -> (&'static str, Color) {
        let t = tokens();
        if self.testing {
            ("◐ testing", t.muted)
        } else if let Some((ok, _)) = &self.last {
            if *ok {
                ("● ready", t.success)
            } else {
                ("✗ failed", t.error)
            }
        } else if self.active {
            ("● active", t.success)
        } else if self.has_key {
            ("● key set", t.success)
        } else {
            ("○ no key", t.warning)
        }
    }

    /// The active marker. `·` rather than a blank keeps the name column aligned
    /// and says "not this one" without looking like a bullet list.
    fn marker(&self) -> &'static str {
        if self.active { "★" } else { " " }
    }

    fn test_detail(&self) -> String {
        match &self.last {
            Some((true, message)) => message.clone(),
            Some((false, _)) => "failed · i says why".to_string(),
            None => "—".to_string(),
        }
    }
}
impl ConnectOverlay {
    pub fn new() -> Self {
        Self {
            visible: false,
            rows: Vec::new(),
            selected: None,
            table: TableState::default(),
            key: None,
            delete_armed: None,
            info: None,
            info_scroll: 0,
            note: None,
        }
    }

    /// Rebuild every row from the config and the credential store.
    fn reload(&mut self, app: &App) {
        let settings = Settings::load(&app.config).ok();
        let section = app.config.provider.clone().unwrap_or_default();
        let configured_name = section.name.clone();
        let configured_kind = section.kind.clone();
        let configured_base = section.base_url.clone();
        let configured_model = section.model.clone();

        // Test results belong to a provider, not to a position in the list.
        let previous: PreviousTests = self
            .rows
            .iter()
            .map(|row| (row.name, (row.last.clone(), row.model_count)))
            .collect();

        let stored_keys = stored_provider_keys();
        self.rows = known_providers()
            .into_iter()
            .map(|info| {
                let active = configured_name.as_deref() == Some(info.name)
                    || (configured_name.is_none()
                        && configured_kind
                            .as_deref()
                            .map(|kind| kind.eq_ignore_ascii_case(info.kind.name()))
                            .unwrap_or(false));

                let stored = stored_keys.get(info.name);
                let env = info.env_key();
                let (has_key, key_source) = match (&stored, &env) {
                    (Some(_), _) => (true, "stored".to_string()),
                    (None, Some((_, variable))) => (true, variable.clone()),
                    (None, None) => (false, "—".to_string()),
                };

                // Only the active provider's endpoint and model are in the
                // config; every other row falls back to its preset.
                let base_url = if active {
                    configured_base
                        .clone()
                        .unwrap_or_else(|| info.default_base_url.to_string())
                } else {
                    info.default_base_url.to_string()
                };
                let probe_model = if active {
                    configured_model
                        .clone()
                        .filter(|model| !model.trim().is_empty())
                        .unwrap_or_else(|| info.default_model.to_string())
                } else {
                    info.default_model.to_string()
                };

                let remembered = previous.get(info.name).cloned().unwrap_or_default();

                ProviderRow {
                    name: info.name,
                    display: info.display_name,
                    kind: info.kind,
                    base_url,
                    probe_model,
                    has_key,
                    key_source,
                    active,
                    testing: false,
                    last: remembered.0,
                    model_count: remembered.1,
                }
            })
            .collect();

        // A session signed in to Memnoth has a token even though no preset key
        // exists; saying "no key" there would be wrong.
        if let Some(settings) = &settings
            && settings.kind == Kind::Memnoth
            && settings.api_key.is_some()
            && let Some(row) = self.rows.iter_mut().find(|row| row.kind == Kind::Memnoth)
        {
            row.has_key = true;
            if row.key_source == "—" {
                row.key_source = settings
                    .key_source
                    .clone()
                    .unwrap_or_else(|| "account".to_string());
            }
        }

        // What a person came here for goes first: the active provider, then the
        // ones a turn could actually run on, then the rest in preset order
        // (`sort_by_key` is stable).
        self.rows.sort_by_key(|row| {
            let active = if row.active { 0 } else { 1 };
            let keyless = if row.has_key { 0 } else { 1 };
            (active, keyless)
        });

        // Fall back to the active row, so opening the screen puts the cursor on
        // the provider the session is already using.
        let keep = self
            .selected
            .filter(|name| self.rows.iter().any(|row| row.name == *name))
            .or_else(|| self.rows.iter().find(|row| row.active).map(|row| row.name))
            .or_else(|| self.rows.first().map(|row| row.name));
        self.selected = keep;
        self.sync_table();
    }

    fn sync_table(&mut self) {
        let index = self.index();
        self.table.select(if self.rows.is_empty() {
            None
        } else {
            Some(index)
        });
    }

    fn index(&self) -> usize {
        self.selected
            .and_then(|name| self.rows.iter().position(|row| row.name == name))
            .unwrap_or(0)
    }

    fn row(&self) -> Option<&ProviderRow> {
        self.rows.get(self.index())
    }

    fn preset(name: &str) -> Option<crate::connect::ProviderInfo> {
        known_providers().into_iter().find(|info| info.name == name)
    }

    /// Billing lane for hosted presets, from the registry projection:
    /// `included usage` only for the included-allowance lane, `payg` for a
    /// hosted key, nothing for a local/keyless row.
    fn billing_label(name: &str) -> Option<&'static str> {
        let info = memnoth_provider_registry::provider_by_name(name)?;
        if info.is_local {
            return None;
        }
        Some(match memnoth_provider_registry::billing_for(name) {
            memnoth_provider_registry::Billing::IncludedUsage => "included usage",
            memnoth_provider_registry::Billing::Payg => "payg",
        })
    }

    /// Primary env var plus its alias spelling, e.g.
    /// `CMD_API_KEY (or COMMAND_CODE_API_KEY)`.
    fn env_label(name: &str) -> String {
        match Self::preset(name) {
            Some(info) if !info.env_var.is_empty() && !info.alt_env_var.is_empty() => {
                format!("{} (or {})", info.env_var, info.alt_env_var)
            }
            Some(info) if !info.env_var.is_empty() => info.env_var.to_string(),
            _ => "—".to_string(),
        }
    }

    fn say(&mut self, tone: Tone, text: impl Into<String>) {
        self.note = Some((tone, text.into()));
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.say(Tone::Bad, text);
    }

    fn ok(&mut self, text: impl Into<String>) {
        self.say(Tone::Good, text);
    }

    /// Move the selection by one row and keep the table's own scroll in step.
    fn move_by(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let next = if delta < 0 {
            self.index().saturating_sub(delta.unsigned_abs())
        } else {
            (self.index() + delta as usize).min(self.rows.len() - 1)
        };
        self.selected = Some(self.rows[next].name);
        self.sync_table();
    }

    /// Write `[provider]` for the selected row, carrying over what this screen
    /// does not own.
    ///
    /// The old implementation built a fresh `ProviderConfig` with
    /// `..Default::default()`, which silently dropped `max_tokens` and the
    /// explicit rates — so switching provider turned off cost accounting.
    ///
    /// The model is not edited here and is not echoed: switching family picks
    /// that provider's default so a turn can run immediately, and switching back
    /// keeps whatever `/model` set for the one that was already active.
    fn save_active(&mut self, app: &mut App) {
        let Some(row) = self.row().cloned() else {
            return;
        };
        // Local/keyless presets (Ollama and friends) need no credential; asking
        // for one made /connect refuse a provider the tour calls keyless.
        let keyless = Self::preset(row.name)
            .is_some_and(|info| !info.requires_key);
        // Using a provider with no key only moves the failure to the next turn,
        // where it reads as a model problem instead of a missing connection.
        if !row.has_key && !keyless {
            self.begin_key();
            self.say(
                Tone::Info,
                format!(
                    "paste the {} key, then press enter to store it",
                    row.display
                ),
            );
            return;
        }
        let mut section = app.config.provider.clone().unwrap_or_default();
        let changed_family = !section
            .kind
            .as_deref()
            .map(|kind| kind.eq_ignore_ascii_case(row.kind.name()))
            .unwrap_or(false)
            || section.name.as_deref() != Some(row.name);

        section.kind = Some(row.kind.name().to_string());
        section.name = Some(row.name.to_string());
        section.base_url = Some(row.base_url.clone());
        // Only a family switch needs a new model: an id from the old provider is
        // a 404 on the new endpoint, and `row.probe_model` is the preset's own
        // default or the model this provider was already using.
        if changed_family {
            section.model = Some(row.probe_model.clone());
            section.input_per_mtok = None;
            section.output_per_mtok = None;
            // An effort level is a statement about the old family's API; a
            // gateway model that never heard of it answers 400.
            section.reasoning_effort = None;
        } else if section
            .model
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
        {
            section.model = Some(row.probe_model.clone());
        }

        let mut config = app.config.clone();
        config.provider = Some(section);
        match config.save(&app.config_path) {
            Ok(()) => {
                app.config = config;
                let effort = app
                    .config
                    .provider
                    .as_ref()
                    .and_then(|section| section.reasoning_effort.clone())
                    .map(|effort| format!(" · reasoning {effort}"))
                    .unwrap_or_default();
                self.ok(format!(
                    "{} is active — the next turn uses it{effort}",
                    row.display
                ));
                self.selected = Some(row.name);
                self.reload(app);
            }
            Err(error) => self.fail(format!("cannot save the config: {error:#}")),
        }
    }

    fn begin_key(&mut self) {
        let Some((name, display)) = self.row().map(|row| (row.name, row.display)) else {
            return;
        };
        self.key = Some(KeyForm::new(name, display));
        self.note = None;
    }

    /// Browsing or typing a key. Derived from the field, so the two can never
    /// disagree about which mode the screen is in.
    fn mode(&self) -> Mode {
        if self.key.is_some() {
            Mode::Key
        } else {
            Mode::Browse
        }
    }

    fn start_test(&mut self, app: &mut App) {
        let Some(row) = self.row().cloned() else {
            return;
        };
        let key = match get_provider_key(row.name)
            .ok()
            .flatten()
            .filter(|key| !key.trim().is_empty())
        {
            Some(key) => key,
            None => {
                let from_env =
                    Self::preset(row.name).and_then(|info| info.env_key().map(|(key, _)| key));
                match from_env {
                    Some(key) => key,
                    // Memnoth can hold a token in the account store instead.
                    None => match Settings::load(&app.config)
                        .ok()
                        .filter(|settings| settings.kind == row.kind)
                        .and_then(|settings| settings.api_key)
                    {
                        Some(key) => key,
                        None => {
                            self.begin_key();
                            self.say(
                                Tone::Info,
                                format!(
                                    "no key for {} yet — paste one, then press t to test",
                                    row.display
                                ),
                            );
                            return;
                        }
                    },
                }
            }
        };

        if let Some(slot) = self.rows.iter_mut().find(|slot| slot.name == row.name) {
            slot.testing = true;
            slot.last = None;
        }

        let provider = row.name;
        let kind = row.kind;
        let base_url = row.base_url.clone();
        let model = row.probe_model.clone();
        let display = row.display;
        let tx = app.provider_test_tx.clone();
        std::thread::spawn(move || {
            let result = probe_provider(kind, &base_url, &model, &key, Some(provider));
            let (success, message, model_count) = match result {
                Ok(probe) => (
                    true,
                    format!("{} ms · {} models", probe.latency_ms, probe.model_count),
                    probe.model_count,
                ),
                Err(error) => (false, format!("{error:#}"), 0),
            };
            let _ = tx.send(ProviderTestResult {
                index: 0,
                provider: provider.to_string(),
                success,
                message,
                model_count,
                timestamp: display.to_string(),
            });
        });
        self.say(
            Tone::Info,
            format!("testing {} — one 10-token completion", row.display),
        );
    }

    fn delete_key(&mut self, app: &mut App) {
        let Some(row) = self.row().cloned() else {
            return;
        };
        if self.delete_armed != Some(row.name) {
            self.delete_armed = Some(row.name);
            self.say(
                Tone::Info,
                format!("press x again to delete the stored key for {}", row.display),
            );
            return;
        }
        self.delete_armed = None;
        match remove_provider_key(row.name) {
            Ok(()) => {
                app.invalidate_models(row.name);
                self.reload(app);
                self.ok(format!(
                    "deleted the stored key for {} — press k to set a new one",
                    row.display
                ));
            }
            Err(error) => self.fail(format!("cannot delete the key: {error:#}")),
        }
    }

    fn disconnect(&mut self, app: &mut App) {
        let Some(row) = self.row().cloned() else {
            return;
        };
        if !row.active {
            self.fail("that provider is not the active one");
            return;
        }
        let mut config = app.config.clone();
        config.provider = None;
        match config.save(&app.config_path) {
            Ok(()) => {
                app.config = config;
                self.reload(app);
                self.ok(format!(
                    "{} removed from the config — its key is kept",
                    row.display
                ));
            }
            Err(error) => self.fail(format!("cannot save the config: {error:#}")),
        }
    }

    /// The line that explains the screen, without telling anyone how to type a
    /// model id.
    fn header(&self) -> Line<'static> {
        let ready = self.rows.iter().filter(|row| row.has_key).count();
        let total = self.rows.len();
        let t = tokens();
        let mut spans = Vec::new();
        match self.rows.iter().find(|row| row.active) {
            Some(active) => {
                spans.push(Span::styled("active ", Style::default().fg(t.muted)));
                spans.push(Span::styled(
                    active.display,
                    Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled(
                    format!(" · {ready} of {total} providers have a key"),
                    Style::default().fg(t.muted),
                ));
            }
            None => {
                spans.push(Span::styled(
                    "no provider active",
                    Style::default().fg(t.warning),
                ));
                spans.push(Span::styled(
                    format!(" · {ready} of {total} have a key · enter uses one"),
                    Style::default().fg(t.muted),
                ));
            }
        }
        Line::from(spans)
    }

    /// Prefix of the key field, so the caret can be placed without re-deriving
    /// it from a rendered buffer.
    fn key_field_prefix(&self) -> String {
        let display = self.row().map(|row| row.display).unwrap_or("provider");
        format!("key for {display}  ")
    }

    /// Where the caret goes while a key is being typed, and `None` otherwise.
    fn key_caret(&self, row: Rect) -> Option<Position> {
        let form = self.key.as_ref()?;
        let prefix = self.key_field_prefix().chars().count() as u16;
        Some(form.caret(row, prefix))
    }

    /// The status line under the table. Always drawn, so nothing moves.
    fn status(&self, width: u16) -> Line<'static> {
        let t = tokens();
        if let Some(form) = &self.key {
            let mut spans = vec![Span::styled(
                self.key_field_prefix(),
                Style::default().fg(t.accent),
            )];
            if form.is_empty() {
                spans.push(Span::styled("paste the key", Style::default().fg(t.muted)));
            } else {
                spans.push(Span::styled(form.masked(), Style::default().fg(t.text)));
                spans.push(Span::styled(
                    format!("  {} chars", form.len()),
                    Style::default().fg(t.muted),
                ));
            }
            return Line::from(spans);
        }
        match &self.note {
            Some((tone, text)) => {
                let room = (width as usize).saturating_sub(2);
                Line::from(vec![
                    Span::styled(
                        format!("{} ", tone.marker()),
                        Style::default().fg(tone.color()),
                    ),
                    Span::styled(ellipsize(text, room), Style::default().fg(tone.color())),
                ])
            }
            None => Line::from(""),
        }
    }

    /// The hint under the status line. One row, always, ellipsized rather than
    /// wrapped: a hint that wraps is a hint that covers the row it describes.
    fn hints(&self) -> &'static str {
        match self.mode() {
            Mode::Key => "enter stores the key · esc cancels · the key is masked",
            Mode::Browse => {
                "↑↓ move · enter use · k key · t test · x remove key · i info · esc close"
            }
        }
    }
}
impl ConnectOverlay {
    fn render_info(frame: &mut Frame, area: Rect, row: &ProviderRow, info_scroll: &mut usize) {
        let t = tokens();
        // Not `clamp`, which panics in a window narrower than the minimum.
        let width = ((area.width as u32 * 2 / 3) as u16)
            .max(52)
            .min(area.width);
        // One row taller than the body: the pinned key row (scroll · esc/i/q)
        // gets its own line instead of squeezing the last body line out.
        let height = 16.min(area.height);
        let popup = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        crate::tui::theme::clear_with(frame, popup, crate::tui::theme::tokens().surface);

        let last = match &row.last {
            Some((true, message)) => format!("ok · {message}"),
            Some((false, message)) => format!("failed · {message}"),
            None => "never tested".to_string(),
        };
        let mut lines = vec![
            format!("preset        {}", row.name),
            format!("wire shape    {}", row.kind.name()),
            format!("endpoint      {}", row.base_url),
            format!("key           {}", row.key_source),
            format!("models seen   {}", row.model_count),
            format!("last test     {last}"),
            format!("active        {}", if row.active { "yes" } else { "no" }),
            String::new(),
            format!("env var       {}", Self::env_label(row.name)),
            "keys live in the credential store (keyring, then file),".to_string(),
            "never in config.toml; the same store `mn connect` uses.".to_string(),
        ];
        if let Some(billing) = Self::billing_label(row.name) {
            lines.insert(8, format!("billing       {billing}"));
        }
        if let Some(billing) = Self::billing_label(row.name) {
            lines.insert(3, format!("billing       {billing}"));
        }
        // Arrows scroll the body; the key row stays pinned at the bottom.
        let footer = "↑↓ scroll · esc/i/q close".to_string();
        let visible = popup.height.saturating_sub(2) as usize;
        let body_room = visible.saturating_sub(1).max(1);
        *info_scroll = (*info_scroll).min(lines.len().saturating_sub(body_room));
        let start = *info_scroll;
        let end = (start + body_room).min(lines.len());
        let mut shown: Vec<Line> = lines[start..end]
            .iter()
            .map(|line| Line::from(line.clone()))
            .collect();
        shown.push(Line::from(Span::styled(
            footer,
            Style::default().fg(t.muted),
        )));
        let text: Vec<Line> = shown;
        frame.render_widget(
            Paragraph::new(text).wrap(Wrap { trim: false }).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!(" {} ", row.display))
                    .border_style(Style::default().fg(t.border)),
            ),
            popup,
        );
    }
}
