//! Wave-6 F163 pricing policy pack notice core: advance notice for a price change.
//!
//! A price change is compliant only when two conditions both hold: it was
//! announced at least 90 days before it takes effect, and it grandfathers
//! existing customers. This module records no amounts — only the two
//! announcement timestamps and the grandfathering flag — so a receipt can
//! never be mistaken for a price list.
//!
//! [`check`] names every violation it finds: a short notice period is
//! reported with its exact gap in days, and a change that does not
//! grandfather existing customers is named as such. A compliant change
//! says so explicitly, with the measured notice period, rather than
//! leaving the reader to infer it from an empty violation list. The
//! module is deliberately pure: no files, no network, no clock. A caller
//! supplies the timestamps and turns the receipt into output with [`run`].

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-price-notice/1";

/// Minimum notice period for a price change, in days.
pub const REQUIRED_NOTICE_DAYS: u64 = 90;

/// Minimum notice period for a price change, in milliseconds.
pub const REQUIRED_NOTICE_MS: u64 = 7_776_000_000;

/// Milliseconds in one day, used to state a notice gap in exact days.
const DAY_MS: i128 = 86_400_000;

/// Violation code for a notice period below the required minimum.
pub const VIOLATION_SHORT_NOTICE: &str = "short_notice";

/// Violation code for a change that does not grandfather existing customers.
pub const VIOLATION_NO_GRANDFATHERING: &str = "no_grandfathering";

/// One announced price change: when it was announced, when it takes
/// effect, and whether existing customers are grandfathered under it.
///
/// Timestamps are milliseconds since the Unix epoch. No amount is carried:
/// the notice rule is about timing and grandfathering, not about the size
/// of any change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    /// When the change was announced, in milliseconds since the epoch.
    pub announced_at_ms: u64,
    /// When the change takes effect, in milliseconds since the epoch.
    pub effective_at_ms: u64,
    /// Whether existing customers keep their current terms for this change.
    pub grandfathers_existing: bool,
}

/// Clamp a signed millisecond/day count into the `i64` range JSON carries.
fn clamp_i64(value: i128) -> i64 {
    i64::try_from(value).unwrap_or(if value < 0 { i64::MIN } else { i64::MAX })
}

/// Clamp a signed count into the `u64` range JSON carries.
fn clamp_u64(value: i128) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

/// Check a price change against the notice and grandfathering rule.
///
/// The change is compliant only when the gap between `announced_at_ms`
/// and `effective_at_ms` is at least [`REQUIRED_NOTICE_MS`] *and*
/// `grandfathers_existing` is true. Otherwise the receipt is a
/// `violation` naming each failed condition: `short_notice` with the
/// exact notice gap and shortfall in days, and/or `no_grandfathering`.
pub fn check(c: &Change) -> Value {
    let gap_ms = i128::from(c.effective_at_ms) - i128::from(c.announced_at_ms);
    let notice_days = gap_ms.div_euclid(DAY_MS);
    let shortfall_ms = (i128::try_from(REQUIRED_NOTICE_MS).unwrap_or(i128::MAX) - gap_ms).max(0);
    let shortfall_days = if shortfall_ms == 0 {
        0
    } else {
        (shortfall_ms + DAY_MS - 1) / DAY_MS
    };

    let mut violation_codes: Vec<&str> = Vec::new();
    let mut violations: Vec<String> = Vec::new();
    if gap_ms < i128::try_from(REQUIRED_NOTICE_MS).unwrap_or(i128::MAX) {
        violation_codes.push(VIOLATION_SHORT_NOTICE);
        violations.push(format!(
            "short_notice: notice period is {notice_days} days, below the required \
             {REQUIRED_NOTICE_DAYS}-day minimum (short by {shortfall_days} days)"
        ));
    }
    if !c.grandfathers_existing {
        violation_codes.push(VIOLATION_NO_GRANDFATHERING);
        violations.push(
            "no_grandfathering: this change does not grandfather existing customers".to_string(),
        );
    }

    let compliant = violation_codes.is_empty();
    let reason = if compliant {
        format!(
            "compliant: notice period is {notice_days} days, meeting the required \
             {REQUIRED_NOTICE_DAYS}-day minimum, and existing customers are grandfathered"
        )
    } else {
        violations.join("; ")
    };

    json!({
        "schema": SCHEMA,
        "status": if compliant { "compliant" } else { "violation" },
        "compliant": compliant,
        "announced_at_ms": c.announced_at_ms,
        "effective_at_ms": c.effective_at_ms,
        "grandfathers_existing": c.grandfathers_existing,
        "notice_ms": clamp_i64(gap_ms),
        "notice_days": clamp_i64(notice_days),
        "required_notice_ms": REQUIRED_NOTICE_MS,
        "required_notice_days": REQUIRED_NOTICE_DAYS,
        "shortfall_ms": clamp_u64(shortfall_ms),
        "shortfall_days": clamp_u64(shortfall_days),
        "violation_codes": violation_codes,
        "violations": violations,
        "reason": reason,
    })
}

/// Read a required `u64` field from the arguments object.
fn u64_field(args: &Value, name: &str) -> Result<u64> {
    args.get(name)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing '{name}' unsigned integer"))
}

/// Read a required boolean field from the arguments object.
fn bool_field(args: &Value, name: &str) -> Result<bool> {
    args.get(name)
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow!("missing '{name}' boolean"))
}

/// CLI-shaped entry point: read a [`Change`] from a JSON object and return
/// its [`check`] receipt.
///
/// Accepted shapes are the change nested under `change` or flat at the top
/// level, with `announced_at_ms`, `effective_at_ms` and
/// `grandfathers_existing` all required. A missing or wrongly typed field
/// is an error, never a default: an absent grandfathering flag must not
/// be read as either granted or refused.
pub fn run(args: &Value) -> Result<Value> {
    let holder = args.get("change").unwrap_or(args);
    let change = Change {
        announced_at_ms: u64_field(holder, "announced_at_ms")?,
        effective_at_ms: u64_field(holder, "effective_at_ms")?,
        grandfathers_existing: bool_field(holder, "grandfathers_existing")?,
    };
    Ok(check(&change))
}
