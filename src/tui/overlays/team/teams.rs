//! `/teams`: browse the current org's teams and inspect read-only details.
//!
//! Opening a row fetches its authorized detail asynchronously; it does not
//! change team, project, or organization assignment.
//!
//! The list is a request, so it is read on a worker thread and drained in
//! `on_tick`, exactly like the model browser. A synchronous fetch here freezes
//! the frame for the length of the timeout, which is how `/stats` came to look
//! like a hang.
//!
//! Keys:
//!   /          enter filter mode; a bare letter is a verb, not filter text
//!   ↑/↓        move            pgup/pgdn, home/end  travel
//!   enter      inspect the selected team's members and projects
//!   n / j      create a team / join with an invite code
//!   b / p      shared board / live presence
//!   y / o      copy the selected id / open it in the console
//!   s / S      change sort key / reverse direction
//!   ctrl+r     read the list again
//!   esc        close

use crate::tui::overlays::directory::{self, DirectoryTab};
use crate::tui::theme::tokens;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table, TableState, Wrap};
use std::sync::mpsc::{self, Receiver};
/// What the worker thread answers: the team list, and whether more pages exist.
type TeamsReply = Result<(Vec<Team>, bool), String>;
type TeamDetailReply = Result<TeamDetail, String>;
use crate::context::AppContext;
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use memnoth_cloud_client::{Team, TeamDetail, TeamsResponse};
use serde_json::Value;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TeamSort {
    Name,
    Members,
    Projects,
}
/// What is known about the org's teams at this instant.
#[derive(Debug)]
enum Loaded {
    /// The request is in flight.
    Loading,
    Ready(Vec<Team>),
    /// The reason it could not be read, as the client worded it.
    Failed(String),
}
#[derive(Debug)]
enum DetailLoaded {
    Loading,
    Ready(TeamDetail),
    Failed(String),
}
/// The picker.
#[derive(Debug)]
pub struct TeamsOverlay {
    visible: bool,
    /// The invocation's paths and credentials, copied from the app on open: the
    /// worker thread needs an owned context, and a context is cheap to clone.
    ctx: Option<AppContext>,
    loaded: Loaded,
    /// Where the worker's answer lands. `None` once it has arrived, so a frame
    /// cannot drain one reply twice.
    rx: Option<Receiver<TeamsReply>>,
    /// Whether the org is a demo tenant, which the header says out loud.
    demo: bool,
    /// What was typed to narrow the list; empty lists every team.
    filter: String,
    /// `/` is open: letters type instead of acting.
    filtering: bool,
    /// Index into the *filtered* list, never into the loaded one.
    selected: usize,
    sort: TeamSort,
    sort_desc: bool,
    sort_note: Option<String>,
    detail: Option<DetailLoaded>,
    detail_rx: Option<Receiver<TeamDetailReply>>,
    detail_scroll: u16,
    /// Board or presence, shown inside the team card instead of a command.
    panel: Option<PanelKind>,
    panel_body: Option<String>,
    panel_error: Option<String>,
    panel_rx: Option<Receiver<Result<String, String>>>,
    panel_scroll: u16,
    /// Where the last frame put the rows, for click-to-select.
    list_area: Option<Rect>,
    /// First visible row, as the table scrolled itself to keep the selection.
    list_offset: usize,
}
/// The two local coordination views that belong beside a team's members.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelKind {
    Board,
    Presence,
}
#[cfg(test)]
mod tests;

include!("teams/core.rs");
include!("teams/overlay_impl.rs");
include!("teams/view.rs");
