//! HA-56 — receipt tests for the PTY budget-token core.
//!
//! Compiled with plain `rustc --test` as well as under `cargo test`: the
//! module is pulled in by path, so no change to `src/lib.rs` is needed to run
//! these. Each test inspects the receipt returned by `run` and by the direct
//! `await_stable` entry, because the receipt is the contract a caller sees.

#[allow(dead_code)]
#[path = "../src/pty_budget.rs"]
mod pty_budget;

use std::collections::BTreeMap;

use pty_budget::{SCHEMA, Value, Wait, await_stable, run};

fn waits(entries: &[(&str, u64)]) -> Vec<Wait> {
    entries
        .iter()
        .map(|(needle, ms)| Wait::new(*needle, *ms))
        .collect()
}

fn args(entries: &[(&str, u64)], budget_ms: u64) -> Value {
    Value::Obj(BTreeMap::from([
        ("budget_ms".to_string(), Value::Num(budget_ms)),
        (
            "waits".to_string(),
            Value::Arr(
                entries
                    .iter()
                    .map(|(needle, ms)| {
                        Value::Obj(BTreeMap::from([
                            ("needle".to_string(), Value::Str((*needle).to_string())),
                            ("appeared_after_ms".to_string(), Value::Num(*ms)),
                        ]))
                    })
                    .collect(),
            ),
        ),
    ]))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing `{key}`"))
}

/// Within the cumulative budget passes: every needle appeared, the summed
/// elapsed time fits the one budget token, and the whole wait list is named
/// as found.
#[test]
fn within_budget_passes() {
    let entries = [("ready", 120), ("prompt", 200)];
    let direct = await_stable(&waits(&entries), 500);
    let receipt = run(&args(&entries, 500)).expect("valid waits produce a receipt");
    assert_eq!(direct, receipt, "run and await_stable agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "budget_ms"), &Value::Num(500));
    assert_eq!(field(&receipt, "wait_count"), &Value::Num(2));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(2));
    assert_eq!(field(&receipt, "elapsed_ms"), &Value::Num(320));
    assert_eq!(field(&receipt, "cumulative_ms"), &Value::Num(320));
    assert_eq!(field(&receipt, "total_ms"), &Value::Num(320));
    assert_eq!(field(&receipt, "max_ms"), &Value::Num(200));
    assert_eq!(field(&receipt, "remaining_ms"), &Value::Num(180));
    assert_eq!(field(&receipt, "timeout"), &Value::Null);
    assert_eq!(field(&receipt, "timeout_needle"), &Value::Null);
    assert_eq!(field(&receipt, "timeout_index"), &Value::Null);
    assert_eq!(field(&receipt, "timed_out"), &Value::Bool(false));
    assert_eq!(field(&receipt, "passed"), &Value::Bool(true));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(true));
    assert_eq!(field(&receipt, "status"), &Value::Str("pass".to_string()));
    assert_eq!(
        field(&receipt, "found"),
        &Value::Arr(vec![
            Value::Str("ready".to_string()),
            Value::Str("prompt".to_string()),
        ])
    );
}

/// Over the cumulative budget times out by name: the needle that crossed
/// the token, its index, and elapsed-versus-budget are all in the receipt
/// and in the reason, and only the needles found within budget are found.
#[test]
fn over_budget_times_out_named() {
    let entries = [("ready", 120), ("never-ready", 640), ("later", 50)];
    let direct = await_stable(&waits(&entries), 500);
    let receipt = run(&args(&entries, 500)).expect("a timeout still gets a receipt");
    assert_eq!(direct, receipt, "run and await_stable agree exactly");

    assert_eq!(field(&receipt, "budget_ms"), &Value::Num(500));
    assert_eq!(field(&receipt, "wait_count"), &Value::Num(3));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(3));
    assert_eq!(field(&receipt, "elapsed_ms"), &Value::Num(760));
    assert_eq!(field(&receipt, "cumulative_ms"), &Value::Num(760));
    assert_eq!(field(&receipt, "total_ms"), &Value::Num(810));
    assert_eq!(field(&receipt, "max_ms"), &Value::Num(640));
    assert_eq!(field(&receipt, "remaining_ms"), &Value::Num(0));
    assert_eq!(
        field(&receipt, "timeout"),
        &Value::Str("never-ready".to_string())
    );
    assert_eq!(
        field(&receipt, "timeout_needle"),
        &Value::Str("never-ready".to_string())
    );
    assert_eq!(field(&receipt, "timeout_index"), &Value::Num(1));
    assert_eq!(field(&receipt, "timed_out"), &Value::Bool(true));
    assert_eq!(field(&receipt, "passed"), &Value::Bool(false));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(true));
    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("timeout".to_string())
    );
    assert_eq!(
        field(&receipt, "found"),
        &Value::Arr(vec![Value::Str("ready".to_string())])
    );
    let reason = field(&receipt, "reason")
        .as_str()
        .expect("a timeout names its reason");
    assert!(reason.contains("timeout"), "reason says timeout: {reason}");
    assert!(
        reason.contains("never-ready"),
        "reason names the crossing needle: {reason}"
    );
    assert!(
        reason.contains("index 1"),
        "reason names the crossing index: {reason}"
    );
    assert!(
        reason.contains("760"),
        "reason names elapsed vs budget (elapsed): {reason}"
    );
    assert!(
        reason.contains("500"),
        "reason names elapsed vs budget (budget): {reason}"
    );
}

/// Silent evidence never passes: no waits means nothing appeared, so the
/// receipt is unverified over a zero denominator, and the reason says so.
#[test]
fn empty_is_unverified_never_passes() {
    let direct = await_stable(&[], 500);
    let receipt = run(&args(&[], 500)).expect("empty evidence still gets a receipt");
    assert_eq!(direct, receipt, "run and await_stable agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "budget_ms"), &Value::Num(500));
    assert_eq!(field(&receipt, "wait_count"), &Value::Num(0));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(0));
    assert_eq!(field(&receipt, "elapsed_ms"), &Value::Num(0));
    assert_eq!(field(&receipt, "total_ms"), &Value::Num(0));
    assert_eq!(field(&receipt, "max_ms"), &Value::Null);
    assert_eq!(field(&receipt, "timeout"), &Value::Null);
    assert_eq!(field(&receipt, "timeout_index"), &Value::Null);
    assert_eq!(field(&receipt, "timed_out"), &Value::Bool(false));
    assert_eq!(field(&receipt, "passed"), &Value::Bool(false));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(false));
    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("unverified".to_string())
    );
    assert_eq!(field(&receipt, "waits"), &Value::Arr(Vec::new()));
    assert_eq!(field(&receipt, "found"), &Value::Arr(Vec::new()));
    let reason = field(&receipt, "reason")
        .as_str()
        .expect("an unverified receipt names its reason");
    assert!(
        reason.contains("unverified"),
        "reason says unverified: {reason}"
    );
    assert!(
        reason.contains("silent"),
        "reason names the silence: {reason}"
    );
}
