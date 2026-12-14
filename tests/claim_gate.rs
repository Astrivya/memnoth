//! Wave-6 P0-01 receipt tests for the stop-claims core.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence, not the
//! cloud enforcement path. The module is included by source path so these tests
//! grade the same code a later wiring pass will dispatch to. No tree scan, no
//! gate receipt, no process spawn — only the pure grade and its JSON receipt.

#[path = "../src/claim_gate.rs"]
mod claim_gate;

use claim_gate::{EMPTY_NOTE, SCHEMA, UNGATED, run};
use serde_json::{Value, json};

/// Conforming evidence: every lane carries the caller's gate flag.
#[test]
fn gated_claims_pass() {
    let args = json!({
        "claims": [
            { "lane": "team", "claim": "team-governed", "gated": true },
            { "lane": "mcp", "claim": "governed-mcp", "gated": true },
        ],
    });
    let receipt = run(&args).expect("pass receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("pass"));
    assert_eq!(receipt["green"], json!(true));
    assert_eq!(receipt["empty"], json!(false));
    assert_eq!(receipt["claim_count"], json!(2));
    assert_eq!(receipt["gated_count"], json!(2));
    assert_eq!(receipt["refused"], json!([]));
    assert!(
        receipt["note"]
            .as_str()
            .is_some_and(|note| note.contains("no gate receipt was verified here")),
        "a pass must not claim a receipt was verified: {receipt}"
    );
    assert_eq!(run(&args).expect("repeat receipt"), receipt);
}

/// Violating evidence: an ungated lane is refused with its lane and claim.
#[test]
fn ungated_claim_is_named() {
    let receipt = run(&json!({
        "claims": [
            { "lane": "team", "claim": "team-governed", "gated": true },
            { "lane": "mcp", "claim": "governed-mcp", "gated": false },
            { "lane": "paid", "claim": "paid-active", "gated": false },
        ],
    }))
    .expect("refusal receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("refusal"));
    assert_eq!(receipt["green"], json!(false));
    assert_eq!(receipt["claim_count"], json!(3));
    assert_eq!(receipt["gated_count"], json!(1));

    let refused = receipt["refused"].as_array().expect("refused rows");
    assert_eq!(refused.len(), 2);
    for (row, lane, claim) in [
        (&refused[0], "mcp", "governed-mcp"),
        (&refused[1], "paid", "paid-active"),
    ] {
        assert_eq!(row["lane"], json!(lane));
        assert_eq!(row["claim"], json!(claim));
        assert_eq!(row["reason"], json!(UNGATED));
    }
}

/// No claims is an honest empty, never a green with nothing behind it.
#[test]
fn empty_claims_are_honest() {
    for args in [
        json!({}),
        json!({ "claims": [] }),
        json!({ "claims": null }),
    ] {
        let receipt = run(&args).expect("empty receipt");
        assert_eq!(receipt["schema"], json!(SCHEMA), "{args}");
        assert_eq!(receipt["status"], json!("empty"), "{args}");
        assert_eq!(receipt["empty"], json!(true), "{args}");
        assert_eq!(
            receipt["green"],
            json!(false),
            "{args}: empty must not look green"
        );
        assert_eq!(receipt["claim_count"], json!(0), "{args}");
        assert_eq!(receipt["claims"], json!([]), "{args}");
        assert_eq!(receipt["refused"], json!([]), "{args}");
        assert_eq!(receipt["note"], json!(EMPTY_NOTE), "{args}");
    }

    for args in [
        json!([]),
        json!({ "claims": {} }),
        json!({ "claims": [{ "claim": "x", "gated": true }] }),
        json!({ "claims": [{ "lane": "x", "gated": true }] }),
        json!({ "claims": [{ "lane": "x", "claim": "x", "gated": "yes" }] }),
    ] {
        assert!(run(&args).is_err(), "malformed evidence accepted: {args}");
    }
}
