//! Wave-6 HA-53 — Skill discovery: one manifest format, and preview is the loader.
//!
//! A discovered skill file is loadable only when it is both valid and
//! trusted. [`preview`] reports the loadable paths a caller would get;
//! [`loader`] is what actually loads. Both are built by the same private
//! selector over the same [`loadable`] predicate, so preview and loader
//! cannot drift apart: there is no second rule to keep in sync, and no
//! second manifest format to translate between. A shipped `SKILL.md` that
//! is valid and trusted therefore appears in preview exactly when — and
//! only when — it appears in the loaded set.
//!
//! [`run`] consumes the one manifest format — an object with a `files`
//! array of `{path, valid, trusted}` rows (a bare array is also accepted
//! as shorthand for `files`) — and returns a receipt naming the preview,
//! the loader result, and the excluded paths, so a caller can reconcile
//! `preview == loader` from the receipt itself.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-skill-discovery/1";

/// One discovered skill file: the single manifest row format.
///
/// `path` is the skill file path (for example a shipped `SKILL.md`),
/// `valid` says the file passed validation, and `trusted` says its
/// source is trusted. Both flags are required to load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillFile {
    pub path: String,
    pub valid: bool,
    pub trusted: bool,
}

/// The one loadability predicate shared by preview and loader.
///
/// A file is loadable exactly when it is valid and trusted. Invalid or
/// untrusted files are excluded by both [`preview`] and [`loader`]
/// because both select through this function and no other.
fn loadable(file: &SkillFile) -> bool {
    file.valid && file.trusted
}

/// The loadable paths in `files`, in manifest order.
///
/// This is the single selector behind both [`preview`] and [`loader`];
/// neither public function filters on its own.
fn select_loadable(files: &[SkillFile]) -> Vec<String> {
    files
        .iter()
        .filter(|file| loadable(file))
        .map(|file| file.path.clone())
        .collect()
}

/// Preview the skill files that would load: the valid, trusted paths.
///
/// By construction this equals [`loader`] for the same input, because
/// both return [`select_loadable`] over the shared [`loadable`]
/// predicate.
pub fn preview(files: &[SkillFile]) -> Vec<String> {
    select_loadable(files)
}

/// Load the skill files in `files`: the valid, trusted paths.
///
/// By construction this equals [`preview`] for the same input, because
/// both return [`select_loadable`] over the shared [`loadable`]
/// predicate.
pub fn loader(files: &[SkillFile]) -> Vec<String> {
    select_loadable(files)
}

/// Parse one manifest row, rejecting malformed rows instead of guessing.
///
/// `path` must be a non-empty string and `valid`/`trusted` must be
/// booleans; a missing or mistyped field is an error naming the row, so
/// a malformed manifest can never silently shrink the loaded set.
fn parse_file(row: &Value, index: usize) -> Result<SkillFile> {
    let path = row
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| anyhow!("files[{index}]: missing 'path' string"))?
        .to_string();
    let valid = row
        .get("valid")
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow!("files[{index}]: missing 'valid' boolean"))?;
    let trusted = row
        .get("trusted")
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow!("files[{index}]: missing 'trusted' boolean"))?;
    Ok(SkillFile {
        path,
        valid,
        trusted,
    })
}

/// CLI-shaped entry point: read the manifest from a JSON object with a
/// `files` array (or a bare array of the same rows) and return a receipt
/// with `preview`, `loader`, `loadable`, `preview_eq_loader`,
/// `excluded`, `file_count` and `loadable_count`.
///
/// `preview` and `loader` in the receipt come from the same selector, so
/// `preview_eq_loader` is `true` by construction, not by comparison of
/// two independent results.
pub fn run(args: &Value) -> Result<Value> {
    let rows = match args {
        Value::Array(_) => args.as_array().expect("array checked above"),
        _ => args
            .get("files")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("missing 'files' array"))?,
    };
    let mut files = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        files.push(parse_file(row, index)?);
    }
    let previewed = preview(&files);
    let loaded = loader(&files);
    let preview_eq_loader = previewed == loaded;
    let loadable_count = previewed.len();
    let excluded: Vec<String> = files
        .iter()
        .filter(|file| !loadable(file))
        .map(|file| file.path.clone())
        .collect();
    Ok(json!({
        "schema": SCHEMA,
        "preview": previewed,
        "loader": loaded,
        "loadable": select_loadable(&files),
        "preview_eq_loader": preview_eq_loader,
        "excluded": excluded,
        "file_count": files.len(),
        "loadable_count": loadable_count,
    }))
}
