//! Wave-6 F53 - white-label agency vaults: a bundle lives only on a positive
//! spread and a bounded support load.
//!
//! An agency resells vault capacity under its own brand. The bundle is viable
//! only when what the agency takes in exceeds what it pays out and the support
//! hours it consumes stay within a caller-declared multiple of the ordinary
//! baseline. [`verdict`] is that gate, pure over its arguments: live only when
//! the computed spread is strictly positive and support hours are at most
//! [`MAX_SUPPORT_MULTIPLE`] times the baseline. Every other bundle kills with
//! a named reason, spread checked first, so a killed bundle is auditable
//! rather than silent.
//!
//! No amount is embedded here: revenue, cost, support and baseline are all
//! caller-supplied inputs, so the same gate prices any bundle without a code
//! change. Empty input kills naming `no_bundle` instead of inventing zeros.
//! There is no file, network, clock or model access.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-white-label/1";

/// Support hours may reach at most this multiple of the baseline.
pub const MAX_SUPPORT_MULTIPLE: u64 = 2;

/// Reason names written into a killed receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillReason {
    /// No bundle fields were supplied.
    NoBundle,
    /// Revenue did not exceed cost.
    NonPositiveSpread,
    /// Support hours exceeded the permitted multiple of the baseline.
    SupportLoadAboveBaseline,
    /// Both the spread and the support load failed.
    NonPositiveSpreadAndSupportLoadAboveBaseline,
}

impl KillReason {
    /// Stable machine-readable name for this reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoBundle => "no_bundle",
            Self::NonPositiveSpread => "non_positive_spread",
            Self::SupportLoadAboveBaseline => "support_load_above_baseline",
            Self::NonPositiveSpreadAndSupportLoadAboveBaseline => {
                "non_positive_spread_and_support_load_above_baseline"
            }
        }
    }
}

/// One bundle, priced entirely by its caller-supplied inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    /// Amount taken in, in the caller's smallest unit.
    pub revenue_micros: u64,
    /// Amount paid out, in the same unit.
    pub cost_micros: u64,
    /// Support hours consumed by the bundle.
    pub support_hours: u64,
    /// Ordinary support baseline for comparison.
    pub baseline_hours: u64,
}

/// Whether the bundle's computed spread is strictly positive.
pub fn spread_is_positive(bundle: &Bundle) -> bool {
    bundle.revenue_micros > bundle.cost_micros
}

/// Whether support hours stay within the permitted multiple of baseline.
///
/// A zero baseline admits only zero support hours; it never divides by zero.
pub fn support_load_ok(bundle: &Bundle) -> bool {
    if bundle.baseline_hours == 0 {
        bundle.support_hours == 0
    } else {
        bundle.support_hours <= bundle.baseline_hours.saturating_mul(MAX_SUPPORT_MULTIPLE)
    }
}

/// Build the verdict receipt for `bundle`.
///
/// Live and kill are disjoint, and `reason` is non-null exactly on kill. The
/// spread is computed from the inputs and echoed as a signed value; support
/// multiple is null when the baseline is zero, since there is nothing to
/// divide by.
pub fn verdict(bundle: &Bundle) -> Value {
    let spread_ok = spread_is_positive(bundle);
    let support_ok = support_load_ok(bundle);
    let spread = (bundle.revenue_micros as i128) - (bundle.cost_micros as i128);
    let spread_micros = spread.clamp(i64::MIN as i128, i64::MAX as i128) as i64;
    let support_multiple = if bundle.baseline_hours == 0 {
        None
    } else {
        Some(bundle.support_hours / bundle.baseline_hours)
    };

    let reason = match (spread_ok, support_ok) {
        (true, true) => None,
        (false, true) => Some(KillReason::NonPositiveSpread),
        (true, false) => Some(KillReason::SupportLoadAboveBaseline),
        (false, false) => Some(KillReason::NonPositiveSpreadAndSupportLoadAboveBaseline),
    };
    let live = reason.is_none();

    json!({
        "schema": SCHEMA,
        "verdict": if live { "live" } else { "kill" },
        "live": live,
        "reason": reason.map(KillReason::as_str),
        "spread_micros": spread_micros,
        "support_multiple": support_multiple,
        "max_support_multiple": MAX_SUPPORT_MULTIPLE,
        "bundle": {
            "revenue_micros": bundle.revenue_micros,
            "cost_micros": bundle.cost_micros,
            "support_hours": bundle.support_hours,
            "baseline_hours": bundle.baseline_hours,
        },
    })
}

/// Honest receipt for an input that supplied no bundle fields at all.
fn no_bundle_verdict() -> Value {
    json!({
        "schema": SCHEMA,
        "verdict": "kill",
        "live": false,
        "reason": KillReason::NoBundle.as_str(),
        "spread_micros": Value::Null,
        "support_multiple": Value::Null,
        "max_support_multiple": MAX_SUPPORT_MULTIPLE,
        "bundle": Value::Null,
    })
}

/// CLI-shaped entry point: read bundle fields from a JSON object and return
/// the [`verdict`] receipt.
///
/// An object with none of the four fields is an honest `no_bundle` kill rather
/// than a bundle of invented zeros. Once any field is present the others
/// default to zero, so an incomplete bundle fails closed. A non-integer field
/// is an error naming that field.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("white-label input must be a JSON object");
    }
    const FIELDS: [&str; 4] = [
        "revenue_micros",
        "cost_micros",
        "support_hours",
        "baseline_hours",
    ];
    if !FIELDS.iter().any(|key| args.get(key).is_some()) {
        return Ok(no_bundle_verdict());
    }
    Ok(verdict(&Bundle {
        revenue_micros: count_field(args, "revenue_micros")?,
        cost_micros: count_field(args, "cost_micros")?,
        support_hours: count_field(args, "support_hours")?,
        baseline_hours: count_field(args, "baseline_hours")?,
    }))
}

/// An unsigned count defaulting to zero when absent or null; any other type is
/// an error naming the field.
fn count_field(obj: &Value, key: &str) -> Result<u64> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(n)) => n
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("`{key}` must be an unsigned integer")),
        Some(_) => bail!("`{key}` must be an unsigned integer"),
    }
}
