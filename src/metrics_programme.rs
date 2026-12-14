//! Wave-6 F165 — Metrics programme from own data only.
//!
//! This slice computes a cohort's CAC/LTV payback multiple from that
//! cohort's own totals. No external or borrowed rate is ever substituted:
//! when the cohort has no customers, or its CAC denominator is zero, the
//! receipt refuses to state a multiple instead of filling one in.
//!
//! NRR and churn are not emitted here. They need opening and closing
//! customer or revenue counts and churned counts, which are not part of
//! [`Cohort`]; borrowing them would break the own-data rule.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-metrics-programme/1";

/// One own-data cohort: acquisition spend and lifetime value as cohort
/// totals in micros, plus the customer count those totals cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cohort {
    /// Total acquisition cost for the cohort, in micros.
    pub cac_micros: u64,
    /// Total lifetime value for the cohort, in micros.
    pub ltv_micros: u64,
    /// Number of customers the totals cover.
    pub customers: u64,
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let remainder = a % b;
        a = b;
        b = remainder;
    }
    a
}

/// Compute the payback receipt for one cohort from its own data.
///
/// The multiple is `ltv_micros / cac_micros`: the cohort totals cancel the
/// customer count, so the same multiple is the per-customer LTV divided by
/// the per-customer CAC. The exact reduced numerator and denominator are
/// reported beside the original micros denominator, so the float value is
/// never the only record of the ratio.
///
/// A zero-customer cohort is refused, as is a zero CAC denominator. Both
/// refusals state a null multiple explicitly and set
/// `borrowed_rate_substituted` to `false`: absence of own data is reported,
/// never papered over with an outside rate.
pub fn compute(c: &Cohort) -> Value {
    if c.customers == 0 {
        return json!({
            "schema": SCHEMA,
            "status": "refused",
            "source": "own_data",
            "borrowed_rate_substituted": false,
            "customers": c.customers,
            "cac_micros": c.cac_micros,
            "ltv_micros": c.ltv_micros,
            "payback_multiple": Value::Null,
            "ltv_to_cac_multiple": Value::Null,
            "payback_multiple_numerator": Value::Null,
            "payback_multiple_denominator": Value::Null,
            "payback_multiple_denominator_micros": c.cac_micros,
            "denominator": c.cac_micros,
            "denominator_customers": c.customers,
            "reason": "zero customers: own-data cohort is empty, so CAC, LTV and payback are refused; no borrowed rate is substituted",
        });
    }
    if c.cac_micros == 0 {
        return json!({
            "schema": SCHEMA,
            "status": "refused",
            "source": "own_data",
            "borrowed_rate_substituted": false,
            "customers": c.customers,
            "cac_micros": c.cac_micros,
            "ltv_micros": c.ltv_micros,
            "payback_multiple": Value::Null,
            "ltv_to_cac_multiple": Value::Null,
            "payback_multiple_numerator": Value::Null,
            "payback_multiple_denominator": Value::Null,
            "payback_multiple_denominator_micros": c.cac_micros,
            "denominator": c.cac_micros,
            "denominator_customers": c.customers,
            "reason": "zero cac_micros: payback denominator is zero, so the multiple is refused; no borrowed rate is substituted",
        });
    }

    let divisor = gcd(c.ltv_micros, c.cac_micros);
    let numerator = if divisor == 0 {
        c.ltv_micros
    } else {
        c.ltv_micros / divisor
    };
    let denominator = if divisor == 0 {
        c.cac_micros
    } else {
        c.cac_micros / divisor
    };
    let multiple = c.ltv_micros as f64 / c.cac_micros as f64;

    json!({
        "schema": SCHEMA,
        "status": "computed",
        "source": "own_data",
        "borrowed_rate_substituted": false,
        "customers": c.customers,
        "cac_micros": c.cac_micros,
        "ltv_micros": c.ltv_micros,
        "payback_multiple": multiple,
        "ltv_to_cac_multiple": multiple,
        "payback_multiple_numerator": numerator,
        "payback_multiple_denominator": denominator,
        "payback_multiple_denominator_micros": c.cac_micros,
        "denominator": c.cac_micros,
        "denominator_customers": c.customers,
        "reason": "payback multiple is ltv_micros / cac_micros from this cohort's own totals",
    })
}

fn field_u64(args: &Value, name: &str) -> Result<u64> {
    args.get(name)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing or invalid '{name}' u64"))
}

/// CLI-shaped entry point: read `cac_micros`, `ltv_micros` and `customers`
/// from a JSON object and return the cohort's payback receipt.
///
/// Missing or non-u64 counts are an error. A well-formed zero-customer
/// cohort is not an error: it returns the honest refused receipt from
/// [`compute`], with no borrowed rate substituted.
pub fn run(args: &Value) -> Result<Value> {
    let cohort = Cohort {
        cac_micros: field_u64(args, "cac_micros")?,
        ltv_micros: field_u64(args, "ltv_micros")?,
        customers: field_u64(args, "customers")?,
    };
    Ok(compute(&cohort))
}
