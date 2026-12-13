//! F31: fleet kernel - verify before integrate.
//!
//! A worker may only be folded into the fleet when it carries a named spawn
//! receipt and the verification flag is set. The three receipts pinned here
//! are: an unverified worker is refused, a verified one is integrated, and the
//! spawn receipt is named so it can be audited.

#[path = "../src/fleet_kernel.rs"]
mod fleet_kernel;

use fleet_kernel::{RECEIPT_PREFIX, SCHEMA, integrate, run, spawn};
use serde_json::json;

#[test]
fn unverified_worker_is_not_integrated() {
    let worker = spawn("worker-alpha").expect("a non-blank spec names a worker");
    assert!(
        !integrate(&worker, false),
        "an unverified worker must never be integrated"
    );
    assert!(!integrate("", true), "a blank id is not a worker");
    assert!(
        !integrate("worker-alpha", true),
        "an id that did not come from spawn is not a named receipt"
    );

    let receipt = run(&json!({ "spec": "worker-alpha", "verified": false }))
        .expect("a valid spec still produces a receipt");
    assert_eq!(receipt["integrated"], false);
    assert_eq!(receipt["verified"], false);
    assert_eq!(receipt["schema"], SCHEMA);
}

#[test]
fn verified_worker_is_integrated() {
    let worker = spawn("worker-beta").expect("a non-blank spec names a worker");
    assert!(integrate(&worker, true), "a verified worker is integrated");

    let receipt = run(&json!({ "spec": "worker-beta", "verified": true }))
        .expect("a valid spec produces a receipt");
    assert_eq!(receipt["integrated"], true);
    assert_eq!(receipt["verified"], true);
}

#[test]
fn spawn_receipt_is_named() {
    let worker = spawn("worker-gamma").expect("a non-blank spec names a worker");
    assert!(
        worker.starts_with(RECEIPT_PREFIX),
        "the spawn receipt carries the kernel schema prefix"
    );
    assert!(worker.contains("worker-gamma"));

    let receipt = run(&json!({ "spec": "worker-gamma", "verified": true }))
        .expect("a valid spec produces a receipt");
    assert_eq!(
        receipt["receipt"], worker,
        "run reports the exact named spawn receipt"
    );

    assert!(spawn("   ").is_none(), "a blank spec cannot be spawned");
}
