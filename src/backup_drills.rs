//! Wave-6 F120 — backup / DR drills: tested restores with tombstone replay.
//!
//! A restore drill proves a backup can be read back without proving that
//! deleted data can be brought back. Two kinds of deletion must survive a
//! restore:
//!
//! * **Tombstones carried in the backup.** A subject tombstoned in
//!   [`Backup::tombstones`] was deleted before the backup was taken. Replaying
//!   the tombstone means the subject is excluded from the restore, never
//!   resurrected by it.
//! * **Deletions after the backup.** A subject listed in `deleted` was erased
//!   after the backup was written — for example a residency deletion that must
//!   hold in every region. Restoring the older backup must not undo it.
//!
//! [`restore`] is the pure core: no files, no clock, no network. It reports
//! the restored subjects, the subjects excluded by tombstone and by later
//! deletion, and counts that reconcile — `total == restored + excluded`,
//! with tombstone taking precedence when a subject is both tombstoned and
//! later deleted, so no subject is counted twice. [`run`] is the
//! CLI-shaped entry point over the same core.

use std::collections::HashSet;

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-backup-drills/1";

/// One backup, as written before any later deletions happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    /// Opaque backup identifier, echoed into every receipt.
    pub id: String,
    /// Subjects stored in the backup, in backup order.
    pub subjects: Vec<String>,
    /// Subjects deleted before the backup was taken. A restore replays
    /// these tombstones instead of resurrecting the subjects they name.
    pub tombstones: Vec<String>,
}

/// Restore `backup` while replaying tombstones and later deletions.
///
/// A subject is restored only when it is in `backup.subjects` and in neither
/// `backup.tombstones` nor `deleted`. Duplicate subjects are restored once,
/// at their first backup position, so the unique-subject `total` in the
/// counts always reconciles as `restored + excluded_tombstoned +
/// excluded_deleted`. A subject that is both tombstoned and later deleted is
/// counted once, under tombstones.
pub fn restore(backup: &Backup, deleted: &[String]) -> Value {
    let tombstoned_set: HashSet<&str> = backup.tombstones.iter().map(String::as_str).collect();
    let deleted_set: HashSet<&str> = deleted.iter().map(String::as_str).collect();

    let mut seen: HashSet<&str> = HashSet::new();
    let mut restored: Vec<String> = Vec::new();
    let mut excluded_tombstoned: Vec<String> = Vec::new();
    let mut excluded_deleted: Vec<String> = Vec::new();
    let mut total = 0usize;
    for subject in &backup.subjects {
        if !seen.insert(subject.as_str()) {
            continue;
        }
        total += 1;
        if tombstoned_set.contains(subject.as_str()) {
            excluded_tombstoned.push(subject.clone());
        } else if deleted_set.contains(subject.as_str()) {
            excluded_deleted.push(subject.clone());
        } else {
            restored.push(subject.clone());
        }
    }

    let excluded = excluded_tombstoned.len() + excluded_deleted.len();
    json!({
        "schema": SCHEMA,
        "op": "restore",
        "ok": true,
        "backup_id": backup.id,
        "restored": restored,
        "restored_count": restored.len(),
        "total_subjects": total,
        "excluded_tombstoned": excluded_tombstoned,
        "excluded_tombstoned_count": excluded_tombstoned.len(),
        "excluded_deleted": excluded_deleted,
        "excluded_deleted_count": excluded_deleted.len(),
        "excluded_count": excluded,
        "tombstones": backup.tombstones,
        "deleted": deleted,
        "counts": {
            "total": total,
            "restored": restored.len(),
            "excluded_tombstoned": excluded_tombstoned.len(),
            "excluded_deleted": excluded_deleted.len(),
            "excluded": excluded,
        },
        "resurrected": false,
        "no_resurrection": true,
        "reason": "tombstones and later deletions are replayed over the backup; a restored set never contains a deleted subject",
    })
}

/// Read a required string field from an object.
fn required_string(value: &Value, key: &str) -> Result<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| anyhow!("missing '{key}' string"))
}

/// Read an optional array-of-strings field from an object, defaulting to empty.
fn optional_strings(value: &Value, key: &str) -> Result<Vec<String>> {
    match value.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Null) => Ok(Vec::new()),
        Some(field) => strings_from(field, key),
    }
}

/// Read a required array-of-strings field from an object.
fn required_strings(value: &Value, key: &str) -> Result<Vec<String>> {
    let field = value
        .get(key)
        .ok_or_else(|| anyhow!("missing '{key}' string array"))?;
    strings_from(field, key)
}

fn strings_from(field: &Value, key: &str) -> Result<Vec<String>> {
    let array = field
        .as_array()
        .ok_or_else(|| anyhow!("'{key}' must be a string array"))?;
    array
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| anyhow!("'{key}' must contain only strings"))
        })
        .collect()
}

/// Parse a [`Backup`] from its JSON object form.
fn backup_from(value: &Value) -> Result<Backup> {
    Ok(Backup {
        id: required_string(value, "id")?,
        subjects: required_strings(value, "subjects")?,
        tombstones: optional_strings(value, "tombstones")?,
    })
}

/// CLI-shaped entry point: run a restore drill from JSON arguments.
///
/// Accepted shape:
/// `{"op":"restore","backup":{"id":"...","subjects":[...],"tombstones":[...]},"deleted":[...]}`
/// The backup may also be given flat alongside `op`, and `deleted` defaults
/// to empty. `op` defaults to `"restore"`. A missing or ill-typed backup
/// field is an error rather than a silent default, so a drill receipt is
/// never minted from a backup that could not be read.
pub fn run(args: &Value) -> Result<Value> {
    let op = args.get("op").and_then(Value::as_str).unwrap_or("restore");
    match op {
        "restore" | "drill" => {
            let backup_value = args.get("backup").unwrap_or(args);
            let backup = backup_from(backup_value)?;
            let deleted = optional_strings(args, "deleted")?;
            Ok(restore(&backup, &deleted))
        }
        other => Err(anyhow!("unknown backup-drills op '{other}'")),
    }
}
