//! Receipt tests for F12 change simulation.
//!
//! Three checks: an added declaration is detected, a removed declaration is
//! detected, and a simulated change has parity with the diff that produced
//! it. Every test inspects the receipt itself — the witness, the counts and
//! the content hash — so a silent misclassification fails the test.
//!
//! The source is pulled in by path so this test file also compiles with plain
//! `rustc --test`, without the rest of the crate.

#[path = "../src/change_simulation.rs"]
mod change_simulation;

use change_simulation::{Value, run, simulate, verify};

fn lines(items: &[&str]) -> Vec<String> {
    items.iter().map(|text| text.to_string()).collect()
}

fn rows<'a>(receipt: &'a Value, key: &str) -> &'a [Value] {
    receipt
        .get(key)
        .and_then(Value::as_arr)
        .unwrap_or_else(|| panic!("missing '{key}' array in receipt"))
}

fn count(receipt: &Value, key: &str) -> u64 {
    receipt
        .get("counts")
        .and_then(|counts| counts.get(key))
        .and_then(Value::as_num)
        .unwrap_or_else(|| panic!("missing '{key}' count in receipt"))
}

fn identity(row: &Value) -> &str {
    row.get("identity")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("row has no identity"))
}

/// The before/after text carried by a row's witness. A missing side is null.
fn witness_text<'a>(row: &'a Value, side: &str) -> Option<&'a str> {
    let witness = row.get("witness").expect("row has no witness");
    match witness.get(side) {
        Some(Value::Str(text)) => Some(text),
        Some(Value::Null) | None => None,
        other => panic!("unexpected witness.{side}: {other:?}"),
    }
}

#[test]
fn added_declaration_is_reported_with_a_witness() {
    let before = lines(&["fn alpha(i32) -> i32 {", "fn beta() {}"]);
    let after = lines(&["fn alpha(i32) -> i32 {", "fn beta() {}", "fn gamma() {}"]);

    let receipt = simulate(&before, &after);

    let added = rows(&receipt, "added");
    assert_eq!(added.len(), 1);
    assert_eq!(identity(&added[0]), "gamma");
    assert_eq!(witness_text(&added[0], "before"), None);
    assert_eq!(witness_text(&added[0], "after"), Some("fn gamma() {}"));
    assert_eq!(added[0].get("kind").and_then(Value::as_str), Some("added"));

    assert!(rows(&receipt, "removed").is_empty());
    assert!(rows(&receipt, "changed").is_empty());
    assert!(rows(&receipt, "skipped").is_empty());

    assert_eq!(count(&receipt, "added"), 1);
    assert_eq!(count(&receipt, "removed"), 0);
    assert_eq!(count(&receipt, "changed"), 0);
    assert_eq!(count(&receipt, "unchanged"), 2);
    assert_eq!(count(&receipt, "offered"), 3);
    assert_eq!(count(&receipt, "skipped"), 0);
    assert_eq!(count(&receipt, "total"), 3);
    assert!(verify(&receipt));
}

#[test]
fn removed_declaration_is_reported_with_a_witness() {
    let before = lines(&["fn alpha(i32) -> i32 {", "fn beta() {}"]);
    let after = lines(&["fn alpha(i32) -> i32 {"]);

    let receipt = simulate(&before, &after);

    let removed = rows(&receipt, "removed");
    assert_eq!(removed.len(), 1);
    assert_eq!(identity(&removed[0]), "beta");
    assert_eq!(witness_text(&removed[0], "before"), Some("fn beta() {}"));
    assert_eq!(witness_text(&removed[0], "after"), None);
    assert_eq!(
        removed[0].get("kind").and_then(Value::as_str),
        Some("removed")
    );

    assert!(rows(&receipt, "added").is_empty());
    assert!(rows(&receipt, "changed").is_empty());
    assert!(rows(&receipt, "skipped").is_empty());

    assert_eq!(count(&receipt, "added"), 0);
    assert_eq!(count(&receipt, "removed"), 1);
    assert_eq!(count(&receipt, "changed"), 0);
    assert_eq!(count(&receipt, "unchanged"), 1);
    assert_eq!(count(&receipt, "offered"), 2);
    assert_eq!(count(&receipt, "skipped"), 0);
    assert_eq!(count(&receipt, "total"), 2);
    assert!(verify(&receipt));
}

#[test]
fn simulation_has_parity_with_the_applied_diff() {
    let before = lines(&["fn alpha(i32) -> i32 {", "fn beta() { let x = 1; }"]);

    // Apply one textual diff to the snapshot: the alpha declaration's type
    // changes, the identity does not.
    let diff_old = "fn alpha(i32) -> i32 {";
    let diff_new = "fn alpha(i64) -> i32 {";
    let after: Vec<String> = before
        .iter()
        .map(|line| {
            if line == diff_old {
                diff_new.to_string()
            } else {
                line.clone()
            }
        })
        .collect();

    let receipt = simulate(&before, &after);

    let changed = rows(&receipt, "changed");
    assert_eq!(changed.len(), 1);
    assert_eq!(identity(&changed[0]), "alpha");
    assert_eq!(witness_text(&changed[0], "before"), Some(diff_old));
    assert_eq!(witness_text(&changed[0], "after"), Some(diff_new));
    assert_eq!(
        changed[0].get("kind").and_then(Value::as_str),
        Some("changed")
    );
    assert!(rows(&receipt, "added").is_empty());
    assert!(rows(&receipt, "removed").is_empty());

    // Replaying the reported witness over `before` reproduces `after`
    // byte-for-byte: the receipt agrees with the diff that was applied.
    let replay: Vec<String> = before
        .iter()
        .map(|line| {
            if Some(line.as_str()) == witness_text(&changed[0], "before") {
                witness_text(&changed[0], "after").unwrap().to_string()
            } else {
                line.clone()
            }
        })
        .collect();
    assert_eq!(replay, after);

    assert_eq!(count(&receipt, "changed"), 1);
    assert_eq!(count(&receipt, "offered"), 2);
    assert_eq!(count(&receipt, "skipped"), 0);
    assert_eq!(count(&receipt, "total"), 2);
    assert!(verify(&receipt));

    // Determinism: same inputs, same receipt bytes.
    assert_eq!(receipt, simulate(&before, &after));

    // The JSON entry point is the same pure core, not a second implementation.
    let args = Value::Obj(
        [
            (
                "before",
                Value::Arr(before.iter().map(|s| Value::Str(s.clone())).collect()),
            ),
            (
                "after",
                Value::Arr(after.iter().map(|s| Value::Str(s.clone())).collect()),
            ),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect(),
    );
    assert_eq!(run(&args).expect("run the simulation"), receipt);
}
