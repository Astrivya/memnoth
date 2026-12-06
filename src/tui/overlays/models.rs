//! ModelsOverlay: the one model surface — browse, search, compare, switch.
//!
//! The list is the provider's own. Each provider's `GET /models` answer is
//! cached in [`App`](crate::tui::app::App) and shared by every open of this
//! screen, so a list fetched once does not have to be fetched again. Opening
//! asks only for lists that are missing or stale. Storing a key invalidates that
//! provider's cache and starts its request immediately, whichever provider the
//! session happens to be configured for — that is what removes the old
//! "restart before the new provider's models appear" step.
//!
//! The fetch is asynchronous because a synchronous one blocks the draw: the old
//! `R` froze the frame for up to eight seconds, timeout included.
//!
//! `Enter` writes `[provider]` and saves it, but only for a provider that could
//! actually run the turn — selecting a model on a keyless provider used to look
//! like a switch and fail on the next message.
//!
//! The turn path reads `app.config`, not the startup snapshot, so the next
//! message uses the new model without restarting the session.
//!
//! Typing searches from the moment the screen opens — there is no prefix
//! key — and the arrows belong to the focused zone: the tab bar answers
//! `←/→` with a tab, a model row with the reasoning effort, and `↑` past the
//! first row reaches the tab bar. `tab` moves between the zones. The mouse
//! does the same work: tabs, rows, the reasoning column, and the wheel.
//!
//! Keys:
//!   type                     search (backspace edits, esc clears)
//!   ↑/↓ PgUp/PgDn Home/End   move between models
//!   ←/→                      reasoning on a model; tab on the tab bar
//!   Enter                    use this model for the session, and save it
//!   Tab                      tab bar / models
//!   alt+s / ctrl+S           sort field / direction
//!   alt+1..6, alt+0          provider filter / clear
//!   alt+f                    favorite (persisted in `[ui]`)
//!   alt+c                    compare with the current model
//!   alt+i                    details
//!   alt+r / ctrl+R           refresh the provider you are viewing
//!   esc                      clear the filter, then close

/// One compiled-in catalogue row: id, label, provider, context window, max
/// output, tools, vision, structured JSON.
type CatalogueRow = (
    &'static str,
    &'static str,
    &'static str,
    u32,
    u32,
    bool,
    bool,
    bool,
);

use crate::output::ellipsize;
use crate::provider::{Kind, Settings, builtin_price};
use crate::tui::app::{App, ModelsLoaded};
use crate::tui::overlays::provider_key::{KeyForm, KeyInput};
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, Paragraph, Row, Table, TableState, Tabs, Wrap,
};

/// One model, as the browser shows it.
///
/// `connected` is decided when the list is built, not per frame: reading the
/// credential store is a blocking call and a table redraws sixty times a second.
#[derive(Debug, Clone)]
pub(crate) struct ModelRow {
    pub id: String,
    pub label: String,
    pub provider: String,
    pub context: u32,
    pub max_output: u32,
    pub input_per_mtok: Option<f64>,
    pub output_per_mtok: Option<f64>,
    /// Effort levels the model's API actually accepts.
    pub variants: Vec<String>,
    pub tools: bool,
    pub vision: bool,
    pub json: bool,
    pub deprecated: bool,
    /// Came from the provider's own `GET /models`, not from this build.
    pub live: bool,
    pub connected: bool,
    /// Lowercase id + label + provider, built once so typing does not allocate
    /// three strings per row per keystroke.
    search_key: String,
}

impl ModelRow {
    fn refresh_search_key(&mut self) {
        self.search_key = format!(
            "{} {} {}",
            self.id.to_ascii_lowercase(),
            self.label.to_ascii_lowercase(),
            self.provider.to_ascii_lowercase()
        );
    }
}

/// The catalogue this build ships.
///
/// Deliberately small and explicit: a table that tries to track every model is
/// wrong within a release. Prices come from the same table the cost estimator
/// uses, so the number on screen is the number in `session status`.
pub(crate) fn catalogue() -> Vec<ModelRow> {
    let specs: [CatalogueRow; 13] = [
        // id, label, provider, context, max output, tools, vision, json
        (
            "claude-sonnet-4-5",
            "Claude Sonnet 4.5",
            "anthropic",
            200_000,
            64_000,
            true,
            true,
            false,
        ),
        (
            "claude-opus-4-1",
            "Claude Opus 4.1",
            "anthropic",
            200_000,
            32_000,
            true,
            true,
            false,
        ),
        (
            "claude-haiku-4-5",
            "Claude Haiku 4.5",
            "anthropic",
            200_000,
            32_000,
            true,
            true,
            false,
        ),
        (
            "gpt-5", "GPT-5", "openai", 400_000, 128_000, true, true, true,
        ),
        ("o3", "o3", "openai", 200_000, 100_000, true, true, true),
        (
            "o4-mini", "o4-mini", "openai", 200_000, 100_000, true, true, true,
        ),
        (
            "gpt-4.1", "GPT-4.1", "openai", 1_000_000, 32_768, true, true, true,
        ),
        (
            "gpt-4.1-mini",
            "GPT-4.1 mini",
            "openai",
            1_000_000,
            32_768,
            true,
            true,
            true,
        ),
        (
            "gpt-4o", "GPT-4o", "openai", 128_000, 16_384, true, true, true,
        ),
        (
            "gpt-4o-mini",
            "GPT-4o mini",
            "openai",
            128_000,
            16_384,
            true,
            true,
            true,
        ),
        (
            "deepseek-chat",
            "DeepSeek Chat",
            "deepseek",
            128_000,
            8_192,
            true,
            false,
            true,
        ),
        (
            "deepseek-reasoner",
            "DeepSeek Reasoner",
            "deepseek",
            128_000,
            8_192,
            false,
            false,
            true,
        ),
        (
            "anthropic/claude-sonnet-4.5",
            "Claude Sonnet 4.5 (gateway)",
            "kilo",
            200_000,
            64_000,
            true,
            true,
            false,
        ),
    ];

    specs
        .into_iter()
        .map(
            |(id, label, provider, context, max_output, tools, vision, json)| {
                let pricing = builtin_price(id);
                let mut row = ModelRow {
                    id: id.to_string(),
                    label: label.to_string(),
                    provider: provider.to_string(),
                    context,
                    max_output,
                    input_per_mtok: pricing.map(|price| price.input_per_mtok),
                    output_per_mtok: pricing.map(|price| price.output_per_mtok),
                    variants: variants_for(id, provider),
                    tools,
                    vision,
                    json,
                    deprecated: false,
                    live: false,
                    connected: false,
                    search_key: String::new(),
                };
                row.refresh_search_key();
                row
            },
        )
        .collect()
}

/// The effort levels a model's API accepts, if any.
///
/// The predicate is the one the request path uses, so the arrows are offered on
/// exactly the models that will not answer 400 when the field is sent; the list
/// is empty everywhere else.
fn variants_for(id: &str, provider: &str) -> Vec<String> {
    crate::provider::reasoning_efforts_for(kind_of(provider), id)
}

/// Which tab is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    Connected,
    Favorites,
    Reasoning,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::All => "All",
            Tab::Connected => "Connected",
            Tab::Favorites => "Favorites",
            Tab::Reasoning => "Reasoning",
        }
    }
}

/// The two arrow zones. `Tabs` answers the horizontal arrows with a tab
/// change; `Table` answers them with the reasoning effort. Vertical arrows
/// cross between the two, so the keyboard reads as one grid rather than two
/// screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusZone {
    Tabs,
    /// The provider rail: up/down walks providers, enter filters to one — or
    /// asks for its key when it has none.
    Rail,
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SortField {
    #[default]
    Provider,
    Model,
    Context,
    Input,
    Output,
}

