impl ModelsOverlay {
    pub fn new() -> Self {
        Self {
            visible: false,
            tab: Tab::All,
            rows: Vec::new(),
            filtered: Vec::new(),
            selected: 0,
            table: TableState::default(),
            search: String::new(),
            focus: FocusZone::Table,
            rail: Vec::new(),
            rail_selected: 0,
            rail_area: Rect::default(),
            key_form: None,
            wanted: None,
            tabs_area: Rect::default(),
            table_area: Rect::default(),
            effort_col: (0, 0),
            tab_zones: Vec::new(),
            favorites: Vec::new(),
            efforts: std::collections::BTreeMap::new(),
            sort: SortField::Provider,
            descending: false,
            provider_filter: None,
            compare: None,
            compare_scroll: 0,
            note: None,
            live_for: std::collections::BTreeSet::new(),
            loading: std::collections::BTreeSet::new(),
            current: None,
        }
    }

    /// Fill the browser: catalogue + saved preferences. Offline, so opening the
    /// overlay cannot hang on a provider that is down.
    fn reload(&mut self, app: &mut App) {
        let settings = Settings::load(&app.config).ok();
        let stored = crate::connect::stored_provider_keys();

        self.favorites = app
            .config
            .ui
            .as_ref()
            .map(|ui| ui.favorite_models.clone())
            .unwrap_or_default();

        self.current = settings.as_ref().map(|settings| settings.model.clone());

        // The effort the session is actually using belongs to the selected
        // model; keeping it in the map means moving the cursor does not forget
        // what was chosen two rows up.
        if let Some(settings) = &settings
            && let Some(effort) = &settings.reasoning_effort
        {
            self.efforts.insert(settings.model.clone(), effort.clone());
        }

        self.rows = catalogue();
        seed_connectivity(&mut self.rows, &stored, settings.as_ref());
        self.live_for.clear();
        self.loading.clear();

        // Every list this process has already fetched is reused before any
        // request is considered. Reopening the screen is not a reason to ask
        // the provider again.
        self.apply_cached_models(app);

        // The configured provider's list is the first thing the screen wants,
        // because that is the model a turn would use.
        if let Some(settings) = settings.as_ref().filter(|settings| settings.ready()) {
            let provider = settings
                .provider_name
                .clone()
                .unwrap_or_else(|| settings.kind.name().to_string());
            self.begin_fetch(
                app,
                provider,
                settings.kind,
                settings.base_url.clone(),
                settings.api_key.clone(),
            );
        }

        self.rebuild_rail(&stored, settings.as_ref());

        // A key can arrive before this process starts (`mn connect add`) or
        // through `/connect`; opening the browser should still show that
        // provider's real list rather than a rail entry with a catalogue count.
        let ready: Vec<String> = self
            .rail
            .iter()
            .filter(|entry| entry.ready)
            .map(|entry| entry.name.clone())
            .collect();
        for name in ready {
            self.begin_preset_fetch(app, &name, settings.as_ref(), &stored);
        }

        if settings.as_ref().is_none_or(|settings| !settings.ready())
            && !self.rail.iter().any(|entry| entry.ready)
        {
            self.note = Some((
                false,
                "no provider has a key yet — enter on a model connects it here".to_string(),
            ));
        }

        self.apply_filters();
        // The cursor starts on what the session is actually using, not on
        // whichever id sorts first.
        if let Some(current) = self.current.clone() {
            self.focus(&current);
        }
    }

    /// Put every cached provider's rows back before the catalogue is shown.
    /// `replace_live_rows` keeps catalogue metadata for matching ids, so this
    /// is the merge, not a replacement of the screen.
    fn apply_cached_models(&mut self, app: &App) {
        let cached: Vec<(String, Vec<crate::provider::ProviderModel>)> = app
            .model_cache
            .iter()
            .filter(|(_, entry)| !entry.models.is_empty())
            .map(|(provider, entry)| (provider.clone(), entry.models.clone()))
            .collect();
        for (provider, models) in cached {
            self.replace_live_rows(&provider, &models);
            self.live_for.insert(provider);
        }
    }

