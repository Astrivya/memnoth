//! Wave-6 MC-45 — Governed-defaults equality.
//!
//! The advertised set — the defaults a caller is told it may list and use —
//! must be exactly the callable set — the defaults that can actually be
//! invoked. [`check`] compares the two as sets (sorted compare): a name
//! advertised but not callable, or callable but not advertised, makes the
//! sets unequal, and the receipt names both sides. A name repeated inside
//! either input is flagged as a duplicate and also makes the sets unequal:
//! a governed list states each default once.
//!
//! The rule is pure — no files, no network, no clock — so the same receipt
//! is produced wherever the comparison runs. [`run`] is the JSON-shaped
//! entry point; it errors only on malformed input, never on a mismatch, so
//! an unequal comparison is reported rather than hidden behind an error.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-governed-defaults/1";

/// The values of `values` without repeats, in sorted order.
fn sorted_unique(values: &[String]) -> Vec<String> {
    values
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The values repeated inside `values`, each named once, in sorted order.
fn duplicates(values: &[String]) -> Vec<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for value in values {
        *counts.entry(value.as_str()).or_default() += 1;
    }
    counts
        .into_iter()
        .filter(|(_, count)| *count > 1)
        .map(|(value, _)| value.to_string())
        .collect()
}

/// Compare the advertised defaults against the callable defaults.
///
/// The sets are equal only when they are identical as sets (sorted compare)
/// and neither input repeats a value. The receipt names every
/// advertised-but-not-callable value under `advertised_not_callable`, every
/// callable-but-not-advertised value under `callable_not_advertised`, and
/// every repeated value under `advertised_duplicates` /
/// `callable_duplicates`, so a mismatch says exactly which names drifted.
pub fn check(advertised: &[String], callable: &[String]) -> Value {
    let advertised_set: BTreeSet<&str> = advertised.iter().map(String::as_str).collect();
    let callable_set: BTreeSet<&str> = callable.iter().map(String::as_str).collect();
    let advertised_not_callable: Vec<String> = advertised_set
        .difference(&callable_set)
        .map(|value| (*value).to_string())
        .collect();
    let callable_not_advertised: Vec<String> = callable_set
        .difference(&advertised_set)
        .map(|value| (*value).to_string())
        .collect();
    let advertised_duplicates = duplicates(advertised);
    let callable_duplicates = duplicates(callable);
    // Equality is set identity with no repeats: identical sorted sets with a
    // duplicate on either side still do not state each default once.
    let equal = advertised_not_callable.is_empty()
        && callable_not_advertised.is_empty()
        && advertised_duplicates.is_empty()
        && callable_duplicates.is_empty();
    json!({
        "schema": SCHEMA,
        "equal": equal,
        "advertised": sorted_unique(advertised),
        "callable": sorted_unique(callable),
        "advertised_not_callable": advertised_not_callable,
        "callable_not_advertised": callable_not_advertised,
        "advertised_duplicates": advertised_duplicates,
        "callable_duplicates": callable_duplicates,
        "reason": if equal {
            "advertised set equals callable set"
        } else {
            "advertised set differs from callable set"
        },
    })
}

/// Read a required array-of-strings field from the arguments object.
fn string_array(args: &Value, name: &str) -> Result<Vec<String>> {
    let raw = args
        .get(name)
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing '{name}' string array"))?;
    raw.iter()
        .enumerate()
        .map(|(index, value)| {
            value
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| anyhow!("'{name}[{index}]' must be a string"))
        })
        .collect()
}

/// CLI-shaped entry point: read `advertised` and `callable` string arrays
/// from a JSON object and return the equality receipt from [`check`].
///
/// Errors when either field is missing, not an array, or holds a non-string
/// element, so malformed input can never be mistaken for an equality verdict.
pub fn run(args: &Value) -> Result<Value> {
    let advertised = string_array(args, "advertised")?;
    let callable = string_array(args, "callable")?;
    Ok(check(&advertised, &callable))
}
