//! Wave-6 F118 — receipt tests for the bounded liability core.
//!
//! The module is included by path so this suite compiles with a plain
//! `rustc --test` as well as under `cargo test`; no existing crate file is
//! modified. Every test goes through the `run` receipt API.

#[allow(dead_code)]
#[path = "../src/metering_liability.rs"]
mod metering_liability;

use metering_liability::{Value, run};

fn allocation(ref_id: &str, amount: i64, state: &str) -> Value {
    Value::Obj(vec![
        ("ref_id".to_owned(), Value::Str(ref_id.to_owned())),
        ("amount".to_owned(), Value::Num(amount)),
        ("state".to_owned(), Value::Str(state.to_owned())),
    ])
}

fn input(granted: i64, allocations: Vec<Value>) -> Value {
    Value::Obj(vec![
        ("granted".to_owned(), Value::Num(granted)),
        ("allocations".to_owned(), Value::Arr(allocations)),
    ])
}

/// Pass: a replayed allocation is inert and a void restores the named spend,
/// leaving the liability non-negative and the counts honest.
#[test]
fn replay_inert_and_void_keep_liability_invariant() {
    let receipt = run(&input(
        10,
        vec![
            allocation("call-1", 4, "committed"),
            // Same ref, same amount: a retry, not a second allocation.
            allocation("call-1", 4, "committed"),
            allocation("call-1", 4, "voided"),
        ],
    ))
    .expect("replay and void must produce a receipt");
    let json = receipt.to_json_string();
    assert!(
        json.contains("\"liability\":10"),
        "voiding the only spend must restore the granted liability: {json}"
    );
    assert!(
        json.contains("\"committed\":1") && json.contains("\"voided\":1"),
        "unique committed and voided refs must be counted once: {json}"
    );
    assert!(
        json.contains("\"replayed\":1"),
        "the inert replay must be counted: {json}"
    );
    assert!(json.contains("\"empty\":false"));
}

/// Named refusal: a void with no committed allocation behind it is an error
/// naming the ref, not a silently minted balance.
#[test]
fn unbacked_void_refused_naming_ref() {
    let error = run(&input(10, vec![allocation("ghost-1", 4, "voided")]))
        .expect_err("a void without a committed allocation must be refused");
    assert!(
        error.contains("ghost-1"),
        "the refusal must name the voided ref, got: {error}"
    );
    assert!(
        error.contains("committed"),
        "the refusal must state the missing backing, got: {error}"
    );
}

/// Honest empty: no allocations means liability equals granted, all counters
/// are zero, and the receipt says the fold had nothing to account for.
#[test]
fn empty_allocations_receipt_is_honest() {
    let receipt = run(&input(10, vec![])).expect("an empty fold must produce a receipt");
    let json = receipt.to_json_string();
    for field in [
        "\"liability\":10",
        "\"committed\":0",
        "\"voided\":0",
        "\"replayed\":0",
        "\"empty\":true",
    ] {
        assert!(
            json.contains(field),
            "empty receipt must report {field}: {json}"
        );
    }
    let reason = receipt.get("reason").and_then(Value::as_str).unwrap_or("");
    assert!(reason.contains("no allocations"));
}
