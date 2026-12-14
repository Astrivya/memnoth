//! Wave-6 F100 — no-token-tax receipt: every offered token is accounted for.
//!
//! A turn offers candidates to the harness. Each candidate lands in exactly one
//! of three disjoint dispositions: `served` (reached the wire), `blocked`
//! (refused before the wire) or `skipped` (dropped, with a reason recorded by
//! the assembler). The four counts therefore form a partition —
//! `offered == served + blocked + skipped`. [`reconcile`] refuses a batch whose
//! counts do not add up, so a receipt can never describe tokens that appeared
//! from nowhere.
//!
//! The tax is zero by construction: the bookkeeping itself charges no tokens.
//! The receipt records `tax: 0` as a measured field, not as an absent one, and
//! it is the same number for every valid batch.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Declared schema of the receipt document.
pub const SCHEMA: &str = "mn-no-token-tax/1";

/// The tax this build charges for accounting: none.
pub const TAX: u64 = 0;

/// The three disjoint counts for one turn, or one bounded rollup of turns.
///
/// `offered` is the number of candidates considered; every candidate is either
/// served, blocked or skipped. Counts are measured, not inferred — an absent
/// measurement is not silently filled with a plausible number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Offer {
    /// Candidates considered by the assembler.
    pub offered: usize,
    /// Candidates admitted to the wire.
    pub served: usize,
    /// Candidates refused before the wire.
    pub blocked: usize,
    /// Candidates dropped before the wire, with the reason recorded elsewhere.
    pub skipped: usize,
}

/// Refuse an offer whose counts do not partition `offered`.
///
/// The error names all four counts, so a reader learns which side of the
/// partition is wrong rather than only that a check failed. On success the
/// receipt carries the measured counts and the zero tax.
pub fn reconcile(o: &Offer) -> Result<Value> {
    let Some(served_and_blocked) = o.served.checked_add(o.blocked) else {
        bail!(
            "no-token-tax offer counts overflow: served {} + blocked {}",
            o.served,
            o.blocked
        );
    };
    let Some(accounted) = served_and_blocked.checked_add(o.skipped) else {
        bail!(
            "no-token-tax offer counts overflow: served {} + blocked {} + skipped {}",
            o.served,
            o.blocked,
            o.skipped
        );
    };
    if accounted != o.offered {
        bail!(
            "no-token-tax offer does not reconcile: offered {}, but served {} + blocked {} + skipped {} = {}",
            o.offered,
            o.served,
            o.blocked,
            o.skipped,
            accounted
        );
    }
    Ok(json!({
        "schema": SCHEMA,
        "offered": o.offered,
        "served": o.served,
        "blocked": o.blocked,
        "skipped": o.skipped,
        "accounted": accounted,
        "tax": 0,
    }))
}

/// CLI-shaped entry point: read an offer from a JSON object, reconcile it and
/// return the receipt. The offer may be nested under `offer` or flat at the top
/// level. A missing or non-integer count is an error — no zero is assumed.
pub fn run(args: &Value) -> Result<Value> {
    let offer_value = args.get("offer").unwrap_or(args);
    let offer = Offer {
        offered: count(offer_value, "offered")?,
        served: count(offer_value, "served")?,
        blocked: count(offer_value, "blocked")?,
        skipped: count(offer_value, "skipped")?,
    };
    reconcile(&offer)
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|err| anyhow!("invalid no-token-tax arguments: {err}"))?;
    run(&args)
}

fn count(v: &Value, key: &str) -> Result<usize> {
    let n = v
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing '{key}' non-negative integer count"))?;
    usize::try_from(n).map_err(|_| anyhow!("'{key}' count {n} exceeds this platform's usize"))
}
