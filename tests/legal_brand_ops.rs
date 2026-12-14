//! F159 — receipt checks for legal / brand operations review cadence.
//!
//! Pure, in-process checks: no network, no model, no filesystem. The module is
//! included by path so this test needs no `lib.rs` wiring; the exact one-line
//! wiring diff is reported separately for the parent session. Every test reads
//! the receipt returned by `run`, because the receipt is the contract a caller
//! actually sees.

#[path = "../src/legal_brand_ops.rs"]
mod legal_brand_ops;

use legal_brand_ops::{Asset, REASON_REVIEW_OVERDUE, SCHEMA, readiness, run};
use serde_json::{Value, json};

fn current_asset() -> Asset {
    Asset::new("trademark-registration", 2_000, 1_000)
}

fn args(assets: Value, now_ms: u64) -> Value {
    json!({
        "assets": assets,
        "now_ms": now_ms,
    })
}

/// A current asset reads ready: `1/1`, the direct `readiness` receipt and the
/// CLI-shaped `run` receipt agree, and the asset row states why it is current.
#[test]
fn receipt_current_asset_is_ready() {
    let asset = current_asset();
    assert!(asset.is_current(1_500));
    assert!(!asset.is_overdue(1_500));
    assert_eq!(asset.status(1_500), "current");
    // The due instant itself is still current; strictly after it is overdue.
    assert!(asset.is_current(2_000));
    assert!(asset.is_overdue(2_001));

    let receipt = readiness(&[asset], 1_500);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["ready"], json!(true));
    assert_eq!(receipt["claim"], json!("ready"));
    assert_eq!(receipt["now_ms"], json!(1_500_u64));
    assert_eq!(receipt["total"], json!(1));
    assert_eq!(receipt["current"], json!(1));
    assert_eq!(receipt["overdue"], json!(0));
    assert_eq!(receipt["denominator"], json!(1));
    assert_eq!(receipt["current_of_total"], json!("1/1"));
    assert_eq!(receipt["overdue_of_total"], json!("0/1"));
    assert_eq!(receipt["current_ratio"], json!(1.0));
    assert_eq!(receipt["current_names"], json!(["trademark-registration"]));
    assert_eq!(receipt["overdue_names"], json!([]));
    assert_eq!(receipt["overdue_assets"], json!([]));
    let row = &receipt["assets"][0];
    assert_eq!(row["name"], json!("trademark-registration"));
    assert_eq!(row["status"], json!("current"));
    assert_eq!(row["review_due_ms"], json!(2_000_u64));
    assert_eq!(row["reviewed_at_ms"], json!(1_000_u64));

    let via_run = run(&args(
        json!([{
            "name": "trademark-registration",
            "review_due_ms": 2_000,
            "reviewed_at_ms": 1_000,
        }]),
        1_500,
    ))
    .expect("current asset must produce a receipt");
    assert_eq!(via_run, receipt);

    // The JSON-string convenience entry point yields the very same receipt.
    let via_json = legal_brand_ops::run_json(
        &args(
            json!([{
                "name": "trademark-registration",
                "review_due_ms": 2_000,
                "reviewed_at_ms": 1_000,
            }]),
            1_500,
        )
        .to_string(),
    )
    .expect("run_json receipt");
    assert_eq!(via_json, receipt);
}

/// An overdue asset is flagged by name, not dropped: the receipt names it in
/// `overdue_names` and `overdue_assets` with its due date, last review, and
/// how far overdue it is, while a current neighbour keeps the counts honest
/// at `1/2`.
#[test]
fn receipt_overdue_asset_is_flagged_by_name() {
    let assets = [
        Asset {
            name: "brand-guidelines".to_string(),
            review_due_ms: 5_000,
            reviewed_at_ms: 1_000,
        },
        Asset {
            name: "privacy-policy".to_string(),
            review_due_ms: 1_000,
            reviewed_at_ms: 500,
        },
    ];
    assert!(assets[1].is_overdue(2_000));
    assert_eq!(assets[1].overdue_by_ms(2_000), 1_000);

    let receipt = readiness(&assets, 2_000);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["ready"], json!(false));
    assert_eq!(receipt["claim"], json!("not_ready_gaps_remain"));
    assert_eq!(receipt["total"], json!(2));
    assert_eq!(receipt["current"], json!(1));
    assert_eq!(receipt["overdue"], json!(1));
    assert_eq!(receipt["denominator"], json!(2));
    assert_eq!(receipt["current_of_total"], json!("1/2"));
    assert_eq!(receipt["overdue_of_total"], json!("1/2"));
    assert_eq!(receipt["current_ratio"], json!(0.5));
    assert_eq!(receipt["current_names"], json!(["brand-guidelines"]));
    assert_eq!(receipt["overdue_names"], json!(["privacy-policy"]));

    let gap = &receipt["overdue_assets"][0];
    assert_eq!(gap["name"], json!("privacy-policy"));
    assert_eq!(gap["reason_code"], json!(REASON_REVIEW_OVERDUE));
    assert_eq!(gap["review_due_ms"], json!(1_000_u64));
    assert_eq!(gap["reviewed_at_ms"], json!(500_u64));
    assert_eq!(gap["overdue_by_ms"], json!(1_000_u64));
    let reason = gap["reason"].as_str().expect("reason is a string");
    assert!(
        reason.contains("privacy-policy"),
        "reason must name the asset"
    );
    assert!(reason.contains("overdue"));

    assert_eq!(receipt["assets"][0]["status"], json!("current"));
    assert_eq!(receipt["assets"][1]["status"], json!("overdue"));
    assert_eq!(receipt["assets"][1]["name"], json!("privacy-policy"));

    let via_run = run(&args(
        json!([
            {
                "name": "brand-guidelines",
                "review_due_ms": 5_000,
                "reviewed_at_ms": 1_000,
            },
            {
                "name": "privacy-policy",
                "review_due_ms": 1_000,
                "reviewed_at_ms": 500,
            },
        ]),
        2_000,
    ))
    .expect("overdue asset must produce a receipt");
    assert_eq!(via_run, receipt);
}

/// An empty calendar is honest, never ready: `0/0` with `ready: false`, empty
/// name lists, and the supplied `now_ms` echoed — whether the caller passes
/// an explicit empty list or omits `assets` entirely.
#[test]
fn receipt_empty_calendar_is_honest_not_ready() {
    let receipt = readiness(&[], 1_500);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["ready"], json!(false));
    assert_eq!(receipt["claim"], json!("not_ready_gaps_remain"));
    assert_eq!(receipt["now_ms"], json!(1_500_u64));
    assert_eq!(receipt["total"], json!(0));
    assert_eq!(receipt["current"], json!(0));
    assert_eq!(receipt["overdue"], json!(0));
    assert_eq!(receipt["denominator"], json!(0));
    assert_eq!(receipt["current_of_total"], json!("0/0"));
    assert_eq!(receipt["overdue_of_total"], json!("0/0"));
    assert_eq!(receipt["current_ratio"], json!(0.0));
    assert_eq!(receipt["current_names"], json!([]));
    assert_eq!(receipt["overdue_names"], json!([]));
    assert_eq!(receipt["overdue_assets"], json!([]));
    assert_eq!(receipt["assets"], json!([]));

    let explicit_empty =
        run(&args(json!([]), 1_500)).expect("explicit empty calendar must produce a receipt");
    assert_eq!(explicit_empty, receipt);

    let omitted_assets =
        run(&json!({ "now_ms": 1_500 })).expect("omitted assets must produce a receipt");
    assert_eq!(omitted_assets, receipt);
    assert_eq!(omitted_assets["ready"], json!(false));
}
