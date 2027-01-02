//! Overlay system: composable modal UIs stacked above the session.
//!
//! Each overlay is a self-contained widget with its own state, key handling,
//! and rendering. Overlays are managed as a stack — the top overlay receives
//! input first, and `Esc` closes the current overlay.

mod graph;
mod session;
mod settings;
mod team;
mod tools;
pub(crate) use graph::activity;
/// The Live tab's pure journal reader and follow state; `mcps` drives it.
pub(crate) use graph::live;
pub(crate) use session::command_rows;

// The Work surface docks in the composer band; ui.rs needs its height budget.
pub(crate) use activity::{DOCKED_HEIGHT, MIN_DOCKED_HEIGHT};

use crossterm::event::{KeyEvent, MouseEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use std::fmt::Debug;

use crate::tui::app::App;

/// Action an overlay can request from the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayAction {
    /// Close this overlay (pop from stack)
    Close,
    /// Close all overlays
    CloseAll,
    /// Push a new overlay onto the stack
    Push(OverlayKind),
    /// Replace the current overlay with a new one
    Replace(OverlayKind),
    /// No action
    None,
}

/// Known overlay kinds for dynamic dispatch via the stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKind {
    /// Down from the empty chat composer: live agents, shell work, and terminals.
    Activity,
    /// Live terminal view for one managed run opened from Work.
    Terminal,
    Search,
    Context,
    Diff,
    Rewind,
    /// `/sessions` (alias `/resume`): every conversation on disk, with a title,
    /// a preview, and the one you pick opened in place.
    Sessions,
    Models,
    /// `/mcps`: recommended MCP services and Memnoth host registrations.
    Mcps,
    Permissions,
    /// The agent's clarifying questions, as a card of choices.
    Questions,
    /// `/vault`: beliefs you can see, with their windows and origin.
    Vault,
    /// Bare `/memory`: the vault's current beliefs, newest first, live.
    Memory,
    Help,
    Feedback,
    /// `/issue` and `/bug`: the feedback card, pointed at the public tracker.
    Issue,
    /// `/onboarding`: the five-stage tour, replayable without changing the
    /// first-run flag.
    Onboarding,
    Connect,
    /// `/teams members` with no id: pick the team from the org's list.
    Teams,
    /// `/org`: read-only overview of the authenticated organization.
    Organization,
    /// `/keys create`: the form, because the secret must not reach the transcript.
    KeyCreate,
    /// `/org invite`: the same, for the link and the code.
    Invite,
    /// The window a list-shaped verb answer opens: rows to walk, and the
    /// buttons that act on them, instead of a table flattened into prose.
    Popover,
    /// `/agents`: the live child-agent roster.
    Deck,
    /// Focus on one child agent: its transcript and composer target chip.
    Focus,
    /// `Alt+T`: nested agent tree and timeline of tool calls and model time.
    Trace,
    /// `/checkpoints`: the snapshots `/checkpoint` wrote, one row each.
    Checkpoints,
    /// `/dreaming [json]`: pending dream drafts from the dreaming core receipt.
    Dreaming,
    /// `/inbox [json]`: inferred memories awaiting an approve/decline decision.
    Inbox,
    /// `/mission [json]`: running / queued / needs-you lanes (see mission.rs).
    Mission,
    /// `/audit` with no subcommand: chain status and the tail of the trail.
    Audit,
    /// `/goal`: the session's stored completion condition.
    Goal,
    /// `/plan`: the session's stored plan artifact, read-only.
    Plan,
    /// `/evidence`: the five-page mn-evidence/1 chain on the memory surface.
    Evidence,
    /// Ctrl+B on a narrow terminal: the Case File rail as a modal.
    Dossier,
    /// Ctrl+O: the full unfurled transcript with search.
    Transcript,
    /// Palette browser with live preview and a saved choice.
    ThemePicker,
    /// `/stats`: vault, graph and MCP activity on one page.
    Stats,
    /// `/context-verify [<session>] [--turn N]`: pick a conversation and
    /// re-derive its latest settled turn's context receipt.
    ContextVerify,
    /// `/exit-ramp [<path>]`: pick a code-index export in the workspace and
    /// show its reconciled import receipt.
    ExitRamp,
}

