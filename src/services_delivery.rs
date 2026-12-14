//! Wave-6 F167 — Services delivery: hours tracked, conversion to a subscription measured.
//!
//! A services engagement is delivered hours for one client, and it either
//! converts that client to a subscription or it does not. This module is the
//! single, pure source of truth for reporting both: no files, no network, no
//! clock, no model.
//!
//! [`report`] sums the tracked hours and states the conversion count beside
//! its denominator, so a rate is never a bare number. With no engagements
//! there is nothing to divide by: the conversion rate is `null`, honestly,
//! rather than a fabricated zero that would read as "nobody converted".
//!
//! A CLI caller passes the engagements as a JSON array under `"engagements"`
//! and reads an auditable receipt with [`run`].

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-services-delivery/1";

/// One services engagement: hours delivered for one client, and whether that
/// delivery converted the client to a subscription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Engagement {
    /// The client the hours were delivered for.
    pub client: String,
    /// Hours tracked on this engagement.
    pub hours: u64,
    /// Whether this engagement converted the client to a subscription.
    pub converted: bool,
}

/// Report tracked hours and measured conversion over `es`.
///
/// The returned value always carries `schema`, `total_hours`,
/// `engagement_count`, `converted_count`, `not_converted_count`,
/// `conversion_rate` and `details`, so a caller can reconcile the totals
/// against the engagements themselves:
///
/// * `total_hours` is the sum of every engagement's `hours` (saturating, so
///   an absurd input cannot wrap or panic),
/// * `engagement_count` is the denominator and `converted_count` the
///   numerator of the conversion rate,
/// * `conversion_rate` is `converted_count / engagement_count` as a float,
///   or `null` when `engagement_count` is zero — no engagements means no
///   measured rate, not a rate of zero.
pub fn report(es: &[Engagement]) -> Value {
    let total_hours: u64 = es.iter().fold(0u64, |acc, e| acc.saturating_add(e.hours));
    let converted_count = es.iter().filter(|e| e.converted).count();
    let engagement_count = es.len();

    let conversion_rate = if engagement_count == 0 {
        Value::Null
    } else {
        json!(converted_count as f64 / engagement_count as f64)
    };

    let details: Vec<Value> = es
        .iter()
        .map(|e| {
            json!({
                "client": e.client,
                "hours": e.hours,
                "converted": e.converted,
            })
        })
        .collect();

    json!({
        "schema": SCHEMA,
        "total_hours": total_hours,
        "engagement_count": engagement_count,
        "converted_count": converted_count,
        "not_converted_count": engagement_count - converted_count,
        "conversion_rate": conversion_rate,
        "details": details,
    })
}

/// CLI-shaped entry point: read `"engagements"` from a JSON object and return
/// the delivery receipt.
///
/// Each entry must be an object with a non-blank `client` string, a
/// non-negative integer `hours`, and a boolean `converted`. Missing,
/// non-array, or malformed entries are an error rather than a silent empty
/// report: an empty list would read as "no engagements were delivered" when
/// the caller in fact sent something that could not be understood.
pub fn run(args: &Value) -> Result<Value> {
    let raw = args
        .get("engagements")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'engagements' array"))?;

    let mut engagements: Vec<Engagement> = Vec::with_capacity(raw.len());
    for (i, item) in raw.iter().enumerate() {
        let client = item
            .get("client")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("engagements[{i}].client must be a string"))?;
        if client.trim().is_empty() {
            return Err(anyhow!("engagements[{i}].client must not be blank"));
        }
        let hours = item
            .get("hours")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("engagements[{i}].hours must be an unsigned integer"))?;
        let converted = item
            .get("converted")
            .and_then(Value::as_bool)
            .ok_or_else(|| anyhow!("engagements[{i}].converted must be a boolean"))?;
        engagements.push(Engagement {
            client: client.to_string(),
            hours,
            converted,
        });
    }

    Ok(report(&engagements))
}
