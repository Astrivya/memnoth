//! HA-24: three guarantees of the replay-pieces receipt.
//!
//! Re-derivation returns the persisted piece ids in order (identities, not
//! counts); a torn final line is skipped and counted rather than invented;
//! and a malformed middle line fails the call named by line number.

use memnoth::replay_pieces::{Piece, load_tolerant, rederive, run};
use serde_json::json;

fn piece(id: &str, kind: &str, text: &str) -> Piece {
    Piece {
        id: id.to_string(),
        kind: kind.to_string(),
        text: text.to_string(),
    }
}

#[test]
fn rederive_preserves_id_order() {
    let pieces = vec![
        piece("p-003", "tool", "ran|twice|ok"),
        piece("p-001", "user", "first in the log, third here"),
        piece("p-002", "assistant", "settled turn body"),
    ];
    assert_eq!(rederive(&pieces), ["p-003", "p-001", "p-002"]);

    let receipt = run(&json!({
        "lines": [
            "p-003|tool|ran|twice|ok",
            "p-001|user|first in the log, third here",
            "p-002|assistant|settled turn body",
        ],
    }))
    .expect("rederive receipt");
    assert_eq!(receipt["schema"], "mn-replay-pieces/1");
    assert_eq!(receipt["ids"], json!(["p-003", "p-001", "p-002"]));
    assert_eq!(receipt["count"], 3);
    assert_eq!(receipt["torn_lines"], 0);
}

#[test]
fn torn_last_line_skipped_and_counted() {
    let lines = vec![
        "p-001|user|hello".to_string(),
        "p-002|assistant|settled".to_string(),
        "p-003|assistant".to_string(),
    ];
    let (pieces, torn_lines) = load_tolerant(&lines);
    assert_eq!(torn_lines, 1, "the torn final line is counted, not kept");
    assert_eq!(rederive(&pieces), ["p-001", "p-002"]);
    assert_eq!(pieces[1].text, "settled");

    let receipt = run(&json!({ "lines": lines })).expect("tolerant receipt");
    assert_eq!(receipt["ids"], json!(["p-001", "p-002"]));
    assert_eq!(receipt["count"], 2);
    assert_eq!(receipt["torn_lines"], 1);
}

#[test]
fn malformed_middle_line_named() {
    let receipt = run(&json!({
        "lines": [
            "p-001|user|hello",
            "not-a-piece-line",
            "p-003|assistant|done",
        ],
    }));
    let error = receipt.expect_err("an interior malformed line must fail");
    let message = error.to_string();
    assert!(
        message.contains("line 2"),
        "the error names the malformed line: {message}"
    );
    assert!(message.contains("malformed"), "unexpected error: {message}");
}
