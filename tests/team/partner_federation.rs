#![allow(dead_code)] // Included by #[path] here and (once wired) by the library.

//! F49 — receipt checks for partner-federated memory.
//!
//! The module is included by path so this test needs no `lib.rs` wiring; the
//! exact one-line wiring diff is reported separately for the parent session.
//! Every test reads the receipt returned by `run`, because the receipt is the
//! contract a caller actually sees: a signed agreement admits a listed scope,
//! a revoked agreement refuses every scope, and an unlisted scope is refused.

#[path = "../../src/team/partner_federation.rs"]
mod partner_federation;

use partner_federation::{Agreement, SCHEMA, admit, revoke, run, sign};
use serde_json::{Value, json};

fn unsigned_agreement() -> Agreement {
    Agreement::new(
        "",
        vec!["memory:read".to_string(), "memory:write".to_string()],
    )
}

fn signed_agreement() -> Agreement {
    let mut agreement = unsigned_agreement();
    sign(&mut agreement, "partner-acme");
    agreement
}

fn receipt_args(agreement: &Agreement, scope: &str) -> Value {
    json!({
        "partner": agreement.partner,
        "signed": agreement.signed,
        "revoked": agreement.revoked,
        "scopes": agreement.scopes,
        "scope": scope,
    })
}

/// A signed agreement admits a listed scope: `admit` answers true and the
/// receipt says so, naming the partner and the admitted scope.
#[test]
fn signed_agreement_admits_listed_scope_receipt() {
    let mut agreement = unsigned_agreement();
    assert!(
        !admit(&agreement, "memory:read"),
        "an unsigned agreement admits nothing, even for a listed scope"
    );

    sign(&mut agreement, "partner-acme");
    assert_eq!(agreement.partner, "partner-acme");
    assert!(agreement.signed);
    assert!(!agreement.revoked);
    assert!(admit(&agreement, "memory:read"));

    let receipt = run(&receipt_args(&agreement, "memory:read"))
        .expect("a signed agreement must produce a receipt");
    assert_eq!(receipt["schema"], json!("mn-partner-federation/1"));
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["admitted"], json!(true));
    assert_eq!(receipt["status"], json!("admitted"));
    assert_eq!(receipt["reason_code"], json!("admitted"));
    assert_eq!(receipt["partner"], json!("partner-acme"));
    assert_eq!(receipt["signed"], json!(true));
    assert_eq!(receipt["revoked"], json!(false));
    assert_eq!(receipt["scope"], json!("memory:read"));
    assert_eq!(receipt["scopes"], json!(["memory:read", "memory:write"]));
}

/// A revoked agreement refuses every scope, listed or not, and stays revoked:
/// the signature is cleared and re-signing the same value does not revive it.
#[test]
fn revoked_agreement_refuses_every_scope_receipt() {
    let mut agreement = signed_agreement();
    assert!(admit(&agreement, "memory:read"));

    revoke(&mut agreement);
    assert!(agreement.revoked);
    assert!(!agreement.signed);
    for scope in ["memory:read", "memory:write", "memory:admin", ""] {
        assert!(
            !admit(&agreement, scope),
            "a revoked agreement refuses scope {scope:?}"
        );
    }

    let receipt = run(&receipt_args(&agreement, "memory:read"))
        .expect("a revoked agreement must still produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["admitted"], json!(false));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["reason_code"], json!("revoked"));
    // The refusal still names the partner whose agreement was revoked.
    assert_eq!(receipt["partner"], json!("partner-acme"));
    assert_eq!(receipt["revoked"], json!(true));

    sign(&mut agreement, "partner-acme");
    assert!(
        !admit(&agreement, "memory:read"),
        "re-signing a revoked agreement must not resurrect it"
    );
}

/// An unlisted scope is refused even under a signed, unrevoked agreement, and
/// scope matching is exact.
#[test]
fn unlisted_scope_is_refused_receipt() {
    let agreement = signed_agreement();
    assert!(admit(&agreement, "memory:write"));
    assert!(!admit(&agreement, "memory:admin"));
    assert!(
        !admit(&agreement, "Memory:read"),
        "scope matching is exact: no case folding"
    );

    let receipt = run(&receipt_args(&agreement, "memory:admin"))
        .expect("an out-of-scope request must still produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["admitted"], json!(false));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["reason_code"], json!("out_of_scope"));
    assert_eq!(receipt["partner"], json!("partner-acme"));
    assert_eq!(receipt["signed"], json!(true));
    assert_eq!(receipt["scope"], json!("memory:admin"));
    assert_eq!(
        receipt["scopes"],
        json!(["memory:read", "memory:write"]),
        "the receipt keeps the listed scopes so the refusal is auditable"
    );
}
