//! Wave-6 HA-27 token budgeting: one estimator, stamped on every receipt, and
//! ceilings that actually bind.
//!
//! Token figures are only comparable within one estimator, so this module
//! has exactly one: characters divided by four, rounded up (empty text is
//! zero). Every receipt it emits names that estimator in `estimator_id`;
//! a receipt that named no estimator, or named a different one, could be
//! read against another surface's numbers and silently disagree.
//!
//! The ceiling is the other half. An override or an environment-sourced
//! floor must never raise it: the historical `max(ceiling, authored)` clamp
//! made the configured ceiling unable to bite. Here an override may only
//! tighten the ceiling, a floor is recorded but never applied, and
//! [`binds`] reports when the estimate exceeds the effective ceiling.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Declared schema of the receipt document.
pub const SCHEMA: &str = "mn-token-budget/1";

/// The one estimator this build stamps on its receipts: characters divided
/// by four, rounded up. The id is part of the receipt, not of the prose —
/// a figure without it cannot be compared with any other surface.
pub const ESTIMATOR_ID: &str = "chars-div-4-v1";

/// Characters charged per estimated token by [`ESTIMATOR_ID`].
pub const CHARS_PER_TOKEN: u64 = 4;

/// One token estimate: the estimator that produced it, and its ceiling
/// (rounded-up token count) for the text it measured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Estimate {
    /// The estimator that produced `ceil`; stamped verbatim on receipts.
    pub estimator_id: String,
    /// Estimated tokens: `chars / 4`, rounded up; empty text is `0`.
    pub ceil: u64,
}

impl Estimate {
    /// Estimate `text` under `estimator_id`, keeping the id with the figure
    /// so the two can never be separated downstream.
    pub fn new(estimator_id: &str, text: &str) -> Self {
        let (estimator_id, ceil) = estimate(estimator_id, text);
        Self { estimator_id, ceil }
    }
}

/// The one estimator: one token per four characters, rounded up.
///
/// Deterministic and model-free. `estimator_id` is stamped verbatim so a
/// caller holding an [`Estimate`] always holds its provenance; [`run`] is
/// the gate that refuses an id other than [`ESTIMATOR_ID`]. Counting is by
/// Unicode scalar value (`chars`), matching the other budget surfaces.
pub fn estimate(estimator_id: &str, text: &str) -> (String, u64) {
    let ceil = (text.chars().count() as u64).div_ceil(CHARS_PER_TOKEN);
    (estimator_id.to_string(), ceil)
}

/// Whether `ceiling` binds against an estimate of `est` tokens.
///
/// The ceiling binds when the estimate exceeds it: at exactly the ceiling
/// the text still fits, with nothing to spare. This is the predicate the
/// receipt enforces — a ceiling that an override or floor could raise
/// would not bind at all.
pub fn binds(est: u64, ceiling: u64) -> bool {
    est > ceiling
}

/// CLI-shaped entry point: estimate `text`, apply the ceiling, and return
/// the receipt.
///
/// Input fields (flat object):
///
/// * `estimator_id` — optional; must be [`ESTIMATOR_ID`] when present.
///   An unknown estimator is refused rather than stamped: a receipt
///   carrying a foreign id would claim a measurement this build did not
///   make. Missing means this build's estimator.
/// * `text` (or `content`) — the required string to estimate.
/// * `ceiling` (or `ceil`) — the required non-negative token ceiling.
/// * `override` / `override_ceiling` — optional; may only tighten the
///   ceiling (`min`), never raise it.
/// * `floor` / `env_floor` — optional environment-sourced floor; recorded
///   on the receipt but never applied, so it cannot raise the ceiling
///   either.
pub fn run(args: &Value) -> Result<Value> {
    let estimator_id = match args.get("estimator_id") {
        Some(value) => value
            .as_str()
            .ok_or_else(|| anyhow!("'estimator_id' must be a string"))?,
        None => ESTIMATOR_ID,
    };
    if estimator_id != ESTIMATOR_ID {
        bail!("unknown estimator '{estimator_id}'; this build's one estimator is {ESTIMATOR_ID}");
    }
    let text = args
        .get("text")
        .or_else(|| args.get("content"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'text' string"))?;
    let ceiling = required_u64(args, &["ceiling", "ceil"])?;
    let override_ceiling = optional_u64(args, &["override_ceiling", "override"])?;
    let floor = optional_u64(args, &["env_floor", "floor"])?;

    let est = Estimate::new(ESTIMATOR_ID, text);
    // An override may tighten, never raise: min, not max. The floor is not
    // consulted for the effective ceiling at all — applying it with max()
    // is exactly the clamp that stopped ceilings binding.
    let effective_ceiling = override_ceiling.map_or(ceiling, |over| over.min(ceiling));
    let bound = binds(est.ceil, effective_ceiling);

    Ok(json!({
        "schema": SCHEMA,
        "estimator_id": est.estimator_id,
        "ceil": est.ceil,
        "chars": text.chars().count(),
        "ceiling": ceiling,
        "effective_ceiling": effective_ceiling,
        "override_ceiling": override_ceiling,
        "floor": floor,
        "floor_would_raise": floor.is_some_and(|f| f > effective_ceiling),
        "binds": bound,
        "admitted": !bound,
    }))
}

fn required_u64(args: &Value, keys: &[&str]) -> Result<u64> {
    for key in keys {
        if let Some(value) = args.get(key) {
            return value
                .as_u64()
                .ok_or_else(|| anyhow!("'{key}' must be a non-negative integer"));
        }
    }
    Err(anyhow!("missing '{}' non-negative integer", keys[0]))
}

fn optional_u64(args: &Value, keys: &[&str]) -> Result<Option<u64>> {
    for key in keys {
        if let Some(value) = args.get(key) {
            return value
                .as_u64()
                .map(Some)
                .ok_or_else(|| anyhow!("'{key}' must be a non-negative integer"));
        }
    }
    Ok(None)
}
