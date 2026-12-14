//! Wave-6 P0-02 receipt tests for the identity-denial core.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence, not the
//! cloud enforcement path. The module is included by source path so these tests
//! grade the same code a later wiring pass will dispatch to. No authentication,
//! no database, no read-path provisioning — only the pure grade and its receipt.

#[path = "../src/identity_denial.rs"]
mod identity_denial;

use identity_denial::{EMPTY_NOTE, SCHEMA, run};
use serde_json::{Value, json};

fn principal(role: &str, state: &str, grant: bool, claimed: &[&str]) -> Value {
    json!({
        "principal": {
            "db_role": role,
            "state": state,
            "grant_present": grant,
            "claimed_roles": claimed,
        },
    })
}

/// Conforming evidence: a live stored non-guest role is allowed.
#[test]
fn live_stored_role_is_allowed() {
    for role in ["owner", "member", "billing", "admin"] {
        let receipt = run(&principal(role, "active", false, &[])).expect("allow receipt");
        assert_eq!(receipt["schema"], json!(SCHEMA));
        assert_eq!(receipt["status"], json!("pass"), "{role}");
        assert_eq!(receipt["green"], json!(true), "{role}");
        assert_eq!(receipt["decision"], json!("allow"), "{role}");
        assert_eq!(receipt["reasons"], json!([]), "{role}");
        assert_eq!(
            receipt["claimed_roles_used_to_allow"],
            json!(false),
            "{role}"
        );
    }
}

/// Violating evidence: every deny rule is named, and claims or grants never
/// lift a deny.
#[test]
fn deny_rules_are_named() {
    let cases = [
        (
            principal("guest", "active", true, &["role:owner"]),
            "guest_role",
        ),
        (
            principal("guest", "expired_guest", false, &[]),
            "expired_guest",
        ),
        (
            principal("member", "absent", false, &[]),
            "absent_principal",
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
        assert_eq!(receipt["claimed_roles_used_to_allow"], json!(false));
    }

    // A claimed owner role on a stored guest still denies with the same name.
    let launder =
        run(&principal("guest", "active", true, &["role:owner"])).expect("laundering receipt");
    assert_eq!(launder["decision"], json!("deny"));
    assert_eq!(launder["reasons"], json!(["guest_role"]));
    assert_eq!(launder["claimed_roles"], json!(["role:owner"]));
}

/// No principal is an honest empty, never an allow with nothing behind it.
#[test]
fn empty_principal_is_honest() {
    for args in [json!({}), json!({ "principal": null })] {
        let receipt = run(&args).expect("empty receipt");
        assert_eq!(receipt["schema"], json!(SCHEMA), "{args}");
        assert_eq!(receipt["status"], json!("empty"), "{args}");
        assert_eq!(receipt["empty"], json!(true), "{args}");
        assert_eq!(receipt["green"], json!(false), "{args}");
        assert_eq!(receipt["decision"], json!(null), "{args}");
        assert_eq!(receipt["reasons"], json!([]), "{args}");
        assert_eq!(receipt["note"], json!(EMPTY_NOTE), "{args}");
    }

    for args in [
        json!([]),
        json!({ "principal": {} }),
        json!({ "principal": { "db_role": "owner", "grant_present": false } }),
        json!({ "principal": { "db_role": "owner", "state": "active", "grant_present": false, "claimed_roles": [1] } }),
    ] {
        assert!(run(&args).is_err(), "malformed evidence accepted: {args}");
    }
}
