//! Wave-6 HA-01 — leaf parity between the clap command surface and the registry.
//!
//! This is a pure core. It answers one narrow question in both directions:
//! does every leaf command clap parses have a registry row, and does every
//! registry row name a leaf clap parses? Every input arrives as a value; there
//! is no I/O, no clock, no network and no model work.
//!
//! The module is self-contained — it depends only on `anyhow` and `serde_json`
//! and names no other module — so it can be compiled on its own or pulled into
//! a test directly with `#[path]`.
//!
//! # Verdict rules
//!
//! * Names are leaf paths as single strings, joined with a space where a verb
//!   has subcommands (for example `"kg status"`), compared exactly.
//! * A leaf with no registry row is named in `missing_row`; a registry row
//!   with no leaf is named in `phantom_row`. Neither direction is dropped:
//!   a leaf the registry cannot describe and a row clap cannot parse are the
//!   same defect seen from opposite sides.
//! * Both name lists are sorted and de-duplicated, so a repeated name is one
//!   mismatch, not two, and the order inputs arrive in never changes the
//!   receipt.
//! * `clean` is true only when both lists are empty.

use std::collections::BTreeSet;

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-leaf-parity/1";

/// Compare clap `leaves` against registry `rows` and return a parity receipt.
///
/// `missing_row` names the leaves no registry row covers; `phantom_row` names
/// the rows no leaf backs. Both lists are sorted by name, duplicates in either
/// input collapse to one entry, and `matched` counts the names present on both
/// sides.
pub fn check(leaves: &[String], rows: &[String]) -> Value {
    let leaf_set: BTreeSet<&str> = leaves.iter().map(String::as_str).collect();
    let row_set: BTreeSet<&str> = rows.iter().map(String::as_str).collect();

    let missing_row: Vec<&str> = leaf_set.difference(&row_set).copied().collect();
    let phantom_row: Vec<&str> = row_set.difference(&leaf_set).copied().collect();

    let clean = missing_row.is_empty() && phantom_row.is_empty();
    let matched = leaf_set.len() - missing_row.len();

    json!({
        "kind": "leaf_parity",
        "schema": SCHEMA,
        "status": if clean { "clean" } else { "mismatch" },
        "clean": clean,
        "ok": clean,
        "total_leaves": leaf_set.len(),
        "total_rows": row_set.len(),
        "leaf_count": leaf_set.len(),
        "row_count": row_set.len(),
        "matched": matched,
        "missing_row": missing_row,
        "missing_rows": missing_row,
        "phantom_row": phantom_row,
        "phantom_rows": phantom_row,
        "missing_count": missing_row.len(),
        "phantom_count": phantom_row.len(),
    })
}

/// Parse one array-of-strings field from `args`, defaulting to empty when the
/// field (and its aliases) are absent. `field` names the input in errors.
fn parse_names(args: &Value, names: &[&str]) -> Result<Vec<String>> {
    let Some(field) = names.iter().find_map(|name| args.get(name)) else {
        return Ok(Vec::new());
    };
    let name = names
        .iter()
        .find(|name| args.get(**name).is_some())
        .expect("field found above");
    let entries = field
        .as_array()
        .ok_or_else(|| anyhow!("'{name}' must be an array"))?;
    entries
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("each '{name}' entry must be a string"))
        })
        .collect()
}

/// CLI-shaped entry point: compare leaf names against row names and return
/// the parity receipt from [`check`].
///
/// Input is an object with two optional fields:
///
/// * `leaves` (alias `clap_leaves` or `leaf_commands`) — the leaf command
///   paths clap parses, each a single space-joined string such as
///   `"kg status"`.
/// * `rows` (alias `registry_rows` or `registry`) — the registry row paths,
///   in the same string shape.
///
/// Errors on malformed input, so a bad call can never be mistaken for a
/// healthy, empty check.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() && !args.is_null() {
        return Err(anyhow!("'args' must be an object"));
    }
    let leaves = parse_names(args, &["leaves", "clap_leaves", "leaf_commands"])?;
    let rows = parse_names(args, &["rows", "registry_rows", "registry"])?;
    Ok(check(&leaves, &rows))
}
