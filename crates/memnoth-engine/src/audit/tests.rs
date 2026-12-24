use super::*;
use crate::store::MemoryEngine;
use serde_json::json;

fn tmp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("memnoth-audit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

#[test]
fn a_written_log_verifies_and_its_events_parse() {
    let dir = tmp("verify");
    let path = dir.join("audit.jsonl");
    let mut ledger = AuditLedger::new();
    ledger.add_sink(Box::new(JsonlFileSink::open(&path).expect("sink")));
    ledger
        .emit(
            "entity.forget",
            "old-lore",
            "applied",
            json!({"score": 0.02}),
            1000,
        )
        .expect("emit");
    ledger
        .emit("entity.merge", "alice", "applied", json!({}), 1001)
        .expect("emit");

    let v = verify_log(&path).expect("verify");
    assert!(v.ok, "{v:?}");
    assert_eq!(v.events, 2);
    let resumed = read_chain(&path).expect("chain");
    assert_eq!(resumed.events, 2);
    assert_eq!(resumed.last_hash, ledger.head());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editing_an_event_is_detected() {
    let dir = tmp("tamper");
    let path = dir.join("audit.jsonl");
    let mut ledger = AuditLedger::new();
    ledger.add_sink(Box::new(JsonlFileSink::open(&path).expect("sink")));
    ledger
        .emit("entity.forget", "kept", "applied", json!({}), 1)
        .expect("emit");
    ledger
        .emit("entity.forget", "also-kept", "applied", json!({}), 2)
        .expect("emit");

    // Rewrite the target of the first event in place — the hash no longer
    // matches the fields, which is the whole point of sealing.
    let text = std::fs::read_to_string(&path).expect("read");
    let edited = text.replacen("\"target\":\"kept\"", "\"target\":\"gone\"", 1);
    std::fs::write(&path, edited).expect("write");
    let v = verify_log(&path).expect("verify");
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(1));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn removing_an_event_leaves_a_visible_gap() {
    let dir = tmp("gap");
    let path = dir.join("audit.jsonl");
    let mut ledger = AuditLedger::new();
    ledger.add_sink(Box::new(JsonlFileSink::open(&path).expect("sink")));
    for i in 0..3 {
        ledger
            .emit("action", "target", "applied", json!({"i": i}), 10 + i)
            .expect("emit");
    }
    let text = std::fs::read_to_string(&path).expect("read");
    let mut lines: Vec<&str> = text.lines().collect();
    lines.remove(1);
    std::fs::write(&path, format!("{}\n", lines.join("\n"))).expect("write");
    let v = verify_log(&path).expect("verify");
    assert!(!v.ok);
    assert_eq!(v.first_bad_seq, Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resume_continues_the_same_chain_across_a_restart() {
    let dir = tmp("resume");
    let path = dir.join("audit.jsonl");
    let head = {
        let mut first = AuditLedger::resume(&path).expect("resume");
        first
            .emit("one", "t", "applied", json!({}), 1)
            .expect("emit");
        first.head().to_string()
    };
    let mut second = AuditLedger::resume(&path).expect("resume");
    assert_eq!(second.seq(), 1);
    assert_eq!(second.head(), head);
    second
        .emit("two", "t", "applied", json!({}), 2)
        .expect("emit");
    let v = verify_log(&path).expect("verify");
    assert!(v.ok, "a restarted writer must not break the chain: {v:?}");
    assert_eq!(v.events, 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A line sealed before actors were bound (seven-field seal, no
/// `actor` key) still verifies — and a tampered one still fails. One
/// such legacy line in a real vault made every vault open refuse.
#[test]
fn legacy_actorless_lines_verify_against_the_seven_field_seal() {
    let dir = tmp("legacy");
    let path = dir.join("audit.jsonl");
    let detail = json!({"reason": "switched to WAL for concurrent readers"});
    let detail_json = detail.to_string();
    let hash = seal_hash(
        1,
        1796624315392,
        "entity.supersede",
        "storage-backend",
        "applied",
        &detail_json,
        "",
    );
    let legacy = json!({
        "seq": 1,
        "at": 1796624315392_i64,
        "action": "entity.supersede",
        "target": "storage-backend",
        "outcome": "applied",
        "detail": detail,
        "prev": "",
        "hash": hash,
    });
    std::fs::write(&path, format!("{legacy}\n")).expect("write legacy line");
    let v = verify_log(&path).expect("verify legacy");
    assert!(v.ok, "legacy seven-field line must verify: {v:?}");
    assert!(
        AuditLedger::resume(&path).is_ok(),
        "a vault with a legacy line must open and resume"
    );

    // Same line with an edited detail must fail both seals.
    let mut tampered = legacy.clone();
    tampered["detail"] = json!({"reason": "switched to WAL for readers"});
    std::fs::write(&path, format!("{tampered}\n")).expect("write tampered line");
    let v = verify_log(&path).expect("verify tampered");
    assert!(!v.ok, "tampered legacy detail must not verify: {v:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn secrets_do_not_ride_out_inside_an_audit_line() {
    // Credential-named keys lose their value outright.
    assert_eq!(redact("API_KEY=abc123"), "API_KEY=***");
    assert_eq!(
        redact("env.OPENAI_API_KEY=sk-live"),
        "env.OPENAI_API_KEY=***"
    );
    // A URL keeps its scheme and host but loses its password.
    assert_eq!(
        redact("DATABASE_URL=postgres://u:p@h:5432/db"),
        "DATABASE_URL=postgres://***@h:5432/db"
    );
    assert_eq!(redact("token: none"), "token: none");
    assert_eq!(
        redact("Authorization: Bearer abc.def.ghi"),
        "Authorization: Bearer ***"
    );
    assert_eq!(redact("ordinary detail stays"), "ordinary detail stays");
    assert!(is_credential_key("GITHUB_TOKEN"));
    assert!(!is_credential_key("entity_count"));

    let dir = tmp("redact");
    let path = dir.join("audit.jsonl");
    let mut ledger = AuditLedger::new();
    ledger.add_sink(Box::new(JsonlFileSink::open(&path).expect("sink")));
    ledger
        .emit(
            "env.read",
            "OPENAI_API_KEY=sk-live-123",
            "applied",
            json!({"note": "SECRET_TOKEN=xyz", "key": "OPENAI_API_KEY"}),
            3,
        )
        .expect("emit");
    let text = std::fs::read_to_string(&path).expect("read");
    assert!(!text.contains("sk-live-123"), "{text}");
    assert!(!text.contains("xyz"), "{text}");
    assert!(text.contains("OPENAI_API_KEY=***"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn flags_json_pairs_and_bare_secret_shapes_are_masked() {
    // --flag value and --flag=value forms.
    assert_eq!(redact("--token abc123 rest"), "--token *** rest");
    assert_eq!(redact("--api-key=abc123 rest"), "--api-key=*** rest");
    assert_eq!(redact("--password=hunter2"), "--password=***");
    // JSON-colon pairs (value may be spaced or attached).
    assert_eq!(
        redact(r#"{"api_key": "plainvalue", "n": 1}"#),
        r#"{"api_key": "***", "n": 1}"#
    );
    assert_eq!(redact(r#"{"token":"abc123"}"#), r#"{"token":"***"}"#);
    // Bare shapes with no credential key nearby.
    assert_eq!(redact("saw sk-live-12345678 today"), "saw *** today");
    assert!(redact("key mn_live_abcd1234 end").eq("key *** end"));
    let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturepart";
    assert_eq!(redact(&format!("auth {jwt} done")), "auth *** done");
    // All-whitespace splitting: tabs and newlines separate tokens too,
    // and are preserved.
    assert_eq!(redact("API_KEY=abc123\tnext"), "API_KEY=***\tnext");
    assert_eq!(
        redact("--token abc123\nnext line"),
        "--token ***\nnext line"
    );
    // Ordinary words that merely resemble a shape stay.
    assert_eq!(
        redact("task-list and risky-business"),
        "task-list and risky-business"
    );
    assert_eq!(redact("token: none"), "token: none");
    // redact_value masks a plain string under a strong credential key.
    assert_eq!(
        redact_value(&json!({"api_key": "plainvalue", "key": "OPENAI_API_KEY"})),
        json!({"api_key": "***", "key": "OPENAI_API_KEY"})
    );
    // Segment match, not substring: `author` must not read as `auth`.
    // Sealed belief detail carries an author binding column beside it;
    // masking one and not the other makes an intact chain fail verify.
    assert_eq!(
        redact_value(&json!({"author": "agent-1", "approved_by": "priya"})),
        json!({"author": "agent-1", "approved_by": "priya"})
    );
    assert_eq!(
        redact_value(&json!({"access_token": "plainvalue"})),
        json!({"access_token": "***"})
    );
}

#[test]
fn tee_delivers_to_every_sink_and_surfaces_a_failure() {
    let dir = tmp("tee");
    let path = dir.join("audit.jsonl");
    let mut ledger = AuditLedger::new();
    ledger.add_sink(Box::new(TeeSink::new(vec![
        Box::new(MemorySink::default()),
        Box::new(JsonlFileSink::open(&path).expect("sink")),
        Box::new(CallbackSink::new(|e: &AuditEvent| {
            assert!(!e.hash.is_empty());
            Ok(())
        })),
    ])));
    ledger
        .emit("vault.checkpoint", "vault.db", "applied", json!({}), 5)
        .expect("emit");
    assert_eq!(read_chain(&path).expect("chain").events, 1);
    assert_eq!(ledger.seq(), 1);
    assert_eq!(ledger.head().len(), HASH_HEX_LEN);

    let mut failing = AuditLedger::new();
    failing.add_sink(Box::new(CallbackSink::new(|_: &AuditEvent| {
        anyhow::bail!("destination down")
    })));
    assert!(failing.emit("x", "y", "applied", json!({}), 6).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn engine_invalidations_reach_an_attached_ledger_in_a_verifiable_chain() {
    use crate::decay::{RetentionPolicy, forget};
    use crate::model::EntityKind;
    const DAY: i64 = 24 * 60 * 60 * 1000;

    let dir = tmp("engine");
    let path = dir.join("audit.jsonl");
    let engine = MemoryEngine::open_in_memory().expect("engine");
    engine.attach_audit(AuditLedger::resume(&path).expect("ledger"));

    let now = 1_000_000_000_000;
    let _stale = engine
        .add_entity(EntityKind::Concept, "buried-lore", 0.2, now - 365 * DAY)
        .expect("add");
    let renamed = engine
        .add_entity(EntityKind::Concept, "API_KEY=sk-live-123", 0.95, now)
        .expect("add");

    forget(&engine, &RetentionPolicy::default(), now, 10, true).expect("forget");
    engine
        .supersede_entity(
            renamed,
            None,
            Some("renamed-key"),
            None,
            None,
            "rename",
            now,
        )
        .expect("supersede");

    let verdict = verify_log(&path).expect("verify");
    assert!(verdict.ok, "{verdict:?}");
    assert_eq!(verdict.events, 2);
    assert_eq!(engine.audit_failures(), 0);

    let text = std::fs::read_to_string(&path).expect("read");
    assert!(text.contains("\"action\":\"entity.revoke\""), "{text}");
    assert!(text.contains("buried-lore"), "{text}");
    assert!(text.contains("retention below floor"), "{text}");
    assert!(text.contains("\"action\":\"entity.supersede\""), "{text}");
    // The engine's own boundary redacts: a secret cannot be written into an
    // audit line by naming an entity after one.
    assert!(!text.contains("sk-live-123"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_dead_destination_is_counted_and_never_rolls_back_a_belief() {
    let engine = MemoryEngine::open_in_memory().expect("engine");
    let mut ledger = AuditLedger::new();
    ledger.add_sink(Box::new(CallbackSink::new(|_: &AuditEvent| {
        anyhow::bail!("webhook down")
    })));
    engine.attach_audit(ledger);
    let now = 2_000_000_000_000;
    let id = engine
        .add_entity(crate::model::EntityKind::Concept, "kept", 0.9, now)
        .expect("add");
    engine
        .revoke_entity(id, "explicit contradiction", now)
        .expect("the belief still commits");
    assert_eq!(engine.audit_failures(), 1);
    assert!(engine.entity_at(id, now).expect("at").is_none());
    // The journal inside the vault is unaffected by the destination outage.
    let history = crate::vault_history::vault_history(&engine, "kept").expect("history");
    assert!(history.to_string().contains("explicit contradiction"));
}

#[test]
fn the_same_fields_always_seal_to_the_same_hash() {
    let a = seal_hash(1, 10, "act", "tgt", "applied", "{}", "");
    let b = seal_hash(1, 10, "act", "tgt", "applied", "{}", "");
    assert_eq!(a, b);
    assert_eq!(a.len(), HASH_HEX_LEN);
    // Field boundaries are length-prefixed, so a shifted delimiter differs.
    assert_ne!(
        seal_hash(1, 10, "ab", "c", "applied", "{}", ""),
        seal_hash(1, 10, "a", "bc", "applied", "{}", "")
    );
}