/// Trait for all overlays.
pub trait Overlay: Debug + Send {
    /// Unique kind identifier.
    fn kind(&self) -> OverlayKind;

    /// Whether this overlay is currently visible.
    fn is_visible(&self) -> bool;

    /// Show the overlay (called when pushed).
    fn show(&mut self);

    /// Read what opening the overlay needs, against the app it was opened over.
    ///
    /// `show` has no `App` — it is what the stack can do on its own — but a
    /// browser that opens empty is a bug, and loading needs the config. The host
    /// calls this once, immediately after `show`.
    fn on_open(&mut self, _app: &mut App) {}

    /// A provider test finished on its own thread. Reported to the overlay
    /// that started it, so the row it belongs to can leave "Testing…".
    fn on_provider_test(&mut self, _result: &crate::tui::app::ProviderTestResult) {}

    /// A provider answered its own model list on another thread. Delivered to
    /// every open overlay, like a provider test: the browser that asked is not
    /// always the one on top when the reply arrives.
    fn on_models_loaded(&mut self, _result: &crate::tui::app::ModelsLoaded) {}

    /// One frame has passed with this overlay open.
    ///
    /// The place for work that arrives on its own thread — a team list, a
    /// minted key — because `render` must not be where state changes and
    /// `handle_key` never runs when nobody is typing.
    fn on_tick(&mut self, _app: &mut App) {}

    /// Hide the overlay (called when popped).
    fn hide(&mut self);

    /// Handle a key event. Returns an action for the host.
    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction;

    /// `/` turns typing into filtering. Outside it, letters are verbs, so an
    /// overlay must not read a bare letter as filter text or vice versa.
    fn set_filtering(&mut self, _on: bool) {}

    /// A mouse event the host offers to the top overlay (clicks and the
    /// wheel). An overlay with nothing clickable returns `None` and the host
    /// carries on; one that takes it owns the gesture.
    fn handle_mouse(&mut self, _mouse: MouseEvent, _app: &mut App) -> OverlayAction {
        OverlayAction::None
    }

    /// A line this overlay wants written in the composer as an editable draft.
    ///
    /// The surface does not write for the person: it hands over the command its
    /// action would run, and the host puts it where it can be read and edited.
    /// Drained after the key is handled, before the overlay is popped.
    fn take_prompt(&mut self) -> Option<String> {
        None
    }

    /// Text that arrived in one piece (bracketed paste).
    ///
    /// Returns true when the overlay took it. An API key is always pasted, so
    /// the field that asks for one has to be able to receive it; the host never
    /// sends a paste behind an open overlay.
    fn handle_paste(&mut self, _text: &str) -> bool {
        false
    }

    /// Render the overlay onto the given area.
    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App);

    /// Get help text for this overlay's keybindings.
    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![]
    }

    /// Rows this overlay needs at `width`, when it knows before drawing.
    ///
    /// Docked surfaces (the question card) use this to size their band to
    /// content instead of a fixed tall band with dead space above the card.
    fn desired_height(&self, _width: u16) -> Option<u16> {
        None
    }
}

/// Overlay stack manager.
#[derive(Debug, Default)]
pub struct OverlayStack {
    overlays: Vec<Box<dyn Overlay>>,
}

impl OverlayStack {
    /// Create a new empty overlay stack.
    pub fn new() -> Self {
        Self::default()
    }

    /// Push an overlay onto the stack.
    pub fn push(&mut self, mut overlay: Box<dyn Overlay>) {
        overlay.show();
        self.overlays.push(overlay);
    }

    /// Push an overlay the host has already shown and opened.
    ///
    /// `push` cannot do this itself: `on_open` needs the `App`, and taking
    /// `&mut App` beside `&mut self` is two mutable borrows of the same value.
    pub fn adopt(&mut self, overlay: Box<dyn Overlay>) {
        self.overlays.push(overlay);
    }

