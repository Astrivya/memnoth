//! Wave-6 F97 — receipt tests for the local wiki citation gate.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified by this suite.

#[allow(dead_code)]
#[path = "../src/wiki_citation_gate.rs"]
mod wiki_citation_gate;

use wiki_citation_gate::{Value, run};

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

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        other => panic!("expected boolean, got {other:?}"),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(n) => *n,
        other => panic!("expected number, got {other:?}"),
    }
}

fn strings(items: &[&str]) -> Value {
    Value::Arr(items.iter().map(|s| Value::Str((*s).to_owned())).collect())
}

fn page(path: &str, citations: &[&str]) -> Value {
    Value::Obj(vec![
        ("path".to_owned(), Value::Str(path.to_owned())),
        ("citations".to_owned(), strings(citations)),
    ])
}

fn input(pages: Vec<Value>, committed: &[&str]) -> Value {
    Value::Obj(vec![
        ("pages".to_owned(), Value::Arr(pages)),
        ("committed_files".to_owned(), strings(committed)),
    ])
}

fn paths(value: &Value) -> Vec<&str> {
    as_arr(value)
        .iter()
        .map(|item| as_str(field(item, "path")))
        .collect()
}

#[test]
fn cited_page_with_committed_citations_is_accepted() {
    let result = run(&input(
        vec![page("wiki/guide.md", &["src/lib.rs", "src/main.rs"])],
        &["src/lib.rs", "src/main.rs", "src/other.rs"],
    ))
    .expect("well-formed page set must produce a receipt");

    assert_eq!(as_str(field(&result, "schema")), "mn-wiki-citation-gate/1");
    assert_eq!(as_str(field(&result, "status")), "accepted");
    assert_eq!(paths(field(&result, "accepted")), vec!["wiki/guide.md"]);
    assert!(as_arr(field(&result, "held")).is_empty());
    assert_eq!(as_num(field(field(&result, "counts"), "accepted")), 1);
    assert_eq!(
        as_str(field(&as_arr(field(&result, "receipts"))[0], "reason")),
        "all_citations_committed"
    );
    assert!(result.to_json_string().contains("mn-wiki-citation-gate/1"));
}

#[test]
fn uncommitted_citation_is_a_named_refusal() {
    let result = run(&input(
        vec![page("wiki/guide.md", &["src/lib.rs", "src/ghost.rs"])],
        &["src/lib.rs"],
    ))
    .expect("well-formed page set must produce a receipt");

    assert_eq!(as_str(field(&result, "status")), "held");
    assert!(as_arr(field(&result, "accepted")).is_empty());
    assert_eq!(paths(field(&result, "held")), vec!["wiki/guide.md"]);
    let receipt = &as_arr(field(&result, "receipts"))[0];
    assert_eq!(as_str(field(receipt, "decision")), "held");
    assert_eq!(as_str(field(receipt, "reason")), "citation_not_committed");
    let held = &as_arr(field(&result, "held"))[0];
    assert_eq!(
        as_arr(field(held, "missing_citations")),
        &[Value::Str("src/ghost.rs".to_owned())]
    );
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
}

#[test]
fn no_pages_is_reported_as_empty_not_as_an_acceptance() {
    let result = run(&input(Vec::new(), &[]))
        .expect("an empty page set is well-formed and must produce a receipt");

    assert_eq!(as_str(field(&result, "status")), "empty");
    assert!(as_arr(field(&result, "accepted")).is_empty());
    assert!(as_arr(field(&result, "held")).is_empty());
    assert!(as_arr(field(&result, "receipts")).is_empty());
    let counts = field(&result, "counts");
    assert_eq!(as_num(field(counts, "total")), 0);
    assert_eq!(as_num(field(counts, "accepted")), 0);
    assert!(as_bool(field(
        field(&result, "invariant"),
        "counts_reconcile"
    )));
}
