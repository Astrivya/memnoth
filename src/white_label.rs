//! F53 — white-label agency vaults: a bundle lives only on a positive spread.
//!
//! An agency resells vault capacity under its own brand, so the bundle is
//! viable only when what the agency pays in exceeds what taken in pays out
//! and the support load stays near the ordinary baseline. [`verdict`] is
//! that gate, pure over its arguments: live only when the spread
//! (`revenue_micros - cost_micros`, computed, never a stored price) is
//! strictly positive *and* support hours are at most
//! [`MAX_SUPPORT_MULTIPLE`] times the baseline. Every other bundle kills
//! with a named [`KillReason`], checked spread first, so a killed bundle
//! is auditable rather than silent. Live and kill are disjoint, and
//! `reason` is non-null exactly when the verdict is kill.
//!
//! No price is embedded in this module: revenue, cost, support and
//! baseline are all caller-supplied inputs, so the same gate prices any
//! agency bundle without a code change.
//!
//! This module is self-contained (`anyhow`/`serde_json` only) so it can
//! be included by path from `tests/white_label.rs` before any CLI wiring
//! lands. The parent owns the `pub mod white_label;` line in `src/lib.rs`.

use anyhow::{Context, Result};
use serde_json::{Value, json};

/// Receipt schema tag.
pub const SCHEMA: &str = "mn-white-label/1";

/// Support hours may reach at most this multiple of the baseline.
pub const MAX_SUPPORT_MULTIPLE: u64 = 2;

/// One white-label agency bundle, priced entirely by its inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bundle {
    /// What the bundle takes in, in micros.
    pub revenue_micros: u64,
    /// What the bundle pays out, in micros.
    pub cost_micros: u64,
    /// Support hours the bundle is expected to consume.
    pub support_hours: u64,
    /// Ordinary (pre-bundle) support hours for the same load.
    pub baseline_support_hours: u64,
}

impl Bundle {
    /// Revenue minus cost, computed in `i128` so a negative spread is a
    /// value, not an underflow. Strictly positive is the live condition.
    pub fn spread_micros(&self) -> i128 {
        i128::from(self.revenue_micros) - i128::from(self.cost_micros)
    }

    /// The ceiling support load: [`MAX_SUPPORT_MULTIPLE`] times the
    /// baseline, saturating so an absurd baseline cannot wrap.
    pub fn support_limit_hours(&self) -> u64 {
        self.baseline_support_hours
            .saturating_mul(MAX_SUPPORT_MULTIPLE)
    }

    /// Whether the support load is within the ceiling.
    pub fn support_within_limit(&self) -> bool {
        self.support_hours <= self.support_limit_hours()
    }
}

/// The two disjoint outcomes of the white-label gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Positive spread and support within twice the baseline.
    Live,
    /// Spread not positive, or support above twice the baseline.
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

    /// Whether the bundle stays live.
    pub fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }
}

/// Why the white-label bundle was killed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillReason {
    /// Revenue did not exceed cost: the spread is zero or negative.
    NonPositiveSpread,
    /// Support hours exceed [`MAX_SUPPORT_MULTIPLE`] times the baseline.
    SupportAboveTwiceBaseline,
}

impl KillReason {
    /// Stable snake-case name for the reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NonPositiveSpread => "non_positive_spread",
            Self::SupportAboveTwiceBaseline => "support_above_twice_baseline",
        }
    }

    /// Human-readable detail for the reason.
    pub fn detail(self) -> &'static str {
        match self {
            Self::NonPositiveSpread => "revenue does not exceed cost; the spread is not positive",
            Self::SupportAboveTwiceBaseline => {
                "support hours exceed twice the baseline support hours"
            }
        }
    }
}

/// Named kill reason for a bundle, or `None` when it is live. The spread
/// is checked first, so a bundle failing both gates names the spread.
pub fn kill_reason(bundle: &Bundle) -> Option<KillReason> {
    if bundle.spread_micros() <= 0 {
        Some(KillReason::NonPositiveSpread)
    } else if !bundle.support_within_limit() {
        Some(KillReason::SupportAboveTwiceBaseline)
    } else {
        None
    }
}

/// Decide the bundle: live only on a positive spread with support at
/// most [`MAX_SUPPORT_MULTIPLE`] times the baseline.
pub fn decide(bundle: &Bundle) -> Decision {
    match kill_reason(bundle) {
        None => Decision::Live,
        Some(_) => Decision::Kill,
    }
}

/// Build the verdict receipt for a bundle.
///
/// Pure: no network, no state, no clock. `spread_micros` is the computed
/// `revenue_micros - cost_micros`; `verdict` and `decision` carry the
/// same snake-case outcome; `reason` is non-null exactly on kill.
#[must_use]
pub fn verdict(bundle: &Bundle) -> Value {
    let decision = decide(bundle);
    let reason = kill_reason(bundle);
    json!({
        "schema": SCHEMA,
        "verdict": decision.as_str(),
        "decision": decision.as_str(),
        "live": decision.is_live(),
        "reason": reason.map(KillReason::as_str),
        "reason_detail": reason.map(KillReason::detail),
        "revenue_micros": bundle.revenue_micros,
        "cost_micros": bundle.cost_micros,
        "spread_micros": spread_value(bundle.spread_micros()),
        "spread_positive": bundle.spread_micros() > 0,
        "support_hours": bundle.support_hours,
        "baseline_support_hours": bundle.baseline_support_hours,
        "support_limit_hours": bundle.support_limit_hours(),
        "support_within_limit": bundle.support_within_limit(),
        "max_support_multiple": MAX_SUPPORT_MULTIPLE,
    })
}

/// Render a computed spread as JSON without losing magnitude: a
/// non-negative spread fits `u64` (it cannot exceed revenue), a negative
/// one fits `i64` unless the cost itself exceeds it, in which case the
/// exact integer is emitted as a string rather than clamped.
fn spread_value(spread: i128) -> Value {
    if spread >= 0 {
        json!(spread as u64)
    } else if spread >= i128::from(i64::MIN) {
        json!(spread as i64)
    } else {
        json!(spread.to_string())
    }
}

/// CLI-shaped entry point: read one bundle object and return the verdict
/// receipt.
///
/// Accepted shape: `{"revenue_micros": …, "cost_micros": …,
/// "support_hours": …, "baseline_support_hours": …}`, optionally nested
/// under `"bundle"`. Each field is required and must be an unsigned
/// integer; a missing or malformed field is an error rather than a
/// silently zeroed input, which could fabricate a spread.
pub fn run(args: &Value) -> Result<Value> {
    let source = args.get("bundle").unwrap_or(args);
    let bundle = Bundle {
        revenue_micros: parse_u64(source, "revenue_micros")?,
        cost_micros: parse_u64(source, "cost_micros")?,
        support_hours: parse_u64(source, "support_hours")?,
        baseline_support_hours: parse_u64(source, "baseline_support_hours")?,
    };
    Ok(verdict(&bundle))
}

fn parse_u64(source: &Value, key: &str) -> Result<u64> {
    source
        .get(key)
        .with_context(|| format!("missing '{key}'"))?
        .as_u64()
        .with_context(|| format!("'{key}' must be an unsigned integer"))
}
