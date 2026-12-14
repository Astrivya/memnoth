//! HA-28 — receipt tests for the streaming-resilience retry core.
//!
//! Three guarantees: a failure before the first delta retries while the
//! budget lasts (and surfaces at the cap); an authentication failure
//! never retries; and a failure after the first delta never retries —
//! the stop-ship rule — surfacing the original error with no duplicate
//! stream.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file
//! is modified.

// The test exercises the decision and the receipt; the wire helpers are
// compiled here too, so allow dead code for the parts this file does not call.
#![allow(dead_code)]

#[path = "../src/streaming_retry.rs"]
mod streaming_retry;

use streaming_retry::{Attempt, Decision, Value, decide, run};

/// One reported attempt in the wire shape [`run`] reads.
fn input(attempt: &str, retries_used: u64, error: &str) -> Value {
    Value::obj([
        ("attempt", Value::Str(attempt.to_string())),
        ("retries_used", Value::Num(retries_used)),
        ("error", Value::Str(error.to_string())),
    ])
}

/// The `decision` of a receipt.
fn decision(receipt: &Value) -> &str {
    receipt["decision"]
        .as_str()
        .expect("receipt carries a decision")
}

#[test]
fn pre_delta_error_retries_under_cap_and_surfaces_at_cap() {
    // Before the first delta nothing has reached the user, so a restart
    // cannot duplicate anything: retried while budget remains.
    assert_eq!(decide(&Attempt::PreDeltaError, 0), Decision::Retry);
    assert_eq!(decide(&Attempt::PreDeltaError, 2), Decision::Retry);
    assert_eq!(decide(&Attempt::ConnectError, 0), Decision::Retry);
    // At the cap the same failures surface instead.
    assert_eq!(decide(&Attempt::PreDeltaError, 3), Decision::Surface);
    assert_eq!(decide(&Attempt::ConnectError, 3), Decision::Surface);

    let receipt = run(&input("pre_delta_error", 1, "reset before any delta"))
        .expect("a pre-delta attempt classifies");
    assert_eq!(
        receipt["schema"],
        Value::Str("mn-streaming-retry/1".to_string())
    );
    assert_eq!(
        receipt["attempt"],
        Value::Str("pre_delta_error".to_string())
    );
    assert_eq!(decision(&receipt), "retry");
    assert_eq!(receipt["retryable"], Value::Bool(true));
    assert_eq!(receipt["retries_used"], Value::Num(1));
    assert_eq!(receipt["max_retries"], Value::Num(3));
    assert_eq!(receipt["retries_remaining"], Value::Num(2));
    assert_eq!(receipt["first_delta_emitted"], Value::Bool(false));
    assert_eq!(
        receipt["error"],
        Value::Str("reset before any delta".to_string())
    );
    assert_eq!(receipt["duplicate_stream"], Value::Bool(false));

    // Spent budget: the receipt surfaces, with nothing remaining.
    let receipt = run(&input("pre_delta_error", 3, "reset before any delta"))
        .expect("a capped attempt still classifies");
    assert_eq!(decision(&receipt), "surface");
    assert_eq!(receipt["retryable"], Value::Bool(false));
    assert_eq!(receipt["retries_remaining"], Value::Num(0));

    // A completed stream is surfaced, never retried, and carries no error.
    assert_eq!(decide(&Attempt::Success, 0), Decision::Surface);
    let receipt = run(&Value::obj([
        ("attempt", Value::Str("success".to_string())),
        ("retries_used", Value::Num(0)),
    ]))
    .expect("a successful attempt classifies");
    assert_eq!(decision(&receipt), "surface");
    assert_eq!(receipt["retryable"], Value::Bool(false));
    assert_eq!(receipt["error"], Value::Null);
}

#[test]
fn auth_error_never_retries() {
    // Repeating the same credentials cannot fix them, so an auth failure
    // surfaces at every retry count — including a full, unused budget.
    for retries_used in [0, 1, 2, 3, u32::MAX] {
        assert_eq!(
            decide(&Attempt::AuthError, retries_used),
            Decision::Surface,
            "auth must surface with retries_used={retries_used}"
        );
    }

    let receipt =
        run(&input("auth_error", 0, "token rejected")).expect("an auth attempt classifies");
    assert_eq!(
        receipt["schema"],
        Value::Str("mn-streaming-retry/1".to_string())
    );
    assert_eq!(receipt["attempt"], Value::Str("auth_error".to_string()));
    assert_eq!(decision(&receipt), "surface");
    assert_eq!(receipt["retryable"], Value::Bool(false));
    assert_eq!(receipt["retries_used"], Value::Num(0));
    assert_eq!(receipt["first_delta_emitted"], Value::Bool(false));
    assert_eq!(receipt["error"], Value::Str("token rejected".to_string()));
    assert_eq!(receipt["duplicate_stream"], Value::Bool(false));
}

#[test]
fn post_delta_error_never_retries_stop_ship() {
    // Stop-ship: once a delta has been emitted, restarting would put a
    // second stream on top of the one already seen. The original error
    // surfaces unchanged at every retry count, budget or not.
    for retries_used in [0, 1, 2, 3, u32::MAX] {
        assert_eq!(
            decide(&Attempt::PostDeltaError, retries_used),
            Decision::Surface,
            "post-delta must surface with retries_used={retries_used}"
        );
    }

    let original = "stream reset after delta";
    let receipt =
        run(&input("post_delta_error", 0, original)).expect("a post-delta attempt classifies");
    assert_eq!(
        receipt["schema"],
        Value::Str("mn-streaming-retry/1".to_string())
    );
    assert_eq!(
        receipt["attempt"],
        Value::Str("post_delta_error".to_string())
    );
    assert_eq!(decision(&receipt), "surface");
    assert_eq!(receipt["retryable"], Value::Bool(false));
    assert_eq!(receipt["first_delta_emitted"], Value::Bool(true));
    // The original error, verbatim — not a retry, not a replacement.
    assert_eq!(receipt["error"], Value::Str(original.to_string()));
    // No duplicate stream is started.
    assert_eq!(receipt["duplicate_stream"], Value::Bool(false));
}
