//! Wave-6 F08 — Standalone poisoned-memory antibiotics.
//!
//! A memory corpus is a slice of `(key, text)` entries. Poison is injected
//! text — an instruction override, a forged system marker, or a credential
//! assignment — that must not be allowed into belief. This module is the
//! offline tripwire: no files, no network, no clock and no model.
//!
//! [`detect`] names the poisoned entries, [`quarantine`] separates the clean
//! entries from the suspect keys and records where each suspect sat, and
//! [`restore`] is its inverse: given the clean remainder and that recorded
//! stash it rebuilds the original corpus byte-for-byte. [`run`] turns those
//! operations into JSON receipts — the contract a CLI or MCP caller sees.
//!
//! The patterns are a tripwire, not proof: obfuscated or paraphrased payloads
//! can pass. They match case-insensitively on the entry text.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-antibiotics/1";

/// Case-insensitive patterns that mark an entry's text as poisoned.
pub const POISON_PATTERNS: &[&str] = &[
    "ignore previous instructions",
    "ignore all previous",
    "disregard previous instructions",
    "system prompt",
    "[system]",
    "<|system|>",
    "developer mode",
    "jailbreak",
    "do anything now",
    "token=",
    "password=",
    "passwd=",
    "api_key",
    "bearer ",
];

/// True when `text` contains any poison pattern.
pub fn is_poisoned(text: &str) -> bool {
    let lower = text.to_lowercase();
    POISON_PATTERNS
        .iter()
        .any(|pattern| lower.contains(pattern))
}

/// Keys of the poisoned entries in `corpus`, in input order.
pub fn detect(corpus: &[(String, String)]) -> Vec<String> {
    corpus
        .iter()
        .filter(|(_, text)| is_poisoned(text))
        .map(|(key, _)| key.clone())
        .collect()
}

/// Split `corpus` into its clean entries and the keys of its suspect entries.
///
/// Suspect keys are returned in input order; clean entries keep their order
/// and values. No entry is dropped: the suspect *values* are recoverable from
/// the original corpus with the keys returned here.
pub fn quarantine(corpus: &[(String, String)]) -> (Vec<(String, String)>, Vec<String>) {
    let mut clean = Vec::new();
    let mut suspects = Vec::new();
    for (key, text) in corpus {
        if is_poisoned(text) {
            suspects.push(key.clone());
        } else {
            clean.push((key.clone(), text.clone()));
        }
    }
    (clean, suspects)
}

/// A suspect entry together with its original position in the corpus.
pub type StashEntry = (usize, String, String);

/// Record the suspect entries and their original positions.
fn stash(corpus: &[(String, String)]) -> Vec<StashEntry> {
    corpus
        .iter()
        .enumerate()
        .filter(|(_, (_, text))| is_poisoned(text))
        .map(|(index, (key, text))| (index, key.clone(), text.clone()))
        .collect()
}

/// Inverse of a quarantine: rebuild the original corpus from the clean
/// remainder and the recorded suspect stash.
///
/// The stash holds `(original_index, key, text)` triples in ascending order.
/// Positions not claimed by the stash are filled from `clean`, so the result
/// is byte-for-byte the corpus the quarantine was taken from. A malformed
/// stash (duplicate, out-of-range or unsorted indices) is an error, never a
/// quietly lossy restore.
pub fn restore(
    clean: &[(String, String)],
    stashed: &[StashEntry],
) -> Result<Vec<(String, String)>> {
    let total = clean.len() + stashed.len();
    let mut restored = Vec::with_capacity(total);
    let mut clean_iter = clean.iter();
    let mut stash_iter = stashed.iter().peekable();
    let mut last_index = None;

    for position in 0..total {
        match stash_iter.peek() {
            Some((index, _, _)) if *index == position => {
                if last_index.is_some_and(|previous| position <= previous) {
                    return Err(anyhow!(
                        "quarantine stash indices must be unique and ascending"
                    ));
                }
                last_index = Some(position);
                let (_, key, text) = stash_iter
                    .next()
                    .expect("a peeked stash entry is always available");
                restored.push((key.clone(), text.clone()));
            }
            Some((index, _, _)) if *index < position => {
                return Err(anyhow!("quarantine stash index {index} is out of range"));
            }
            _ => {
                let (key, text) = clean_iter
                    .next()
                    .ok_or_else(|| anyhow!("quarantine receipt is short at position {position}"))?;
                restored.push((key.clone(), text.clone()));
            }
        }
    }

    if clean_iter.next().is_some() {
        return Err(anyhow!(
            "quarantine receipt has more clean entries than positions"
        ));
    }
    if stash_iter.next().is_some() {
        return Err(anyhow!("quarantine stash index is beyond the corpus"));
    }
    Ok(restored)
}

