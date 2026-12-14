//! Wave-6 P0-13 — shelf honesty: named diff between the shelf and the wire.
//!
//! The shelf is the set of `(key, value)` pairs a caller displays or
//! publishes; the wire is the set the caller actually received. [`diff`]
//! compares the two sets and names every key that disagrees: present on
//! the shelf but absent from the wire (`missing_in_wire`), present on
//! the wire but absent from the shelf (`missing_in_shelf`), or present
//! in both with different values (`value_mismatch`). Keys are named, in
//! sorted order, so a gate can fail on the exact key instead of on a
//! bare count.
//!
//! `clean` is true only when the two sides are identical as sets of
//! `(key, value)` pairs. Comparison is exact string equality — `"10"`
//! and `"10.0"` mismatch; callers normalise values before handing them
//! in. When a key appears twice on one side, the first pair wins and
//! the duplicate is not counted.
//!
//! The module is self-contained — it depends only on `anyhow` and
//! `serde_json` and names no other module — so it can be compiled on
//! its own or pulled into a test directly with `#[path]`. It does no
//! I/O and holds no built-in values: both sides are caller inputs.
//!
//! This is a local shelf-vs-wire receipt checker only: it grades
//! caller-supplied pairs and does not prove the P0-13 gap is fully
//! closed end to end. The site receipt is a separate check in
//! `marketing/scripts/pricing-receipt.mjs`.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-shelf-diff/1";

/// Compare shelf pairs against wire pairs, naming every key that drifts.
///
/// `shelf` and `wire` supply `(key, value)` pairs; the first pair naming
/// a key wins on each side. The receipt carries three sorted lists —
/// `missing_in_wire` and `missing_in_shelf` as bare key names, and
/// `value_mismatch` as `{"key", "shelf", "wire"}` rows — plus distinct
/// key counts (`shelf_count`, `wire_count`, and `checked`, the size of
/// the union of keys) and `diff_count`, the total number of named keys.
/// `clean` is true only when all three lists are empty.
pub fn diff(shelf: &[(String, String)], wire: &[(String, String)]) -> Value {
    let shelf_map = first_wins(shelf);
    let wire_map = first_wins(wire);

    let mut missing_in_wire = Vec::new();
    let mut value_mismatch = Vec::new();
    for (key, shelf_value) in &shelf_map {
        match wire_map.get(key) {
            None => missing_in_wire.push(key),
            Some(wire_value) if wire_value != shelf_value => {
                value_mismatch.push(json!({
                    "key": key,
                    "shelf": shelf_value,
                    "wire": wire_value,
                }));
            }
            Some(_) => {}
        }
    }
    let missing_in_shelf: Vec<&String> = wire_map
        .keys()
        .filter(|key| !shelf_map.contains_key(*key))
        .collect();

    let clean =
        missing_in_wire.is_empty() && missing_in_shelf.is_empty() && value_mismatch.is_empty();
    let checked = shelf_map
        .keys()
        .chain(wire_map.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .len();

    json!({
        "kind": "shelf_diff",
        "schema": SCHEMA,
        "clean": clean,
        "checked": checked,
        "shelf_count": shelf_map.len(),
        "wire_count": wire_map.len(),
        "diff_count": missing_in_wire.len() + missing_in_shelf.len() + value_mismatch.len(),
        "missing_in_wire": missing_in_wire,
        "missing_in_shelf": missing_in_shelf,
        "value_mismatch": value_mismatch,
    })
}

/// CLI-shaped entry point: read shelf and wire pairs from a JSON object
/// and return the [`diff`] receipt.
///
/// Input is an object with two optional fields, `shelf` and `wire`. Each
/// is either an array of `[key, value]` string pairs (or of
/// `{"key": "...", "value": "..."}` objects) or an object mapping each
/// key to its value string. A missing field reads as an empty side.
///
/// Errors on malformed input, so a bad call can never be mistaken for a
/// healthy, empty check.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        return Err(anyhow!("shelf_diff arguments must be a JSON object"));
    }

    let shelf = match args.get("shelf") {
        Some(raw_shelf) => pairs_from_value(raw_shelf, "shelf")?,
        None => Vec::new(),
    };
    let wire = match args.get("wire") {
        Some(raw_wire) => pairs_from_value(raw_wire, "wire")?,
        None => Vec::new(),
    };

    Ok(diff(&shelf, &wire))
}

fn first_wins(pairs: &[(String, String)]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for (key, value) in pairs {
        map.entry(key.clone()).or_insert_with(|| value.clone());
    }
    map
}

fn pairs_from_value(value: &Value, field: &str) -> Result<Vec<(String, String)>> {
    if let Some(entries) = value.as_array() {
        let mut pairs = Vec::with_capacity(entries.len());
        for entry in entries {
            pairs.push(pair_from_value(entry, field)?);
        }
        return Ok(pairs);
    }
    if let Some(map) = value.as_object() {
        let mut pairs = Vec::with_capacity(map.len());
        for (key, raw_value) in map {
            let text = raw_value
                .as_str()
                .ok_or_else(|| anyhow!("each '{field}' value must be a string"))?;
            pairs.push((key.clone(), text.to_string()));
        }
        return Ok(pairs);
    }
    Err(anyhow!(
        "'{field}' must be an array of [key, value] pairs or an object mapping keys to values"
    ))
}

fn pair_from_value(value: &Value, field: &str) -> Result<(String, String)> {
    let malformed = || {
        anyhow!(
            "each '{field}' entry must be a [key, value] pair or an object with 'key' and 'value' strings"
        )
    };
    if let Some(pair) = value.as_array() {
        if pair.len() != 2 {
            return Err(malformed());
        }
        let key = pair[0].as_str().ok_or_else(malformed)?;
        let text = pair[1].as_str().ok_or_else(malformed)?;
        return Ok((key.to_string(), text.to_string()));
    }
    if value.is_object() {
        let key = value
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(malformed)?;
        let text = value
            .get("value")
            .and_then(Value::as_str)
            .ok_or_else(malformed)?;
        return Ok((key.to_string(), text.to_string()));
    }
    Err(malformed())
}
