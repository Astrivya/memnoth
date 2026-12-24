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

use crate::connect::{
    ProviderInfo, get_provider_key, known_providers, probe_provider, stored_provider_keys,
};
use crate::context::{AppContext, OnboardingRecord};
use crate::tui::app::{App, ProviderTestResult};
use crate::tui::overlays::provider_key::{KeyForm, KeyInput};
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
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
#[cfg(test)]
mod tests;

include!("onboarding/actions.rs");
include!("onboarding/core_1.rs");
include!("onboarding/core_2.rs");
include!("onboarding/overlay_impl.rs");
include!("onboarding/view.rs");
