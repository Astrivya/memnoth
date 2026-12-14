//! Wave-6 F98 local custody: secrets stay local, reports carry names only.
//!
//! [`Custody`] is the local inventory. A secret entry is `NAME=value` (or
//! `NAME:value`); a bare `NAME` carries no value. A grant names the secret
//! it needs, either bare (`API_KEY`) or prefixed (`deploy:API_KEY`, where
//! the segment after the last `:` is the secret name).
//!
//! [`check`] renders a receipt built from a fixed set of keys: secret
//! *names*, flagged *names*, active grants and drift-suspended grants. A
//! secret value is never a field of the receipt, `central_secrets` is
//! always 0, and any extra input field is ignored, so nothing about a
//! value can reach the report or leave the machine through it.
//!
//! # Drift suspends grants
//!
//! A grant is active only when its secret is present with a non-empty
//! value and no second, different value was recorded under the same name.
//! A missing secret, an empty value, or an ambiguous duplicate is drift:
//! the grant is listed under `drift_suspended_grants` instead of active,
//! and the secret name is listed under `flagged_names`. Drift never
//! invents a value and never widens a grant.
//!
//! [`leak`] is the detector for the names-only guarantee: it scans the
//! rendered report body for any non-empty secret value and answers `true`
//! if one appears. Empty values are skipped — they appear everywhere and
//! flag nothing. This module reads no files and touches no network;
//! persistence and command wiring belong to the caller.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Schema tag written into every report this module emits.
pub const SCHEMA: &str = "mn-local-custody/1";

/// The local inventory: secret entries and the grants that depend on them.
///
/// Entries are strings as recorded locally. A secret entry is
/// `NAME=value`; a grant is a secret name, optionally prefixed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Custody {
    /// Local secret entries, `NAME=value` form. Values stay in this
    /// struct; reports name them and never carry them.
    pub secrets: Vec<String>,
    /// Grants, each naming the secret it requires.
    pub grants: Vec<String>,
}

/// One parsed secret entry: a name and the value recorded under it.
struct Entry {
    name: String,
    value: String,
}

/// Split one stored entry into name and value.
///
/// The first `=` separates name from value; failing that, the first `:`
/// does. An entry with neither carries no value. A blank name parses to
/// `None` and is counted as invalid by the caller, never reported.
fn parse_entry(raw: &str) -> Option<Entry> {
    let (name, value) = match raw.split_once('=') {
        Some(pair) => pair,
        None => match raw.split_once(':') {
            Some(pair) => pair,
            None => (raw, ""),
        },
    };
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    Some(Entry {
        name: name.to_string(),
        value: value.to_string(),
    })
}

/// The secret a grant requires: the whole grant, or the segment after its
/// last `:` when prefixed (`deploy:API_KEY` requires `API_KEY`).
fn grant_secret(grant: &str) -> &str {
    let grant = grant.trim();
    match grant.rsplit_once(':') {
        Some((_, tail)) => tail.trim(),
        None => grant,
    }
}

