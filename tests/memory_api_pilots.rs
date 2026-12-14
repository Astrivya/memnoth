//! Wave-6 F52 - receipt tests for the memory API pilot verdict.
//!
//! The module is included by path because another change owns the `pub mod`
//! line in `src/lib.rs`. Each test reads the receipt returned by `verdict` or
//! `run`, since the receipt is the contract a caller actually sees.
//!
//! Three cases pin the contract: one pilot meeting both dimensions goes live,
//! a brief high-volume pilot kills naming the duration gap and the near miss,
//! and no pilots at all kill without inventing a near miss.

#![allow(dead_code)]

#[path = "../src/memory_api_pilots.rs"]
mod memory_api_pilots;

use memory_api_pilots::{
    KillReason, MIN_CALLS_PER_WEEK, MIN_DAYS, Pilot, SCHEMA, run, run_json, verdict,
};
use serde_json::{Value, json};

fn pilot(harness: &str, calls_per_week: u64, days: u64) -> Pilot {
    Pilot {
        harness: harness.to_string(),
        calls_per_week,
        days,
    }
}

fn wire(row: &Pilot) -> Value {
    json!({
        "harness": row.harness,
        "calls_per_week": row.calls_per_week,
        "days": row.days,
    })
}

#[test]
fn a_pilot_meeting_both_dimensions_goes_live() {
    let rows = vec![pilot("harness-a", MIN_CALLS_PER_WEEK, MIN_DAYS)];

    let receipt = verdict(&rows);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["verdict"], "live");
    assert_eq!(receipt["live"], true);
    assert!(receipt["reason"].is_null());
    assert_eq!(receipt["min_calls_per_week"], MIN_CALLS_PER_WEEK);
    assert_eq!(receipt["min_days"], MIN_DAYS);
    assert_eq!(receipt["pilots"], 1);
    assert_eq!(receipt["qualifying"], 1);
    assert!(receipt["near_miss"].is_null());
    assert_eq!(receipt["pilot_rows"][0]["volume_ok"], true);
    assert_eq!(receipt["pilot_rows"][0]["duration_ok"], true);

    let rendered: Vec<Value> = rows.iter().map(wire).collect();
    let args = json!({ "pilots": &rendered });
    assert_eq!(run(&args).expect("a well-formed gate passes"), receipt);
    assert_eq!(
        run(&json!(&rendered)).expect("a bare array passes"),
        receipt
    );
    assert_eq!(
        run_json(&args.to_string()).expect("a JSON string passes"),
        receipt
    );
}

#[test]
fn a_one_dimensional_pilot_kills_naming_the_gap_and_near_miss() {
    let short = vec![pilot("harness-a", MIN_CALLS_PER_WEEK, MIN_DAYS - 1)];

    let receipt = verdict(&short);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["verdict"], "kill");
    assert_eq!(receipt["live"], false);
    assert_eq!(receipt["reason"], KillReason::DurationBelowBar.as_str());
    assert_eq!(receipt["qualifying"], 0);
    assert_eq!(receipt["near_miss"], "harness-a");
    assert_eq!(receipt["pilot_rows"][0]["volume_ok"], true);
    assert_eq!(receipt["pilot_rows"][0]["duration_ok"], false);

    // The mirror case names the volume gap instead.
    let slow = verdict(&[pilot("harness-b", MIN_CALLS_PER_WEEK - 1, MIN_DAYS)]);
    assert_eq!(slow["reason"], KillReason::VolumeBelowBar.as_str());
    assert_eq!(slow["near_miss"], "harness-b");

    // Neither dimension met names the combined gap and no near miss.
    let neither = verdict(&[pilot("harness-c", 1, 1)]);
    assert_eq!(
        neither["reason"],
        KillReason::VolumeAndDurationBelowBar.as_str()
    );
    assert!(neither["near_miss"].is_null());

    let rendered: Vec<Value> = short.iter().map(wire).collect();
    let args = json!({ "pilots": &rendered });
    assert_eq!(
        run(&args).expect("a killed gate is still a receipt"),
        receipt
    );

    // A blank identifier or a non-integer measure cannot qualify a lane.
    assert!(run(&json!({ "pilots": [{ "calls_per_week": 1, "days": 1 }] })).is_err());
    assert!(
        run(&json!({ "pilots": [{ "harness": " ", "calls_per_week": 1, "days": 1 }] })).is_err()
    );
    assert!(run(&json!({ "pilots": [{ "harness": "a", "days": 1.5 }] })).is_err());
}

#[test]
fn no_pilots_kill_honestly_without_a_near_miss() {
    let receipt = run(&json!({})).expect("an empty slice is a valid kill");

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["verdict"], "kill");
    assert_eq!(receipt["live"], false);
    assert_eq!(receipt["reason"], KillReason::NoPilots.as_str());
    assert_eq!(receipt["pilots"], 0);
    assert_eq!(receipt["qualifying"], 0);
    assert!(receipt["near_miss"].is_null());
    assert_eq!(receipt["pilot_rows"], json!([]));
    assert_eq!(verdict(&[]), receipt);
    assert_eq!(run(&json!([])).expect("a bare empty array passes"), receipt);
}
