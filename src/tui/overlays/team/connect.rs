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
#[cfg(test)]
mod tests;

include!("connect/core.rs");
include!("connect/overlay_impl.rs");
