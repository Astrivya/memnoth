//! F25 receipt tests for the standalone MCP firewall (T1–T12).
//!
//! The module is pulled in by path so this suite compiles with plain
//! `rustc --test` as well as under `cargo test`, before any CLI wiring lands.
//! Every test reads the receipt returned by `run`, because the receipt is the
//! contract a caller actually sees; `admit` is checked alongside it so the
//! boolean and documented verdicts cannot drift.

#[path = "../src/mcp_firewall.rs"]
mod mcp_firewall;

use std::collections::BTreeMap;

use mcp_firewall::{SCHEMA, Value, admit, run};

/// Build one `tools/call` argument object. `pivot` records that the session
/// already consumed a private source (T6).
fn args(tool: &str, class: &str, policy: &[(&str, bool)], pivot: bool) -> Value {
    let mut fields = BTreeMap::new();
    fields.insert("tool".to_string(), Value::Str(tool.to_string()));
    fields.insert("class".to_string(), Value::Str(class.to_string()));
    fields.insert(
        "policy".to_string(),
        Value::Arr(
            policy
                .iter()
                .map(|(key, allowed)| {
                    Value::Arr(vec![Value::Str((*key).to_string()), Value::Bool(*allowed)])
                })
                .collect(),
        ),
    );
    fields.insert("pivot".to_string(), Value::Bool(pivot));
    Value::Obj(fields)
}

fn text(value: &Value, key: &str) -> String {
    let Value::Obj(fields) = value else {
        panic!("receipt must be an object");
    };
    match fields.get(key) {
        Some(Value::Str(text)) => text.clone(),
        other => panic!("expected string '{key}', got {other:?}"),
    }
}

fn boolean(value: &Value, key: &str) -> bool {
    let Value::Obj(fields) = value else {
        panic!("receipt must be an object");
    };
    match fields.get(key) {
        Some(Value::Bool(value)) => *value,
        other => panic!("expected boolean '{key}', got {other:?}"),
    }
}

/// An explicitly granted, ordinary read tool is admitted.
#[test]
fn allowed_tool_is_admitted() {
    let policy = [("tool:get_issue", true)];
    assert!(admit("get_issue", "read", &policy));

    let receipt =
        run(&args("get_issue", "read", &policy, false)).expect("admitted call has receipt");
    assert_eq!(text(&receipt, "schema"), SCHEMA);
    assert_eq!(text(&receipt, "outcome"), "admitted");
    assert!(boolean(&receipt, "admitted"));
    assert!(!boolean(&receipt, "pivot_blocked"));
    assert_eq!(text(&receipt, "reason"), "firewall: admitted");
}

/// A class the policy denies is refused, and the receipt says which class.
#[test]
fn denied_class_is_refused() {
    let policy = [("class:destructive", false)];
    assert!(!admit("mem_forget", "destructive", &policy));

    let receipt =
        run(&args("mem_forget", "destructive", &policy, false)).expect("refused call has receipt");
    assert_eq!(text(&receipt, "schema"), SCHEMA);
    assert_eq!(text(&receipt, "outcome"), "refused");
    assert!(!boolean(&receipt, "admitted"));
    let reason = text(&receipt, "reason");
    assert!(
        reason.contains("class_denied"),
        "reason must name the denied class: {reason}"
    );
}

/// A private-to-public pivot is blocked even though the tool itself is granted.
#[test]
fn egress_pivot_is_blocked() {
    let granted = [("tool:create_pull_request", true)];
    assert!(
        admit("create_pull_request", "send", &granted),
        "an explicitly granted sink is admitted without a private source"
    );

    let policy = [("tool:create_pull_request", true), ("pivot", false)];
    assert!(!admit("create_pull_request", "send", &policy));
    let receipt = run(&args("create_pull_request", "send", &policy, false))
        .expect("blocked pivot still has a receipt");
    assert_eq!(text(&receipt, "outcome"), "refused");
    assert!(!boolean(&receipt, "admitted"));
    assert!(boolean(&receipt, "pivot_blocked"));
    assert!(
        text(&receipt, "reason").contains("pivot"),
        "reason must name the pivot denial"
    );

    // The same block when the caller reports the private source directly.
    let carried = run(&args("create_pull_request", "send", &granted, true))
        .expect("carried private source has a receipt");
    assert!(boolean(&carried, "pivot_blocked"));
    assert_eq!(text(&carried, "outcome"), "refused");
}
