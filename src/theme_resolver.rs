//! Wave-6 HA-11 — tui-themes resolver core: one resolve/apply seam.
//!
//! Theme selection used to be decided in several places (environment,
//! `[ui] theme` in config, the picker), each with its own idea of what wins.
//! This module is the single seam: [`resolve`] picks the requested theme and
//! [`apply`] turns a requested theme into the effective one. The colour strip
//! is armed in exactly one place — [`apply`] — so a `NO_COLOR` run cannot
//! leak colour through a second, forgotten code path.
//!
//! Precedence, highest first:
//!
//! 1. `no_color == true` (the `NO_COLOR` convention): forces [`MONO_THEME`]
//!    regardless of environment or config, and arms the strip.
//! 2. The environment theme (`env_theme`), when set and non-blank.
//! 3. The config theme (`config_theme`), when set and non-blank.
//! 4. [`DEFAULT_THEME`].
//!
//! A value that is empty or all whitespace counts as unset and falls through
//! to the next source. Names are trimmed; resolver output is the trimmed
//! name, or [`MONO_THEME`]/[`DEFAULT_THEME`] for the forced/fallback arms.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Declared schema of the resolver receipt document.
pub const SCHEMA: &str = "mn-theme-resolver/1";

/// Theme used when neither the environment nor the config names one.
pub const DEFAULT_THEME: &str = "default";

/// Effective theme forced whenever colour is off (`NO_COLOR`).
pub const MONO_THEME: &str = "mono";

/// The theme the environment asks for, trimmed, when it asks for one.
fn present(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|trimmed| !trimmed.is_empty())
}

/// Pick the effective theme name for one run.
///
/// `env_theme` is the environment's theme (e.g. `MEMNOTH_THEME`), and
/// `config_theme` is the saved `[ui] theme`. Empty or whitespace-only values
/// count as unset. When `no_color` is true the result is [`MONO_THEME`]
/// whatever either source said — this is the arm that strips colour, and it
/// outranks every other source.
pub fn resolve(env_theme: Option<&str>, config_theme: Option<&str>, no_color: bool) -> String {
    let requested = present(env_theme)
        .or_else(|| present(config_theme))
        .unwrap_or(DEFAULT_THEME);
    apply(requested, no_color)
}

/// The apply/strip seam: turn a requested theme into the effective one.
///
/// With `no_color` set every request collapses to [`MONO_THEME`]; otherwise
/// the trimmed request stands, and a blank request falls back to
/// [`DEFAULT_THEME`]. Callers that already resolved a theme still pass it
/// through here, so the strip decision lives in one function.
pub fn apply(theme: &str, no_color: bool) -> String {
    if no_color {
        return MONO_THEME.to_string();
    }
    present(Some(theme)).unwrap_or(DEFAULT_THEME).to_string()
}

/// Which source supplied the effective theme, for the receipt.
fn source(env_theme: Option<&str>, config_theme: Option<&str>, no_color: bool) -> &'static str {
    if no_color {
        "no_color"
    } else if present(env_theme).is_some() {
        "env"
    } else if present(config_theme).is_some() {
        "config"
    } else {
        "default"
    }
}

/// CLI-shaped entry point: read `env_theme`, `config_theme` and `no_color`
/// from a JSON object, resolve the theme and return the receipt. Absent or
/// `null` theme fields count as unset and a missing `no_color` counts as
/// false; a field of the wrong type is an error rather than a guess.
pub fn run(args: &Value) -> Result<Value> {
    let env_theme = optional_theme(args, "env_theme")?;
    let config_theme = optional_theme(args, "config_theme")?;
    let no_color = optional_bool(args, "no_color")?;
    let theme = resolve(env_theme.as_deref(), config_theme.as_deref(), no_color);
    Ok(json!({
        "schema": SCHEMA,
        "env_theme": present(env_theme.as_deref()),
        "config_theme": present(config_theme.as_deref()),
        "no_color": no_color,
        "source": source(env_theme.as_deref(), config_theme.as_deref(), no_color),
        "theme": theme,
        "stripped": no_color,
    }))
}

fn optional_theme(args: &Value, key: &str) -> Result<Option<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(anyhow!("'{key}' must be a string theme name or null")),
    }
}

fn optional_bool(args: &Value, key: &str) -> Result<bool> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(anyhow!("'{key}' must be a boolean")),
    }
}
