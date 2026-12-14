//! Wave-6 MC-60 — sync host upgrade matrix.
//!
//! This is a pure core. It answers one narrow question: across hosts,
//! versions, and features, which cells are broken after an upgrade? Every
//! input arrives as a value; there is no I/O, no clock, no network and no
//! model work. Host, version, and feature names come from the input data
//! only — this module hard-codes no host or feature name of its own.
//!
//! The module is self-contained — it depends only on `anyhow` and
//! `serde_json` and names no other module — so it can be compiled on its
//! own or pulled into a test directly with `#[path]`.
//!
//! # Verdict rules
//!
//! * [`matrix`] takes one [`Cell`] per host × version × feature
//!   combination, with `works` recording whether that feature worked for
//!   that host at that version.
//! * A cell with `works == false` is a break. Each broken cell is named
//!   as `host@version/feature`, so a break can be traced to the exact
//!   combination that failed and never reads as a bare count.
//! * `features_with_any_break` names every feature with at least one
//!   broken cell, per feature. `hosts_fully_ok` counts the distinct hosts
//!   with no broken cell at any version or for any feature.
//! * The receipt is `clean` only when there is at least one cell and no
//!   broken cell. An empty matrix reports `status: "empty"` with
//!   `clean: false`: no cells is honest "nothing was checked", never a
//!   vacuous all-ok.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-host-upgrade-matrix/1";

/// One cell of the matrix: whether `feature` worked for `host` at
/// `version` after the upgrade under test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// Host this cell was observed on.
    pub host: String,
    /// Version of the host this cell was observed at.
    pub version: String,
    /// Feature exercised in this cell.
    pub feature: String,
    /// Whether the feature worked in this cell.
    pub works: bool,
}

impl Cell {
    /// Build a cell for `host` at `version` exercising `feature`.
    pub fn new(
        host: impl Into<String>,
        version: impl Into<String>,
        feature: impl Into<String>,
        works: bool,
    ) -> Self {
        Self {
            host: host.into(),
            version: version.into(),
            feature: feature.into(),
            works,
        }
    }

    /// The `host@version/feature` label naming this cell.
    pub fn label(&self) -> String {
        format!("{}@{}/{}", self.host, self.version, self.feature)
    }
}

/// Build the upgrade-matrix receipt for `cells`.
///
/// The receipt names every broken cell as `host@version/feature`, lists
/// each feature with any break in `features_with_any_break`, counts the
/// hosts with no break at all in `hosts_fully_ok` (with the names in
/// `hosts_fully_ok_names`), and breaks counts down per feature. An empty
/// slice yields an honest empty receipt, not a clean one.
pub fn matrix(cells: &[Cell]) -> Value {
    let mut hosts: BTreeSet<String> = BTreeSet::new();
    let mut broken_hosts: BTreeSet<String> = BTreeSet::new();
    let mut broken_features: BTreeSet<String> = BTreeSet::new();
    let mut broken_cells: Vec<String> = Vec::new();
    let mut breakage: Vec<Value> = Vec::new();
    let mut per_feature: BTreeMap<String, (usize, usize, Vec<String>)> = BTreeMap::new();
    let mut working = 0usize;

    for cell in cells {
        hosts.insert(cell.host.clone());
        let entry = per_feature
            .entry(cell.feature.clone())
            .or_insert((0, 0, Vec::new()));
        entry.0 += 1;
        if cell.works {
            working += 1;
        } else {
            let label = cell.label();
            broken_hosts.insert(cell.host.clone());
            broken_features.insert(cell.feature.clone());
            broken_cells.push(label.clone());
            breakage.push(json!({
                "cell": label,
                "host": cell.host,
                "version": cell.version,
                "feature": cell.feature,
                "works": false,
            }));
            entry.1 += 1;
            entry.2.push(label);
        }
    }

    let fully_ok_names: Vec<String> = hosts
        .iter()
        .filter(|host| !broken_hosts.contains(*host))
        .cloned()
        .collect();
    let fully_ok = fully_ok_names.len();
    let features: Vec<Value> = per_feature
        .iter()
        .map(|(feature, (total, broken, feature_broken_cells))| {
            json!({
                "feature": feature,
                "total": total,
                "broken": broken,
                "broken_cells": feature_broken_cells,
            })
        })
        .collect();

    let clean = !cells.is_empty() && broken_cells.is_empty();
    let status = if cells.is_empty() {
        "empty"
    } else if clean {
        "clean"
    } else {
        "broken"
    };

    json!({
        "kind": "host_upgrade_matrix",
        "schema": SCHEMA,
        "status": status,
        "clean": clean,
        "total": cells.len(),
        "working": working,
        "broken": broken_cells.len(),
        "host_count": hosts.len(),
        "feature_count": per_feature.len(),
        "hosts_fully_ok": fully_ok,
        "hosts_fully_ok_names": fully_ok_names,
        "hosts_with_any_break": broken_hosts.iter().collect::<Vec<_>>(),
        "features_with_any_break": broken_features.iter().collect::<Vec<_>>(),
        "features": features,
        "broken_cells": broken_cells,
        "breakage": breakage,
    })
}

