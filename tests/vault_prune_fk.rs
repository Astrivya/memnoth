//! `vault prune` used to delete a relation before its journal rows. With
//! `PRAGMA foreign_keys = ON` that failed with `FOREIGN KEY constraint failed`
//! and rolled the whole prune back, so a retention command could never remove
//! anything that had ever been linked.

use std::process::Command;

use memnoth_engine::now_ms;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_memnoth")
}

#[test]
fn prune_deletes_relation_children_before_their_parents() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let run = |args: &[&str]| {
        Command::new(binary())
            .args(args)
            .env("MEMNOTH_HOME", &home)
            .env_remove("MEMNOTH_VAULT")
            .output()
            .expect("run memnoth")
    };
    assert!(run(&["vault", "init"]).status.success());

    let now = now_ms();
    let old_close = now - 10 * 86_400_000;
    let new_from = old_close + 1_000;
    let conn = rusqlite::Connection::open(home.join("vault.db")).unwrap();
    conn.execute(
        "INSERT INTO entities (kind, name, confidence, valid_from, valid_to, created_at)
         VALUES ('concept', 'old', 0.9, ?1, ?2, ?1)",
        rusqlite::params![new_from - 2_000, old_close],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO entities (kind, name, confidence, valid_from, created_at)
         VALUES ('concept', 'new', 0.9, ?1, ?1)",
        rusqlite::params![new_from],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO relations (source_id, target_id, kind, confidence, valid_from)
         VALUES (1, 2, 'supersedes', 1.0, ?1)",
        rusqlite::params![new_from],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO relation_versions (relation_id, snapshot, valid_from, change_reason)
         VALUES (1, '{}', ?1, 'linked')",
        rusqlite::params![new_from],
    )
    .unwrap();
    drop(conn);

    let out = run(&["vault", "prune", "--keep-days", "1", "--apply"]);
    assert!(
        out.status.success(),
        "prune must not fail on FK order: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let conn = rusqlite::Connection::open(home.join("vault.db")).unwrap();
    let versions: i64 = conn
        .query_row("SELECT COUNT(*) FROM relation_versions", [], |r| r.get(0))
        .unwrap();
    let relations: i64 = conn
        .query_row("SELECT COUNT(*) FROM relations", [], |r| r.get(0))
        .unwrap();
    let old: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM entities WHERE name = 'old'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(versions, 0);
    assert_eq!(relations, 0);
    assert_eq!(old, 0, "the retained entity was actually pruned");
}
