//! Focused tests for the standalone SCIP precision tiers.
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once the module is exported from the library, this
//! file can switch to `use memnoth::scip_tiers::…` without changing a test
//! body. Every test reads the receipt returned by `run`, because the
//! receipt is the contract a caller actually sees.

#[path = "../src/scip_tiers.rs"]
mod scip_tiers;

use scip_tiers::{Precision, SCHEMA, label, report, run};
use serde_json::{Value, json};

/// A compiler-grade source is precise: the SCIP spellings, in any case,
/// and the compiler-grade spelling all land on `Precise`, and the receipt
/// counts them there — never in a neighbouring tier.
#[test]
fn compiler_source_is_precise() {
    assert_eq!(label("scip"), Precision::Precise);
    assert_eq!(label("SCIP"), Precision::Precise);
    assert_eq!(label("scip-index"), Precision::Precise);
    assert_eq!(label("compiler-grade"), Precision::Precise);
    assert_eq!(label("compiler"), Precision::Precise);

    let receipt = run(&json!({ "sources": ["scip", "compiler-grade"] }))
        .expect("compiler sources must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["total"], json!(2));
    assert_eq!(receipt["counts"]["precise"], json!(2));
    assert_eq!(receipt["counts"]["lexical"], json!(0));
    assert_eq!(receipt["counts"]["unknown"], json!(0));
    assert_eq!(receipt["labels"][0]["precision"], json!("precise"));
    assert_eq!(receipt["labels"][1]["precision"], json!("precise"));

    let counted = report(&["scip"]);
    assert_eq!(counted["counts"]["precise"], json!(1));
}

/// Lexical is never upgraded: a lexical source stays lexical even when the
/// precise tier is named beside it, and the receipt never counts it as
/// precise. Importing through the same path changes nothing.
#[test]
fn lexical_is_never_upgraded_to_precise() {
    assert_eq!(label("lexical"), Precision::Lexical);
    assert_eq!(label("Lexical"), Precision::Lexical);
    assert_eq!(label("lexical scip fallback"), Precision::Lexical);
    assert_eq!(label("scip-fallback-lexical"), Precision::Lexical);

    let receipt = run(&json!({ "sources": ["lexical", "scip", "lexical"] }))
        .expect("mixed sources must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["total"], json!(3));
    assert_eq!(receipt["counts"]["precise"], json!(1));
    assert_eq!(receipt["counts"]["lexical"], json!(2));
    assert_eq!(receipt["counts"]["unknown"], json!(0));
    assert_eq!(receipt["labels"][0]["precision"], json!("lexical"));
    assert_eq!(receipt["labels"][0]["source"], json!("lexical"));
    assert_eq!(receipt["labels"][2]["precision"], json!("lexical"));
}

/// Unknown is reported honestly: unrecognised sources — including the
/// empty string and tiers this module does not claim — are labelled
/// `unknown`, named in the receipt and counted there, never folded into
/// precise or lexical. Malformed input is an error, not a guessed tier.
#[test]
fn unknown_source_is_reported_honestly() {
    assert_eq!(label(""), Precision::Unknown);
    assert_eq!(label("unknown"), Precision::Unknown);
    assert_eq!(label("mystery-source"), Precision::Unknown);
    assert_eq!(label("lsp"), Precision::Unknown);
    assert_eq!(label("not-scip"), Precision::Unknown);

    let receipt = run(&json!({ "sources": ["unknown", "lsp", ""] }))
        .expect("unknown sources must still produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["total"], json!(3));
    assert_eq!(receipt["counts"]["precise"], json!(0));
    assert_eq!(receipt["counts"]["lexical"], json!(0));
    assert_eq!(receipt["counts"]["unknown"], json!(3));
    let labels = receipt["labels"].as_array().expect("labels are listed");
    assert_eq!(labels.len(), 3, "no source may be silently dropped");
    for entry in labels {
        assert_eq!(entry["precision"], json!("unknown"));
    }

    let missing: Value = json!({});
    assert!(run(&missing).is_err(), "missing sources must error");
    let wrong_type: Value = json!({ "sources": "scip" });
    assert!(run(&wrong_type).is_err(), "non-array sources must error");
    let wrong_entry: Value = json!({ "sources": [42] });
    assert!(run(&wrong_entry).is_err(), "non-string sources must error");
}
