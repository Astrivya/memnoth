//! F122 - receipt tests for the integrations importer core.
//!
//! Three guarantees: a supported dry run reconciles (offered partitions
//! into imported, quarantined and skipped, and every skip is named); an
//! unsupported connector states `NOT_SUPPORTED` and imports nothing; a
//! secret-shaped item is quarantined without its value reaching the
//! receipt. The module is included by path so these tests compile with a
//! plain `rustc --test` as well as under `cargo test`. Connector names
//! here are invented input data, not real sources.

#[allow(dead_code)]
#[path = "../src/integrations.rs"]
mod integrations;

use integrations::{Connector, VERDICT_NOT_SUPPORTED, Value, dry_run, run};

fn num(value: &Value, key: &str) -> i64 {
    match value.get(key) {
        Some(Value::Num(n)) => *n,
        other => panic!("receipt field '{}' must be a number, got {:?}", key, other),
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    match value.get(key) {
        Some(Value::Str(s)) => s,
        other => panic!("receipt field '{}' must be a string, got {:?}", key, other),
    }
}

fn flag(value: &Value, key: &str) -> bool {
    match value.get(key) {
        Some(Value::Bool(b)) => *b,
        other => panic!("receipt field '{}' must be a boolean, got {:?}", key, other),
    }
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    match value.get(key) {
        Some(Value::Arr(rows)) => rows,
        other => panic!("receipt field '{}' must be an array, got {:?}", key, other),
    }
}

fn array_contains(value: &Value, key: &str, needle: &str) -> bool {
    array(value, key)
        .iter()
        .any(|row| matches!(row, Value::Str(s) if s == needle))
}

/// A `run` input object carrying one connector and its offered items.
fn run_input(name: &str, supported: bool, items: &[&str]) -> Value {
    Value::Obj(vec![
        (
            "connector".to_owned(),
            Value::Obj(vec![
                ("name".to_owned(), Value::Str(name.to_owned())),
                ("supported".to_owned(), Value::Bool(supported)),
            ]),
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
    ])
}

#[test]
fn supported_dry_run_reconciles_and_names_every_skip() {
    let connector = Connector {
        name: "source-a".to_owned(),
        supported: true,
    };
    let items: Vec<String> = ["alpha", "beta", "alpha", "  "]
        .iter()
        .map(|item| item.to_string())
        .collect();

    let receipt = dry_run(&connector, &items);
    assert_eq!(text(&receipt, "connector"), "source-a");
    assert!(flag(&receipt, "supported"));
    assert_eq!(num(&receipt, "offered"), 4);
    assert_eq!(num(&receipt, "imported"), 2);
    assert_eq!(num(&receipt, "would_import"), 2);
    assert_eq!(num(&receipt, "quarantined"), 0);
    assert_eq!(num(&receipt, "skipped"), 2);
    assert_eq!(num(&receipt, "loss"), 2);
    assert!(flag(&receipt, "reconciles"));
    assert_eq!(
        num(&receipt, "offered"),
        num(&receipt, "imported") + num(&receipt, "quarantined") + num(&receipt, "skipped")
    );
    // The duplicate is named by value, the blank item by index: no skip is
    // anonymous, and the loss ledger holds exactly the lost items.
    assert!(array_contains(&receipt, "imported_items", "alpha"));
    assert!(array_contains(&receipt, "imported_items", "beta"));
    assert!(array_contains(&receipt, "skipped_items", "alpha"));
    assert!(array_contains(&receipt, "skipped_items", "items[3]"));
    assert_eq!(
        array(&receipt, "loss_ledger").len() as i64,
        num(&receipt, "loss")
    );

    // The CLI-shaped entry point returns the same receipt from JSON data.
    let via_run = run(&run_input(
        "source-a",
        true,
        &["alpha", "beta", "alpha", "  "],
    ))
    .expect("a supported connector dry-runs through run");
    assert_eq!(num(&via_run, "offered"), 4);
    assert_eq!(num(&via_run, "imported"), 2);
    assert!(flag(&via_run, "reconciles"));
}

#[test]
fn unsupported_connector_states_not_supported_and_imports_nothing() {
    let connector = Connector {
        name: "source-b".to_owned(),
        supported: false,
    };
    let items: Vec<String> = ["alpha", "beta", "gamma"]
        .iter()
        .map(|item| item.to_string())
        .collect();

    let receipt = dry_run(&connector, &items);
    assert_eq!(text(&receipt, "verdict"), VERDICT_NOT_SUPPORTED);
    assert!(!flag(&receipt, "supported"));
    assert_eq!(num(&receipt, "offered"), 3);
    assert_eq!(num(&receipt, "imported"), 0);
    assert_eq!(num(&receipt, "would_import"), 0);
    assert_eq!(num(&receipt, "quarantined"), 0);
    assert_eq!(num(&receipt, "skipped"), 3);
    assert_eq!(num(&receipt, "loss"), 3);
    assert!(flag(&receipt, "reconciles"));
    assert!(array(&receipt, "imported_items").is_empty());
    assert_eq!(array(&receipt, "loss_ledger").len(), 3);
    // Nothing was imported, assumed, or even copied out: no offered value
    // appears anywhere in the receipt.
    let rendered = receipt.to_json_string();
    for value in ["alpha", "beta", "gamma"] {
        assert!(
            !rendered.contains(&format!("\"{}\"", value)),
            "unsupported receipt must not carry offered value {:?}: {}",
            value,
            rendered
        );
    }
    assert!(
        rendered.contains("not-supported"),
        "the loss ledger must state why: {}",
        rendered
    );

    let via_run = run(&run_input("source-b", false, &["alpha", "beta", "gamma"]))
        .expect("an unsupported connector still receipts through run");
    assert_eq!(text(&via_run, "verdict"), VERDICT_NOT_SUPPORTED);
    assert_eq!(num(&via_run, "imported"), 0);
}

#[test]
fn secret_shaped_item_is_quarantined_without_its_value() {
    let canary = "api_key=sk-synthetic-canary-value-1234567890";
    let connector = Connector {
        name: "source-a".to_owned(),
        supported: true,
    };
    let items: Vec<String> = vec![
        "visible-one".to_owned(),
        canary.to_owned(),
        "visible-two".to_owned(),
    ];

    let receipt = dry_run(&connector, &items);
    assert_eq!(num(&receipt, "offered"), 3);
    assert_eq!(num(&receipt, "imported"), 2);
    assert_eq!(num(&receipt, "quarantined"), 1);
    assert_eq!(num(&receipt, "skipped"), 0);
    assert_eq!(num(&receipt, "loss"), 1);
    assert!(flag(&receipt, "reconciles"));

    // The value - and the credential-looking tail after the prefix - must
    // not appear anywhere in the receipt; only pattern names survive.
    let rendered = receipt.to_json_string();
    assert!(
        !rendered.contains(canary),
        "the secret value leaked into the receipt: {}",
        rendered
    );
    assert!(
        !rendered.contains("canary-value-1234567890"),
        "the secret tail leaked into the receipt: {}",
        rendered
    );
    let quarantined = array(&receipt, "quarantined_items");
    assert_eq!(quarantined.len(), 1);
    assert_eq!(num(&quarantined[0], "index"), 1);
    let patterns = array(&quarantined[0], "patterns");
    assert!(
        !patterns.is_empty(),
        "a quarantined item must name its secret patterns"
    );
    assert!(array_contains(&receipt, "imported_items", "visible-one"));
    assert!(array_contains(&receipt, "imported_items", "visible-two"));
    assert_eq!(array(&receipt, "loss_ledger").len(), 1);
    assert_eq!(
        text(&array(&receipt, "loss_ledger")[0], "reason"),
        "secret-shaped"
    );
}