    /// Fill the rail: every provider this build knows, whether it has a key, how
    /// many of its models are listed, and which one the session is using.
    fn rebuild_rail(
        &mut self,
        stored: &std::collections::BTreeMap<String, String>,
        settings: Option<&Settings>,
    ) {
        let active = settings
            .filter(|settings| settings.ready())
            .and_then(|settings| settings.provider_name.clone());
        self.rail = crate::connect::known_providers()
            .into_iter()
            .map(|info| RailEntry {
                name: info.name.to_string(),
                display: info.display_name.to_string(),
                ready: provider_ready(stored, settings, info.name),
                count: self
                    .rows
                    .iter()
                    .filter(|row| row.provider == info.name)
                    .count(),
                loaded: self.live_for.contains(info.name),
                active: active.as_deref() == Some(info.name),
            })
            .collect();
        // The rail follows the filter when one is set, and otherwise starts on
        // a provider that can actually answer.
        self.rail_selected = self
            .provider_filter
            .as_deref()
            .and_then(|name| self.rail.iter().position(|entry| entry.name == name))
            .or_else(|| self.rail.iter().position(|entry| entry.ready))
            .unwrap_or(0);
    }

    /// Ask one provider for its own list, on a thread, and report to the host.
    ///
    /// The answer arrives in the event loop and is handed back through
    /// `on_models_loaded`, so the draw never waits on an endpoint. A fresh
    /// cached list means no request is started at all.
    fn begin_fetch(
        &mut self,
        app: &mut App,
        provider: String,
        kind: Kind,
        base_url: String,
        key: Option<String>,
    ) {
        let started = app.request_models(provider.clone(), kind, base_url, key);
        if started || app.models_inflight.contains(&provider) {
            self.loading.insert(provider);
        }
    }

    /// Fetch a preset by name, using the config's endpoint when it is the active
    /// one and the stored/environment key otherwise.
    fn begin_preset_fetch(
        &mut self,
        app: &mut App,
        name: &str,
        settings: Option<&Settings>,
        stored: &std::collections::BTreeMap<String, String>,
    ) {
        let Some(info) = crate::connect::known_providers()
            .into_iter()
            .find(|info| info.name == name)
        else {
            return;
        };
        let configured = settings.filter(|settings| {
            settings
                .provider_name
                .as_deref()
                .map(|provider| provider == name)
                .unwrap_or(false)
        });
        let base_url = configured
            .filter(|settings| !settings.base_url.trim().is_empty())
            .map(|settings| settings.base_url.clone())
            .or_else(|| {
                (!info.default_base_url.is_empty()).then(|| info.default_base_url.to_string())
            });
        let Some(base_url) = base_url else {
            return;
        };
        let key = configured
            .and_then(|settings| settings.api_key.clone())
            .or_else(|| stored.get(name).cloned())
            .or_else(|| info.env_key().map(|(key, _)| key));
        self.begin_fetch(app, name.to_string(), info.kind, base_url, key);
    }

    /// Put the cursor on one id, if it is in the current view.
    fn focus(&mut self, id: &str) {
        if let Some(position) = self
            .filtered
            .iter()
            .position(|index| self.rows[*index].id == id)
        {
            self.selected = position;
            self.table.select(Some(position));
        }
    }