/// Parse one cell entry: an object with `host`, `version`, and `feature`
/// strings plus a `works` boolean (alias `ok` or `working`), or a
/// four-element `[host, version, feature, works]` array. `field` and
/// `index` name the entry in error messages.
fn parse_cell(entry: &Value, field: &str, index: usize) -> Result<Cell> {
    let at = format!("{field}[{index}]");
    if let Some(parts) = entry.as_array() {
        let strings: Option<Vec<String>> = parts
            .iter()
            .take(3)
            .map(|part| part.as_str().map(str::to_owned))
            .collect();
        let strings = strings.filter(|parts| parts.len() == 3).ok_or_else(|| {
            anyhow!("each '{at}' entry array must be [host, version, feature, works]")
        })?;
        let works = parts.get(3).and_then(Value::as_bool).ok_or_else(|| {
            anyhow!("each '{at}' entry array must be [host, version, feature, works]")
        })?;
        let [host, version, feature] = strings.try_into().expect("three parts checked");
        return Ok(Cell::new(host, version, feature, works));
    }
    let field_str = |name: &str| -> Result<String> {
        let text = entry
            .get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("each '{at}' entry needs a '{name}' string"))?;
        if text.trim().is_empty() {
            return Err(anyhow!(
                "each '{at}' entry needs a non-empty '{name}' string"
            ));
        }
        Ok(text.to_owned())
    };
    let works = entry
        .get("works")
        .or_else(|| entry.get("ok"))
        .or_else(|| entry.get("working"))
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow!("each '{at}' entry needs a 'works' boolean"))?;
    Ok(Cell::new(
        field_str("host")?,
        field_str("version")?,
        field_str("feature")?,
        works,
    ))
}

/// CLI-shaped entry point: build the upgrade-matrix receipt from cells
/// supplied as JSON and return the receipt from [`matrix`].
///
/// Input is an object with one optional field:
///
/// * `cells` (alias `entries`, `rows`, or `matrix`) — one entry per
///   host × version × feature combination, each an object
///   `{"host", "version", "feature", "works"}` or a
///   `[host, version, feature, works]` array. A bare top-level array of
///   entries is also accepted. Absent input is an empty matrix, reported
///   honestly as empty rather than clean.
///
/// Errors on malformed input, so a bad call can never be mistaken for a
/// checked, working matrix.
pub fn run(args: &Value) -> Result<Value> {
    let entries: Vec<Value>;
    let field = if let Some(array) = args.as_array() {
        entries = array.clone();
        "cells"
    } else if args.is_object() || args.is_null() {
        let name = ["cells", "entries", "rows", "matrix"]
            .iter()
            .find(|name| args.get(**name).is_some())
            .copied();
        entries = match name {
            None => Vec::new(),
            Some(name) => args
                .get(name)
                .and_then(Value::as_array)
                .ok_or_else(|| anyhow!("'{name}' must be an array"))?
                .clone(),
        };
        name.unwrap_or("cells")
    } else {
        return Err(anyhow!("'args' must be an object or an array"));
    };
    let cells: Vec<Cell> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| parse_cell(entry, field, index))
        .collect::<Result<Vec<Cell>>>()?;
    Ok(matrix(&cells))
}
