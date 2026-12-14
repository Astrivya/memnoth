//! Wave-6 P0-04 receipt tests for the MCP-audience-separation core.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence, not the
//! cloud enforcement path. The module is included by source path so these tests
//! grade the same code a later wiring pass will dispatch to. No signature, no
//! audience claim, no expiry and no minted credential — only the pure grade and
//! its JSON receipt.

#[path = "../src/mcp_audience.rs"]
mod mcp_audience;

use mcp_audience::{EMPTY_NOTE, SCHEMA, run};
use serde_json::{Value, json};

fn evidence(mode: &str, scopes: &[&str], surface: &str) -> Value {
    json!({
        "credential": { "mode": mode, "scopes": scopes },
        "surface": surface,
    })
}

/// Conforming evidence: the admitted mode or cap for each surface passes.
#[test]
fn admitted_audience_passes() {
    let cases = [
        (evidence("rs256_session", &[], "cloud_api"), "cloud_api"),
        (
            evidence("hs256_hosted", &["mcp:read"], "metering"),
            "metering",
        ),
        (evidence("rs256_session", &[], "metering"), "metering"),
        (
            evidence("hs256_hosted", &["mcp:read", "mcp:write"], "mcp_write"),
            "mcp_write",
        ),
    ];
    for (args, surface) in cases {
        let receipt = run(&args).expect("allow receipt");
        assert_eq!(receipt["schema"], json!(SCHEMA), "{args}");
        assert_eq!(receipt["status"], json!("pass"), "{args}");
        assert_eq!(receipt["green"], json!(true), "{args}");
        assert_eq!(receipt["decision"], json!("allow"), "{args}");
        assert_eq!(receipt["surface"], json!(surface), "{args}");
        assert_eq!(receipt["reasons"], json!([]), "{args}");
    }

    let read_cap = run(&evidence(
        "hs256_hosted",
        &["mcp:read", "mcp:write"],
        "mcp_write",
    ))
    .expect("cap receipt");
    assert_eq!(read_cap["mcp_scope"], json!(true));
    assert_eq!(read_cap["mcp_read_cap"], json!(false));

    let mint = run(&json!({
        "credential": { "mode": "rs256_session", "scopes": [] },
        "surface": "mint",
        "requested_scope": "write",
        "approver_scope": "write",
    }))
    .expect("mint receipt");
    assert_eq!(mint["status"], json!("pass"));
    assert_eq!(mint["minted_scope"], json!("write"));
}

/// Violating evidence: every audience or cap refusal is named.
#[test]
fn refusals_are_named() {
    let cases = [
        (
            evidence("hs256_hosted", &["mcp:read"], "cloud_api"),
            "hosted_jwt_rejected_on_cloud_api",
        ),
        (
            evidence("static_bearer", &[], "cloud_api"),
            "static_bearer_rejected",
        ),
        (
            evidence("static_bearer", &[], "metering"),
            "static_bearer_rejected_on_metering",
        ),
        (
            evidence("hs256_hosted", &["mcp:read"], "mcp_write"),
            "mcp_read_cap_blocks_write",
        ),
    ];
    for (args, expected) in cases {
        let receipt = run(&args).expect("deny receipt");
        assert_eq!(receipt["schema"], json!(SCHEMA), "{args}");
        assert_eq!(receipt["status"], json!("refusal"), "{args}");
        assert_eq!(receipt["green"], json!(false), "{args}");
        assert_eq!(receipt["decision"], json!("deny"), "{args}");
        let reasons = receipt["reasons"].as_array().expect("named reasons");
        assert!(
            reasons.contains(&json!(expected)),
            "{expected} not named in {reasons:?} for {args}"
        );
    }

    let capped = run(&evidence("hs256_hosted", &["mcp:read"], "mcp_write")).expect("cap refusal");
    assert_eq!(capped["mcp_scope"], json!(true));
    assert_eq!(capped["mcp_read_cap"], json!(true));

    let read_approver = run(&json!({
        "credential": { "mode": "rs256_session", "scopes": [] },
        "surface": "mint",
        "requested_scope": "write",
        "approver_scope": "read",
    }))
    .expect("mint refusal");
    assert_eq!(read_approver["status"], json!("refusal"));
    assert_eq!(read_approver["minted_scope"], json!("read"));
    let reasons = read_approver["reasons"].as_array().expect("named reasons");
    assert!(reasons.contains(&json!("read_only_cannot_mint_write")));

    let hosted_mint = run(&json!({
        "credential": { "mode": "hs256_hosted", "scopes": ["mcp:read"] },
        "surface": "mint",
        "requested_scope": "read",
        "approver_scope": "write",
    }))
    .expect("mint refusal");
    let reasons = hosted_mint["reasons"].as_array().expect("named reasons");
    assert!(reasons.contains(&json!("non_session_cannot_mint")));
}

/// Missing evidence is an honest empty, never an allow by default.
#[test]
fn empty_evidence_is_honest() {
    for args in [
        json!({}),
        json!({ "credential": null, "surface": "cloud_api" }),
        json!({ "credential": { "mode": "rs256_session", "scopes": [] } }),
    ] {
        let receipt = run(&args).expect("empty receipt");
        assert_eq!(receipt["schema"], json!(SCHEMA), "{args}");
        assert_eq!(receipt["status"], json!("empty"), "{args}");
        assert_eq!(receipt["empty"], json!(true), "{args}");
        assert_eq!(receipt["green"], json!(false), "{args}");
        assert_eq!(receipt["decision"], json!(null), "{args}");
        assert_eq!(receipt["scopes"], json!([]), "{args}");
        assert_eq!(receipt["reasons"], json!([]), "{args}");
        assert_eq!(receipt["note"], json!(EMPTY_NOTE), "{args}");
    }

    for args in [
        json!([]),
        json!({ "credential": {}, "surface": "cloud_api" }),
        json!({ "credential": { "mode": "unknown", "scopes": [] }, "surface": "cloud_api" }),
        json!({ "credential": { "mode": "rs256_session", "scopes": [1] }, "surface": "cloud_api" }),
        json!({ "credential": { "mode": "rs256_session" }, "surface": "other" }),
        json!({
            "credential": { "mode": "rs256_session" },
            "surface": "mint",
            "requested_scope": "write",
            "approver_scope": "admin",
        }),
    ] {
        assert!(run(&args).is_err(), "malformed evidence accepted: {args}");
    }
}
