//! Wave-6 MC-44 custody badges: generic header-env custody, names only.
//!
//! An [`Entry`] names one slot whose secret is to be read from the
//! environment variable named by `env_key` — for example a request header
//! whose value comes from that variable. `env_key` is the variable's
//! *name*, never its value: this module reads no environment, file or
//! network, and no receipt it emits carries a secret value.
//!
//! [`badge`] answers the custody state of one entry: `"keyed"` only when
//! `keyed` is true and `env_key` is non-blank, otherwise
//! `"blocked-until-keyed"` — still named, so an unkeyed slot is visible
//! under its name instead of reading as absent. A literal secret-looking
//! `env_key` (one containing `=`, i.e. a `NAME=value` pair dropped where a
//! name belongs) is never keyed: [`badge`] reports the entry blocked under
//! its name with only the variable name shown, and [`run`] refuses the
//! whole call by entry name and variable name, echoing no value.
//!
//! Pure over its arguments: no files, network, clock or model. The module
//! is deliberately self-contained (only `anyhow` and `serde_json`) so it
//! can be included straight from a test with `#[path]`, before it is
//! wired into `lib.rs`.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-custody-badges/1";

/// One named slot under header-env custody.
///
/// `name` is the slot's own name, reported as-is. `env_key` is the name
/// of the environment variable the secret is read from — a variable
/// name only, never a literal value. `keyed` records that the caller
/// has keyed the slot; it is honoured only alongside a non-blank
/// `env_key` (see [`badge`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Entry {
    /// The slot's name, carried into every badge.
    pub name: String,
    /// The environment variable's name (never its value).
    pub env_key: String,
    /// Whether the caller has keyed this slot.
    pub keyed: bool,
}

/// The part of `env_key` safe to report: trimmed, with anything from the
/// first `=` onward dropped, so a literal value riding on the name can
/// never reach a receipt.
fn env_key_name(env_key: &str) -> &str {
    let trimmed = env_key.trim();
    match trimmed.split_once('=') {
        Some((name, _)) => name.trim(),
        None => trimmed,
    }
}

/// Whether `env_key` carries a literal value: a `NAME=value` pair where
/// a bare variable name belongs.
fn holds_literal(env_key: &str) -> bool {
    env_key.contains('=')
}

/// The custody badge for one entry.
///
/// `"keyed"` only when `keyed` is true, `env_key` is non-blank and
/// holds no literal value; every other entry is
/// `"blocked-until-keyed"` under its `name`. The badge carries the
/// entry name and the `env_key` variable name only — `status` mirrors
/// `badge` for receipt readers that key on `status`, `keyed` is the
/// effective verdict, and `values_reported` is always false.
#[must_use]
pub fn badge(e: &Entry) -> Value {
    let keyed = e.keyed && !env_key_name(&e.env_key).is_empty() && !holds_literal(&e.env_key);
    let verdict = if keyed {
        "keyed"
    } else {
        "blocked-until-keyed"
    };
    json!({
        "name": e.name,
        "env_key": env_key_name(&e.env_key),
        "badge": verdict,
        "status": verdict,
        "keyed": keyed,
        "values_reported": false,
    })
}

/// Read one entry object; a missing field means its empty form, a
/// wrongly-typed field is an error naming the field only.
fn parse_entry(raw: &Value) -> Result<Entry> {
    if !raw.is_object() {
        bail!("each entry must be an object");
    }
    let name = match raw.get("name") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(_) => bail!("`name` must be a string"),
    };
    let env_key = match raw.get("env_key") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(_) => bail!("`env_key` must be a string"),
    };
    let keyed = match raw.get("keyed") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => bail!("`keyed` must be a boolean"),
    };
    Ok(Entry {
        name,
        env_key,
        keyed,
    })
}

/// CLI-shaped entry point: custody badges for a set of entries.
///
/// Accepted shapes share the entry list:
///
/// - `{"entries": [{"name": …, "env_key": …, "keyed": …}, …]}` — the
///   list form; an absent or null `entries` is an empty list.
/// - `{"entry": {…}}` — a single entry.
/// - `{"name": …, "env_key": …, "keyed": …}` — one bare entry.
///
/// An optional `"action"` must be `"badge"` or `"badges"`. The receipt
/// carries `schema`, one [`badge`] per entry under `badges`, and
/// `count`, `keyed_count`, `blocked_count` and `values_reported`.
///
/// # Errors
///
/// Returns an error naming the entry and the variable name — never a
/// value — when any `env_key` holds a literal value, and an error
/// naming the field when the input or a field has the wrong shape.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("a custody-badges call needs a JSON object");
    }
    match input.get("action") {
        None | Some(Value::Null) => {}
        Some(Value::String(label)) if label == "badge" || label == "badges" => {}
        Some(Value::String(_)) => bail!("`action` must be `badge`"),
        Some(_) => bail!("`action` must be a string"),
    }

    let mut entries: Vec<Entry> = Vec::new();
    if let Some(raw) = input.get("entries") {
        match raw {
            Value::Null => {}
            Value::Array(items) => {
                for item in items {
                    entries.push(parse_entry(item)?);
                }
            }
            _ => bail!("`entries` must be an array"),
        }
    } else if let Some(raw) = input.get("entry") {
        if !raw.is_null() {
            entries.push(parse_entry(raw)?);
        }
    } else if input.get("name").is_some()
        || input.get("env_key").is_some()
        || input.get("keyed").is_some()
    {
        entries.push(parse_entry(input)?);
    }

    // A literal value where a variable name belongs refuses the whole
    // call. The error names the entry and the variable name only, so
    // nothing after the `=` can reach a caller through it.
    for entry in &entries {
        if holds_literal(&entry.env_key) {
            let key_name = env_key_name(&entry.env_key);
            if key_name.is_empty() {
                bail!(
                    "entry `{}` refused: `env_key` holds a literal value; name the env var only",
                    entry.name
                );
            }
            bail!(
                "entry `{}` refused: `env_key` name `{key_name}` holds a literal value; \
                 name the env var only",
                entry.name
            );
        }
    }

    let badges: Vec<Value> = entries.iter().map(badge).collect();
    let keyed_count = badges
        .iter()
        .filter(|entry| entry["keyed"].as_bool() == Some(true))
        .count();
    let count = badges.len();
    Ok(json!({
        "schema": SCHEMA,
        "badges": badges,
        "count": count,
        "keyed_count": keyed_count,
        "blocked_count": count - keyed_count,
        "values_reported": false,
    }))
}