impl SortField {
    fn next(self) -> Self {
        match self {
            SortField::Provider => SortField::Model,
            SortField::Model => SortField::Context,
            SortField::Context => SortField::Input,
            SortField::Input => SortField::Output,
            SortField::Output => SortField::Provider,
        }
    }

    fn label(self) -> &'static str {
        match self {
            SortField::Provider => "provider",
            SortField::Model => "model",
            SortField::Context => "context",
            SortField::Input => "input price",
            SortField::Output => "output price",
        }
    }
}

/// One provider in the rail: what it is called, whether it has a key, how many
/// of its models the list holds, and whether the session is using it.
#[derive(Debug, Clone)]
pub(crate) struct RailEntry {
    pub name: String,
    pub display: String,
    pub ready: bool,
    pub count: usize,
    /// Whether that count came from the provider's own list rather than the
    /// compiled-in catalogue. An unknown count is not a count of one.
    pub loaded: bool,
    pub active: bool,
}

#[derive(Debug)]
pub struct ModelsOverlay {
    visible: bool,
    tab: Tab,
    rows: Vec<ModelRow>,
    filtered: Vec<usize>,
    selected: usize,
    table: TableState,
    search: String,
    /// Which zone owns the arrows: the tab bar or the model table. The search
    /// has no zone — typing always searches — so the horizontal arrows belong
    /// to whichever zone is focused, and `tab` moves between them.
    focus: FocusZone,
    /// Every provider this build knows, with the one thing the model rows cannot
    /// say on their own: whether it can answer at all. The rail is what makes a
    /// "no key" row fixable instead of merely refused.
    rail: Vec<RailEntry>,
    rail_selected: usize,
    rail_area: Rect,
    /// The key being typed for a provider the person just tried to use.
    key_form: Option<KeyForm>,
    /// The model that was chosen before the key turned out to be missing. Set so
    /// the choice survives the detour through the key field.
    wanted: Option<String>,
    /// Last frame's hit areas, so a click can be mapped to a tab or a row.
    tabs_area: Rect,
    table_area: Rect,
    /// The reasoning column's x range, for click-to-cycle.
    effort_col: (u16, u16),
    favorites: Vec<String>,
    /// Effort chosen per model id, seeded from the config for the current one.
    efforts: std::collections::BTreeMap<String, String>,
    sort: SortField,
    descending: bool,
    provider_filter: Option<String>,
    details: Option<usize>,
    compare: Option<usize>,
    note: Option<(bool, String)>,
    /// Providers whose own list has replaced their catalogue rows.
    live_for: std::collections::BTreeSet<String>,
    /// Providers being asked for their list right now. A set, not one slot:
    /// two providers can be loading at once and both are true.
    loading: std::collections::BTreeSet<String>,
    /// The model the session is using, read once per open. Reading the config
    /// in `render` meant a file and credential-store hit on every frame.
    current: Option<String>,
}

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
            favorites: Vec::new(),
            efforts: std::collections::BTreeMap::new(),
            sort: SortField::Provider,
            descending: false,
            provider_filter: None,
            details: None,
            compare: None,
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
            let mut row = ModelRow {
                id: model.id.clone(),
                // The catalogue's label is prettier; the id is still what the
                // endpoint accepts.
                label: previous
                    .map(|row| row.label.clone())
                    .unwrap_or_else(|| model.id.clone()),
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
                search_key: String::new(),
            };
            row.refresh_search_key();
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
        let mut matched: Vec<usize> = Vec::new();

        for (index, row) in self.rows.iter().enumerate() {
            if let Some(provider) = &self.provider_filter
                && &row.provider != provider
            {
                continue;
            }
            if !needle.is_empty() && !row.search_key.contains(&needle) {
                continue;
            }
            let keep = match self.tab {
                Tab::All => true,
                Tab::Connected => row.connected,
                Tab::Favorites => self.favorites.iter().any(|id| id == &row.id),
                Tab::Reasoning => !row.variants.is_empty(),
            };
            if keep {
                matched.push(index);
            }
        }

        let rows = &self.rows;
        matched.sort_by(|left, right| {
            let (a, b) = (&rows[*left], &rows[*right]);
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

        self.filtered = matched;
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
    fn cycle_effort(&mut self, forward: bool) {
        let Some(row) = self.row().cloned() else {
            return;
        };
        if row.variants.is_empty() {
            self.note = Some((false, format!("{} takes no reasoning effort", row.id)));
            return;
        }
        let current = self
            .effort(&row.id, &row.variants)
            .and_then(|effort| row.variants.iter().position(|value| value == &effort));
        let next = match (current, forward) {
            (Some(index), true) => (index + 1) % row.variants.len(),
            (Some(index), false) => (index + row.variants.len() - 1) % row.variants.len(),
            (None, true) => 0,
            (None, false) => row.variants.len() - 1,
        };
        self.efforts
            .insert(row.id.clone(), row.variants[next].to_string());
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
    fn apply_selection(&mut self, app: &mut App) {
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
        section.reasoning_effort = self.effort(&row.id, &row.variants);
        if row.variants.is_empty() {
            section.reasoning_efforts = None;
            section.reasoning_efforts_model = None;
        } else {
            section.reasoning_efforts = Some(row.variants.clone());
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
        match config.save(&app.config_path) {
            Ok(()) => {
                app.config = config;
                app.model = row.id.clone();
                app.reasoning_effort = effort.clone();
                if app.context_model != row.id
                    || !app.context_provider.eq_ignore_ascii_case(&row.provider)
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
                    format!("{} · {}{} — active now", row.id, row.provider, effort),
                ));
            }
            Err(error) => {
                self.note = Some((false, format!("cannot save the model: {error:#}")));
            }
        }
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

    /// Move the rail selection, clamped to the ends.
    fn rail_by(&mut self, delta: isize) {
        if self.rail.is_empty() {
            return;
        }
        let last = self.rail.len().saturating_sub(1) as isize;
        self.rail_selected = (self.rail_selected as isize + delta).clamp(0, last) as usize;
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

    /// The rail: one line per provider, its key state, and its model count.
    fn render_rail(&self, frame: &mut Frame, area: Rect) {
        if area.width < 12 || area.height < 3 {
            return;
        }
        let t = tokens();
        let focused = self.focus == FocusZone::Rail;
        let mut lines: Vec<Line> = Vec::new();
        for (index, entry) in self.rail.iter().enumerate() {
            let selected = index == self.rail_selected;
            let dot = if entry.ready { "●" } else { "○" };
            let dot_color = if entry.ready { t.success } else { t.warning };
            let style = if selected && focused {
                selected_ink()
            } else if selected {
                Style::default().fg(t.text).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.text)
            };
            let name_room = area.width.saturating_sub(11) as usize;
            let count = if self.loading.contains(&entry.name) {
                "…".to_string()
            } else if entry.loaded {
                entry.count.to_string()
            } else {
                "?".to_string()
            };
            lines.push(Line::from(vec![
                // The active provider is marked even when it is not the
                // highlighted row: those are two different facts.
                Span::styled(
                    if entry.active { "★ " } else { "  " },
                    Style::default().fg(t.accent),
                ),
                Span::styled(format!("{dot} "), Style::default().fg(dot_color)),
                Span::styled(ellipsize(&entry.display, name_room), style),
                Span::styled(format!(" {count}"), Style::default().fg(t.muted)),
            ]));
        }
        // Untested counts are not worth a blank rail: say why it is empty.
        if lines.is_empty() {
            lines.push(Line::from(Span::styled(
                "no providers in this build",
                Style::default().fg(t.muted),
            )));
        }
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" providers ")
            .border_style(Style::default().fg(if focused { t.accent } else { t.border }));
        frame.render_widget(Paragraph::new(lines).block(block), area);
    }

    fn set_provider_filter(&mut self, provider: &str) {
        self.provider_filter = if self.provider_filter.as_deref() == Some(provider) {
            None
        } else {
            Some(provider.to_string())
        };
        self.apply_filters();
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

    fn close_popups(&mut self) -> bool {
        if self.details.take().is_some() || self.compare.take().is_some() {
            return true;
        }
        false
    }

    /// What the box is showing: the provider's own list, a request in flight,
    /// or the compiled-in fallback. Said in the border rather than in a row of
    /// its own, because it is a caption for the table under it.
    fn title(&self) -> String {
        if let Some(provider) = self
            .provider_filter
            .as_ref()
            .filter(|provider| self.loading.contains(*provider))
        {
            return format!(" Models — asking {provider} for its list… ");
        }
        if let Some(provider) = self
            .provider_filter
            .as_ref()
            .filter(|provider| self.live_for.contains(*provider))
        {
            let count = self
                .rows
                .iter()
                .filter(|row| self.provider_filter.as_deref() == Some(row.provider.as_str()))
                .count();
            return format!(" Models — {provider} · {count} from the provider ");
        }
        match self.loading.len() {
            0 if self.live_for.is_empty() => " Models — built-in list ".to_string(),
            0 => format!(
                " Models — live lists for {} provider(s) ",
                self.live_for.len()
            ),
            1 => format!(
                " Models — asking {} for its list… ",
                self.loading.iter().next().expect("one provider")
            ),
            count => format!(" Models — asking {count} providers for their lists… "),
        }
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
                "no model matches — backspace edits the search, esc clears it, alt-0 clears the provider".to_string(),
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
            return "enter stores the key · esc cancels · the key is masked";
        }
        match self.focus {
            FocusZone::Tabs => "←→ tabs · ↑↓ models/tabs · tab focus · enter use · esc close",
            FocusZone::Rail => "↑↓ providers · enter filter or connect · alt+p models · esc models",
            FocusZone::Table => {
                "type to filter · ↑↓ models · ←→ reasoning · enter use · alt+r refresh · alt+p providers"
            }
        }
    }
}

impl Default for ModelsOverlay {
    fn default() -> Self {
        Self::new()
    }
}

fn cmp_price(left: Option<f64>, right: Option<f64>) -> std::cmp::Ordering {
    match (left, right) {
        (Some(left), Some(right)) => left
            .partial_cmp(&right)
            .unwrap_or(std::cmp::Ordering::Equal),
        // Unpriced sorts last either way, and never looks like "free".
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// The wire shape a provider preset speaks.
fn kind_of(provider: &str) -> Kind {
    crate::connect::known_providers()
        .iter()
        .find(|info| info.name == provider)
        .map(|info| info.kind)
        .unwrap_or(Kind::OpenAi)
}

/// The endpoint a preset lives at.
fn base_url_for(provider: &str, kind: Kind) -> String {
    crate::connect::known_providers()
        .iter()
        .find(|info| info.name == provider)
        .map(|info| info.default_base_url)
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| kind.default_base_url())
        .to_string()
}

/// Whether a turn could run on this provider right now.
///
/// The same precedence the request path uses: a stored preset key, the account
/// token for Memnoth, then the provider's own environment variable, then the
/// resolved settings for the provider this session is already pointed at.
/// What the rail and the key prompt call a provider. The id is the fallback: a
/// provider this build does not preset still has one.
fn display_name(provider: &str) -> String {
    crate::connect::known_providers()
        .into_iter()
        .find(|info| info.name == provider)
        .map(|info| info.display_name.to_string())
        .unwrap_or_else(|| provider.to_string())
}

fn provider_ready(
    stored: &std::collections::BTreeMap<String, String>,
    settings: Option<&Settings>,
    provider: &str,
) -> bool {
    // The preset's own environment variable is what the turn path reads, so it
    // is what the rail reads. Kilo accepts a second spelling; the helper knows
    // both rather than this screen inventing a third rule.
    if let Some(info) = crate::connect::known_providers()
        .into_iter()
        .find(|info| info.name == provider)
        && (info.env_key().is_some() || stored.contains_key(info.name))
    {
        return true;
    }

    let Some(settings) = settings.filter(|settings| settings.ready()) else {
        return false;
    };
    if settings.kind == Kind::Memnoth && provider == "memnoth" {
        return true;
    }
    settings.kind == kind_of(provider)
        && settings
            .provider_name
            .as_deref()
            .map(|name| name == provider)
            .unwrap_or(true)
        && settings.api_key.is_some()
}

/// Fill `connected` once per provider, not once per row. The caller hands in one
/// credential snapshot, so this is pure bookkeeping rather than a keyring call
/// per row.
fn seed_connectivity(
    rows: &mut [ModelRow],
    stored: &std::collections::BTreeMap<String, String>,
    settings: Option<&Settings>,
) {
    let mut cache: std::collections::BTreeMap<String, bool> = std::collections::BTreeMap::new();
    for row in rows.iter_mut() {
        let ready = *cache
            .entry(row.provider.clone())
            .or_insert_with(|| provider_ready(stored, settings, &row.provider));
        row.connected = ready;
    }
}

fn format_context(tokens: u32) -> String {
    match tokens {
        0 => "—".to_string(),
        tokens if tokens >= 1_000_000 => format!("{}M", tokens / 1_000_000),
        tokens if tokens >= 1_000 => format!("{}k", tokens / 1_000),
        tokens => tokens.to_string(),
    }
}

fn format_price(price: Option<f64>) -> String {
    match price {
        Some(price) if price < 1.0 => format!("{price:.2}"),
        Some(price) => format!("{price:.1}"),
        None => "—".to_string(),
    }
}

/// Selected-row ink: accent foreground and weight, never a background fill.
///
/// The `▸` highlight symbol and the BOLD/UNDERLINED modifiers carry the
/// selection when NO_COLOR resets every token, so no orange band is needed.
fn selected_ink() -> Style {
    Style::default()
        .fg(tokens().accent)
        .add_modifier(Modifier::BOLD)
        .add_modifier(Modifier::UNDERLINED)
}

/// The `live` marker on a row that came from the provider's own `/models`.
///
/// The word stays in the text even when colour is stripped: a green dot alone
/// would become an unexplained glyph under `NO_COLOR`. The success token is the
/// meaning at a glance; the word is the meaning that survives. Selection is ink
/// only now, so the word keeps its success green on every row.
fn live_marker() -> Span<'static> {
    let t = tokens();
    Span::styled(
        " live",
        Style::default().fg(t.success).add_modifier(Modifier::BOLD),
    )
}

impl Overlay for ModelsOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Models
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.focus = FocusZone::Table;
        self.details = None;
        self.compare = None;
        self.note = None;
    }

    fn on_open(&mut self, app: &mut App) {
        self.reload(app);
    }

    fn on_models_loaded(&mut self, result: &ModelsLoaded) {
        // Any finished request can update the rows: a list fetched by startup
        // metadata discovery is just as real as one this screen asked for.
        self.loading.remove(&result.provider);
        match &result.error {
            None => {
                self.replace_live_rows(&result.provider, &result.models);
                self.live_for.insert(result.provider.clone());
                self.sync_rail_entry(&result.provider);
                self.note = Some((
                    true,
                    format!(
                        "{} models listed by {} — enter uses one",
                        result.models.len(),
                        result.provider
                    ),
                ));
            }
            Some(error) => {
                self.sync_rail_entry(&result.provider);
                self.note = Some((
                    false,
                    format!(
                        "{} did not list its models ({error}) — showing the last known list",
                        result.provider
                    ),
                ));
            }
        }
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }

        // A popup owns its dismissal, so the key that closes it cannot also act
        // on the row behind it.
        if self.close_popups() {
            return OverlayAction::None;
        }

        // The key field owns the keyboard while it is open: a character typed
        // for a key must never also land in the search behind it.
        if let Some(mut form) = self.key_form.take() {
            match form.handle_key(key) {
                KeyInput::Edit => self.key_form = Some(form),
                KeyInput::Cancelled => {
                    self.wanted = None;
                    self.note = Some((false, "key not set — nothing stored".to_string()));
                }
                KeyInput::Empty => {
                    self.note = Some((false, "empty key — nothing stored".to_string()));
                    self.key_form = Some(form);
                }
                KeyInput::Failed(error) => {
                    self.note = Some((false, error));
                    self.key_form = Some(form);
                }
                KeyInput::Stored => {
                    let provider = form.provider().to_string();
                    let display = form.display().to_string();
                    // The key makes a different catalogue visible, so the old
                    // list is not evidence any more. Invalidate and ask for the
                    // provider that was just connected, not the configured one:
                    // this is the step that used to require a restart.
                    app.invalidate_models(&provider);
                    app.request_provider_models(&provider, true);
                    // Re-read connectivity from the credential store before
                    // anything else: the row this key was for has to stop
                    // saying "no key" before it is used.
                    self.reload(app);
                    self.provider_filter = Some(provider);
                    self.apply_filters();
                    match self.wanted.take() {
                        Some(id) => {
                            self.focus(&id);
                            self.apply_selection(app);
                        }
                        None if self
                            .provider_filter
                            .as_ref()
                            .is_some_and(|provider| self.loading.contains(provider)) =>
                        {
                            self.note = Some((
                                true,
                                format!("key stored for {display} — loading its models…"),
                            ));
                        }
                        None => {
                            self.note =
                                Some((true, format!("key stored for {display} — enter uses one")));
                        }
                    }
                }
            }
            return OverlayAction::None;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc if self.focus == FocusZone::Rail => self.focus = FocusZone::Table,
            KeyCode::Esc => {
                // One esc clears the filter; the next closes. A filter that
                // cannot be cleared with the same key as every other cancel
                // is a trap on a screen whose whole job is narrowing.
                if !self.search.is_empty() {
                    self.search.clear();
                    self.apply_filters();
                } else {
                    return OverlayAction::Close;
                }
            }
            KeyCode::Backspace if !alt => {
                self.search.pop();
                self.apply_filters();
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = match self.focus {
                    FocusZone::Tabs => FocusZone::Table,
                    FocusZone::Table => FocusZone::Tabs,
                    // The rail is a side road, not part of the tab/model loop:
                    // `tab` from it returns to the models it filters.
                    FocusZone::Rail => FocusZone::Table,
                };
            }
            KeyCode::Up => match self.focus {
                // Up past the first model reaches the tab bar; the grid is one
                // surface, not two screens stacked.
                FocusZone::Table if self.selected == 0 => self.focus = FocusZone::Tabs,
                FocusZone::Table => self.move_by(-1),
                FocusZone::Tabs => self.cycle_tab(false),
                FocusZone::Rail => self.rail_by(-1),
            },
            KeyCode::Down => match self.focus {
                FocusZone::Tabs => self.focus = FocusZone::Table,
                FocusZone::Table => self.move_by(1),
                FocusZone::Rail => self.rail_by(1),
            },
            KeyCode::PageUp => {
                if self.focus == FocusZone::Table {
                    self.move_by(-10);
                } else {
                    self.cycle_tab(false);
                }
            }
            KeyCode::PageDown => {
                if self.focus == FocusZone::Table {
                    self.move_by(10);
                } else {
                    self.cycle_tab(true);
                }
            }
            KeyCode::Home => {
                self.selected = 0;
                self.table.select(Some(0));
            }
            KeyCode::End => {
                self.selected = self.filtered.len().saturating_sub(1);
                self.table.select(Some(self.selected));
            }
            // The horizontal arrows belong to the focused zone: tabs on the
            // tab bar, reasoning effort on a model row. The visual difference
            // is in the render, not in a mode the person has to remember.
            KeyCode::Left => match self.focus {
                FocusZone::Tabs => self.cycle_tab(false),
                FocusZone::Table => self.cycle_effort(false),
                FocusZone::Rail => self.rail_by(-1),
            },
            KeyCode::Right => match self.focus {
                FocusZone::Tabs => self.cycle_tab(true),
                FocusZone::Table => self.cycle_effort(true),
                FocusZone::Rail => self.rail_by(1),
            },
            KeyCode::Enter => match self.focus {
                FocusZone::Rail => self.enter_rail(app),
                _ => self.apply_selection(app),
            },
            // Typing searches, so the one-letter actions moved behind alt:
            // the letters they used to take are the letters of the models.
            KeyCode::Char(ch) if alt => match ch.to_ascii_lowercase() {
                'f' => self.toggle_favorite(app),
                'c' => self.compare = Some(self.selected),
                'i' => self.details = Some(self.selected),
                's' => {
                    self.sort = self.sort.next();
                    self.apply_filters();
                }
                'r' => self.refresh_live(app),
                // `p` cannot be bare — typing searches — so the rail is a
                // modifier away, like every other action here.
                'p' => {
                    self.focus = if self.focus == FocusZone::Rail {
                        FocusZone::Table
                    } else {
                        FocusZone::Rail
                    }
                }
                '0' => {
                    self.provider_filter = None;
                    self.apply_filters();
                }
                digit @ '1'..='6' => {
                    let index = digit as usize - '1' as usize;
                    let providers = crate::connect::known_providers();
                    if let Some(info) = providers.get(index) {
                        let name = info.name.to_string();
                        self.set_provider_filter(&name);
                    }
                }
                _ => {}
            },
            KeyCode::Char('s') if ctrl => {
                self.descending = !self.descending;
                self.apply_filters();
            }
            KeyCode::Char('r') if ctrl => self.refresh_live(app),
            // Everything else types: the search is on from the moment the
            // screen opens, so finding a model never needs a prefix key.
            KeyCode::Char(ch) if !ctrl && !alt => {
                self.search.push(ch);
                self.apply_filters();
            }
            _ => {}
        }
        OverlayAction::None
    }

    /// A pasted query is a search, not a set of key presses — unless a key
    /// field is open, which is what a paste is usually for.
    fn handle_paste(&mut self, text: &str) -> bool {
        if let Some(form) = self.key_form.as_mut() {
            form.paste(text);
            return true;
        }
        self.search
            .extend(text.chars().filter(|ch| !ch.is_control()));
        self.apply_filters();
        true
    }

    /// Clicks and the wheel. Tabs are four equal quarters of their bar; a
    /// model row selects, a second click on the selected row uses it, and
    /// the reasoning column steps the effort. Every region the render drew
    /// is clickable, because a row that looks like a button and is not one
    /// is a lie.
    fn handle_mouse(&mut self, mouse: MouseEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        let position = mouse.column;
        let row = mouse.row;
        match mouse.kind {
            MouseEventKind::ScrollUp => self.wheel(true),
            MouseEventKind::ScrollDown => self.wheel(false),
            MouseEventKind::Down(MouseButton::Left) => {
                if self.rail_area.contains(Position::new(position, row)) {
                    // One line per provider, under the block's top border.
                    let first = self.rail_area.y.saturating_add(1);
                    if row >= first {
                        let index = (row - first) as usize;
                        if index < self.rail.len() {
                            self.rail_selected = index;
                            self.focus = FocusZone::Rail;
                            self.enter_rail(app);
                        }
                    }
                } else if self.tabs_area.contains(Position::new(position, row)) {
                    let quarter = ((position.saturating_sub(self.tabs_area.x)) as usize) * 4
                        / self.tabs_area.width.max(1) as usize;
                    let tab =
                        [Tab::All, Tab::Connected, Tab::Favorites, Tab::Reasoning][quarter.min(3)];
                    if tab != self.tab {
                        self.tab = tab;
                        self.selected = 0;
                        self.apply_filters();
                    }
                    self.focus = FocusZone::Tabs;
                } else if self.table_area.contains(Position::new(position, row)) {
                    // First content row is under the header; the block adds
                    // one border row above the header.
                    let first = self.table_area.y + 2;
                    if row >= first {
                        let offset = (row - first) as usize;
                        let target = self.table.offset() + offset;
                        if target < self.filtered.len() {
                            let in_effort =
                                position >= self.effort_col.0 && position < self.effort_col.1;
                            if in_effort && target == self.selected {
                                self.cycle_effort(true);
                            } else if in_effort && target != self.selected {
                                self.selected = target;
                                self.table.select(Some(target));
                                self.cycle_effort(true);
                            } else if target == self.selected {
                                self.apply_selection(app);
                            } else {
                                self.selected = target;
                                self.table.select(Some(target));
                            }
                            self.focus = FocusZone::Table;
                        }
                    }
                }
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible {
            return;
        }
        let t = tokens();
        frame.render_widget(Clear, area);

        // Status and hints are two fixed rows at the bottom. They exist whether
        // or not they have anything to say, so a note cannot move the table —
        // and the hints no longer disappear behind the note that replaced them.
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Length(2),
                Constraint::Min(4),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .split(area);

        let titles: Vec<&str> = [Tab::All, Tab::Connected, Tab::Favorites, Tab::Reasoning]
            .iter()
            .map(|tab| tab.label())
            .collect();
        let active = [Tab::All, Tab::Connected, Tab::Favorites, Tab::Reasoning]
            .iter()
            .position(|tab| *tab == self.tab)
            .unwrap_or(0);
        // The focused zone carries the bold border: that is what the arrows
        // answer to, and it is also what a click lands on.
        // The focus ring is the "active" token; the unfocused rule is the
        // border token. The hint row and the bold highlight say the same thing
        // when both resolve to Reset under NO_COLOR.
        let tabs_border = if self.focus == FocusZone::Tabs {
            Style::default().fg(t.accent)
        } else {
            Style::default().fg(t.border)
        };
        let tabs = Tabs::new(titles)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(self.title())
                    .border_style(tabs_border),
            )
            .select(active)
            .style(Style::default().fg(t.muted))
            .highlight_style(Style::default().fg(t.accent).add_modifier(Modifier::BOLD));
        self.tabs_area = chunks[0];
        frame.render_widget(tabs, chunks[0]);

        // The search is on from the moment the screen opens: typing filters.
        // The line still says what it is, with a caret parked after the query,
        // and the active filters beside it so a filtered-out model is
        // explainable rather than missing.
        // The query is what the person typed — primary text. The label and the
        // active filters are captions, so they take the muted role.
        let filter = self
            .provider_filter
            .as_ref()
            .map(|provider| format!(" · provider {provider}"))
            .unwrap_or_default();
        let sort = format!(
            " · sort {}{}",
            self.sort.label(),
            if self.descending { " ▼" } else { " ▲" }
        );
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("search: ", Style::default().fg(t.muted)),
                Span::styled(self.search.clone(), Style::default().fg(t.text)),
                Span::styled(filter, Style::default().fg(t.muted)),
                Span::styled(sort, Style::default().fg(t.muted)),
            ])),
            chunks[1],
        );
        // A real caret in the field, not a block glyph that cannot be typed
        // over: ratatui places the terminal's own cursor.
        {
            let prefix = "search: ".chars().count() as u16;
            let typed = self.search.chars().count() as u16;
            let x =
                (chunks[1].x + prefix + typed).min(chunks[1].x + chunks[1].width.saturating_sub(1));
            frame.set_cursor_position(Position::new(x, chunks[1].y));
        }

        let default_model = self.current.clone();
        let mut rows: Vec<Row> = Vec::new();
        for (position, index) in self.filtered.iter().enumerate() {
            let row = &self.rows[*index];
            let selected = position == self.selected;
            let is_default = default_model.as_deref() == Some(row.id.as_str());
            let favorite = self.favorites.iter().any(|id| id == &row.id);
            let effort = self.effort(&row.id, &row.variants);
            let effort_text = match (&effort, row.variants.is_empty()) {
                (Some(effort), _) => effort.clone(),
                (None, true) => "—".to_string(),
                _ => "—".to_string(),
            };
            let status = if row.deprecated {
                "✗ deprecated"
            } else if row.connected {
                "● ready"
            } else {
                "○ no key"
            };

            let mut name = row.label.clone();
            if is_default {
                name.push_str(" ★");
            }
            if favorite {
                name.push_str(" ⭐");
            }
            let mut name_spans = vec![Span::raw(name)];
            if row.live {
                name_spans.push(live_marker());
            }

            // Selection is ink, not a fill: accent + BOLD/UNDERLINED on the
            // table zone. With the tab bar focused the row keeps only the bold
            // marker, so the eye can tell which zone the arrows answer to.
            let style = if selected && self.focus == FocusZone::Table {
                selected_ink()
            } else if selected {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.text)
            };
            rows.push(
                Row::new(vec![
                    Cell::from(Line::from(name_spans)),
                    Cell::from(row.provider.clone()),
                    Cell::from(format_context(row.context)),
                    Cell::from(format_price(row.input_per_mtok)),
                    Cell::from(format_price(row.output_per_mtok)),
                    Cell::from(effort_text),
                    Cell::from(status),
                ])
                .style(style),
            );
        }

        let header = Row::new(vec![
            Cell::from("model"),
            Cell::from("provider"),
            Cell::from("ctx"),
            Cell::from("$in"),
            Cell::from("$out"),
            Cell::from("reasoning"),
            Cell::from("status"),
        ])
        .style(Style::default().fg(t.muted).add_modifier(Modifier::BOLD));

        let table = Table::new(
            rows,
            [
                Constraint::Min(28),
                Constraint::Length(11),
                Constraint::Length(6),
                Constraint::Length(7),
                Constraint::Length(7),
                Constraint::Length(10),
                Constraint::Length(12),
            ],
        )
        .header(header)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" {} models ", self.filtered.len()))
                .border_style(Style::default().fg(t.border)),
        )
        .row_highlight_style(Style::default().add_modifier(Modifier::BOLD))
        .highlight_symbol("▸");

        // The rail takes the left column: which providers can answer at all is
        // the question the model rows cannot answer for themselves.
        let columns =
            Layout::horizontal([Constraint::Length(24), Constraint::Min(30)]).split(chunks[2]);
        self.rail_area = columns[0];
        self.table_area = columns[1];
        self.render_rail(frame, columns[0]);
        // The reasoning column's x range, for click-to-cycle: one border plus
        // the five columns left of it.
        let effort_x = columns[1].x.saturating_add(1 + 28 + 11 + 6 + 7 + 7 + 1);
        self.effort_col = (effort_x, effort_x + 10);
        let mut state = self.table.clone();
        state.select(if self.filtered.is_empty() {
            None
        } else {
            Some(self.selected)
        });
        frame.render_stateful_widget(table, columns[1], &mut state);
        self.table = state;

        frame.render_widget(Paragraph::new(self.status(chunks[3].width)), chunks[3]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                ellipsize(self.hints(), chunks[4].width as usize),
                Style::default().fg(t.muted),
            ))),
            chunks[4],
        );

        if let Some(index) = self.details
            && let Some(row) = self.filtered.get(index).and_then(|i| self.rows.get(*i))
        {
            self.render_details(frame, area, row);
        }
        if let Some(index) = self.compare
            && let Some(row) = self.filtered.get(index).and_then(|i| self.rows.get(*i))
        {
            self.render_compare(frame, area, row, default_model.as_deref());
        }

        // The key field is drawn last, over everything: while it is open it owns
        // the keyboard, so it has to own the eye as well.
        if let Some(form) = &self.key_form {
            let width = area.width.saturating_sub(8).clamp(32, 72);
            let height = 5.min(area.height);
            let popup = Rect::new(
                area.x + (area.width - width) / 2,
                area.y + (area.height.saturating_sub(height)) / 2,
                width,
                height,
            );
            form.render(frame, popup);
        }
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("/models", "The models your provider lists (alias: /model)"),
            ("type", "Filter by model id or provider — typing searches"),
            ("↑/↓", "Move through models; ↑ at the top reaches the tabs"),
            ("←/→", "Reasoning on a model row, tabs on the tab bar"),
            (
                "Enter",
                "Use this model — or, on a provider with no key, ask for the key here",
            ),
            ("Tab", "Move between the tab bar and the models"),
            (
                "Alt+p",
                "The provider rail: who has a key, and who is active",
            ),
            (
                "Enter on the rail",
                "Filter to that provider, or connect it",
            ),
            ("Alt+1..6, Alt+0", "Filter by provider, alt-0 clears"),
            ("Alt+s, Ctrl+s", "Sort field, direction"),
            ("Alt+f", "Favorite (persisted)"),
            ("Alt+c", "Compare with the current model"),
            ("Alt+i", "Details"),
            (
                "Alt+r, Ctrl+r",
                "Refresh the provider you are viewing (rail, filter, or active)",
            ),
            ("wheel / click", "Scroll, pick a tab, pick a model, use it"),
            ("esc", "Clear the filter, then close"),
        ]
    }
}

