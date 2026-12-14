//! Wave-6 F164 — Tax-inclusive display breakup: the shown lines must sum to the shown
//! total, exactly (F164).
//!
//! A tax-inclusive display shows a breakup — a base amount and a tax amount
//! per line — under a displayed total. The display is honest only when the
//! breakup sums to that total: `sum(base + tax)` over every line must equal
//! `displayed_total_micros` to the micro, with no rounding slack.
//!
//! The tax amounts are inputs, not computed here. This module holds no rate
//! and applies none: each caller supplies `tax_micros` per line (already
//! rounded by whatever priced the lines), and [`check`] only adds. What it
//! guarantees is the addition — a breakup that cannot reach the displayed
//! total is named as a `displayed_total_micros` mismatch carrying the signed
//! `delta_micros` (computed minus displayed), never silently passed.
//!
//! An empty breakup is honest only about a zero total: no lines compute to
//! zero, so any non-zero displayed total against no lines is a mismatch by
//! the full displayed amount.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-tax-breakup/1";

/// One displayed breakup line: the amount before tax and its tax amount.
///
/// Both halves are caller inputs in micros. This module never derives the
/// tax half from the base half — no rate is applied here — so the line is
/// exactly what the caller displayed, and [`check`] only sums it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    /// Amount before tax for this line, in micros.
    pub base_micros: u64,
    /// Tax amount for this line, in micros, as supplied by the caller.
    pub tax_micros: u64,
}

/// Check a breakup against the displayed total, line by line.
///
/// The receipt repeats every line as a row (`index`, `base_micros`,
/// `tax_micros`, `line_total_micros`), totals the base and tax halves
/// separately, and compares their sum with `displayed_total_micros`.
/// `clean` is true only on an exact equality. Otherwise `mismatch` names
/// `displayed_total_micros`, `mismatches` holds that one name, and
/// `delta_micros` is the signed difference (computed minus displayed) in
/// micros — positive when the breakup overstates the total, negative when
/// it understates it.
pub fn check(lines: &[Line], displayed_total_micros: u64) -> Value {
    let mut rows = Vec::with_capacity(lines.len());
    let mut base_total: u128 = 0;
    let mut tax_total: u128 = 0;
    for (index, line) in lines.iter().enumerate() {
        let line_total = u128::from(line.base_micros) + u128::from(line.tax_micros);
        base_total += u128::from(line.base_micros);
        tax_total += u128::from(line.tax_micros);
        rows.push(json!({
            "index": index,
            "base_micros": line.base_micros,
            "tax_micros": line.tax_micros,
            "line_total_micros": line_total,
        }));
    }
    let computed_total = base_total + tax_total;
    let clean = computed_total == u128::from(displayed_total_micros);
    let delta_micros =
        i128::try_from(computed_total).unwrap_or(i128::MAX) - i128::from(displayed_total_micros);

    let (mismatch, mismatches, reason) = if clean {
        (
            Value::Null,
            Vec::new(),
            "breakup sums exactly to the displayed total".to_string(),
        )
    } else {
        (
            json!("displayed_total_micros"),
            vec!["displayed_total_micros"],
            format!(
                "breakup sums to {computed_total} micros but the displayed \
                 total is {displayed_total_micros} micros (delta {delta_micros} micros)"
            ),
        )
    };

    json!({
        "schema": SCHEMA,
        "clean": clean,
        "line_count": lines.len(),
        "lines": rows,
        "base_total_micros": base_total,
        "tax_total_micros": tax_total,
        "computed_total_micros": computed_total,
        "displayed_total_micros": displayed_total_micros,
        "delta_micros": delta_micros,
        "mismatch": mismatch,
        "mismatches": mismatches,
        "reason": reason,
    })
}

/// CLI-shaped entry point: read lines and the displayed total from a JSON
/// object and return the [`check`] receipt.
///
/// Input is an object with `lines` — an array of
/// `{"base_micros": …, "tax_micros": …}` objects, possibly empty — and
/// `displayed_total_micros`, the non-negative total the breakup was shown
/// under. Both tax figures are read as supplied; a missing field is an
/// error naming the line and field, never a defaulted zero, so a malformed
/// breakup cannot pass as an honestly tax-free one.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        return Err(anyhow!("tax_breakup arguments must be a JSON object"));
    }
    let raw_lines = args
        .get("lines")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'lines' array"))?;
    let mut lines = Vec::with_capacity(raw_lines.len());
    for (index, raw) in raw_lines.iter().enumerate() {
        let base_micros = line_field(raw, index, "base_micros")?;
        let tax_micros = line_field(raw, index, "tax_micros")?;
        lines.push(Line {
            base_micros,
            tax_micros,
        });
    }
    let displayed_total_micros = args
        .get("displayed_total_micros")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing 'displayed_total_micros' unsigned integer"))?;

    Ok(check(&lines, displayed_total_micros))
}

fn line_field(line: &Value, index: usize, name: &str) -> Result<u64> {
    line.get(name)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("lines[{index}] missing '{name}' unsigned integer"))
}
