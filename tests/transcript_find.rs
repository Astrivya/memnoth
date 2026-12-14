//! Focused receipt tests for the transcript find core (HA-13).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `transcript_find` is exported from the library, this
//! file can switch to `use memnoth::transcript_find::…` without changing a
//! test body. Every test reads the receipt returned by `run`, because the
//! receipt is the contract a caller actually sees.

#[path = "../src/transcript_find.rs"]
mod transcript_find;

use serde_json::{Value, json};
use transcript_find::{SCHEMA, find, new_below, next_match, run};

fn lines() -> Vec<String> {
    [
        "opening line",
        "an alpha hit",
        "nothing here",
        "Alpha is capitalised",
        "another alpha hit",
    ]
    .iter()
    .map(|line| (*line).to_owned())
    .collect()
}

fn args(needle: &str) -> Value {
    json!({
        "lines": [
            "opening line",
            "an alpha hit",
            "nothing here",
            "Alpha is capitalised",
            "another alpha hit",
        ],
        "needle": needle,
    })
}

/// Every matching line is reported by index, case-sensitively, and an
/// empty needle matches nothing.
#[test]
fn finds_all_matches_with_indexes() {
    let lines = lines();
    assert_eq!(find(&lines, "alpha"), vec![1, 4]);
    assert_eq!(find(&lines, "Alpha"), vec![3]);
    assert!(find(&lines, "").is_empty());
    assert!(find(&lines, "missing").is_empty());

    let receipt = run(&args("alpha")).expect("a search must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["matches"], json!([1, 4]));
    assert_eq!(receipt["count"], json!(2));
    assert_eq!(receipt["next"], json!(1));
    assert_eq!(receipt["total"], json!(5));
}

/// Stepping past the last match wraps back to the first; no matches
/// means there is no next match at all.
#[test]
fn next_wraps_to_first_match() {
    let matches = [1, 4];
    assert_eq!(next_match(&matches, None), Some(1));
    assert_eq!(next_match(&matches, Some(1)), Some(4));
    assert_eq!(next_match(&matches, Some(4)), Some(1));
    assert_eq!(next_match(&matches, Some(99)), Some(1));
    assert_eq!(next_match(&[], None), None);
    assert_eq!(next_match(&[], Some(1)), None);

    let mut input = args("alpha");
    input["after"] = json!(4);
    let receipt = run(&input).expect("a wrapped search must produce a receipt");
    assert_eq!(receipt["matches"], json!([1, 4]));
    assert_eq!(receipt["next"], json!(1));
}

/// The new-below indicator is true only while the seen count is behind
/// the total; a search that never heard of unseen lines claims none.
#[test]
fn new_below_is_honest() {
    assert!(new_below(5, 3));
    assert!(new_below(5, 0));
    assert!(!new_below(5, 5));
    assert!(!new_below(5, 9));
    assert!(!new_below(0, 0));

    let mut input = args("alpha");
    input["seen"] = json!(3);
    let receipt = run(&input).expect("a search must produce a receipt");
    assert_eq!(receipt["seen"], json!(3));
    assert_eq!(receipt["unseen"], json!(2));
    assert_eq!(receipt["new_below"], json!(true));

    let receipt = run(&args("alpha")).expect("a search must produce a receipt");
    assert_eq!(receipt["seen"], json!(5));
    assert_eq!(receipt["unseen"], json!(0));
    assert_eq!(receipt["new_below"], json!(false));
}
