//! Receipt tests for the model-routing stamp core (HA-26).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `model_stamp` is exported from the library, this
//! file can switch to `use memnoth::model_stamp::…` without changing a test
//! body. Every test reads the receipt returned by `run` or `check`, because
//! the receipt is the refusal a caller blocks on.
//!
//! All models and micro values below are test inputs, not a price catalogue:
//! the module under test assumes no price and receives both stamps.

#[path = "../src/model_stamp.rs"]
mod model_stamp;

use model_stamp::{SCHEMA, Stamp, check, run, stamp_of};
use serde_json::{Value, json};

fn stamp(model: &str, input_micros: u64, output_micros: u64) -> Stamp {
    Stamp {
        model: model.to_string(),
        input_micros,
        output_micros,
    }
}

fn stamp_json(s: &Stamp) -> Value {
    json!({
        "model": s.model,
        "input_micros": s.input_micros,
        "output_micros": s.output_micros,
    })
}

/// Equal stamps are clean: the deterministic rendering matches, the gate
/// receipt is `Ok`, and no field is named as drifted.
#[test]
fn matching_stamps_pass_clean() {
    let stamped = stamp("model-a", 317, 1589);
    let current = stamp("model-a", 317, 1589);

    assert_eq!(stamp_of(&stamped), "model-a:317:1589");
    assert_eq!(stamp_of(&stamped), stamp_of(&current));

    let verdict = check(&stamped, &current);
    assert_eq!(verdict["status"], json!("Ok"));
    assert_eq!(verdict["drifted_fields"], json!([]));

    let receipt = run(&json!({
        "stamped": stamp_json(&stamped),
        "current": stamp_json(&current),
    }))
    .expect("matching stamps must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("Ok"));
    assert_eq!(receipt["ok"], json!(true));
    assert_eq!(receipt["drift"], json!(false));
    assert_eq!(receipt["blocked"], json!(false));
    assert_eq!(receipt["refused"], json!(false));
    assert_eq!(receipt["restamp_required"], json!(false));
    assert_eq!(receipt["drifted_fields"], json!([]));
    assert_eq!(receipt["stamped_stamp"], json!("model-a:317:1589"));
    assert_eq!(receipt["current_stamp"], json!("model-a:317:1589"));
    assert_eq!(receipt["stamped"]["stamp"], json!("model-a:317:1589"));
    assert_eq!(receipt["current"]["input_micros"], json!(317));
    assert_eq!(receipt["current"]["output_micros"], json!(1589));
}

/// A drifted input price is refused by name: `input_micros` is the field
/// the receipt names, with both values, and nothing else is flagged.
#[test]
fn drifted_input_price_is_named() {
    let stamped = stamp("model-a", 317, 1589);
    let current = stamp("model-a", 951, 1589);

    let verdict = check(&stamped, &current);
    assert_eq!(verdict["status"], json!("Drift"));
    assert_eq!(verdict["drifted_fields"], json!(["input_micros"]));

    let receipt = run(&json!({
        "stamped": stamp_json(&stamped),
        "current": stamp_json(&current),
    }))
    .expect("a drifted input price must still produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("Drift"));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["drift"], json!(true));
    assert_eq!(receipt["blocked"], json!(true));
    assert_eq!(receipt["refused"], json!(true));
    assert_eq!(receipt["restamp_required"], json!(true));
    assert_eq!(receipt["drifted_fields"], json!(["input_micros"]));
    assert_eq!(receipt["stamped_stamp"], json!("model-a:317:1589"));
    assert_eq!(receipt["current_stamp"], json!("model-a:951:1589"));
    let reason: &str = receipt["reason"].as_str().expect("drift names its reason");
    assert!(
        reason.contains("input_micros"),
        "reason must name the drifted field: {reason}"
    );
    assert!(reason.contains("317"), "reason names the stamped value");
    assert!(reason.contains("951"), "reason names the current value");
}

/// Switching model without restamping is refused even when the price pair
/// is numerically identical: the old stamp prices the old model, so `model`
/// alone drifts and the receipt demands a restamp.
#[test]
fn model_switch_without_restamp_is_refused() {
    let stamped = stamp("model-a", 317, 1589);
    let current = stamp("model-b", 317, 1589);

    let verdict = check(&stamped, &current);
    assert_eq!(verdict["status"], json!("Drift"));
    assert_eq!(verdict["drifted_fields"], json!(["model"]));

    let receipt = run(&json!({
        "stamped": stamp_json(&stamped),
        "current": stamp_json(&current),
    }))
    .expect("an unstamped model switch must still produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("Drift"));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["drift"], json!(true));
    assert_eq!(receipt["blocked"], json!(true));
    assert_eq!(receipt["refused"], json!(true));
    assert_eq!(receipt["restamp_required"], json!(true));
    assert_eq!(receipt["drifted_fields"], json!(["model"]));
    assert_eq!(receipt["stamped"]["model"], json!("model-a"));
    assert_eq!(receipt["current"]["model"], json!("model-b"));
    let reason: &str = receipt["reason"].as_str().expect("drift names its reason");
    assert!(
        reason.contains("model"),
        "reason must name the drifted field: {reason}"
    );
    assert!(reason.contains("model-a"), "reason names the stamped model");
    assert!(reason.contains("model-b"), "reason names the current model");
    assert!(
        reason.contains("restamp"),
        "reason must demand a restamp: {reason}"
    );
}
