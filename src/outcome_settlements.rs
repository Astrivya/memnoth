//! Wave-6 F51 - outcome-based pricing settlement core: a voluntary-settlement
//! gate.
//!
//! The gate answers one question: is there evidence that outcomes settle
//! voluntarily, at an attribution-dispute rate the caller is willing to
//! tolerate? [`verdict`] is live only when at least one row is marked
//! `settled` and the dispute rate over the whole slice is at or below the
//! caller's bar. Anything else is killed, with a named [`KillReason`] so a
//! refused lane is auditable rather than silent.
//!
//! The rate is integer permille over an explicit denominator: the number of
//! rows submitted. With no rows there is nothing to divide by, so
//! `dispute_rate_permille` is null rather than a flattering zero. Rows are
//! taken as declared; this module counts them and does not verify that a
//! settlement occurred or that a dispute is well founded.
//!
//! No amount is recorded and no price is embedded. The bar is supplied by the
//! caller, so the same gate prices any settlement lane without a code change.
//! There is no file, network, clock or model access here.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-outcome-settlements/1";

/// Dispute-rate reasons used when the gate is killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillReason {
    /// No rows were submitted, so the denominator is zero.
    NoRows,
    /// Rows exist but none records a voluntary settlement.
    NoVoluntarySettlements,
    /// The dispute rate is strictly above the caller's bar.
    DisputeRateAboveBar,
}

impl KillReason {
    /// Stable machine-readable name written into the receipt.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoRows => "no_rows",
            Self::NoVoluntarySettlements => "no_voluntary_settlements",
            Self::DisputeRateAboveBar => "dispute_rate_above_bar",
        }
    }
}

/// One declared settlement row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settlement {
    /// Caller's identifier for the outcome. Echoed in the receipt.
    pub reference: String,
    /// Whether the outcome was settled voluntarily.
    pub settled: bool,
    /// Whether an attribution dispute was raised on this row.
    pub disputed: bool,
}

/// Evaluate `rows` against `bar_permille` and return the gate receipt.
///
/// At most [`u64`] counts are read; the rate uses a wider intermediate so a
/// large slice cannot overflow. The caller's bar is echoed verbatim and never
/// replaced by a default.
pub fn verdict(rows: &[Settlement], bar_permille: u64) -> Value {
    let settlements = rows.iter().filter(|row| row.settled).count();
    let disputes = rows.iter().filter(|row| row.disputed).count();
    let rate = if rows.is_empty() {
        None
    } else {
        Some(((disputes as u128 * 1_000) / rows.len() as u128) as u64)
    };

    let reason = if rows.is_empty() {
        Some(KillReason::NoRows)
    } else if settlements == 0 {
        Some(KillReason::NoVoluntarySettlements)
    } else if rate.is_some_and(|value| value > bar_permille) {
        Some(KillReason::DisputeRateAboveBar)
    } else {
        None
    };
    let live = reason.is_none();

    json!({
        "schema": SCHEMA,
        "verdict": if live { "live" } else { "kill" },
        "live": live,
        "reason": reason.map(KillReason::as_str),
        "rows": rows.len(),
        "settlements": settlements,
        "disputes": disputes,
        "dispute_rate_permille": rate,
        "bar_permille": bar_permille,
        "settlement_rows": rows.iter().map(|row| json!({
            "reference": row.reference,
            "settled": row.settled,
            "disputed": row.disputed,
        })).collect::<Vec<_>>(),
    })
}

/// CLI-shaped entry point: read a `settlements` array and a caller-supplied
/// `bar_permille` from a JSON object, then return the [`verdict`] receipt.
///
/// Missing or null rows is an empty slice, which kills naming `no_rows`. A
/// missing bar is an error rather than an invented tolerance. A blank
/// reference or a non-boolean flag is likewise an error, so a disputed row can
/// never be mistaken for a settled one.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("settlement input must be a JSON object");
    }
    let bar_permille = match args.get("bar_permille") {
        Some(Value::Number(n)) => n
            .as_u64()
            .ok_or_else(|| anyhow!("`bar_permille` must be an unsigned integer"))?,
        _ => bail!("`bar_permille` must be supplied by the caller"),
    };
    let raw = args.get("settlements").unwrap_or(&Value::Null);
    let rows = match raw {
        Value::Null => Vec::new(),
        Value::Array(items) => items.iter().map(parse_row).collect::<Result<Vec<_>>>()?,
        _ => bail!("`settlements` must be an array"),
    };
    Ok(verdict(&rows, bar_permille))
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json).context("invalid settlement arguments")?;
    run(&args)
}

/// Decode one `{reference, settled, disputed}` row. Flags default to false
/// when absent; the reference is required and must not be blank.
fn parse_row(value: &Value) -> Result<Settlement> {
    if !value.is_object() {
        bail!("each settlement row must be an object");
    }
    let reference = value
        .get("reference")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("row.reference must be a string"))?;
    if reference.trim().is_empty() {
        bail!("row.reference must not be blank");
    }
    Ok(Settlement {
        reference: reference.to_string(),
        settled: bool_field(value, "settled")?,
        disputed: bool_field(value, "disputed")?,
    })
}

/// A boolean field defaulting to false when absent or null; any other type is
/// an error naming the field.
fn bool_field(obj: &Value, key: &str) -> Result<bool> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => bail!("`{key}` must be a boolean"),
    }
}
