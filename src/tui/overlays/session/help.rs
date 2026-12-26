//! Help overlay: contextual keybinding reference and command documentation.

use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::{Tokens, tokens};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use memnoth_ui::keybindings::{KeyBinding, KeyBindingGroup, KeyBindingHelp, default_memnoth_help};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Tabs};
#[derive(Debug, Default)]
pub struct HelpOverlay {
    visible: bool,
    tabs: Vec<HelpTab>,
    active_tab: usize,
    global_help: KeyBindingHelp,
    selected: usize,
    list_state: ListState,
    search_mode: bool,
    search_query: String,
    search_cursor: usize,
    filtered_bindings: Vec<(usize, usize, KeyBinding)>, // (group_idx, binding_idx, binding)
    /// A command to land on when the overlay next opens (`/help <command>`).
    /// `show` consumes it, so a later plain `/help` starts at the top again.
    pending_query: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelpTab {
    Global,
    Overlays,
    Commands,
    Shortcuts,
}
/// Every overlay kind, for the Overlays tab in `build_overlay_help`.
const OVERLAY_KINDS: &[OverlayKind] = &[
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
    OverlayKind::Questions,
    OverlayKind::Vault,
    OverlayKind::Memory,
    OverlayKind::Help,
    OverlayKind::Feedback,
    OverlayKind::Issue,
    OverlayKind::Onboarding,
    OverlayKind::Connect,
    OverlayKind::Teams,
    OverlayKind::Organization,
    OverlayKind::KeyCreate,
    OverlayKind::Invite,
    OverlayKind::Popover,
    OverlayKind::Deck,
    OverlayKind::Focus,
    OverlayKind::Trace,
    OverlayKind::Checkpoints,
    OverlayKind::Dreaming,
    OverlayKind::Inbox,
    OverlayKind::Mission,
    OverlayKind::Audit,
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
#[cfg(test)]
mod tests;

include!("help/actions.rs");
include!("help/core.rs");
include!("help/overlay_impl.rs");
include!("help/view.rs");