    /// Replace one provider's rows with the list it published.
    ///
    /// Only that provider's rows: the catalogue entries for the others describe
    /// providers this screen has not asked, and deleting them would make the
    /// browser lose its content every time a gateway answered.
    fn replace_live_rows(&mut self, provider: &str, models: &[crate::provider::ProviderModel]) {
        let keep = self.selected_id();
        // The catalogue row for the same id is the best metadata available: the
        // models endpoint lists ids, not prices or capabilities. Keeping it
        // means a model does not appear less capable after its real list lands.
        let known: std::collections::BTreeMap<String, ModelRow> = self
            .rows
            .iter()
            .filter(|row| row.provider == provider && !row.live)
            .cloned()
            .map(|row| (row.id.clone(), row))
            .collect();
        let capabilities = memnoth_provider_registry::provider_by_name(provider);
        self.rows.retain(|row| row.provider != provider);
        for model in models {
            let previous = known.get(&model.id);
            let pricing = builtin_price(&model.id).or_else(|| {
                previous.and_then(|row| {
                    row.input_per_mtok
                        .zip(row.output_per_mtok)
                        .map(|(input, output)| crate::provider::Pricing {
                            input_per_mtok: input,
                            output_per_mtok: output,
                        })
                })
            });
            // Same rule as the catalogue: an included allowance is not a
            // per-token price, whatever a live id's family would cost elsewhere.
            let pricing = if memnoth_provider_registry::billing_for(provider)
                == memnoth_provider_registry::Billing::IncludedUsage
            {
                None
            } else {
                pricing
            };
            let mut row = ModelRow {
                id: model.id.clone(),
                // The catalogue's label is prettier; the id is still what the
                // endpoint accepts.
                // A gateway id is not a name: `anthropic/claude-sonnet-5`
                // reads as "Claude Sonnet 5" in the list while the id stays
                // searchable and is printed in full in the detail strip.
                label: previous
                    .map(|row| row.label.clone())
                    .unwrap_or_else(|| pretty_label(&model.id)),
                provider: provider.to_string(),
                context: model
                    .context_window
                    .or_else(|| {
                        previous
                            .map(|row| row.context)
                            .filter(|context| *context > 0)
                    })
                    .or_else(|| memnoth_provider_registry::context_window_for(&model.id))
                    .unwrap_or(0),
                max_output: previous.map(|row| row.max_output).unwrap_or(0),
                input_per_mtok: pricing.map(|price| price.input_per_mtok),
                output_per_mtok: pricing.map(|price| price.output_per_mtok),
                variants: model
                    .reasoning_efforts
                    .clone()
                    .or_else(|| previous.map(|row| row.variants.clone()))
                    .unwrap_or_else(|| variants_for(&model.id, provider)),
                tools: previous.map(|row| row.tools).unwrap_or_else(|| {
                    capabilities.is_some_and(|provider| {
                        provider.has_capability(memnoth_provider_registry::Capability::ToolCalling)
                    })
                }),
                vision: previous.map(|row| row.vision).unwrap_or_else(|| {
                    capabilities.is_some_and(|provider| {
                        provider.has_capability(memnoth_provider_registry::Capability::Vision)
                    })
                }),
                json: previous.map(|row| row.json).unwrap_or(false),
                deprecated: previous.map(|row| row.deprecated).unwrap_or(false),
                live: true,
                connected: true,
                search_fields: Vec::new(),
            };
            row.refresh_search_fields();
            self.rows.push(row);
        }
        self.apply_filters();
        // Rows were replaced underneath the cursor; put it back on the same id,
        // or on the model in use, rather than on whatever now sits at that
        // position.
        let back = keep
            .filter(|id| self.rows.iter().any(|row| row.id == *id))
            .or_else(|| self.current.clone());
        if let Some(id) = back {
            self.focus(&id);
        }
    }

    /// Keep one rail row honest after its live list lands.
    fn sync_rail_entry(&mut self, provider: &str) {
        if let Some(entry) = self.rail.iter_mut().find(|entry| entry.name == provider) {
            entry.count = self
                .rows
                .iter()
                .filter(|row| row.provider == provider)
                .count();
            entry.loaded = self.live_for.contains(provider);
        }
    }

    fn selected_id(&self) -> Option<String> {
        self.row().map(|row| row.id.clone())
    }

