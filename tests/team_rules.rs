//! F141 — receipt checks for the team rules gate.
//!
//! Pure, in-process checks: no network, no model, no filesystem. The module is
//! included by path so this test needs no `lib.rs` wiring; the exact one-line
//! wiring diff is reported separately for the parent session.

#[path = "../src/team_rules.rs"]
mod team_rules;

use serde_json::json;
use team_rules::{Effect, decide, run};

#[test]
fn receipt_deny_wins_over_allow_and_ask_in_any_order() {
    let receipt = run(&json!({
        "rules": [
            {"name": "allow-everything", "effect": "allow"},
            {"name": "ask-for-review", "effect": "ask"},
            {"name": "deny-prod-writes", "effect": "deny"}
        ]
    }))
    .expect("deny receipt");

    assert_eq!(receipt["schema"], "mn-team-rules/1");
    assert_eq!(receipt["effect"], "deny");
    assert_eq!(receipt["rule"], "deny-prod-writes");
    assert_eq!(receipt["considered"].as_array().map(Vec::len), Some(3));

    // Declaration order cannot let a weaker effect win, even when deny is
    // declared first and the allow would otherwise be the last word.
    let (name, effect) = decide(&[
        ("deny-prod-writes", Effect::Deny),
        ("allow-everything", Effect::Allow),
    ]);
    assert_eq!((name, effect), ("deny-prod-writes", Effect::Deny));
}

#[test]
fn receipt_ask_wins_over_allow() {
    let (name, effect) = decide(&[("allow-all", Effect::Allow), ("ask-human", Effect::Ask)]);
    assert_eq!((name, effect), ("ask-human", Effect::Ask));

    let receipt = run(&json!([["allow-all", "allow"], ["ask-human", "ask"]])).expect("ask receipt");
    assert_eq!(receipt["effect"], "ask");
    assert_eq!(receipt["rule"], "ask-human");

    // No source contributed: fail closed to a human question, never an allow.
    assert_eq!(decide(&[]), (team_rules::DEFAULT_RULE, Effect::Ask));
}

#[test]
fn receipt_explanation_names_the_deciding_rule() {
    let receipt = run(&json!({
        "rules": [
            {"name": "skills-allow", "effect": "allow"},
            {"name": "memory-deny", "effect": "deny"}
        ]
    }))
    .expect("explaining receipt");

    let explanation = receipt["explanation"]
        .as_str()
        .expect("explanation is a string");
    assert!(
        explanation.contains("memory-deny"),
        "the receipt must name the deciding rule: {explanation}"
    );
    assert!(
        explanation.contains("deny"),
        "the receipt must name the winning effect: {explanation}"
    );
    assert_eq!(receipt["rule"], "memory-deny");
}
