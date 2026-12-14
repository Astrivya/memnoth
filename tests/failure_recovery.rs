//! MC-59 — receipt tests for the sync failure-recovery core.
//!
//! Three guarantees: the first attempt within both limits executes
//! and records its `call_id`; a repeat of a seen `call_id` is
//! `AlreadyApplied` and never re-executes; and an idle timeout
//! surfaces without recording, so the id is not falsely marked
//! applied. A connect timeout is covered alongside the first test:
//! it carries `RetryConnect` and likewise records nothing.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file
//! is modified.

// The test exercises the decision and the receipt; the wire helpers are
// compiled here too, so allow dead code for the parts this file does not call.
#![allow(dead_code)]

#[path = "../src/failure_recovery.rs"]
mod failure_recovery;

use failure_recovery::{Attempt, Value, decide, run};

/// One attempt with both limits at 100 ms.
fn att(call_id: &str, connect_ms: u64, idle_ms: u64) -> Attempt {
    Attempt {
        call_id: call_id.to_string(),
        connect_ms,
        idle_ms,
        connect_limit_ms: 100,
        idle_limit_ms: 100,
    }
}

/// One attempt in the wire shape [`run`] reads.
fn input(call_id: &str, connect_ms: u64, idle_ms: u64, seen: &[&str]) -> Value {
    Value::obj([
        ("call_id", Value::Str(call_id.to_string())),
        ("connect_ms", Value::Num(connect_ms)),
        ("idle_ms", Value::Num(idle_ms)),
        ("connect_limit_ms", Value::Num(100)),
        ("idle_limit_ms", Value::Num(100)),
        (
            "seen",
            Value::Arr(seen.iter().map(|id| Value::Str(id.to_string())).collect()),
        ),
    ])
}

/// The `decision` of a receipt.
fn decision(receipt: &Value) -> &str {
    receipt["decision"]
        .as_str()
        .expect("receipt carries a decision")
}

#[test]
fn first_execute_records_id() {
    // Within both limits and never seen: execute, and record the id
    // before the caller runs the call.
    let mut seen: Vec<String> = Vec::new();
    assert_eq!(
        decide(&mut seen, &att("call-1", 10, 20)),
        Value::Str("Execute".to_string())
    );
    assert_eq!(seen, vec!["call-1".to_string()]);

    // A connect over its limit never established a connection: retry
    // the same call, and record nothing.
    let mut seen: Vec<String> = Vec::new();
    assert_eq!(
        decide(&mut seen, &att("call-1", 150, 20)),
        Value::Str("RetryConnect".to_string())
    );
    assert!(seen.is_empty(), "a connect timeout records nothing");

    let receipt = run(&input("call-1", 10, 20, &[])).expect("a first attempt classifies");
    assert_eq!(
        receipt["schema"],
        Value::Str("mn-failure-recovery/1".to_string())
    );
    assert_eq!(receipt["call_id"], Value::Str("call-1".to_string()));
    assert_eq!(decision(&receipt), "Execute");
    assert_eq!(receipt["executed"], Value::Bool(true));
    assert_eq!(receipt["duplicate"], Value::Bool(false));
    assert_eq!(receipt["retry_connect"], Value::Bool(false));
    assert_eq!(receipt["surface_timeout"], Value::Bool(false));
    assert_eq!(receipt["recorded"], Value::Bool(true));
    assert_eq!(receipt["connect_over_limit"], Value::Bool(false));
    assert_eq!(receipt["idle_over_limit"], Value::Bool(false));
    assert_eq!(
        receipt["seen"],
        Value::Arr(vec![Value::Str("call-1".to_string())])
    );
}

#[test]
fn duplicate_call_id_is_already_applied_without_reexecute() {
    // After one execute, the same call_id is already applied: the
    // repeat must not execute again and must not be recorded twice.
    let mut seen: Vec<String> = Vec::new();
    assert_eq!(
        decide(&mut seen, &att("call-1", 10, 20)),
        Value::Str("Execute".to_string())
    );
    assert_eq!(
        decide(&mut seen, &att("call-1", 10, 20)),
        Value::Str("AlreadyApplied".to_string())
    );
    assert_eq!(seen, vec!["call-1".to_string()], "no second recording");

    // Dedupe is checked first: a duplicate stays AlreadyApplied even
    // when its timings would otherwise surface a timeout.
    assert_eq!(
        decide(&mut seen, &att("call-1", 10, 250)),
        Value::Str("AlreadyApplied".to_string())
    );
    assert_eq!(seen, vec!["call-1".to_string()]);

    let receipt =
        run(&input("call-1", 10, 20, &["call-1"])).expect("a duplicate attempt classifies");
    assert_eq!(decision(&receipt), "AlreadyApplied");
    assert_eq!(receipt["executed"], Value::Bool(false));
    assert_eq!(receipt["duplicate"], Value::Bool(true));
    assert_eq!(receipt["recorded"], Value::Bool(false));
    assert_eq!(
        receipt["seen"],
        Value::Arr(vec![Value::Str("call-1".to_string())])
    );
}

#[test]
fn idle_timeout_surfaces_without_recording() {
    // An idle stall is surfaced, never auto-retried, and not recorded
    // as applied.
    let mut seen: Vec<String> = Vec::new();
    assert_eq!(
        decide(&mut seen, &att("call-1", 10, 250)),
        Value::Str("SurfaceTimeout".to_string())
    );
    assert!(seen.is_empty(), "an idle timeout records nothing");

    let receipt =
        run(&input("call-1", 10, 250, &[])).expect("an idle-timed-out attempt classifies");
    assert_eq!(decision(&receipt), "SurfaceTimeout");
    assert_eq!(receipt["executed"], Value::Bool(false));
    assert_eq!(receipt["surface_timeout"], Value::Bool(true));
    assert_eq!(receipt["retry_connect"], Value::Bool(false));
    assert_eq!(receipt["recorded"], Value::Bool(false));
    assert_eq!(receipt["connect_over_limit"], Value::Bool(false));
    assert_eq!(receipt["idle_over_limit"], Value::Bool(true));
    assert_eq!(receipt["seen"], Value::Arr(Vec::new()));

    // Because nothing was recorded, a later deliberate retry of the
    // same call_id can still execute exactly once.
    assert_eq!(
        decide(&mut seen, &att("call-1", 10, 20)),
        Value::Str("Execute".to_string())
    );
    assert_eq!(seen, vec!["call-1".to_string()]);
}
