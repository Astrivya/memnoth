//! HA-33 — receipt tests for the graph-query precision floor.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. Every assertion reads
//! the receipt a caller actually sees.

#[allow(dead_code)]
#[path = "../src/graph_query.rs"]
mod graph_query;

use graph_query::{Row, Value, precision_rank, run, run_query, run_query_capped};

fn f<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing field {key}: {receipt:?}"))
}

fn row(term: &str, precision: &str, witness: &str) -> Row {
    Row::new(term, precision, witness)
}

fn rows_out(receipt: &Value) -> &[Value] {
    f(receipt, "rows").as_array().expect("rows array")
}

fn terms(receipt: &Value) -> Vec<Option<&str>> {
    rows_out(receipt)
        .iter()
        .map(|entry| f(entry, "term").as_str())
        .collect()
}

/// The floor filters weaker rows: with ranking
/// `precise > lexical > unknown`, a `lexical` floor drops `unknown`
/// rows and a `precise` floor drops both weaker tiers. Input order and
/// each row's own label survive verbatim.
#[test]
fn floor_filters_weaker_rows() {
    assert!(precision_rank("precise") > precision_rank("lexical"));
    assert!(precision_rank("lexical") > precision_rank("unknown"));
    assert_eq!(precision_rank("something-else"), precision_rank("unknown"));

    let rows = vec![
        row("alpha", "unknown", "w-alpha"),
        row("beta", "precise", "w-beta"),
        row("gamma", "Lexical", "w-gamma"),
        row("delta", "unknown", "w-delta"),
    ];

    let lexical = run_query(&rows, "lexical");
    assert_eq!(f(&lexical, "floor").as_str(), Some("lexical"));
    assert_eq!(f(&lexical, "input_count").as_u64(), Some(4));
    assert_eq!(f(&lexical, "eligible_count").as_u64(), Some(2));
    assert_eq!(f(&lexical, "returned_count").as_u64(), Some(2));
    assert_eq!(f(&lexical, "capped").as_bool(), Some(false));
    assert_eq!(terms(&lexical), [Some("beta"), Some("gamma")]);
    // Labels are kept verbatim (only trimmed), never relabelled.
    assert_eq!(
        f(&rows_out(&lexical)[1], "precision").as_str(),
        Some("Lexical")
    );

    let precise = run_query(&rows, "precise");
    assert_eq!(f(&precise, "eligible_count").as_u64(), Some(1));
    assert_eq!(terms(&precise), [Some("beta")]);

    let unknown = run_query(&rows, "unknown");
    assert_eq!(f(&unknown, "eligible_count").as_u64(), Some(4));
    assert_eq!(
        terms(&unknown),
        [Some("alpha"), Some("beta"), Some("gamma"), Some("delta")]
    );
}

/// The cap labels truncation, never silently: when eligible rows
/// exceed the cap the receipt keeps the first `cap` rows and sets
/// `capped` (and `truncated`) true beside the applied `cap`; at or
/// under the cap the same flags read false.
#[test]
fn cap_labels_truncation() {
    let rows = vec![
        row("one", "precise", "w-one"),
        row("two", "precise", "w-two"),
        row("three", "precise", "w-three"),
    ];

    let capped = run_query_capped(&rows, "unknown", 2);
    assert_eq!(f(&capped, "capped").as_bool(), Some(true));
    assert_eq!(f(&capped, "truncated").as_bool(), Some(true));
    assert_eq!(f(&capped, "cap").as_u64(), Some(2));
    assert_eq!(f(&capped, "eligible_count").as_u64(), Some(3));
    assert_eq!(f(&capped, "returned_count").as_u64(), Some(2));
    assert_eq!(terms(&capped), [Some("one"), Some("two")]);
    assert_eq!(
        f(&capped, "label").as_str(),
        Some("capped: eligible rows exceed cap")
    );

    let roomy = run_query_capped(&rows, "unknown", 10);
    assert_eq!(f(&roomy, "capped").as_bool(), Some(false));
    assert_eq!(f(&roomy, "truncated").as_bool(), Some(false));
    assert_eq!(f(&roomy, "returned_count").as_u64(), Some(3));

    // The JSON-shaped IR takes the same cap by name.
    let via_run = run(&Value::Obj(vec![
        ("floor".to_owned(), Value::Str("precise".to_owned())),
        ("cap".to_owned(), Value::Num(1)),
        (
            "rows".to_owned(),
            Value::Arr(
                rows.iter()
                    .map(|r| {
                        Value::Obj(vec![
                            ("term".to_owned(), Value::Str(r.term.clone())),
                            ("precision".to_owned(), Value::Str(r.precision.clone())),
                            ("witness".to_owned(), Value::Str(r.witness.clone())),
                        ])
                    })
                    .collect(),
            ),
        ),
    ]))
    .expect("well-formed IR must produce a receipt");
    assert_eq!(f(&via_run, "capped").as_bool(), Some(true));
    assert_eq!(f(&via_run, "cap").as_u64(), Some(1));
    assert_eq!(terms(&via_run), [Some("one")]);
}

/// Every returned row names its witness: the witness a row went in
/// with is the witness on its receipt entry, and the revision scope
/// given to the IR is echoed on the receipt that carries the rows.
#[test]
fn witness_named_per_row() {
    let rows = vec![
        row("alpha", "precise", "src/main.rs:10"),
        row("beta", "lexical", "src/lib.rs:42"),
        row("gamma", "unknown", "src/graph_query.rs:7"),
    ];

    let direct = run_query(&rows, "lexical");
    let witnesses: Vec<Option<&str>> = rows_out(&direct)
        .iter()
        .map(|entry| f(entry, "witness").as_str())
        .collect();
    assert_eq!(witnesses, [Some("src/main.rs:10"), Some("src/lib.rs:42")]);
    for entry in rows_out(&direct) {
        let witness = f(entry, "witness").as_str().expect("witness string");
        assert!(
            !witness.trim().is_empty(),
            "witness must be named: {entry:?}"
        );
    }

    let via_run = run(&Value::Obj(vec![
        ("floor".to_owned(), Value::Str("lexical".to_owned())),
        ("revision".to_owned(), Value::Str("rev-42".to_owned())),
        (
            "rows".to_owned(),
            Value::Arr(
                rows.iter()
                    .map(|r| {
                        Value::Obj(vec![
                            ("term".to_owned(), Value::Str(r.term.clone())),
                            ("precision".to_owned(), Value::Str(r.precision.clone())),
                            ("witness".to_owned(), Value::Str(r.witness.clone())),
                        ])
                    })
                    .collect(),
            ),
        ),
    ]))
    .expect("well-formed IR must produce a receipt");
    assert_eq!(f(&via_run, "revision").as_str(), Some("rev-42"));
    assert_eq!(via_run, direct_receipt_with_revision(&direct));
}

fn direct_receipt_with_revision(receipt: &Value) -> Value {
    // `run_query` records `revision: null`; the IR receipt with a scope
    // differs only in that field, so compare every other field instead
    // of rebuilding the whole value here.
    match receipt {
        Value::Obj(fields) => Value::Obj(
            fields
                .iter()
                .map(|(name, value)| {
                    if name == "revision" {
                        (name.clone(), Value::Str("rev-42".to_owned()))
                    } else {
                        (name.clone(), value.clone())
                    }
                })
                .collect(),
        ),
        other => other.clone(),
    }
}
