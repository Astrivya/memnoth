//! Focused receipt tests for backup / DR drills (F120).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `backup_drills` is exported from the library, this
//! file can switch to `use memnoth::backup_drills::…` without changing a test
//! body. Every test reads the receipt returned by `run`, because the receipt
//! is the contract a caller actually sees.

#[path = "../src/backup_drills.rs"]
mod backup_drills;

use backup_drills::{Backup, SCHEMA, restore, run};
use serde_json::json;

/// Tombstones carried in the backup are replayed: their subjects are
/// excluded from the restore and never resurrected.
#[test]
fn restore_excludes_tombstones() {
    let backup = Backup {
        id: "b1".to_string(),
        subjects: vec![
            "a".to_string(),
            "b".to_string(),
            "c".to_string(),
            "d".to_string(),
        ],
        tombstones: vec!["b".to_string(), "d".to_string()],
    };

    let receipt = restore(&backup, &[]);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["op"], json!("restore"));
    assert_eq!(receipt["ok"], json!(true));
    assert_eq!(receipt["backup_id"], json!("b1"));
    assert_eq!(receipt["restored"], json!(["a", "c"]));
    assert_eq!(receipt["excluded_tombstoned"], json!(["b", "d"]));
    assert_eq!(receipt["excluded_deleted"], json!([]));
    assert_eq!(receipt["resurrected"], json!(false));
    assert_eq!(receipt["no_resurrection"], json!(true));

    // The CLI-shaped entry point yields the identical receipt.
    let via_run = run(&json!({
        "op": "restore",
        "backup": {
            "id": "b1",
            "subjects": ["a", "b", "c", "d"],
            "tombstones": ["b", "d"],
        },
        "deleted": [],
    }))
    .expect("a restore drill must produce a receipt");
    assert_eq!(via_run, receipt);
}

/// A subject deleted after the backup stays deleted: restoring the older
/// backup does not undo the deletion, here or anywhere else.
#[test]
fn deleted_stays_deleted() {
    let backup = Backup {
        id: "b2".to_string(),
        subjects: vec!["a".to_string(), "b".to_string(), "c".to_string()],
        tombstones: Vec::new(),
    };

    let receipt = run(&json!({
        "op": "restore",
        "backup": { "id": "b2", "subjects": ["a", "b", "c"], "tombstones": [] },
        "deleted": ["b", "not-in-backup"],
    }))
    .expect("a restore drill must produce a receipt");
    assert_eq!(receipt["restored"], json!(["a", "c"]));
    assert_eq!(receipt["excluded_deleted"], json!(["b"]));
    assert_eq!(receipt["excluded_tombstoned"], json!([]));
    assert_eq!(receipt["resurrected"], json!(false));

    // Restoring the typed backup directly yields the identical receipt.
    let deleted = vec!["b".to_string(), "not-in-backup".to_string()];
    assert_eq!(receipt, restore(&backup, &deleted));

    let restored: Vec<&str> = receipt["restored"]
        .as_array()
        .expect("restored must be an array")
        .iter()
        .filter_map(|row| row.as_str())
        .collect();
    assert!(
        !restored.contains(&"b"),
        "a deleted subject must never be resurrected by a restore"
    );
    assert!(
        !restored.contains(&"not-in-backup"),
        "a deleted subject absent from the backup must stay absent"
    );
}

/// The counts partition the backup: every unique subject is restored,
/// tombstone-excluded, or deletion-excluded exactly once, so the totals
/// always reconcile even with duplicates and overlapping exclusions.
#[test]
fn counts_reconcile() {
    let receipt = run(&json!({
        "op": "restore",
        "backup": {
            "id": "b3",
            "subjects": ["a", "b", "c", "d", "e", "a"],
            "tombstones": ["b"],
        },
        "deleted": ["c", "b", "not-in-backup"],
    }))
    .expect("a restore drill must produce a receipt");

    // "b" is both tombstoned and deleted: counted once, under tombstones.
    // The duplicate "a" is restored once. "not-in-backup" touches no count.
    assert_eq!(receipt["restored"], json!(["a", "d", "e"]));
    assert_eq!(receipt["excluded_tombstoned"], json!(["b"]));
    assert_eq!(receipt["excluded_deleted"], json!(["c"]));
    assert_eq!(receipt["total_subjects"], json!(5));
    assert_eq!(receipt["restored_count"], json!(3));
    assert_eq!(receipt["excluded_tombstoned_count"], json!(1));
    assert_eq!(receipt["excluded_deleted_count"], json!(1));
    assert_eq!(receipt["excluded_count"], json!(2));
    assert_eq!(
        receipt["counts"],
        json!({
            "total": 5,
            "restored": 3,
            "excluded_tombstoned": 1,
            "excluded_deleted": 1,
            "excluded": 2,
        })
    );

    let total = receipt["counts"]["total"]
        .as_u64()
        .expect("total is a count");
    let restored = receipt["counts"]["restored"]
        .as_u64()
        .expect("restored is a count");
    let excluded = receipt["counts"]["excluded"]
        .as_u64()
        .expect("excluded is a count");
    assert_eq!(
        total,
        restored + excluded,
        "counts must reconcile: total == restored + excluded"
    );

    // A backup that cannot be read mints no receipt at all.
    let bad = json!({ "op": "restore", "backup": { "id": "b3", "subjects": "a" } });
    assert!(
        run(&bad).is_err(),
        "a non-array 'subjects' must be an error"
    );
}
