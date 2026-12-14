//! Wave-6 MC-39 headless registration for CI: non-interactive, idempotent intent.
//!
//! A CI job declares the entries it wants registered and the entries already
//! present. [`register`] applies that intent without prompting, without a
//! terminal and without touching any file: identical entries are unchanged,
//! new hosts are added, and a host re-declared with different `argv` is a
//! named conflict. A conflict never silently overwrites the recorded
//! `argv`; the receipt keeps both sides so a person (or a diff) can decide.
//!
//! The receipt is the contract. `entries` is the full state after applying
//! the intent, sorted by host, so two runs over the same intent produce
//! byte-identical `entries`. Feeding run one's `entries` back as run two's
//! `existing` therefore adds nothing, changes nothing and reports every
//! desired entry as unchanged: the second run is identical, with no diff.
//!
//! [`run`] is the JSON-shaped entry point over the same core: it reads
//! `existing` (optional, defaults to empty) and `desired` (required) entry
//! arrays from a [`Value`] and returns the [`register`] receipt.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-headless-registration/1";

/// One registration entry: a host name and the argv registered for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Host this entry is registered under. The identity of the entry.
    pub host: String,
    /// Argument vector registered for `host`, kept verbatim.
    pub argv: Vec<String>,
}

impl Entry {
    /// Build an entry from a host and an argv slice.
    pub fn new(host: impl Into<String>, argv: Vec<String>) -> Self {
        Self {
            host: host.into(),
            argv,
        }
    }

    /// Render this entry as JSON: `{"host": "...", "argv": ["..."]}`.
    pub fn to_value(&self) -> Value {
        json!({ "host": self.host, "argv": self.argv })
    }

    /// Read an entry from a JSON object with `host` and `argv` fields.
    ///
    /// Missing or wrongly typed fields are an error, never a guessed
    /// default: a host with no name, or an `argv` that is not an array of
    /// strings, cannot be registered honestly.
    pub fn from_value(value: &Value) -> Result<Self> {
        let host = value
            .get("host")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("entry.host must be a string"))?
            .to_string();
        let argv_value = value
            .get("argv")
            .ok_or_else(|| anyhow!("entry.argv must be an array of strings"))?;
        let argv = entries_argv(argv_value)?;
        Ok(Self { host, argv })
    }
}

/// Read an `argv` JSON value as a list of strings, rejecting other shapes.
fn entries_argv(value: &Value) -> Result<Vec<String>> {
    let items = value
        .as_array()
        .ok_or_else(|| anyhow!("entry.argv must be an array of strings"))?;
    let mut argv = Vec::with_capacity(items.len());
    for item in items {
        let part = item
            .as_str()
            .ok_or_else(|| anyhow!("entry.argv must be an array of strings"))?;
        argv.push(part.to_string());
    }
    Ok(argv)
}

/// Read a JSON array of entries (for example a receipt's `entries`).
pub fn entries_from_value(value: &Value) -> Result<Vec<Entry>> {
    let items = value
        .as_array()
        .ok_or_else(|| anyhow!("entries must be an array"))?;
    items.iter().map(Entry::from_value).collect()
}

