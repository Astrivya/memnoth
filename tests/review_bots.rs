//! F129 receipts: a bot suggestion carries its trim receipt, a finding
//! without one is blocked by name, and the counts always reconcile.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `review_bots` is exported from the library, this
//! file can switch to `use memnoth::review_bots::…` without changing a test
//! body. Every test reads the receipt returned by `run`, because the receipt
//! is the contract a caller actually sees.

#[path = "../src/review_bots.rs"]
mod review_bots;

use review_bots::{SCHEMA, run, suggest};
use serde_json::{Value, json};

fn field<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt has no '{key}': {receipt}"))
}

/// A finding with a trim receipt becomes a suggestion carrying that receipt.
#[test]
fn suggestion_carries_receipt() {
    let findings = vec![(
        "src/review.rs: guard the unwrap before indexing".to_string(),
        "trim:abc123".to_string(),
    )];
    let suggestions = suggest(&findings);
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0].file, "src/review.rs");
    assert_eq!(suggestions[0].claim, "guard the unwrap before indexing");
    assert_eq!(suggestions[0].trim_receipt, "trim:abc123");

    let receipt = run(&json!({
        "findings": [
            {
                "file": "src/review.rs",
                "claim": "guard the unwrap before indexing",
                "trim_receipt": "trim:abc123"
            }
        ]
    }))
    .expect("finding with a receipt must produce a receipt");
    assert_eq!(field(&receipt, "schema"), SCHEMA);
    assert_eq!(field(&receipt, "event"), "review_suggestions");
    assert_eq!(field(&receipt, "suggestion_count"), 1);
    assert_eq!(
        field(&receipt, "suggestions"),
        &json!([{
            "file": "src/review.rs",
            "claim": "guard the unwrap before indexing",
            "trim_receipt": "trim:abc123"
        }])
    );
    let carried = field(&receipt, "suggestions")[0]
        .get("trim_receipt")
        .and_then(Value::as_str)
        .expect("suggestion carries a trim receipt string");
    assert_eq!(carried, "trim:abc123");
}

/// A finding with no trim receipt produces no suggestion: it is blocked by
/// name in the receipt, not dropped and not suggested without its receipt.
#[test]
fn missing_receipt_blocks_suggestion() {
    let findings = vec![
        ("src/review.rs: guard the unwrap".to_string(), String::new()),
        (
            "src/review.rs: check the index".to_string(),
            "   ".to_string(),
        ),
    ];
    assert!(suggest(&findings).is_empty(), "no receipt, no suggestion");

    let receipt = run(&json!({
        "findings": [
            {"file": "src/review.rs", "claim": "guard the unwrap"},
            ["src/review.rs: check the index", ""]
        ]
    }))
    .expect("blocked findings still belong in a receipt");
    assert_eq!(field(&receipt, "schema"), SCHEMA);
    assert_eq!(field(&receipt, "findings"), 2);
    assert_eq!(field(&receipt, "suggestion_count"), 0);
    assert_eq!(field(&receipt, "blocked_count"), 2);
    assert_eq!(field(&receipt, "suggestions"), &json!([]));
    let blocked = field(&receipt, "blocked")
        .as_array()
        .expect("blocked rows are listed");
    assert_eq!(blocked.len(), 2);
    for row in blocked {
        let reason = row
            .get("reason")
            .and_then(Value::as_str)
            .expect("blocked row names its reason");
        assert!(
            reason.contains("missing trim receipt"),
            "blocked reason must name the receipt: {reason}"
        );
    }
    assert_eq!(
        blocked[0].get("claim").and_then(Value::as_str),
        Some("guard the unwrap")
    );
}

/// Mixed findings reconcile exactly: every finding is either a suggestion
/// carrying its receipt or a blocked row naming why, in input order.
#[test]
fn counts_reconcile() {
    let receipt = run(&json!({
        "findings": [
            {
                "file": "src/a.rs",
                "claim": "first claim",
                "trim_receipt": "trim:one"
            },
            ["src/b.rs: second claim", "trim:two"],
            {"file": "src/c.rs", "claim": "third claim", "trim_receipt": ""},
            {"file": "src/d.rs", "claim": "", "trim_receipt": "trim:four"}
        ]
    }))
    .expect("mixed findings must produce a receipt");
    assert_eq!(field(&receipt, "schema"), SCHEMA);
    let findings = field(&receipt, "findings")
        .as_u64()
        .expect("findings count");
    let suggested = field(&receipt, "suggestion_count")
        .as_u64()
        .expect("suggestion count");
    let blocked = field(&receipt, "blocked_count")
        .as_u64()
        .expect("blocked count");
    assert_eq!(findings, 4);
    assert_eq!(suggested, 2);
    assert_eq!(blocked, 2);
    assert_eq!(findings, suggested + blocked, "counts must reconcile");
    assert_eq!(field(&receipt, "reconciled"), true);

    let suggestions = field(&receipt, "suggestions")
        .as_array()
        .expect("suggestion rows");
    assert_eq!(suggestions.len() as u64, suggested);
    assert_eq!(
        suggestions[0].get("trim_receipt").and_then(Value::as_str),
        Some("trim:one")
    );
    assert_eq!(
        suggestions[1].get("trim_receipt").and_then(Value::as_str),
        Some("trim:two")
    );
    assert_eq!(
        suggestions[1].get("file").and_then(Value::as_str),
        Some("src/b.rs")
    );
    for suggestion in suggestions {
        let receipt = suggestion
            .get("trim_receipt")
            .and_then(Value::as_str)
            .expect("every suggestion carries a receipt");
        assert!(
            !receipt.trim().is_empty(),
            "no suggestion without a receipt"
        );
    }

    // The pair-form core agrees with the receipt on the same gate.
    let pairs = vec![
        ("src/b.rs: second claim".to_string(), "trim:two".to_string()),
        ("src/c.rs: third claim".to_string(), String::new()),
    ];
    assert_eq!(suggest(&pairs).len(), 1);
}
