//! Minting a key and inviting someone: the two answers that must not become a
//! file.
//!
//! Every other verb prints into the transcript, and the transcript is written to
//! the session on disk. That is the right default — a record of the work — and it
//! is exactly wrong for the two responses that carry a credential once: `POST
//! /api/v1/api-keys` returns the only copy of a key's secret, and
//! `POST /api/v1/orgs/invites` returns the only copy of an invite's link and
//! code. `/keys create` and `/org invite` were therefore refused inside a
//! session and sent to a shell.
//!
//! This is the screen that replaces the refusal: a form, a submit on a worker
//! thread, and a result that lives in this overlay and nowhere else. Closing it
//! with `esc` is what forgets the secret — `hide` drops it — and the only line
//! that reaches the transcript names the key's prefix, which is not a credential.
//!
//! The request shapes and defaults are the server's, not this screen's: an empty
//! field is sent as `None` so the control plane applies its own default, because
//! a form that quietly substitutes `write` mints authority nobody asked for.

use crate::context::AppContext;
use crate::output::ellipsize;
use crate::tui::app::{App, EntryRole};
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::{Tokens, tokens};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use memnoth_cloud_client::CreateKeyRequest;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use std::sync::mpsc::{self, Receiver, TryRecvError};
/// Where a form is: being filled in, waiting on the server, or holding an answer
/// that must not be written down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Form,
    Working,
    Done,
}
/// The labels and the visual fields, shared by both screens.
///
/// Two forms with the same focus, caret and paste behaviour are one form; only
/// the labels, the validation and the call behind `enter` differ.
#[derive(Debug)]
struct Form {
    labels: &'static [&'static str],
    placeholders: &'static [&'static str],
    values: Vec<String>,
    focus: usize,
}
/// A posted key, in the form this screen displays it.
#[derive(Debug, Clone)]
struct KeyDone {
    id: String,
    name: String,
    prefix: String,
    scope: String,
    project_id: Option<String>,
    expires_at: Option<String>,
    /// The secret. Held here and nowhere else, and dropped by `hide`.
    token: String,
}
/// A created invite, in the form this screen displays it.
#[derive(Debug, Clone)]
struct InviteDone {
    email: String,
    role: String,
    expires_at: String,
    link: Option<String>,
    code: String,
    email_sent: bool,
    email_error: Option<String>,
}
/// `/keys create` — the form, and the one box the secret ever appears in.
#[derive(Debug)]
pub struct KeyCreateOverlay {
    visible: bool,
    form: Form,
    stage: Stage,
    /// A refusal to show under the fields: validation, or the server's answer.
    note: Option<String>,
    /// The invocation's paths and credentials, copied from the app on open so
    /// the submit thread owns what it needs. `None` in a test.
    ctx: Option<AppContext>,
    /// The answer in flight. Drained by `on_tick`, never by `render`.
    pending: Option<Receiver<Result<KeyDone, String>>>,
    done: Option<KeyDone>,
}
const KEY_LABELS: &[&str] = &["name", "scope", "project", "expires"];
const KEY_PLACEHOLDERS: &[&str] = &[
    "optional label, e.g. laptop",
    "optional: read, write or admin",
    "optional project id",
    "optional days (e.g. 30), or never",
];
/// `/org invite` — the same screen for the link and the code.
#[derive(Debug)]
pub struct InviteOverlay {
    visible: bool,
    form: Form,
    stage: Stage,
    note: Option<String>,
    ctx: Option<AppContext>,
    pending: Option<Receiver<Result<InviteDone, String>>>,
    done: Option<InviteDone>,
}
const INVITE_LABELS: &[&str] = &["email", "role"];
const INVITE_PLACEHOLDERS: &[&str] = &["their address", "optional: admin or member"];
/* --------------------------------- drawing --------------------------------- */
/* ---------------------------------- key ----------------------------------- */
/* --------------------------------- invite --------------------------------- */
#[cfg(test)]
mod tests;

include!("cloud_form/actions.rs");
include!("cloud_form/core.rs");
include!("cloud_form/overlay_impl.rs");
include!("cloud_form/view.rs");