    fn apply_filters(&mut self) {
        let needle = self.search.trim().to_ascii_lowercase();
        let mut matched: Vec<(usize, u32)> = Vec::new();

        for (index, row) in self.rows.iter().enumerate() {
            if let Some(score) = self.filter_score(row, self.tab, &needle) {
                matched.push((index, score));
            }
        }

        let rows = &self.rows;
        matched.sort_by(|(left, left_score), (right, right_score)| {
            let (a, b) = (&rows[*left], &rows[*right]);
            // Relevance outranks the column sort while a query is active; a
            // person looking for "sonnet" does not want it sorted by price.
            let relevance = left_score.cmp(right_score);
            if relevance != std::cmp::Ordering::Equal {
                return relevance;
            }
            let order = match self.sort {
                SortField::Provider => a.provider.cmp(&b.provider).then(a.id.cmp(&b.id)),
                SortField::Model => a.id.cmp(&b.id),
                SortField::Context => a.context.cmp(&b.context).then(a.id.cmp(&b.id)),
                SortField::Input => cmp_price(a.input_per_mtok, b.input_per_mtok),
                SortField::Output => cmp_price(a.output_per_mtok, b.output_per_mtok),
            };
            if self.descending {
                order.reverse()
            } else {
                order
            }
        });

        self.filtered = matched.into_iter().map(|(index, _)| index).collect();
        self.selected = self.selected.min(self.filtered.len().saturating_sub(1));
        self.table.select(if self.filtered.is_empty() {
            None
        } else {
            Some(self.selected)
        });
    }

    fn row(&self) -> Option<&ModelRow> {
        self.filtered
            .get(self.selected)
            .map(|index| &self.rows[*index])
    }

    /// Score a row against every active filter. One pass so the ranking and
    /// the tabs cannot disagree about what survived.
    fn filter_score(&self, row: &ModelRow, tab: Tab, needle: &str) -> Option<u32> {
        if let Some(provider) = &self.provider_filter
            && &row.provider != provider
        {
            return None;
        }
        let score = search_score(row, needle)?;
        let in_tab = match tab {
            Tab::All => true,
            Tab::Connected => row.connected,
            Tab::Favorites => self.favorites.iter().any(|id| id == &row.id),
            Tab::Reasoning => !row.variants.is_empty(),
        };
        in_tab.then_some(score)
    }

    /// Whether a row survives the provider, the search and one tab.
    fn keeps(&self, row: &ModelRow, tab: Tab, needle: &str) -> bool {
        self.filter_score(row, tab, needle).is_some()
    }

    /// How many rows a tab holds under the current provider and search. The
    /// tab's own predicate is part of the count, so the number is a promise
    /// about what pressing the tab will show.
    fn tab_count(&self, tab: Tab) -> usize {
        let needle = self.search.trim().to_ascii_lowercase();
        self.rows
            .iter()
            .filter(|row| self.keeps(row, tab, &needle))
            .count()
    }

    /// Effort values that actually apply to a row. The endpoint may not declare
    /// any, but a person can still state them in config with
    /// `provider.reasoning_efforts` for this exact model (or provider-wide, the
    /// legacy shape). The turn path reads that same override, so the browser
    /// and the request must agree.
    fn variants_for_row(&self, row: &ModelRow, app: &App) -> Vec<String> {
        app.config
            .provider
            .as_ref()
            .filter(|section| {
                section
                    .reasoning_efforts_model
                    .as_deref()
                    .is_none_or(|model| model == row.id)
            })
            .and_then(|section| section.reasoning_efforts.clone())
            .filter(|values| !values.is_empty())
            .unwrap_or_else(|| row.variants.clone())
    }

    fn effort(&self, id: &str, variants: &[String]) -> Option<String> {
        if variants.is_empty() {
            return None;
        }
        self.efforts
            .get(id)
            .cloned()
            .filter(|effort| variants.iter().any(|allowed| allowed == effort))
    }