    /// Offer a pasted block to the overlay that owns the keyboard.
    ///
    /// Only the top overlay, because that is the one the keys would have gone
    /// to.
    pub fn handle_paste(&mut self, text: &str) -> bool {
        self.overlays
            .last_mut()
            .is_some_and(|overlay| overlay.handle_paste(text))
    }

    /// Drain the draft the top overlay just asked for, if any.
    ///
    /// Top only: the overlay that owns the keyboard is the one whose action
    /// produced the line.
    pub fn take_prompt(&mut self) -> Option<String> {
        self.overlays
            .last_mut()
            .and_then(|overlay| overlay.take_prompt())
    }

    /// Offer a finished provider test to every open overlay.
    pub fn deliver_provider_test(&mut self, result: &crate::tui::app::ProviderTestResult) {
        for overlay in &mut self.overlays {
            overlay.on_provider_test(result);
        }
    }

    /// Offer a fetched model list to every open overlay.
    pub fn deliver_models(&mut self, result: &crate::tui::app::ModelsLoaded) {
        for overlay in &mut self.overlays {
            overlay.on_models_loaded(result);
        }
    }

    /// Let every open overlay collect what arrived on its own thread.
    ///
    /// Every overlay, not only the top one: a reply belongs to the request that
    /// started it, and the screen that asked is not always the one on top when
    /// it lands.
    pub fn tick(&mut self, app: &mut App) {
        for overlay in &mut self.overlays {
            overlay.on_tick(app);
        }
    }

    /// Pop the top overlay.
    pub fn pop(&mut self) -> Option<Box<dyn Overlay>> {
        let mut overlay = self.overlays.pop()?;
        overlay.hide();
        Some(overlay)
    }

    /// Get the top overlay mutably.
    pub fn top_mut(&mut self) -> Option<&mut Box<dyn Overlay>> {
        self.overlays.last_mut()
    }

    /// Check if any overlay is visible.
    pub fn has_overlay(&self) -> bool {
        !self.overlays.is_empty()
    }

    /// The top overlay's self-reported height at `width`, if it has one.
    pub fn top_desired_height(&self, width: u16) -> Option<u16> {
        self.overlays
            .last()
            .and_then(|overlay| overlay.desired_height(width))
    }

    /// Whether the top overlay is `kind`. The footer reads this to name the
    /// keys that actually work on the screen in front of the person.
    pub fn top_is(&self, kind: OverlayKind) -> bool {
        self.overlays
            .last()
            .is_some_and(|overlay| overlay.kind() == kind)
    }

    /// Handle a key event for the top overlay.
    ///
    /// `None` means there was no overlay at all. An overlay that is open
    /// consumes every key, even the ones it ignores: `OverlayAction::None` is a
    /// handled key with no consequence, not a key the session may also act on.
    /// Without that distinction, typing in a modal also typed into the prompt
    /// behind it, and Tab in the help overlay completed a file path.
    pub fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> Option<OverlayAction> {
        self.top_mut().map(|overlay| overlay.handle_key(key, app))
    }

    /// A mouse event for the top overlay, if there is one.
    pub fn handle_mouse(&mut self, mouse: MouseEvent, app: &mut App) -> Option<OverlayAction> {
        self.top_mut()
            .map(|overlay| overlay.handle_mouse(mouse, app))
    }

