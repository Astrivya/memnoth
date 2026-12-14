//! MC-17 receipt tests for the mcps permissions drill-down core.
//!
//! The module is included by source path, so these tests grade the same
//! code the CLI will dispatch to once `src/permissions_drill.rs` is
//! declared in `lib.rs`. Each test reads the receipt `drill`/`run` emit:
//! a floor of `deny` locks an `allow` decision, a mutating tool allowed
//! from the floor is flagged as a `floor_breach` by name, and a read tool
//! allowed by both sides is clean.

#[path = "../src/permissions_drill.rs"]
mod permissions_drill;

use permissions_drill::{SCHEMA, ToolPerm, drill, run};
use serde_json::json;

fn perm(tool: &str, decision: &str, floor: &str) -> ToolPerm {
    ToolPerm {
        tool: tool.to_string(),
        decision: decision.to_string(),
        floor: floor.to_string(),
    }
}

/// A floor of `deny` locks the tool even when its decision is `allow`:
/// the stricter answer wins, in both directions.
#[test]
fn floor_deny_locks_allow_decision() {
    let receipt = drill(&[perm("mem_search", "allow", "deny")]);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["total"], json!(1));
    let row = &receipt["rows"][0];
    assert_eq!(row["tool"], json!("mem_search"));
    assert_eq!(row["decision"], json!("allow"));
    assert_eq!(row["floor"], json!("deny"));
    assert_eq!(
        row["effective"],
        json!("deny"),
        "floor deny must lock allow"
    );
    assert_eq!(row["effective_decision"], json!("deny"));
    assert_eq!(row["floor_locked"], json!(true));
    assert_eq!(row["locked"], json!(true));
    assert_eq!(row["mutating"], json!(false));
    assert_eq!(row["floor_breach"], json!(false));
    assert_eq!(receipt["locked_count"], json!(1));
    assert_eq!(receipt["breach_count"], json!(0));
    assert_eq!(receipt["floor_breach"], json!([]));

    // The lock is not one-sided in effect: a deny decision is just as
    // final against an allow floor.
    let denied = drill(&[perm("mem_search", "deny", "allow")]);
    assert_eq!(denied["rows"][0]["effective"], json!("deny"));

    // The same lock arrives through the JSON entry point unchanged.
    let via_run = run(&json!({
        "tools": [
            { "tool": "mem_search", "decision": "allow", "floor": "deny" },
        ],
    }))
    .expect("drill receipt");
    assert_eq!(via_run, receipt);
}

/// A mutating tool whose effective `allow` comes from a floor of `allow`
/// is reachable via auto-approve: it is flagged as a `floor_breach` by
/// name, at the row and at the top level, and the receipt is not ok.
#[test]
fn mutating_allow_flagged_floor_breach() {
    let receipt = drill(&[perm("mem_add_fact", "allow", "allow")]);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["status"], json!("floor_breach"));
    assert_eq!(receipt["breach_count"], json!(1));
    assert_eq!(receipt["floor_breach_count"], json!(1));
    assert_eq!(receipt["floor_breach"], json!(["mem_add_fact"]));
    assert_eq!(receipt["floor_breaches"], json!(["mem_add_fact"]));
    assert_eq!(receipt["flagged"], json!(["mem_add_fact"]));

    let row = &receipt["rows"][0];
    assert_eq!(row["tool"], json!("mem_add_fact"));
    assert_eq!(row["decision"], json!("allow"));
    assert_eq!(row["floor"], json!("allow"));
    assert_eq!(row["effective"], json!("allow"));
    assert_eq!(row["mutating"], json!(true));
    assert_eq!(row["is_mutating"], json!(true));
    assert_eq!(row["floor_breach"], json!(true));
    assert_eq!(row["breach"], json!(true));
    assert_eq!(row["flagged"], json!(true));

    // Every write verb breaches the same way; a read verb never does.
    for tool in [
        "mem_add_fact",
        "mem_forget",
        "mem_ingest",
        "mem_supersede",
        "mem_delete",
    ] {
        let receipt = drill(&[perm(tool, "allow", "allow")]);
        assert_eq!(receipt["floor_breach"], json!([tool]), "{tool}");
        assert_eq!(receipt["rows"][0]["mutating"], json!(true), "{tool}");
    }

    // The same breach arrives through the JSON entry point unchanged.
    let via_run = run(&json!({
        "tools": [
            { "tool": "mem_add_fact", "decision": "allow", "floor": "allow" },
        ],
    }))
    .expect("drill receipt");
    assert_eq!(via_run, receipt);
}

/// A read tool allowed by both decision and floor is clean: effective
/// `allow`, no breach named anywhere, and an ok receipt.
#[test]
fn read_tool_allow_clean() {
    let receipt = drill(&[perm("mem_search", "allow", "allow")]);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["ok"], json!(true));
    assert_eq!(receipt["status"], json!("ok"));
    assert_eq!(receipt["total"], json!(1));
    assert_eq!(receipt["breach_count"], json!(0));
    assert_eq!(receipt["floor_breach_count"], json!(0));
    assert_eq!(receipt["floor_breach"], json!([]));
    assert_eq!(receipt["floor_breaches"], json!([]));
    assert_eq!(receipt["flagged"], json!([]));
    assert_eq!(receipt["locked_count"], json!(0));

    let row = &receipt["rows"][0];
    assert_eq!(row["tool"], json!("mem_search"));
    assert_eq!(row["name"], json!("mem_search"));
    assert_eq!(row["decision"], json!("allow"));
    assert_eq!(row["floor"], json!("allow"));
    assert_eq!(row["effective"], json!("allow"));
    assert_eq!(row["mutating"], json!(false));
    assert_eq!(row["is_mutating"], json!(false));
    assert_eq!(row["floor_breach"], json!(false));
    assert_eq!(row["flagged"], json!(false));

    // The same clean receipt arrives through the JSON entry point, and
    // the `tools` alias carries the same rows.
    let via_run = run(&json!({
        "tools": [
            { "tool": "mem_search", "decision": "allow", "floor": "allow" },
        ],
    }))
    .expect("drill receipt");
    assert_eq!(via_run, receipt);
    assert_eq!(via_run["tools"], via_run["rows"]);
}
