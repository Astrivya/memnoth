//! ConnectOverlay: a provider is connected by its API key, and that is all.
//!
//! The row set and every write here go through the same functions as
//! `mn connect`: `known_providers()` for presets, `store_provider_key()` for
//! keys, `probe_provider()` for the test. There is no model field, no model
//! column and no model in the details popup: a key is what connects a provider,
//! the preset already knows its endpoint, and what answers a turn is chosen in
//! `/model` from the list the provider publishes. Asking for an id here meant
//! typing one nobody knows before anything could run.
//!
//! The layout is fixed-height on purpose. The status line exists whether or not
//! there is anything to say, so a test result does not shove the table up and
//! move the row under the cursor; and the key prompt puts a real caret in the
//! field instead of a block glyph that scrolls away.
//!
//! Keys:
//!   ↑/↓        move
//!   enter      use this provider; with no key, ask for one right away
//!   k          set or replace its API key (masked, in the credential store)
//!   x          delete the stored key (press twice), so a new one can be set
//!   t          test: one real 10-token completion, then the model count
//!   d          remove the active provider from the config (the key is kept)
//!   i          details
//!   r          reload from disk
//!   esc / q    close

use crate::connect::{
    get_provider_key, known_providers, probe_provider, remove_provider_key, stored_provider_keys,
};
use crate::output::ellipsize;
use crate::provider::{Kind, Settings};
use crate::tui::app::{App, ModelsLoaded, ProviderTestResult};
use crate::tui::overlays::provider_key::{KeyForm, KeyInput};
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table, TableState, Wrap};

/// A row's last test result and the model count it reported, keyed by provider
/// name and carried across a reload: a list that re-reads itself must not erase
/// a test that finished a moment ago.
type PreviousTests = std::collections::BTreeMap<&'static str, (Option<(bool, String)>, usize)>;

/// What the overlay is doing with the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Browse,
    Key,
}

/// What the status line is saying, and therefore what semantic role it uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    Info,
    Good,
    Bad,
}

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

/// One provider row.
#[derive(Debug, Clone)]
struct ProviderRow {
    name: &'static str,
    display: &'static str,
    kind: Kind,
    base_url: String,
    /// The model a probe sends. Never rendered: `/model` owns what a turn uses,
    /// and this exists only so the test speaks the same dialect as the session.
    probe_model: String,
    has_key: bool,
    /// `ANTHROPIC_API_KEY`, `stored`, or nothing.
    key_source: String,
    active: bool,
    testing: bool,
    /// Result of the last test, kept for the session.
    last: Option<(bool, String)>,
    model_count: usize,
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

#[derive(Debug)]
pub struct ConnectOverlay {
    visible: bool,
    rows: Vec<ProviderRow>,
    /// Selection is remembered by preset name, not by index. `reload` sorts the
    /// rows (active first, then the ones with a key), so an index would silently
    /// point at a different provider after every action.
    selected: Option<&'static str>,
    table: TableState,
    /// The key being typed, if any. The field is shared with `/models`, so both
    /// screens collect, mask and store a key the same way rather than each
    /// growing its own rules.
    key: Option<KeyForm>,
    /// Delete is two presses: the first arms, the second acts.
    delete_armed: Option<&'static str>,
    info: Option<&'static str>,
    /// First visible info-popup line; arrows scroll it while it is up.
    info_scroll: usize,
    note: Option<(Tone, String)>,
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
        // Using a provider with no key only moves the failure to the next turn,
        // where it reads as a model problem instead of a missing connection.
        if !row.has_key {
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

impl Default for ConnectOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl Overlay for ConnectOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Connect
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.key = None;
        self.delete_armed = None;
        self.info = None;
        self.note = None;
    }

    fn on_open(&mut self, app: &mut App) {
        self.reload(app);
    }

    fn on_provider_test(&mut self, result: &ProviderTestResult) {
        // Found by preset, not by position: `reload` re-sorts the list, so the
        // index recorded when the thread started may name another provider by
        // the time the answer lands.
        let Some(row) = self.rows.iter_mut().find(|row| row.name == result.provider) else {
            return;
        };
        row.testing = false;
        row.last = Some((result.success, result.message.clone()));
        if result.success {
            row.model_count = result.model_count;
        }
    }

    fn on_models_loaded(&mut self, result: &ModelsLoaded) {
        // A live list is a better model count than a probe's snapshot, and this
        // screen already reports how many a provider advertises.
        if result.error.is_none()
            && let Some(row) = self.rows.iter_mut().find(|row| row.name == result.provider)
        {
            row.model_count = result.models.len();
        }
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }

