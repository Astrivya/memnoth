//! Work — one ranked surface for everything this session started or can start.
//!
//! Runs and commands share a single list ordered by what needs the person most:
//! waiting-on-you first, then live work, then history. `1/2/3` narrows the same
//! surface to runs or commands without changing screens — a filter, not a tab.
//! The vocabulary is Memnoth's own (`delegate`, `run`, `job`, `worktree`), not
//! a borrowed category taxonomy.

use crate::output::ellipsize;
use crate::tui::agents::{self, AgentStatus};
use crate::tui::app::{App, EntryRole};
use crate::tui::jobs::JobStatus;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::{Tokens, tokens};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use std::path::Path;
use std::process::Command;
const FILTERS: [WorkFilter; 3] = [WorkFilter::All, WorkFilter::Runs, WorkFilter::Commands];
/// Rows the Work panel takes when docked in the composer's place. The transcript
/// above keeps the rest of the frame; Up restores the composer.
pub const DOCKED_HEIGHT: u16 = 14;
/// Never dock into fewer rows: the filter row, list, detail and footer all need
/// room or the panel becomes unreadable.
pub const MIN_DOCKED_HEIGHT: u16 = 9;
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum WorkFilter {
    #[default]
    All,
    Runs,
    Commands,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkKind {
    Run,
    Command,
    Action,
}
#[derive(Debug, Clone)]
enum RowAction {
    Run(String),
    Job(String),
    Tool(String),
    Delegate,
    RunCommand,
}
#[derive(Debug, Clone)]
struct WorkRow {
    kind: WorkKind,
    /// The literal state word, always drawn as text.
    state: String,
    /// Primary label (task or command).
    title: String,
    /// Supporting detail: model, cwd, exit, tail — drawn muted.
    detail: String,
    /// Optional trailing badge (unread mark, exit code).
    badge: String,
    /// Urgency key for the single ranked list.
    rank: String,
    /// Tree indentation for child runs.
    depth: usize,
    action: RowAction,
}
#[derive(Debug, Default)]
pub(crate) struct ActivityOverlay {
    visible: bool,
    filter: WorkFilter,
    selected: usize,
    query: String,
    notice: Option<String>,
}
#[cfg(test)]
mod tests;

include!("activity/actions.rs");
include!("activity/core.rs");
include!("activity/overlay_impl.rs");
include!("activity/view.rs");
