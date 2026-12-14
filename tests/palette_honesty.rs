//! Wave-6 F123 — receipt tests for the palette-honesty core.
//!
//! Compiles with a plain `rustc --test` as well as under `cargo test`; the
//! module is included by path so no existing crate file is modified. Each
//! test exercises the `run` receipt API.

#[allow(dead_code)]
#[path = "../src/palette_honesty.rs"]
mod palette_honesty;

use palette_honesty::{Value, run};

fn input(offered: &[&str], runnable: &[&str]) -> Value {
    let names = |list: &[&str]| {
        Value::Arr(
            list.iter()
                .map(|name| Value::Str((*name).to_owned()))
                .collect(),
        )
    };
    Value::Obj(vec![
        ("offered".to_owned(), names(offered)),
        ("runnable".to_owned(), names(runnable)),
    ])
}

/// Pass: every offered command is runnable, so the receipt reports a full
/// match with an empty unrunnable list.
#[test]
fn every_offered_command_runs() {
    let receipt = run(&input(
        &["alpha", "beta", "alpha"],
        &["alpha", "beta", "gamma"],
    ))
    .expect("all offered commands run");
    let json = receipt.to_json_string();
    assert!(
        json.contains("\"offered\":2"),
        "duplicates count once: {json}"
    );
    assert!(
        json.contains("\"matched\":2"),
        "both offered names matched: {json}"
    );
    assert!(
        json.contains("\"unrunnable\":[]"),
        "no refused names: {json}"
    );
    assert!(json.contains("\"empty\":false"));
}

/// Named refusal: an offered name with no runnable counterpart is an error
/// that names the name, so an advertised-but-broken command cannot pass.
#[test]
fn unrunable_offer_refused_by_name() {
    let error = run(&input(&["alpha", "ghost"], &["alpha"]))
        .expect_err("an offered command that does not run must be refused");
    assert!(
        error.contains("ghost"),
        "the refusal must name the unrunable command, got: {error}"
    );
    assert!(
        error.contains("does not run"),
        "the refusal must state the invariant, got: {error}"
    );
}

/// Honest empty: no commands offered means an explicit empty receipt, not a
/// fabricated match count.
#[test]
fn empty_offer_receipt_is_honest() {
    let receipt = run(&input(&[], &["alpha"])).expect("an empty offer must produce a receipt");
    let json = receipt.to_json_string();
    for field in [
        "\"offered\":0",
        "\"matched\":0",
        "\"unrunnable\":[]",
        "\"empty\":true",
    ] {
        assert!(
            json.contains(field),
            "empty receipt must report {field}: {json}"
        );
    }
    let reason = receipt.get("reason").and_then(Value::as_str).unwrap_or("");
    assert!(reason.contains("nothing to verify"));
}
