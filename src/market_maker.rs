//! Wave-6 F30 — MCP market maker kill lane.
//!
//! A market maker needs a minimum supply of external MCP packs to be worth
//! running. [`viability`] is the whole gate: the caller passes the external pack
//! set, and a set smaller than [`MIN_EXTERNAL_PACKS`] is killed. A live pack set
//! is never assumed to be larger than it is — the count is measured from the
//! slice, not inferred from weights or names.
//!
//! Every answer carries a receipt with a *named* reason when the lane kills, so
//! a kill is auditable rather than silent. Live and kill are disjoint: a pack
//! set lands in exactly one of them, and `reason` is non-null exactly when the
//! decision is kill.
//!
//! This module is self-contained (`anyhow`/`serde_json` only) so it can be
//! included by path from `tests/market_maker.rs` before any CLI wiring lands.
//! The parent owns the `pub mod market_maker;` line in `src/lib.rs`.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt schema tag.
pub const SCHEMA: &str = "mn-market-maker/1";

/// Minimum number of external packs for the market maker to stay live.
pub const MIN_EXTERNAL_PACKS: usize = 10;

/// The two disjoint outcomes of a viability check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// The external pack set meets the minimum; the lane stays open.
    Live,
    /// The external pack set is below the minimum; the lane is killed.
    Kill,
}

impl Decision {
    /// Stable snake-case name for the decision.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Kill => "kill",
        }
    }

    /// Whether the lane stays open.
    pub fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }

    /// Whether the lane is killed.
    pub fn is_kill(self) -> bool {
        matches!(self, Self::Kill)
    }

    /// Named reason for a kill, or `None` when the lane is live.
    ///
    /// There is exactly one reason in this build, but returning an enum keeps
    /// the receipt honest: a future kill cause must be named too, not folded
    /// into the same string.
    pub fn reason(self) -> Option<KillReason> {
        match self {
            Self::Live => None,
            Self::Kill => Some(KillReason::InsufficientExternalPacks),
        }
    }
}

/// Why the market maker lane was killed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillReason {
    /// Fewer than [`MIN_EXTERNAL_PACKS`] external packs were supplied.
    InsufficientExternalPacks,
}

impl KillReason {
    /// Stable snake-case name for the reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InsufficientExternalPacks => "insufficient_external_packs",
        }
    }
}

/// Decide viability from the external pack set.
///
/// `packs` is the caller's external pack set; each row is `(name, weight)` and
/// the weight is evidence only — it never changes the decision. The count is
/// the exact length of the slice: ten packs are live, nine are killed.
pub fn viability(packs: &[(String, u64)]) -> Decision {
    if packs.len() < MIN_EXTERNAL_PACKS {
        Decision::Kill
    } else {
        Decision::Live
    }
}

/// Build the receipt for an external pack set.
///
/// Pure: no network, no state, no clock. `reason` mirrors [`Decision::reason`]
/// so the document can be checked for honesty rather than trusted. The weight
/// total uses saturating addition so an absurd input cannot panic in debug.
pub fn receipt(packs: &[(String, u64)]) -> Value {
    let decision = viability(packs);
    let detail: Vec<Value> = packs
        .iter()
        .map(|(name, weight)| json!({ "name": name, "weight": weight }))
        .collect();
    let total_weight = packs
        .iter()
        .fold(0u64, |sum, (_, weight)| sum.saturating_add(*weight));

    json!({
        "schema": SCHEMA,
        "decision": decision.as_str(),
        "external_packs": packs.len(),
        "threshold": MIN_EXTERNAL_PACKS,
        "reason": decision.reason().map(KillReason::as_str),
        "total_weight": total_weight,
        "packs": detail,
    })
}

/// CLI-shaped entry point: read a JSON object with a `packs` array (or pass the
/// array directly) and return the receipt. Missing or null `packs` is an empty
/// set, which kills; a malformed row is an error rather than a silently skipped
/// one.
pub fn run(args: &Value) -> Result<Value> {
    let raw = if args.is_array() {
        args
    } else {
        args.get("packs").unwrap_or(&Value::Null)
    };
    let packs = match raw {
        Value::Null => Vec::new(),
        Value::Array(items) => items.iter().map(parse_pack).collect::<Result<Vec<_>>>()?,
        _ => bail!("`packs` must be an array"),
    };
    Ok(receipt(&packs))
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json).context("invalid market-maker arguments")?;
    run(&args)
}

/// Decode one pack from `[name, weight]` or `{name, weight|count}`.
fn parse_pack(value: &Value) -> Result<(String, u64)> {
    let (name, weight) = match value {
        Value::Array(items) if items.len() == 2 => (&items[0], &items[1]),
        Value::Object(_) => {
            let name = value
                .get("name")
                .ok_or_else(|| anyhow!("pack.name is required"))?;
            let weight = value
                .get("weight")
                .or_else(|| value.get("count"))
                .ok_or_else(|| anyhow!("pack.weight is required"))?;
            (name, weight)
        }
        _ => bail!("each pack must be a [name, weight] pair or an object"),
    };
    let name = name
        .as_str()
        .context("pack.name must be a string")?
        .to_owned();
    let weight = weight
        .as_u64()
        .context("pack.weight must be a non-negative integer")?;
    Ok((name, weight))
}