impl ModelsOverlay {
    fn render_details(&self, frame: &mut Frame, area: Rect, row: &ModelRow) {
        let width = ((area.width as u32 * 4 / 5) as u16).clamp(56, area.width);
        let height = ((area.height as u32 * 3 / 4) as u16).clamp(16, area.height);
        let popup = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        frame.render_widget(Clear, popup);

        let effort = self.effort(&row.id, &row.variants);
        let lines = vec![
            format!("id            {}", row.id),
            format!("provider      {}", row.provider),
            format!(
                "context       {} in · {} out",
                format_context(row.context),
                format_context(row.max_output)
            ),
            format!(
                "price         ${} in · ${} out per Mtok",
                format_price(row.input_per_mtok),
                format_price(row.output_per_mtok)
            ),
            format!(
                "reasoning     {}",
                match (&effort, row.variants.is_empty()) {
                    (Some(effort), _) => format!("{effort} ({})", row.variants.join(" / ")),
                    _ => "not supported".to_string(),
                }
            ),
            format!(
                "capabilities  {}{}{}",
                if row.tools { "tools " } else { "" },
                if row.vision { "vision " } else { "" },
                if row.json { "json" } else { "" }
            ),
            format!(
                "status        {}{}",
                if row.connected {
                    "key present"
                } else {
                    "no key"
                },
                if row.deprecated { " · deprecated" } else { "" }
            ),
            String::new(),
            if row.live {
                "from the provider's own /models; unpriced entries are priced".to_string()
            } else {
                "from the catalogue in this build; Enter makes it active".to_string()
            },
            if row.live {
                "by the built-in table only, so '—' means unknown.".to_string()
            } else {
                "immediately — no restart.".to_string()
            },
        ];

        let text: Vec<Line> = lines
            .into_iter()
            .map(|line| Line::from(Span::raw(line)))
            .collect();
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" {} — details ", row.label))
            .border_style(Style::default().fg(tokens().border));
        frame.render_widget(
            Paragraph::new(text).wrap(Wrap { trim: false }).block(block),
            popup,
        );
    }

    fn render_compare(&self, frame: &mut Frame, area: Rect, row: &ModelRow, default: Option<&str>) {
        let t = tokens();
        let current = default.unwrap_or("(none)");
        let width = ((area.width as u32 * 3 / 4) as u16).clamp(60, area.width);
        let height = 14.min(area.height);
        let popup = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        frame.render_widget(Clear, popup);

        // 100k in, 4k out: one long session turn, so the numbers are comparable
        // rather than abstract.
        let estimate = |model: &ModelRow| match (model.input_per_mtok, model.output_per_mtok) {
            (Some(input), Some(output)) => {
                format!("${:.2}", input * 0.1 + output * 0.004)
            }
            _ => "unpriced".to_string(),
        };
        let current_row = self.rows.iter().find(|candidate| candidate.id == current);
        let price = |model: Option<&ModelRow>, pick: fn(&ModelRow) -> Option<f64>| match model {
            Some(model) => format_price(pick(model)),
            None => "—".to_string(),
        };

        let lines = vec![
            Line::from(vec![
                Span::styled("                  ", Style::default()),
                Span::styled(format!("{:>16}", "current"), Style::default().fg(t.muted)),
                Span::styled(format!("{:>18}", "selected"), Style::default().fg(t.accent)),
            ]),
            Line::from(vec![
                Span::styled("model             ", Style::default().fg(t.muted)),
                Span::raw(format!("{:>16}", truncate(current, 16))),
                Span::raw(format!("{:>18}", truncate(&row.id, 18))),
            ]),
            Line::from(vec![
                Span::styled("provider          ", Style::default().fg(t.muted)),
                Span::raw(format!(
                    "{:>16}",
                    truncate(
                        current_row
                            .map(|model| model.provider.as_str())
                            .unwrap_or("—"),
                        16
                    )
                )),
                Span::raw(format!("{:>18}", row.provider)),
            ]),
            Line::from(vec![
                Span::styled("context           ", Style::default().fg(t.muted)),
                Span::raw(format!(
                    "{:>16}",
                    format_context(current_row.map(|model| model.context).unwrap_or(0))
                )),
                Span::raw(format!("{:>18}", format_context(row.context))),
            ]),
            Line::from(vec![
                Span::styled("in $/Mtok         ", Style::default().fg(t.muted)),
                Span::raw(format!(
                    "{:>16}",
                    price(current_row, |model| model.input_per_mtok)
                )),
                Span::raw(format!("{:>18}", format_price(row.input_per_mtok))),
            ]),
            Line::from(vec![
                Span::styled("out $/Mtok        ", Style::default().fg(t.muted)),
                Span::raw(format!(
                    "{:>16}",
                    price(current_row, |model| model.output_per_mtok)
                )),
                Span::raw(format!("{:>18}", format_price(row.output_per_mtok))),
            ]),
            Line::from(vec![
                Span::styled("100k in + 4k out  ", Style::default().fg(t.muted)),
                Span::raw(format!(
                    "{:>16}",
                    current_row.map(estimate).unwrap_or_else(|| "—".to_string())
                )),
                Span::raw(format!("{:>18}", estimate(row))),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                "enter uses the selected model · esc closes",
                Style::default().fg(t.muted),
            )),
        ];

        let block = Block::default()
            .borders(Borders::ALL)
            .title(" compare ")
            .border_style(Style::default().fg(t.border));
        frame.render_widget(Paragraph::new(lines).block(block), popup);
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened_overlay() -> ModelsOverlay {
        let mut overlay = ModelsOverlay::new();
        overlay.show();
        overlay.rows = catalogue();
        overlay.apply_filters();
        overlay
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// Enter on a model whose provider has no key asks for the key here and
    /// keeps the chosen row. Refusing and naming another screen made the person
    /// leave, connect, and come back to pick the same row again.
    #[test]
    fn enter_on_a_keyless_model_opens_the_key_field_and_keeps_the_choice() {
        let mut overlay = opened_overlay();
        let mut app = App::new("s", false);
        let position = overlay
            .filtered
            .iter()
            .position(|index| !overlay.rows[*index].connected)
            .expect("the catalogue lists providers this machine has no key for");
        overlay.selected = position;
        let row = overlay.rows[overlay.filtered[position]].clone();

        overlay.handle_key(key(KeyCode::Enter), &mut app);

        let form = overlay.key_form.as_ref().expect("the key field opens");
        assert_eq!(form.provider(), row.provider.as_str());
        assert_eq!(overlay.wanted.as_deref(), Some(row.id.as_str()));
        assert!(
            app.config.provider.is_none(),
            "nothing is written before a key exists"
        );
        assert!(
            !overlay.note.as_ref().expect("a note").0,
            "the note says what is missing"
        );
    }

    /// The rail says which providers can answer, and Enter either narrows the
    /// list to one or asks for the key that is missing.
    #[test]
    fn the_rail_shows_key_state_and_connects_what_it_cannot_use() {
        let mut overlay = opened_overlay();
        let mut app = App::new("s", false);
        overlay.rail = vec![
            RailEntry {
                name: "anthropic".into(),
                display: "Anthropic (Claude)".into(),
                ready: true,
                count: 3,
                loaded: true,
                active: false,
            },
            RailEntry {
                name: "openai".into(),
                display: "OpenAI".into(),
                ready: false,
                count: 2,
                loaded: false,
                active: false,
            },
        ];

        overlay.focus = FocusZone::Rail;
        overlay.rail_selected = 0;
        overlay.handle_key(key(KeyCode::Enter), &mut app);
        assert_eq!(overlay.provider_filter.as_deref(), Some("anthropic"));
        assert!(
            overlay.key_form.is_none(),
            "a connected provider needs no key"
        );
        assert_eq!(overlay.focus, FocusZone::Table);

        overlay.focus = FocusZone::Rail;
        overlay.rail_selected = 1;
        overlay.handle_key(key(KeyCode::Enter), &mut app);
        assert_eq!(
            overlay.key_form.as_ref().map(|form| form.provider()),
            Some("openai"),
            "a provider with no key asks for it right there"
        );
    }

    /// A character typed for a key must never also land in the search behind
    /// it: the field owns the keyboard while it is open.
    #[test]
    fn the_open_key_field_swallows_typing() {
        let mut overlay = opened_overlay();
        let mut app = App::new("s", false);
        overlay.key_form = Some(crate::tui::overlays::provider_key::KeyForm::new(
            "openai", "OpenAI",
        ));

        overlay.handle_key(key(KeyCode::Char('z')), &mut app);

        assert!(overlay.search.is_empty(), "the letter went to the key");
        assert_eq!(
            overlay.key_form.as_ref().map(|form| form.masked()),
            Some("•".to_string())
        );
    }

    /// Typing filters without a prefix key: the search is on from the moment
    /// the screen opens.
    #[test]
    fn typing_searches_without_a_slash() {
        let mut overlay = opened_overlay();
        let mut app = App::new("s", false);
        for ch in "deepseek".chars() {
            overlay.handle_key(key(KeyCode::Char(ch)), &mut app);
        }
        assert_eq!(overlay.search, "deepseek");
        assert!(
            overlay.filtered.iter().all(|index| overlay.rows[*index]
                .id
                .to_ascii_lowercase()
                .contains("deepseek")),
            "every row the filter kept names deepseek"
        );
        // One esc clears the filter rather than closing the screen.
        overlay.handle_key(key(KeyCode::Esc), &mut app);
        assert!(overlay.search.is_empty());
        // A second esc closes.
        let action = overlay.handle_key(key(KeyCode::Esc), &mut app);
        assert!(matches!(action, OverlayAction::Close));
    }

    /// The arrows belong to the focused zone: on the tab bar they cycle tabs,
    /// and up past the first model reaches that bar.
    #[test]
    fn the_arrows_answer_to_the_focused_zone() {
        let mut overlay = opened_overlay();
        let mut app = App::new("s", false);
        assert!(overlay.focus == FocusZone::Table);
        overlay.handle_key(key(KeyCode::Up), &mut app);
        assert!(overlay.focus == FocusZone::Tabs, "up past the first row");
        let before = overlay.tab;
        overlay.handle_key(key(KeyCode::Right), &mut app);
        assert_ne!(overlay.tab, before, "right on the tab bar changes tab");
        overlay.handle_key(key(KeyCode::Left), &mut app);
        assert_eq!(overlay.tab, before, "left returns to the first tab");
        overlay.handle_key(key(KeyCode::Down), &mut app);
        assert!(overlay.focus == FocusZone::Table, "down returns to models");
        // On a model row, the same arrows change reasoning effort instead.
        let position = overlay
            .filtered
            .iter()
            .position(|index| !overlay.rows[*index].variants.is_empty())
            .expect("a reasoning model is listed");
        overlay.selected = position;
        let id = overlay.rows[overlay.filtered[position]].id.clone();
        let first = overlay.effort(&id, &overlay.rows[overlay.filtered[position]].variants);
        overlay.handle_key(key(KeyCode::Right), &mut app);
        let next = overlay.effort(&id, &overlay.rows[overlay.filtered[position]].variants);
        assert_ne!(first, next, "right on a model steps the effort");
    }

    /// The wheel moves the selection without a click, and clicking a tab
    /// quarter focuses the tab bar.
    #[test]
    fn wheel_and_click_reach_the_list() {
        let mut overlay = opened_overlay();
        // Pretend a frame was drawn at a known rect.
        overlay.tabs_area = Rect::new(0, 0, 80, 3);
        overlay.table_area = Rect::new(0, 5, 80, 10);
        let mut app = App::new("s", false);
        let mouse = |kind| MouseEvent {
            kind,
            column: 5,
            row: 1,
            modifiers: KeyModifiers::NONE,
        };
        overlay.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left)), &mut app);
        assert!(overlay.focus == FocusZone::Tabs);
        assert!(overlay.tab == Tab::All, "leftmost quarter is All");
        // The wheel follows the focused zone, so a wheel over the tab bar
        // cycles tabs — and over the models it moves the selection.
        overlay.handle_key(key(KeyCode::Down), &mut app);
        assert!(overlay.focus == FocusZone::Table);
        let wheel = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 10,
            row: 8,
            modifiers: KeyModifiers::NONE,
        };
        overlay.handle_mouse(wheel, &mut app);
        assert!(overlay.selected > 0, "the wheel moved the selection");
    }

    /// A stored key is enough for the rail, even when the session is configured
    /// for a different provider. This is the state `/models` sees right after a
    /// key is written for a provider it is not currently using.
    #[test]
    fn a_stored_key_makes_its_provider_ready() {
        let stored =
            std::collections::BTreeMap::from([("custom".to_string(), "sk-test".to_string())]);
        assert!(provider_ready(&stored, None, "custom"));
        assert!(!provider_ready(
            &std::collections::BTreeMap::new(),
            None,
            "custom"
        ));
    }

    /// The provider's list supplies ids; the catalogue still supplies the label,
    /// price and capabilities for an id both know. Losing them made a live model
    /// look less capable than the built-in row it replaced.
    #[test]
    fn live_rows_keep_catalogue_metadata() {
        let mut overlay = opened_overlay();
        overlay.rail = vec![RailEntry {
            name: "kilo".into(),
            display: "Kilo Gateway".into(),
            ready: true,
            count: 1,
            loaded: false,
            active: false,
        }];
        let models = vec![crate::provider::ProviderModel {
            id: "anthropic/claude-sonnet-4.5".into(),
            context_window: None,
            reasoning_efforts: None,
        }];

        overlay.replace_live_rows("kilo", &models);
        overlay.live_for.insert("kilo".into());
        overlay.sync_rail_entry("kilo");

        let row = overlay
            .rows
            .iter()
            .find(|row| row.id == "anthropic/claude-sonnet-4.5")
            .expect("the live row is present");
        assert!(row.live);
        assert_eq!(row.label, "Claude Sonnet 4.5 (gateway)");
        assert_eq!(row.input_per_mtok, Some(3.0));
        assert!(row.tools && row.vision, "capabilities survived the merge");
        assert_eq!(row.context, 200_000);
        assert_eq!(overlay.rail[0].count, 1);
        assert!(overlay.rail[0].loaded);
    }

    /// Reopening the browser restores every list this process already fetched;
    /// the old overlay-owned cache was dropped with the overlay.
    #[test]
    fn cached_lists_are_restored_on_open() {
        let mut app = App::new("s", false);
        app.record_models(&ModelsLoaded {
            request_id: 0,
            provider: "kilo".into(),
            models: vec![crate::provider::ProviderModel {
                id: "kilo/live-model".into(),
                context_window: None,
                reasoning_efforts: None,
            }],
            error: None,
        });
        let mut overlay = opened_overlay();
        overlay.apply_cached_models(&app);

        assert!(overlay.live_for.contains("kilo"));
        assert!(
            overlay
                .rows
                .iter()
                .any(|row| row.id == "kilo/live-model" && row.live),
            "the cached live row came back"
        );
    }

    /// Invalidating a cache supersedes a request already in flight: the
    /// pre-key answer must not land after the new key was accepted.
    #[test]
    fn a_superseded_request_cannot_write_the_cache() {
        let mut app = App::new("s", false);
        app.invalidate_models("kilo");
        app.record_models(&ModelsLoaded {
            request_id: 0,
            provider: "kilo".into(),
            models: vec![crate::provider::ProviderModel {
                id: "old/answer".into(),
                context_window: None,
                reasoning_efforts: None,
            }],
            error: None,
        });
        assert!(
            app.cached_models("kilo").is_none(),
            "the answer from before the invalidation was written"
        );
    }

    /// The cache survives a refresh failure: "the endpoint is down" must not
    /// become "this provider has no models".
    #[test]
    fn a_failed_refresh_keeps_the_last_model_list() {
        let mut app = App::new("s", false);
        let ok = ModelsLoaded {
            request_id: 0,
            provider: "kilo".into(),
            models: vec![crate::provider::ProviderModel {
                id: "kilo/model".into(),
                context_window: Some(1000),
                reasoning_efforts: None,
            }],
            error: None,
        };
        app.record_models(&ok);
        assert!(app.models_are_fresh("kilo"));
        assert!(!app.request_models(
            "kilo".into(),
            Kind::Kilo,
            "https://127.0.0.1:1".into(),
            None
        ));

        let failed = ModelsLoaded {
            request_id: 1,
            provider: "kilo".into(),
            models: Vec::new(),
            error: Some("offline".into()),
        };
        app.record_models(&failed);
        let cached = app.cached_models("kilo").expect("cached");
        assert_eq!(cached.models.len(), 1);
        assert!(cached.error.is_some());

        app.invalidate_models("kilo");
        assert!(!app.models_are_fresh("kilo"));
    }

    #[test]
    fn the_catalogue_is_priced_from_the_shared_table() {
        let rows = catalogue();
        let sonnet = rows
            .iter()
            .find(|row| row.id == "claude-sonnet-4-5")
            .expect("sonnet is in the catalogue");
        assert_eq!(sonnet.input_per_mtok, Some(3.0));
        assert_eq!(sonnet.output_per_mtok, Some(15.0));
    }

    #[test]
    fn only_reasoning_models_offer_effort_levels() {
        assert!(
            variants_for("o3", "openai")
                .iter()
                .any(|value| value == "high")
        );
        assert!(
            variants_for("gpt-5.4", "openai")
                .iter()
                .any(|value| value == "xhigh")
        );
        assert!(
            variants_for("claude-sonnet-4-6", "anthropic")
                .iter()
                .any(|value| value == "high")
        );
        assert!(variants_for("claude-sonnet-4-5", "anthropic").is_empty());
        assert!(variants_for("gpt-4o", "openai").is_empty());
    }

    #[test]
    fn an_unknown_model_sorts_last_and_prints_as_unknown() {
        assert_eq!(format_price(None), "—");
        assert_eq!(
            cmp_price(Some(1.0), None),
            std::cmp::Ordering::Less,
            "a priced model outranks an unpriced one"
        );
    }

    #[test]
    fn context_windows_read_as_tokens_people_recognise() {
        assert_eq!(format_context(200_000), "200k");
        assert_eq!(format_context(1_000_000), "1M");
        assert_eq!(format_context(0), "—");
    }

    /// The live marker carries its meaning twice: the success colour at a
    /// glance, and the literal word when colour is stripped.
    #[test]
    fn the_live_marker_keeps_its_word_and_uses_success() {
        let t = tokens();
        let marker = live_marker();
        assert_eq!(marker.content, " live");
        assert_eq!(marker.style.fg, Some(t.success));
        assert!(marker.style.add_modifier.contains(Modifier::BOLD));
    }

    /// A provider answer keeps the live row on screen and the note line below
    /// it; the marker is a word in the buffer, not just a colour.
    #[test]
    fn a_live_row_renders_the_word_live() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut overlay = opened_overlay();
        let index = *overlay.filtered.first().expect("a catalogue row is listed");
        overlay.rows[index].live = true;

        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        let app = App::new("s", false);
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &app))
            .expect("draw must not fail");

        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(
            text.contains(" live"),
            "the live marker must be a word under NO_COLOR: {text}"
        );
    }

    /// The selected row is ink, not an orange band: the ▸ symbol and its
    /// modifiers are the cue that still reads when colour is stripped.
    #[test]
    fn selection_is_ink_with_no_fill_and_a_glyph_cue() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let t = tokens();
        let mut overlay = opened_overlay();
        let app = App::new("s", false);
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &app))
            .expect("draw must not fail");
        let buffer = terminal.backend().buffer();

        let mut saw_glyph = false;
        let mut glyph_modifier = Modifier::empty();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                let cell = &buffer[(x, y)];
                assert_ne!(cell.bg, t.selected_bg, "no selection fill at ({x},{y})");
                if cell.symbol() == "▸" {
                    saw_glyph = true;
                    glyph_modifier = cell.modifier;
                }
            }
        }
        assert!(saw_glyph, "the highlight symbol is a visible glyph");
        assert!(
            glyph_modifier.contains(Modifier::BOLD),
            "the glyph reads when colour is stripped"
        );
    }
}
