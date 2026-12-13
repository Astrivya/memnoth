//! F40 — receipt tests for speculative branch tournaments.
//!
//! Compiled with plain `rustc --test` as well as under `cargo test`: the module
//! is pulled in by path, so no change to `src/lib.rs` is needed to run these.
//! Each test inspects the receipt returned by `run` or `tournament`, because the
//! receipt is the contract a caller actually sees.

#[path = "../src/branch_tournaments.rs"]
mod branch_tournaments;

use std::collections::BTreeMap;

use branch_tournaments::{DENOMINATOR_REASON, SCHEMA, Value, run, tournament};

/// Scorecards: best 50/10, mid 9/6, slow 90/90, and one with no denominator.
fn branches() -> Vec<(String, u64, u64)> {
    vec![
        ("slow".to_string(), 90, 90),
        ("best".to_string(), 50, 10),
        ("mid".to_string(), 9, 6),
        ("zero".to_string(), 10, 0),
    ]
}

fn triple(name: &str, quality: u64, tokens: u64) -> Value {
    Value::Arr(vec![
        Value::Str(name.to_string()),
        Value::Num(quality),
        Value::Num(tokens),
    ])
}

fn input() -> Value {
    Value::Obj(BTreeMap::from([(
        "branches".to_string(),
        Value::Arr(vec![
            triple("slow", 90, 90),
            triple("best", 50, 10),
            triple("mid", 9, 6),
            triple("zero", 10, 0),
        ]),
    )]))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing `{key}`"))
}

/// The branch with the highest quality-per-token is elected, and neither a
/// reordered input nor an equal ratio can change that decision silently.
#[test]
fn receipt_best_branch_selected() {
    let direct = tournament(&branches());
    let receipt = run(&input()).expect("valid scorecards produce a receipt");
    assert_eq!(direct, receipt, "run and tournament agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "winner").as_str(), Some("best"));
    assert_eq!(
        field(&receipt, "ranking"),
        &Value::Arr(vec![
            Value::Str("best".to_string()),
            Value::Str("mid".to_string()),
            Value::Str("slow".to_string()),
        ])
    );
    assert_eq!(field(&receipt, "offered"), &Value::Num(4));
    assert_eq!(field(&receipt, "ranked"), &Value::Num(3));
    assert_eq!(field(&receipt, "refused"), &Value::Num(1));
    assert_eq!(field(&receipt, "reconciles"), &Value::Bool(true));
    assert_eq!(field(&receipt, "tie"), &Value::Bool(false));

    let rows = field(&receipt, "branches")
        .as_array()
        .expect("branches is an array");
    assert_eq!(rows[0].get("name").and_then(Value::as_str), Some("best"));
    assert_eq!(rows[0].get("won"), Some(&Value::Bool(true)));
    assert_eq!(rows[1].get("won"), Some(&Value::Bool(false)));

    // Declaration order cannot change the election or any other receipt field.
    let reordered = Value::Obj(BTreeMap::from([(
        "branches".to_string(),
        Value::Arr(vec![
            triple("zero", 10, 0),
            triple("mid", 9, 6),
            triple("best", 50, 10),
            triple("slow", 90, 90),
        ]),
    )]));
    assert_eq!(run(&reordered).expect("reordered receipt"), receipt);

    // An exact tie is flagged, and the smaller name breaks it deterministically.
    let tied = tournament(&[("zeta".to_string(), 10, 5), ("alpha".to_string(), 20, 10)]);
    assert_eq!(field(&tied, "winner").as_str(), Some("alpha"));
    assert_eq!(field(&tied, "tie"), &Value::Bool(true));
}

/// Quality-per-token is computed as an exact fraction reduced to lowest terms,
/// while the measured quality and token count stay verbatim in the receipt.
#[test]
fn receipt_quality_per_token_computed() {
    let receipt = run(&input()).expect("valid scorecards produce a receipt");
    let rows = field(&receipt, "branches")
        .as_array()
        .expect("branches is an array");

    let best_ratio = rows[0]
        .get("quality_per_token")
        .expect("best has a computed ratio");
    assert_eq!(best_ratio.get("numerator"), Some(&Value::Num(5)));
    assert_eq!(best_ratio.get("denominator"), Some(&Value::Num(1)));

    let mid_ratio = rows[1]
        .get("quality_per_token")
        .expect("mid has a computed ratio");
    assert_eq!(mid_ratio.get("numerator"), Some(&Value::Num(3)));
    assert_eq!(mid_ratio.get("denominator"), Some(&Value::Num(2)));

    let slow_ratio = rows[2]
        .get("quality_per_token")
        .expect("slow has a computed ratio");
    assert_eq!(slow_ratio.get("numerator"), Some(&Value::Num(1)));
    assert_eq!(slow_ratio.get("denominator"), Some(&Value::Num(1)));

    // The inputs are reported unchanged, and ranks follow the ratio order.
    assert_eq!(rows[1].get("quality"), Some(&Value::Num(9)));
    assert_eq!(rows[1].get("tokens"), Some(&Value::Num(6)));
    assert_eq!(rows[0].get("rank"), Some(&Value::Num(1)));
    assert_eq!(rows[1].get("rank"), Some(&Value::Num(2)));
    assert_eq!(rows[2].get("rank"), Some(&Value::Num(3)));
    assert_eq!(rows[0].get("reason"), Some(&Value::Null));
}

/// A missing denominator is refused with a named reason; a zero denominator
/// never yields a ratio, a rank, or a win.
#[test]
fn receipt_denominator_required() {
    let receipt = run(&input()).expect("valid scorecards produce a receipt");
    let rows = field(&receipt, "branches")
        .as_array()
        .expect("branches is an array");
    let refused = rows
        .iter()
        .find(|row| row.get("name").and_then(Value::as_str) == Some("zero"))
        .expect("the zero-token branch is reported");

    assert_eq!(refused.get("tokens"), Some(&Value::Num(0)));
    assert_eq!(refused.get("quality_per_token"), Some(&Value::Null));
    assert_eq!(refused.get("rank"), Some(&Value::Null));
    assert_eq!(refused.get("won"), Some(&Value::Bool(false)));
    let reason = refused
        .get("reason")
        .and_then(Value::as_str)
        .expect("a refusal names its reason");
    assert!(reason.contains("denominator required"), "{reason}");
    assert_eq!(reason, DENOMINATOR_REASON);
    assert_eq!(
        field(&receipt, "winner").as_str(),
        Some("best"),
        "a refused branch never wins"
    );

    // A field that was never supplied is an input error, never a filled-in zero.
    let missing = Value::Obj(BTreeMap::from([(
        "branches".to_string(),
        Value::Arr(vec![Value::Obj(BTreeMap::from([
            ("name".to_string(), Value::Str("no-denominator".to_string())),
            ("quality".to_string(), Value::Num(7)),
        ]))]),
    )]));
    let error = run(&missing).expect_err("a missing denominator is refused");
    assert!(
        error.to_string().contains("denominator required"),
        "{error}"
    );

    // When nobody has an honest denominator, there is no winner at all.
    let all_refused = tournament(&[("only".to_string(), 5, 0)]);
    assert_eq!(field(&all_refused, "winner"), &Value::Null);
    assert_eq!(field(&all_refused, "ranked"), &Value::Num(0));
}
