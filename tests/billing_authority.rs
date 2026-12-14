//! Wave-6 P0-03 receipt tests for the billing-authority core.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence, not the
//! cloud enforcement path. The module is included by source path so these tests
//! grade the same code a later wiring pass will dispatch to. No order, no
//! provider, no money movement — only the pure grade and its JSON receipt.

#[path = "../src/billing_authority.rs"]
mod billing_authority;

use billing_authority::{EMPTY_NOTE, SCHEMA, run};
use serde_json::{Value, json};

fn evidence(role: &str, scope: Option<&str>, bound: bool, action: &str) -> Value {
    json!({
        "actor": {
            "role": role,
            "key_scope": scope,
            "key_bound": bound,
        },
        "action": action,
    })
}

/// Conforming evidence: the owner money acts and the billing read and create
/// acts the item admits all pass.
#[test]
fn admitted_authority_passes() {
    let cases = [
        (evidence("owner", None, false, "money_write"), "money_write"),
        (
            evidence("owner", Some("write"), false, "money_write"),
            "money_write",
        ),
        (
            evidence("owner", Some("write"), false, "settlement"),
            "settlement",
        ),
        (evidence("owner", None, false, "money_read"), "money_read"),
        (
            evidence("billing", Some("read"), false, "money_read"),
            "money_read",
        ),
        (
            evidence("member", None, false, "project_create"),
            "project_create",
        ),
    ];
    for (args, action) in cases {
        let receipt = run(&args).expect("allow receipt");
        assert_eq!(receipt["schema"], json!(SCHEMA), "{args}");
        assert_eq!(receipt["status"], json!("pass"), "{args}");
        assert_eq!(receipt["green"], json!(true), "{args}");
        assert_eq!(receipt["decision"], json!("allow"), "{args}");
        assert_eq!(receipt["action"], json!(action), "{args}");
        assert_eq!(receipt["reasons"], json!([]), "{args}");
    }
}

/// Violating evidence: every refusal carries the named rule that fired.
#[test]
fn refusals_are_named() {
    let cases = [
        (
            evidence("guest", Some("write"), false, "money_write"),
            "role_not_owner",
        ),
        (
            evidence("member", Some("write"), false, "money_write"),
            "role_not_owner",
        ),
        (
            evidence("billing", Some("write"), false, "money_write"),
            "billing_cannot_write_money",
        ),
        (
            evidence("admin", Some("write"), false, "settlement"),
            "role_not_owner",
        ),
        (
            evidence("owner", Some("read"), false, "money_write"),
            "read_only_key",
        ),
        (
            evidence("owner", Some("write"), true, "money_write"),
            "bound_key",
        ),
        (
            evidence("member", None, false, "money_read"),
            "role_not_a_money_reader",
        ),
        (
            evidence("billing", None, false, "team_create"),
            "billing_excluded_from_create",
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

    // Two rules can fire on one actor and both are named, not collapsed.
    let both =
        run(&evidence("billing", Some("read"), true, "money_write")).expect("multi-reason receipt");
    let reasons = both["reasons"].as_array().expect("named reasons");
    assert!(reasons.contains(&json!("billing_cannot_write_money")));
    assert!(reasons.contains(&json!("read_only_key")));
    assert!(reasons.contains(&json!("bound_key")));
}

/// Missing evidence is an honest empty, never an allow by default.
#[test]
fn empty_evidence_is_honest() {
    for args in [
        json!({}),
        json!({ "actor": null, "action": "money_write" }),
        json!({ "actor": { "role": "owner", "key_bound": false } }),
    ] {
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
        json!({ "actor": {}, "action": "money_write" }),
        json!({ "actor": { "role": "owner", "key_scope": "admin", "key_bound": false }, "action": "money_write" }),
        json!({ "actor": { "role": "owner", "key_scope": null }, "action": "money_write" }),
        json!({ "actor": { "role": "owner", "key_scope": null, "key_bound": false }, "action": "refund" }),
    ] {
        assert!(run(&args).is_err(), "malformed evidence accepted: {args}");
    }
}
