//! F50 — team memory dividends: credit follows behaviour change, not deposits.
//!
//! A contributor deposits memory and collects a receipt for each deposit; a
//! dividend is only earned when stored memory later changes behaviour. [`report`]
//! therefore carries both numbers per contributor — `receipts` (deposits made)
//! and `behaviour_changes` (deposits that actually changed something) — so a
//! dividend can never be read without the denominator it was earned against.
//!
//! The gaming tripwire fires on the deposit-without-effect pattern: receipts
//! were deposited but no behaviour changed (`receipts > 0` and
//! `behaviour_changes == 0`). The flag is a prompt to look closer, not a verdict
//! on intent — a contributor whose memory has simply not been reused yet trips
//! it too, which is why the raw counts travel beside the flag.
//!
//! Denominators are always present, including for an empty report, so a rate
//! computed downstream names its denominator instead of hiding a zero.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Declared schema of the report document.
pub const SCHEMA: &str = "mn-memory-dividends/1";

/// Flag name recorded when deposits produced no behaviour change.
pub const GAMING_TRIPWIRE: &str = "gaming_tripwire";

/// One contributor's deposits and the behaviour changes they earned.
///
/// `receipts` counts memory deposits filed; `behaviour_changes` counts the
/// later, recorded changes in behaviour attributed to that stored memory. Both
/// are measured counts supplied by the caller — an absent measurement is an
/// error in [`run`], never a silently assumed zero.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Dividend {
    /// Name of the contributor the deposits and changes are attributed to.
    pub contributor: String,
    /// Memory deposits filed by this contributor.
    pub receipts: u64,
    /// Recorded behaviour changes attributed to this contributor's memory.
    pub behaviour_changes: u64,
}

/// True when deposits were made but nothing changed: the gaming tripwire.
pub fn is_gaming_tripwire(d: &Dividend) -> bool {
    d.receipts > 0 && d.behaviour_changes == 0
}

/// Build the dividend report for `ds`, in input order.
///
/// Rows are reported as supplied — contributors with the same name are not
/// merged — and each row carries its `gaming_tripwire` flag plus a `flags` list
/// containing [`GAMING_TRIPWIRE`] when the tripwire fires. The document totals
/// the deposits and changes and repeats them under `denominators`, always
/// present even when `ds` is empty, so a downstream rate has an explicit
/// denominator. Totals saturate rather than overflow.
pub fn report(ds: &[Dividend]) -> Value {
    let mut total_receipts: u64 = 0;
    let mut total_behaviour_changes: u64 = 0;
    let mut gaming_tripwires: Vec<String> = Vec::new();
    let mut rows: Vec<Value> = Vec::with_capacity(ds.len());

    for d in ds {
        total_receipts = total_receipts.saturating_add(d.receipts);
        total_behaviour_changes = total_behaviour_changes.saturating_add(d.behaviour_changes);
        let tripped = is_gaming_tripwire(d);
        if tripped {
            gaming_tripwires.push(d.contributor.clone());
        }
        let flags: Vec<&str> = if tripped {
            vec![GAMING_TRIPWIRE]
        } else {
            Vec::new()
        };
        rows.push(json!({
            "contributor": d.contributor,
            "receipts": d.receipts,
            "behaviour_changes": d.behaviour_changes,
            "gaming_tripwire": tripped,
            "flags": flags,
        }));
    }

    json!({
        "schema": SCHEMA,
        "dividends": rows,
        "contributors": ds.len(),
        "total_receipts": total_receipts,
        "total_behaviour_changes": total_behaviour_changes,
        "gaming_tripwire_count": gaming_tripwires.len(),
        "gaming_tripwires": gaming_tripwires,
        "denominators": {
            "contributors": ds.len(),
            "receipts": total_receipts,
            "behaviour_changes": total_behaviour_changes,
        },
    })
}

/// CLI-shaped entry point: read dividends from JSON and return the report.
///
/// Accepts `{"dividends": [...]}` or a bare array of dividend objects. Each
/// object must name a non-empty `contributor` and carry `receipts` and
/// `behaviour_changes` as non-negative integers; a missing or malformed field
/// is an error rather than an assumed zero.
pub fn run(args: &Value) -> Result<Value> {
    Ok(report(&dividends_from(args)?))
}

fn dividends_from(args: &Value) -> Result<Vec<Dividend>> {
    let array = match args {
        Value::Array(rows) => rows,
        _ => args
            .get("dividends")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("missing 'dividends' array"))?,
    };
    array
        .iter()
        .enumerate()
        .map(|(index, row)| dividend_from(row, index))
        .collect()
}

fn dividend_from(row: &Value, index: usize) -> Result<Dividend> {
    let contributor = row
        .get("contributor")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| anyhow!("dividends[{index}] missing 'contributor' string"))?;
    Ok(Dividend {
        contributor: contributor.to_string(),
        receipts: count(row, index, "receipts")?,
        behaviour_changes: count(row, index, "behaviour_changes")?,
    })
}

fn count(row: &Value, index: usize, key: &str) -> Result<u64> {
    row.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("dividends[{index}] missing '{key}' non-negative integer count"))
}
