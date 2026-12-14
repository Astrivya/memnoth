//! Poisoned-memory quarantine service: the propagation-gain gate (F65).
//!
//! This is not the antibiotics detector. That module inspects memory text
//! for poison patterns and names suspect entries. This module never reads
//! memory text: it receives one score per key measured under two
//! conditions and decides whether hosted propagation may ship at all.
//!
//! * `local` — the local-only baseline: a key's score with no hosted
//!   propagation admitted.
//! * `hosted` — the same key's score when hosted propagation is admitted.
//!
//! A score is higher-is-better (for example, retained correct recall for
//! that key). Only keys present with a finite score in both slices are
//! compared, so the denominator of each mean is the shared-key count —
//! never the size of either slice alone. The propagation gain is
//! `hosted_mean - local_mean` over those shared keys. The gate ships only
//! on a strictly positive gain; zero, negative, or no shared keys means
//! the propagation stays quarantined (`kill`). No evidence never ships.
//!
//! Duplicate keys within one slice keep their last finite score, and
//! non-finite scores are excluded and counted in the receipt.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-quarantine-service/1";

/// Ship only on a strictly positive gain. Zero, negative, and NaN gains
/// all kill: a NaN comparison is false, so absence of a measurable gain
/// can never pass the gate.
pub fn verdict(gain: f64) -> &'static str {
    if gain > 0.0 { "ship" } else { "kill" }
}

/// Index `entries` by key. The last finite score for a key wins;
/// non-finite scores are dropped and counted.
fn index(entries: &[(String, f64)]) -> (BTreeMap<String, f64>, usize) {
    let mut map = BTreeMap::new();
    let mut non_finite = 0;
    for (key, score) in entries {
        if score.is_finite() {
            map.insert(key.clone(), *score);
        } else {
            non_finite += 1;
        }
    }
    (map, non_finite)
}

/// A non-finite aggregate (only reachable by overflow of finite scores)
/// is emitted as 0, so the receipt stays numeric and the gate kills.
fn finite_or_zero(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

/// Compare `hosted` against the `local`-only baseline over their shared
/// keys and return the gate receipt, denominators included.
///
/// `gain` is `hosted_mean - local_mean`, where each mean's denominator
/// is the shared-key count reported as `common_count` (also
/// `local_denominator` and `hosted_denominator`). With no shared keys
/// both means are 0, the gain is 0, and the verdict is `kill`.
pub fn evaluate(local: &[(String, f64)], hosted: &[(String, f64)]) -> Value {
    let (local_map, local_non_finite) = index(local);
    let (hosted_map, hosted_non_finite) = index(hosted);

    let mut local_common_sum = 0.0;
    let mut hosted_common_sum = 0.0;
    let mut common_count = 0usize;
    for (key, local_score) in &local_map {
        if let Some(hosted_score) = hosted_map.get(key) {
            local_common_sum += local_score;
            hosted_common_sum += hosted_score;
            common_count += 1;
        }
    }

    let denominator = common_count as f64;
    let local_mean = if common_count > 0 {
        local_common_sum / denominator
    } else {
        0.0
    };
    let hosted_mean = if common_count > 0 {
        hosted_common_sum / denominator
    } else {
        0.0
    };
    let gain = finite_or_zero(hosted_mean - local_mean);
    let verdict = verdict(gain);

    let local_only_keys: Vec<String> = local_map
        .keys()
        .filter(|key| !hosted_map.contains_key(*key))
        .cloned()
        .collect();
    let hosted_only_keys: Vec<String> = hosted_map
        .keys()
        .filter(|key| !local_map.contains_key(*key))
        .cloned()
        .collect();

    json!({
        "schema": SCHEMA,
        "action": "evaluate",
        "local_count": local.len(),
        "hosted_count": hosted.len(),
        "local_distinct_count": local_map.len(),
        "hosted_distinct_count": hosted_map.len(),
        "common_count": common_count,
        "local_denominator": common_count,
        "hosted_denominator": common_count,
        "denominators": {
            "local": common_count,
            "hosted": common_count,
            "common": common_count,
        },
        "local_common_sum": finite_or_zero(local_common_sum),
        "hosted_common_sum": finite_or_zero(hosted_common_sum),
        "local_mean": finite_or_zero(local_mean),
        "local_baseline": finite_or_zero(local_mean),
        "hosted_mean": finite_or_zero(hosted_mean),
        "gain": gain,
        "propagation_gain": gain,
        "verdict": verdict,
        "ship": verdict == "ship",
        "local_only_keys": local_only_keys,
        "hosted_only_keys": hosted_only_keys,
        "local_non_finite_count": local_non_finite,
        "hosted_non_finite_count": hosted_non_finite,
    })
}

/// Read `[key, score]` pairs from `raw`, named `field` in errors. An
/// object of `key: score` is accepted as the same pairs.
fn scored_value(raw: &Value, field: &str) -> Result<Vec<(String, f64)>> {
    match raw {
        Value::Array(entries) => entries
            .iter()
            .map(|entry| {
                let pair = entry
                    .as_array()
                    .ok_or_else(|| anyhow!("'{field}' entries must be [key, score] arrays"))?;
                if pair.len() != 2 {
                    return Err(anyhow!("'{field}' entry must have exactly two fields"));
                }
                let key = pair[0]
                    .as_str()
                    .ok_or_else(|| anyhow!("'{field}' entry key must be a string"))?;
                let score = pair[1]
                    .as_f64()
                    .ok_or_else(|| anyhow!("'{field}' entry score must be a number"))?;
                if !score.is_finite() {
                    return Err(anyhow!("'{field}' entry score must be finite"));
                }
                Ok((key.to_string(), score))
            })
            .collect(),
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| {
                let score = value
                    .as_f64()
                    .ok_or_else(|| anyhow!("'{field}' entry score must be a number"))?;
                if !score.is_finite() {
                    return Err(anyhow!("'{field}' entry score must be finite"));
                }
                Ok((key.clone(), score))
            })
            .collect(),
        _ => Err(anyhow!("'{field}' must be an array of [key, score] pairs")),
    }
}

/// First present field among `names`, named by that field in errors.
fn pick<'value>(
    args: &'value Value,
    names: &[&'static str],
) -> Result<(&'static str, &'value Value)> {
    names
        .iter()
        .find_map(|name| args.get(*name).map(|value| (*name, value)))
        .ok_or_else(|| anyhow!("missing '{}' array", names[0]))
}

/// CLI-shaped entry point.
///
/// `local` (aliases `local_only`, `baseline`, `local_scores`) and
/// `hosted` (aliases `hosted_scores`, `propagated`, `with_hosted`) are
/// arrays of `[key, score]` pairs; an optional `action: "evaluate"`
/// selects the same gate explicitly. Unknown actions and malformed
/// inputs are errors, never silent defaults.
pub fn run(args: &Value) -> Result<Value> {
    if let Some(action) = args.get("action") {
        let action = action
            .as_str()
            .ok_or_else(|| anyhow!("'action' must be a string"))?;
        if action != "evaluate" {
            return Err(anyhow!("unknown quarantine-service action '{action}'"));
        }
    }
    let (local_field, local_raw) =
        pick(args, &["local", "local_only", "baseline", "local_scores"])?;
    let local = scored_value(local_raw, local_field)?;
    let (hosted_field, hosted_raw) = pick(
        args,
        &["hosted", "hosted_scores", "propagated", "with_hosted"],
    )?;
    let hosted = scored_value(hosted_raw, hosted_field)?;
    Ok(evaluate(&local, &hosted))
}
