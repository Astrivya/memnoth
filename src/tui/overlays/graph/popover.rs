//! The answer window: a verb's rows in a window you can walk, with the buttons
//! that act on them.
//!
//! A table printed into the transcript is a dead end. Reading `/keys list` meant
//! scrolling prose, retyping an id, and hoping the id was the one you meant; the
//! palette had already solved that shape of problem — a filterable list whose
//! selected row does something — so the answers that are *lists of things* use
//! it too.
//!
//! Two rules keep the window honest:
//!
//! * It renders data the verb already returned (`Outcome::data`), never a second
//!   fetch. One implementation, two renderings: the text a pipe gets and the
//!   window a person gets cannot drift, because they are the same answer.
//! * A button exists only when there is a command behind it. Nothing here is a
//!   decorative chip: each key either runs a `/verb` line, opens the console, or
//!   closes the window.

use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use serde_json::Value;
/// What a key in the window does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopoverAction {
    /// Put this line in the prompt and run it, exactly as if it were typed.
    Run(String),
    /// Open a URL in the browser.
    Open(String),
}
/// One line of the window.
#[derive(Debug, Clone)]
pub struct PopoverRow {
    /// The thing itself: a team, a key, a reference.
    pub title: String,
    /// The facts beside it, already formatted by the caller.
    pub detail: String,
    /// A label drawn as a chip — `call`, `mention`, `revoked`.
    pub tag: Option<String>,
    /// What Enter does on this row. `None` draws the footer button as disabled.
    pub action: Option<PopoverAction>,
    /// Explicit row-scoped action, separate from Enter's inspect behavior.
    pub shortcut: Option<PopoverButton>,
    /// A section divider: drawn, never selected, never acted on.
    pub header: bool,
}
/// A button in the footer: a key, a label, and the thing it does.
#[derive(Debug, Clone)]
pub struct PopoverButton {
    pub key: char,
    pub label: String,
    pub action: PopoverAction,
}
/// Everything the window draws, built from one verb's answer.
#[derive(Debug, Clone, Default)]
pub struct PopoverSpec {
    /// The heading: what this is.
    pub title: String,
    /// The line under it: where it came from.
    pub subtitle: String,
    pub rows: Vec<PopoverRow>,
    pub buttons: Vec<PopoverButton>,
    /// Shown under the list — a count, or why a list is short.
    pub note: Option<String>,
}
/// The window.
#[derive(Debug)]
pub struct PopoverOverlay {
    visible: bool,
    spec: PopoverSpec,
    selected: usize,
    scroll: usize,
    /// How many rows the window last drew. A key can only keep the selection
    /// inside the rows it can see if it knows how many there were.
    viewport: usize,
    /// What the last key did, so a key that cannot act says so instead of
    /// doing nothing at all.
    status: Option<String>,
}
/* --------------------------------- specs ---------------------------------- */
#[cfg(test)]
mod tests;

include!("popover/actions.rs");
include!("popover/core.rs");
include!("popover/overlay_impl.rs");
include!("popover/view.rs");
