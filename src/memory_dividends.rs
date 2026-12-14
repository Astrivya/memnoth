//! Wave-6 F50 - team memory dividends: credit follows behaviour change, not
//! deposits.
//!
//! A contributor files deposit receipts for shared memory. A dividend is only
//! earned when stored memory later changes behaviour, so [`report`] carries both
//! numbers per contributor - `receipts` (deposits filed) and
//! `behaviour_changes` (deposits that changed something) - and a rate can never
//! be read without the denominator it was earned against.
//!
//! The gaming tripwire fires on the deposit-without-effect pattern: receipts
//! were filed but no behaviour changed. The flag is a prompt to look closer,
//! not a verdict on intent; a contributor whose memory has simply not been
//! reused yet trips it too, which is why the raw counts travel beside it.
//!
//! Empty input is an honest `empty` verdict naming `no_receipts`, never a
//! zero dressed as an achievement. Denominators are present on every receipt.
//!
//! This module is pure: no files, no network, no clock and no model. A caller
//! supplies the rows as JSON and reads the receipt from [`run`].

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-memory-dividends/1";

/// Flag and reason named when deposits produced no behaviour change.
pub const GAMING_TRIPWIRE: &str = "gaming_tripwire";

/// Reason named when no deposit receipts were filed at all.
pub const NO_RECEIPTS: &str = "no_receipts";

/// One contributor's deposits and the behaviour changes they earned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dividend {
    /// Contributor identity. Compared trimmed; a blank name never counts.
    pub contributor: String,
    /// Number of deposit receipts filed.
    pub receipts: u64,
    /// Number of those deposits later recorded as changing behaviour.
    pub behaviour_changes: u64,
}

/// Whether this row earned a dividend.
pub fn earned(row: &Dividend) -> bool {
    row.behaviour_changes > 0
}

/// Whether this row matches the deposit-without-effect pattern.
pub fn is_gaming_tripwire(row: &Dividend) -> bool {
    row.receipts > 0 && row.behaviour_changes == 0
}

/// Build the dividend receipt for `rows`.
///
/// The verdict is `empty` when no receipts were filed at all, `flagged` when
/// any row trips the gaming tripwire, and `earned` otherwise. `reason` is
/// non-null exactly when the verdict is not `earned`. Rows are echoed in input
/// order, so a flag can be traced to the contributor that caused it.
pub fn report(rows: &[Dividend]) -> Value {
    let mut rendered = Vec::with_capacity(rows.len());
    let mut flagged = Vec::new();
    let mut total_receipts = 0u64;
    let mut total_behaviour_changes = 0u64;

    for row in rows {
        let gaming = is_gaming_tripwire(row);
        if gaming {
            flagged.push(row.contributor.trim().to_string());
        }
        total_receipts = total_receipts.saturating_add(row.receipts);
        total_behaviour_changes = total_behaviour_changes.saturating_add(row.behaviour_changes);
        rendered.push(json!({
            "contributor": row.contributor,
            "receipts": row.receipts,
            "behaviour_changes": row.behaviour_changes,
            "earned": earned(row),
            "gaming_tripwire": gaming,
        }));
    }

    let (verdict, reason) = if total_receipts == 0 {
        ("empty", Some(NO_RECEIPTS))
    } else if !flagged.is_empty() {
        ("flagged", Some(GAMING_TRIPWIRE))
    } else {
        ("earned", None)
    };

    json!({
        "schema": SCHEMA,
        "verdict": verdict,
        "reason": reason,
        "earned": verdict == "earned",
        "gaming_tripwire": !flagged.is_empty(),
        "flagged_contributors": flagged,
        "contributors": rows.len(),
        "total_receipts": total_receipts,
        "total_behaviour_changes": total_behaviour_changes,
        "rows": rendered,
    })
}

/// CLI-shaped entry point: read a `contributors` array (or pass the array
/// directly) and return the [`report`] receipt.
///
/// Missing or null contributors is an empty report, which names `no_receipts`.
/// A blank contributor, a non-integer count, or more behaviour changes than
/// receipts is an error rather than a silently accepted row: a row that cannot
/// be true must never produce a clean dividend.
pub fn run(args: &Value) -> Result<Value> {
    let raw = if args.is_array() {
        args
    } else if args.is_object() {
        args.get("contributors").unwrap_or(&Value::Null)
    } else {
        bail!("dividend input must be a JSON object or array");
    };
    let rows = match raw {
        Value::Null => Vec::new(),
        Value::Array(items) => items.iter().map(parse_row).collect::<Result<Vec<_>>>()?,
        _ => bail!("`contributors` must be an array"),
    };
    Ok(report(&rows))
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json).context("invalid dividend arguments")?;
    run(&args)
}

/// Decode one `{contributor, receipts, behaviour_changes}` row. Counts default
/// to zero when absent; the contributor is required and must not be blank.
fn parse_row(value: &Value) -> Result<Dividend> {
    if !value.is_object() {
        bail!("each contributor row must be an object");
    }
    let contributor = value
        .get("contributor")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("row.contributor must be a string"))?;
    if contributor.trim().is_empty() {
        bail!("row.contributor must not be blank");
    }
    let receipts = count_field(value, "receipts")?;
    let behaviour_changes = count_field(value, "behaviour_changes")?;
    if behaviour_changes > receipts {
        bail!("row.behaviour_changes cannot exceed row.receipts");
    }
    Ok(Dividend {
        contributor: contributor.to_string(),
        receipts,
        behaviour_changes,
    })
}

/// An unsigned count defaulting to zero when absent or null; any other type is
/// an error naming the field.
fn count_field(obj: &Value, key: &str) -> Result<u64> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(n)) => n
            .as_u64()
            .ok_or_else(|| anyhow!("`{key}` must be an unsigned integer")),
        Some(_) => bail!("`{key}` must be an unsigned integer"),
    }
}
