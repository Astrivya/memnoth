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
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Cell, HighlightSpacing, Paragraph, Row, Table, TableState};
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
    /// Kept for the source line in the header; the row no longer repeats it.
    pub live: bool,
    pub connected: bool,
    /// Lowercase fields the search sees, built once so typing does not rebuild
    /// the strings per row per keystroke. Apart from id, label and provider this
    /// holds derived aliases (the tail of a gateway id, a separator-free id)
    /// and capability tags, so a person who knows only part of a name, a
    /// provider, or a capability still finds the row.
    search_fields: Vec<String>,
}
/// Score bands. The gaps are wide enough that a weak token on one row cannot
/// outrank a row where every token landed strongly. Lower is better.
///
/// Exact (a whole field or word) beats prefix, which beats a mid-word
/// substring, which beats an ordered subsequence, which beats a one-character
/// typo. Verbatim hits always win, and the typo band — the one that can
/// surprise — is the last resort, never the first thing offered.
const SCORE_EXACT: u32 = 0;
const SCORE_PREFIX: u32 = 64;
const SCORE_SUBSTRING: u32 = 128;
const SCORE_SUBSEQUENCE: u32 = 1024;
const SCORE_TYPO: u32 = 2048;
/// Which tab is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    Connected,
    Favorites,
    Reasoning,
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
    /// Each tab's x range on the tab line, so a click lands on the tab its
    /// label covers rather than on an equal quarter of the row.
    tab_zones: Vec<(u16, u16, Tab)>,
    favorites: Vec<String>,
    /// Effort chosen per model id, seeded from the config for the current one.
    efforts: std::collections::BTreeMap<String, String>,
    sort: SortField,
    descending: bool,
    provider_filter: Option<String>,
    compare: Option<usize>,
    /// First visible compare-popup line; arrows scroll it while it is up.
    compare_scroll: usize,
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
/// The columns one table width can afford.
///
/// Rather than asking for every column and letting ratatui squeeze them — the
/// cause of a real header reading `pr ct $in $o re st` — the plan drops
/// optional columns in priority order (context, then price, then effort) and
/// guarantees the name at least 18 cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Columns {
    mark: u16,
    name: u16,
    context: Option<u16>,
    price: Option<u16>,
    effort: Option<u16>,
    status: u16,
}
#[cfg(test)]
mod tests;

include!("models/actions.rs");
include!("models/core_1.rs");
include!("models/core_2.rs");
include!("models/core_3.rs");
include!("models/overlay_impl.rs");
include!("models/view.rs");
