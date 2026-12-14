//! MC-02 — receipt tests for the timeout / disabled-tools emission core
//! (`mn-timeout-policy/1`).
//!
//! Three receipts: read-only disables the mutating tools by name, a
//! writable policy approves writes only when the caller said so, and a
//! zero timeout is refused. The module is included by path so this test
//! needs no `lib.rs` wiring and compiles on its own with plain
//! `rustc --test`; the exact one-line wiring diff is reported separately
//! for the parent session. Each test inspects the emitted JSON, never an
//! internal counter.

#[path = "../src/timeout_policy.rs"]
mod timeout_policy;

use timeout_policy as tp;
use timeout_policy::Value;

/// A string list shaped the way `run` reads `mutating`.
fn name_list(names: &[&str]) -> Value {
    Value::Arr(
        names
            .iter()
            .map(|name| Value::Str((*name).to_string()))
            .collect(),
    )
}

fn names(receipt: &Value, field: &str) -> Vec<String> {
    receipt
        .get(field)
        .and_then(Value::as_arr)
        .expect("receipt name array")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

#[test]
fn read_only_disables_mutating_named() {
    let mutating = vec!["mem_add_fact".to_string(), "kg_index".to_string()];

    // The pure emitter names exactly the mutating list when read-only.
    let emitted = tp::policy(tp::DEFAULT_STARTUP_MS, tp::DEFAULT_CALL_MS, true, &mutating);
    assert_eq!(
        emitted.get("startup_timeout_ms").and_then(Value::as_u64),
        Some(30_000)
    );
    assert_eq!(
        emitted.get("call_timeout_ms").and_then(Value::as_u64),
        Some(300_000)
    );
    assert_eq!(
        emitted.get("approval").and_then(Value::as_str),
        Some("read-only")
    );
    assert_eq!(names(&emitted, "disabled_tools"), mutating);

    // Through `run`, omitted timeouts take the 30 s / 300 s defaults and
    // no bearer field is invented.
    let receipt = tp::run(&Value::obj([
        ("read_only", Value::Bool(true)),
        ("mutating", name_list(&["mem_add_fact", "kg_index"])),
    ]))
    .expect("a read-only policy must be accepted");

    assert_eq!(
        receipt.get("schema").and_then(Value::as_str),
        Some("mn-timeout-policy/1")
    );
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        receipt.get("startup_timeout_ms").and_then(Value::as_u64),
        Some(30_000)
    );
    assert_eq!(
        receipt.get("call_timeout_ms").and_then(Value::as_u64),
        Some(300_000)
    );
    assert_eq!(
        receipt.get("approval").and_then(Value::as_str),
        Some("read-only")
    );
    assert_eq!(
        names(&receipt, "disabled_tools"),
        vec!["mem_add_fact".to_string(), "kg_index".to_string()]
    );
    assert!(
        receipt.get("bearer_token_env_var").is_none(),
        "bearer field invented: {}",
        receipt.to_json()
    );

    // A null bearer means the same as an absent one: nothing emitted.
    let receipt = tp::run(&Value::obj([
        ("read_only", Value::Bool(true)),
        ("mutating", name_list(&["mem_add_fact"])),
        ("bearer_token_env_var", Value::Null),
    ]))
    .expect("a null bearer must be accepted as absent");
    assert!(receipt.get("bearer_token_env_var").is_none());
    assert_eq!(
        names(&receipt, "disabled_tools"),
        vec!["mem_add_fact".to_string()]
    );
}

#[test]
fn writable_approves_writes() {
    // A writable policy disables nothing and approves writes — but only
    // because the caller supplied that approval explicitly.
    let receipt = tp::run(&Value::obj([
        ("startup_timeout_ms", Value::Num(30_000)),
        ("call_timeout_ms", Value::Num(300_000)),
        ("read_only", Value::Bool(false)),
        ("approval", Value::Str("writes".to_string())),
        ("mutating", name_list(&["mem_add_fact"])),
        ("bearer_token_env_var", Value::Str("MN_TOKEN".to_string())),
    ]))
    .expect("an explicitly approved writable policy must be accepted");

    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        receipt.get("approval").and_then(Value::as_str),
        Some("writes")
    );
    assert!(
        names(&receipt, "disabled_tools").is_empty(),
        "writable policy disabled tools: {}",
        receipt.to_json()
    );
    assert_eq!(
        receipt.get("bearer_token_env_var").and_then(Value::as_str),
        Some("MN_TOKEN")
    );

    // Without the caller's approval, `run` refuses rather than inventing
    // `writes` on the caller's behalf.
    let refused = tp::run(&Value::obj([
        ("read_only", Value::Bool(false)),
        ("mutating", name_list(&["mem_add_fact"])),
    ]))
    .expect_err("writable without approval must be refused");
    assert!(
        refused.contains("approval"),
        "refusal must name the missing approval: {refused}"
    );

    // A literal bearer token is refused by field name and never echoed.
    let refused = tp::run(&Value::obj([
        ("read_only", Value::Bool(true)),
        (
            "bearer_token_env_var",
            Value::Str("literal-token-value".to_string()),
        ),
    ]))
    .expect_err("a literal bearer token must be refused");
    assert!(
        refused.contains("bearer_token_env_var"),
        "refusal must name the bearer field: {refused}"
    );
    assert!(
        !refused.contains("literal-token-value"),
        "literal token leaked into the error: {refused}"
    );
}

#[test]
fn zero_timeout_refused() {
    let refused = tp::run(&Value::obj([
        ("startup_timeout_ms", Value::Num(0)),
        ("call_timeout_ms", Value::Num(300_000)),
        ("read_only", Value::Bool(true)),
    ]))
    .expect_err("a zero startup timeout must be refused");
    assert!(
        refused.contains("startup_timeout_ms"),
        "refusal must name the startup timeout: {refused}"
    );

    let refused = tp::run(&Value::obj([
        ("startup_timeout_ms", Value::Num(30_000)),
        ("call_timeout_ms", Value::Num(0)),
        ("read_only", Value::Bool(true)),
    ]))
    .expect_err("a zero call timeout must be refused");
    assert!(
        refused.contains("call_timeout_ms"),
        "refusal must name the call timeout: {refused}"
    );
}
