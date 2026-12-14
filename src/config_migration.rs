//! Wave-6 MC-57 — sync-config-migration core: versioned intent with
//! per-transaction snapshots.
//!
//! The saved configuration is a versioned [`Intent`]: a version number
//! plus the entries the user actually saved at that version. An upgrade
//! is a transaction against that intent, not a rewrite of it:
//!
//! * **Per-transaction snapshots replace backup-once.** Every migration
//!   appends a snapshot of the prior intent (its version and entries
//!   exactly as they were) to the snapshot list. Earlier snapshots are
//!   retained ahead of it — [`run`] accepts `prior_snapshots` and keeps
//!   them — so the list grows with each transaction instead of one
//!   backup being overwritten by the next. Replaying a transaction
//!   whose prior snapshot is already retained does not duplicate it.
//! * **User edits are preserved by default.** The new intent starts
//!   from the old entries verbatim. Upgrade never re-defaults a key the
//!   user set, and a key the transaction does not name keeps the value
//!   the user saved.
//! * **Only a named edit overrides.** An entry in `edits` replaces the
//!   value of the key it names (or adds the key when it did not exist);
//!   every other key is untouched. The receipt names the preserved,
//!   overridden and added keys so a caller can show exactly what the
//!   transaction changed.
//!
//! This module is a pure core: no I/O, no clock, no network. It depends
//! only on `anyhow` and `serde_json` and names no other module, so it
//! can be compiled on its own or pulled into a test directly with
//! `#[path]`. Writing the new intent and the retained snapshots to disk
//! stays with the caller that owns the file.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-config-migration/1";

/// The user's saved configuration intent at one version: the version it
/// was saved under and every entry saved with it. Entries already carry
/// the user's own edits, which is why an upgrade must preserve them
/// rather than re-derive them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Intent {
    /// Version this intent was saved under.
    pub version: u64,
    /// Saved entries, keyed by name in sorted order.
    pub entries: BTreeMap<String, String>,
}

impl Intent {
    /// Build an intent from a version and its saved entries.
    pub fn new(version: u64, entries: BTreeMap<String, String>) -> Self {
        Self { version, entries }
    }
}

/// The JSON shape shared by the migrated intent and by each snapshot:
/// `{ "version": <u64>, "entries": { <key>: <value>, ... } }`.
fn intent_value(intent: &Intent) -> Value {
    json!({
        "version": intent.version,
        "entries": intent.entries,
    })
}

