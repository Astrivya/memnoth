#![allow(dead_code)] // Included by #[path] here and (once wired) by the library.

//! F34 — receipt tests for agent performance leagues.
//!
//! Compiled with plain `rustc --test` as well as under `cargo test`: the
//! module is pulled in by path, so no change to `src/lib.rs` is needed to
//! run these. Each test inspects the receipt returned by `run` or `admit`,
//! because the receipt is the contract a caller actually sees.

#[path = "../src/performance_leagues.rs"]
mod performance_leagues;

use std::collections::BTreeMap;

use performance_leagues::{Bundle, KillReason, SCHEMA, Value, admit, run};

const HASH: &str = "9f2c4a71be8d03f5";

fn bundle(entrants: usize, report_hash: &str) -> Bundle {
    Bundle {
        entrants,
        report_hash: report_hash.to_string(),
    }
}

fn input(entrants: u64, report_hash: &str) -> Value {
    Value::Obj(BTreeMap::from([
        ("entrants".to_string(), Value::Num(entrants)),
        (
            "report_hash".to_string(),
            Value::Str(report_hash.to_string()),
        ),
    ]))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing `{key}`"))
}

/// Exactly the minimum number of external entrants, with a report hash
/// bound, is admitted live — through `admit` and through `run` alike.
#[test]
fn receipt_three_entrants_live() {
    let direct = admit(&bundle(3, HASH));
    let receipt = run(&input(3, HASH)).expect("a valid bundle produces a receipt");
    assert_eq!(direct, receipt, "run and admit agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "decision").as_str(), Some("live"));
    assert_eq!(field(&receipt, "admitted"), &Value::Bool(true));
    assert_eq!(field(&receipt, "reason"), &Value::Null);
    assert_eq!(field(&receipt, "entrants"), &Value::Num(3));
    assert_eq!(field(&receipt, "threshold"), &Value::Num(3));
    assert_eq!(field(&receipt, "report_hash").as_str(), Some(HASH));
    let digest = field(&receipt, "receipt_hash")
        .as_str()
        .expect("receipt carries a hash");
    assert_eq!(digest.len(), 16, "the receipt is bound to its transcript");
}

/// Fewer than three external entrants kills the league even with a hash,
/// and the receipt names the reason.
#[test]
fn receipt_fewer_than_three_entrants_killed_with_reason() {
    let receipt = admit(&bundle(2, HASH));

    assert_eq!(field(&receipt, "decision").as_str(), Some("kill"));
    assert_eq!(field(&receipt, "admitted"), &Value::Bool(false));
    assert_eq!(field(&receipt, "entrants"), &Value::Num(2));
    assert_eq!(field(&receipt, "threshold"), &Value::Num(3));
    assert_eq!(field(&receipt, "report_hash").as_str(), Some(HASH));
    let reason = field(&receipt, "reason")
        .as_str()
        .expect("a kill names its reason");
    assert_eq!(reason, KillReason::InsufficientEntrants.as_str());
    assert_eq!(reason, "insufficient_entrants");

    // Zero entrants is the same named kill, never a live empty league.
    let empty = run(&input(0, HASH)).expect("an empty bundle produces a receipt");
    assert_eq!(field(&empty, "decision").as_str(), Some("kill"));
    assert_eq!(
        field(&empty, "reason").as_str(),
        Some(KillReason::InsufficientEntrants.as_str())
    );
}

/// A bundle at the entrant minimum but with no report hash bound is
/// refused, with the missing hash named as the reason.
#[test]
fn receipt_missing_report_hash_refused() {
    let receipt = admit(&bundle(3, ""));

    assert_eq!(field(&receipt, "decision").as_str(), Some("kill"));
    assert_eq!(field(&receipt, "admitted"), &Value::Bool(false));
    assert_eq!(field(&receipt, "entrants"), &Value::Num(3));
    assert_eq!(field(&receipt, "report_hash").as_str(), Some(""));
    let reason = field(&receipt, "reason")
        .as_str()
        .expect("a refusal names its reason");
    assert_eq!(reason, KillReason::MissingReportHash.as_str());
    assert_eq!(reason, "missing_report_hash");

    // A hash field that was never supplied is the same refusal via `run`,
    // and a whitespace-only hash binds nothing either.
    let unbound = Value::Obj(BTreeMap::from([("entrants".to_string(), Value::Num(3))]));
    let receipt = run(&unbound).expect("a hash-less bundle produces a receipt");
    assert_eq!(
        field(&receipt, "reason").as_str(),
        Some(KillReason::MissingReportHash.as_str())
    );
    let blank = admit(&bundle(3, "   "));
    assert_eq!(field(&blank, "decision").as_str(), Some("kill"));
    assert_eq!(
        field(&blank, "reason").as_str(),
        Some(KillReason::MissingReportHash.as_str())
    );
}
