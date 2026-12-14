//! Receipt tests for the P0-09 honest team-routing checker.
//!
//! The module is included by path so this suite compiles and runs
//! standalone before the library wiring lands. The checker grades keys
//! only: an org-keyed key must report G8 as not achievable, never a
//! fake pass, and only a key embedding a specific team id may claim
//! isolation — for that team alone.

#[path = "../src/team_routing_check.rs"]
mod team_routing_check;

use serde_json::{Value, json};
use team_routing_check::{SCHEMA, check, run};

fn teams() -> Vec<String> {
    vec!["platform".to_string(), "billing".to_string()]
}

/// `org:<slug>+team` carries no team id, so G8 team-vs-team isolation is
/// honestly not achievable and no team is claimed isolated.
#[test]
fn org_keyed_key_honestly_reports_g8_not_achievable() {
    let value = check("org:acme+team", &teams());
    assert_eq!(value["schema"], json!(SCHEMA));
    assert_eq!(value["tenant_key"], json!("org:acme+team"));
    assert_eq!(value["g8_achievable"], json!(false));
    assert_eq!(value["reason"], json!("org-keyed-routing-no-team-id"));
    assert_eq!(value["org_keyed"], json!(true));
    assert_eq!(value["embedded_team_id"], Value::Null);
    assert_eq!(value["team_id"], Value::Null);
    assert_eq!(value["isolated_teams"], json!([]));
    assert_eq!(value["non_isolated_teams"], json!(["platform", "billing"]));
    assert!(
        value["detail"]
            .as_str()
            .expect("detail is a string")
            .contains("org:acme+team"),
        "the detail must name the org-keyed tenant key: {value}"
    );

    let via_run = run(&json!({
        "tenant_key": "org:acme+team",
        "teams": ["platform", "billing"],
    }))
    .expect("an org-keyed key must produce a receipt, not an error");
    assert_eq!(via_run["g8_achievable"], json!(false));
    assert_eq!(via_run["reason"], json!("org-keyed-routing-no-team-id"));
    assert_eq!(via_run["isolated_teams"], json!([]));
}

/// A key embedding a specific team id makes G8 achievable for that team
/// only; the other listed team is explicitly not isolated by the key.
#[test]
fn team_embedded_key_is_achievable_for_that_team_only() {
    let value = check("org:acme+team:platform", &teams());
    assert_eq!(value["schema"], json!(SCHEMA));
    assert_eq!(value["tenant_key"], json!("org:acme+team:platform"));
    assert_eq!(value["g8_achievable"], json!(true));
    assert_eq!(value["reason"], json!("team-id-embedded"));
    assert_eq!(value["org_keyed"], json!(false));
    assert_eq!(value["embedded_team_id"], json!("platform"));
    assert_eq!(value["team_id"], json!("platform"));
    assert_eq!(value["isolated_teams"], json!(["platform"]));
    assert_eq!(value["non_isolated_teams"], json!(["billing"]));

    let via_run = run(&json!({
        "tenant_key": "org:acme+team:platform",
        "teams": ["platform", "billing"],
    }))
    .expect("a team-embedded key must produce a receipt");
    assert_eq!(via_run["g8_achievable"], json!(true));
    assert_eq!(via_run["isolated_teams"], json!(["platform"]));
    assert_eq!(via_run["non_isolated_teams"], json!(["billing"]));
}

/// An empty key routes nowhere: `check` returns an honest false receipt
/// and `run` refuses the input outright.
#[test]
fn empty_key_is_refused() {
    let value = check("", &teams());
    assert_eq!(value["schema"], json!(SCHEMA));
    assert_eq!(value["tenant_key"], json!(""));
    assert_eq!(value["g8_achievable"], json!(false));
    assert_eq!(value["reason"], json!("empty-tenant-key"));
    assert_eq!(value["embedded_team_id"], Value::Null);
    assert_eq!(value["isolated_teams"], json!([]));
    assert_eq!(value["non_isolated_teams"], json!(["platform", "billing"]));

    let err = run(&json!({
        "tenant_key": "",
        "teams": ["platform", "billing"],
    }))
    .expect_err("an empty tenant key must be refused by run");
    assert!(
        err.to_string().contains("tenant_key"),
        "the refusal must name the field: {err}"
    );

    let err = run(&json!({ "teams": ["platform"] }))
        .expect_err("a missing tenant key must be refused by run");
    assert!(err.to_string().contains("tenant_key"));
}