/// Apply `desired` onto `existing` idempotently and return the receipt.
///
/// Rules, per desired host:
///
/// * not present: the entry is added;
/// * present with identical `argv`: unchanged, and counted as unchanged;
/// * present with different `argv`: a conflict naming the host and both
///   argv vectors. The recorded entry is kept verbatim — never overwritten.
///
/// Entries already present but absent from `desired` are kept as they are;
/// this registers intent, it does not delete. The returned `entries` are
/// sorted by host, so the receipt is diffable and a second run over the
/// same intent yields identical `entries`, an empty `added` list and
/// `changed: false`.
pub fn register(existing: &[Entry], desired: &[Entry]) -> Value {
    let mut result: BTreeMap<String, Entry> = BTreeMap::new();
    for entry in existing {
        // First recorded entry for a host wins; a duplicate in the input
        // does not create a second, competing registration.
        result
            .entry(entry.host.clone())
            .or_insert_with(|| entry.clone());
    }

    let mut added: Vec<Entry> = Vec::new();
    let mut unchanged: Vec<Entry> = Vec::new();
    let mut conflicts: Vec<Value> = Vec::new();
    let mut seen_desired: BTreeSet<String> = BTreeSet::new();

    for want in desired {
        if want.host.trim().is_empty() {
            conflicts.push(conflict(&want.host, &[], &want.argv, "blank host"));
            continue;
        }
        if !seen_desired.insert(want.host.clone()) {
            // A repeated host in one intent: an identical repeat adds
            // nothing new to count, a different repeat is a conflict
            // against what is now recorded for that host.
            if let Some(recorded) = result.get(&want.host)
                && recorded.argv != want.argv
            {
                conflicts.push(conflict(
                    &want.host,
                    &recorded.argv,
                    &want.argv,
                    "duplicate host in desired intent with different argv",
                ));
            }
            continue;
        }
        match result.get(&want.host) {
            Some(recorded) if recorded.argv == want.argv => {
                unchanged.push(want.clone());
            }
            Some(recorded) => {
                conflicts.push(conflict(
                    &want.host,
                    &recorded.argv,
                    &want.argv,
                    "host already registered with different argv",
                ));
            }
            None => {
                added.push(want.clone());
                result.insert(want.host.clone(), want.clone());
            }
        }
    }

    added.sort_by(|a, b| a.host.cmp(&b.host));
    unchanged.sort_by(|a, b| a.host.cmp(&b.host));
    conflicts.sort_by(|a, b| conflict_host(a).cmp(conflict_host(b)));

    let entries: Vec<Value> = result.values().map(Entry::to_value).collect();
    let added_values: Vec<Value> = added.iter().map(Entry::to_value).collect();
    let unchanged_values: Vec<Value> = unchanged.iter().map(Entry::to_value).collect();

    json!({
        "schema": SCHEMA,
        "mode": "headless",
        "entries": entries,
        "added": added_values,
        "unchanged": unchanged_values,
        "conflicts": conflicts,
        "changed": !added.is_empty(),
        "ok": conflicts.is_empty(),
        "counts": {
            "added": added.len(),
            "unchanged": unchanged.len(),
            "conflicts": conflicts_count(&conflicts),
            "existing": existing.len(),
            "desired": desired.len(),
            "total": result.len(),
        },
        "added_count": added.len(),
        "unchanged_count": unchanged.len(),
        "conflict_count": conflicts_count(&conflicts),
    })
}

/// The host a conflict value names, for deterministic receipt ordering.
fn conflict_host(value: &Value) -> &str {
    value.get("host").and_then(Value::as_str).unwrap_or("")
}

/// Count conflicts without re-deriving them from the receipt shape.
fn conflicts_count(conflicts: &[Value]) -> usize {
    conflicts.len()
}

/// One named conflict: the host, both argv vectors, and why it conflicts.
fn conflict(host: &str, existing_argv: &[String], desired_argv: &[String], reason: &str) -> Value {
    json!({
        "host": host,
        "existing_argv": existing_argv,
        "desired_argv": desired_argv,
        "argv": desired_argv,
        "reason": reason,
    })
}

/// JSON-shaped entry point over [`register`].
///
/// Reads `desired` (required) and `existing` (optional, empty when absent)
/// entry arrays from `args`. Malformed shapes are errors; a *conflicting*
/// intent is not an error — it is a successful receipt with `ok: false` and
/// the conflicts named, so CI can diff it instead of guessing.
pub fn run(args: &Value) -> Result<Value> {
    let desired_value = args
        .get("desired")
        .ok_or_else(|| anyhow!("missing 'desired' entries array"))?;
    let desired = entries_from_value(desired_value)?;

    let existing = match args.get("existing") {
        Some(value) => entries_from_value(value)?,
        None => Vec::new(),
    };

    Ok(register(&existing, &desired))
}
