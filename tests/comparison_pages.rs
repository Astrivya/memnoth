//! HA-50 receipts for the comparison pages engine core.
//!
//! The module is included by source path, so these tests compile with a
//! plain `rustc --test` before — and independently of — the
//! `pub mod comparison_pages;` line in `lib.rs`. Three receipts:
//! 1. dated rows are rendered with their evidence date string as given,
//!    losing rows included;
//! 2. an undated row is named as a gap by topic and is not rendered as
//!    fact — its winner, loser and evidence are withheld;
//! 3. an empty input is honest: empty lists, zero counts, no invented
//!    rows.

#[allow(dead_code)]
#[path = "../src/comparison_pages.rs"]
mod comparison_pages;

use comparison_pages::{Row, SCHEMA, Value, page, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{key}' in {:?}", value)),
        _ => panic!("expected an object, got {:?}", value),
    }
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(text) => text,
        _ => panic!("expected a string, got {:?}", value),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(number) => *number,
        _ => panic!("expected a number, got {:?}", value),
    }
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        _ => panic!("expected a boolean, got {:?}", value),
    }
}

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {:?}", value),
    }
}

fn has_field(value: &Value, key: &str) -> bool {
    match value {
        Value::Obj(fields) => fields.iter().any(|(name, _)| name == key),
        _ => false,
    }
}

fn topics(value: &Value) -> Vec<&str> {
    as_arr(value)
        .iter()
        .map(|row| as_str(field(row, "topic")))
        .collect()
}

fn row(topic: &str, winner: &str, loser: &str, evidence: &str, dated: bool) -> Row {
    Row {
        topic: topic.to_owned(),
        winner: winner.to_owned(),
        loser: loser.to_owned(),
        evidence: evidence.to_owned(),
        dated,
    }
}

fn wire_row(topic: &str, winner: &str, loser: &str, evidence: &str, dated: bool) -> Value {
    Value::Obj(vec![
        ("topic".to_owned(), Value::Str(topic.to_owned())),
        ("winner".to_owned(), Value::Str(winner.to_owned())),
        ("loser".to_owned(), Value::Str(loser.to_owned())),
        ("evidence".to_owned(), Value::Str(evidence.to_owned())),
        ("dated".to_owned(), Value::Bool(dated)),
    ])
}

#[test]
fn dated_rows_rendered_with_evidence_as_given() {
    let rows = vec![
        row("local graph queries", "alpha", "beta", "2026-11-02", true),
        // A losing row for alpha: rendered on the same terms, not dropped.
        row("offline vault backup", "beta", "alpha", "2026-10-17", true),
    ];
    let receipt = page(&rows);

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-comparison-pages/1");
    assert_eq!(as_str(field(&receipt, "basis")), "dated-evidence");

    let rendered = as_arr(field(&receipt, "rows"));
    assert_eq!(rendered.len(), 2);
    assert_eq!(
        topics(field(&receipt, "rows")),
        ["local graph queries", "offline vault backup"]
    );
    assert_eq!(as_str(field(&rendered[0], "winner")), "alpha");
    assert_eq!(as_str(field(&rendered[0], "loser")), "beta");
    assert_eq!(as_str(field(&rendered[0], "evidence")), "2026-11-02");
    assert!(as_bool(field(&rendered[0], "dated")));
    assert_eq!(as_str(field(&rendered[1], "winner")), "beta");
    assert_eq!(as_str(field(&rendered[1], "loser")), "alpha");
    assert_eq!(as_str(field(&rendered[1], "evidence")), "2026-10-17");
    assert!(as_bool(field(&rendered[1], "dated")));

    assert!(as_arr(field(&receipt, "undated_gaps")).is_empty());
    let counts = field(&receipt, "counts");
    assert_eq!(as_num(field(counts, "total")), 2);
    assert_eq!(as_num(field(counts, "rendered")), 2);
    assert_eq!(as_num(field(counts, "undated_gaps")), 0);

    // The wire entry point renders the same dated rows, evidence verbatim.
    let wire = run(&Value::Obj(vec![(
        "rows".to_owned(),
        Value::Arr(vec![
            wire_row("local graph queries", "alpha", "beta", "2026-11-02", true),
            wire_row("offline vault backup", "beta", "alpha", "2026-10-17", true),
        ]),
    )]))
    .expect("comparison page receipt");
    let wire_rendered = as_arr(field(&wire, "rows"));
    assert_eq!(wire_rendered.len(), 2);
    assert_eq!(as_str(field(&wire_rendered[0], "evidence")), "2026-11-02");
    assert_eq!(as_str(field(&wire_rendered[1], "loser")), "alpha");
    assert_eq!(as_str(field(&wire_rendered[1], "evidence")), "2026-10-17");
}