    /// Move the selected row's reasoning effort one level.
    fn cycle_effort(&mut self, app: &App, forward: bool) {
        let Some(row) = self.row().cloned() else {
            return;
        };
        let variants = self.variants_for_row(&row, app);
        if variants.is_empty() {
            self.note = Some((
                false,
                format!(
                    "{} declares no effort levels · set provider.reasoning_efforts with mn config set",
                    row.id
                ),
            ));
            return;
        }
        let current = self
            .effort(&row.id, &variants)
            .and_then(|effort| variants.iter().position(|value| value == &effort));
        let next = match (current, forward) {
            (Some(index), true) => (index + 1) % variants.len(),
            (Some(index), false) => (index + variants.len() - 1) % variants.len(),
            (None, true) => 0,
            (None, false) => variants.len() - 1,
        };
        self.efforts
            .insert(row.id.clone(), variants[next].to_string());
    }

    fn toggle_favorite(&mut self, app: &mut App) {
        let Some(row) = self.row().cloned() else {
            return;
        };
        if let Some(position) = self.favorites.iter().position(|id| id == &row.id) {
            self.favorites.remove(position);
        } else {
            self.favorites.push(row.id.clone());
        }
        let mut config = app.config.clone();
        config
            .ui
            .get_or_insert_with(Default::default)
            .favorite_models = self.favorites.clone();
        match config.save(&app.config_path) {
            Ok(()) => {
                app.config = config;
                let verb = if self.favorites.contains(&row.id) {
                    "favorited"
                } else {
                    "unfavorited"
                };
                self.note = Some((true, format!("{verb} {}", row.id)));
            }
            Err(error) => self.note = Some((false, format!("cannot save favorites: {error:#}"))),
        }
        self.apply_filters();
    }

    /// Make the selected model the session's model.
    ///
    /// Everything not being changed is carried over from the config that was
    /// read: `max_tokens`, explicit rates, `base_url`. Switching families also
    /// switches the wire shape and the preset, because a Claude id on an OpenAI
    /// endpoint is a 404, not a preference.
    ///
    /// `persist` separates the two workflows that used to be one: Enter saves
    /// the choice as the default, Shift+Enter tries a model for this session
    /// without rewriting what the next launch will use.
    fn commit_selection(&mut self, app: &mut App, persist: bool) {
        let Some(row) = self.row().cloned() else {
            return;
        };
        // A model on a provider with no key cannot answer a turn. Writing it
        // anyway looked like a switch and failed on the next message, which
        // reads as a model problem instead of a missing connection.
        //
        // The person has already chosen a model, so the key is asked for here
        // and the choice is remembered: sending them to another screen to
        // connect, and then back to pick the same row again, is the friction
        // this avoids.
        if !row.connected {
            self.key_form = Some(KeyForm::new(
                row.provider.clone(),
                display_name(&row.provider),
            ));
            self.wanted = Some(row.id.clone());
            self.note = Some((
                false,
                format!(
                    "{} has no key yet — paste one to use {}",
                    row.provider, row.id
                ),
            ));
            return;
        }
        let mut section = app.config.provider.clone().unwrap_or_default();
        let target = kind_of(&row.provider);
        let family_changed = section
            .kind
            .as_deref()
            .map(|kind| !kind.eq_ignore_ascii_case(target.name()))
            .unwrap_or(true)
            || section
                .name
                .as_deref()
                .map(|name| name != row.provider)
                .unwrap_or(true);

        section.kind = Some(target.name().to_string());
        section.name = Some(row.provider.clone());
        section.model = Some(row.id.clone());
        let variants = self.variants_for_row(&row, app);
        section.reasoning_effort = self.effort(&row.id, &variants);
        if variants.is_empty() {
            section.reasoning_efforts = None;
            section.reasoning_efforts_model = None;
        } else {
            section.reasoning_efforts = Some(variants);
            section.reasoning_efforts_model = Some(row.id.clone());
        }
        let context_override_active = section.context_window.is_some()
            && section
                .context_window_model
                .as_deref()
                .is_none_or(|model| model == row.id);
        let selected_context_window = if context_override_active {
            section.context_window.map(u64::from)
        } else {
            (row.context > 0).then_some(u64::from(row.context))
        };

        if family_changed {
            section.base_url = Some(base_url_for(&row.provider, target));
            // An explicit rate is a statement about the old model; carrying it
            // to a new one would price Sonnet at GPT rates.
            section.input_per_mtok = None;
            section.output_per_mtok = None;
        }

        let effort = section.reasoning_effort.clone();
        let mut config = app.config.clone();
        config.provider = Some(section);
        if persist {
            match config.save(&app.config_path) {
                Ok(()) => app.config = config,
                Err(error) => {
                    self.note = Some((false, format!("cannot save the model: {error:#}")));
                    return;
                }
            }
        } else {
            // The turn path reads `app.config`, so the choice is in force now;
            // the file is untouched, so a restart goes back to the default.
            app.config = config;
        }
        app.model = row.id.clone();
        app.reasoning_effort = effort.clone();
        if app.context_model != row.id || !app.context_provider.eq_ignore_ascii_case(&row.provider)
        {
            app.context_window_used = None;
        }
        app.context_model = row.id.clone();
        app.context_provider = row.provider.clone();
        app.context_window_override_active = context_override_active;
        app.context_window_size = selected_context_window;
        self.current = Some(row.id.clone());
        let effort = effort
            .map(|effort| format!(" · reasoning {effort}"))
            .unwrap_or_default();
        self.note = Some((
            true,
            if persist {
                format!("{} · {}{} — active now", row.id, row.provider, effort)
            } else {
                format!(
                    "{} · {}{} — this session only; enter makes it the default",
                    row.id, row.provider, effort
                )
            },
        ));
    }