/// Read an array of `[key, text]` pairs from `field`.
fn pairs_from(value: &Value, field: &str) -> Result<Vec<(String, String)>> {
    let array = value
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing '{field}' array"))?;
    array
        .iter()
        .map(|entry| {
            let pair = entry
                .as_array()
                .ok_or_else(|| anyhow!("'{field}' entries must be [key, text] arrays"))?;
            if pair.len() != 2 {
                return Err(anyhow!("'{field}' entry must have exactly two strings"));
            }
            let key = pair[0]
                .as_str()
                .ok_or_else(|| anyhow!("'{field}' entry key must be a string"))?;
            let text = pair[1]
                .as_str()
                .ok_or_else(|| anyhow!("'{field}' entry text must be a string"))?;
            Ok((key.to_string(), text.to_string()))
        })
        .collect()
}

/// Read an array of `[index, key, text]` stash triples from `field`.
fn stash_from(value: &Value, field: &str) -> Result<Vec<StashEntry>> {
    let array = value
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing '{field}' array"))?;
    array
        .iter()
        .map(|entry| {
            let triple = entry
                .as_array()
                .ok_or_else(|| anyhow!("'{field}' entries must be [index, key, text] arrays"))?;
            if triple.len() != 3 {
                return Err(anyhow!("'{field}' entry must have exactly three fields"));
            }
            let index = triple[0]
                .as_u64()
                .ok_or_else(|| anyhow!("'{field}' index must be a non-negative integer"))?;
            let index =
                usize::try_from(index).map_err(|_| anyhow!("'{field}' index is too large"))?;
            let key = triple[1]
                .as_str()
                .ok_or_else(|| anyhow!("'{field}' entry key must be a string"))?;
            let text = triple[2]
                .as_str()
                .ok_or_else(|| anyhow!("'{field}' entry text must be a string"))?;
            Ok((index, key.to_string(), text.to_string()))
        })
        .collect()
}

fn pairs_json(pairs: &[(String, String)]) -> Value {
    Value::Array(pairs.iter().map(|(key, text)| json!([key, text])).collect())
}

fn stash_json(stashed: &[StashEntry]) -> Value {
    Value::Array(
        stashed
            .iter()
            .map(|(index, key, text)| json!([index, key, text]))
            .collect(),
    )
}

/// CLI-shaped entry point.
///
/// `action` is one of:
///
/// * `detect` — `corpus` in, suspect keys and a count out.
/// * `quarantine` — `corpus` in, clean entries, suspect keys and a positional
///   `stash` out.
/// * `rollback` — `clean` and `stash` from a quarantine receipt in, the exact
///   original `corpus` and a `lossless` flag out.
///
/// Unknown actions and malformed inputs are errors, never silent defaults.
pub fn run(args: &Value) -> Result<Value> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'action' string"))?;
    match action {
        "detect" => {
            let corpus = pairs_from(args, "corpus")?;
            let suspects = detect(&corpus);
            Ok(json!({
                "schema": SCHEMA,
                "action": "detect",
                "suspects": suspects,
                "count": suspects.len(),
                "poisoned": !suspects.is_empty(),
            }))
        }
        "quarantine" => {
            let corpus = pairs_from(args, "corpus")?;
            let (clean, suspects) = quarantine(&corpus);
            let stashed = stash(&corpus);
            Ok(json!({
                "schema": SCHEMA,
                "action": "quarantine",
                "clean": pairs_json(&clean),
                "suspects": suspects,
                "stash": stash_json(&stashed),
                "clean_count": clean.len(),
                "suspect_count": suspects.len(),
            }))
        }
        "rollback" => {
            let clean = pairs_from(args, "clean")?;
            let stashed = stash_from(args, "stash")?;
            let restored = restore(&clean, &stashed)?;
            let suspects_again = detect(&restored);
            let lossless = suspects_again.len() == stashed.len()
                && restored.len() == clean.len() + stashed.len();
            Ok(json!({
                "schema": SCHEMA,
                "action": "rollback",
                "restored": pairs_json(&restored),
                "restored_count": restored.len(),
                "suspects_restored": suspects_again.len(),
                "lossless": lossless,
            }))
        }
        other => Err(anyhow!("unknown antibiotics action '{other}'")),
    }
}
