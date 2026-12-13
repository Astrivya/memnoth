//! Focused receipt tests for dead-code resurrection (F20).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `dead_resurrection` is exported from the library,
//! this file can switch to `use memnoth::dead_resurrection::…` without changing
//! a test body. Every test reads the receipt returned by `run`, because the
//! receipt is the contract a caller actually sees.

#[path = "../src/dead_resurrection.rs"]
mod dead_resurrection;

use dead_resurrection::{SCHEMA, accept, run, stage};
use serde_json::{Value, json};

/// A staged dead symbol is a proposal, not a revival: it stays non-live.
#[test]
fn staged_dead_symbol_is_not_live() {
    let receipt = run(&json!({ "op": "stage", "symbols": ["dead_fn"] }))
        .expect("staging a dead symbol must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["op"], json!("stage"));
    assert_eq!(receipt["count"], json!(1));
    assert_eq!(receipt["live"], json!(false));
    assert_eq!(receipt["auto_revived"], json!(false));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("never revives"))
    );

    let proposal = &receipt["proposals"][0];
    assert_eq!(proposal["symbol"], json!("dead_fn"));
    assert_eq!(proposal["owner"], json!(dead_resurrection::DEFAULT_OWNER));
    assert_eq!(proposal["staged"], json!(true));
    assert_eq!(proposal["live"], json!(false));
    assert_eq!(proposal["state"], json!("staged"));

    // Staging the same symbols directly yields the identical receipt.
    assert_eq!(receipt, stage(&["dead_fn".to_string()]));
}

/// The owner of a staged proposal can revive it, and the receipt says so.
#[test]
fn owner_accept_revives_staged_symbol() {
    let staged = vec!["alice:dead_fn".to_string()];
    assert!(accept(&staged, "alice"), "the owner must be able to accept");

    let receipt = run(&json!({ "op": "accept", "staged": staged, "name": "alice" }))
        .expect("an owner accept must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["op"], json!("accept"));
    assert_eq!(receipt["name"], json!("alice"));
    assert_eq!(receipt["accepted"], json!(true));
    assert_eq!(receipt["revived"], json!(true));
    assert_eq!(receipt["live"], json!(true));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("revived and live"))
    );
}

/// A requester who owns none of the staged proposals is refused.
#[test]
fn unknown_owner_is_refused() {
    let staged = vec!["alice:dead_fn".to_string()];
    assert!(!accept(&staged, "bob"), "a stranger must be refused");

    let receipt = run(&json!({ "op": "accept", "staged": staged, "name": "bob" }))
        .expect("a refused accept still produces a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["accepted"], json!(false));
    assert_eq!(receipt["revived"], json!(false));
    assert_eq!(receipt["live"], json!(false));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("refused"))
    );

    // Malformed input is refused too, never mistaken for an empty acceptance.
    let bad: Value = json!({ "op": "accept", "staged": "alice:dead_fn", "name": "bob" });
    assert!(run(&bad).is_err(), "a non-array 'staged' must be an error");
}
