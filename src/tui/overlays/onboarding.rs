//! First run: a page, not a card.
//!
//! Five stages — trust, proof, model, code, agents — and a set page that hands
//! the session back. Each stage is a full screen: no border, no box, no card
//! inside a card. The terminal edge is the frame, one column of text is the
//! measure, and a single hairline at the top fills as the tour advances. What
//! changes between pages is the body; the eyebrow, the action and the footer
//! stay on the same rows, so eight screens read as one document.
//!
//! The order is the argument. The demo runs before any key is asked for,
//! because the vault and the graph work without a model: a person should see
//! the thing they cannot get elsewhere before being asked to configure
//! anything. The key stage is a ladder of things that are already true — a
//! variable in this shell, a stored key, a paste — and pasting is one line
//! among five rather than a gate.
//!
//! Every stage can be skipped: `s` skips this one, `esc` leaves the rest. What
//! was finished and what was skipped is written once, on the way out, to
//! `[onboarding]`; `ui.onboarded` is mirrored for one release. Merely drawing a
//! page marks nothing, so a crash before the exit brings the tour back.
//! `/onboarding` replays the same pages against today's state and writes
//! nothing.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

use crate::connect::{
    ProviderInfo, get_provider_key, known_providers, probe_provider, stored_provider_keys,
};
use crate::context::{AppContext, OnboardingRecord};
use crate::tui::app::{App, ProviderTestResult};
use crate::tui::overlays::provider_key::{KeyForm, KeyInput};
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

/// The version written when the tour is dismissed. Bump only for a migration,
/// never to auto-show a new tour: `/onboarding` is the opt-in.
pub(crate) const ONBOARDING_VERSION: u32 = 2;

/// The measure the body is set in, in columns, and the share of the terminal
/// the column takes on a narrower screen.
const MEASURE: u16 = 72;

/// Baselines, as a percentage of the terminal height.
///
/// Percentages rather than rows: the same proportions hold on a 28-row terminal
/// and a 50-row one, so the page keeps its rhythm instead of pinning itself to
/// the top.
const EYEBROW_ROW: u32 = 11;
const HEADLINE_ROW: u32 = 21;
const BODY_ROW: u32 = 32;
const BLOCK_ROW: u32 = 45;
const CAPTION_ROW: u32 = 79;
const ACTION_ROW: u32 = 89;

/// The tallest page the grid stretches to, in rows.
///
/// Percentages of the whole terminal held the rhythm on 24 and 28 rows, but on
/// a 50-row window they scattered one page over the screen: the body and the
/// caption sat eleven rows apart. Past this height the page is a band centred
/// in the window instead, so a tall terminal gets margins rather than gaps.
const PAGE_ROWS: u16 = 30;

/// The one list of stages, in order. `Order` is what the hairline and the skip
/// sweep count, so a sub-page (`Answer`, `Key`) cannot make the bar jump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Trust,
    Prove,
    Answer,
    Model,
    Key,
    Code,
    Agents,
    Set,
}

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