        // The info popup owns the keyboard while it is up: Esc/i/q dismiss
        // only the popup, arrows scroll it, and no other key reaches the
        // table behind it (Enter must not save a provider from under a
        // popup that is supposedly just showing details).
        if self.info.is_some() {
            match key.code {
                KeyCode::Esc | KeyCode::Char('i' | 'q') => {
                    self.info = None;
                    self.info_scroll = 0;
                }
                KeyCode::Up | KeyCode::Char('K') => {
                    self.info_scroll = self.info_scroll.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('J') => {
                    self.info_scroll = self.info_scroll.saturating_add(1);
                }
                KeyCode::PageUp => {
                    self.info_scroll = self.info_scroll.saturating_sub(5);
                }
                KeyCode::PageDown => {
                    self.info_scroll = self.info_scroll.saturating_add(5);
                }
                _ => {}
            }
            return OverlayAction::None;
        }
        if let Some(mut form) = self.key.take() {
            match form.handle_key(key) {
                KeyInput::Edit => self.key = Some(form),
                KeyInput::Cancelled => self.note = None,
                KeyInput::Empty => {
                    self.fail("empty key — nothing stored");
                    self.key = Some(form);
                }
                KeyInput::Failed(error) => {
                    self.fail(error);
                    self.key = Some(form);
                }
                KeyInput::Stored => {
                    let provider = form.provider().to_string();
                    let display = form.display().to_string();
                    self.reload(app);
                    // Warm the model browser for the provider that just got a
                    // key. `/models` may not be open, and waiting until it is
                    // would bring back the "restart to see its models" delay.
                    app.invalidate_models(&provider);
                    app.request_provider_models(&provider, true);
                    self.ok(format!(
                        "key stored for {display} — press enter to use it, t to test it"
                    ));
                }
            }
            return OverlayAction::None;
        }

        // Arming a delete survives exactly one keypress: the second `x` is the
        // confirmation, anything else withdraws the question.
        if key.code != KeyCode::Char('x') {
            self.delete_armed = None;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return OverlayAction::Close,
            KeyCode::Up | KeyCode::Char('K') => self.move_by(-1),
            KeyCode::Down | KeyCode::Char('J') => self.move_by(1),
            KeyCode::Home => {
                self.selected = self.rows.first().map(|row| row.name);
                self.sync_table();
            }
            KeyCode::End => {
                self.selected = self.rows.last().map(|row| row.name);
                self.sync_table();
            }
            KeyCode::Enter => self.save_active(app),
            KeyCode::Char('k') => self.begin_key(),
            KeyCode::Char('x') => self.delete_key(app),
            KeyCode::Char('t') => self.start_test(app),
            KeyCode::Char('d') => self.disconnect(app),
            KeyCode::Char('i') => {
                self.info = self.row().map(|row| row.name);
                self.info_scroll = 0;
            }
            KeyCode::Char('r') => {
                self.reload(app);
                self.ok("reloaded from the config and the credential store");
            }
            _ => {}
        }
        OverlayAction::None
    }

