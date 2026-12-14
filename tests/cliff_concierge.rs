//! Receipt tests for the cliff concierge (F73).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once the module is exported from the library, this file
//! can switch to `use memnoth::cliff_concierge::…` without changing a test
//! body. Every test reads the receipt returned by `run`, because the receipt
//! is the contract a caller actually sees.

#[path = "../src/cliff_concierge.rs"]
mod cliff_concierge;

use cliff_concierge::{SCHEMA, Wave, plan, run};
use serde_json::{Value, json};

fn wave(id: &str, deadline_ms: u64, completed_at_ms: Option<u64>) -> Wave {
    Wave {
        id: id.to_string(),
        deadline_ms,
        completed_at_ms,
    }
}

fn args(waves: &[Wave], now_ms: u64) -> Value {
    let wave_values: Vec<Value> = waves
        .iter()
        .map(|wave| {
            json!({
                "id": wave.id,
                "deadline_ms": wave.deadline_ms,
                "completed_at_ms": wave.completed_at_ms,
            })
        })
        .collect();
    json!({ "waves": wave_values, "now_ms": now_ms })
}

/// Every wave completed at or before its cliff deadline — including one
/// that landed exactly on its deadline — so the verdict is
/// `complete_before_deadline` and no wave is reported late or incomplete.
#[test]
fn all_waves_on_time_complete_before_the_deadline() {
    let waves = vec![
        wave("wave-alpha", 2_000, Some(1_500)),
        wave("wave-beta", 3_000, Some(3_000)),
    ];

    let receipt = run(&args(&waves, 4_000)).expect("on-time waves must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("complete_before_deadline"));
    assert_eq!(receipt["complete_before_deadline"], json!(true));
    assert_eq!(receipt["counts"]["total"], json!(2));
    assert_eq!(receipt["counts"]["on_time"], json!(2));
    assert_eq!(receipt["counts"]["late"], json!(0));
    assert_eq!(receipt["counts"]["incomplete"], json!(0));
    assert_eq!(receipt["late_wave"], Value::Null);
    assert_eq!(receipt["late_waves"], json!([]));
    assert_eq!(receipt["incomplete_waves"], json!([]));
    for row in receipt["waves"].as_array().expect("waves is an array") {
        assert_eq!(row["status"], json!("on_time"));
        assert_eq!(row["on_time"], json!(true));
        assert_eq!(row["late_by_ms"], json!(0));
    }

    // The pure planner and the CLI-shaped entry point agree on the receipt.
    assert_eq!(plan(&waves, 4_000), receipt);
}

/// A wave that completed after its cliff deadline fails the verdict, and
/// the receipt names that wave — in its row, in `late_waves`, in
/// `late_wave`, and in the reason — instead of reporting a bare failure.
#[test]
fn a_late_wave_is_named() {
    let waves = vec![
        wave("wave-alpha", 2_000, Some(1_500)),
        wave("wave-beta", 3_000, Some(3_500)),
    ];

    let receipt = run(&args(&waves, 4_000)).expect("a late wave must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("late"));
    assert_eq!(receipt["complete_before_deadline"], json!(false));
    assert_eq!(receipt["counts"]["on_time"], json!(1));
    assert_eq!(receipt["counts"]["late"], json!(1));
    assert_eq!(receipt["counts"]["incomplete"], json!(0));
    assert_eq!(receipt["late_wave"], json!("wave-beta"));
    assert_eq!(receipt["late_waves"], json!(["wave-beta"]));

    let late_row = &receipt["waves"][1];
    assert_eq!(late_row["id"], json!("wave-beta"));
    assert_eq!(late_row["status"], json!("late"));
    assert_eq!(late_row["on_time"], json!(false));
    assert_eq!(late_row["late_by_ms"], json!(500));
    assert!(late_row["reason"].as_str().is_some_and(|reason| {
        reason.contains("wave 'wave-beta'") && reason.contains("after its cliff deadline")
    }));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("wave-beta")),
        "the overall reason must name the late wave"
    );
    assert_eq!(receipt["waves"][0]["status"], json!("on_time"));
}

/// A wave with no completion recorded is incomplete and fails the verdict,
/// even when every completed wave landed by its deadline. Past its cliff
/// deadline it is also reported overdue.
#[test]
fn an_incomplete_wave_fails_the_verdict() {
    let waves = vec![
        wave("wave-alpha", 2_000, Some(1_500)),
        wave("wave-beta", 3_000, None),
    ];

    let receipt = run(&args(&waves, 4_000)).expect("an incomplete wave must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["verdict"], json!("incomplete"));
    assert_eq!(receipt["complete_before_deadline"], json!(false));
    assert_eq!(receipt["counts"]["on_time"], json!(1));
    assert_eq!(receipt["counts"]["late"], json!(0));
    assert_eq!(receipt["counts"]["incomplete"], json!(1));
    assert_eq!(receipt["late_wave"], Value::Null);
    assert_eq!(receipt["late_waves"], json!([]));
    assert_eq!(receipt["incomplete_waves"], json!(["wave-beta"]));

    let incomplete_row = &receipt["waves"][1];
    assert_eq!(incomplete_row["id"], json!("wave-beta"));
    assert_eq!(incomplete_row["status"], json!("incomplete"));
    assert_eq!(incomplete_row["completed_at_ms"], Value::Null);
    assert_eq!(incomplete_row["overdue"], json!(true));
    assert!(
        incomplete_row["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("wave 'wave-beta' is incomplete")),
        "the incomplete wave must be named in its row reason"
    );
    assert_eq!(receipt["waves"][0]["status"], json!("on_time"));
}
