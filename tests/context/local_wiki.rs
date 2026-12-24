//! F97 — receipt tests for the local wiki publish gate.
//!
//! The module is included by path so these tests compile with a plain `rustc
//! --test` as well as under `cargo test`. No existing crate file is modified.

#[allow(dead_code)]
#[path = "../../src/context/local_wiki.rs"]
mod local_wiki;

use local_wiki::{Page, Value, publish, run};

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
        _ => panic!("expected boolean, got {value:?}"),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(n) => *n,
        _ => panic!("expected number, got {value:?}"),
    }
}

fn paths(value: &Value) -> Vec<&str> {
    as_arr(value)
        .iter()
        .map(|page| as_str(field(page, "path")))
        .collect()
}

fn receipt_for<'a>(report: &'a Value, path: &str) -> &'a Value {
    as_arr(field(report, "receipts"))
        .iter()
        .find(|receipt| as_str(field(receipt, "path")) == path)
        .unwrap_or_else(|| panic!("no receipt for {path}"))
}

fn page_input(path: &str, cited: bool, accepted: bool) -> Value {
    Value::Obj(vec![
        ("path".to_owned(), Value::Str(path.to_owned())),
        ("cited".to_owned(), Value::Bool(cited)),
        ("accepted".to_owned(), Value::Bool(accepted)),
    ])
}

#[test]
fn cited_and_accepted_page_is_accepted_into_the_wiki() {
    let pages = vec![
        Page::new("wiki/guide.md", true, true),
        Page::new("wiki/runbook.md", true, true),
    ];

    let report = publish(&pages);

    assert_eq!(
        paths(field(&report, "accepted")),
        pages.iter().map(|p| p.path.as_str()).collect::<Vec<_>>()
    );
    assert!(as_arr(field(&report, "draft")).is_empty());
    for page in &pages {
        let receipt = receipt_for(&report, &page.path);
        assert_eq!(as_str(field(receipt, "decision")), "accepted");
        assert_eq!(as_str(field(receipt, "reason")), "cited_and_accepted");
    }
    assert!(as_bool(field(
        field(&report, "invariant"),
        "accepted_are_cited"
    )));
    assert_eq!(as_num(field(field(&report, "counts"), "accepted")), 2);
}

#[test]
fn uncited_page_stays_draft_and_is_named() {
    // The accepted flag cannot rescue an uncited page: it stays a draft and
    // is named in the report with the reason it was held back.
    let pages = vec![
        Page::new("wiki/guide.md", true, true),
        Page::new("wiki/orphan.md", false, true),
    ];

    let report = publish(&pages);

    assert_eq!(paths(field(&report, "accepted")), vec!["wiki/guide.md"]);
    assert_eq!(paths(field(&report, "draft")), vec!["wiki/orphan.md"]);
    let receipt = receipt_for(&report, "wiki/orphan.md");
    assert_eq!(as_str(field(receipt, "decision")), "draft");
    assert_eq!(as_str(field(receipt, "reason")), "uncited");
    assert!(
        report.to_json_string().contains("wiki/orphan.md"),
        "the draft is named in the report"
    );
}

#[test]
fn counts_reconcile_across_accepted_draft_and_receipts() {
    let input = Value::Obj(vec![(
        "pages".to_owned(),
        Value::Arr(vec![
            page_input("wiki/guide.md", true, true),
            page_input("wiki/runbook.md", true, true),
            page_input("wiki/orphan.md", false, true),
            page_input("wiki/pending.md", true, false),
        ]),
    )]);

    let report = run(&input).expect("well-formed page set");

    assert_eq!(as_str(field(&report, "schema")), local_wiki::SCHEMA);
    assert_eq!(
        paths(field(&report, "accepted")),
        vec!["wiki/guide.md", "wiki/runbook.md"]
    );
    assert_eq!(
        paths(field(&report, "draft")),
        vec!["wiki/orphan.md", "wiki/pending.md"]
    );
    assert_eq!(
        as_str(field(receipt_for(&report, "wiki/pending.md"), "reason")),
        "not_accepted"
    );

    let counts = field(&report, "counts");
    let total = as_num(field(counts, "total"));
    let accepted = as_num(field(counts, "accepted"));
    let draft = as_num(field(counts, "draft"));
    assert_eq!((total, accepted, draft), (4, 2, 2));
    assert_eq!(accepted + draft, total);
    assert_eq!(as_arr(field(&report, "receipts")).len() as u64, total);
    assert!(as_bool(field(
        field(&report, "invariant"),
        "counts_reconcile"
    )));
    assert!(as_bool(field(
        field(&report, "invariant"),
        "accepted_are_cited"
    )));

    // Malformed documents fail closed instead of guessing at a page set.
    let dupes = Value::Obj(vec![(
        "pages".to_owned(),
        Value::Arr(vec![
            page_input("wiki/guide.md", true, true),
            page_input("wiki/guide.md", true, true),
        ]),
    )]);
    assert!(run(&dupes).is_err(), "a duplicated path is ambiguous");
    assert!(
        run(&Value::Obj(vec![])).is_err(),
        "a missing pages array fails"
    );
}
