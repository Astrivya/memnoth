//! Receipt tests for services delivery reporting (F167).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `services_delivery` is exported from the library,
//! this file can switch to `use memnoth::services_delivery::…` without
//! changing a test body. Every test reads the receipt returned by `run`,
//! because the receipt is the contract a caller actually sees.

#[path = "../src/services_delivery.rs"]
mod services_delivery;

use serde_json::{Value, json};
use services_delivery::{Engagement, SCHEMA, report, run};

fn engagement(client: &str, hours: u64, converted: bool) -> Engagement {
    Engagement {
        client: client.to_string(),
        hours,
        converted,
    }
}

/// Tracked hours are summed across every engagement, converted or not.
#[test]
fn hours_are_summed() {
    let direct = report(&[
        engagement("alpha", 10, true),
        engagement("beta", 25, false),
        engagement("gamma", 5, true),
    ]);
    assert_eq!(direct["total_hours"], json!(40));

    let receipt = run(&json!({
        "engagements": [
            { "client": "alpha", "hours": 10, "converted": true },
            { "client": "beta", "hours": 25, "converted": false },
            { "client": "gamma", "hours": 5, "converted": true },
        ]
    }))
    .expect("well-formed engagements must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["total_hours"], json!(40));
    assert_eq!(receipt["details"].as_array().map(Vec::len), Some(3));
}

/// Conversions are counted against their denominator, so the rate can be
/// reconciled: 2 converted out of 4 engagements is a rate of one half.
#[test]
fn conversion_is_counted_with_its_denominator() {
    let receipt = run(&json!({
        "engagements": [
            { "client": "alpha", "hours": 8, "converted": true },
            { "client": "beta", "hours": 8, "converted": false },
            { "client": "gamma", "hours": 8, "converted": true },
            { "client": "delta", "hours": 8, "converted": false },
        ]
    }))
    .expect("well-formed engagements must produce a receipt");
    assert_eq!(receipt["converted_count"], json!(2));
    assert_eq!(receipt["engagement_count"], json!(4));
    assert_eq!(receipt["not_converted_count"], json!(2));
    assert_eq!(receipt["conversion_rate"], json!(0.5));
}

/// With no engagements there is nothing to divide by: the rate is honestly
/// `null`, not a fabricated zero.
#[test]
fn zero_engagements_report_an_honest_null_rate() {
    let receipt = run(&json!({ "engagements": [] }))
        .expect("an empty engagements array must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["total_hours"], json!(0));
    assert_eq!(receipt["converted_count"], json!(0));
    assert_eq!(receipt["engagement_count"], json!(0));
    assert_eq!(receipt["not_converted_count"], json!(0));
    assert_eq!(
        receipt["conversion_rate"],
        Value::Null,
        "no engagements means no measured rate, never 0.0"
    );
    assert!(receipt["conversion_rate"].is_null());
}
