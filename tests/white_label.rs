//! F53 — receipt checks for the white-label agency vault gate.
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `white_label` is exported from the library,
//! this file can switch to `use memnoth::white_label::…` without changing
//! a test body. Every test reads the receipt returned by `run` (and
//! cross-checks `verdict` on the typed bundle), because the receipt is
//! the contract a caller actually sees.

#[path = "../src/white_label.rs"]
mod white_label;

use serde_json::{Value, json};
use white_label::{Bundle, SCHEMA, verdict};

fn bundle(
    revenue_micros: u64,
    cost_micros: u64,
    support_hours: u64,
    baseline_support_hours: u64,
) -> Bundle {
    Bundle {
        revenue_micros,
        cost_micros,
        support_hours,
        baseline_support_hours,
    }
}

/// A positive spread with support exactly at twice the baseline is
/// live: the spread on the receipt is the computed difference, and
/// there is no kill reason.
#[test]
fn positive_spread_within_support_is_live() {
    let direct = bundle(1_000_000, 400_000, 20, 10);
    assert_eq!(verdict(&direct)["verdict"], json!("live"));

    let receipt = json!({
        "bundle": {
            "revenue_micros": 1_000_000,
            "cost_micros": 400_000,
            "support_hours": 20,
            "baseline_support_hours": 10,
        }
    });
    let receipt = white_label::run(&receipt).expect("well-formed bundle must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("live"));
    assert_eq!(receipt["decision"], json!("live"));
    assert_eq!(receipt["live"], json!(true));
    assert_eq!(receipt["reason"], Value::Null);
    assert_eq!(receipt["reason_detail"], Value::Null);
    assert_eq!(receipt["revenue_micros"], json!(1_000_000));
    assert_eq!(receipt["cost_micros"], json!(400_000));
    assert_eq!(receipt["spread_micros"], json!(600_000));
    assert_eq!(receipt["spread_positive"], json!(true));
    assert_eq!(receipt["support_hours"], json!(20));
    assert_eq!(receipt["baseline_support_hours"], json!(10));
    assert_eq!(receipt["support_limit_hours"], json!(20));
    assert_eq!(receipt["support_within_limit"], json!(true));
}

/// Revenue below cost kills even with support inside the limit, and the
/// receipt names the spread — including the zero-spread boundary, which
/// is not positive either.
#[test]
fn negative_spread_kills() {
    let direct = bundle(300_000, 500_000, 5, 10);
    assert_eq!(verdict(&direct)["verdict"], json!("kill"));

    let receipt = white_label::run(&json!({
        "revenue_micros": 300_000,
        "cost_micros": 500_000,
        "support_hours": 5,
        "baseline_support_hours": 10,
    }))
    .expect("a losing bundle still produces a verdict receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("kill"));
    assert_eq!(receipt["decision"], json!("kill"));
    assert_eq!(receipt["live"], json!(false));
    assert_eq!(receipt["reason"], json!("non_positive_spread"));
    assert_eq!(receipt["spread_micros"], json!(-200_000));
    assert_eq!(receipt["spread_positive"], json!(false));
    assert_eq!(receipt["support_within_limit"], json!(true));

    // Zero spread is not positive: revenue exactly covering cost kills
    // under the same named reason.
    let even = white_label::run(&json!({
        "revenue_micros": 500_000,
        "cost_micros": 500_000,
        "support_hours": 5,
        "baseline_support_hours": 10,
    }))
    .expect("an even bundle still produces a verdict receipt");
    assert_eq!(even["verdict"], json!("kill"));
    assert_eq!(even["reason"], json!("non_positive_spread"));
    assert_eq!(even["spread_micros"], json!(0));
    assert_eq!(even["spread_positive"], json!(false));
}

/// Support above twice the baseline kills even on a positive spread,
/// and the receipt names the support blowout rather than the spread.
#[test]
fn support_blowout_kills() {
    let direct = bundle(1_000_000, 400_000, 25, 10);
    assert_eq!(verdict(&direct)["verdict"], json!("kill"));

    let receipt = white_label::run(&json!({
        "revenue_micros": 1_000_000,
        "cost_micros": 400_000,
        "support_hours": 25,
        "baseline_support_hours": 10,
    }))
    .expect("an over-supported bundle still produces a verdict receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("kill"));
    assert_eq!(receipt["decision"], json!("kill"));
    assert_eq!(receipt["live"], json!(false));
    assert_eq!(receipt["reason"], json!("support_above_twice_baseline"));
    assert_eq!(receipt["spread_micros"], json!(600_000));
    assert_eq!(receipt["spread_positive"], json!(true));
    assert_eq!(receipt["support_hours"], json!(25));
    assert_eq!(receipt["support_limit_hours"], json!(20));
    assert_eq!(receipt["support_within_limit"], json!(false));
}