/// One row of the model ladder: the first line that is true is the one that is
/// selected, and choosing it copies nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LadderRow {
    /// A key already in this shell's environment.
    Env {
        provider: &'static str,
        variable: String,
    },
    /// A key already in the credential store.
    Stored { provider: &'static str },
    /// A provider from the standard catalogue. Keyless local presets activate
    /// straight away; the rest open the key page with this preset selected.
    Preset { provider: &'static str },
    /// Ask for a key, on the key page.
    Paste,
    /// Nothing at all, and the tour carries on.
    Skip,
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

/// What the key page is doing, if anything.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Probe {
    Idle,
    Testing,
    Ready { detail: String },
    Failed { detail: String },
}

/// One host on the agents page.
#[derive(Debug, Clone)]
struct HostRow {
    name: &'static str,
    display: &'static str,
    registered: bool,
    ticked: bool,
}

/// What the code page reports, read once when the page opens rather than every
/// frame: `kg status` is a vault read, and a draw must not be a query.
#[derive(Debug, Clone, Default)]
struct CodeFacts {
    vault: bool,
    indexed: bool,
    files: u64,
    symbols: u64,
}

/// The tour.
#[derive(Debug)]
pub struct OnboardingOverlay {
    visible: bool,
    stage: Stage,
    /// The model ladder, rebuilt when the page opens.
    ladder: Vec<LadderRow>,
    selected: usize,
    /// `/` on the model page starts a search; the query filters the ladder.
    query: String,
    searching: bool,
    /// The provider the paste row is currently pointed at, moved with `←→`.
    paste: usize,
    /// The field, when the key page is asking.
    key: Option<KeyForm>,
    key_provider: Option<&'static str>,
    probe: Probe,
    /// A probe that succeeded, waiting for the next tick to be written into
    /// `[provider]`. `on_provider_test` has no `App`, and the write needs one.
    pending_activate: Option<&'static str>,
    /// The demo answer: the question the story answers, and one label/value
    /// pair a row, built from the story itself rather than its printed text.
    answer: Option<(String, Vec<(String, String)>)>,
    demo_error: Option<String>,
    code: CodeFacts,
    hosts: Vec<HostRow>,
    /// Which host row `space` acts on.
    host_cursor: usize,
    host_note: Option<String>,
    show_rules: bool,
    /// A line under the block, for a refusal or a result.
    note: Option<(bool, String)>,
    completed: Vec<String>,
    skipped: Vec<String>,
    /// First-run tours record their dismissal; `/onboarding` is a view.
    record_on_close: bool,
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

impl Overlay for OnboardingOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Onboarding
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.stage = Stage::Trust;
        // No store read here. `show` runs before `on_open` and is called from
        // paths that only want a visible overlay (the reachability test walks
        // every kind), so touching the credential store in it would put a
        // keyring read — and whatever HOME it resolves — in the middle of other
        // work. `on_open` reads the ladder; the page falls back to paste/skip if
        // it is drawn first.
        self.ladder.clear();
        self.selected = 0;
        self.query.clear();
        self.searching = false;
        self.key = None;
        self.key_provider = None;
        self.probe = Probe::Idle;
        self.pending_activate = None;
        self.answer = None;
        self.demo_error = None;
        self.hosts.clear();
        self.host_cursor = 0;
        self.host_note = None;
        self.show_rules = false;
        self.note = None;
        self.completed.clear();
        self.skipped.clear();
    }

    fn on_open(&mut self, app: &mut App) {
        self.rebuild_ladder();
        if let Some(ctx) = app.ctx.as_ref() {
            self.rebuild_hosts(ctx);
            self.refresh_code(ctx);
        }
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn on_provider_test(&mut self, result: &ProviderTestResult) {
        // Found by preset name, not by position: the tour asks about exactly
        // one provider at a time.
        if self.stage != Stage::Key || self.key_provider != Some(result.provider.as_str()) {
            return;
        }
        self.probe = if result.success {
            Probe::Ready {
                detail: result.message.clone(),
            }
        } else {
            Probe::Failed {
                detail: result.message.clone(),
            }
        };
        if result.success {
            self.pending_activate = known_providers()
                .into_iter()
                .find(|info| info.name == result.provider)
                .map(|info| info.name);
            return;
        }
        // A rejected key comes back to the line it was typed on: the field
        // reopens empty, so a typo is fixed in place instead of sending the
        // person back to the ladder to start over.
        if let Some(preset) = known_providers()
            .into_iter()
            .find(|info| info.name == result.provider)
        {
            self.key = Some(KeyForm::new(preset.name, preset.display_name));
            self.key_provider = Some(preset.name);
        }
    }

    fn on_tick(&mut self, app: &mut App) {
        let Some(name) = self.pending_activate.take() else {
            return;
        };
        if let Some(preset) = known_providers().into_iter().find(|info| info.name == name)
            && let Err(error) = Self::activate(app, &preset)
        {
            self.note = Some((true, error));
        }
    }

    fn handle_paste(&mut self, text: &str) -> bool {
        if let Some(form) = self.key.as_mut() {
            form.paste(text);
            return true;
        }
        false
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }

        // The field owns the keyboard while it is open: a key is text, and Esc
        // there means "back to the ladder", not "leave the tour".
        if let Some(mut form) = self.key.take() {
            match form.handle_key(key) {
                KeyInput::Edit => self.key = Some(form),
                KeyInput::Cancelled => {
                    self.stage = Stage::Model;
                    self.key_provider = None;
                    self.probe = Probe::Idle;
                    self.note = None;
                }
                KeyInput::Empty => {
                    self.note = Some((true, "empty key — nothing stored".to_string()));
                    self.key = Some(form);
                }
                KeyInput::Failed(error) => {
                    self.note = Some((true, error));
                    self.key = Some(form);
                }
                KeyInput::Stored => self.start_probe(app),
            }
            return OverlayAction::None;
        }

        // Search owns the keyboard while it is open: every letter belongs to
        // the query, including the ones that are movement keys elsewhere.
        if self.stage == Stage::Model && self.searching {
            match key.code {
                KeyCode::Esc => {
                    self.searching = false;
                    self.query.clear();
                }
                KeyCode::Backspace => {
                    self.query.pop();
                    if self.query.is_empty() {
                        self.searching = false;
                    }
                    self.selected = self.visible_indices().first().copied().unwrap_or(0);
                }
                KeyCode::Up | KeyCode::Char('k') => self.move_ladder(-1),
                KeyCode::Down | KeyCode::Char('j') => self.move_ladder(1),
                KeyCode::Enter => {
                    self.searching = false;
                    return self.take_ladder_row(app);
                }
                KeyCode::Char(ch)
                    if !key
                        .modifiers
                        .contains(crossterm::event::KeyModifiers::CONTROL) =>
                {
                    self.query.push(ch);
                    self.selected = self.visible_indices().first().copied().unwrap_or(0);
                }
                _ => {}
            }
            return OverlayAction::None;
        }

        match key.code {
            KeyCode::Esc => return self.skip_rest(app),
            KeyCode::Char('s') if self.stage != Stage::Key => return self.skip_current(app),
            // `b` walks one page back, on every page that has one. It is never
            // a rewrite: a stop already reached stays reached, so walking back
            // to look at something costs nothing.
            KeyCode::Char('b') if !matches!(self.stage, Stage::Trust | Stage::Key) => {
                if let Some(previous) = self.stage.previous() {
                    self.stage = previous;
                    self.note = None;
                    if previous == Stage::Code
                        && let Some(ctx) = app.ctx.as_ref()
                    {
                        self.refresh_code(ctx);
                    }
                }
                return OverlayAction::None;
            }
            _ => {}
        }

        match self.stage {
            Stage::Trust => match key.code {
                KeyCode::Enter => {
                    self.record("trust");
                    self.stage = Stage::Prove;
                }
                KeyCode::Char('e') => self.show_rules = !self.show_rules,
                _ => {}
            },
            Stage::Prove => match key.code {
                KeyCode::Enter => match self.run_demo(app) {
                    Ok(()) => self.stage = Stage::Answer,
                    Err(error) => self.demo_error = Some(error),
                },
                KeyCode::Tab => {
                    // The prompt is where an example is edited before it runs;
                    // Tab moves the line there instead of running it.
                    app.input = "mn demo".to_string();
                    app.cursor = app.input.chars().count();
                    self.record("prove");
                    return self.close(app);
                }
                _ => {}
            },
            Stage::Answer => {
                if key.code == KeyCode::Enter {
                    self.record("prove");
                    self.stage = Stage::Model;
                }
            }
            Stage::Model => match key.code {
                KeyCode::Char('/') => {
                    self.searching = true;
                    self.query.clear();
                    self.selected = self.visible_indices().first().copied().unwrap_or(0);
                }
                KeyCode::Up | KeyCode::Char('k') => self.move_ladder(-1),
                KeyCode::Down | KeyCode::Char('j') => self.move_ladder(1),
                KeyCode::Left | KeyCode::Right => {
                    let delta = if key.code == KeyCode::Left { -1 } else { 1 };
                    if self.ladder.get(self.selected) == Some(&LadderRow::Paste) {
                        self.cycle_paste_provider(delta);
                    }
                }
                KeyCode::Enter => return self.take_ladder_row(app),
                _ => {}
            },
            Stage::Key => {
                if key.code == KeyCode::Enter && self.probe != Probe::Idle {
                    // Ready is the only way forward; a failure keeps the field
                    // and the reason on screen.
                    if matches!(self.probe, Probe::Ready { .. }) {
                        self.record("model");
                        self.stage = Stage::Code;
                        if let Some(ctx) = app.ctx.as_ref() {
                            self.refresh_code(ctx);
                        }
                    }
                }
            }
            Stage::Code => {
                if key.code == KeyCode::Enter {
                    self.record("code");
                    self.stage = Stage::Agents;
                }
            }
            Stage::Agents => match key.code {
                KeyCode::Char(' ') => {
                    if let Some(index) = self.selected_host() {
                        self.hosts[index].ticked = !self.hosts[index].ticked;
                    }
                }
                KeyCode::Up => self.move_host(-1),
                KeyCode::Down => self.move_host(1),
                KeyCode::Enter => {
                    self.register_hosts(app);
                    self.record("agents");
                    self.stage = Stage::Set;
                }
                _ => {}
            },
            Stage::Set => match key.code {
                KeyCode::Enter => return self.close(app),
                KeyCode::Char('?') => return OverlayAction::Push(OverlayKind::Help),
                _ => {}
            },
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        if !self.visible {
            return;
        }
        let t = tokens();
        // The whole frame, every frame: this is a page, not a panel over one, so
        // nothing of the session behind it may show through a gap.
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        // Below the page floor the tour says so instead of drawing nothing:
        // a blank screen with a live keyboard reads as a hang, and esc still
        // exits the tour from here.
        if area.width < 40 || area.height < 14 {
            let note = "resize to at least 40×14 for the tour";
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    crate::output::ellipsize(note, area.width as usize),
                    Style::default().fg(t.muted),
                ))),
                area,
            );
            return;
        }

        // The column, never wider than 72 and never touching the edge: at 80
        // columns the old 72% measure was 57, so every authored line of body
        // wrapped and left its last word alone on a row. A short measure is a
        // typographic choice on a wide screen, not on a narrow one.
        let measure = (area.width.saturating_sub(8) as u32)
            .min(MEASURE as u32)
            .max(24) as u16;
        let measure = measure.min(area.width);
        let x = area.x + area.width.saturating_sub(measure) / 2;

        // The page band: the whole terminal up to `PAGE_ROWS`, centred past it.
        let page_h = area.height.min(PAGE_ROWS);
        let page_top = area.y + area.height.saturating_sub(page_h) / 2;
        let at = |percent: u32| -> u16 {
            let row = page_top + (page_h as u32 * percent / 100) as u16;
            row.min(page_top + page_h.saturating_sub(1))
        };

        // The hairline: one rule, five stations, and the station this page
        // belongs to is the only one in the accent. Behind it the rule is
        // quiet; ahead of it, dashed. A tick at every boundary means the count
        // can be read off the line without finding the number on the right.
        // The brand sits on the same row as the rule: one line of UI, no extra
        // vertical space. Dashed stations read as short marks instead of the
        // full-height bars a solid `│` draws on a terminal.
        let brand = "▌ memnoth ";
        let brand_width = brand.chars().count();
        let width = (area.width as usize).saturating_sub(brand_width);
        let stops = 5usize;
        let segment = width / stops;
        let current = self.stage.order().min(stops - 1);
        let mut rule: Vec<Span> = Vec::with_capacity(stops + 1);
        rule.push(Span::styled("▌ ", Style::default().fg(t.accent)));
        rule.push(Span::styled(
            "memnoth ",
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        ));
        for index in 0..stops {
            let from = index * segment;
            let to = if index + 1 == stops {
                width
            } else {
                (index + 1) * segment
            };
            let mut cells = to.saturating_sub(from);
            if index > 0 {
                rule.push(Span::styled("┆", Style::default().fg(t.border)));
                cells = cells.saturating_sub(1);
            }
            let (glyph, style) = if index == current {
                ("━", Style::default().fg(t.accent))
            } else if index < current {
                ("━", Style::default().fg(t.muted))
            } else {
                ("─", Style::default().fg(t.border))
            };
            rule.push(Span::styled(glyph.repeat(cells), style));
        }
        frame.render_widget(
            Paragraph::new(Line::from(rule)),
            Rect::new(area.x, area.y, area.width, 1),
        );

        let page = self.page(app);

        // Eyebrow, and the one number on the screen, at the far right. The
        // label is set solid and bold: inserted spaces made eight letters read
        // as eight words, and a single block glyph gives the line an anchor
        // the eye finds before it reads. The number carries the accent; the
        // total stays quiet beside it.
        let eyebrow = at(EYEBROW_ROW);
        if eyebrow > area.y {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("▌ ", Style::default().fg(t.accent)),
                    Span::styled(
                        page.eyebrow,
                        Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                    ),
                ])),
                Rect::new(x, eyebrow, measure, 1),
            );
            let counter = self.counter();
            if let Some((here, total)) = counter.split_once(' ') {
                frame.render_widget(
                    Paragraph::new(Line::from(vec![
                        Span::styled(
                            here.to_string(),
                            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(format!(" {total}"), Style::default().fg(t.muted)),
                    ]))
                    .alignment(Alignment::Right),
                    Rect::new(x, eyebrow, measure, 1),
                );
            }
        }

        // Headline: one sentence, the only bold text besides the selection.
        let headline = at(HEADLINE_ROW);
        if headline > area.y {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    page.headline,
                    Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                )))
                .wrap(Wrap { trim: true }),
                Rect::new(x, headline, measure, 1),
            );
        }

        // Body: why, in at most three lines that fit the measure.
        let body_top = at(BODY_ROW);
        // The block follows the body instead of trusting a baseline: on a
        // narrow page the body wraps, and a fixed row would print the two over
        // each other.
        let body_rows = wrapped_rows(&page.body, measure as usize) as u16;
        let block_top = at(BLOCK_ROW).max(body_top + body_rows + 1);
        if body_top > area.y && block_top > body_top {
            let lines: Vec<Line> = page
                .body
                .into_iter()
                .map(|line| Line::from(Span::styled(line, Style::default().fg(t.muted))))
                .collect();
            frame.render_widget(
                Paragraph::new(lines).wrap(Wrap { trim: false }),
                Rect::new(x, body_top, measure, block_top - body_top),
            );
        }

        // The block: what this page actually shows.
        if block_top > area.y {
            let room = at(CAPTION_ROW).saturating_sub(block_top).max(1);
            frame.render_widget(
                Paragraph::new(page.block),
                Rect::new(x, block_top, measure, room),
            );
        }

        if let Some(field_row) = self.key_row(block_top, x, measure) {
            // A ruled field, not a box: the line under the mask is the caret's
            // home and the only accent on this page.
            frame.set_cursor_position(field_row);
        }

        // Caption and note share the row above the action, so a line arriving
        // never moves the page.
        let caption_top = at(CAPTION_ROW);
        let caption_lines: Vec<Line> = page
            .caption
            .into_iter()
            .map(|line| Line::from(Span::styled(line, Style::default().fg(t.muted))))
            .collect();
        if !caption_lines.is_empty() {
            let room = at(ACTION_ROW).saturating_sub(caption_top).max(1);
            frame.render_widget(
                Paragraph::new(caption_lines).wrap(Wrap { trim: false }),
                Rect::new(x, caption_top, measure, room),
            );
        }

        // The action, always the same row and always one line.
        let action = at(ACTION_ROW);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                page.action,
                Style::default().fg(t.text),
            ))),
            Rect::new(x, action, measure, 1),
        );

        // Keys live in one place: the modifiers on the left, the way out pinned
        // to the far right of the measure. On a narrow page the right half
        // keeps only its last clause — the way out — rather than colliding
        // with the left: a footer that overlaps itself is unreadable at the
        // one size where the keys matter most.
        let footer = page_top + page_h.saturating_sub(1);
        if footer > action {
            let right =
                if page.left.chars().count() + page.right.chars().count() + 2 > measure as usize {
                    page.right
                        .rsplit(" · ")
                        .next()
                        .unwrap_or(page.right.as_str())
                } else {
                    page.right.as_str()
                };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    page.left,
                    Style::default().fg(t.muted),
                ))),
                Rect::new(x, footer, measure, 1),
            );
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    right,
                    Style::default().fg(t.muted),
                )))
                .alignment(Alignment::Right),
                Rect::new(x, footer, measure, 1),
            );
        }
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("enter", "continue, or act on the selected line"),
            ("/", "search the provider list on the model page"),
            ("↑↓", "move through the provider list"),
            ("b", "the previous page"),
            ("s", "skip this stage"),
            ("esc", "leave the tour; nothing is written except the skip"),
            ("?", "every key this session answers"),
        ]
    }
}

