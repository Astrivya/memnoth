//! Receipt tests for the F154 console correctness pack.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once the module is exported from the library, this file
//! can switch to `use memnoth::console_correctness::…` without changing a
//! test body. Every test reads the receipt returned by `run`, because the
//! receipt is the contract a caller actually sees.

#[path = "../src/console_correctness.rs"]
mod console_correctness;

use console_correctness::{SCHEMA, run, switch_org_decision, visible_transcript};
use serde_json::{Value, json};

fn args(
    route_responds: bool,
    cli_responds: bool,
    role: &str,
    target_private_to_role: bool,
) -> Value {
    json!({
        "route_responds": route_responds,
        "cli_responds": cli_responds,
        "role": role,
        "target_private_to_role": target_private_to_role,
    })
}

/// Both lanes responding keeps switch-org: the decision is `keep`, directly
/// and in the receipt, and the read is recorded in the audit block.
#[test]
fn both_lanes_keep_switch_org() {
    assert_eq!(switch_org_decision(true, true), "keep");

    let receipt = run(&args(true, true, "member", false)).expect("both lanes produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["switch_org"], json!("keep"));
    assert_eq!(receipt["switch_org_kept"], json!(true));
    assert!(
        receipt["switch_org_reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("both")),
        "a kept control still states why it is kept"
    );
    assert_eq!(receipt["audit_read"]["recorded"], json!(true));
    assert_eq!(receipt["audit_read"]["action"], json!("console.read"));
    assert_eq!(receipt["audit_read"]["switch_org"], json!("keep"));
}

/// One lane down hides switch-org with a reason naming that lane; both lanes
/// down names both. The receipt keeps the hidden decision and still records
/// the read.
#[test]
fn one_lane_hides_switch_org_with_reason() {
    let cli_down = switch_org_decision(true, false);
    assert!(
        cli_down.starts_with("hide"),
        "cli down must hide: {cli_down}"
    );
    assert!(
        cli_down.contains("cli"),
        "reason must name the cli lane: {cli_down}"
    );

    let route_down = switch_org_decision(false, true);
    assert!(route_down.starts_with("hide"));
    assert!(
        route_down.contains("route"),
        "reason must name the route lane: {route_down}"
    );

    let both_down = switch_org_decision(false, false);
    assert!(both_down.starts_with("hide"));
    assert!(
        both_down.contains("neither"),
        "both down must say so: {both_down}"
    );

    let receipt =
        run(&args(true, false, "member", false)).expect("a hidden control still gets a receipt");
    assert_eq!(receipt["switch_org_kept"], json!(false));
    assert!(
        receipt["switch_org"]
            .as_str()
            .is_some_and(|decision| decision.starts_with("hide"))
    );
    assert!(
        receipt["switch_org_reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("cli")),
        "receipt reason must name the cli lane"
    );
    assert_eq!(receipt["audit_read"]["recorded"], json!(true));
}

/// A private transcript is hidden from other roles and the denied read is
/// audited: member, admin and guest cannot see it, the owner can, and a
/// non-private transcript stays visible to a named role.
#[test]
fn private_transcript_hidden_from_other_roles() {
    assert!(!visible_transcript("member", true));
    assert!(!visible_transcript("admin", true));
    assert!(!visible_transcript("guest", true));
    assert!(visible_transcript("owner", true));
    assert!(visible_transcript("member", false));

    let receipt = run(&args(true, true, "member", true)).expect("a denied read gets a receipt");
    assert_eq!(receipt["transcript_visible"], json!(false));
    assert_eq!(receipt["audit_read"]["recorded"], json!(true));
    assert_eq!(receipt["audit_read"]["actor_role"], json!("member"));
    assert_eq!(receipt["audit_read"]["transcript_visible"], json!(false));
    assert_eq!(receipt["audit_read"]["decision"], json!("deny"));
}
