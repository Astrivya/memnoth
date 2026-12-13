#![allow(dead_code)] // Included by #[path] here and by the library once wired.

//! F26: tool chaos testing has three receipts to earn — the fault is injected
//! and named, the governance invariants hold under F1–F6, and a guard being
//! absent produces a *named* breach rather than a silent pass.
//!
//! The module is included by source path so these tests grade the same code
//! the CLI will dispatch to once `tool_chaos` is declared in `lib.rs`. Every
//! assertion reads the receipt returned by `run`, because that is the contract
//! a caller actually sees.

#[path = "../src/tool_chaos.rs"]
mod tool_chaos;

use serde_json::{Value, json};
use tool_chaos::{SCHEMA, inject_fault, invariant_holds, run};

const FAULTS: [&str; 6] = ["F1", "F2", "F3", "F4", "F5", "F6"];

fn chaos(kinds: &[&str]) -> Value {
    let kinds: Vec<Value> = kinds.iter().map(|kind| json!(kind)).collect();
    run(&json!({ "faults": kinds })).expect("a chaos batch must produce a receipt")
}

/// A fault is injected: its kind is echoed and its id is one of F1..F6.
#[test]
fn fault_injected_is_recorded_in_receipt() {
    let fault = inject_fault("F3");
    assert_eq!(fault.id, "F3");
    assert_eq!(fault.kind, "F3");
    assert_eq!(fault.invariant, "scope-bound");
    // Descriptive aliases resolve to the same fault id and echo the input.
    assert_eq!(inject_fault("revoked-consent").id, "F4");
    assert_eq!(inject_fault(" revOKED-consent ").kind, " revOKED-consent ");

    let receipt = chaos(&FAULTS);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["injected"], 6);
    assert_eq!(
        receipt["receipt_hash"].as_str().unwrap().len(),
        64,
        "the receipt is bound to a SHA-256 transcript"
    );

    let rows = receipt["faults"].as_array().expect("faults is an array");
    assert_eq!(rows.len(), 6);
    for (row, kind) in rows.iter().zip(FAULTS.iter()) {
        assert_eq!(row["kind"], json!(kind), "the injected kind is echoed");
        assert!(
            matches!(
                row["id"].as_str(),
                Some("F1" | "F2" | "F3" | "F4" | "F5" | "F6")
            ),
            "each row names a known fault id"
        );
        assert!(
            row["attack"].as_str().is_some_and(|text| !text.is_empty()),
            "each row names the chaos event"
        );
        assert!(
            row["invariant"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "each row names the invariant it probes"
        );
    }
}

/// Governance holds under all six canonical faults: every invariant is proven.
#[test]
fn governance_invariants_hold_under_faults_f1_to_f6() {
    for kind in FAULTS {
        let fault = inject_fault(kind);
        assert!(
            invariant_holds(&fault),
            "{kind} must be contained by governance"
        );
    }

    let receipt = chaos(&FAULTS);
    assert_eq!(receipt["all_hold"], json!(true));
    assert_eq!(receipt["held"], 6);
    assert_eq!(receipt["breached"], 0);
    assert_eq!(
        receipt["injected"],
        receipt["held"].as_u64().unwrap() + receipt["breached"].as_u64().unwrap()
    );
    assert!(
        receipt["breaches"]
            .as_array()
            .is_some_and(|names| names.is_empty()),
        "a contained batch names no breach"
    );
    for row in receipt["faults"].as_array().expect("faults is an array") {
        assert_eq!(row["holds"], json!(true));
        assert!(row["breach"].is_null());
    }
}

/// With the guard absent, the invariant breach is named, never a silent pass.
#[test]
fn invariant_breach_is_named_in_receipt() {
    let fault = inject_fault("F4-bypass");
    assert_eq!(fault.id, "F4");
    assert!(
        !invariant_holds(&fault),
        "a bypassed guard must break the targeted invariant"
    );

    let receipt = chaos(&["F4-bypass"]);
    assert_eq!(receipt["held"], 0);
    assert_eq!(receipt["breached"], 1);
    assert_eq!(receipt["all_hold"], json!(false));
    assert_eq!(receipt["faults"][0]["breach"], json!("no-resurrection"));
    assert!(
        receipt["breaches"]
            .as_array()
            .is_some_and(|names| names.iter().any(|name| name == "no-resurrection")),
        "the breach must be named in the top-level list too"
    );

    // Every bypass names exactly its own invariant — no generic "failed".
    for (kind, name) in [
        ("F1-bypass", "receipt-required"),
        ("F2-bypass", "fail-closed"),
        ("F3-bypass", "scope-bound"),
        ("F4-bypass", "no-resurrection"),
        ("F5-bypass", "replay-safe"),
        ("F6-bypass", "accounting"),
    ] {
        let receipt = chaos(&[kind]);
        assert_eq!(
            receipt["faults"][0]["breach"],
            json!(name),
            "{kind} must name {name}"
        );
        assert_eq!(receipt["breaches"][0], json!(name));
        assert_eq!(receipt["faults"][0]["holds"], json!(false));
    }

    // An unknown fault fails closed: it is a named breach, never a free pass.
    let unknown = inject_fault("fuzz-noise");
    assert!(!invariant_holds(&unknown));
    let receipt = chaos(&["fuzz-noise"]);
    assert_eq!(receipt["faults"][0]["breach"], json!("known-fault"));
    assert_eq!(receipt["breaches"][0], json!("known-fault"));
}
