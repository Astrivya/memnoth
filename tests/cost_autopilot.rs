//! F126 receipt tests: autopilot savings are measured on pilot tasks, signed,
//! and labelled derived with the pilot count as the denominator.
//!
//! The three receipts pin the honest readings: a saving that adds up from the
//! measured charges, a negative saving reported with its sign, and an empty
//! pilot that claims nothing over a zero denominator.

use memnoth::cost_autopilot::{Task, report, run};
use serde_json::json;

fn pilot() -> Vec<Task> {
    vec![
        Task::new("summarize", 10_000, 4_000),
        Task::new("rewrite", 5_000, 5_000),
        Task::new("search", 2_000, 500),
    ]
}

#[test]
fn savings_measured_signed_on_pilot_tasks() {
    let tasks = pilot();
    let receipt = report(&tasks);

    assert_eq!(receipt["schema"], "mn-cost-autopilot/1");
    assert_eq!(receipt["label"], "derived");
    assert_eq!(receipt["basis"], "derived");
    assert_eq!(receipt["denominator"], 3);
    assert_eq!(receipt["task_count"], 3);
    assert_eq!(receipt["empty"], false);
    assert_eq!(receipt["baseline_micros"], 17_000);
    assert_eq!(receipt["autopilot_micros"], 9_500);
    // 10_000 - 4_000, plus 5_000 - 5_000, plus 2_000 - 500.
    assert_eq!(receipt["savings_micros"], 7_500);
    assert_eq!(receipt["measured_savings_micros"], 7_500);

    let rows = receipt["tasks"].as_array().expect("per-task rows");
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["task"], "summarize");
    assert_eq!(rows[0]["savings_micros"], 6_000);
    assert_eq!(rows[1]["savings_micros"], 0);
    assert_eq!(rows[2]["savings_micros"], 1_500);

    let via_run = run(&json!({
        "tasks": [
            {"task": "summarize", "baseline_micros": 10_000, "autopilot_micros": 4_000},
            {"task": "rewrite", "baseline_micros": 5_000, "autopilot_micros": 5_000},
            {"task": "search", "baseline_micros": 2_000, "autopilot_micros": 500},
        ]
    }))
    .expect("pilot parses");
    assert_eq!(via_run["savings_micros"], 7_500);
    assert_eq!(via_run["denominator"], 3);
    assert_eq!(via_run["label"], "derived");
}

#[test]
fn negative_savings_reported_honestly_signed() {
    let tasks = vec![
        Task::new("deep-research", 1_000, 2_500),
        Task::new("summarize", 4_000, 4_000),
    ];
    let receipt = report(&tasks);

    assert_eq!(receipt["label"], "derived");
    assert_eq!(receipt["denominator"], 2);
    assert_eq!(receipt["baseline_micros"], 5_000);
    assert_eq!(receipt["autopilot_micros"], 6_500);
    // The pilot overran by 1_500 micros; the receipt says so, signed.
    assert_eq!(receipt["savings_micros"], -1_500);
    assert_eq!(receipt["measured_savings_micros"], -1_500);
    assert!(
        receipt["savings_micros"].as_i64().expect("signed saving") < 0,
        "a losing pilot reports a negative saving, not a folded-positive one"
    );

    let rows = receipt["tasks"].as_array().expect("per-task rows");
    assert_eq!(rows[0]["savings_micros"], -1_500);
    assert_eq!(rows[1]["savings_micros"], 0);

    let via_run = run(&json!({
        "tasks": [
            {"task": "deep-research", "baseline_micros": 1_000, "autopilot_micros": 2_500},
            {"task": "summarize", "baseline_micros": 4_000, "autopilot_micros": 4_000},
        ]
    }))
    .expect("pilot parses");
    assert_eq!(via_run["savings_micros"], -1_500);
}

#[test]
fn empty_pilot_is_honest_zero_with_zero_denominator() {
    let receipt = report(&[]);

    assert_eq!(receipt["label"], "derived");
    assert_eq!(receipt["basis"], "derived");
    assert_eq!(receipt["denominator"], 0);
    assert_eq!(receipt["task_count"], 0);
    assert_eq!(receipt["empty"], true);
    assert_eq!(receipt["baseline_micros"], 0);
    assert_eq!(receipt["autopilot_micros"], 0);
    assert_eq!(receipt["savings_micros"], 0);
    assert_eq!(receipt["measured_savings_micros"], 0);
    assert_eq!(receipt["tasks"], json!([]));

    let via_run = run(&json!({"tasks": []})).expect("empty pilot parses");
    assert_eq!(via_run["savings_micros"], 0);
    assert_eq!(via_run["denominator"], 0);
    assert_eq!(via_run["empty"], true);
    assert_eq!(via_run["label"], "derived");
}
