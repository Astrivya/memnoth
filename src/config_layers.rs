//! Wave-6 HA-04 — cli-config-profiles layering core.
//!
//! One choice (a profile name) can arrive from four layers. This module is
//! the single place that decides which layer wins, so every caller reads
//! the same answer:
//!
//! 1. `env` — the process environment. Wins whenever it is present.
//! 2. `project` — the working folder's saved choice. Applies **only when
//!    the folder is trusted**: a cloned folder must not steer the profile
//!    merely by being the working directory.
//! 3. `user` — the saved user-level choice.
//! 4. `default` — [`DEFAULT_VALUE`].
//!
//! A value that is empty or all whitespace counts as unset and falls
//! through to the next layer. Names are trimmed; layering output is the
//! trimmed name, or [`DEFAULT_VALUE`] for the fallback arm.
//!
//! An untrusted project value is never eligible. When one is present it
//! is named in the receipt's `skipped_layers` (and in [`explain`]) so the
//! refusal is visible instead of silent.
//!
//! Saving is modelled as value logic only: [`atomic_save`] either
//! replaces the current value whole or retains it whole — never a
//! partial merge. The on-disk temp-file-plus-rename dance stays with the
//! caller that owns the file.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Declared schema of the layering receipt document.
pub const SCHEMA: &str = "mn-config-layers/1";

/// Value used when no layer names one.
pub const DEFAULT_VALUE: &str = "default";

/// The layer value, trimmed, when it names one.
fn present(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|trimmed| !trimmed.is_empty())
}

/// Whether a present project value was refused by the trust gate.
fn project_skipped(project: Option<&str>, project_trusted: bool) -> bool {
    present(project).is_some() && !project_trusted
}

/// Name of the winning layer for these inputs.
fn winning_layer(
    env: Option<&str>,
    project: Option<&str>,
    project_trusted: bool,
    user: Option<&str>,
) -> &'static str {
    if present(env).is_some() {
        "env"
    } else if project_trusted && present(project).is_some() {
        "project"
    } else if present(user).is_some() {
        "user"
    } else {
        "default"
    }
}

/// Pick the effective profile name: env wins, else a trusted project,
/// else the user layer, else [`DEFAULT_VALUE`]. Blank values count as
/// unset at every layer.
pub fn resolve(
    env: Option<&str>,
    project: Option<&str>,
    project_trusted: bool,
    user: Option<&str>,
) -> String {
    match winning_layer(env, project, project_trusted, user) {
        "env" => present(env).unwrap_or(DEFAULT_VALUE).to_string(),
        "project" => present(project).unwrap_or(DEFAULT_VALUE).to_string(),
        "user" => present(user).unwrap_or(DEFAULT_VALUE).to_string(),
        _ => DEFAULT_VALUE.to_string(),
    }
}

/// One line naming the winning layer and the resolved value, e.g.
/// `layer=user value=work skipped=project (untrusted)` when a present
/// project value was refused by the trust gate.
pub fn explain(
    env: Option<&str>,
    project: Option<&str>,
    project_trusted: bool,
    user: Option<&str>,
) -> String {
    let layer = winning_layer(env, project, project_trusted, user);
    let value = resolve(env, project, project_trusted, user);
    let mut text = format!("layer={layer} value={value}");
    if project_skipped(project, project_trusted) {
        text.push_str(" skipped=project (untrusted)");
    }
    text
}

/// Atomic-save semantics as value logic: a present, non-blank `next`
/// replaces `current` whole (trimmed); anything else retains `current`
/// whole. There is no state in which part of the old value and part of
/// the new one are visible at once.
pub fn atomic_save(current: &str, next: Option<&str>) -> String {
    present(next)
        .or_else(|| present(Some(current)))
        .unwrap_or(DEFAULT_VALUE)
        .to_string()
}

/// CLI-shaped entry point: read `env`, `project`, `project_trusted`,
/// `user` and the optional `save_next` from a JSON object, resolve the
/// profile name and return the receipt. Absent or `null` layers count as
/// unset and a missing `project_trusted` counts as false; a field of the
/// wrong type is an error rather than a guess.
pub fn run(args: &Value) -> Result<Value> {
    let env = optional_text(args, "env")?;
    let project = optional_text(args, "project")?;
    let project_trusted = optional_bool(args, "project_trusted")?;
    let user = optional_text(args, "user")?;
    let save_next = optional_text(args, "save_next")?;

    let value = resolve(
        env.as_deref(),
        project.as_deref(),
        project_trusted,
        user.as_deref(),
    );
    let skipped_layers: Vec<&str> = if project_skipped(project.as_deref(), project_trusted) {
        vec!["project"]
    } else {
        Vec::new()
    };
    let saved_value = atomic_save(&value, save_next.as_deref());

    Ok(json!({
        "schema": SCHEMA,
        "value": value,
        "winning_layer": winning_layer(
            env.as_deref(),
            project.as_deref(),
            project_trusted,
            user.as_deref(),
        ),
        "skipped_layers": skipped_layers,
        "project_trusted": project_trusted,
        "env": present(env.as_deref()),
        "project": present(project.as_deref()),
        "user": present(user.as_deref()),
        "saved_value": saved_value,
        "save_applied": present(save_next.as_deref()).is_some(),
        "explanation": explain(
            env.as_deref(),
            project.as_deref(),
            project_trusted,
            user.as_deref(),
        ),
    }))
}

fn optional_text(args: &Value, key: &str) -> Result<Option<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(anyhow!("'{key}' must be a string profile name or null")),
    }
}

fn optional_bool(args: &Value, key: &str) -> Result<bool> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(anyhow!("'{key}' must be a boolean")),
    }
}
