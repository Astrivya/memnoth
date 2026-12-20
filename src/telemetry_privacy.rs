//! Wave-6 HA-42 telemetry privacy: default-off collection, an org/MDM/env
//! kill-switch that outranks consent, absolute-path redaction, and an honest
//! egress inventory.
//!
//! # Default off, explicit consent only
//!
//! [`allowed`] is the whole gate: `true` only when consent was explicitly
//! given *and* the kill-switch is off. Absent consent is refused consent —
//! first-run consent must arrive as a positive value from the caller, never
//! assumed from a missing setting.
//!
//! # Kill-switch precedence
//!
//! The kill-switch is one resolved boolean. Org policy, MDM profiles and the
//! environment are resolved by the caller into that boolean; when it is set,
//! consent cannot re-enable collection. This module reads no files, no
//! environment and no network — every input arrives as a value, so the gate
//! is testable without machine state.
//!
//! # Redaction and inventory
//!
//! [`redact_path`] never echoes an absolute path: anchored paths map to a
//! `workspace/<tail>` id and relative paths pass through with `/` separators.
//! [`inventory`] lists egress endpoints exactly as supplied — nothing
//! invented, nothing hidden — so the disclosure matches the caller's list.
//! [`run`] builds every receipt from these helpers; raw paths and unlisted
//! endpoints cannot leak into a receipt because no receipt field carries them.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag for the receipt this module writes.
pub const SCHEMA: &str = "mn-telemetry-privacy/1";

/// Whether telemetry collection may proceed.
///
/// Default-off and fail-closed: only an explicit consent with no kill-switch
/// allows collection. The kill-switch (org policy, MDM, or environment, as
/// resolved by the caller) outranks consent in every combination.
pub const fn allowed(kill_switch: bool, consented: bool) -> bool {
    consented && !kill_switch
}

/// Map `path` to a safe workspace-relative id.
///
/// Absolute paths (POSIX, drive-letter, UNC-style, or `~`-anchored) never
/// appear in the output: they become `workspace/<last two components>`.
/// Relative paths pass through with `/` separators and any leading `./`
/// removed. An empty path stays empty.
pub fn redact_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let normalized = trimmed.replace('\\', "/");
    if !is_absolute(&normalized) {
        return normalized
            .strip_prefix("./")
            .unwrap_or(&normalized)
            .to_string();
    }
    let mut parts: Vec<&str> = normalized
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    if matches!(parts.first(), Some(part) if part.len() == 2 && part.ends_with(':')) {
        parts.remove(0);
    }
    if parts.first() == Some(&"~") {
        parts.remove(0);
    }
    let tail: Vec<&str> = parts.iter().rev().take(2).rev().copied().collect();
    if tail.is_empty() {
        "workspace".to_string()
    } else {
        format!("workspace/{}", tail.join("/"))
    }
}

/// Map a local workspace root to a safe label for telemetry.
///
/// Unlike [`redact_path`], which keeps the last two components of a path, a
/// workspace root keeps only its final component: `C:\Users\alice\project`
/// becomes `workspace/project`, never `workspace/alice/project`. Inputs that
/// are already labels are idempotent.
pub fn redact_workspace(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let normalized = trimmed.replace('\\', "/");
    let basename = normalized
        .split('/')
        .filter(|segment| !segment.is_empty())
        .next_back()
        .filter(|segment| !matches!(*segment, "." | ".." | "~") && !segment.ends_with(':'));
    match basename {
        Some(name) => {
            let cleaned: String = name
                .chars()
                .filter(|ch| !ch.is_control())
                .take(80)
                .collect();
            if cleaned.is_empty() {
                "workspace".to_string()
            } else {
                format!("workspace/{cleaned}")
            }
        }
        None => "workspace".to_string(),
    }
}

