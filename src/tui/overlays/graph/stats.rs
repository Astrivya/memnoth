//! `/stats` — the machine's memory, graph, MCP activity and history on one
//! page.
//!
//! The shape follows the question a developer actually asks of a stats screen:
//! *how much have I done, when did I do it, what did it cost me in memory, and
//! is anything drifting?* The first tab is a poster; the other tabs are the
//! evidence behind it.
//!
//! Five rules keep it honest:
//!
//! * Every number is read from a file that already exists. Nothing is fetched,
//!   nothing is estimated, and a missing section says it is missing.
//! * The heatmap's cell is `messages + MCP calls`, both counts of recorded
//!   events. Edits, checkpoints, tokens and cost get their own rows; they are
//!   never folded into a score.
//! * A day with no evidence is drawn as an empty day, and a day that has not
//!   happened yet is blank rather than zero.
//! * Cost is the sum of receipts that carried a price, and the page says how
//!   many turns that covers.
//! * The page is keyboard-first: `tab` moves, arrows walk days, `w` changes the
//!   window, `r` re-reads the files.

use crate::stats::{self, DayActivity, Snapshot};
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::{Tokens, tokens};
use chrono::Datelike;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
const BOLD: Modifier = Modifier::BOLD;
const WEEKDAYS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];
const RANGES: [usize; 3] = [12, 26, 52];
/// The page's five questions. The order is the order of the tab bar and the
/// number keys, and nothing else reorders them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Activity,
    Memory,
    Mcp,
    Sessions,
}
#[derive(Debug)]
pub(crate) struct StatsOverlay {
    visible: bool,
    snapshot: Snapshot,
    tab: Tab,
    /// Preferred heatmap width in weeks. Drawing clamps it to the window.
    weeks: usize,
    /// The selected day, as days since 1970-01-01 in local time.
    cursor: i64,
}
#[cfg(test)]
mod tests;

include!("stats/actions.rs");
include!("stats/core_1.rs");
include!("stats/core_2.rs");
include!("stats/core_3.rs");
include!("stats/overlay_impl.rs");
include!("stats/view.rs");
