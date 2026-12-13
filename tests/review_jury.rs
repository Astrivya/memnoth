//! F37 receipts: votes are counted, dissent is kept with its rationale, and a
//! baseline is only beaten by a strict improvement.
//!
//! The module is pulled in by path, so these tests compile with plain
//! `rustc --test tests/review_jury.rs` as well as under `cargo test`.

#[path = "../src/review_jury.rs"]
mod review_jury;

use review_jury::{beats_baseline, from_json, render_receipt, run, run_json, vote, Value, SCHEMA};

fn field<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt has no '{key}': {}", receipt.to_json()))
}

fn num(receipt: &Value, key: &str) -> u64 {
    field(receipt, key)
        .as_u64()
        .unwrap_or_else(|| panic!("'{key}' is not a number: {}", receipt.to_json()))
}

fn text<'a>(receipt: &'a Value, key: &str) -> &'a str {
    field(receipt, key)
        .as_str()
        .unwrap_or_else(|| panic!("'{key}' is not a string: {}", receipt.to_json()))
}

fn flag(receipt: &Value, key: &str) -> bool {
    field(receipt, key)
        .as_bool()
        .unwrap_or_else(|| panic!("'{key}' is not a boolean: {}", receipt.to_json()))
}

fn array<'a>(receipt: &'a Value, key: &str) -> &'a [Value] {
    field(receipt, key)
        .as_array()
        .unwrap_or_else(|| panic!("'{key}' is not an array: {}", receipt.to_json()))
}

fn jury() -> Vec<(String, bool, String)> {
    vec![
        (
            "reviewer-1".to_string(),
            true,
            "small, reviewable diff".to_string(),
        ),
        (
            "reviewer-2".to_string(),
            true,
            "tests cover the new path".to_string(),
        ),
        (
            "reviewer-3".to_string(),
            false,
            "no baseline number in the receipt".to_string(),
        ),
    ]
}

#[test]
fn votes_are_counted_and_only_a_majority_wins() {
    let receipt = vote(&jury());

    assert_eq!(text(&receipt, "schema"), SCHEMA);
    assert_eq!(num(&receipt, "jurors"), 3);
    assert_eq!(num(&receipt, "approve"), 2);
    assert_eq!(num(&receipt, "reject"), 1);
    assert_eq!(text(&receipt, "verdict"), "approve");
    assert!(flag(&receipt, "has_majority"));
    assert!(!flag(&receipt, "unanimous"));
    assert_eq!(num(&receipt, "dissent_count"), 1);
    assert_eq!(text(&receipt, "note"), "majority approved");
    let line = render_receipt(&receipt);
    assert!(line.contains("2 approve / 1 reject"), "{line}");
    assert!(line.contains(SCHEMA), "{line}");

    // A tie is a hung jury, not a made-up winner; an empty jury has no
    // evidence for any verdict.
    let tied = vote(&[
        ("a".to_string(), true, "yes".to_string()),
        ("b".to_string(), true, "yes".to_string()),
        ("c".to_string(), false, "no".to_string()),
        ("d".to_string(), false, "no".to_string()),
    ]);
    assert_eq!(text(&tied, "verdict"), "tie");
    assert!(!flag(&tied, "has_majority"));
    assert_eq!(num(&tied, "approve"), 2);
    assert_eq!(num(&tied, "reject"), 2);

    let empty = vote(&[]);
    assert_eq!(num(&empty, "jurors"), 0);
    assert_eq!(text(&empty, "verdict"), "tie");
    assert!(!flag(&empty, "has_majority"));
    assert_eq!(num(&empty, "dissent_count"), 0);
    assert!(text(&empty, "note").contains("no jurors"));

    let unanimous = vote(&[
        ("a".to_string(), true, "yes".to_string()),
        ("b".to_string(), true, "yes".to_string()),
    ]);
    assert!(flag(&unanimous, "unanimous"));
    assert_eq!(num(&unanimous, "dissent_count"), 0);
}

#[test]
fn dissent_is_recorded_with_the_juror_and_their_rationale() {
    let receipt = run_json(
        r#"{
            "jurors": [
                ["reviewer-1", true, "small, reviewable diff"],
                {"juror": "reviewer-2", "approve": true, "rationale": "tests cover the new path"},
                ["reviewer-3", false, "restore path untested"]
            ]
        }"#,
    )
    .expect("vote receipt");

    assert_eq!(num(&receipt, "approve"), 2);
    assert_eq!(num(&receipt, "reject"), 1);
    let dissent = array(&receipt, "dissent");
    assert_eq!(dissent.len(), 1);
    assert_eq!(text(&dissent[0], "juror"), "reviewer-3");
    assert_eq!(text(&dissent[0], "vote"), "reject");
    assert_eq!(text(&dissent[0], "rationale"), "restore path untested");

    // The majority's reasons are not dissent: the receipt records the
    // objection, not a summary that quietly drops it.
    let wire = Value::Arr(dissent.to_vec()).to_json();
    assert!(!wire.contains("small, reviewable diff"), "{wire}");
    assert!(!wire.contains("tests cover the new path"), "{wire}");

    // A hung jury keeps both sides' rationales: no vote is silently discarded.
    let tied = vote(&[
        ("a".to_string(), true, "approve rationale".to_string()),
        ("b".to_string(), false, "reject rationale".to_string()),
    ]);
    assert_eq!(num(&tied, "dissent_count"), 2);
    let kept = Value::Arr(array(&tied, "dissent").to_vec()).to_json();
    assert!(kept.contains("approve rationale") && kept.contains("reject rationale"));
}

#[test]
fn baseline_is_honest_about_ties_and_regressions() {
    assert!(beats_baseline(11, 10), "a strict improvement wins");
    assert!(!beats_baseline(10, 10), "a tie is not a win");
    assert!(!beats_baseline(9, 10), "a regression is not a win");
    assert!(!beats_baseline(0, 0), "two zeros are not a win");

    let with = |score: u64, baseline: u64| {
        run(&from_json(&format!(
            r#"{{"jurors":[],"score":{score},"baseline":{baseline}}}"#
        ))
        .expect("arguments parse"))
        .expect("baseline receipt")
    };

    let tie = with(10, 10);
    assert!(flag(&tie, "baseline_evaluated"));
    assert_eq!(num(&tie, "score"), 10);
    assert_eq!(num(&tie, "baseline"), 10);
    assert!(!flag(&tie, "beats_baseline"), "unchanged is not beaten");

    let regression = with(9, 10);
    assert!(!flag(&regression, "beats_baseline"));

    let improvement = with(11, 10);
    assert!(flag(&improvement, "beats_baseline"));

    let args = from_json(r#"{"jurors":[]}"#).expect("arguments parse");
    let unevaluated = run(&args).expect("receipt without a baseline");
    assert!(!flag(&unevaluated, "baseline_evaluated"));
    assert!(!flag(&unevaluated, "beats_baseline"));
    assert_eq!(field(&unevaluated, "score"), &Value::Null);

    // Half a comparison is an error, not a default baseline of zero.
    assert!(run(&from_json(r#"{"baseline":10}"#).expect("arguments parse")).is_err());
    assert!(run(&from_json(r#"{"score":"10","baseline":10}"#).expect("arguments parse")).is_err());
}