    /// Enter: use it, and make it the default for new sessions.
    fn apply_selection(&mut self, app: &mut App) {
        self.commit_selection(app, true);
    }

    /// Shift+Enter: use it now, leave the stored default alone.
    fn apply_selection_session(&mut self, app: &mut App) {
        self.commit_selection(app, false);
    }

    /// Ask the provider the person is looking at for its list again.
    ///
    /// The target is the filtered provider first, then the rail selection, then
    /// the configured provider. It used to always mean "configured", so
    /// filtering to Kilo and pressing alt+r refreshed Anthropic.
    fn refresh_live(&mut self, app: &mut App) {
        let settings = Settings::load(&app.config).ok();
        let stored = crate::connect::stored_provider_keys();
        let preferred = self
            .provider_filter
            .clone()
            .or_else(|| {
                (self.focus == FocusZone::Rail)
                    .then(|| {
                        self.rail
                            .get(self.rail_selected)
                            .map(|entry| entry.name.clone())
                    })
                    .flatten()
            })
            .filter(|name| {
                self.rail
                    .iter()
                    .any(|entry| &entry.name == name && entry.ready)
            });

        if let Some(name) = preferred {
            app.invalidate_models(&name);
            self.begin_preset_fetch(app, &name, settings.as_ref(), &stored);
            self.note = Some((true, format!("asking {name} for its models…")));
            return;
        }

        let Some(settings) = settings.filter(|settings| settings.ready()) else {
            self.note = Some((
                false,
                "no provider has a key yet — open /connect to add one".to_string(),
            ));
            return;
        };
        let provider = settings
            .provider_name
            .clone()
            .unwrap_or_else(|| settings.kind.name().to_string());
        app.invalidate_models(&provider);
        self.begin_fetch(
            app,
            provider.clone(),
            settings.kind,
            settings.base_url.clone(),
            settings.api_key.clone(),
        );
        self.note = Some((true, format!("asking {provider} for its models…")));
    }

