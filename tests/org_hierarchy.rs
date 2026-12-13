//! F146 receipt tests for org → team → project inheritance.
//!
//! These are pure, in-process checks: no filesystem, network, clock or model.
//! The module is included by path so this slice adds no line to an existing
//! file; once `src/lib.rs` publishes `pub mod org_hierarchy;`, replace the
//! `#[path]` include with `use memnoth::org_hierarchy::{effective, explain};`.

#[path = "../src/org_hierarchy.rs"]
mod org_hierarchy;

use org_hierarchy::{effective, explain};
use serde_json::Value;

#[test]
fn a_narrower_deny_wins_over_a_wider_allow() {
    let scopes = ["org:share=allow", "team:share=deny"];
    assert_eq!(effective(&scopes, "share"), Some(false));

    let receipt = explain(&scopes, "share");
    assert_eq!(receipt["scope"], "team", "the narrower scope must win");
    assert_eq!(receipt["decision"], "deny");
    assert_eq!(receipt["effective"], false);
    assert_eq!(receipt["reason"], "narrower-deny");

    // Deny is a same-level tie-break, not a way to outrank a narrower allow.
    // Here both declarations are at `org`, so deny wins the tie.
    let tied = ["org:share=allow", "org:share=deny"];
    assert_eq!(effective(&tied, "share"), Some(false));
    assert_eq!(explain(&tied, "share")["reason"], "same-scope-deny-wins");
}

#[test]
fn a_narrower_allow_narrows_a_wider_deny() {
    let scopes = ["org:share=deny", "team:share=allow", "project:share=allow"];
    assert_eq!(effective(&scopes, "share"), Some(true));

    let receipt = explain(&scopes, "share");
    assert_eq!(receipt["scope"], "project");
    assert_eq!(receipt["decision"], "allow");
    assert_eq!(receipt["effective"], true);
    assert_eq!(receipt["reason"], "narrower-allow");
}

#[test]
fn the_explanation_names_the_winning_scope_and_accounts_for_every_input() {
    let scopes = [
        "org:share=allow",
        "team:share=allow",
        "project:share=deny",
        "team:other=deny",
        "region:share=deny",
        "project:share=maybe",
    ];

    let receipt = explain(&scopes, "share");
    assert_eq!(receipt["key"], "share");
    assert_eq!(receipt["scope"], "project");
    assert_eq!(receipt["decision"], "deny");
    assert_eq!(receipt["effective"], false);
    assert!(
        receipt.to_string().contains("project"),
        "the receipt itself must name the winning scope"
    );

    let considered = receipt["considered"].as_array().expect("considered array");
    assert_eq!(
        considered.len(),
        3,
        "only share declarations were considered"
    );
    assert_eq!(considered[2]["scope"], "project");

    let ignored = receipt["ignored"].as_array().expect("ignored array");
    assert_eq!(
        ignored.len(),
        3,
        "every non-applicable input is accounted for"
    );
    assert_eq!(ignored[0]["reason"], "other-key");
    assert_eq!(ignored[1]["reason"], "unrecognised-scope");
    assert_eq!(ignored[2]["reason"], "unrecognised-decision");

    // A different key resolves from its own declaration only.
    let other = explain(&scopes, "other");
    assert_eq!(other["scope"], "team");
    assert_eq!(effective(&scopes, "unset"), None);
    assert_eq!(explain(&scopes, "unset")["reason"], "no-declaration");
    assert_eq!(explain(&scopes, "unset")["effective"], Value::Null);
}