    /// A pasted key is the normal way to enter one.
    ///
    /// Whitespace is dropped: a clipboard paste usually carries a trailing
    /// newline or a space, and a key with a newline in it is a 401 that looks
    /// like a bad key.
    fn handle_paste(&mut self, text: &str) -> bool {
        let Some(form) = self.key.as_mut() else {
            return false;
        };
        form.paste(text);
        true
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible {
            return;
        }
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        let t = tokens();

        // Four bands, and the bottom two exist even when empty: a status line
        // that appears and disappears moves everything above it, including the
        // row the cursor is on.
        let chunks = Layout::default()
            .direction(ratatui::layout::Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(4),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .split(area);

        frame.render_widget(
            Paragraph::new(self.header())
                .block(Block::default().borders(Borders::ALL).title(" Connect ")),
            chunks[0],
        );

        let mut rows: Vec<Row> = Vec::new();
        for row in &self.rows {
            let (status, color) = row.status();
            let selected = self.selected == Some(row.name);
            // Selection is carried by ink and weight, never a fill: the old
            // selected_bg painted a bright orange band across the whole row.
            // `selected_fg` is near-black on Dark and would vanish without that
            // fill, so it is deliberately not used; the `★` marker and BOLD
            // still name the selection when NO_COLOR strips every token.
            let style = if selected {
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            // With no fill the status dot stays legible, so it keeps its
            // semantic colour (ready/failed/testing) on every row.
            let status_style = Style::default().fg(color);
            rows.push(
                Row::new(vec![
                    Cell::from(format!("{} {}", row.marker(), row.display)),
                    Cell::from(Span::styled(status, status_style)),
                    Cell::from(ellipsize(&row.key_source, 21)),
                    Cell::from(row.test_detail()),
                ])
                .style(style),
            );
        }

        let header = Row::new(vec![
            Cell::from("provider"),
            Cell::from("status"),
            Cell::from("key"),
            Cell::from("last test"),
        ])
        .style(Style::default().fg(t.muted).add_modifier(Modifier::BOLD));

        // The provider column is the widest thing on the row, and the last test
        // gets what is left: no column is cut mid-word by a fixed width that was
        // measured on someone else's terminal.
        let table = Table::new(
            rows,
            [
                Constraint::Min(26),
                Constraint::Length(11),
                Constraint::Length(22),
                Constraint::Min(12),
            ],
        )
        .header(header)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" {} providers ", self.rows.len())),
        )
        // Ratatui layers this over the row style, so it must carry no fill
        // either — one bg here would repaint the whole orange band. The `›`
        // glyph names the cursor row even when NO_COLOR turns every token
        // Reset; BOLD survives colour stripping. The `★` in the name column
        // marks the *active* provider, which is not always the selected row.
        .row_highlight_style(Style::default().fg(t.accent).add_modifier(Modifier::BOLD))
        .highlight_symbol("› ");

        let mut state = self.table.clone();
        state.select(if self.rows.is_empty() {
            None
        } else {
            Some(self.index())
        });
        frame.render_stateful_widget(table, chunks[1], &mut state);

        frame.render_widget(Paragraph::new(self.status(chunks[2].width)), chunks[2]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                ellipsize(self.hints(), chunks[3].width as usize),
                Style::default().fg(t.muted),
            ))),
            chunks[3],
        );

        // The caret belongs inside the field being typed into, not on the prompt
        // line behind the overlay.
        if let Some(position) = self.key_caret(chunks[2]) {
            frame.set_cursor_position(position);
        }

        if let Some(name) = self.info
            && let Some(row) = self.rows.iter().find(|row| row.name == name)
        {
            Self::render_info(frame, area, row, &mut self.info_scroll);
        }
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            (
                "/connect",
                "Provider connections — the key is the connection",
            ),
            (
                "enter",
                "Use the selected provider; with no key, ask for one",
            ),
            ("k", "Set or replace its API key (masked)"),
            ("x", "Delete the stored key (twice), then k sets a new one"),
            ("t", "Test with one real completion"),
            ("d", "Remove the active provider from the config (key kept)"),
            ("i", "Details, including where the key came from"),
            ("r", "Reload"),
        ]
    }
}

