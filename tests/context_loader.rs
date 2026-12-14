//! Receipt tests for the HA-31 context-injection loader precedence core.
//!
//! The module is included by path so this suite compiles standalone, before
//! `src/lib.rs` exports it; once exported, the same bodies run against the
//! library's own copy with only the import line changed.
//!
//! Three receipt invariants are checked:
//!
//! 1. root before nested: a shallower ancestor piece always precedes a
//!    deeper nested piece, whatever order the caller supplied;
//! 2. provenance per piece named: every piece's `source` is the path its
//!    text came from;
//! 3. empty honest: no files in, no pieces out — reported as empty, never
//!    filled with a placeholder.

#[path = "../src/context_loader.rs"]
mod context_loader;

use context_loader::{Piece, load, run};
use serde_json::json;

fn files(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(path, content)| (path.to_string(), content.to_string()))
        .collect()
}

/// Root before nested: input arrives deepest-first, and the loaded order —
/// in `load` and in the `run` receipt alike — is ancestor first, numbered
/// in sequence.
#[test]
fn root_before_nested_order() {
    let pieces = load(&files(&[
        ("crates/foo/AGENTS.md", "nested rules"),
        ("AGENTS.md", "root rules"),
        ("crates/AGENTS.md", "mid rules"),
    ]));
    let sources: Vec<&str> = pieces.iter().map(|piece| piece.source.as_str()).collect();
    assert_eq!(
        sources,
        ["AGENTS.md", "crates/AGENTS.md", "crates/foo/AGENTS.md"]
    );
    let orders: Vec<u32> = pieces.iter().map(|piece| piece.order).collect();
    assert_eq!(orders, [0, 1, 2]);
    assert!(
        pieces[0].order < pieces[2].order,
        "the root piece must precede the nested piece"
    );
    let texts: Vec<&str> = pieces.iter().map(|piece| piece.text.as_str()).collect();
    assert_eq!(texts, ["root rules", "mid rules", "nested rules"]);

    let doc = run(&json!({
        "files": [
            {"path": "crates/foo/AGENTS.md", "content": "nested rules"},
            {"path": "AGENTS.md", "content": "root rules"},
        ]
    }))
    .expect("run loads the files");
    let receipt_sources: Vec<&str> = doc["sources"]
        .as_array()
        .expect("sources list")
        .iter()
        .filter_map(|source| source.as_str())
        .collect();
    assert_eq!(receipt_sources, ["AGENTS.md", "crates/foo/AGENTS.md"]);
    assert_eq!(doc["count"], 2);
    assert_eq!(doc["empty"], false);
}

/// Provenance per piece named: each piece's `source` is exactly the path it
/// was loaded from, in `load`, and as a named `provenance.source` in the
/// receipt — no piece arrives anonymous and no text is detached from its
/// path.
#[test]
fn provenance_per_piece_named() {
    let pieces = load(&files(&[
        ("AGENTS.md", "root rules"),
        ("crates/foo/AGENTS.md", "nested rules"),
    ]));
    assert_eq!(
        pieces,
        vec![
            Piece {
                source: "AGENTS.md".to_string(),
                order: 0,
                text: "root rules".to_string(),
            },
            Piece {
                source: "crates/foo/AGENTS.md".to_string(),
                order: 1,
                text: "nested rules".to_string(),
            },
        ]
    );

    let doc = run(&json!({
        "files": [
            {"path": "crates/foo/AGENTS.md", "content": "nested rules"},
            {"path": "AGENTS.md", "content": "root rules"},
        ]
    }))
    .expect("run loads the files");
    let receipts = doc["pieces"].as_array().expect("piece receipts");
    assert_eq!(receipts.len(), 2);
    let expected = ["AGENTS.md", "crates/foo/AGENTS.md"];
    for (receipt, want_source) in receipts.iter().zip(expected) {
        assert_eq!(receipt["source"].as_str(), Some(want_source));
        assert_eq!(
            receipt["provenance"]["source"].as_str(),
            Some(want_source),
            "every piece must name its provenance source"
        );
        assert!(
            receipt["text"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "the named piece must carry its file's text"
        );
    }
}

/// Empty honest: an empty file list loads to zero pieces, and the receipt
/// says so — `count` 0 and `empty` true with no placeholder pieces. A
/// missing `files` key reads the same way rather than erroring into a
/// fabricated list.
#[test]
fn empty_is_honest() {
    assert!(load(&[]).is_empty());

    for input in [json!({"files": []}), json!({})] {
        let doc = run(&input).expect("an empty load is a valid receipt");
        assert_eq!(doc["schema"].as_str(), Some("mn-context-loader/1"));
        assert_eq!(doc["count"], 0);
        assert_eq!(doc["empty"], true);
        assert_eq!(doc["pieces"], json!([]));
        assert_eq!(doc["sources"], json!([]));
    }
}