    /// Render all overlays (bottom to top).
    pub fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        for overlay in &mut self.overlays {
            if overlay.is_visible() {
                overlay.render(frame, area, app);
            }
        }
    }

    /// Render all overlays, but hand the TOP one a different rectangle.
    ///
    /// The Work surface docks into the composer band instead of floating over
    /// the whole frame; the rest of the stack still owns the full screen. Only
    /// the top overlay is docked — a modal stacked above Work must still cover
    /// everything, so it keeps `area`.
    pub fn render_with_top_area(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        top_area: Rect,
        app: &App,
    ) {
        let count = self.overlays.len();
        for (index, overlay) in self.overlays.iter_mut().enumerate() {
            if overlay.is_visible() {
                let target = if index + 1 == count { top_area } else { area };
                overlay.render(frame, target, app);
            }
        }
    }

    /// Get combined help text for all visible overlays.
    pub fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        let mut help = Vec::new();
        for overlay in &self.overlays {
            if overlay.is_visible() {
                help.extend(overlay.help_text());
            }
        }
        help
    }
}

/// Factory function to create an overlay by kind.
pub fn create_overlay(kind: OverlayKind) -> Box<dyn Overlay> {
    match kind {
        OverlayKind::Activity => Box::new(activity::ActivityOverlay::new()),
        OverlayKind::Terminal => Box::new(graph::terminal::TerminalOverlay::new()),
        OverlayKind::Search => Box::new(SearchOverlay::new()),
        OverlayKind::Context => Box::new(ContextOverlay::new()),
        OverlayKind::Diff => Box::new(DiffOverlay::new()),
        OverlayKind::Sessions => Box::new(SessionsOverlay::new()),
        OverlayKind::Rewind => Box::new(RewindOverlay::new()),
        OverlayKind::Models => Box::new(ModelsOverlay::new()),
        OverlayKind::Mcps => Box::new(mcps::McpsOverlay::new()),
        OverlayKind::Help => Box::new(HelpOverlay::new()),
        OverlayKind::Feedback => Box::new(crate::feedback::FeedbackOverlay::new()),
        OverlayKind::Issue => Box::new(crate::feedback::FeedbackOverlay::for_issue()),
        OverlayKind::Onboarding => Box::new(OnboardingOverlay::replay()),
        OverlayKind::Connect => Box::new(ConnectOverlay::new()),
        OverlayKind::Permissions => Box::new(PermissionsOverlay::new()),
        OverlayKind::Teams => Box::new(DirectoryOverlay::teams()),
        OverlayKind::Organization => Box::new(DirectoryOverlay::organization()),
        OverlayKind::KeyCreate => Box::new(KeyCreateOverlay::new()),
        OverlayKind::Invite => Box::new(InviteOverlay::new()),
        // Opened with a spec, never bare: `present` is the door for this one.
        OverlayKind::Popover => Box::new(PopoverOverlay::new(Default::default())),
        OverlayKind::Deck => Box::new(crate::tui::agents::deck::AgentDeck::new()),
        OverlayKind::Focus => Box::new(crate::tui::agents::focus::AgentFocus::new()),
        OverlayKind::Trace => Box::new(crate::tui::agents::trace::AgentTrace::new()),
        OverlayKind::Checkpoints => Box::new(checkpoints::CheckpointsOverlay::new()),
        // Both kinds open the one review hub; Dreaming lands on Drafts.
        OverlayKind::Dreaming => Box::new(inbox::ReviewOverlay::with_tab(inbox::ReviewTab::Dreams)),
        OverlayKind::Inbox => Box::new(inbox::ReviewOverlay::new()),
        OverlayKind::Mission => Box::new(mission::MissionOverlay::new()),
        OverlayKind::Audit => Box::new(audit::AuditOverlay::new()),
        // Usually opened with a request and a reply channel, which is why it
        // has its own constructor; a bare one says there is nothing to ask
        // rather than rendering an empty card.
        OverlayKind::Questions => Box::new(QuestionOverlay::empty()),
        OverlayKind::Vault => Box::new(VaultOverlay::new()),
        OverlayKind::Memory => Box::new(memory::MemoryOverlay::new()),
        OverlayKind::Goal => Box::new(crate::tui::agents::goal::GoalOverlay::new()),
        OverlayKind::Plan => Box::new(crate::tui::agents::plan::PlanOverlay::new()),
        OverlayKind::Evidence => Box::new(EvidenceOverlay::new()),
        OverlayKind::Dossier => Box::new(DossierOverlay::new()),
        OverlayKind::Transcript => Box::new(TranscriptOverlay::new()),
        OverlayKind::ThemePicker => Box::new(theme_picker::ThemePickerOverlay::new()),
        // `/stats` opens with a collected snapshot through `present`, never
        // bare: an empty page would claim there is nothing to measure.
        OverlayKind::Stats => Box::new(stats::StatsOverlay::new(crate::stats::Snapshot::default())),
        OverlayKind::ContextVerify => Box::new(context_verify::ContextVerifyOverlay::new()),
        OverlayKind::ExitRamp => Box::new(exit_ramp::ExitRampOverlay::new()),
    }
}

