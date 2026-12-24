//! Drawing. No state decisions live here beyond the scroll clamp.
//!
//! The transcript is windowed by visual line, not by widget scroll: [`crate::tui::app`]
//! already wraps, so the first visible line is exact and the last page is not an
//! estimate. The only mutation this module performs is writing the measured
//! viewport back into the app, which is what makes `PgUp`/`PgDn` move a screen.

use crate::output::ellipsize;
use crate::tui::app::{App, DetailTarget, EntryRole, Home, MentionRow};
use crate::tui::slash::Row;
use crate::tui::theme::{mode_signal, tokens};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap,
};
#[cfg(test)]
mod tests;

include!("chrome_1.rs");
include!("chrome_2.rs");
include!("misc.rs");
include!("rail.rs");
include!("transcript_1.rs");
include!("transcript_2.rs");
