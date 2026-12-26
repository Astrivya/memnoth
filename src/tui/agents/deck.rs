//! Agent Deck overlay: `Alt+A`. Roster of child agents, inspector,
//! attention inbox, flat/tree toggle, costs, context, lineage.
//!
//! `/agents` stays the definition library and does not become the live
//! roster — the deck is the live roster.

use crate::tui::agents::{AgentStatus, ChildInfo, detail_view, steer_composer};
use crate::tui::app::{App, EntryRole};
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use detail_view::DetailPage;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};
use steer_composer::SteerComposer;
/// Sentence-case section labels in the inspector. Keeping the list here means a
/// new section is styled exactly like every other one, under every theme.
const INSPECTOR_HEADINGS: &[&str] = &[
    "Task",
    "Current",
    "Usage",
    "Lineage",
    "Failure",
    "Output",
    "Recent activity",
    "Inspect",
];
/// Section labels on the full-screen detail pages. They get the same quiet
/// treatment as the inspector, so moving between the two never changes the
/// visual grammar.
const DETAIL_HEADINGS: &[&str] = &["Assignment", "Now", "Work produced", "Result"];
/// Which list the cursor is on: the roster, or the attention inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Roster,
    Inbox,
}
#[derive(Debug, Default)]
struct AttentionFilterCache {
    query: String,
    revision: Option<u64>,
    source_indexes: Vec<usize>,
    #[cfg(test)]
    rebuilds: usize,
}
/// The agent deck: one child per row, with status glyph and task.
#[derive(Debug)]
pub struct AgentDeck {
    visible: bool,
    children: Vec<ChildInfo>,
    /// Owned indexes into `children` in the current flat/tree order.
    order: Vec<usize>,
    /// Filtered positions into `order`; navigation and render do not rebuild
    /// or allocate a complete roster on every frame.
    filtered_order: Vec<usize>,
    selected: usize,
    /// Tree order (parents first, indented) versus spawn order.
    tree_view: bool,
    /// Case-insensitive filter over role, task, run ID and model.
    query: String,
    /// The `/` filter field currently owns keyboard input.
    searching: bool,
    /// Selection snapshot taken when search opened, restored by its Esc:
    /// leaving a search must land back on the run you were reading, not row 0.
    pre_search_id: Option<String>,
    pre_search_selected: usize,
    pre_search_inbox: usize,
    /// Case-insensitive filter over the source-backed attention request fields.
    inbox_query: String,
    attention_filter: AttentionFilterCache,
    mode: Mode,
    inbox_selected: usize,
    inbox_selected_id: Option<String>,
    /// Peaked detail (log tail or receipt) shown in the inspector.
    peeked: Option<String>,
    /// A full-screen, read-only run detail page over the roster.
    detail_open: bool,
    detail_run_id: Option<String>,
    detail_page: DetailPage,
    detail_scroll: usize,
    /// Scroll offset for the always-visible inspector rail, in wrapped rows.
    inspector_scroll: usize,
    inspector_max_scroll: usize,
    inspector_viewport: usize,
    /// Run whose inspector was last drawn, so selection changes reset scroll.
    inspector_run_id: Option<String>,
    /// The steer composer, opened with `s` for the selected run.
    steer: SteerComposer,
    steer_open: bool,
    /// Honest feedback after an allow-once or deny decision.
    review_notice: Option<String>,
    /// Screen row to filtered-roster index from the last draw, so a click opens
    /// exactly the run under the pointer.
    row_hits: Vec<(u16, usize)>,
}
#[cfg(test)]
mod tests;

include!("deck/actions.rs");
include!("deck/core.rs");
include!("deck/overlay_impl_1.rs");
include!("deck/overlay_impl_2.rs");
include!("deck/view.rs");