/// One page's text, before it is placed on the grid.
struct Page {
    eyebrow: &'static str,
    headline: String,
    body: Vec<String>,
    block: Vec<Line<'static>>,
    caption: Vec<String>,
    action: String,
    left: String,
    right: String,
}

impl OnboardingOverlay {
    /// The page number, right-aligned on the eyebrow row. `Set` has none: there
    /// is nowhere left to go.
    fn counter(&self) -> String {
        match self.stage {
            Stage::Set => String::new(),
            stage => format!("{} / 5", stage.order() + 1),
        }
    }

    /// The caret, if the field is open: after the last bullet, on the block row.
    fn key_row(&self, block_top: u16, x: u16, measure: u16) -> Option<ratatui::layout::Position> {
        let form = self.key.as_ref()?;
        Some(form.caret(Rect::new(x, block_top, measure, 1), 0))
    }

    fn selected_host(&self) -> Option<usize> {
        if self.hosts.is_empty() {
            None
        } else {
            Some(self.host_cursor.min(self.hosts.len() - 1))
        }
    }

    fn move_host(&mut self, delta: isize) {
        if self.hosts.is_empty() {
            return;
        }
        let count = self.hosts.len() as isize;
        self.host_cursor = ((self.host_cursor as isize + delta).rem_euclid(count)) as usize;
    }

