//! Wave-6 F87 — executing receipt tests for synthetic teammate personas.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing file is modified.
//! Every case reads a receipt, because the receipt is what a caller sees.

#[allow(dead_code)]
#[path = "../src/teammate_persona.rs"]
mod teammate_persona;

use teammate_persona::{Card, SCHEMA, Value, cards, run};

fn f<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing field {key}"))
}

fn card(label: &str, role: &str, synthetic: bool) -> Card {
    Card {
        label: label.to_owned(),
        role: role.to_owned(),
        synthetic,
    }
}

fn card_value(card: &Card) -> Value {
    Value::Obj(vec![
        ("label".to_owned(), Value::Str(card.label.clone())),
        ("role".to_owned(), Value::Str(card.role.clone())),
        ("synthetic".to_owned(), Value::Bool(card.synthetic)),
    ])
}

#[test]
fn pass_admits_only_stamped_synthetic_cards() {
    let reviewer = card("reviewer", "reviews proposals", true);
    let writer = card("writer", "drafts notes", true);
    let expected = vec![reviewer.clone(), writer.clone()];
    let receipt = run(&Value::Obj(vec![(
        "cards".to_owned(),
        Value::Arr(expected.iter().map(card_value).collect()),
    )]))
    .expect("explicitly synthetic cards are admitted");

    assert_eq!(f(&receipt, "schema").as_str(), Some(SCHEMA));
    assert_eq!(f(&receipt, "card_count").as_u64(), Some(2));
    assert_eq!(f(&receipt, "synthetic_count").as_u64(), Some(2));
    assert_eq!(receipt, cards(&expected));

    let admitted = f(&receipt, "cards").as_array().expect("card list");
    assert_eq!(admitted.len(), 2);
    for (row, source) in admitted.iter().zip(&expected) {
        assert_eq!(f(row, "kind").as_str(), Some("synthetic"));
        assert_eq!(f(row, "synthetic").as_bool(), Some(true));
        let rendered = f(row, "card").as_str().expect("rendered card");
        assert!(rendered.contains("synthetic"), "card is stamped synthetic");
        assert!(rendered.contains(&source.label));
        assert!(rendered.contains(&source.role));
    }
    // The bare-array spelling agrees.
    assert_eq!(
        run(&Value::Arr(expected.iter().map(card_value).collect())).expect("bare array"),
        receipt
    );
}

#[test]
fn named_refusal_halts_on_impersonation() {
    let not_marked = card("reviewer", "reviews proposals", false);
    let err = run(&Value::Obj(vec![(
        "cards".to_owned(),
        Value::Arr(vec![card_value(&not_marked)]),
    )]))
    .expect_err("a card not marked synthetic must halt");
    assert!(
        err.message().contains("impersonation halt"),
        "{}",
        err.message()
    );
    assert!(err.message().contains("synthetic"), "{}", err.message());

    // A missing flag reads as false and halts too — never silently admitted.
    let missing_flag = Value::Obj(vec![
        ("label".to_owned(), Value::Str("reviewer".to_owned())),
        (
            "role".to_owned(),
            Value::Str("reviews proposals".to_owned()),
        ),
    ]);
    let err = run(&Value::Arr(vec![missing_flag])).expect_err("missing flag halts");
    assert!(
        err.message().contains("impersonation halt"),
        "{}",
        err.message()
    );

    // An explicitly synthetic card with an empty label also halts.
    let empty_label = card("", "reviews proposals", true);
    let err =
        run(&Value::Arr(vec![card_value(&empty_label)])).expect_err("an empty label must halt");
    assert!(
        err.message().contains("impersonation halt"),
        "{}",
        err.message()
    );
    assert!(err.message().contains("empty label"), "{}", err.message());
}

#[test]
fn honest_empty_no_cards() {
    let receipt = run(&Value::Obj(vec![(
        "cards".to_owned(),
        Value::Arr(Vec::new()),
    )]))
    .expect("no cards is an honest empty, not an error");
    assert_eq!(f(&receipt, "schema").as_str(), Some(SCHEMA));
    assert_eq!(f(&receipt, "card_count").as_u64(), Some(0));
    assert_eq!(f(&receipt, "synthetic_count").as_u64(), Some(0));
    assert_eq!(f(&receipt, "cards").as_array().map(|a| a.len()), Some(0));
    assert_eq!(run(&Value::Arr(Vec::new())).expect("bare empty"), receipt);
}
