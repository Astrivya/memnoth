//! F23 — receipt tests for the capability auction.
//!
//! The module is included by path so this suite compiles without any `lib.rs`
//! wiring; the exact one-line wiring diff is reported separately for the
//! parent session. Each test inspects the receipt returned by `run`, because
//! the receipt is the contract a caller actually sees.

#[path = "../src/capability_auctions.rs"]
mod capability_auctions;

use capability_auctions::{SCHEMA, bid, run};
use serde_json::{Value, json};

/// The highest amount wins, whichever position it is declared in.
#[test]
fn receipt_highest_bid_wins() {
    let bids = vec![
        ("alpha".to_owned(), 10),
        ("beta".to_owned(), 50),
        ("gamma".to_owned(), 30),
    ];
    assert_eq!(bid(&bids).as_deref(), Some("beta"));

    let receipt = run(&json!({
        "bids": [["alpha", 10], ["beta", 50], ["gamma", 30]]
    }))
    .expect("a well-formed auction must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["winner"], json!("beta"));
    assert_eq!(receipt["amount"], json!(50));
    assert_eq!(receipt["contenders"], json!(3));
    assert_eq!(receipt["tie"], json!(false));
    assert_eq!(receipt["bids"][1]["won"], json!(true));
    assert_eq!(receipt["bids"][0]["won"], json!(false));

    // Object-form rows produce the identical receipt.
    let object_form = run(&json!({
        "bids": [
            {"name": "alpha", "amount": 10},
            {"name": "beta", "amount": 50},
            {"name": "gamma", "amount": 30}
        ]
    }))
    .expect("object-form bids must be accepted");
    assert_eq!(object_form, receipt);
}

/// An equal amount is broken by the smaller bidder name, so declaration order
/// cannot change the winner.
#[test]
fn receipt_tie_is_deterministic() {
    let first = vec![("zeta".to_owned(), 40), ("alpha".to_owned(), 40)];
    let second = vec![("alpha".to_owned(), 40), ("zeta".to_owned(), 40)];
    assert_eq!(bid(&first), bid(&second));
    assert_eq!(bid(&first).as_deref(), Some("alpha"));

    let forward = run(&json!({"bids": [["zeta", 40], ["alpha", 40]]}))
        .expect("first tied auction must produce a receipt");
    let reversed = run(&json!({"bids": [["alpha", 40], ["zeta", 40]]}))
        .expect("reversed tied auction must produce a receipt");
    assert_eq!(forward["winner"], reversed["winner"]);
    assert_eq!(forward["winner"], json!("alpha"));
    assert_eq!(forward["amount"], json!(40));
    assert_eq!(forward["tie"], json!(true));

    let explanation = forward["explanation"]
        .as_str()
        .expect("explanation is a string");
    assert!(
        explanation.contains("alpha"),
        "the receipt must name the deciding winner: {explanation}"
    );
}

/// An empty auction has no winner and says so in its receipt.
#[test]
fn receipt_empty_auction_has_no_winner() {
    assert_eq!(bid(&[]), None);

    let receipt = run(&json!({"bids": []})).expect("an empty auction is valid");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["winner"], Value::Null);
    assert_eq!(receipt["amount"], Value::Null);
    assert_eq!(receipt["contenders"], json!(0));
    assert_eq!(receipt["tie"], json!(false));
    assert_eq!(receipt["bids"].as_array().map(Vec::len), Some(0));

    // Missing and null `bids` are the same empty auction.
    assert_eq!(run(&json!({})).expect("missing bids"), receipt);
    assert_eq!(run(&json!({"bids": null})).expect("null bids"), receipt);
}