    /// How many provider rows the ladder shows at once. The block is clipped
    /// to the space above the caption, so a short terminal reads fewer.
    const LADDER_WINDOW: usize = 7;

    fn page(&self, app: &App) -> Page {
        let t = tokens();
        let label = Style::default().fg(t.muted);
        let value = Style::default().fg(t.text);
        let root = app
            .ctx
            .as_ref()
            .map(|ctx| ctx.root.display().to_string())
            .unwrap_or_else(|| "this folder".to_string());

        let mut page = match self.stage {
            Stage::Trust => {
                let mut block = vec![Line::from(Span::styled(root.clone(), value))];
                let summary = self.place_summary(app);
                if !summary.is_empty() {
                    block.push(Line::from(Span::styled(summary, label)));
                }
                block.push(Line::from(""));
                for (word, text) in [
                    ("reads", "this folder · .git · your shell environment"),
                    ("writes", "the vault and config under your home directory"),
                    ("never", "another folder · another machine · a server"),
                ] {
                    block.push(Line::from(vec![
                        Span::styled(format!("{word:<10}"), label),
                        Span::styled(text.to_string(), label),
                    ]));
                }
                let mut caption = Vec::new();
                if self.show_rules {
                    caption = vec![
                        "reads outside this folder are denied; writes ask first".to_string(),
                        "sessions stay on disk; `mn doctor` shows what a run sends".to_string(),
                        "/permissions changes the denials, and nothing else".to_string(),
                    ];
                }
                Page {
                    eyebrow: "TRUST",
                    headline: "This folder, and nothing else.".to_string(),
                    body: vec![
                        "Mennoth remembers decisions across sessions. To do that it reads"
                            .to_string(),
                        "the code in front of you, and keeps what it learns in one store"
                            .to_string(),
                        "under your home directory.".to_string(),
                    ],
                    block,
                    caption,
                    action: "↵  continue".to_string(),
                    left: "e  the exact rules".to_string(),
                    right: "s skip page · esc exit tour".to_string(),
                }
            }
            Stage::Prove => Page {
                eyebrow: "PROVE IT",
                headline: "The proof costs nothing.".to_string(),
                body: vec![
                    "Two stores, and neither needs a model: what you believed and when".to_string(),
                    "it stopped being true, and what the code is now. The demo replays".to_string(),
                    "one decision through both.".to_string(),
                ],
                block: vec![
                    Line::from(Span::styled("mn demo", value)),
                    Line::from(""),
                    Line::from(Span::styled("  a cap of 3, true in March", label)),
                    Line::from(Span::styled(
                        "  replaced in June, with the reason recorded",
                        label,
                    )),
                    Line::from(Span::styled(
                        "  the commit that changed it, linked to both",
                        label,
                    )),
                ],
                caption: vec![
                    self.demo_error
                        .clone()
                        .unwrap_or_else(|| "no key · no network · about two seconds".to_string()),
                ],
                action: "↵  run it".to_string(),
                left: "tab  exits the tour".to_string(),
                right: "s skip page · esc exit tour".to_string(),
            },
            Stage::Answer => self.answer_page(),
            Stage::Model => Page {
                eyebrow: "YOUR MODEL",
                headline: "One key, and it stays yours.".to_string(),
                body: vec![
                    "A turn needs one provider. The first line that is true is already".to_string(),
                    "selected — press enter. Nothing is copied or sent; a pasted key goes"
                        .to_string(),
                    "to your OS keyring, never to config.".to_string(),
                ],
                block: self.ladder_lines(Self::LADDER_WINDOW),
                caption: vec![if self.searching || !self.query.is_empty() {
                    format!("/{}  · esc clears", self.query)
                } else {
                    "/  search providers · change any time with /connect".to_string()
                }],
                action: "↵  use the selected line".to_string(),
                left: "↑↓  move".to_string(),
                right: "s skip page · esc exit tour".to_string(),
            },
            Stage::Key => {
                let form = self.key.as_ref();
                let display = form
                    .map(|form| form.display().to_string())
                    .or_else(|| self.key_provider.map(str::to_string))
                    .unwrap_or_else(|| "this provider".to_string());
                let mut block = vec![
                    Line::from(Span::styled(
                        match form {
                            Some(form) if !form.is_empty() => {
                                format!("{}   {} chars", form.masked(), form.len())
                            }
                            _ => "paste the key".to_string(),
                        },
                        if form.is_some_and(|form| !form.is_empty()) {
                            value
                        } else {
                            label
                        },
                    )),
                    Line::from(Span::styled("─".repeat(46), Style::default().fg(t.accent))),
                    Line::from(""),
                ];
                let (mark, text, style) = match &self.probe {
                    Probe::Idle => ("", String::new(), label),
                    Probe::Testing => (
                        "◐",
                        "testing      one 10-token completion".to_string(),
                        label,
                    ),
                    Probe::Ready { detail } => ("✓", format!("ready     {detail}"), value),
                    Probe::Failed { detail } => (
                        "✗",
                        format!("rejected  {}", crate::output::ellipsize(detail, 60)),
                        Style::default().fg(t.error),
                    ),
                };
                if !text.is_empty() {
                    block.push(Line::from(vec![
                        Span::styled(format!("{mark} "), style),
                        Span::styled(text, style),
                    ]));
                }
                let mut caption = Vec::new();
                if let Some((_, note)) = &self.note {
                    caption.push(note.clone());
                } else {
                    caption.push(match self.probe {
                        Probe::Ready { .. } => {
                            "Stored in your OS keyring. Enter continues.".to_string()
                        }
                        Probe::Failed { .. } => {
                            "A rejected key comes back to this line, not to a failed turn."
                                .to_string()
                        }
                        _ => "A rejected key comes back to this line, not to a failed turn."
                            .to_string(),
                    });
                }
                Page {
                    eyebrow: "YOUR MODEL",
                    headline: format!("Paste the key for {display}."),
                    body: vec![
                        "It is masked here, kept in your OS keyring, and tested with one"
                            .to_string(),
                        "real 10-token completion before any turn uses it.".to_string(),
                    ],
                    block,
                    caption,
                    action: match self.probe {
                        Probe::Ready { .. } => "↵  continue".to_string(),
                        _ => "↵  store and test".to_string(),
                    },
                    // No `s` here: every letter belongs to the field, and a
                    // footer that promises a key the page cannot hear is a lie.
                    left: "←→  provider".to_string(),
                    right: "esc  back".to_string(),
                }
            }
            Stage::Code => Page {
                eyebrow: "YOUR CODE",
                headline: "Memory that has dates.".to_string(),
                body: vec![
                    "The vault keeps what was believed and when it stopped being true.".to_string(),
                    "The graph keeps what the code is right now. Both live on this disk,"
                        .to_string(),
                    "and together they answer what a model would guess.".to_string(),
                ],
                block: self.code_lines(),
                caption: vec!["Nothing leaves the disk.".to_string()],
                action: "↵  continue".to_string(),
                left: "s  skip both".to_string(),
                right: "s skip page · esc exit tour".to_string(),
            },
            Stage::Agents => Page {
                eyebrow: "YOUR AGENTS",
                headline: "Let another agent read what this one knows.".to_string(),
                body: vec![
                    "MCP is how Claude Code, Cursor and the rest reach this vault.".to_string(),
                    "These are installed here — tick the ones to register.".to_string(),
                ],
                block: self.host_lines(),
                caption: vec![self.host_note.clone().unwrap_or_else(|| {
                    "A host gets this folder and this vault, and nothing else.".to_string()
                })],
                action: if self.hosts.is_empty() {
                    "↵  continue".to_string()
                } else {
                    "↵  register what is ticked".to_string()
                },
                left: if self.hosts.is_empty() {
                    "s  skip this step".to_string()
                } else {
                    "space  tick".to_string()
                },
                right: "s skip page · esc exit tour".to_string(),
            },
            Stage::Set => {
                let mut block = Vec::new();
                for (index, (command, blurb)) in self.handoff().into_iter().enumerate() {
                    block.push(Line::from(vec![
                        Span::styled(format!("{}  ", index + 1), label),
                        Span::styled(format!("{command:<16}"), value),
                        Span::styled(blurb, label),
                    ]));
                }
                if !self.skipped.is_empty() {
                    block.push(Line::from(""));
                    block.push(Line::from(Span::styled(
                        format!(
                            "skipped  {} — /onboarding, or the command beside it, any time",
                            self.skipped.join(", ")
                        ),
                        label,
                    )));
                }
                Page {
                    eyebrow: "SET",
                    headline: "That is the tour.".to_string(),
                    body: vec![
                        "Everything below is one command away, and /onboarding brings these"
                            .to_string(),
                        "pages back against whatever this machine looks like then.".to_string(),
                    ],
                    block,
                    caption: Vec::new(),
                    action: "↵  open the session".to_string(),
                    left: "?  every key this session answers".to_string(),
                    right: "esc  close".to_string(),
                }
            }
        };
        // Every page with a page behind it names the key that walks back. The
        // key sits in the same place on all of them, so "back" is learned once.
        // `Key` is exempt: there Esc is already the way back to the ladder.
        if !matches!(self.stage, Stage::Trust | Stage::Key) {
            page.right = format!("b  back  ·  {}", page.right);
        }
        page
    }

