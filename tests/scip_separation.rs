//! Wave-6 F107 — three receipt tests for precision-tier separation.
//!
//! Pass: a compiler-sourced precise row and a lexical row land in separate
//! arrays with no relabel. Named refusal: a precise tier claimed from a
//! lexical source is refused by symbol name instead of being retiered.
//! Honest empty: no rows yields two empty arrays and no index claim.
//!
//! Pure, in-process checks: no index, network, model or filesystem. The
//! module is included by path so this test compiles with plain
//! `rustc --test`; the one-line `lib.rs` wiring is reported separately.

#[path = "../src/scip_separation.rs"]
mod scip_separation;

use scip_separation::{SCHEMA, run};
use serde_json::json;

#[test]
fn pass_separates_compiler_and_lexical_rows_without_relabelling() {
    let receipt = run(&json!({
        "occurrences": [
            { "symbol": "alpha", "tier": "scip", "source": "compiler" },
            { "symbol": "beta", "tier": "lexical", "source": "lexical" },
        ],
    }))
    .expect("pass receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(
        receipt["scip"],
        json!([{ "symbol": "alpha", "tier": "scip" }])
    );
    assert_eq!(
        receipt["lexical"],
        json!([{ "symbol": "beta", "tier": "lexical" }])
    );
    assert_eq!(receipt["scip_count"], json!(1));
    assert_eq!(receipt["lexical_count"], json!(1));
    assert_eq!(receipt["relabelled"], json!(false));
    assert_eq!(receipt["separated"], json!(true));
    assert_eq!(receipt["empty"], json!(false));
}

#[test]
fn named_refusal_rejects_relabelled_precise_row_by_symbol_name() {
    let refused = run(&json!({
        "occurrences": [
            { "symbol": "gamma", "tier": "scip", "source": "lexical" },
        ],
    }))
    .expect_err("a lexically sourced precise tier must be refused");
    let message = refused.to_string();

    assert!(
        message.contains("gamma"),
        "refusal names the symbol: {message}"
    );
    assert!(
        message.contains("scip"),
        "refusal names the tier: {message}"
    );
    assert!(
        message.contains("lexical"),
        "refusal names the source: {message}"
    );
    assert!(
        message.contains("relabelled"),
        "refusal states the relabel rule: {message}"
    );
}

#[test]
fn honest_empty_reports_no_rows_and_no_index_claim() {
    let receipt = run(&json!({"occurrences": []})).expect("empty receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["scip"], json!([]));
    assert_eq!(receipt["lexical"], json!([]));
    assert_eq!(receipt["scip_count"], json!(0));
    assert_eq!(receipt["lexical_count"], json!(0));
    assert_eq!(receipt["relabelled"], json!(false));
    assert_eq!(receipt["empty"], json!(true));
}
