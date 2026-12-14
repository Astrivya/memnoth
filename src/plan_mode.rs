//! Wave-6 HA-21 — Plan-mode workflow core: `/plan` enters Plan read-only, and the
//! only way out is plan -> approve -> build.
//!
//! The gate is code, not prompt text:
//!
//! * [`enter_plan`] always lands in read-only [`Mode::Plan`], whatever the
//!   current mode string says — entering via `/plan` can never preserve a
//!   writable state.
//! * [`transition`] moves Plan -> Build only when `approved` is true. An
//!   unapproved transition stays in Plan, so a plan that was merely drafted
//!   (or whose approval never arrived) cannot become a build by accident.
//! * [`may_write`] is the single write gate: Plan is false, Build is true,
//!   and any unknown mode string fails closed to false. While in Plan the
//!   receipt also marks `chat_only: true` — the choice stays in chat and no
//!   source or plan write is permitted by the gate.
//!
//! Pure: no files, no terminal, no clock. Every function returns a receipt
//! carrying the settled mode and the gate's answer, so a caller can prove
//! the state from the receipt rather than from a prompt.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-plan-mode/1";

/// The two states of the plan workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Read-only: draft the plan in chat, write nothing.
    Plan,
    /// Writable: the plan was approved, so the change may be made.
    Build,
}

impl Mode {
    /// The stable lowercase word stored in receipts and config.
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Plan => "plan",
            Mode::Build => "build",
        }
    }

    /// Whether this mode may write. Plan may not; Build may.
    pub fn may_write(self) -> bool {
        matches!(self, Mode::Build)
    }

    /// Read a mode from a config value or a slash command.
    ///
    /// Matching is case-insensitive and ignores surrounding whitespace.
    /// Unknown words return `None`; callers settle them through the
    /// fail-closed default in [`transition`] and [`may_write`].
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "plan" => Some(Mode::Plan),
            "build" => Some(Mode::Build),
            _ => None,
        }
    }
}

/// Settle a mode string fail-closed: unknown words land in read-only Plan.
fn settle(mode: &str) -> Mode {
    Mode::parse(mode).unwrap_or(Mode::Plan)
}

/// Build the receipt every transition in this module reports.
fn receipt(previous_mode: Mode, mode: Mode, approved: bool) -> Value {
    json!({
        "schema": SCHEMA,
        "mode": mode.as_str(),
        "previous_mode": previous_mode.as_str(),
        "may_write": mode.may_write(),
        "read_only": !mode.may_write(),
        "chat_only": !mode.may_write(),
        "approved": approved,
        "transitioned": previous_mode != mode,
    })
}

/// Enter Plan: always land in read-only Plan.
///
/// `/plan` is an entry, not a toggle back to whatever came before, so
/// `current` is recorded as `previous_mode` and otherwise ignored — entering
/// from Build, Plan, an empty string or an unknown word all settle in Plan
/// with `may_write: false` and `chat_only: true`.
pub fn enter_plan(current: &str) -> Value {
    receipt(settle(current), Mode::Plan, false)
}

/// Move Plan -> Build, but only when the plan was approved.
///
/// `approved: false` leaves Plan untouched (read-only, chat-only): drafting
/// a plan is never itself the approval. A mode already in Build stays in
/// Build either way, and an unknown mode string settles fail-closed to Plan
/// before the approval is read.
pub fn transition(mode: &str, approved: bool) -> Value {
    let from = settle(mode);
    let to = if from == Mode::Plan && approved {
        Mode::Build
    } else {
        from
    };
    receipt(from, to, approved)
}

/// Whether `mode` may write: Build true, Plan false.
///
/// Unknown strings fail closed to false, matching the read-only default.
pub fn may_write(mode: &str) -> bool {
    Mode::parse(mode).is_some_and(Mode::may_write)
}

/// Read an optional string field, naming it in the error when mistyped.
fn string_field(args: &Value, field: &str) -> Result<Option<String>> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(|text| Some(text.to_string()))
            .ok_or_else(|| anyhow!("'{field}' is not a string")),
    }
}

/// Read an optional boolean field, naming it in the error when mistyped.
fn bool_field(args: &Value, field: &str) -> Result<Option<bool>> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_bool()
            .map(Some)
            .ok_or_else(|| anyhow!("'{field}' is not a boolean")),
    }
}

/// CLI-shaped entry point: dispatch on `action` over a JSON object.
///
/// * `"enter_plan"` (aliases `"enter"`, `"plan"`): enter read-only Plan from
///   `current` (falling back to `mode`, then `""`).
/// * `"transition"` (aliases `"approve"`, `"build"`): apply the approval
///   gate to `mode` (falling back to `current`) with `approved` (default
///   false).
/// * `"may_write"` (alias `"check"`): report the write gate for `mode`.
///
/// With no `action`, an object carrying `approved` is a transition and any
/// other object enters Plan. Mistyped fields and unknown actions are errors
/// naming the field, never a silently settled mode.
pub fn run(args: &Value) -> Result<Value> {
    let action = string_field(args, "action")?;
    let current = string_field(args, "current")?;
    let mode = string_field(args, "mode")?;
    let approved = bool_field(args, "approved")?;

    match action.as_deref() {
        Some("enter_plan" | "enter" | "plan") => Ok(enter_plan(
            current.as_deref().or(mode.as_deref()).unwrap_or(""),
        )),
        Some("transition" | "approve" | "build") => Ok(transition(
            mode.as_deref().or(current.as_deref()).unwrap_or(""),
            approved.unwrap_or(false),
        )),
        Some("may_write" | "check") => {
            let settled = settle(mode.as_deref().or(current.as_deref()).unwrap_or(""));
            Ok(receipt(settled, settled, approved.unwrap_or(false)))
        }
        Some(other) => Err(anyhow!(
            "unknown 'action' {other:?}; use enter_plan, transition or may_write"
        )),
        None => match approved {
            Some(approved) => Ok(transition(
                mode.as_deref().or(current.as_deref()).unwrap_or(""),
                approved,
            )),
            None => Ok(enter_plan(
                current.as_deref().or(mode.as_deref()).unwrap_or(""),
            )),
        },
    }
}