    fn answer_page(&self) -> Page {
        let t = tokens();
        let label = Style::default().fg(t.muted);
        let value = Style::default().fg(t.text);
        let mut block = Vec::new();
        if let Some((_, rows)) = &self.answer {
            for (name, text) in rows {
                block.push(Line::from(vec![
                    Span::styled(format!("{name:<16}"), label),
                    Span::styled(text.clone(), value),
                ]));
            }
        } else if let Some(error) = &self.demo_error {
            block.push(Line::from(Span::styled(
                crate::output::ellipsize(error, 68),
                Style::default().fg(t.error),
            )));
        }
        Page {
            eyebrow: "PROVE IT",
            headline: self
                .answer
                .as_ref()
                .map(|(question, _)| question.clone())
                .unwrap_or_else(|| "the demo could not read this vault".to_string()),
            body: Vec::new(),
            block,
            caption: if self.answer.is_some() {
                vec!["That answer came from this machine. A model would have guessed.".to_string()]
            } else {
                Vec::new()
            },
            action: "↵  continue".to_string(),
            left: "/why  ask this about your own code".to_string(),
            right: "s skip page · esc exit tour".to_string(),
        }
    }

    /// `612 files · not a git repository · no vault yet`, from what is on disk.
    fn place_summary(&self, app: &App) -> String {
        let Some(ctx) = app.ctx.as_ref() else {
            return String::new();
        };
        let git = if ctx.root.join(".git").exists() {
            "a git repository"
        } else {
            "not a git repository"
        };
        let vault = if ctx.vault_path.exists() {
            match (self.code.indexed, self.code.files) {
                (true, files) if files > 0 => format!("{files} files indexed"),
                _ => "vault ready".to_string(),
            }
        } else {
            "no vault yet".to_string()
        };
        format!("{git} · {vault}")
    }

    fn ladder_lines(&self, room: usize) -> Vec<Line<'static>> {
        let t = tokens();
        let label = Style::default().fg(t.muted);
        let mut lines = Vec::new();
        // A page that sets the provider must never be blank, even if it is
        // drawn before `on_open` has read the store: pasting and skipping are
        // always true.
        let fallback = [LadderRow::Paste, LadderRow::Skip];
        let rows: &[LadderRow] = if self.ladder.is_empty() {
            &fallback
        } else {
            &self.ladder
        };
        let visible: Vec<usize> = if self.ladder.is_empty() {
            vec![0, 1]
        } else {
            self.visible_indices()
        };
        if visible.is_empty() {
            return vec![Line::from(Span::styled(
                "no provider matches · esc clears the search",
                label,
            ))];
        }
        // One window on the catalogue, with a rail that shows where the window
        // sits in the whole list. Twenty presets must not push the action row
        // off a short terminal.
        let max = room.max(1);
        let at = visible
            .iter()
            .position(|index| *index == self.selected)
            .unwrap_or(0);
        let start = if visible.len() <= max {
            0
        } else {
            at.saturating_sub(max - 1).min(visible.len() - max)
        };
        let end = (start + max).min(visible.len());
        let thumb = if visible.len() > max {
            at * max / visible.len()
        } else {
            usize::MAX
        };
        for (slot, &index) in visible[start..end].iter().enumerate() {
            let row = &rows[index];
            let selected = index == self.selected;
            let marker = if selected { "▸" } else { " " };
            let rail = if visible.len() <= max {
                " "
            } else if slot == 0 && start > 0 {
                "▲"
            } else if slot + 1 == end - start && end < visible.len() {
                "▼"
            } else if slot == thumb {
                "█"
            } else {
                "┆"
            };
            let name = Style::default().fg(if selected { t.accent } else { t.text });
            let name = if selected {
                name.add_modifier(Modifier::BOLD)
            } else {
                name
            };
            lines.push(Line::from(vec![
                Span::styled(marker, Style::default().fg(t.accent)),
                Span::styled(format!("{rail} "), Style::default().fg(t.border)),
                Span::styled(format!("{:<22}", row.label()), name),
                Span::styled(row.detail(), label),
            ]));
        }
        lines
    }

    fn code_lines(&self) -> Vec<Line<'static>> {
        let t = tokens();
        let label = Style::default().fg(t.muted);
        let mut lines = Vec::new();
        lines.push(Line::from(vec![
            Span::styled(
                if self.code.vault { "✓  " } else { "○  " },
                Style::default().fg(t.accent),
            ),
            Span::styled(format!("{:<11}", "vault"), label),
            Span::styled(
                if self.code.vault {
                    "created · on this disk"
                } else {
                    "missing · mn vault init"
                },
                label,
            ),
        ]));
        let graph = if !self.code.indexed {
            "not indexed yet · mn kg index".to_string()
        } else if self.code.files == 0 {
            "indexed · nothing to read here".to_string()
        } else {
            format!(
                "{} symbols from {} files",
                self.code.symbols, self.code.files
            )
        };
        lines.push(Line::from(vec![
            Span::styled(
                if self.code.indexed { "✓  " } else { "○  " },
                Style::default().fg(t.accent),
            ),
            Span::styled(format!("{:<11}", "graph"), label),
            Span::styled(graph, label),
        ]));
        if self.code.indexed {
            lines.push(Line::from(""));
            lines.push(Line::from(vec![
                Span::styled("then   ", label),
                Span::styled("/why retry-cap", Style::default().fg(t.text)),
                Span::styled("      the commit, the date, the reason", label),
            ]));
        }
        lines
    }

    fn host_lines(&self) -> Vec<Line<'static>> {
        let t = tokens();
        let label = Style::default().fg(t.muted);
        if self.hosts.is_empty() {
            return vec![
                Line::from(Span::styled("no host config found here", label)),
                Line::from(Span::styled("mn setup  adds one, or skip this step", label)),
            ];
        }
        self.hosts
            .iter()
            .enumerate()
            .map(|(index, host)| {
                let selected = index == self.host_cursor;
                let marker = if host.ticked { "▪  " } else { "▫  " };
                let name = if selected {
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(t.text)
                };
                Line::from(vec![
                    Span::styled(marker, Style::default().fg(t.accent)),
                    Span::styled(format!("{:<15}", host.display), name),
                    Span::styled(
                        if host.registered {
                            "registered · will be replaced"
                        } else {
                            "not registered"
                        },
                        label,
                    ),
                ])
            })
            .collect()
    }

    /// What the set page offers. Short on purpose: three is what a person can
    /// still hold after a tour, and every line names a command that exists.
    fn handoff(&self) -> Vec<(String, &'static str)> {
        let mut rows = vec![("mn doctor".to_string(), "what else needs a look")];
        if self.code.indexed {
            rows.push(("/why".to_string(), "ask your code why it is like this"));
        }
        rows.push(("/models".to_string(), "change model mid-session"));
        rows
    }
}

