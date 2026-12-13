//! Focused receipt tests for the agent-apprenticeship lesson extractor (F38).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Every test reads the receipt returned by `run`, because
//! the receipt is the contract a caller actually sees.

#[path = "../src/apprenticeship.rs"]
mod apprenticeship;

use apprenticeship::{SCHEMA, run};
use serde_json::{Value, json};

fn args(pairs: &[(&str, &str)]) -> Value {
    let corrections: Vec<Value> = pairs.iter().map(|(c, r)| json!([c, r])).collect();
    json!({ "corrections": corrections })
}

/// A correction repeated in the same situation is extracted as a lesson.
#[test]
fn repeat_correction_becomes_a_lesson() {
    let receipt = run(&args(&[
        ("formatting", "use four spaces"),
        ("formatting", "use four spaces"),
    ]))
    .expect("a repeat correction must produce a receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["observed"], json!(2));
    assert_eq!(receipt["lesson_count"], json!(1));
    assert_eq!(receipt["one_offs"], json!(0));
    assert_eq!(receipt["lessons"].as_array().map(Vec::len), Some(1));
    assert_eq!(receipt["lessons"][0]["context"], json!("formatting"));
    assert_eq!(
        receipt["lessons"][0]["correction"],
        json!("use four spaces")
    );
    assert_eq!(receipt["lessons"][0]["count"], json!(2));
}

/// Distinct corrections seen once are feedback, not lessons.
#[test]
fn one_off_correction_is_not_a_lesson() {
    let receipt = run(&args(&[
        ("formatting", "use four spaces"),
        ("naming", "use snake_case"),
    ]))
    .expect("one-off corrections must still produce a receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["observed"], json!(2));
    assert_eq!(receipt["lessons"], json!([]));
    assert_eq!(receipt["lesson_count"], json!(0));
    assert_eq!(receipt["one_offs"], json!(2));
}

/// A lesson's count is the exact number of observations, and the receipt
/// reconciles with everything that was offered.
#[test]
fn lesson_count_is_honest() {
    let receipt = run(&args(&[
        ("tone", "be concise"),
        ("tone", "be concise"),
        ("tone", "be concise"),
        ("tone", "explain the trade-off"),
    ]))
    .expect("the corrections must produce a receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["observed"], json!(4));
    assert_eq!(receipt["lesson_count"], json!(1));
    assert_eq!(receipt["one_offs"], json!(1));
    assert_eq!(receipt["lessons"][0]["count"], json!(3));

    let counted: u64 = receipt["lessons"]
        .as_array()
        .expect("lessons must be an array")
        .iter()
        .map(|lesson| lesson["count"].as_u64().expect("count must be an integer"))
        .sum();
    assert_eq!(
        counted
            + receipt["one_offs"]
                .as_u64()
                .expect("one_offs is an integer"),
        receipt["observed"]
            .as_u64()
            .expect("observed is an integer"),
        "every offered correction is either in a lesson or a one-off",
    );
}
