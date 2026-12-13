//! Receipt tests for the F133 context freshness verification lifecycle.
//!
//! They cover both sides of `evaluate` (inside and outside the TTL) and the
//! reversibility guarantee of the sweep receipt returned by `demote`.

use memnoth::freshness::Freshness;
use memnoth::freshness::{State, demote, evaluate};

fn sample() -> Freshness {
    Freshness::new("session-42", 1_000, 10_000)
}

#[test]
fn fresh_within_ttl() {
    let f = sample();
    assert_eq!(evaluate(&f, 10_000), State::Fresh);
    assert_eq!(evaluate(&f, 10_999), State::Fresh);
}

#[test]
fn stale_after_ttl() {
    let f = sample();
    assert_eq!(evaluate(&f, 11_000), State::Stale);
    assert_eq!(evaluate(&f, 12_000), State::Stale);
}

#[test]
fn demote_produces_reversible_receipt() {
    let f = sample();
    let receipt = demote(&f);

    // The receipt records the demotion and keeps the original observation.
    assert_eq!(receipt.owner, f.owner);
    assert_eq!(receipt.ttl_ms, f.ttl_ms);
    assert_eq!(receipt.observed_at, f.observed_at);
    assert_eq!(receipt.state, State::Stale);

    // Reversible: restoring the receipt yields the exact pre-sweep record,
    // which reads fresh again inside its TTL.
    assert_eq!(receipt.revert(), f);
    assert_eq!(receipt.recheck(10_500), State::Fresh);
}