#[test]
fn undated_row_named_as_gap_not_rendered() {
    let rows = vec![
        row("local graph queries", "alpha", "beta", "2026-11-02", true),
        row("sync behaviour", "alpha", "beta", "", false),
    ];
    let receipt = page(&rows);

    // Only the dated row is rendered as fact.
    assert_eq!(topics(field(&receipt, "rows")), ["local graph queries"]);

    // The undated row is named as a gap by topic only: its winner,
    // loser and evidence are withheld, never rendered as fact.
    let gaps = as_arr(field(&receipt, "undated_gaps"));
    assert_eq!(gaps.len(), 1);
    assert_eq!(as_str(field(&gaps[0], "topic")), "sync behaviour");
    assert!(!as_bool(field(&gaps[0], "dated")));
    assert_eq!(as_str(field(&gaps[0], "status")), "undated_gap");
    assert!(!has_field(&gaps[0], "winner"), "gap withholds winner");
    assert!(!has_field(&gaps[0], "loser"), "gap withholds loser");
    assert!(!has_field(&gaps[0], "evidence"), "gap withholds evidence");

    let counts = field(&receipt, "counts");
    assert_eq!(as_num(field(counts, "total")), 2);
    assert_eq!(as_num(field(counts, "rendered")), 1);
    assert_eq!(as_num(field(counts, "undated_gaps")), 1);

    // The wire entry point agrees: dated false stays a gap.
    let wire = run(&Value::Obj(vec![(
        "rows".to_owned(),
        Value::Arr(vec![
            wire_row("local graph queries", "alpha", "beta", "2026-11-02", true),
            wire_row("sync behaviour", "alpha", "beta", "", false),
        ]),
    )]))
    .expect("comparison page receipt");
    assert_eq!(topics(field(&wire, "rows")), ["local graph queries"]);
    assert_eq!(topics(field(&wire, "undated_gaps")), ["sync behaviour"]);
}

#[test]
fn empty_is_honest() {
    let receipt = page(&[]);

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(as_str(field(&receipt, "basis")), "dated-evidence");
    assert!(
        as_arr(field(&receipt, "rows")).is_empty(),
        "no row is fabricated to fill the page"
    );
    assert!(as_arr(field(&receipt, "undated_gaps")).is_empty());
    let counts = field(&receipt, "counts");
    for key in ["total", "rendered", "undated_gaps"] {
        assert_eq!(as_num(field(counts, key)), 0, "{key} count is zero");
    }
    let rendered = receipt.to_json_string();
    assert!(rendered.contains("\"rows\":[]"), "{}", rendered);
    assert!(rendered.contains("\"undated_gaps\":[]"), "{}", rendered);

    // An empty wire object and an explicit empty rows list are the
    // same honest empty page.
    for args in [
        Value::Obj(vec![]),
        Value::Obj(vec![("rows".to_owned(), Value::Arr(vec![]))]),
        Value::Obj(vec![("rows".to_owned(), Value::Null)]),
    ] {
        let wire = run(&args).expect("empty comparison page");
        assert!(as_arr(field(&wire, "rows")).is_empty());
        assert!(as_arr(field(&wire, "undated_gaps")).is_empty());
        assert_eq!(as_num(field(field(&wire, "counts"), "total")), 0);
    }
}