/// Show a boxed overlay the caller has already built.
///
/// `create_overlay` cannot carry arguments, and two of these screens arrive with
/// values already typed (`/keys create --name laptop`). One place still decides
/// what opening means: `show`, then `on_open` with the app, then adopt.
/// One matching pair of surrounding quotes, removed.
///
/// The JSON surfaces (`/dreaming`, `/inbox`, `/mission`) are typed in the
/// composer, where the shell habit of quoting the argument survives: the
/// quotes are punctuation around the JSON, not part of it.
pub(crate) fn strip_one_quote_layer(text: &str) -> &str {
    let bytes = text.as_bytes();
    if bytes.len() >= 2 {
        let (first, last) = (bytes[0], bytes[bytes.len() - 1]);
        if (first == b'\'' || first == b'"') && first == last {
            return &text[1..text.len() - 1];
        }
    }
    text
}

pub fn present(app: &mut App, mut overlay: Box<dyn Overlay>) {
    overlay.show();
    overlay.on_open(app);
    app.overlay_stack.adopt(overlay);
}

// Import all overlay implementations
pub(crate) use graph::memory;
pub(crate) use graph::mission;
pub(crate) use graph::popover;
/// Bespoke windows for the verb families whose rows are worth more than their
/// fields: one file per family, dispatched from `spec_for`.
pub(crate) use graph::popover_specs;
pub(crate) use graph::stats;
pub(crate) use graph::terminal;
pub use questions::QuestionOverlay;
pub(crate) use session::checkpoints;
pub(crate) use session::dossier;
pub(crate) use session::help;
pub(crate) use session::questions;
pub(crate) use session::rewind;
pub(crate) use session::sessions;
pub(crate) use session::transcript;
pub(crate) use settings::models;
pub(crate) use settings::onboarding;
pub(crate) use settings::permissions;
pub(crate) use settings::provider_key;
pub(crate) use settings::theme_picker;
pub(crate) use team::audit;
pub(crate) use team::cloud_form;
pub(crate) use team::connect;
pub(crate) use team::organization;
pub(crate) use team::teams;
pub(crate) use tools::context;
pub(crate) use tools::context_verify;
pub(crate) use tools::diff;
pub(crate) use tools::directory;
pub(crate) use tools::directory_actions;
pub(crate) use tools::directory_chips;
pub(crate) use tools::directory_form;
pub(crate) use tools::dreaming;
pub(crate) use tools::evidence;
pub(crate) use tools::exit_ramp;
pub(crate) use tools::inbox;
pub(crate) use tools::mcps;
pub(crate) use tools::project_browser;
pub(crate) use tools::search;
pub(crate) use tools::vault;
pub use vault::VaultOverlay;

pub use audit::AuditOverlay;
pub use cloud_form::{InviteOverlay, KeyCreateOverlay};
pub use connect::ConnectOverlay;
pub use context::ContextOverlay;
pub use context_verify::ContextVerifyOverlay;
pub use diff::DiffOverlay;
pub(crate) use directory::{DirectoryOverlay, DirectoryTab};
pub use dossier::DossierOverlay;
pub use evidence::EvidenceOverlay;
pub use exit_ramp::ExitRampOverlay;
pub use help::HelpOverlay;
pub use inbox::{ReviewOverlay, ReviewTab};
pub use mcps::McpsOverlay;
pub use memory::MemoryOverlay;
pub use mission::MissionOverlay;
pub use models::ModelsOverlay;
pub use onboarding::OnboardingOverlay;
pub use permissions::PermissionsOverlay;
pub use popover::PopoverOverlay;
pub use rewind::RewindOverlay;
pub use search::SearchOverlay;
pub use sessions::SessionsOverlay;
pub use teams::TeamsOverlay;
pub use transcript::TranscriptOverlay;

