//! F85 — receipt tests for the causal discovery engine.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test tests/causal_discovery.rs` as well as under `cargo test`.
//! Every test reads the receipt returned by `run` or `discover`, because
//! the receipt is the contract a caller sees.

#[allow(dead_code)]
#[path = "../../src/features/causal_discovery.rs"]
mod causal_discovery;

use causal_discovery::{Obs, Value, discover, field, run};

fn obs(cause: &str, effect: &str, at_ms: u64) -> Obs {
    Obs {
        cause: cause.to_owned(),
        effect: effect.to_owned(),
        at_ms,
    }
}

fn args(rows: &[Obs]) -> Value {
    let observations = rows
        .iter()
        .map(|row| {
            Value::Obj(vec![
                ("cause".to_owned(), Value::Str(row.cause.clone())),
                ("effect".to_owned(), Value::Str(row.effect.clone())),
                ("at_ms".to_owned(), Value::Num(row.at_ms)),
            ])
        })
        .collect();
    Value::Obj(vec![("observations".to_owned(), Value::Arr(observations))])
}

fn field_num(receipt: &Value, key: &str) -> u64 {
    match field(receipt, key) {
        Some(Value::Num(number)) => *number,
        other => panic!("receipt field {key} is not a number: {other:?}"),
    }
}

fn field_bool(receipt: &Value, key: &str) -> bool {
    match field(receipt, key) {
        Some(Value::Bool(value)) => *value,
        other => panic!("receipt field {key} is not a boolean: {other:?}"),
    }
}

fn field_str<'a>(receipt: &'a Value, key: &str) -> &'a str {
    match field(receipt, key) {
        Some(Value::Str(value)) => value,
        other => panic!("receipt field {key} is not a string: {other:?}"),
    }
}

fn edges(receipt: &Value) -> &[Value] {
    match field(receipt, "edges") {
        Some(Value::Arr(rows)) => rows,
        other => panic!("receipt field edges is not an array: {other:?}"),
    }
}

/// A pair recorded three times outranks a pair recorded once, and the
/// receipt carries the counts, the sorted occurrence times, and the
/// report-only caveat instead of a causal assertion.
#[test]
fn repeated_precedence_is_ranked_first_with_counts() {
    let rows = vec![
        obs("deploy", "restart", 300),
        obs("cache_warm", "restart", 100),
        obs("deploy", "restart", 100),
        obs("deploy", "restart", 200),
    ];
    let receipt = run(&args(&rows)).expect("discovery must produce a receipt");
    assert_eq!(receipt, discover(&rows), "run and discover must agree");

    assert_eq!(field_str(&receipt, "kind"), "causal_discovery");
    assert_eq!(field_str(&receipt, "status"), "candidates_ranked");
    assert!(field_bool(&receipt, "report_only"));
    assert!(
        field_str(&receipt, "note").contains("does not assert"),
        "the receipt must say it asserts no causation: {:?}",
        field_str(&receipt, "note")
    );
    assert_eq!(field_num(&receipt, "observed_n"), 4);
    assert_eq!(field_num(&receipt, "offered"), 4);
    assert_eq!(field_num(&receipt, "skipped"), 0);
    assert_eq!(field_num(&receipt, "distinct_edges"), 2);

    let ranked = edges(&receipt);
    assert_eq!(ranked.len(), 2);
    let first = &ranked[0];
    assert_eq!(field_num(first, "rank"), 1);
    assert_eq!(field_str(first, "cause"), "deploy");
    assert_eq!(field_str(first, "effect"), "restart");
    assert_eq!(field_num(first, "count"), 3);
    assert_eq!(field_str(first, "confidence"), "repeated");
    assert_eq!(field_num(first, "share_milli"), 750);
    assert_eq!(field_num(first, "first_at_ms"), 100);
    assert_eq!(field_num(first, "last_at_ms"), 300);
    let occurrences = match field(first, "occurrences_at_ms") {
        Some(Value::Arr(times)) => times.clone(),
        other => panic!("occurrences_at_ms is not an array: {other:?}"),
    };
    assert_eq!(
        occurrences,
        vec![Value::Num(100), Value::Num(200), Value::Num(300)]
    );

    let second = &ranked[1];
    assert_eq!(field_str(second, "cause"), "cache_warm");
    assert_eq!(field_num(second, "count"), 1);

    let counted: u64 = ranked.iter().map(|edge| field_num(edge, "count")).sum();
    assert_eq!(
        counted,
        field_num(&receipt, "offered"),
        "edge counts must sum to the offered rows"
    );
}

/// A pair seen exactly once is named `low` confidence, and the invalid rows
/// around it are accounted as skipped rather than silently dropped.
#[test]
fn single_occurrence_is_named_low_confidence() {
    let rows = vec![
        obs("merge", "green", 42),
        obs("", "green", 43),
        obs("merge", "merge", 44),
    ];
    let receipt = run(&args(&rows)).expect("discovery must produce a receipt");

    assert_eq!(field_str(&receipt, "status"), "candidates_ranked");
    assert_eq!(field_num(&receipt, "observed_n"), 3);
    assert_eq!(field_num(&receipt, "offered"), 1);
    assert_eq!(field_num(&receipt, "skipped"), 2);
    assert_eq!(field_num(&receipt, "distinct_edges"), 1);

    let ranked = edges(&receipt);
    assert_eq!(ranked.len(), 1);
    assert_eq!(field_str(&ranked[0], "cause"), "merge");
    assert_eq!(field_str(&ranked[0], "effect"), "green");
    assert_eq!(field_num(&ranked[0], "count"), 1);
    assert_eq!(field_str(&ranked[0], "confidence"), "low");
    assert_eq!(field_num(&ranked[0], "share_milli"), 1_000);
    assert_eq!(field_num(&ranked[0], "first_at_ms"), 42);
    assert_eq!(field_num(&ranked[0], "last_at_ms"), 42);
}

/// Empty input is an honest `no_data` receipt: zero denominators, no
/// fabricated edges, and the report-only caveat still present.
#[test]
fn empty_input_is_honest_no_data() {
    let via_run = run(&args(&[])).expect("an empty history still produces a receipt");
    let direct = discover(&[]);
    assert_eq!(
        via_run, direct,
        "run and discover must agree on empty input"
    );

    for receipt in [&via_run, &direct] {
        assert_eq!(field_str(receipt, "kind"), "causal_discovery");
        assert_eq!(field_str(receipt, "status"), "no_data");
        assert!(field_bool(receipt, "report_only"));
        assert_eq!(field_num(receipt, "observed_n"), 0);
        assert_eq!(field_num(receipt, "offered"), 0);
        assert_eq!(field_num(receipt, "skipped"), 0);
        assert_eq!(field_num(receipt, "distinct_edges"), 0);
        assert!(edges(receipt).is_empty(), "empty input fabricates no edges");
        assert!(
            field_str(receipt, "note").contains("no candidate edges"),
            "the receipt must name the absence: {:?}",
            field_str(receipt, "note")
        );
    }
}