/// The two-column answer, from the story `mn demo` renders: the same fields, in
/// the order a person reads them, and never a re-print of its text layout.
fn answer_rows(story: &crate::demo::Story) -> Vec<(String, String)> {
    let date = |stamp: &str| stamp.chars().take(10).collect::<String>();
    let mut rows = vec![
        (
            "decision".to_string(),
            format!("{} — {}", story.decision.entity, story.decision.belief),
        ),
        (
            "believed".to_string(),
            date(&story.decision.believed_at.rfc3339),
        ),
        ("".to_string(), "".to_string()),
        (
            "superseded".to_string(),
            format!(
                "{} — {}",
                story.superseded_by.belief, story.superseded_by.reason
            ),
        ),
        ("changed".to_string(), date(&story.superseded_by.at.rfc3339)),
        ("".to_string(), "".to_string()),
        (
            "commit".to_string(),
            crate::output::ellipsize(&story.source_commit.message, 56),
        ),
        ("relation".to_string(), story.source_commit.relation.clone()),
    ];
    if let Some(side) = story.contradiction.sides.first() {
        rows.push((
            "contradicting".to_string(),
            crate::output::ellipsize(&side.belief, 56),
        ));
    } else {
        rows.push(("contradicting".to_string(), "nothing on record".to_string()));
    }
    rows
}

/// How many rows these lines take at this width, wrapped at words the way the
/// renderer wraps them. Used only to keep the block clear of a body that grew.
fn wrapped_rows(lines: &[String], width: usize) -> usize {
    let width = width.max(1);
    let mut total = 0;
    for line in lines {
        let mut rows = 1;
        let mut used = 0usize;
        for word in line.split_whitespace() {
            let len = word.chars().count();
            if used == 0 {
                used = len;
            } else if used + 1 + len <= width {
                used += 1 + len;
            } else {
                rows += 1;
                used = len;
            }
            while used > width {
                rows += 1;
                used -= width;
            }
        }
        total += rows;
    }
    total
}

/// Every preset that takes a credential can be the target of a pasted key.
/// Keyless local presets are selected directly from the ladder instead.
fn providers_for_paste() -> Vec<ProviderInfo> {
    known_providers()
        .into_iter()
        .filter(|info| !info.env_var.is_empty())
        .collect()
}

