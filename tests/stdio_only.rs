//! MC-06 receipt tests for the stdio-only refusal core.
//!
//! The module is pulled in by path so this suite compiles with plain
//! `rustc --test` as well as under `cargo test`, before any CLI wiring
//! lands. Every test reads the receipt returned by `run`/`decide`, because
//! the receipt is the contract a caller actually sees.

#[path = "../src/stdio_only.rs"]
mod stdio_only;

use std::collections::BTreeMap;

use stdio_only::{HTTP_REASON, SCHEMA, Value, decide, run};

fn args(transport: &str, trust_flag: bool) -> Value {
    let mut fields = BTreeMap::new();
    fields.insert("transport".to_string(), Value::Str(transport.to_string()));
    fields.insert("trust_flag".to_string(), Value::Bool(trust_flag));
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

/// Whether a boolean `true` appears anywhere except the `admitted`
/// verdict itself, which is legitimately `true` for an admitted `stdio`
/// call and is not a trust grant.
fn leaks_true(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::Str(_) => false,
        Value::Obj(fields) => fields
            .iter()
            .filter(|(key, _)| key.as_str() != "admitted")
            .any(|(_, field)| leaks_true(field)),
    }
}

/// The `stdio` transport is admitted, and the receipt still grants no trust.
#[test]
fn stdio_is_admitted_with_trust_false() {
    let receipt = decide("stdio", false);
    assert_eq!(text(&receipt, "schema"), SCHEMA);
    assert_eq!(text(&receipt, "transport"), "stdio");
    assert_eq!(text(&receipt, "outcome"), "admitted");
    assert!(boolean(&receipt, "admitted"));
    assert!(!boolean(&receipt, "trust"));
    assert_eq!(text(&receipt, "reason"), "stdio: admitted");

    let via_run = run(&args("stdio", false)).expect("stdio call has a receipt");
    assert_eq!(via_run, receipt);
}

/// The `http` transport is refused with the named reason, and any other
/// transport is refused by a reason that names it.
#[test]
fn http_is_refused_with_named_reason() {
    let receipt = run(&args("http", false)).expect("refused call has a receipt");
    assert_eq!(text(&receipt, "schema"), SCHEMA);
    assert_eq!(text(&receipt, "outcome"), "refused");
    assert!(!boolean(&receipt, "admitted"));
    assert!(!boolean(&receipt, "trust"));
    assert_eq!(text(&receipt, "reason"), HTTP_REASON);
    assert_eq!(HTTP_REASON, "http-not-supported");

    let other = decide("websocket", false);
    assert_eq!(text(&other, "outcome"), "refused");
    assert!(!boolean(&other, "admitted"));
    let reason = text(&other, "reason");
    assert!(
        reason.contains("websocket"),
        "reason must name the refused transport: {reason}"
    );
}

/// A caller-supplied trust flag of `true` never reaches the output: every
/// receipt keeps `trust: false` and carries no `true` besides the
/// `admitted` verdict, on the admitted path and on the refused path alike.
#[test]
fn trust_flag_true_cannot_leak_into_output() {
    for transport in ["stdio", "http", "websocket"] {
        let direct = decide(transport, true);
        assert!(!boolean(&direct, "trust"), "{transport}: trust stays false");
        assert!(
            !leaks_true(&direct),
            "{transport}: no true besides the admitted verdict may appear in the receipt"
        );

        let via_run = run(&args(transport, true)).expect("call has a receipt");
        assert!(
            !boolean(&via_run, "trust"),
            "{transport}: trust stays false"
        );
        assert!(
            !leaks_true(&via_run),
            "{transport}: no true besides the admitted verdict may appear in the receipt"
        );
        assert_eq!(via_run, direct, "{transport}: run and decide agree");
    }

    // The `trust` spelling of the flag is held to the same rule.
    let mut fields = BTreeMap::new();
    fields.insert("transport".to_string(), Value::Str("stdio".to_string()));
    fields.insert("trust".to_string(), Value::Bool(true));
    let aliased = run(&Value::Obj(fields)).expect("call has a receipt");
    assert!(!boolean(&aliased, "trust"));
    assert!(!leaks_true(&aliased));
}
