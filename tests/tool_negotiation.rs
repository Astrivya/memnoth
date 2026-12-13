//! Focused receipt tests for the standalone agent-tool negotiation (F24).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Every test reads the receipt returned by `run`, because
//! the receipt is the contract a caller actually sees.

#[path = "../src/tool_negotiation.rs"]
mod tool_negotiation;

use serde_json::{Value, json};
use tool_negotiation::{SCHEMA, T3_REFUSED, offer, run};

fn args(tier: u8, needed: u8) -> Value {
    json!({ "tier": tier, "needed": needed })
}

/// An offer at or above the need is accepted as-is: the lease is granted.
#[test]
fn offer_accepted() {
    assert_eq!(offer(2, 1), tool_negotiation::Decision::Offer { tier: 2 });
    let receipt = run(&args(2, 1)).expect("accepted offer must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["tier"], json!(2));
    assert_eq!(receipt["needed"], json!(1));
    assert_eq!(receipt["decision"], json!("offer"));
    assert_eq!(receipt["leased_tier"], json!(2));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "an accepted offer must say why it was accepted"
    );
}

/// A need above the offered tier is answered with a counter-offer, not a
/// silent upgrade: the receipt names the tier the caller must move to.
#[test]
fn counter_offer_returned() {
    assert_eq!(offer(1, 2), tool_negotiation::Decision::Counter { tier: 2 });
    let receipt = run(&args(1, 2)).expect("counter-offer must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["decision"], json!("counter"));
    assert_eq!(receipt["counter_tier"], json!(2));
    assert!(receipt.get("leased_tier").is_none());
    assert_eq!(
        receipt["reason"],
        json!("need exceeds offered tier; counter-offer returned")
    );
}

/// Tier 3 is the privileged tier and is never leased downward: every ask that
/// would land on T3 is refused with a stated reason.
#[test]
fn tier_3_refused() {
    assert_eq!(
        offer(3, 2),
        tool_negotiation::Decision::Refuse { reason: T3_REFUSED }
    );
    let receipt = run(&args(3, 2)).expect("T3 refusal must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["decision"], json!("refuse"));
    assert_eq!(receipt["reason"], json!(T3_REFUSED));
    assert!(receipt.get("leased_tier").is_none());
    assert!(receipt.get("counter_tier").is_none());
}