impl ConnectOverlay {
    fn render_info(frame: &mut Frame, area: Rect, row: &ProviderRow, info_scroll: &mut usize) {
        let t = tokens();
        let width = ((area.width as u32 * 2 / 3) as u16).clamp(52, area.width);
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

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn connected() -> ConnectOverlay {
        let mut overlay = ConnectOverlay::new();
        // `show` only; `on_open` reads the credential store, which no test
        // should touch.
        overlay.show();
        overlay
    }

    /// Two rows, built by hand: the active provider with a key, and one without.
    fn sample() -> ConnectOverlay {
        let mut overlay = connected();
        overlay.rows = vec![
            ProviderRow {
                name: "kilo",
                display: "Kilo Gateway",
                kind: Kind::Kilo,
                base_url: "https://ai-gateway.kilo.ai/api/v1".to_string(),
                probe_model: "anthropic/claude-sonnet-4.5".to_string(),
                has_key: true,
                key_source: "stored".to_string(),
                active: true,
                testing: false,
                last: Some((true, "120 ms · 42 models".to_string())),
                model_count: 42,
            },
            ProviderRow {
                name: "anthropic",
                display: "Anthropic (Claude)",
                kind: Kind::Anthropic,
                base_url: "https://api.anthropic.com".to_string(),
                probe_model: "claude-3-5-sonnet-20241022".to_string(),
                has_key: false,
                key_source: "—".to_string(),
                active: false,
                testing: false,
                last: None,
                model_count: 0,
            },
        ];
        overlay.selected = Some("kilo");
        overlay
    }

    fn frame_text(terminal: &Terminal<TestBackend>) -> String {
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_only_thing_to_edit_is_the_key() {
        let mut app = App::new("s", false);
        let mut overlay = sample();

        for key in ['e', 'b', 'm'] {
            overlay.handle_key(KeyEvent::from(KeyCode::Char(key)), &mut app);
            assert_eq!(overlay.mode(), Mode::Browse, "{key} opened an editor");
        }

        overlay.handle_key(KeyEvent::from(KeyCode::Char('k')), &mut app);
        assert_eq!(overlay.mode(), Mode::Key, "k starts the key prompt");
        overlay.handle_key(KeyEvent::from(KeyCode::Char('a')), &mut app);
        assert_eq!(
            overlay.key.as_ref().map(|form| form.masked()),
            Some("•".to_string()),
            "the key is collected, not the model"
        );

        overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
        assert_eq!(overlay.mode(), Mode::Browse);
        assert!(overlay.key.is_none(), "escaping forgets what was typed");
    }

    #[test]
    fn a_pasted_key_arrives_without_its_newline() {
        let mut app = App::new("s", false);
        let mut overlay = sample();

        // Nothing is being typed, so the paste belongs to nobody here.
        assert!(!overlay.handle_paste("sk-kilo-123\n"));

        overlay.handle_key(KeyEvent::from(KeyCode::Char('k')), &mut app);
        assert!(overlay.handle_paste("sk-kilo-123\n"));
        assert_eq!(
            overlay.key.as_ref().map(|form| form.masked()),
            Some("•".repeat(11)),
            "the paste arrives, and only as bullets"
        );
    }

    #[test]
    fn enter_without_a_key_asks_for_one_instead_of_failing_later() {
        let mut app = App::new("s", false);
        let mut overlay = sample();
        overlay.selected = Some("anthropic");

        overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);

        assert_eq!(
            overlay.mode(),
            Mode::Key,
            "a provider with no key asks for the key right there"
        );
        let (tone, text) = overlay.note.clone().expect("it says why the field opened");
        assert_eq!(tone, Tone::Info);
        assert!(text.contains("Anthropic"), "{text}");
    }

    #[test]
    fn the_caret_sits_in_the_key_field_and_nowhere_else() {
        let mut overlay = sample();
        let row = Rect::new(4, 20, 80, 1);

        assert_eq!(overlay.key_caret(row), None, "browsing has no caret");

        let mut form = KeyForm::new("anthropic", "Anthropic (Claude)");
        form.paste("sk-kilo-123");
        overlay.key = Some(form);
        let caret = overlay.key_caret(row).expect("typing has a caret");
        let prefix = overlay.key_field_prefix().chars().count() as u16;
        assert_eq!(caret.y, 20, "the caret is on the field's own row");
        assert_eq!(caret.x, 4 + prefix + 11);
    }

    #[test]
    fn a_long_key_never_pushes_the_caret_off_the_screen() {
        let mut overlay = sample();
        let mut form = KeyForm::new("anthropic", "Anthropic (Claude)");
        form.paste(&"k".repeat(400));
        overlay.key = Some(form);
        let row = Rect::new(0, 0, 40, 1);
        let caret = overlay.key_caret(row).expect("typing has a caret");
        assert_eq!(caret.x, 39, "clamped to the last column");
    }

    #[test]
    fn the_screen_shows_providers_and_never_a_model() {
        let app = App::new("t", false);
        let mut overlay = sample();
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                overlay.render(frame, area, &app);
            })
            .unwrap();

