//! The audit chain is a claim about *who* as well as *what*. The actor is part
//! of the seal, and resuming a tampered log must refuse rather than continue a
//! corrupted chain from its last (possibly edited) hash.

use std::path::PathBuf;

use memnoth_engine::audit::{AuditLedger, seal_hash_with_actor, verify_log};
use serde_json::json;

fn tmp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mn-audit-chain-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

#[test]
fn the_actor_is_bound_into_the_seal() {
    let first = seal_hash_with_actor(1, 10, "alice", "act", "tgt", "applied", "{}", "");
    let second = seal_hash_with_actor(1, 10, "mallory", "act", "tgt", "applied", "{}", "");
    assert_ne!(first, second, "who did it changes the hash");

    let dir = tmp("actor");
    let path = dir.join("audit.jsonl");
    let mut ledger = AuditLedger::resume(&path).expect("fresh ledger");
    ledger.set_actor("alice");
    let event = ledger
        .emit(
            "vault.correct",
            "svc",
            "applied",
            json!({"reason": "port"}),
            10,
        )
        .expect("emit");
    assert_eq!(event.actor, "alice");
    assert!(event.hash_matches(), "{event:?}");
    assert!(verify_log(&path).expect("verify").ok);

    let mut edited = event.clone();
    edited.actor = "mallory".to_string();
    assert!(!edited.hash_matches(), "changing the actor is tampering");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resume_refuses_a_tampered_line() {
    let dir = tmp("tamper");
    let path = dir.join("audit.jsonl");
    {
        let mut ledger = AuditLedger::resume(&path).expect("fresh ledger");
        ledger.set_actor("priya");
        ledger
            .emit(
                "belief.approved",
                "acme",
                "applied",
                json!({}),
                1_760_000_000_000,
            )
            .expect("emit");
    }
    assert!(verify_log(&path).expect("verify").ok);

    // A valid-looking edit: the chain link and sequence are untouched, only
    // the actor is rewritten. It still has to be caught, because the seal binds
    // the actor.
    let text = std::fs::read_to_string(&path).expect("read");
    let edited = text.replacen("\"actor\":\"priya\"", "\"actor\":\"mallory\"", 1);
    assert_ne!(edited, text, "the fixture actually edited the actor");
    std::fs::write(&path, edited).expect("write");

    let verdict = verify_log(&path).expect("verify after tamper");
    assert!(!verdict.ok, "{verdict:?}");
    assert_eq!(verdict.first_bad_seq, Some(1));

    let err = match AuditLedger::resume(&path) {
        Ok(_) => panic!("a tampered log must not resume"),
        Err(error) => error,
    };
    assert!(
        err.to_string().contains("tampered"),
        "the refusal names the problem: {err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
