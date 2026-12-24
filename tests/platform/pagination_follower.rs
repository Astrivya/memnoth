//! MC-30 — receipt tests for the bounded pagination follower.
//!
//! Three guarantees: a clean walk collects everything (de-duplicated); a
//! repeated or non-string cursor stops the walk and is named in the receipt;
//! an item budget stops with the collected prefix and the reason.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified.

// The test exercises the walk; the wire path is compiled here too, so allow
// dead code for the parts this file does not call.
#[allow(dead_code)]
#[path = "../../src/features/pagination_follower.rs"]
mod pagination_follower;

use pagination_follower::{Budgets, Page, Value, follow, run};

/// A page in the typed shape [`follow`] walks.
fn page(cursor: Option<&str>, items: &[&str], next: Option<&str>) -> Page {
    Page::new(
        cursor.map(str::to_owned),
        items.iter().map(|item| item.to_string()).collect(),
        next.map(str::to_owned),
    )
}

/// Budgets generous enough that only the cap under test can stop the walk.
fn generous() -> Budgets {
    Budgets::new(100, 100, 100_000, 30_000)
}

/// The collected items of a receipt.
fn collected(receipt: &Value) -> Vec<String> {
    receipt["items"]
        .as_arr()
        .expect("receipt carries an items array")
        .iter()
        .map(|item| item.as_str().expect("items are strings").to_owned())
        .collect()
}

/// The `reason` of a receipt.
fn reason(receipt: &Value) -> &str {
    receipt["reason"]
        .as_str()
        .expect("receipt carries a reason")
}

#[test]
fn clean_walk_collects_all() {
    // The second page re-offers `b`: first occurrence wins, the duplicate is
    // counted and does not consume budget.
    let pages = vec![
        page(None, &["a", "b"], Some("c1")),
        page(Some("c1"), &["b", "c"], Some("c2")),
        page(Some("c2"), &["d"], None),
    ];

    let receipt = follow(&pages, generous());

    assert_eq!(receipt["schema"], "mn-pagination-follower/1");
    assert_eq!(receipt["complete"], Value::Bool(true));
    assert_eq!(reason(&receipt), "complete");
    assert_eq!(collected(&receipt), ["a", "b", "c", "d"]);
    assert_eq!(receipt["item_count"], Value::Num(4));
    assert_eq!(receipt["pages_walked"], Value::Num(3));
    assert_eq!(receipt["bytes"], Value::Num(4));
    assert_eq!(receipt["duplicates_skipped"], Value::Num(1));
    assert_eq!(receipt["repeat_cursor"], Value::Null);
    assert_eq!(receipt["stopped_at_page"], Value::Null);

    // The same walk through the wire shape [`run`] reads.
    let wire_page = |cursor: Option<&str>, items: &[&str], next: Option<&str>| {
        Value::Obj(vec![
            (
                "cursor".to_owned(),
                cursor.map_or(Value::Null, |c| Value::Str(c.to_owned())),
            ),
            (
                "items".to_owned(),
                Value::Arr(
                    items
                        .iter()
                        .map(|item| Value::Str(item.to_string()))
                        .collect(),
                ),
            ),
            (
                "next".to_owned(),
                next.map_or(Value::Null, |c| Value::Str(c.to_owned())),
            ),
        ])
    };
    let input = Value::Obj(vec![
        (
            "pages".to_owned(),
            Value::Arr(vec![
                wire_page(None, &["a", "b"], Some("c1")),
                wire_page(Some("c1"), &["b", "c"], Some("c2")),
                wire_page(Some("c2"), &["d"], None),
            ]),
        ),
        (
            "budgets".to_owned(),
            Value::Obj(vec![
                ("max_pages".to_owned(), Value::Num(100)),
                ("max_items".to_owned(), Value::Num(100)),
                ("max_bytes".to_owned(), Value::Num(100_000)),
                ("max_time_ms".to_owned(), Value::Num(30_000)),
            ]),
        ),
    ]);

    let receipt = run(&input).expect("clean wire walk");
    assert_eq!(receipt["complete"], Value::Bool(true));
    assert_eq!(reason(&receipt), "complete");
    assert_eq!(collected(&receipt), ["a", "b", "c", "d"]);
    assert_eq!(receipt["duplicates_skipped"], Value::Num(1));
}

