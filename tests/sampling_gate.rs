//! MC-25: three guarantees of the sampling-elicitation-roots gate.
//!
//! An ungranted sampling request is refused by name, never a silent empty
//! success; a granted and eliciting request is admitted; an ordinary
//! `tools/call` passes through unaffected.
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `sampling_gate` is exported from the library,
//! this file can switch to `use memnoth::sampling_gate::…` without changing
//! a test body.

#[path = "../src/sampling_gate.rs"]
mod sampling_gate;

use sampling_gate::{SCHEMA, decide, run};
use serde_json::json;

/// An ungranted sampling request is refused by name: `admitted` is false
/// and the reason names both the family and the missing grant.
#[test]
fn ungranted_sampling_refused_by_name() {
    let receipt = decide("sampling", false, true);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["kind"], "sampling");
    assert_eq!(receipt["gated"], true);
    assert_eq!(receipt["admitted"], false);
    assert_eq!(receipt["granted"], false);
    assert_eq!(receipt["elicits"], true);
    assert_eq!(receipt["reason"], "sampling_refused_not_granted");

    let receipt = run(&json!({
        "kind": "sampling/createMessage",
        "granted": false,
        "elicits": true,
    }))
    .expect("a refused sampling request must still produce a receipt");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["gated"], true);
    assert_eq!(receipt["admitted"], false);
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("sampling") && text.contains("not_granted")),
        "refusal must name sampling and the missing grant: {receipt}"
    );
}

/// A granted and eliciting gated request is admitted, for sampling and
/// roots alike.
#[test]
fn granted_and_eliciting_admitted() {
    for kind in ["sampling", "roots"] {
        let receipt = decide(kind, true, true);
        assert_eq!(receipt["schema"], SCHEMA);
        assert_eq!(receipt["gated"], true);
        assert_eq!(receipt["admitted"], true, "{kind} must be admitted");
        assert_eq!(receipt["granted"], true);
        assert_eq!(receipt["elicits"], true);
        assert_eq!(
            receipt["reason"],
            format!("{kind}_admitted_granted_and_elicited")
        );
    }

    let receipt = run(&json!({
        "kind": "roots/list",
        "granted": true,
        "elicits": true,
    }))
    .expect("an admitted roots request must produce a receipt");
    assert_eq!(receipt["admitted"], true);
    assert_eq!(receipt["reason"], "roots_admitted_granted_and_elicited");
}

/// An ordinary `tools/call` passes through unaffected, with or without a
/// grant: it is named as a pass-through, not gated and not refused.
#[test]
fn ordinary_call_pass_through() {
    for (granted, elicits) in [(false, false), (true, true)] {
        let receipt = decide("tools/call", granted, elicits);
        assert_eq!(receipt["schema"], SCHEMA);
        assert_eq!(receipt["kind"], "tools/call");
        assert_eq!(receipt["gated"], false);
        assert_eq!(receipt["admitted"], true);
        assert_eq!(receipt["reason"], "ordinary_request_pass_through");
    }

    let receipt =
        run(&json!({ "kind": "tools/call" })).expect("an ordinary call must produce a receipt");
    assert_eq!(receipt["admitted"], true);
    assert_eq!(receipt["gated"], false);
    assert_eq!(receipt["reason"], "ordinary_request_pass_through");
}
