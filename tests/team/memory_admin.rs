//! F104 — receipt checks for the memory admin pack.
//!
//! Pure, in-process checks: no network, no model, no filesystem. The module is
//! included by path so this test needs no `lib.rs` wiring; the one-line wiring
//! diff is reported separately. Every test reads the receipt returned by
//! `run`, because the receipt is the contract a caller actually sees.

#[path = "../../src/context/memory_admin.rs"]
mod memory_admin;

use memory_admin::{Fact, SCHEMA, quality, run, transition};
use serde_json::{Value, json};

fn fact(id: &str, scope: &str, subscribers: usize) -> Fact {
    Fact::new(id, scope, subscribers)
}

/// The promote path climbs one rung at a time: draft -> reviewed -> promoted,
/// each step applied by `transition` and echoed in the `run` receipt, and a
/// demotion steps back down the same ladder.
#[test]
fn receipt_promote_path_is_valid() {
    let mut f = fact("f1", "draft", 3);
    assert!(
        transition(&mut f, "reviewed"),
        "draft -> reviewed must apply"
    );
    assert_eq!(f.scope, "reviewed");
    assert!(
        transition(&mut f, "promoted"),
        "reviewed -> promoted must apply"
    );
    assert_eq!(f.scope, "promoted");
    assert!(transition(&mut f, "reviewed"), "demote one rung must apply");
    assert_eq!(f.scope, "reviewed");

    let receipt = run(&json!({
        "facts": [
            {"id": "f1", "scope": "draft", "subscribers": 3},
            {"id": "f2", "scope": "draft", "subscribers": 1},
        ],
        "transitions": [
            {"id": "f1", "to": "reviewed"},
            {"id": "f1", "to": "promoted"},
        ],
    }))
    .expect("promote path must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["transitions"][0]["applied"], json!(true));
    assert_eq!(receipt["transitions"][0]["from"], json!("draft"));
    assert_eq!(receipt["transitions"][1]["applied"], json!(true));
    assert_eq!(receipt["transitions"][1]["to"], json!("promoted"));
    assert_eq!(receipt["facts"][0]["scope"], json!("promoted"));
    assert_eq!(receipt["promoted"], json!(1));
    assert_eq!(receipt["total"], json!(2));

    let receipt = run(&json!({
        "fact": {"id": "f1", "scope": "reviewed", "subscribers": 3},
        "to": "promoted",
    }))
    .expect("single promote must produce a receipt");
    assert_eq!(receipt["applied"], json!(true));
    assert_eq!(receipt["from"], json!("reviewed"));
    assert_eq!(receipt["fact"]["scope"], json!("promoted"));

    // The JSON-string convenience entry point yields the very same receipt.
    let from_text = memory_admin::run_json(
        &json!({"fact": {"id": "f1", "scope": "reviewed", "subscribers": 3}, "to": "promoted"})
            .to_string(),
    )
    .expect("run_json receipt");
    assert_eq!(from_text, receipt);
}

/// A jump over a rung is refused, not applied: draft -> promoted and
/// promoted -> draft both leave the fact untouched, and the receipt says the
/// transition was not applied while still naming the fact.
#[test]
fn receipt_illegal_jump_is_refused() {
    let mut f = fact("f1", "draft", 2);
    assert!(
        !transition(&mut f, "promoted"),
        "draft -> promoted must be refused"
    );
    assert_eq!(f.scope, "draft", "refused jump must not mutate the fact");

    let mut g = fact("f2", "promoted", 2);
    assert!(
        !transition(&mut g, "draft"),
        "promoted -> draft must be refused"
    );
    assert_eq!(g.scope, "promoted");
    assert!(
        !transition(&mut g, "everywhere"),
        "unknown target must be refused"
    );
    assert_eq!(g.scope, "promoted");

    let receipt = run(&json!({
        "facts": [{"id": "f1", "scope": "draft", "subscribers": 2}],
        "transitions": [{"id": "f1", "to": "promoted"}],
    }))
    .expect("a refused jump is a receipt, not an error");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["transitions"][0]["applied"], json!(false));
    assert_eq!(receipt["transitions"][0]["from"], json!("draft"));
    assert_eq!(receipt["facts"][0]["scope"], json!("draft"));
    assert_eq!(receipt["promoted"], json!(0));
    assert_eq!(receipt["fraction"], json!(0.0));

    let single = run(&json!({
        "fact": {"id": "f1", "scope": "draft", "subscribers": 2},
        "to": "promoted",
    }))
    .expect("single refused jump receipt");
    assert_eq!(single["applied"], json!(false));
    assert_eq!(single["fact"]["id"], json!("f1"));
    assert_eq!(single["fact"]["scope"], json!("draft"));
}

/// The quality denominator is honest: it counts every fact, not only the
/// promoted ones. Two promoted among four reads 0.5 with total 4, and an
/// empty slice reports total 0 with fraction 0.0 rather than a claim over
/// nothing. Subscription totals ride along unweighted.
#[test]
fn receipt_quality_denominator_is_honest() {
    let facts = vec![
        fact("a", "promoted", 5),
        fact("b", "promoted", 2),
        fact("c", "reviewed", 4),
        fact("d", "draft", 1),
    ];
    let receipt = quality(&facts);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["total"], json!(4));
    assert_eq!(receipt["promoted"], json!(2));
    assert_eq!(receipt["fraction"], json!(0.5));
    assert_eq!(receipt["subscribers"], json!(12));
    assert_eq!(receipt["promoted_subscribers"], json!(7));

    let empty = quality(&[]);
    assert_eq!(empty["total"], json!(0));
    assert_eq!(empty["promoted"], json!(0));
    assert_eq!(empty["fraction"], json!(0.0));

    let via_run: Value = run(&json!({
        "facts": [
            {"id": "a", "scope": "promoted", "subscribers": 5},
            {"id": "b", "scope": "promoted", "subscribers": 2},
            {"id": "c", "scope": "reviewed", "subscribers": 4},
            {"id": "d", "scope": "draft", "subscribers": 1},
        ],
    }))
    .expect("quality receipt");
    // `run` adds the echoed facts and applied transitions around the same
    // quality core; the scored fields must agree exactly.
    for key in [
        "schema",
        "total",
        "promoted",
        "fraction",
        "subscribers",
        "promoted_subscribers",
    ] {
        assert_eq!(via_run[key], receipt[key], "field {key:?}");
    }
    assert_eq!(via_run["transitions"], json!([]));
}