fn host_display(kind: crate::mcp::clients::ClientKind) -> &'static str {
    use crate::mcp::clients::ClientKind;
    match kind {
        ClientKind::Claude => "Claude Code",
        ClientKind::Cursor => "Cursor",
        ClientKind::Codex => "Codex",
        ClientKind::Zed => "Zed",
        ClientKind::OpenCode => "OpenCode",
        ClientKind::VSCode => "VS Code",
        ClientKind::Gemini => "Gemini",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn a_replayed_tour_does_not_record_itself() {
        assert!(!OnboardingOverlay::replay().record_on_close);
        assert!(OnboardingOverlay::first_run().record_on_close);
    }

    /// Esc is the one key that must always work: the reachability test drives
    /// it, and a tour that cannot be left is a trap.
    #[test]
    fn escape_closes_from_every_stage_and_records_what_was_left() {
        for stage in [
            Stage::Trust,
            Stage::Prove,
            Stage::Answer,
            Stage::Model,
            Stage::Key,
            Stage::Code,
            Stage::Agents,
            Stage::Set,
        ] {
            let mut tour = OnboardingOverlay::first_run();
            let mut app = App::new("s", false);
            tour.visible = true;
            tour.stage = stage;
            let action = tour.handle_key(key(KeyCode::Esc), &mut app);
            assert!(
                matches!(action, OverlayAction::Close),
                "{stage:?} ignores Esc"
            );
        }
    }

    /// `s` moves one stage and names it in `skipped`, so the set page can say
    /// what was left behind instead of pretending the tour was complete.
    #[test]
    fn skip_advances_one_stage_and_names_it() {
        let mut tour = OnboardingOverlay::first_run();
        let mut app = App::new("s", false);
        tour.visible = true;
        tour.stage = Stage::Trust;
        let action = tour.handle_key(key(KeyCode::Char('s')), &mut app);
        assert_eq!(action, OverlayAction::None);
        assert_eq!(tour.stage, Stage::Prove);
        assert_eq!(tour.skipped, vec!["trust".to_string()]);
        // Esc then records the rest without repeating the first skip.
        assert!(matches!(
            tour.handle_key(key(KeyCode::Esc), &mut app),
            OverlayAction::Close
        ));
        assert_eq!(
            tour.skipped,
            vec![
                "trust".to_string(),
                "prove".to_string(),
                "model".to_string(),
                "code".to_string(),
                "agents".to_string()
            ]
        );
    }

    /// The hairline counts five stops, and a sub-page does not add one.
    #[test]
    fn the_progress_bar_counts_five_stops() {
        assert_eq!(Stage::Trust.order(), 0);
        assert_eq!(Stage::Prove.order(), 1);
        assert_eq!(Stage::Answer.order(), 1);
        assert_eq!(Stage::Key.order(), 2);
        assert_eq!(Stage::Agents.order(), 4);
        assert_eq!(Stage::Set.order(), 5);

        let mut tour = OnboardingOverlay::first_run();
        tour.stage = Stage::Trust;
        assert_eq!(tour.counter(), "1 / 5");
        tour.stage = Stage::Set;
        assert_eq!(tour.counter(), "", "the last page has nowhere to go");
    }

    /// The selection wraps at both ends; an empty ladder is a no-op rather than
    /// a panic, because the page draws before the store answers.
    #[test]
    fn the_ladder_selection_wraps_and_survives_empty_rows() {
        let mut tour = OnboardingOverlay::first_run();
        tour.ladder = vec![LadderRow::Paste, LadderRow::Skip];
        tour.move_ladder(-1);
        assert_eq!(tour.selected, 1);
        tour.move_ladder(1);
        assert_eq!(tour.selected, 0);

        tour.ladder.clear();
        tour.move_ladder(1);
        assert_eq!(tour.selected, 0);
    }

    /// The model page is the whole catalogue, searchable; a local router is
    /// one row away instead of being hidden behind `/connect`.
    #[test]
    fn the_model_page_lists_every_preset_and_searches_them() {
        let mut tour = OnboardingOverlay::first_run();
        tour.rebuild_ladder();
        assert!(
            tour.ladder.len() > 20,
            "the catalogue did not reach the tour: {} rows",
            tour.ladder.len()
        );
        assert!(
            tour.ladder
                .iter()
                .any(|row| matches!(row, LadderRow::Preset { provider } if *provider == "ollama"))
        );

        tour.stage = Stage::Model;
        tour.query = "ollama".to_string();
        let visible = tour.visible_indices();
        assert_eq!(visible.len(), 1, "search did not narrow the ladder");
        assert!(matches!(
            tour.ladder[visible[0]],
            LadderRow::Preset { provider } if provider == "ollama"
        ));

        tour.query.clear();
        let window = tour.ladder_lines(7);
        assert_eq!(window.len(), 7, "the ladder does not scroll");
        assert!(
            window.iter().any(|line| {
                let text: String = line
                    .spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect();
                text.contains('┆') || text.contains('█') || text.contains('▲') || text.contains('▼')
            }),
            "the scroll rail is missing"
        );
    }

    /// A finished stage is not also reported as skipped, whichever order the
    /// two arrive in.
    #[test]
    fn a_completed_stage_leaves_the_skipped_list() {
        let mut tour = OnboardingOverlay::first_run();
        tour.skip_stage("model");
        tour.record("model");
        assert!(tour.skipped.is_empty());
        assert_eq!(tour.completed, vec!["model".to_string()]);
        tour.skip_stage("model");
        assert_eq!(tour.completed, vec!["model".to_string()]);
        assert!(tour.skipped.is_empty());
    }

    /// The measure is 72 columns at 100 wide, centred: the column never drifts
    /// between pages, which is what makes eight screens read as one document.
    #[test]
    fn the_measure_is_capped_and_centred() {
        let measure =
            |width: u16| (width.saturating_sub(8) as u32).min(MEASURE as u32).max(24) as u16;
        assert_eq!(measure(100), 72);
        assert_eq!(measure(160), 72);
        assert_eq!(measure(80), 72, "80 columns still gets the full column");
        assert_eq!(measure(60), 52);
        assert_eq!((100 - measure(100)) / 2, 14);
    }

    /// Leaving writes both records: `[onboarding]` says what was finished and
    /// what was left, and `ui.onboarded` keeps the old gate working for one
    /// release.
    #[test]
    fn leaving_records_the_stages_in_the_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new("s", false);
        app.config_path = dir.path().join("config.toml");

        let mut tour = OnboardingOverlay::first_run();
        tour.visible = true;
        tour.record("trust");
        tour.stage = Stage::Model;
        assert!(matches!(
            tour.handle_key(key(KeyCode::Esc), &mut app),
            OverlayAction::Close
        ));

        let text = std::fs::read_to_string(&app.config_path).unwrap();
        assert!(text.contains("[onboarding]"), "{text}");
        assert!(text.contains("version = 2"), "{text}");
        assert!(text.contains("completed = [\"trust\"]"), "{text}");
        assert!(text.contains("\"model\""), "{text}");
        assert!(text.contains("onboarded = true"), "{text}");
        assert_eq!(app.config.onboarding.as_ref().unwrap().version, 2);
    }

    /// A replayed tour is a view: it writes nothing, not even a skip.
    #[test]
    fn a_replayed_tour_leaves_the_config_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new("s", false);
        app.config_path = dir.path().join("config.toml");
        let mut tour = OnboardingOverlay::replay();
        tour.visible = true;
        assert!(matches!(
            tour.handle_key(key(KeyCode::Esc), &mut app),
            OverlayAction::Close
        ));
        assert!(!app.config_path.exists(), "a replay wrote the config");
        assert!(app.config.onboarding.is_none());
    }

    /// The five stops are the names `[onboarding]` stores, so a reader of the
    /// file can tell a skipped stage from a finished one years later.
    #[test]
    fn the_five_stops_are_named_for_the_record() {
        assert_eq!(Stage::Trust.name(), Some("trust"));
        assert_eq!(Stage::Answer.name(), Some("prove"));
        assert_eq!(Stage::Key.name(), Some("model"));
        assert_eq!(Stage::Code.name(), Some("code"));
        assert_eq!(Stage::Agents.name(), Some("agents"));
        assert_eq!(Stage::Set.name(), None);

        assert_eq!(Stage::Trust.remaining().len(), 5);
        assert_eq!(Stage::Model.remaining(), &["model", "code", "agents"]);
        assert!(Stage::Set.remaining().is_empty());
    }

    /// Draw a page into a test terminal and return it as text.
    fn frame_text(stage: Stage, width: u16, height: u16) -> String {
        let mut tour = OnboardingOverlay::first_run();
        tour.visible = true;
        tour.stage = stage;
        let app = App::new("s", false);
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| tour.render(frame, frame.area(), &app))
            .expect("draw the tour");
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

    /// The page is laid out on the fixed grid: the eyebrow on its baseline, the
    /// hairline on the top row, and the action on the same row of every stage,
    /// so moving forward never moves what the eye is on.
    #[test]
    fn every_stage_keeps_the_action_on_the_same_row() {
        let height = 28u16;
        let action_row = (height as u32 * ACTION_ROW / 100) as usize;
        for stage in [
            Stage::Trust,
            Stage::Prove,
            Stage::Model,
            Stage::Code,
            Stage::Agents,
            Stage::Set,
        ] {
            let text = frame_text(stage, 100, height);
            let rows: Vec<&str> = text.lines().collect();
            let found = rows
                .iter()
                .position(|row| row.contains('↵'))
                .unwrap_or_else(|| panic!("{stage:?} draws no action:\n{text}"));
            assert_eq!(found, action_row, "{stage:?} moved its action:\n{text}");
            assert!(
                rows.last().is_some_and(|row| row.contains("esc")),
                "{stage:?} lost the way out:\n{text}"
            );
            assert!(
                rows.first()
                    .is_some_and(|row| { row.starts_with("▌ memnoth ") && row.contains('━') }),
                "{stage:?} lost the progress hairline:\n{text}"
            );
            // The measure is a column, not the whole terminal: nothing but the
            // hairline may be drawn in the margins.
            let margin = ((100u32 * MEASURE as u32 / 100).min(MEASURE as u32)) as usize;
            let left = (100 - margin) / 2;
            for row in rows.iter().skip(1) {
                // Columns, not bytes: an arrow is three bytes and one cell.
                let ink = row.trim_end().chars().count();
                assert!(
                    ink <= left + margin,
                    "{stage:?} drew past the measure \"{row}\""
                );
            }
        }
    }

    /// The first page says what it must, and the progress hairline fills by a
    /// fifth per stage rather than claiming the whole screen is progress.
    #[test]
    fn the_first_page_and_the_hairline_fill() {
        let text = frame_text(Stage::Trust, 100, 28);
        for needle in [
            "▌ TRUST",
            "1 / 5",
            "This folder, and nothing else.",
            "reads",
            "writes",
            "never",
            "e  the exact rules",
            "s skip page",
            "esc exit tour",
        ] {
            assert!(text.contains(needle), "missing {needle:?}:\n{text}");
        }
        assert!(
            !text.contains("T R U S T"),
            "the eyebrow is letter-spaced again:\n{text}"
        );
        let top = text.lines().next().unwrap_or_default();
        assert!(top.contains("▌ memnoth"), "the brand is gone: {top}");
        assert_eq!(top.chars().filter(|ch| *ch == '━').count(), 18);
        let last = frame_text(Stage::Agents, 100, 28);
        let top = last.lines().next().unwrap_or_default();
        assert_eq!(top.chars().filter(|ch| *ch == '━').count(), 86);
        assert_eq!(top.matches('┆').count(), 4, "the stations are gone: {top}");
    }

    /// The hairline is five stations, not a thermometer: the stage you are on
    /// is its own segment, and a tick marks every boundary, so the count reads
    /// off the rule without finding the number on the right.
    #[test]
    fn the_hairline_marks_the_stage_you_are_on() {
        let rule = |stage| {
            frame_text(stage, 100, 28)
                .lines()
                .next()
                .unwrap_or_default()
                .to_string()
        };
        for (stage, filled) in [
            (Stage::Trust, 18),
            (Stage::Prove, 35),
            (Stage::Model, 52),
            (Stage::Code, 69),
            (Stage::Agents, 86),
        ] {
            let text = rule(stage);
            assert_eq!(
                text.matches('┆').count(),
                4,
                "{stage:?} lost a station: {text}"
            );
            assert_eq!(text.chars().count(), 100, "{stage:?} broke the rule");
            assert_eq!(
                text.chars().filter(|ch| *ch == '━').count(),
                filled,
                "{stage:?} fills the wrong stops: {text}"
            );
        }
        // The last stop is `Set`; it must not fall off the end of the rule.
        let set = rule(Stage::Set);
        assert_eq!(set.chars().count(), 100);
        assert_eq!(set.matches('┆').count(), 4);
    }

    /// 80 columns is a supported window: the body keeps its authored lines
    /// instead of leaving one word alone on a row, and the block follows it.
    #[test]
    fn eighty_columns_keeps_the_body_on_its_own_lines() {
        let text = frame_text(Stage::Trust, 80, 24);
        for line in [
            "Mennoth remembers decisions across sessions. To do that it reads",
            "the code in front of you, and keeps what it learns in one store",
        ] {
            assert!(text.contains(line), "80 columns split {line:?}:\n{text}");
        }
        assert!(
            !text.lines().any(|row| row.trim() == "it reads"),
            "the body left an orphan row:\n{text}"
        );
    }

    /// A tall terminal gets margins, not gaps: the page is a band of at most
    /// `PAGE_ROWS` rows, centred, so the action never drifts a screen away from
    /// the body it belongs to.
    #[test]
    fn a_tall_terminal_keeps_the_page_as_one_band() {
        let text = frame_text(Stage::Trust, 160, 50);
        let rows: Vec<&str> = text.lines().collect();
        let action = rows
            .iter()
            .position(|row| row.contains('↵'))
            .expect("an action row");
        assert_eq!(action, 10 + (30 * ACTION_ROW / 100) as usize);
        let footer = rows
            .iter()
            .position(|row| row.contains("esc exit tour"))
            .expect("a footer row");
        assert_eq!(footer, 10 + 29, "the footer left the page band");
        assert!(
            rows.iter()
                .skip(footer + 1)
                .all(|row| row.trim().is_empty()),
            "the page was glued to the last row:\n{text}"
        );
        let eyebrow = rows
            .iter()
            .position(|row| row.contains("▌ TRUST"))
            .expect("an eyebrow");
        assert_eq!(eyebrow, 10 + (30 * EYEBROW_ROW / 100) as usize);
        assert_eq!(
            rows[eyebrow].find('▌'),
            Some(44),
            "the column is not centred at 160"
        );
    }

    /// `b` walks one page back on every page that has one, and walking back is
    /// not a rewrite: a stop already reached stays reached.
    #[test]
    fn b_walks_back_one_page_and_never_off_the_first() {
        let mut tour = OnboardingOverlay::first_run();
        let mut app = App::new("s", false);
        tour.visible = true;

        tour.stage = Stage::Trust;
        tour.handle_key(key(KeyCode::Char('b')), &mut app);
        assert_eq!(
            tour.stage,
            Stage::Trust,
            "there is no page before the first"
        );

        tour.record("trust");
        for (from, to) in [
            (Stage::Prove, Stage::Trust),
            (Stage::Answer, Stage::Prove),
            (Stage::Model, Stage::Answer),
            (Stage::Code, Stage::Model),
            (Stage::Agents, Stage::Code),
            (Stage::Set, Stage::Agents),
        ] {
            tour.stage = from;
            tour.handle_key(key(KeyCode::Char('b')), &mut app);
            assert_eq!(tour.stage, to, "{from:?} went back to the wrong page");
        }
        assert_eq!(
            tour.completed,
            vec!["trust".to_string()],
            "walking back rewrote the record"
        );
    }

    /// The page that has a page behind it names the key, and the first page
    /// does not promise a key that would do nothing.
    #[test]
    fn the_back_key_is_named_only_where_it_works() {
        assert!(frame_text(Stage::Prove, 100, 28).contains("b  back"));
        assert!(!frame_text(Stage::Trust, 100, 28).contains("b  back"));
    }

    /// A narrow page keeps the way out and drops the secondary key instead of
    /// letting the two halves of the footer print over each other.
    #[test]
    fn the_footer_keeps_the_way_out_when_the_page_is_narrow() {
        // 48 columns leaves a 40-cell measure: `tab exits the tour` and
        // `b back · s skip page · esc exit tour` cannot share the row.
        let text = frame_text(Stage::Prove, 48, 24);
        assert!(text.contains("esc exit tour"), "{text}");
        assert!(text.contains("tab  exits the tour"), "{text}");
        assert!(
            !text.contains("b  back"),
            "the narrow footer overlaps itself:\n{text}"
        );
    }

    /// Too small to be a page says so, instead of drawing a blank screen a
    /// live keyboard could be mistaken for a hang.
    #[test]
    fn a_terminal_too_small_for_a_page_draws_a_resize_note() {
        let text = frame_text(Stage::Trust, 39, 14);
        assert!(text.contains("resize to at least 40×14"), "{text}");
        let short = frame_text(Stage::Trust, 60, 12);
        assert!(short.contains("resize to at least 40×14"), "{short}");
    }

    /// The host list is stable when there is nothing installed: the page says
    /// so instead of offering an empty tick list.
    #[test]
    fn an_empty_host_list_still_renders_two_lines() {
        let tour = OnboardingOverlay::first_run();
        let lines = tour.host_lines();
        assert_eq!(lines.len(), 2);
    }

    /// The tour offers the whole registry catalogue (via `known_providers`),
    /// so the new presets appear without a second hard-coded list here.
    #[test]
    fn the_ladder_and_paste_list_offer_the_new_presets() {
        let mut tour = OnboardingOverlay::first_run();
        tour.rebuild_ladder();
        let offered: Vec<&str> = tour
            .ladder
            .iter()
            .filter_map(|row| match row {
                LadderRow::Env { provider, .. }
                | LadderRow::Stored { provider }
                | LadderRow::Preset { provider } => Some(*provider),
                LadderRow::Paste | LadderRow::Skip => None,
            })
            .collect();
        for name in ["opencode-console", "opencode-go", "command-code", "mistral"] {
            assert!(offered.contains(&name), "{name} missing from the ladder");
        }
        let paste: Vec<&str> = providers_for_paste().iter().map(|info| info.name).collect();
        for name in ["opencode-console", "opencode-go", "command-code", "mistral"] {
            assert!(paste.contains(&name), "{name} missing from paste-a-key");
        }
    }
}
