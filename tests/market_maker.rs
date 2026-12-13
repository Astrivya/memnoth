//! F30 — receipt tests for the MCP market maker kill lane.
//!
//! The module is included by path because another change owns the
//! `pub mod market_maker;` line in `src/lib.rs`. The exact one-line wiring diff
//! is reported separately for the parent session. Each test inspects the
//! receipt JSON returned by `receipt`/`run`, so the receipt itself is what is
//! under test.
//!
//! The three cases pin the contract: ten or more external packs are live,
//! fewer than ten are killed, and a kill names its reason.

#[path = "../src/market_maker.rs"]
mod market_maker;

use market_maker as mm;
use serde_json::{Value, json};

fn external_packs(n: usize) -> Vec<(String, u64)> {
    (0..n)
        .map(|i| (format!("external/pack-{i}"), i as u64 + 1))
        .collect()
}

#[test]
fn ten_or_more_external_packs_are_live() {
    for n in [10, 12] {
        let packs = external_packs(n);

        let decision = mm::viability(&packs);
        assert_eq!(decision, mm::Decision::Live);
        assert_eq!(decision.as_str(), "live");
        assert!(decision.is_live());
        assert!(!decision.is_kill());
        assert_eq!(decision.reason(), None);

        let receipt = mm::receipt(&packs);
        assert_eq!(receipt["schema"], mm::SCHEMA);
        assert_eq!(receipt["decision"], "live");
        assert_eq!(receipt["external_packs"], n);
        assert_eq!(receipt["threshold"], mm::MIN_EXTERNAL_PACKS);
        assert!(receipt["reason"].is_null());
        assert_eq!(receipt["packs"].as_array().map(Vec::len), Some(n));

        // The CLI-facing entry point returns the identical receipt, whether
        // the pack set is nested under `packs` or passed as the array itself.
        let pairs: Vec<Value> = packs
            .iter()
            .map(|(name, weight)| json!([name, weight]))
            .collect();
        let from_run = mm::run(&json!({ "packs": &pairs })).expect("a well-formed batch must pass");
        assert_eq!(from_run, receipt);
        let from_array = mm::run(&json!(&pairs)).expect("a bare array must pass");
        assert_eq!(from_array, receipt);
        let from_json =
            mm::run_json(&json!({ "packs": &pairs }).to_string()).expect("JSON string must pass");
        assert_eq!(from_json, receipt);
    }
}

#[test]
fn fewer_than_ten_external_packs_are_killed() {
    for n in [0, 9] {
        let packs = external_packs(n);

        let decision = mm::viability(&packs);
        assert_eq!(decision, mm::Decision::Kill);
        assert_eq!(decision.as_str(), "kill");
        assert!(!decision.is_live());
        assert!(decision.is_kill());

        let receipt = mm::receipt(&packs);
        assert_eq!(receipt["schema"], mm::SCHEMA);
        assert_eq!(receipt["decision"], "kill");
        assert_eq!(receipt["external_packs"], n);
        assert_eq!(receipt["threshold"], mm::MIN_EXTERNAL_PACKS);
        assert!(!receipt["reason"].is_null());

        // An empty / missing set kills through the JSON entry point too.
        let from_empty = mm::run(&json!({})).expect("an empty set is a valid kill");
        assert_eq!(from_empty["decision"], "kill");
        assert_eq!(from_empty["external_packs"], 0);
    }

    // Nine is the boundary just below the threshold; ten is the first live.
    assert_eq!(mm::viability(&external_packs(9)), mm::Decision::Kill);
    assert_eq!(mm::viability(&external_packs(10)), mm::Decision::Live);
}

#[test]
fn kill_reason_is_named() {
    let kill = mm::viability(&external_packs(9));

    assert_eq!(
        kill.reason(),
        Some(mm::KillReason::InsufficientExternalPacks)
    );
    assert_eq!(
        kill.reason().map(mm::KillReason::as_str),
        Some("insufficient_external_packs")
    );
    assert_eq!(
        mm::KillReason::InsufficientExternalPacks.as_str(),
        "insufficient_external_packs"
    );

    let receipt = mm::receipt(&external_packs(9));
    assert_eq!(receipt["reason"], "insufficient_external_packs");
    let from_run = mm::run(&json!({ "packs": external_packs(9) })).expect("kill batch is valid");
    assert_eq!(from_run["reason"], "insufficient_external_packs");

    // A live lane carries no reason: the two dispositions stay disjoint.
    let live = mm::viability(&external_packs(10));
    assert_eq!(live.reason(), None);
    assert!(mm::receipt(&external_packs(10))["reason"].is_null());
}