/// Every non-empty secret value recorded in `c`, trimmed.
fn secret_values(c: &Custody) -> Vec<String> {
    c.secrets
        .iter()
        .filter_map(|raw| parse_entry(raw))
        .map(|entry| entry.value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect()
}

/// Whether any of `values` appears in the rendered `report`.
fn scan(report: &Value, values: &[String]) -> bool {
    let rendered = report.to_string();
    values.iter().any(|value| rendered.contains(value.as_str()))
}

/// The names-only report before its `leak` verdict is inserted, plus the
/// secret values [`leak`] scans for.
fn base_report(c: &Custody) -> (Value, Vec<String>) {
    let mut entries: Vec<Entry> = Vec::with_capacity(c.secrets.len());
    let mut invalid_entries = 0usize;
    for raw in &c.secrets {
        match parse_entry(raw) {
            Some(entry) => entries.push(entry),
            None => invalid_entries += 1,
        }
    }

    // Distinct names in first-appearance order. A name recorded again
    // with a different value is ambiguous: neither value can be trusted
    // as the one local custody holds.
    let mut names: Vec<String> = Vec::new();
    let mut ambiguous: Vec<String> = Vec::new();
    for entry in &entries {
        if let Some(first) = entries.iter().find(|e| e.name == entry.name) {
            if !names.contains(&entry.name) {
                names.push(entry.name.clone());
            }
            if first.value != entry.value && !ambiguous.contains(&entry.name) {
                ambiguous.push(entry.name.clone());
            }
        }
    }

    // A name is flagged when its recorded value is empty or a second,
    // different value was recorded under it. Only the name is reported.
    let flagged_names: Vec<String> = names
        .iter()
        .filter(|name| {
            let first = entries
                .iter()
                .find(|entry| entry.name == **name)
                .expect("name came from entries");
            first.value.trim().is_empty() || ambiguous.contains(*name)
        })
        .cloned()
        .collect();

    let usable = |name: &str| {
        !name.is_empty()
            && !ambiguous.iter().any(|flagged| flagged == name)
            && entries
                .iter()
                .any(|entry| entry.name == name && !entry.value.trim().is_empty())
    };

    let mut active_grants: Vec<String> = Vec::new();
    let mut drift_suspended_grants: Vec<String> = Vec::new();
    for grant in &c.grants {
        let grant = grant.trim().to_string();
        if usable(grant_secret(&grant)) {
            active_grants.push(grant);
        } else {
            drift_suspended_grants.push(grant);
        }
    }

    let drift_detected = !drift_suspended_grants.is_empty();
    let status = if names.is_empty() && c.grants.is_empty() {
        "empty"
    } else if drift_detected {
        "drift"
    } else {
        "ok"
    };

    let secret_count = names.len();
    let report = json!({
        "schema": SCHEMA,
        "status": status,
        "secret_names": names,
        "flagged_names": flagged_names,
        "secret_count": secret_count,
        "grant_count": c.grants.len(),
        "active_grants": active_grants,
        "drift_suspended_grants": drift_suspended_grants,
        "drift_detected": drift_detected,
        "central_secrets": 0,
        "values_reported": false,
        "invalid_entries": invalid_entries,
    });
    (report, secret_values(c))
}

/// The names-only custody report for `c`.
///
/// Fields: `schema`, `status` (`empty`, `drift` or `ok`), `secret_names`
/// and `flagged_names` (names only, never values), `secret_count`,
/// `grant_count`, `active_grants`, `drift_suspended_grants`,
/// `drift_detected`, `central_secrets` (always 0), `values_reported`
/// (always false), `invalid_entries` (blank-name entries skipped) and
/// `leak` (see [`leak`]).
pub fn check(c: &Custody) -> Value {
    let (mut report, values) = base_report(c);
    let leaked = scan(&report, &values);
    if let Some(object) = report.as_object_mut() {
        object.insert("leak".to_string(), json!(leaked));
    }
    report
}

/// Whether any secret value recorded in `c` appears in its report.
///
/// This scans the rendered report body for each non-empty value. A report
/// built by [`check`] carries names only, so this is `false` for ordinary
/// custody; it answers `true` the moment a value — for example one that
/// coincides with a reported name — is present in the report text.
pub fn leak(c: &Custody) -> bool {
    let (report, values) = base_report(c);
    scan(&report, values.as_slice())
}

/// Read a string-array field; absent means empty, a wrong shape is an
/// error. Error messages name the field only — never an entry.
fn string_list(obj: &Value, key: &str) -> Result<Vec<String>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(entries)) => entries
            .iter()
            .map(|entry| match entry.as_str() {
                Some(text) => Ok(text.to_string()),
                None => bail!("`{key}` entries must be strings"),
            })
            .collect(),
        Some(_) => bail!("`{key}` must be an array of strings"),
    }
}

/// CLI-shaped entry point: report on a custody inventory from JSON.
///
/// Accepted shapes share the inventory, flat at the top level or nested
/// under `custody`:
///
/// - `{"action": "check", "secrets": [...], "grants": [...]}` — the
///   default; returns [`check`].
/// - `{"action": "leak", ...}` — the same report plus `"action": "leak"`.
///
/// Absent `secrets` or `grants` means empty. Any other field is ignored,
/// so a value dropped into the input cannot reach the report.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("a local-custody call needs a JSON object");
    }
    let action = match input.get("action") {
        None | Some(Value::Null) => "check",
        Some(Value::String(label)) => label.as_str(),
        Some(_) => bail!("`action` must be a string"),
    };
    if action != "check" && action != "leak" {
        bail!("`action` must be `check` or `leak`");
    }

    let holder: &Value = match input.get("custody") {
        None | Some(Value::Null) => input,
        Some(nested) if nested.is_object() => nested,
        Some(_) => bail!("`custody` must be an object"),
    };
    let custody = Custody {
        secrets: string_list(holder, "secrets")?,
        grants: string_list(holder, "grants")?,
    };

    let mut report = check(&custody);
    if action == "leak" {
        if let Some(object) = report.as_object_mut() {
            object.insert("action".to_string(), json!("leak"));
        }
    }
    Ok(report)
}