/// Migrate `old` to `new_version`, applying only the named `edits`, and
/// return the migration receipt.
///
/// The new intent starts from `old.entries` verbatim, so every key the
/// transaction does not name keeps the value the user saved. Each edit
/// overrides the key it names, or adds it when the old intent did not
/// have it; a repeated key resolves to its last edit. The receipt
/// carries the new intent, the preserved / overridden / added key
/// lists, and a snapshot list holding the prior intent exactly as it
/// stood before this transaction:
///
/// ```json
/// {
///   "kind": "config_migration",
///   "schema": "mn-config-migration/1",
///   "status": "upgraded",
///   "old_version": 1,
///   "new_version": 2,
///   "intent": { "version": 2, "entries": { "...": "..." } },
///   "preserved_keys": ["..."],
///   "overridden_keys": ["..."],
///   "added_keys": ["..."],
///   "snapshots": [{ "version": 1, "entries": { "...": "..." } }],
///   "snapshot_versions": [1],
///   "snapshot_count": 1
/// }
/// ```
///
/// `status` is `upgraded`, `unchanged` or `downgraded` by comparing
/// `new_version` with `old.version`; the receipt reports it either way
/// and leaves the decision to the caller.
pub fn migrate(old: &Intent, new_version: u64, edits: &[(String, String)]) -> Value {
    let edit_keys: BTreeSet<&str> = edits.iter().map(|(key, _)| key.as_str()).collect();

    let preserved_keys: Vec<String> = old
        .entries
        .keys()
        .filter(|key| !edit_keys.contains(key.as_str()))
        .cloned()
        .collect();
    let overridden_keys: Vec<String> = old
        .entries
        .keys()
        .filter(|key| edit_keys.contains(key.as_str()))
        .cloned()
        .collect();
    let added_keys: Vec<String> = edit_keys
        .iter()
        .filter(|key| !old.entries.contains_key(**key))
        .map(|key| (*key).to_string())
        .collect();
    let edit_key_list: Vec<String> = edit_keys.iter().map(|key| (*key).to_string()).collect();

    let preserved_count = preserved_keys.len();
    let overridden_count = overridden_keys.len();
    let added_count = added_keys.len();

    let mut entries = old.entries.clone();
    for (key, value) in edits {
        entries.insert(key.clone(), value.clone());
    }
    let new_intent = Intent {
        version: new_version,
        entries,
    };

    let status = match new_version.cmp(&old.version) {
        std::cmp::Ordering::Greater => "upgraded",
        std::cmp::Ordering::Equal => "unchanged",
        std::cmp::Ordering::Less => "downgraded",
    };

    json!({
        "kind": "config_migration",
        "schema": SCHEMA,
        "status": status,
        "old_version": old.version,
        "new_version": new_version,
        "intent": intent_value(&new_intent),
        "entries": new_intent.entries,
        "preserved_keys": preserved_keys,
        "overridden_keys": overridden_keys,
        "added_keys": added_keys,
        "edit_keys": edit_key_list,
        "preserved_count": preserved_count,
        "overridden_count": overridden_count,
        "added_count": added_count,
        "snapshots": [intent_value(old)],
        "snapshot_versions": [old.version],
        "snapshot_count": 1,
    })
}

/// CLI-shaped entry point: read the old intent, the target version, the
/// named edits and any earlier snapshots from a JSON object, run the
/// migration, and return the receipt with the snapshot list retained.
///
/// Accepted shape:
///
/// * `old` — the prior intent, `{ "version": <u64>, "entries": {...} }`.
///   The same fields at the top level are accepted when `old` is absent.
/// * `new_version` — the version to migrate to. Absent or `null` means
///   `old.version + 1`.
/// * `edits` — the named overrides for this transaction: an object of
///   key/value strings, an array of `[key, value]` pairs, or an array
///   of `{ "key": ..., "value": ... }` objects. Absent means no edits.
/// * `prior_snapshots` (or `snapshots`) — snapshots retained from
///   earlier transactions, each in the intent shape. They are kept
///   ahead of this transaction's prior snapshot, so the list
///   accumulates instead of being replaced.
///
/// A field of the wrong type is an error rather than a guess.
pub fn run(args: &Value) -> Result<Value> {
    let old = match args.get("old") {
        Some(intent) => parse_intent(intent, "old")?,
        None if args.get("version").is_some() || args.get("entries").is_some() => {
            parse_intent(args, "intent")?
        }
        None => return Err(anyhow!("missing 'old' intent")),
    };
    let new_version = match args.get("new_version") {
        None | Some(Value::Null) => old.version.saturating_add(1),
        Some(Value::Number(number)) => number
            .as_u64()
            .ok_or_else(|| anyhow!("'new_version' must be a non-negative integer"))?,
        Some(_) => return Err(anyhow!("'new_version' must be a non-negative integer")),
    };
    let edits = parse_edits(args)?;
    let prior_snapshots = parse_prior_snapshots(args)?;

    let mut receipt = migrate(&old, new_version, &edits);

    // Retain earlier snapshots ahead of this transaction's prior
    // snapshot. An identical snapshot is kept once, so replaying the
    // same transaction (or feeding a receipt's list back in) is a
    // no-op rather than a duplicate.
    let mut snapshots: Vec<Value> = prior_snapshots.iter().map(intent_value).collect();
    let prior_snapshot = intent_value(&old);
    if !snapshots.contains(&prior_snapshot) {
        snapshots.push(prior_snapshot);
    }
    let snapshot_versions: Vec<u64> = snapshots
        .iter()
        .filter_map(|snapshot| snapshot.get("version").and_then(Value::as_u64))
        .collect();
    let snapshot_count = snapshots.len();
    receipt["snapshots"] = Value::Array(snapshots);
    receipt["snapshot_versions"] = json!(snapshot_versions);
    receipt["snapshot_count"] = json!(snapshot_count);
    Ok(receipt)
}

