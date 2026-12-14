//! F32 — receipt tests for the labor marketplace escrow/dispute kernel.
//!
//! The module is included by path so this suite compiles without any `lib.rs`
//! wiring; the exact one-line wiring diff is reported separately for the
//! parent session. Each test inspects the receipt returned by `settle`/`run`,
//! because the receipt is the contract a caller actually sees: delivered and
//! undisputed pays the escrow, a dispute holds it (never auto-pays), and a
//! zero-escrow listing is refused with the reason named.

#[path = "../src/labor_marketplace.rs"]
mod labor_marketplace;

use labor_marketplace::{Listing, SCHEMA, run, settle};
use serde_json::json;

/// Amount held in escrow by the test listings: a fixture, not a market rate.
const ESCROW: u64 = 1_000;

fn listing(escrow_micros: u64) -> Listing {
    Listing {
        id: "listing-alpha".to_owned(),
        escrow_micros,
    }
}

#[test]
fn delivered_and_undisputed_pays_escrow() {
    let receipt = settle(&listing(ESCROW), true, false);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["id"], "listing-alpha");
    assert_eq!(receipt["status"], "paid");
    assert_eq!(receipt["paid"], true);
    assert_eq!(receipt["held_in_escrow"], false);
    assert_eq!(receipt["refused"], false);
    assert_eq!(receipt["lane_killed"], false);
    assert_eq!(receipt["escrow_micros"], ESCROW);
    assert_eq!(receipt["payout_micros"], ESCROW);
    assert_eq!(receipt["held_micros"], 0);

    let via_run = run(&json!({
        "id": "listing-alpha",
        "escrow_micros": ESCROW,
        "delivered": true,
        "disputed": false,
    }))
    .expect("a delivered, undisputed listing must produce a receipt");
    assert_eq!(via_run, receipt);
}

#[test]
fn disputed_listing_holds_escrow_and_never_auto_pays() {
    // Even a delivered listing pays nothing while a dispute is open.
    let receipt = settle(&listing(ESCROW), true, true);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["status"], "held_in_escrow");
    assert_eq!(receipt["paid"], false);
    assert_eq!(receipt["held_in_escrow"], true);
    assert_eq!(receipt["refused"], false);
    assert_eq!(receipt["payout_micros"], 0);
    assert_eq!(receipt["held_micros"], ESCROW);
    let reason = receipt["reason"].as_str().expect("reason is named");
    assert!(
        reason.contains("disputed"),
        "reason names the dispute: {reason}"
    );

    let via_run = run(&json!({
        "listing": {"id": "listing-alpha", "escrow_micros": ESCROW},
        "delivered": true,
        "disputed": true,
    }))
    .expect("a disputed listing must produce a receipt");
    assert_eq!(via_run, receipt);

    // Undelivered and undisputed is held too: delivery is what releases escrow.
    let undelivered = settle(&listing(ESCROW), false, false);
    assert_eq!(undelivered["status"], "held_in_escrow");
    assert_eq!(undelivered["paid"], false);
    assert_eq!(undelivered["held_micros"], ESCROW);
}

#[test]
fn zero_escrow_is_refused_and_kills_lane_with_reason_named() {
    let receipt = settle(&listing(0), true, false);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["status"], "refused");
    assert_eq!(receipt["paid"], false);
    assert_eq!(receipt["held_in_escrow"], false);
    assert_eq!(receipt["refused"], true);
    assert_eq!(
        receipt["lane_killed"], true,
        "fee refusal kills the lane instead of settling quietly"
    );
    assert_eq!(receipt["payout_micros"], 0);
    assert_eq!(receipt["held_micros"], 0);
    let reason = receipt["reason"].as_str().expect("reason is named");
    assert!(
        reason.contains("zero escrow"),
        "refusal names the zero escrow: {reason}"
    );
    assert!(
        reason.contains("fee refusal"),
        "refusal names the fee refusal: {reason}"
    );

    // Refusal wins over delivery and dispute alike: no funded escrow, no lane.
    let via_run = run(&json!({
        "id": "listing-alpha",
        "escrow_micros": 0,
        "delivered": true,
        "disputed": true,
    }))
    .expect("a zero-escrow listing produces a refused receipt, not an error");
    assert_eq!(via_run["status"], "refused");
    assert_eq!(via_run["lane_killed"], true);
    assert_eq!(via_run["payout_micros"], 0);
}
