//! F105 — receipt tests for the symbol-query IR.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing file is
//! modified, and every assertion reads the receipt a caller actually sees.

#[allow(dead_code)]
#[path = "../../src/code/symbol_query_ir.rs"]
mod symbol_query_ir;

use symbol_query_ir::{DECLARED_PRECISION, Query, Value, apply, canonical_kind, run, run_query};

fn f<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing field {key}: {receipt:?}"))
}

fn row(kind: &str, term: &str, precision: &str) -> (String, String, String) {
    (kind.to_owned(), term.to_owned(), precision.to_owned())
}

fn input(kind: &str, term: &str, index: Vec<Value>) -> Value {
    Value::Obj(vec![
        ("kind".to_owned(), Value::Str(kind.to_owned())),
        ("term".to_owned(), Value::Str(term.to_owned())),
        ("index".to_owned(), Value::Arr(index)),
    ])
}

fn triple(kind: &str, term: &str, precision: &str) -> Value {
    Value::Arr(vec![
        Value::Str(kind.to_owned()),
        Value::Str(term.to_owned()),
        Value::Str(precision.to_owned()),
    ])
}

/// Parity with the legacy verbs: every spelling of one question has one
/// canonical form, and a fixture row written in a legacy spelling answers
/// the canonical query (and vice versa).
#[test]
fn parity_canonical_form_stable_across_legacy_spellings() {
    for spelling in ["def", "DEF", " definition ", "definitions"] {
        let q = Query::new(spelling, " run ");
        assert_eq!(apply(&q), "definitions:run", "{spelling:?}");
        assert_eq!(q.canonical(), "definitions:run", "{spelling:?}");
        assert_eq!(q.declared_precision(), DECLARED_PRECISION);
    }
    assert_eq!(canonical_kind("refs"), Some("references"));
    assert_eq!(canonical_kind("tests-for"), Some("tests_for"));
    assert_eq!(
        apply(&Query::new("Refs", "open_vault")),
        "references:open_vault"
    );

    // One row in legacy spelling, one in canonical spelling: both answer
    // one canonical query, in index order, with the declared precision.
    let index = vec![
        row("def", "run", "lexical"),
        row("references", "run", "lexical"),
        row("definitions", "other", "lexical"),
        row("bogus", "run", "lexical"),
    ];
    let receipt = run_query(&Query::new("definitions", "run"), &index);
    assert_eq!(f(&receipt, "schema").as_str(), Some("mn-symbol-query-ir/1"));
    assert_eq!(f(&receipt, "status").as_str(), Some("ok"));
    assert_eq!(f(&receipt, "canonical").as_str(), Some("definitions:run"));
    assert_eq!(f(&receipt, "precision").as_str(), Some(DECLARED_PRECISION));
    assert_eq!(f(&receipt, "uniform").as_bool(), Some(true));
    assert_eq!(f(&receipt, "matched").as_u64(), Some(1));
    assert_eq!(f(&receipt, "drift_count").as_u64(), Some(0));
    let results = f(&receipt, "results").as_array().expect("results array");
    assert_eq!(results.len(), 1);
    assert_eq!(f(&results[0], "kind").as_str(), Some("definitions"));
    assert_eq!(f(&results[0], "term").as_str(), Some("run"));
    assert_eq!(f(&results[0], "precision").as_str(), Some("lexical"));

    let via_run = run(&input(
        "def",
        "run",
        vec![
            triple("def", "run", "lexical"),
            triple("definitions", "other", "lexical"),
        ],
    ))
    .expect("a known kind must produce a receipt");
    assert_eq!(via_run, receipt);
}

/// Mixed precision labels are flagged as drift: the drifting row is named
/// with its own label kept verbatim beside the declared precision, never
/// relabelled and never counted as a hit.
#[test]
fn mixed_precision_labels_flagged_drift_never_relabelled() {
    let index = vec![
        row("definitions", "run", "lexical"),
        row("def", "run", "tree-sitter"),
        row("definitions", "run", "tree_sitter"),
        row("definitions", "other", "lsp"),
    ];
    let receipt = run_query(&Query::new("definitions", "run"), &index);

    assert_eq!(f(&receipt, "status").as_str(), Some("ok"));
    assert_eq!(f(&receipt, "uniform").as_bool(), Some(false));
    assert_eq!(f(&receipt, "matched").as_u64(), Some(3));
    assert_eq!(f(&receipt, "result_count").as_u64(), Some(1));
    assert_eq!(f(&receipt, "drift_count").as_u64(), Some(2));

    let results = f(&receipt, "results").as_array().expect("results array");
    assert_eq!(results.len(), 1);
    assert_eq!(f(&results[0], "precision").as_str(), Some("lexical"));

    let drift = f(&receipt, "drift").as_array().expect("drift array");
    let labels: Vec<Option<&str>> = drift
        .iter()
        .map(|entry| f(entry, "precision").as_str())
        .collect();
    // Original labels survive verbatim; nothing was rewritten to lexical.
    assert_eq!(labels, [Some("tree-sitter"), Some("tree_sitter")]);
    for entry in drift {
        assert_eq!(f(entry, "kind").as_str(), Some("definitions"));
        assert_eq!(f(entry, "term").as_str(), Some("run"));
        assert_eq!(
            f(entry, "declared_precision").as_str(),
            Some(DECLARED_PRECISION)
        );
        assert_eq!(
            f(entry, "reason").as_str(),
            Some("precision_label_differs_from_declared")
        );
    }
}

/// An unknown kind is refused honestly: the parity receipt says so and
/// lists what is supported, the canonical form preserves the unknown
/// kind instead of inventing a mapping, and `run` errors by name.
#[test]
fn unknown_kind_is_honest_not_guessed() {
    let q = Query::new(" Explode ", "run");
    assert_eq!(canonical_kind("explode"), None);
    assert_eq!(apply(&q), "explode:run");

    let receipt = run_query(&q, &[row("definitions", "run", "lexical")]);
    assert_eq!(f(&receipt, "status").as_str(), Some("unknown_kind"));
    assert_eq!(f(&receipt, "canonical").as_str(), Some("explode:run"));
    assert_eq!(f(&receipt, "uniform").as_bool(), Some(false));
    assert_eq!(f(&receipt, "matched").as_u64(), Some(0));
    assert_eq!(
        f(&receipt, "results").as_array().map(|items| items.len()),
        Some(0)
    );
    assert_eq!(
        f(&receipt, "drift").as_array().map(|items| items.len()),
        Some(0)
    );
    let error = f(&receipt, "error").as_str().expect("error field");
    assert!(error.contains("explode"), "{error}");
    let supported: Vec<Option<&str>> = f(&receipt, "supported_kinds")
        .as_array()
        .expect("supported_kinds array")
        .iter()
        .map(|kind| kind.as_str())
        .collect();
    assert_eq!(
        supported,
        [
            Some("definitions"),
            Some("references"),
            Some("callers"),
            Some("callees"),
            Some("impact"),
            Some("tests_for"),
            Some("explore"),
        ]
    );

    let refused = run(&input("explode", "run", vec![]))
        .expect_err("an unknown kind must be refused, not answered");
    assert!(refused.message().contains("explode"), "{refused}");
    assert!(
        refused.message().contains("definitions"),
        "the error must name the supported set: {refused}"
    );
}