/// Whether a `/`-normalized path is anchored outside the workspace.
fn is_absolute(path: &str) -> bool {
    if path.starts_with('/') || path.starts_with('~') {
        return true;
    }
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// The egress inventory: the endpoints exactly as supplied, in order.
///
/// Nothing is added, removed or rewritten. An empty input is an honest empty
/// inventory, not a fabricated default list.
pub fn inventory(endpoints: &[String]) -> Vec<String> {
    endpoints.to_vec()
}

/// The operations a receipt call can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Decide whether collection may proceed.
    Check,
    /// Redact one path to its workspace-relative id.
    Redact,
    /// List the declared egress endpoints as given.
    Inventory,
}

impl Action {
    /// Every action, in wire order.
    pub const ALL: [Action; 3] = [Action::Check, Action::Redact, Action::Inventory];

    /// The stable wire label used in receipts.
    pub const fn as_str(self) -> &'static str {
        match self {
            Action::Check => "check",
            Action::Redact => "redact",
            Action::Inventory => "inventory",
        }
    }

    /// Parse a wire label. An unknown label is not guessed at.
    pub fn parse(label: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|action| action.as_str() == label)
    }
}

/// What one call asks for, as a JSON object:
///
/// - `action`: one of `check`, `redact`, `inventory` (default `check`).
/// - `kill_switch`: the resolved org/MDM/env kill-switch (default `false`).
/// - `consented`: explicit first-run consent (default `false` — off).
/// - `path`: required by `redact`; only its redacted form is reported.
/// - `endpoints`: array of strings for `inventory`, listed as given.
///
/// Any other field — including a raw absolute path — is ignored and never
/// echoed.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("a telemetry-privacy call needs a JSON object");
    }
    let action_label = match input.get("action") {
        None | Some(Value::Null) => "check",
        Some(Value::String(label)) => label.as_str(),
        Some(_) => bail!("`action` must be a string"),
    };
    let action = Action::parse(action_label)
        .ok_or_else(|| anyhow!("unknown telemetry-privacy action `{action_label}`"))?;
    let kill_switch = bool_field(input, "kill_switch")?;
    let consented = bool_field(input, "consented")?;
    let is_allowed = allowed(kill_switch, consented);
    let reason = if kill_switch {
        "kill_switch"
    } else if consented {
        "consented"
    } else {
        "no_consent"
    };
    match action {
        Action::Check => Ok(json!({
            "schema": SCHEMA,
            "action": action.as_str(),
            "kill_switch": kill_switch,
            "consented": consented,
            "allowed": is_allowed,
            "reason": reason,
        })),
        Action::Redact => {
            let path = required_str(input, "path")?;
            Ok(json!({
                "schema": SCHEMA,
                "action": action.as_str(),
                "kill_switch": kill_switch,
                "consented": consented,
                "allowed": is_allowed,
                "reason": reason,
                "redacted_path": redact_path(path),
            }))
        }
        Action::Inventory => {
            let endpoints = parse_endpoints(input)?;
            let listed: Vec<Value> = endpoints.iter().map(|e| Value::String(e.clone())).collect();
            Ok(json!({
                "schema": SCHEMA,
                "action": action.as_str(),
                "kill_switch": kill_switch,
                "consented": consented,
                "allowed": is_allowed,
                "reason": reason,
                "endpoint_count": endpoints.len(),
                "endpoints": listed,
            }))
        }
    }
}

/// An optional bool field, defaulting to `false` when absent.
fn bool_field(obj: &Value, key: &str) -> Result<bool> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => bail!("`{key}` must be a bool"),
    }
}

/// A required string field.
fn required_str<'a>(obj: &'a Value, key: &str) -> Result<&'a str> {
    match obj.get(key) {
        Some(Value::String(value)) => Ok(value.as_str()),
        _ => bail!("a `{key}` string is required"),
    }
}

/// The declared endpoints, as given. A malformed entry fails the call; an
/// absent array means no declared endpoints.
fn parse_endpoints(input: &Value) -> Result<Vec<String>> {
    let entries = match input.get("endpoints") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(entries)) => entries,
        Some(_) => bail!("`endpoints` must be an array of strings"),
    };
    entries
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| anyhow!("each endpoint must be a string"))
        })
        .collect()
}
