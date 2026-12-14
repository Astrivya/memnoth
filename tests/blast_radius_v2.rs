//! Wave-6 F152 — receipt tests for the evidence-gated blast-radius kernel.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified by this suite.

#[allow(dead_code)]
#[path = "../src/blast_radius_v2.rs"]
mod blast_radius_v2;

use blast_radius_v2::{Value, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing field {key} in {value:?}"))
}

fn as_arr(value: &Value) -> &[Value] {
    value
        .as_arr()
        .unwrap_or_else(|| panic!("expected array, got {value:?}"))
}

fn as_str(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("expected string, got {value:?}"))
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(n) => *n,
        other => panic!("expected number, got {other:?}"),
    }
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        other => panic!("expected boolean, got {other:?}"),
    }
}

fn edge(id: &str, source: &str, target: &str, kind: &str, evidence: &str) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), Value::Str(id.to_owned())),
        ("source".to_owned(), Value::Str(source.to_owned())),
        ("target".to_owned(), Value::Str(target.to_owned())),
        ("kind".to_owned(), Value::Str(kind.to_owned())),
        ("evidence".to_owned(), Value::Str(evidence.to_owned())),
    ])
}

fn input(target: &str, depth: u64, edges: Vec<Value>) -> Value {
    Value::Obj(vec![
        ("target".to_owned(), Value::Str(target.to_owned())),
        ("depth".to_owned(), Value::Num(depth)),
        ("edges".to_owned(), Value::Arr(edges)),
    ])
}

fn node(path: &Value) -> &str {
    as_str(field(path, "node"))
}

#[test]
fn evidenced_typed_edges_yield_witnessed_paths() {
    let result = run(&input(
        "sym",
        2,
        vec![
            edge("e1", "a", "sym", "calls", "src/a.rs:10"),
            edge("e2", "b", "a", "mentions", "src/b.rs:20"),
        ],
    ))
    .expect("evidenced typed edges must produce an answer");

    assert_eq!(as_str(field(&result, "schema")), "mn-blast-radius-v2/1");
    assert_eq!(as_str(field(&result, "status")), "resolved");
    assert_eq!(as_str(field(&result, "precision")), "likely");
    let paths = as_arr(field(&result, "paths"));
    assert_eq!(paths.len(), 2);
    assert!(paths.iter().any(|p| node(p) == "a"
        && as_str(field(p, "class")) == "exact"
        && as_arr(field(p, "witness")).len() == 1));
    assert!(paths.iter().any(|p| node(p) == "b"
        && as_str(field(p, "class")) == "likely"
        && as_arr(field(p, "witness")).len() == 2));
    assert!(as_arr(field(&result, "refused")).is_empty());
    assert_eq!(as_num(field(field(&result, "counts"), "reached")), 2);
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
    assert!(as_bool(field(
        field(&result, "invariant"),
        "no_fabricated_edges"
    )));
}

#[test]
fn unevidenced_and_untyped_edges_are_refused_by_name() {
    let result = run(&input(
        "sym",
        1,
        vec![
            edge("e1", "real", "sym", "calls", "src/real.rs:1"),
            edge("e2", "ghost", "sym", "calls", ""),
            edge("e3", "weird", "sym", "speculates", "src/weird.rs:3"),
        ],
    ))
    .expect("unusable edges still produce an answer with named refusals");

    let refused = as_arr(field(&result, "refused"));
    assert_eq!(refused.len(), 2);
    let reasons: Vec<(&str, &str)> = refused
        .iter()
        .map(|r| (as_str(field(r, "id")), as_str(field(r, "reason"))))
        .collect();
    assert!(reasons.contains(&("e2", "no_evidence")));
    assert!(reasons.contains(&("e3", "unknown_kind")));
    let paths = as_arr(field(&result, "paths"));
    assert_eq!(paths.len(), 1);
    assert_eq!(node(&paths[0]), "real");
    assert!(
        !paths
            .iter()
            .any(|p| node(p) == "ghost" || node(p) == "weird")
    );
    assert!(as_bool(field(
        field(&result, "invariant"),
        "no_fabricated_edges"
    )));
    assert!(
        run(&Value::Obj(vec![(
            "target".to_owned(),
            Value::Str("sym".to_owned())
        )]))
        .is_err()
    );
}

#[test]
fn no_edges_is_an_empty_answer_not_an_invented_dependency() {
    let result = run(&input("sym", 3, Vec::new()))
        .expect("an empty edge set is well-formed and must produce an answer");

    assert_eq!(as_str(field(&result, "status")), "empty");
    assert_eq!(as_str(field(&result, "precision")), "none");
    assert!(as_arr(field(&result, "paths")).is_empty());
    assert_eq!(as_num(field(field(&result, "counts"), "total")), 0);
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
    assert!(as_bool(field(
        field(&result, "invariant"),
        "no_fabricated_edges"
    )));
}
