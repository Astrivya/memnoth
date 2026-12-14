#![allow(dead_code)] // Included by #[path] here and (once wired) by the library.

//! F51 — receipt tests for the outcome settlement gate.
//!
//! Compiled with plain `rustc --test` as well as under `cargo test`: the
//! module is pulled in by path, so no change to `src/lib.rs` is needed to
//! run these. Each test inspects the receipt returned by `run` or `verdict`,
//! because the receipt is the contract a caller actually sees.

#[path = "../src/outcome_settlements.rs"]
mod outcome_settlements;

use std::collections::BTreeMap;

use outcome_settlements::{KillReason, SCHEMA, Settlement, Value, run, verdict};

const BAR: u64 = 200;

fn row(id: &str, settled: bool, disputed: bool) -> Settlement {
    Settlement {
        id: id.to_string(),
        settled,
        disputed,
    }
}

fn rows() -> Vec<Settlement> {
    vec![
        row("s-0", true, true),
        row("s-1", true, false),
        row("s-2", true, false),
        row("s-3", true, false),
        row("s-4", true, false),
        row("s-5", true, false),
        row("s-6", true, false),
        row("s-7", true, false),
        row("s-8", true, false),
        row("s-9", false, false),
    ]
}

fn input(rows: &[Settlement], bar: u64) -> Value {
    let items: Vec<Value> = rows
        .iter()
        .map(|row| {
            Value::Obj(BTreeMap::from([
                ("id".to_string(), Value::Str(row.id.clone())),
                ("settled".to_string(), Value::Bool(row.settled)),
                ("disputed".to_string(), Value::Bool(row.disputed)),
            ]))
        })
        .collect();
    Value::Obj(BTreeMap::from([
        ("settlements".to_string(), Value::Arr(items)),
        ("dispute_bar_permille".to_string(), Value::Num(bar)),
    ]))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing `{key}`"))
}

/// Voluntary settlements occurred and the dispute rate sits below the bar:
/// the lane is live, through `verdict` and through `run` alike.
#[test]
fn receipt_settled_below_bar_live() {
    let direct = verdict(&rows(), BAR);
    let receipt = run(&input(&rows(), BAR)).expect("valid rows produce a receipt");
    assert_eq!(direct, receipt, "run and verdict agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "decision").as_str(), Some("live"));
    assert_eq!(field(&receipt, "live"), &Value::Bool(true));
    assert_eq!(field(&receipt, "reason"), &Value::Null);
    assert_eq!(field(&receipt, "total"), &Value::Num(10));
    assert_eq!(field(&receipt, "settled"), &Value::Num(9));
    assert_eq!(field(&receipt, "disputed"), &Value::Num(1));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(10));
    assert_eq!(field(&receipt, "dispute_rate_permille"), &Value::Num(100));
    assert_eq!(field(&receipt, "dispute_bar_permille"), &Value::Num(BAR));
    let digest = field(&receipt, "receipt_hash")
        .as_str()
        .expect("receipt carries a hash");
    assert_eq!(digest.len(), 16, "the receipt is bound to its rows");
}

/// Settlements occurred but the dispute rate is above the bar: killed, with
/// the rate and the bar both on the receipt so the refusal is auditable.
#[test]
fn receipt_above_bar_killed_with_reason() {
    let mut contested = rows();
    for row in contested.iter_mut().take(4) {
        row.disputed = true;
    }
    let receipt = verdict(&contested, BAR);

    assert_eq!(field(&receipt, "decision").as_str(), Some("kill"));
    assert_eq!(field(&receipt, "live"), &Value::Bool(false));
    assert_eq!(field(&receipt, "total"), &Value::Num(10));
    assert_eq!(field(&receipt, "settled"), &Value::Num(9));
    assert_eq!(field(&receipt, "disputed"), &Value::Num(4));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(10));
    assert_eq!(field(&receipt, "dispute_rate_permille"), &Value::Num(400));
    assert_eq!(field(&receipt, "dispute_bar_permille"), &Value::Num(BAR));
    let reason = field(&receipt, "reason")
        .as_str()
        .expect("a kill names its reason");
    assert_eq!(reason, KillReason::DisputeRateAboveBar.as_str());
    assert_eq!(reason, "dispute_rate_above_bar");
}

/// Zero settlements is an honest kill, never a zero-dispute success: the
/// denominator is zero, so the rate is null rather than a flattering zero.
#[test]
fn receipt_zero_settlements_honest_kill() {
    let receipt = verdict(&[], BAR);

    assert_eq!(field(&receipt, "decision").as_str(), Some("kill"));
    assert_eq!(field(&receipt, "live"), &Value::Bool(false));
    assert_eq!(field(&receipt, "total"), &Value::Num(0));
    assert_eq!(field(&receipt, "settled"), &Value::Num(0));
    assert_eq!(field(&receipt, "disputed"), &Value::Num(0));
    assert_eq!(field(&receipt, "denominator"), &Value::Num(0));
    assert_eq!(field(&receipt, "dispute_rate_permille"), &Value::Null);
    assert_eq!(field(&receipt, "dispute_bar_permille"), &Value::Num(BAR));
    let reason = field(&receipt, "reason")
        .as_str()
        .expect("a kill names its reason");
    assert_eq!(reason, KillReason::NoVoluntarySettlement.as_str());
    assert_eq!(reason, "no_voluntary_settlement");

    // The same honest kill arrives through `run` with no rows supplied.
    let empty = run(&input(&[], BAR)).expect("an empty slice produces a receipt");
    assert_eq!(field(&empty, "decision").as_str(), Some("kill"));
    assert_eq!(field(&empty, "dispute_rate_permille"), &Value::Null);
    assert_eq!(
        field(&empty, "reason").as_str(),
        Some(KillReason::NoVoluntarySettlement.as_str())
    );
}