    /// The rail's drawn order: providers that can answer first, then the ones
    /// that need a key. Everything that walks the rail uses this, so arrows and
    /// clicks cannot disagree with the rows on screen.
    fn rail_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.rail.len()).collect();
        order.sort_by_key(|index| !self.rail[*index].ready);
        order
    }

    /// Move the rail selection, clamped to the ends, in drawn order.
    fn rail_by(&mut self, delta: isize) {
        if self.rail.is_empty() {
            return;
        }
        let order = self.rail_order();
        let position = order
            .iter()
            .position(|index| *index == self.rail_selected)
            .unwrap_or(0) as isize;
        let last = order.len().saturating_sub(1) as isize;
        let next = (position + delta).clamp(0, last) as usize;
        self.rail_selected = order[next];
    }

    /// Enter on the rail: narrow the list to that provider, and ask for its key
    /// when it has none.
    ///
    /// Same two outcomes Enter has everywhere else on this screen — use what is
    /// highlighted, or make it usable — in the order the rail can do them.
    fn enter_rail(&mut self, app: &mut App) {
        let Some(entry) = self.rail.get(self.rail_selected).cloned() else {
            return;
        };
        self.provider_filter = Some(entry.name.clone());
        self.apply_filters();
        if entry.ready {
            self.focus = FocusZone::Table;
            if !entry.loaded || !app.models_are_fresh(&entry.name) {
                let settings = Settings::load(&app.config).ok();
                let stored = crate::connect::stored_provider_keys();
                self.begin_preset_fetch(app, &entry.name, settings.as_ref(), &stored);
            }
            self.note = Some(if self.loading.contains(&entry.name) {
                (true, format!("{} · asking for its models…", entry.display))
            } else {
                (
                    true,
                    format!("{} · {} models listed", entry.display, entry.count),
                )
            });
            return;
        }
        // A provider with no key is the one thing the rail can fix itself.
        self.key_form = Some(KeyForm::new(entry.name, entry.display.clone()));
        self.wanted = None;
        self.focus = FocusZone::Table;
        self.note = Some((
            false,
            format!("{} has no key yet — paste one", entry.display),
        ));
    }

    /// The rail: one line per provider, connected first, then the ones that
    /// still need a key.
    ///
    /// Counts appear only once a provider's own list has landed. The old `?`
    /// for an unknown count read as a help icon beside every name, which is
    /// the opposite of what it meant.
    fn render_rail(&self, frame: &mut Frame, area: Rect) {
        if area.width < 12 || area.height == 0 {
            return;
        }
        let t = tokens();
        let focused = self.focus == FocusZone::Rail;
        // A quiet column heading instead of a wrapping border: it lines up with
        // the model table's header, and the entries begin one row under it.
        let mut lines: Vec<Line> = vec![Line::from(Span::styled(
            "providers",
            Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
        ))];
        for index in self.rail_order() {
            let entry = &self.rail[index];
            let selected = index == self.rail_selected;
            let style = if selected && focused {
                selected_ink()
            } else if selected {
                Style::default().fg(t.text).add_modifier(Modifier::BOLD)
            } else if entry.ready {
                Style::default().fg(t.text)
            } else {
                Style::default().fg(t.muted)
            };
            let count = if self.loading.contains(&entry.name) {
                "…".to_string()
            } else if entry.loaded {
                entry.count.to_string()
            } else {
                String::new()
            };
            // Reserve the count's own cells so it sits flush with the rail's
            // right edge instead of being clipped away.
            let room = (area.width as usize).saturating_sub(5 + count.chars().count());
            lines.push(Line::from(vec![
                // The active provider is marked even when it is not the
                // highlighted row: those are two different facts.
                Span::styled(
                    if entry.active { "★ " } else { "  " },
                    Style::default().fg(t.accent),
                ),
                Span::styled(
                    if entry.ready { "● " } else { "○ " },
                    Style::default().fg(if entry.ready { t.success } else { t.warning }),
                ),
                Span::styled(
                    format!("{:<room$}", ellipsize(short_display(&entry.display), room)),
                    style,
                ),
                Span::styled(
                    if count.is_empty() {
                        String::new()
                    } else {
                        format!(" {count}")
                    },
                    Style::default().fg(t.muted),
                ),
            ]));
        }
        // A blank rail still says why it is blank.
        if self.rail.is_empty() {
            lines.push(Line::from(Span::styled(
                "no providers in this build",
                Style::default().fg(t.muted),
            )));
        }
        frame.render_widget(Paragraph::new(lines), area);
    }

    /// One tab either way, wrapping. The tab change resets the row cursor,
    /// because the list the arrows land on is a different list.
    fn cycle_tab(&mut self, forward: bool) {
        self.tab = match (self.tab, forward) {
            (Tab::All, true) => Tab::Connected,
            (Tab::Connected, true) => Tab::Favorites,
            (Tab::Favorites, true) => Tab::Reasoning,
            (Tab::Reasoning, true) => Tab::All,
            (Tab::All, false) => Tab::Reasoning,
            (Tab::Connected, false) => Tab::All,
            (Tab::Favorites, false) => Tab::Connected,
            (Tab::Reasoning, false) => Tab::Favorites,
        };
        self.selected = 0;
        self.apply_filters();
    }

    /// A touchpad flick is a scroll: three rows, not a page, because the
    /// wheel streams events and a page per event overshoots every shelf.
    fn wheel(&mut self, up: bool) {
        if self.focus == FocusZone::Tabs {
            self.cycle_tab(!up);
            return;
        }
        self.move_by(if up { -3 } else { 3 });
    }

    fn move_by(&mut self, delta: isize) {
        if self.filtered.is_empty() {
            return;
        }
        let last = self.filtered.len() - 1;
        self.selected = if delta < 0 {
            self.selected.saturating_sub(delta.unsigned_abs())
        } else {
            self.selected.saturating_add(delta as usize).min(last)
        };
        self.table.select(Some(self.selected));
    }

    /// The compare popup's key grammar, while it is up: Esc/`i`/`q` dismiss
    /// it (and only the popup), arrows scroll its lines, and every other key
    /// is consumed without acting on the table behind it. Returns true when
    /// the popup owned the key.
    fn handle_compare_key(&mut self, key: &KeyEvent) -> bool {
        if self.compare.is_none() {
            return false;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('i' | 'q') => {
                self.compare = None;
                self.compare_scroll = 0;
            }
            KeyCode::Up => {
                self.compare_scroll = self.compare_scroll.saturating_sub(1);
            }
            KeyCode::Down => {
                self.compare_scroll = self.compare_scroll.saturating_add(1);
            }
            KeyCode::PageUp => {
                self.compare_scroll = self.compare_scroll.saturating_sub(5);
            }
            KeyCode::PageDown => {
                self.compare_scroll = self.compare_scroll.saturating_add(5);
            }
            _ => {}
        }
        true
    }

    /// The status row. Drawn every frame so the table above it never moves.
    fn status(&self, width: u16) -> Line<'static> {
        let t = tokens();
        let room = (width as usize).saturating_sub(2);
        // Semantic roles, not decoration: success for a saved note, error for a
        // refusal, warning for "nothing matched", muted for an idle status row.
        // The glyphs (✓, ✗, ›) carry the meaning when colour is stripped.
        let (marker, color, text) = match &self.note {
            Some((true, text)) => ("✓", t.success, text.clone()),
            Some((false, text)) => ("✗", t.error, text.clone()),
            None if self.filtered.is_empty() => (
                "›",
                t.warning,
                "nothing matches — esc clears the search, then the provider".to_string(),
            ),
            None => (" ", t.muted, String::new()),
        };
        Line::from(vec![
            Span::styled(format!("{marker} "), Style::default().fg(color)),
            Span::styled(ellipsize(&text, room), Style::default().fg(color)),
        ])
    }

    /// The hint row: one line, always present, ellipsized rather than wrapped.
    fn hints(&self) -> &'static str {
        if self.key_form.is_some() {
            return "enter save · esc cancel";
        }
        match self.focus {
            FocusZone::Tabs => "←→ tab · ↓ models · tab rail · esc close",
            FocusZone::Rail => "↑↓ provider · enter filter · tab models · esc close",
            FocusZone::Table => "enter use · ←→ effort · alt+c compare · alt+s sort · esc close",
        }
    }
}
