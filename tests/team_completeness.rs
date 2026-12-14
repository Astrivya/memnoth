//! F125 receipt tests: trim receipts reconcile per surface against their
//! denominators, a conflict preserves both sides (never last-write-wins),
//! and an empty report is honest instead of claiming completeness.
//!
//! The module is included by path so these tests run without any change to
//! the library's module list. Integrating it into the binary only adds a
//! `pub mod` line in `src/lib.rs`; the tests keep compiling either way.
//! Every test reads the receipt returned by `report`/`conflict`/`run`,
//! because the receipt is the contract a caller actually sees.

#[path = "../src/team_completeness.rs"]
mod team_completeness;

use serde_json::{Value, json};
use team_completeness::{SCHEMA, SurfaceRec, conflict, report, run};

fn rec(surface: &str, shown: usize, trimmed: usize) -> SurfaceRec {
    SurfaceRec {
        surface: surface.to_string(),
        shown,
        trimmed,
    }
}

/// Every surface ships a trim receipt, and the receipts reconcile: per
/// surface `offered == shown + trimmed` under its denominator, and the
/// totals are exactly the sum of the rows.
#[test]
fn trim_receipts_reconcile() {
    let receipt = report(&[
        rec("cli", 7, 3),
        rec("tui", 2, 0),
        rec("docs", 0, 5),
        // A second record for one surface folds into that surface's receipt.
        rec("cli", 1, 1),
    ]);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["complete"], json!(true));
    assert_eq!(receipt["empty"], json!(false));
    assert_eq!(receipt["reconciles"], json!(true));

    let rows = receipt["surfaces"]
        .as_array()
        .expect("per-surface receipts");
    assert_eq!(rows.len(), 3, "one receipt per surface: {rows:?}");
    let expected = [("cli", 8u64, 4u64), ("tui", 2, 0), ("docs", 0, 5)];
    for (row, (surface, shown, trimmed)) in rows.iter().zip(expected) {
        assert_eq!(row["surface"], json!(surface));
        assert_eq!(row["shown"], json!(shown));
        assert_eq!(row["trimmed"], json!(trimmed));
        assert_eq!(
            row["offered"],
            json!(shown + trimmed),
            "denominator partitions for {surface}"
        );
        assert_eq!(row["denominator"], row["offered"]);
        assert_eq!(row["reconciles"], json!(true));
    }

    let shown: u64 = rows.iter().map(|row| row["shown"].as_u64().unwrap()).sum();
    let trimmed: u64 = rows
        .iter()
        .map(|row| row["trimmed"].as_u64().unwrap())
        .sum();
    assert_eq!(receipt["totals"]["surfaces"], json!(3));
    assert_eq!(receipt["totals"]["shown"], json!(shown));
    assert_eq!(receipt["totals"]["trimmed"], json!(trimmed));
    assert_eq!(receipt["totals"]["offered"], json!(shown + trimmed));
    assert_eq!(
        receipt["totals"]["denominator"],
        receipt["totals"]["offered"]
    );
    assert_eq!(receipt["denominator"], receipt["totals"]["denominator"]);

    // The CLI-shaped entry point produces the same reconciled receipt.
    let via_run = run(&json!({
        "surfaces": [
            { "surface": "cli", "shown": 7, "trimmed": 3 },
            { "surface": "tui", "shown": 2, "trimmed": 0 },
            { "surface": "docs", "shown": 0, "trimmed": 5 },
            { "surface": "cli", "shown": 1, "trimmed": 1 },
        ]
    }))
    .expect("surface records reconcile through run");
    assert_eq!(via_run["complete"], json!(true));
    assert_eq!(via_run["totals"], receipt["totals"]);
    assert_eq!(via_run["surfaces"], receipt["surfaces"]);
}

/// A conflict preserves both sides verbatim: no winner, no current value,
/// and reversing the argument order cannot crown the other side — nothing
/// here is decided by timestamp or arrival order.
#[test]
fn conflict_preserves_both_sides() {
    let receipt = conflict("release=1.2", "release=1.3");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["conflict"], json!(true));
    assert_eq!(receipt["distinct"], json!(true));
    assert_eq!(
        receipt["sides"],
        json!(["release=1.2", "release=1.3"]),
        "both sides preserved verbatim"
    );
    assert_eq!(receipt["winner"], Value::Null, "no side wins");
    assert_eq!(receipt["current"], Value::Null, "no silent current value");
    assert_eq!(receipt["resolution"], json!("preserved"));
    assert_eq!(receipt["needs_review"], json!(true));
    assert!(receipt.get("timestamp").is_none());
    assert!(receipt.get("at_ms").is_none());

    let reversed = conflict("release=1.3", "release=1.2");
    assert_eq!(reversed["sides"], json!(["release=1.3", "release=1.2"]));
    assert_eq!(reversed["winner"], Value::Null);
    assert_eq!(reversed["current"], Value::Null);
    let mut forward: Vec<&str> = receipt["sides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|side| side.as_str().unwrap())
        .collect();
    let mut backward: Vec<&str> = reversed["sides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|side| side.as_str().unwrap())
        .collect();
    forward.sort_unstable();
    backward.sort_unstable();
    assert_eq!(forward, backward, "both orders preserve the same two sides");

    let via_run = run(&json!({ "conflict": { "a": "release=1.2", "b": "release=1.3" } }))
        .expect("conflict pair reconciles through run");
    assert_eq!(via_run["sides"], receipt["sides"]);
    assert_eq!(via_run["winner"], Value::Null);
}

/// No surfaces, no claim: the empty report states its zero denominator and
/// `complete: false` instead of presenting silence as a complete pack.
#[test]
fn empty_report_is_honest() {
    let receipt = report(&[]);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["empty"], json!(true));
    assert_eq!(
        receipt["complete"],
        json!(false),
        "completeness is not claimed with no surfaces"
    );
    assert_eq!(receipt["surfaces"], json!([]));
    for key in ["shown", "trimmed", "offered", "denominator"] {
        assert_eq!(receipt[key], json!(0), "top-level {key} is zero");
        assert_eq!(receipt["totals"][key], json!(0), "totals {key} is zero");
    }
    assert_eq!(receipt["totals"]["surfaces"], json!(0));
    let note = receipt["note"].as_str().expect("honest note");
    assert!(note.contains("no surfaces"), "{note}");
    assert!(note.contains("not claimed"), "{note}");

    for args in [json!({ "surfaces": [] }), json!({}), json!([])] {
        let via_run = run(&args).expect("empty input yields the empty report");
        assert_eq!(via_run["empty"], json!(true), "{args}");
        assert_eq!(via_run["complete"], json!(false), "{args}");
        assert_eq!(via_run["denominator"], json!(0), "{args}");
        assert_eq!(via_run["surfaces"], json!([]), "{args}");
    }
}