#[cfg(test)]
mod reachability {
    use super::*;
    use crate::tui::app::App;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// Every overlay the session can open. Kept as one list so a new surface
    /// has to be added here — and the test below then proves it can be closed.
    const ALL: &[OverlayKind] = &[
        OverlayKind::Activity,
        OverlayKind::Terminal,
        OverlayKind::Search,
        OverlayKind::Context,
        OverlayKind::Diff,
        OverlayKind::Rewind,
        OverlayKind::Sessions,
        OverlayKind::Models,
        OverlayKind::Mcps,
        OverlayKind::Permissions,
        OverlayKind::Help,
        OverlayKind::Feedback,
        OverlayKind::Issue,
        OverlayKind::Onboarding,
        OverlayKind::Connect,
        OverlayKind::Teams,
        OverlayKind::Organization,
        OverlayKind::KeyCreate,
        OverlayKind::Invite,
        OverlayKind::Deck,
        OverlayKind::Focus,
        OverlayKind::Trace,
        OverlayKind::Checkpoints,
        OverlayKind::Dreaming,
        OverlayKind::Inbox,
        OverlayKind::Mission,
        OverlayKind::Audit,
        OverlayKind::Memory,
        OverlayKind::Goal,
        OverlayKind::Plan,
        OverlayKind::Evidence,
        OverlayKind::Dossier,
        OverlayKind::Transcript,
        OverlayKind::ThemePicker,
        OverlayKind::Stats,
        OverlayKind::ContextVerify,
        OverlayKind::ExitRamp,
    ];

    #[test]
    fn every_overlay_opens_and_closes_from_the_keyboard() {
        let _guard = crate::tui::theme::palette_test_guard();
        // W13-15: a surface a keyboard cannot leave is a trap, and one it
        // cannot reach is invisible. Opening is `show` + `on_open` — the same
        // pair the host calls when it pushes the overlay.
        for &kind in ALL {
            let mut overlay = create_overlay(kind);
            let mut app = App::new("s", false);
            overlay.show();
            overlay.on_open(&mut app);
            assert!(overlay.is_visible(), "{kind:?} did not become visible");
            let action =
                overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
            assert!(
                matches!(action, OverlayAction::Close),
                "{kind:?} ignores Esc, so the keyboard cannot leave it"
            );
        }
    }

    #[test]
    fn every_overlay_survives_navigation_keys_before_anything_is_loaded() {
        let _guard = crate::tui::theme::palette_test_guard();
        // A key pressed on an empty list must not panic: several overlays load
        // their rows asynchronously, and the arrow is the first thing a person
        // presses while that is still in flight.
        for &kind in ALL {
            let mut overlay = create_overlay(kind);
            let mut app = App::new("s", false);
            overlay.show();
            for code in [KeyCode::Down, KeyCode::Up, KeyCode::PageDown, KeyCode::Home] {
                let _ = overlay.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &mut app);
            }
        }
    }

    #[test]
    fn every_overlay_draws_in_a_small_window() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let _guard = crate::tui::theme::palette_test_guard();
        // A size calculation that panics stops the whole program. The session
        // asks for at least 40x10, so start there.
        for &kind in ALL {
            for (width, height) in [(40, 10), (45, 16), (60, 11), (80, 24)] {
                let mut overlay = create_overlay(kind);
                let app = App::new("s", false);
                overlay.show();
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal
                    .draw(|frame| overlay.render(frame, frame.area(), &app))
                    .unwrap();
            }
        }
    }
}
