//! Wave-6 F24 — Agent-tool negotiation for the F24 capability-lease tranche.
//!
//! An agent asks to lease a tool at a tier it needs. This module is the single,
//! pure source of truth for how that ask is answered: no files, no network, no
//! clock, no model. [`offer`] is total over every `u8` pair and returns exactly
//! one [`Decision`]; [`run`] turns that decision into an auditable receipt.
//!
//! Three rules hold the negotiation together:
//!
//! * A lease at or below the offered tier is accepted as-is ([`Decision::Offer`]).
//! * A need above the offered tier is answered with a [`Decision::Counter`] that
//!   names the tier the caller must move to — the counter is returned, never a
//!   silent upgrade.
//! * Tier 3 is the privileged tier and is **never leased downward**. Any ask
//!   that would land on T3, including a counter up to it, is a
//!   [`Decision::Refuse`] with a stated reason.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-tool-negotiation/1";

/// Reason recorded when a tier-3 lease is refused.
pub const T3_REFUSED: &str = "tier 3 is never leased downward";

/// Reason recorded when a tier falls outside the supported `1..=3` range.
pub const INVALID_TIER: &str = "tier and needed must be within 1..=3";

/// The answer to a tool-lease negotiation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// The offered tier covers the need; lease it as-is.
    Offer { tier: u8 },
    /// The need exceeds the offered tier; return a counter-offer to move up.
    Counter { tier: u8 },
    /// The lease is not admitted; the reason is stated for the receipt.
    Refuse { reason: &'static str },
}

impl Decision {
    /// Stable machine-readable name for this decision.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Offer { .. } => "offer",
            Self::Counter { .. } => "counter",
            Self::Refuse { .. } => "refuse",
        }
    }

    /// Why this decision was reached, stated explicitly for audits.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Offer { .. } => "offered tier covers the need; lease as-is",
            Self::Counter { .. } => "need exceeds offered tier; counter-offer returned",
            Self::Refuse { reason } => reason,
        }
    }

    /// Build the auditable receipt callers actually see.
    ///
    /// `tier` and `needed` are the original ask; the decision supplies the
    /// leased tier (offer) or the counter tier (counter) beside them.
    pub fn to_receipt(self, tier: u8, needed: u8) -> Value {
        let mut receipt = json!({
            "schema": SCHEMA,
            "tier": tier,
            "needed": needed,
            "decision": self.as_str(),
            "reason": self.reason(),
        });
        match self {
            Self::Offer { tier: leased } => receipt["leased_tier"] = json!(leased),
            Self::Counter { tier: counter } => receipt["counter_tier"] = json!(counter),
            Self::Refuse { .. } => {}
        }
        receipt
    }
}

/// Negotiate a lease of `tier` for a caller that needs `needed`.
///
/// Total over every `u8` pair: malformed tiers are refused, never silently
/// admitted, and tier 3 is refused in every case because it is never leased
/// downward.
pub fn offer(tier: u8, needed: u8) -> Decision {
    if !matches!(tier, 1..=3) || !matches!(needed, 1..=3) {
        return Decision::Refuse {
            reason: INVALID_TIER,
        };
    }
    if tier == 3 {
        return Decision::Refuse { reason: T3_REFUSED };
    }
    if needed <= tier {
        Decision::Offer { tier }
    } else if needed == 3 {
        // A counter that lands on T3 would lease the privileged tier, so it is
        // refused rather than offered as a middle ground.
        Decision::Refuse { reason: T3_REFUSED }
    } else {
        Decision::Counter { tier: needed }
    }
}

/// Read a required unsigned integer field from a JSON object.
fn read_u8(args: &Value, key: &str) -> Result<u8> {
    let raw = args
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing '{key}' integer"))?;
    u8::try_from(raw).map_err(|_| anyhow!("'{key}' must be within 0..=255"))
}

/// CLI-shaped entry point: read `tier` and `needed` from a JSON object and
/// return the negotiation receipt.
///
/// Errors only when a field is missing, not an integer, or outside `u8`. A
/// well-formed but out-of-range tier is not an error — it yields a `Refuse`
/// receipt, so a script always gets an honest answer about the lease.
pub fn run(args: &Value) -> Result<Value> {
    let tier = read_u8(args, "tier")?;
    let needed = read_u8(args, "needed")?;
    Ok(offer(tier, needed).to_receipt(tier, needed))
}