        let text = frame_text(&terminal);
        assert!(text.contains("Kilo Gateway"), "{text}");
        assert!(text.contains("Anthropic (Claude)"), "{text}");
        assert!(text.contains("providers"), "{text}");
        assert!(
            !text.contains("claude-"),
            "no model id belongs on this screen:\n{text}"
        );
        // The header row of the table is the column contract.
        let header = text
            .lines()
            .find(|line| line.contains("last test"))
            .expect("the table header is drawn");
        assert!(!header.contains("model"), "no model column:\n{header}");
    }

    #[test]
    fn a_note_does_not_push_the_layout_around() {
        let app = App::new("t", false);
        let mut quiet = sample();
        let mut loud = sample();
        loud.note = Some((Tone::Good, "key stored for Anthropic (Claude)".to_string()));

        let frame = |overlay: &mut ConnectOverlay| {
            let backend = TestBackend::new(100, 24);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal
                .draw(|f| {
                    let area = f.area();
                    overlay.render(f, area, &app);
                })
                .unwrap();
            frame_text(&terminal)
        };

        let quiet_rows = lines_of(&frame(&mut quiet));
        let loud_rows = lines_of(&frame(&mut loud));
        assert_eq!(
            quiet_rows.len(),
            loud_rows.len(),
            "the same number of rows either way"
        );
        // The table and its header sit on the same lines in both frames.
        let quiet_table = quiet_rows
            .iter()
            .position(|line| line.contains("providers"));
        let loud_table = loud_rows.iter().position(|line| line.contains("providers"));
        assert_eq!(quiet_table, loud_table);
        assert!(loud_rows.iter().any(|line| line.contains("key stored")));
        assert!(
            loud_rows.iter().any(|line| line.contains("esc close")),
            "the hints stay visible beside a note:\n{}",
            loud_rows.join("\n")
        );
    }

    fn lines_of(text: &str) -> Vec<String> {
        text.lines().map(str::to_string).collect()
    }

    fn cell_style(
        buffer: &ratatui::buffer::Buffer,
        symbol: &str,
    ) -> Option<(Color, Color, Modifier)> {
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                if buffer[(x, y)].symbol() == symbol {
                    let cell = &buffer[(x, y)];
                    return Some((cell.fg, cell.bg, cell.modifier));
                }
            }
        }
        None
    }

    #[test]
    fn status_labels_stay_literal_and_use_semantic_roles() {
        let t = tokens();
        let mut overlay = sample();

        // The labels are a contract; only the role behind them is themed.
        assert_eq!(overlay.rows[0].status(), ("● ready", t.success));
        assert_eq!(overlay.rows[1].status(), ("○ no key", t.warning));

        overlay.rows[1].testing = true;
        assert_eq!(overlay.rows[1].status(), ("◐ testing", t.muted));
        overlay.rows[1].testing = false;
        overlay.rows[1].last = Some((false, "boom".to_string()));
        assert_eq!(overlay.rows[1].status(), ("✗ failed", t.error));
        overlay.rows[1].last = None;
        overlay.rows[1].has_key = true;
        assert_eq!(overlay.rows[1].status(), ("● key set", t.success));
        overlay.rows[1].active = true;
        assert_eq!(overlay.rows[1].status(), ("● active", t.success));
    }

    #[test]
    fn tone_markers_keep_their_meaning_and_use_semantic_roles() {
        let t = tokens();
        assert_eq!(Tone::Info.marker(), "›");
        assert_eq!(Tone::Good.marker(), "✓");
        assert_eq!(Tone::Bad.marker(), "✗");
        assert_eq!(Tone::Info.color(), t.muted);
        assert_eq!(Tone::Good.color(), t.success);
        assert_eq!(Tone::Bad.color(), t.error);
    }

    #[test]
    fn key_field_prefix_is_the_focused_accent_marker() {
        let t = tokens();
        let mut overlay = sample();
        let (name, display) = overlay
            .row()
            .map(|row| (row.name, row.display))
            .expect("a selected provider");
        overlay.key = Some(KeyForm::new(name, display));

        let line = overlay.status(80);
        assert_eq!(line.spans[0].content, overlay.key_field_prefix());
        assert_eq!(line.spans[0].style.fg, Some(t.accent));
        assert_eq!(line.spans[1].content, "paste the key");
        assert_eq!(line.spans[1].style.fg, Some(t.muted));

        overlay
            .key
            .as_mut()
            .expect("the field is open")
            .paste("secret");
        let line = overlay.status(80);
        assert_eq!(line.spans[1].style.fg, Some(t.text)); // masked secret
        assert_eq!(line.spans[2].style.fg, Some(t.muted)); // char count
    }

    #[test]
    fn selected_row_is_ink_only_with_no_orange_fill() {
        let t = tokens();
        let app = App::new("t", false);
        let mut overlay = sample();
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        // No cell anywhere may carry the bright selection fill. `Color::Reset`
        // is ratatui's "no background" for a buffer cell.
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                assert_ne!(
                    buffer[(x, y)].bg,
                    t.selected_bg,
                    "a row still has the orange band"
                );
            }
        }
        // `›` is the dedicated highlight-symbol column: it tracks the cursor
        // row even when selection moves off the active (`★`) provider, so it is
        // the glyph cue that survives NO_COLOR.
        assert!(
            cell_style(buffer, "›").is_some(),
            "no selection glyph rendered"
        );
        // `★` renders only on the active provider; its cell carries accent ink
        // and weight with no fill.
        let (fg, bg, modifier) = cell_style(buffer, "★").expect("the active provider's marker");
        assert_eq!(
            bg, t.surface,
            "selection is ink on the panel surface, not a fill"
        );
        assert_eq!(fg, t.accent, "selection uses accent ink");
        assert_ne!(fg, t.selected_fg, "near-black ink would vanish");
        assert!(modifier.contains(Modifier::BOLD), "BOLD survives NO_COLOR");
    }

    /// D16: the info popup dismisses only on Esc/i/q; arrows scroll it and
    /// no key acts on the table behind it.
    #[test]
    fn the_info_popup_dismisses_only_on_esc_i_q_and_arrows_scroll() {
        let mut app = App::new("t", false);
        let mut overlay = sample();
        overlay.info = Some("kilo");
        let selected_before = overlay.selected;
        let action = overlay.handle_key(KeyEvent::from(KeyCode::Down), &mut app);
        assert!(matches!(action, OverlayAction::None));
        assert!(
            overlay.info.is_some(),
            "an arrow scrolls, it does not dismiss"
        );
        assert_eq!(overlay.info_scroll, 1);
        assert_eq!(overlay.selected, selected_before, "the table does not move");
        overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
        assert!(overlay.info.is_some(), "enter does not dismiss or act");
        overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
        assert!(overlay.info.is_none(), "esc dismisses only the popup");
        assert!(overlay.visible, "the connect screen itself stays open");
    }

    #[test]
    fn info_keeps_the_key_source_and_credential_store_wording_literal() {
        let app = App::new("t", false);
        let mut overlay = sample();
        overlay.info = Some("kilo");
        let backend = TestBackend::new(120, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &app))
            .unwrap();
        let text = frame_text(&terminal);
        assert!(text.contains("key           stored"), "{text}");
        assert!(
            text.contains("keys live in the credential store (keyring, then file),"),
            "{text}"
        );
        assert!(text.contains("never in config.toml"), "{text}");
        assert!(
            !text.contains("no key"),
            "a keyed provider is never called keyless: {text}"
        );
    }

    #[test]
    fn the_new_presets_have_distinct_rows_env_vars_and_billing() {
        for name in ["opencode-console", "opencode-go", "command-code", "mistral"] {
            assert!(
                ConnectOverlay::preset(name).is_some(),
                "{name} must be a /connect row"
            );
        }
        let console = ConnectOverlay::preset("opencode-console").unwrap();
        let go = ConnectOverlay::preset("opencode-go").unwrap();
        assert_ne!(console.display_name, go.display_name);
        assert!(console.display_name.contains("pay as you go"));
        assert!(go.display_name.contains("included usage"));
        // Both OpenCode lanes share one key; the other two name their own.
        assert_eq!(
            ConnectOverlay::env_label("opencode-console"),
            "OPENCODE_API_KEY"
        );
        assert_eq!(ConnectOverlay::env_label("opencode-go"), "OPENCODE_API_KEY");
        assert_eq!(ConnectOverlay::env_label("mistral"), "MISTRAL_API_KEY");
        let command_code = ConnectOverlay::env_label("command-code");
        assert!(command_code.contains("CMD_API_KEY"), "{command_code}");
        assert!(
            command_code.contains("COMMAND_CODE_API_KEY"),
            "{command_code}"
        );
        // Included allowance is not a per-token price; the rest are payg.
        assert_eq!(
            ConnectOverlay::billing_label("opencode-go"),
            Some("included usage")
        );
        for name in ["opencode-console", "command-code", "mistral"] {
            assert_eq!(ConnectOverlay::billing_label(name), Some("payg"), "{name}");
        }
        assert_eq!(ConnectOverlay::billing_label("custom"), None);
    }

    #[test]
    fn info_shows_the_billing_lane_for_the_included_usage_preset() {
        let app = App::new("t", false);
        let mut overlay = sample();
        overlay.rows[0].name = "opencode-go";
        overlay.rows[0].display = "OpenCode Go (included usage)";
        overlay.info = Some("opencode-go");
        let backend = TestBackend::new(120, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &app))
            .unwrap();
        let text = frame_text(&terminal);
        assert!(text.contains("billing       included usage"), "{text}");
        assert!(text.contains("OPENCODE_API_KEY"), "{text}");
    }
}
