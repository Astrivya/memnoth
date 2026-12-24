//! Receipt tests for the F05 context-verify wiring.
//!
//! The module under test and the pure core it wires are included by path, so
//! these tests compile and run before `lib.rs` declares `context_verify_verb`.
//! Once wired, the path includes can become `use memnoth::context_verify::…`
//! and `use memnoth::context_verify_verb::…` without changing any test body.
//! No model, no network: each test writes a session fixture, grades the JSON
//! receipt returned by `run`, and deletes the fixture.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use memnoth_context::{Layer, Piece, assemble, budget::default_budget, budget::default_slots};
use serde_json::{Value, json};

#[path = "../../src/context/context_verify.rs"]
pub mod context_verify;
#[path = "../../src/context/context_verify_verb.rs"]
pub mod context_verify_verb;

use context_verify::ContextReceipt;
use context_verify_verb::{PIECES_FIELD, SCHEMA, SESSION_FIELD, VerifyArgs, redaction_closed, run};

static FIXTURE_SEQ: AtomicUsize = AtomicUsize::new(0);

/// The three-layer fixture shared by every receipt test: two prefix pieces
/// (Global, Project) and one Turn tail that never feeds the prefix hash.
fn pieces() -> Vec<Piece> {
    vec![
        Piece {
            layer: Layer::Global,
            slot: "identity",
            text: "You are memnoth.".to_string(),
        },
        Piece {
            layer: Layer::Project,
            slot: "policy",
            text: "no unwraps".to_string(),
        },
        Piece {
            layer: Layer::Turn,
            slot: "memory",
            text: "lease.rs:41".to_string(),
        },
    ]
}

fn assembled() -> (ContextReceipt, Vec<Piece>) {
    let pieces = pieces();
    let assembly = assemble(pieces.clone(), &default_slots(), &default_budget(2140));
    (
        ContextReceipt::from_assembly(&assembly, Some("mn-test")),
        pieces,
    )
}

/// Write a real session JSONL tape with one settled turn. The additive fields
/// on the receipt row are what the verifier reads; the secret, when seeded, is
/// planted in the prompt text that the report must never copy.
fn write_fixture(receipt: &ContextReceipt, pieces: &[Piece], secret: Option<&str>) -> PathBuf {
    let sequence = FIXTURE_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "mn-context-verify-verb-{}-{sequence}.jsonl",
        std::process::id()
    ));
    let header = json!({
        "version": 7,
        "id": "fixture",
        "model": "mn-test",
        "created_ms": 0,
    });
    let prompt = match secret {
        Some(value) => format!("prompt with {value} inside"),
        None => "prompt with no credentials".to_string(),
    };
    let mut row = json!({
        "at_ms": 0,
        "total_tokens": receipt.total_tokens,
        "prefix_hash": receipt.prefix_hash,
        "layer_tokens": receipt.layer_tokens,
        "pieces": receipt.pieces.len(),
        "input_tokens": 0,
        "output_tokens": 0,
        "cache_read_tokens": 0,
        "cache_write_tokens": 0,
        "prompt": prompt,
    });
    row[SESSION_FIELD] = serde_json::to_value(receipt).expect("receipt serialises");
    row[PIECES_FIELD] = json!(
        pieces
            .iter()
            .map(|piece| json!({
                "layer": piece.layer.index(),
                "slot": piece.slot,
                "text": piece.text,
            }))
            .collect::<Vec<_>>()
    );
    let tape = format!("{}\n{}\n", header, row);
    fs::write(&path, tape).expect("fixture written");
    path
}

fn verify(path: &Path) -> Value {
    run(&VerifyArgs {
        session: path.to_path_buf(),
        turn: None,
    })
    .expect("a valid fixture produces a receipt")
}

/// A truthful receipt re-derives exactly: the recorded and recomputed prefix
/// hashes agree, only the two prefix pieces are counted, and the verdict says
/// so in words a script can branch on.
#[test]
fn clean_fixture_rederives_exactly() {
    let (receipt, pieces) = assembled();
    let path = write_fixture(&receipt, &pieces, None);
    let report = verify(&path);

    assert_eq!(report["schema"], SCHEMA);
    assert_eq!(report["verb"], "context-verify");
    assert_eq!(report["read_only"], true);
    assert_eq!(report["turn"], 0);
    assert_eq!(report["verdict"], "rederived");
    assert_eq!(report["match"], "exact");
    assert_eq!(report["recorded_prefix_hash"], receipt.prefix_hash);
    assert_eq!(report["recomputed_prefix_hash"], receipt.prefix_hash);
    assert_eq!(report["prefix_pieces"], 2, "Turn is not part of the prefix");
    assert_eq!(report["dropped"].as_array().map(Vec::len), Some(0));
    assert!(redaction_closed(&report));

    let _ = fs::remove_file(&path);
}

/// A changed prefix piece is a named mismatch, not a bare failure: the slot is
/// identified and the expected and recomputed digests are both reported, with
/// no auto-repair of the recorded receipt.
#[test]
fn mismatch_is_named() {
    let (receipt, pieces) = assembled();
    let mut tampered = pieces.clone();
    tampered[1].text = "no unwraps, ever".to_string(); // Project rule drifted
    let path = write_fixture(&receipt, &tampered, None);
    let report = verify(&path);

    assert_eq!(report["match"], "named-mismatch");
    assert_eq!(report["verdict"], "divergent@piece policy");
    let expected = report["expected_hash"]
        .as_str()
        .expect("expected digest is named");
    let recomputed = report["recomputed_hash"]
        .as_str()
        .expect("recomputed digest is named");
    assert_ne!(expected, recomputed);
    assert_eq!(recomputed.len(), 16, "digests are hex(u64) labels");
    assert!(redaction_closed(&report));

    let _ = fs::remove_file(&path);
}

/// Redaction closure: a credential planted in the recorded prompt and piece
/// text survives in the tape but in nothing the verb returns. The check is
/// both byte-level and structural, so a renamed field cannot smuggle content.
#[test]
fn redaction_is_closed() {
    let secret = "sk-fixture-secret-DO-NOT-LEAK";
    let (receipt, mut pieces) = assembled();
    pieces[1].text = format!("no unwraps; key {secret}");
    let path = write_fixture(&receipt, &pieces, Some(secret));

    let tape = fs::read_to_string(&path).expect("fixture is readable");
    assert!(
        tape.contains(secret),
        "the fixture really carries the secret"
    );

    let report = verify(&path);
    let body = serde_json::to_string(&report).expect("report serialises");
    assert!(
        !body.contains(secret),
        "the report leaked the secret: {body}"
    );
    assert!(
        !body.contains("sk-"),
        "the report leaked a key shape: {body}"
    );
    assert!(
        !body.contains("no unwraps"),
        "the report leaked piece text: {body}"
    );
    assert!(redaction_closed(&report));
    assert_eq!(report["redaction"], "closed");

    let _ = fs::remove_file(&path);
}
