//! F164 receipt tests: a reconciling breakup is clean, a short or over
//! breakup names the total mismatch with its signed delta, and an empty
//! breakup is honest only about a zero total.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `tax_breakup` is exported from the library, this
//! file can switch to `use memnoth::tax_breakup::…` without changing a test
//! body. Every test reads the receipt returned by `check`/`run`, because the
//! receipt is the contract a caller actually sees.

#[path = "../src/tax_breakup.rs"]
mod tax_breakup;

use serde_json::json;
use tax_breakup::{Line, SCHEMA, check, run};

/// A breakup whose base-plus-tax lines sum to the displayed total is clean.
#[test]
fn reconciling_breakup_is_clean() {
    let lines = [
        Line {
            base_micros: 1_000,
            tax_micros: 180,
        },
        Line {
            base_micros: 2_500,
            tax_micros: 450,
        },
    ];
    let receipt = check(&lines, 4_130);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["clean"], json!(true));
    assert_eq!(receipt["line_count"], json!(2));
    assert_eq!(receipt["base_total_micros"], json!(3_500));
    assert_eq!(receipt["tax_total_micros"], json!(630));
    assert_eq!(receipt["computed_total_micros"], json!(4_130));
    assert_eq!(receipt["displayed_total_micros"], json!(4_130));
    assert_eq!(receipt["delta_micros"], json!(0));
    assert_eq!(receipt["mismatch"], json!(null));
    assert_eq!(receipt["mismatches"], json!([]));
    let rows = receipt["lines"].as_array().expect("per-line rows");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["index"], json!(0));
    assert_eq!(rows[0]["base_micros"], json!(1_000));
    assert_eq!(rows[0]["tax_micros"], json!(180));
    assert_eq!(rows[0]["line_total_micros"], json!(1_180));
    assert_eq!(rows[1]["line_total_micros"], json!(2_950));

    // The JSON entry point agrees with the pure check on the same inputs.
    let via_run = run(&json!({
        "lines": [
            { "base_micros": 1_000, "tax_micros": 180 },
            { "base_micros": 2_500, "tax_micros": 450 },
        ],
        "displayed_total_micros": 4_130,
    }))
    .expect("reconciling breakup must produce a receipt");
    assert_eq!(via_run, receipt);
}

/// A breakup that does not sum to the displayed total is a named mismatch
/// carrying the signed delta, in both directions.
#[test]
fn mismatch_names_the_total_with_its_delta() {
    let lines = [
        Line {
            base_micros: 1_000,
            tax_micros: 180,
        },
        Line {
            base_micros: 2_500,
            tax_micros: 450,
        },
    ];
    // Computed 4_130 against a displayed 4_000: over by 130 micros.
    let receipt = run(&json!({
        "lines": [
            { "base_micros": 1_000, "tax_micros": 180 },
            { "base_micros": 2_500, "tax_micros": 450 },
        ],
        "displayed_total_micros": 4_000,
    }))
    .expect("a mismatched breakup still produces a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["clean"], json!(false));
    assert_eq!(receipt["mismatch"], json!("displayed_total_micros"));
    assert_eq!(receipt["mismatches"], json!(["displayed_total_micros"]));
    assert_eq!(receipt["computed_total_micros"], json!(4_130));
    assert_eq!(receipt["displayed_total_micros"], json!(4_000));
    assert_eq!(receipt["delta_micros"], json!(130));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("displayed") && text.contains("130")),
        "the reason must name the mismatch and its delta: {}",
        receipt["reason"]
    );

    // The other direction flips the sign: computed under the display.
    let under = check(&lines, 4_300);
    assert_eq!(under["clean"], json!(false));
    assert_eq!(under["mismatch"], json!("displayed_total_micros"));
    assert_eq!(under["delta_micros"], json!(-170));
}

/// No lines compute to zero: clean only against a zero displayed total, and
/// a mismatch by the full amount against any other.
#[test]
fn empty_breakup_is_honest_only_about_zero() {
    let receipt = check(&[], 0);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["clean"], json!(true));
    assert_eq!(receipt["line_count"], json!(0));
    assert_eq!(receipt["lines"], json!([]));
    assert_eq!(receipt["computed_total_micros"], json!(0));
    assert_eq!(receipt["displayed_total_micros"], json!(0));
    assert_eq!(receipt["delta_micros"], json!(0));
    assert_eq!(receipt["mismatch"], json!(null));

    let overstated = run(&json!({
        "lines": [],
        "displayed_total_micros": 500,
    }))
    .expect("an empty breakup still produces a receipt");
    assert_eq!(overstated["clean"], json!(false));
    assert_eq!(overstated["mismatch"], json!("displayed_total_micros"));
    assert_eq!(overstated["delta_micros"], json!(-500));
    assert!(
        overstated["reason"]
            .as_str()
            .is_some_and(|text| text.contains("-500")),
        "the reason must name the delta: {}",
        overstated["reason"]
    );
}
