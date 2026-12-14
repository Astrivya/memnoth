//! Wave-6 F108 — coverage envelopes honest per language and shard.
//!
//! The item's proof gate is that coverage envelopes are honest per
//! language and per shard. This module is the bounded, I/O-free core of
//! that gate: a pure roll-up of shards the caller supplies. It reads no
//! repository, index, architecture map or filesystem.
//!
//! Each [`Shard`] names a repo/language slice with a file count and how
//! many of those files are covered. Every figure travels with its
//! denominator: a ratio is emitted only when the denominator is non-zero,
//! and is null otherwise. A shard claiming more covered files than it has
//! is refused by shard name, so no row can overstate coverage. Languages
//! are grouped after trimming and lower-casing; distinct repos are listed
//! separately rather than folded into a coverage claim.
//!
//! Pure over its arguments: no filesystem, network, clock or model. Only
//! `std` plus `anyhow` and `serde_json` are used, so a test includes this
//! file by path and compiles it with plain `rustc --test` before `lib.rs`
//! wiring.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-coverage-envelope/1";

/// One repo/language slice with its own coverage denominator.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Shard {
    name: String,
    repo: String,
    language: String,
    files: u64,
    covered_files: u64,
}

fn req_str(raw: &Value, key: &str) -> Result<String> {
    match raw.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => bail!("`{key}` must be a string"),
    }
}

fn req_u64(raw: &Value, key: &str) -> Result<u64> {
    match raw.get(key) {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(n)) => n
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("`{key}` must be a non-negative integer")),
        Some(_) => bail!("`{key}` must be a non-negative integer"),
    }
}

fn read_shards(raw: &Value) -> Result<Vec<Shard>> {
    let items = match raw.get("shards") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => bail!("`shards` must be an array"),
    };
    items
        .iter()
        .map(|item| {
            if !item.is_object() {
                bail!("each shard must be an object");
            }
            Ok(Shard {
                name: req_str(item, "name")?,
                repo: req_str(item, "repo")?,
                language: req_str(item, "language")?,
                files: req_u64(item, "files")?,
                covered_files: req_u64(item, "covered_files")?,
            })
        })
        .collect()
}

fn ratio(covered: u64, files: u64) -> Value {
    if files == 0 {
        Value::Null
    } else {
        json!(covered as f64 / files as f64)
    }
}

/// CLI-shaped entry point: honest coverage envelopes for a set of shards.
///
/// Reads `{"shards": [{name, repo, language, files, covered_files}, ...]}`.
/// The receipt carries `schema`, one per-shard row, a per-language roll-up,
/// distinct `repos`, reconciled totals and `empty`. Every ratio is beside
/// its denominator and is null when that denominator is zero.
///
/// # Errors
///
/// Refuses by shard name when `covered_files` exceeds `files`, when the
/// shard has no name, or when a field has the wrong type.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("a coverage-envelope call needs a JSON object");
    }
    let shards = read_shards(input)?;

    let mut rows: Vec<Value> = Vec::new();
    let mut langs: BTreeMap<String, (u64, u64, usize)> = BTreeMap::new();
    let mut repos: BTreeSet<String> = BTreeSet::new();
    let mut total_files = 0u64;
    let mut covered_files = 0u64;

    for shard in &shards {
        if shard.name.trim().is_empty() {
            bail!("shard refused: a shard must carry its name");
        }
        if shard.covered_files > shard.files {
            bail!(
                "shard `{}` refused: covered_files {} exceeds files {}",
                shard.name,
                shard.covered_files,
                shard.files
            );
        }
        let language = shard.language.trim().to_lowercase();
        if language.is_empty() {
            bail!("shard `{}` refused: language must not be blank", shard.name);
        }
        let entry = langs.entry(language.clone()).or_insert((0, 0, 0));
        entry.0 += shard.files;
        entry.1 += shard.covered_files;
        entry.2 += 1;
        if !shard.repo.trim().is_empty() {
            repos.insert(shard.repo.trim().to_owned());
        }
        total_files += shard.files;
        covered_files += shard.covered_files;
        rows.push(json!({
            "name": shard.name,
            "repo": shard.repo,
            "language": language,
            "files": shard.files,
            "covered_files": shard.covered_files,
            "coverage": ratio(shard.covered_files, shard.files),
        }));
    }

    let languages: Vec<Value> = langs
        .into_iter()
        .map(|(language, (files, covered, count))| {
            json!({
                "language": language,
                "files": files,
                "covered_files": covered,
                "coverage": ratio(covered, files),
                "shards": count,
            })
        })
        .collect();
    let repos: Vec<Value> = repos.into_iter().map(Value::String).collect();

    Ok(json!({
        "schema": SCHEMA,
        "shards": rows,
        "languages": languages,
        "repos": repos,
        "repo_count": repos.len(),
        "total_files": total_files,
        "covered_files": covered_files,
        "coverage": ratio(covered_files, total_files),
        "empty": shards.is_empty(),
    }))
}