#[test]
fn repeat_cursor_stops_named() {
    // The third page was fetched with a cursor already used for the second:
    // following it would loop, so the walk stops before its items and names
    // the cursor.
    let pages = vec![
        page(None, &["a"], Some("c1")),
        page(Some("c1"), &["b"], Some("c2")),
        page(Some("c1"), &["c"], Some("c3")),
    ];

    let receipt = follow(&pages, generous());

    assert_eq!(receipt["complete"], Value::Bool(false));
    assert_eq!(reason(&receipt), "repeat-cursor");
    assert_eq!(receipt["repeat_cursor"], Value::Str("c1".to_owned()));
    assert_eq!(collected(&receipt), ["a", "b"]);
    assert_eq!(receipt["pages_walked"], Value::Num(2));
    assert_eq!(receipt["stopped_at_page"], Value::Num(2));

    // A page whose `next` points back at its own cursor is the same loop.
    let pages = vec![
        page(None, &["x"], Some("loop")),
        page(Some("loop"), &["y"], Some("loop")),
    ];
    let receipt = follow(&pages, generous());
    assert_eq!(reason(&receipt), "repeat-cursor");
    assert_eq!(receipt["repeat_cursor"], Value::Str("loop".to_owned()));
    assert_eq!(collected(&receipt), ["x"]);
    assert_eq!(receipt["stopped_at_page"], Value::Num(1));

    // The empty string is the typed sentinel for a non-string cursor: it is
    // refused by name, on either field, before the page is collected.
    let pages = vec![page(Some(""), &["a"], Some("c1"))];
    let receipt = follow(&pages, generous());
    assert_eq!(reason(&receipt), "non-string-cursor");
    assert_eq!(
        receipt["invalid_cursor_field"],
        Value::Str("cursor".to_owned())
    );
    assert!(collected(&receipt).is_empty());

    let pages = vec![page(None, &["a"], Some(""))];
    let receipt = follow(&pages, generous());
    assert_eq!(reason(&receipt), "non-string-cursor");
    assert_eq!(
        receipt["invalid_cursor_field"],
        Value::Str("next".to_owned())
    );
    assert!(collected(&receipt).is_empty());

    // On the wire, an actual non-string cursor never reaches the walk.
    let input = Value::Obj(vec![(
        "pages".to_owned(),
        Value::Arr(vec![Value::Obj(vec![
            ("cursor".to_owned(), Value::Num(7)),
            (
                "items".to_owned(),
                Value::Arr(vec![Value::Str("a".to_owned())]),
            ),
            ("next".to_owned(), Value::Null),
        ])]),
    )]);
    let error = run(&input).expect_err("a numeric cursor is refused");
    assert!(
        error
            .message()
            .contains("`cursor` on page 0 must be a string"),
        "the refusal names the field: {}",
        error.message()
    );
}

#[test]
fn item_budget_stops_with_collected_prefix() {
    let pages = vec![
        page(None, &["a", "b"], Some("c1")),
        page(Some("c1"), &["c", "d", "e"], None),
    ];
    let budget = Budgets::new(100, 3, 100_000, 30_000);

    let receipt = follow(&pages, budget);

    assert_eq!(receipt["complete"], Value::Bool(false));
    assert_eq!(reason(&receipt), "item-budget");
    assert_eq!(collected(&receipt), ["a", "b", "c"]);
    assert_eq!(receipt["item_count"], Value::Num(3));
    assert_eq!(receipt["pages_walked"], Value::Num(1));
    assert_eq!(receipt["stopped_at_page"], Value::Num(1));
    assert_eq!(
        receipt["budgets"]["max_items"],
        Value::Num(3),
        "the receipt echoes the budget that applied"
    );

    // The byte budget stops the same way, before the item that crosses it.
    let pages = vec![page(None, &["ab", "cd"], None)];
    let budget = Budgets::new(100, 100, 3, 30_000);
    let receipt = follow(&pages, budget);
    assert_eq!(reason(&receipt), "byte-budget");
    assert_eq!(collected(&receipt), ["ab"]);
    assert_eq!(receipt["bytes"], Value::Num(2));
}
