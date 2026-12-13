//! F39 — receipt tests for per-repo world models.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test tests/world_models.rs` as well as under `cargo test`; no
//! existing crate file is modified by this suite. Every test reads the receipt
//! returned by `run`, because the receipt is the contract a caller sees.

#[allow(dead_code)]
#[path = "../src/world_models.rs"]
mod world_models;

use world_models::{Value, backtest, field, run};

fn field_num(receipt: &Value, key: &str) -> u64 {
    match field(receipt, key) {
        Some(Value::Num(number)) => *number,
        other => panic!("receipt field {key} is not a number: {other:?}"),
    }
}

fn field_bool(receipt: &Value, key: &str) -> bool {
    match field(receipt, key) {
        Some(Value::Bool(value)) => *value,
        other => panic!("receipt field {key} is not a boolean: {other:?}"),
    }
}

fn field_str<'a>(receipt: &'a Value, key: &str) -> &'a str {
    match field(receipt, key) {
        Some(Value::Str(value)) => value,
        other => panic!("receipt field {key} is not a string: {other:?}"),
    }
}

fn args(rows: &[(u64, u64)], baseline: u64) -> Value {
    let observed = rows
        .iter()
        .map(|(origin, outcome)| Value::Arr(vec![Value::Num(*origin), Value::Num(*outcome)]))
        .collect();
    Value::Obj(vec![
        ("baseline".to_owned(), Value::Num(baseline)),
        ("observed".to_owned(), Value::Arr(observed)),
    ])
}

/// A rising history beats a fixed base rate, and the receipt says so with the
/// two error totals it compared.
#[test]
fn beats_baseline_is_reported_when_model_error_is_lower() {
    let rows = [(1, 10), (2, 20), (3, 30), (4, 40), (5, 50)];
    let receipt = run(&args(&rows, 10)).expect("a backtest must produce a receipt");

    assert_eq!(field_str(&receipt, "kind"), "world_models");
    assert_eq!(field_bool(&receipt, "beats_baseline"), true);
    let model_error = field_num(&receipt, "model_error_milli");
    let baseline_error = field_num(&receipt, "baseline_error_milli");
    assert!(
        model_error < baseline_error,
        "a win must be backed by a strictly lower error: {model_error} vs {baseline_error}"
    );
    assert_eq!(model_error, 17_500);
    assert_eq!(baseline_error, 25_000);

    // The direct pure call agrees with the CLI-shaped entry point.
    let direct = backtest(&rows, 10);
    assert_eq!(field_bool(&direct, "beats_baseline"), true);
}

/// No history is not a win: the denominator is zero, both errors are zero and
/// the receipt names the honest status instead of fabricating a score.
#[test]
fn no_data_is_honest() {
    let receipt = run(&args(&[], 10)).expect("an empty history still produces a receipt");
    assert_eq!(field_num(&receipt, "observed_n"), 0);
    assert_eq!(field_num(&receipt, "denominator"), 0);
    assert_eq!(field_bool(&receipt, "beats_baseline"), false);
    assert_eq!(field_str(&receipt, "status"), "no_data");
    assert_eq!(field_num(&receipt, "model_error_milli"), 0);
    assert_eq!(field_num(&receipt, "baseline_error_milli"), 0);

    // One row has no prior history either, so it scores no origin.
    let one = run(&args(&[(1, 7)], 10)).expect("one row still produces a receipt");
    assert_eq!(field_num(&one, "denominator"), 0);
    assert_eq!(field_bool(&one, "beats_baseline"), false);

    let direct = backtest(&[], 10);
    assert_eq!(field_num(&direct, "denominator"), 0);
    assert_eq!(field_bool(&direct, "beats_baseline"), false);
}

/// The denominator is present and accounts for every supplied row: one leading
/// row is skipped, the rest are scored, and only scored rows get a detail row.
#[test]
fn denominator_is_present_and_accounts_for_every_row() {
    let rows = [(1, 3), (2, 5), (3, 8), (4, 13)];
    let receipt = run(&args(&rows, 4)).expect("a backtest must produce a receipt");

    assert!(
        field(&receipt, "denominator").is_some(),
        "receipt has no denominator"
    );
    let observed = field_num(&receipt, "observed_n");
    let denominator = field_num(&receipt, "denominator");
    let skipped = field_num(&receipt, "skipped");
    assert_eq!(observed, 4);
    assert_eq!(denominator, 3);
    assert_eq!(skipped, 1);
    assert_eq!(
        denominator + skipped,
        observed,
        "honest accounting: scored plus skipped must equal supplied rows"
    );

    let detail = match field(&receipt, "rows") {
        Some(Value::Arr(rows)) => rows,
        other => panic!("receipt field rows is not an array: {other:?}"),
    };
    assert_eq!(detail.len(), denominator as usize);
}