/// Parse one intent object. `version` is required; `entries` defaults
/// to empty when absent or `null`, and every entry value must be a
/// string.
fn parse_intent(value: &Value, label: &str) -> Result<Intent> {
    let version = value
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("'{label}.version' must be a non-negative integer"))?;
    let mut entries = BTreeMap::new();
    match value.get("entries") {
        None | Some(Value::Null) => {}
        Some(Value::Object(map)) => {
            for (key, entry) in map {
                let text = entry
                    .as_str()
                    .ok_or_else(|| anyhow!("'{label}.entries.{key}' must be a string"))?;
                entries.insert(key.clone(), text.to_string());
            }
        }
        Some(_) => return Err(anyhow!("'{label}.entries' must be an object of strings")),
    }
    Ok(Intent { version, entries })
}

/// Parse the named edits for this transaction from `edits`: a
/// key/value object, `[key, value]` pairs, or `{key, value}` objects.
/// A blank key names nothing and is refused rather than applied.
fn parse_edits(args: &Value) -> Result<Vec<(String, String)>> {
    let mut edits = Vec::new();
    match args.get("edits") {
        None | Some(Value::Null) => {}
        Some(Value::Object(map)) => {
            for (key, entry) in map {
                if key.trim().is_empty() {
                    return Err(anyhow!("'edits' keys must not be blank"));
                }
                let text = entry
                    .as_str()
                    .ok_or_else(|| anyhow!("'edits.{key}' must be a string"))?;
                edits.push((key.clone(), text.to_string()));
            }
        }
        Some(Value::Array(items)) => {
            for (index, item) in items.iter().enumerate() {
                let (key, text) = match item {
                    Value::Array(pair) if pair.len() == 2 => {
                        let key = pair[0]
                            .as_str()
                            .ok_or_else(|| anyhow!("'edits[{index}][0]' must be a string key"))?;
                        let text = pair[1]
                            .as_str()
                            .ok_or_else(|| anyhow!("'edits[{index}][1]' must be a string value"))?;
                        (key.to_string(), text.to_string())
                    }
                    Value::Object(_) => {
                        let key = item
                            .get("key")
                            .and_then(Value::as_str)
                            .ok_or_else(|| anyhow!("'edits[{index}].key' must be a string"))?;
                        let text = item
                            .get("value")
                            .and_then(Value::as_str)
                            .ok_or_else(|| anyhow!("'edits[{index}].value' must be a string"))?;
                        (key.to_string(), text.to_string())
                    }
                    _ => {
                        return Err(anyhow!(
                            "'edits[{index}]' must be a [key, value] pair or a key/value object"
                        ));
                    }
                };
                if key.trim().is_empty() {
                    return Err(anyhow!("'edits[{index}]' key must not be blank"));
                }
                edits.push((key, text));
            }
        }
        Some(_) => {
            return Err(anyhow!(
                "'edits' must be an object, an array of pairs, or an array of key/value objects"
            ));
        }
    }
    Ok(edits)
}

/// Parse snapshots retained from earlier transactions, from
/// `prior_snapshots` or `snapshots`. Each must be an intent object.
fn parse_prior_snapshots(args: &Value) -> Result<Vec<Intent>> {
    let raw = match args.get("prior_snapshots") {
        Some(value) => Some(value),
        None => args.get("snapshots"),
    };
    let mut snapshots = Vec::new();
    match raw {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for (index, item) in items.iter().enumerate() {
                snapshots.push(parse_intent(item, &format!("prior_snapshots[{index}]"))?);
            }
        }
        Some(_) => {
            return Err(anyhow!(
                "'prior_snapshots' must be an array of intent objects"
            ));
        }
    }
    Ok(snapshots)
}
