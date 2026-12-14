//! Focused receipt tests for the classifier auto-review mode core (HA-43).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `auto_review` is exported from the library, this
//! file can switch to `use memnoth::auto_review::…` without changing a test
//! body. Every test reads the receipt returned by `run`, because the receipt
//! is the contract a caller actually sees.

#[path = "../src/auto_review.rs"]
mod auto_review;

use auto_review::{Change, classify, run};
use serde_json::{Value, json};

fn change(path: &str, lines: u64, touches_auth: bool) -> Change {
    Change {
        path: path.to_string(),
        lines,
        touches_auth,
    }
}

/// A small docs-only change set is low risk and may be auto-reviewed.
#[test]
fn small_docs_change_is_low_and_auto_reviewed() {
    let changes = vec![change("docs/guide.md", 12, false)];
    let receipt = classify(&changes);
    assert_eq!(receipt["risk"], json!("low"));
    assert_eq!(receipt["auto_review"], json!(true));
    assert_eq!(receipt["human_review"], json!(false));
    assert_eq!(receipt["verified"], json!(true));
    assert_eq!(receipt["change_count"], json!(1));
    assert_eq!(receipt["total_lines"], json!(12));
    assert_eq!(receipt["offending_paths"], json!([]));

    let receipt = run(&json!({
        "changes": [{ "path": "docs/guide.md", "lines": 12, "touches_auth": false }],
    }))
    .expect("a small docs change set must produce a receipt");
    assert_eq!(receipt["schema"], json!("mn-auto-review/1"));
    assert_eq!(receipt["risk"], json!("low"));
    assert_eq!(receipt["auto_review"], json!(true));
    assert_eq!(receipt["human_review"], json!(false));
}

/// An auth-touching change (and an oversize one) makes the set high risk,
/// is named in the receipt, and always routes to a human.
#[test]
fn auth_touching_change_is_high_and_named() {
    let changes = vec![
        change("docs/guide.md", 12, false),
        change("src/auth.rs", 10, true),
        change("src/big.rs", 200, false),
    ];
    let receipt = classify(&changes);
    assert_eq!(receipt["risk"], json!("high"));
    assert_eq!(receipt["auto_review"], json!(false));
    assert_eq!(receipt["human_review"], json!(true));
    assert_eq!(
        receipt["offending_paths"],
        json!(["src/auth.rs", "src/big.rs"])
    );
    assert_eq!(receipt["auth_paths"], json!(["src/auth.rs"]));
    assert_eq!(receipt["oversize_paths"], json!(["src/big.rs"]));

    let receipt = run(&json!({
        "changes": [
            { "path": "docs/guide.md", "lines": 12, "touches_auth": false },
            { "path": "src/auth.rs", "lines": 10, "touches_auth": true },
            { "path": "src/big.rs", "lines": 200, "touches_auth": false },
        ],
    }))
    .expect("an auth-touching change set must produce a receipt");
    assert_eq!(receipt["risk"], json!("high"));
    assert_eq!(receipt["auto_review"], json!(false));
    assert_eq!(
        receipt["offending_paths"],
        json!(["src/auth.rs", "src/big.rs"])
    );
    let reasons = receipt["reasons"]
        .as_array()
        .expect("reasons must be an array")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    assert!(reasons.iter().any(|reason| reason.contains("src/auth.rs")));
    assert!(reasons.iter().any(|reason| reason.contains("src/big.rs")));
}

/// An empty change set is honestly unverified — never low, never auto.
#[test]
fn empty_change_set_is_unverified_and_never_auto() {
    let receipt = classify(&[]);
    assert_eq!(receipt["risk"], json!("unverified"));
    assert_eq!(receipt["verified"], json!(false));
    assert_eq!(receipt["auto_review"], json!(false));
    assert_eq!(receipt["human_review"], json!(true));
    assert_eq!(receipt["change_count"], json!(0));
    assert_eq!(
        receipt["reasons"],
        json!(["empty change set: nothing to verify"])
    );

    let receipt =
        run(&json!({ "changes": [] })).expect("an empty change set must produce a receipt");
    assert_eq!(receipt["risk"], json!("unverified"));
    assert_eq!(receipt["verified"], json!(false));
    assert_eq!(receipt["auto_review"], json!(false));
}
