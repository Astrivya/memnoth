//! The session: one screen over the vault and the code graph.
//!
//! This is what `memnoth` opens with no verb. A plain question runs a model turn
//! when this machine is configured for one: the model gets the vault and the
//! code graph as read-only tools, and the transcript shows each lookup it made.
//! Without a key the same question is answered from the two stores locally, and
//! the screen says why — a fallback that looks like the model declining to
//! answer would be the worst of both.
//!
//! Four properties matter more than the layout:
//!
//! * **The terminal is always restored.** Raw mode and the alternate screen are
//!   entered only after the session file loads, and a guard leaves both on every
//!   exit path, including an error or a panic.
//! * **Slash commands are the CLI.** `/kg status` builds the same [`Verb`] that
//!   `memnoth kg status` parses, and dispatches through
//!   [`crate::commands::execute`] — one implementation, two doors.
//! * **A turn does not freeze the screen.** The model call runs on a thread and
//!   reports each tool call back over a channel, so the transcript fills in
//!   while the turn is in flight and ctrl-c still works. The session is written
//!   on the UI thread when the answer arrives, not by the worker.
//! * **A plain question still has an answer without a model.** The vault is
//!   searched first (facts with dates), then the graph (symbols with locations);
//!   `/search` asks for exactly that even when a model is configured.
//!
//! Nothing redraws on a timer while idle: the screen changes when a key is
//! pressed, a command finishes, or a turn reports. A TUI that re-queries SQLite
//! four times a second would be the most expensive thing in the process.
pub mod agents;
pub mod app;
pub mod commands;
pub mod graph_index;
pub mod home;
pub mod jobs;
pub mod keymap;
pub mod login;
pub mod markdown;
pub mod overlays;
pub mod panes;
pub mod perf;
pub mod rail;
pub mod slash;
pub mod surface;
pub mod syntax;
pub mod theme;
pub mod tool_card;
pub mod ui;
use crate::cli::{KgArgs, KgCommand, VaultArgs, VaultCommand, Verb};
use crate::context::AppContext;
use crate::output::{ellipsize, human_age, human_count};
use crate::provider::{self, Tools};
use crate::session::{SessionStore, validate_name};
use crate::tui::app::VerbDone;
use crate::tui::app::{
    App, Attention, EntryRole, Fact, Home, HomeState, Parsed, PendingConsent, PendingShell,
    SessionSwitch, Step, TasksCommand, TeamUpdate, ToolCard, combined_search_answer, display_path,
    parse_line,
};
use anyhow::{Context, Result};
use crossterm::cursor::Show;
use crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
    KeyboardEnhancementFlags, MouseButton, MouseEventKind, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use memnoth_engine::now_ms;
use memnoth_sandbox::profiles::{ProfileName, load_sandbox_config};
use memnoth_sandbox::rules::{RuleDecision, RuleSet, decide};
use memnoth_session::{Role, Session, TurnReceipt, WriteReceipt};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::{self, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};
#[cfg(test)]
mod tests;

include!("entry_1.rs");
include!("entry_2.rs");
include!("entry_3.rs");
include!("input_1.rs");
include!("input_2.rs");
include!("input_3.rs");
include!("misc_1.rs");
include!("misc_2.rs");
include!("misc_3.rs");
include!("render.rs");
include!("turn_1.rs");
include!("turn_2.rs");
include!("turn_3.rs");
