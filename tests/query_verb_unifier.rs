//! Wave-6 F105 — three receipt tests for the single query engine surface.
//!
//! Pass: many legacy spellings admit onto one target table with a uniform
//! precision label, and parity fixtures are counted with mismatches named.
//! Named refusal: a spelling claiming a different label is refused by name
//! and never relabelled. Honest empty: no aliases yields an empty table,
//! zero parity, and no claim of covering the legacy surface.
//!
//! Pure, in-process checks: no index, network, model or filesystem. The
//! module is included by path so this test compiles with plain
//! `rustc --test`; the one-line `lib.rs` wiring is reported separately.

#[path = "../src/query_verb_unifier.rs"]
mod query_verb_unifier;

use query_verb_unifier::{SCHEMA, run};
use serde_json::{Value, json};

fn aliases() -> Value {
    json!([
        { "name": "find-def", "target": "definitions", "precision": "lexical" },
        { "name": "definition", "target": "definitions", "precision": "lexical" },
        { "name": "refs", "target": "references", "precision": "lexical" },
    ])
}

#[test]
fn pass_unifies_spellings_with_uniform_label_and_reports_parity() {
    let receipt = run(&json!({
        "declared_precision": "lexical",
        "aliases": aliases(),
        "fixtures": [
            { "alias": "find-def", "expected_target": "definitions" },
            { "alias": "refs", "expected_target": "references" },
            { "alias": "refs", "expected_target": "definitions" },
        ],
    }))
    .expect("pass receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["declared_precision"], json!("lexical"));
    assert_eq!(receipt["aliases"].as_array().map(Vec::len), Some(3));
    assert_eq!(receipt["uniform"], json!(true));
    assert_eq!(receipt["parity"]["matches"], json!(2));
    assert_eq!(receipt["parity"]["mismatches"], json!(1));
    assert_eq!(receipt["parity"]["mismatching"][0]["alias"], json!("refs"));
    assert_eq!(receipt["empty"], json!(false));
}

#[test]
fn named_refusal_rejects_differing_precision_label_without_relabelling() {
    let mut bad = aliases();
    bad[2]["precision"] = json!("precise");
    let refused = run(&json!({
        "declared_precision": "lexical",
        "aliases": bad,
    }))
    .expect_err("a differing precision label must be refused");
    let message = refused.to_string();

    assert!(
        message.contains("refs"),
        "refusal names the alias: {message}"
    );
    assert!(
        message.contains("precise") && message.contains("lexical"),
        "refusal names both labels: {message}"
    );
}

#[test]
fn honest_empty_reports_empty_table_and_zero_parity() {
    let receipt = run(&json!({"declared_precision": "lexical"})).expect("empty receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["aliases"], json!([]));
    assert_eq!(receipt["uniform"], json!(true));
    assert_eq!(receipt["parity"]["matches"], json!(0));
    assert_eq!(receipt["parity"]["mismatches"], json!(0));
    assert_eq!(receipt["empty"], json!(true));
}
