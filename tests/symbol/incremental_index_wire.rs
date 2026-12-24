#![allow(dead_code)] // Both modules arrive by #[path]; the core has a wide surface.

//! Wire-receipt tests for the incremental-index adapter.
//!
//! The modules are included by path so this suite is runnable before the
//! `pub mod incremental_index_wire;` line lands in `src/lib.rs`. Wiring does not
//! change the behaviour under test.

#[path = "../../src/code/incremental_index.rs"]
mod incremental_index;
#[path = "../../src/code/incremental_index_wire.rs"]
mod incremental_index_wire;

use incremental_index::source_with_deps;
use incremental_index_wire::{cache_path, reconcile_from_scan, report_line};

#[test]
fn unchanged_file_is_skipped_and_the_receipt_says_so() {
    let dir = tempfile::tempdir().expect("temp workspace");
    let files = vec![("src/a.rs".to_string(), "fn alpha() {}".to_string())];

    let first = reconcile_from_scan(dir.path(), &files).expect("first scan");
    assert_eq!(first.added, vec!["src/a.rs"]);
    assert_eq!(first.parsed, vec!["src/a.rs"]);

    let second = reconcile_from_scan(dir.path(), &files).expect("second scan");
    assert!(
        second.parsed.is_empty(),
        "identical bytes must not be parsed again"
    );
    assert_eq!(second.unchanged, 1);
    assert_eq!(second.root_hash, first.root_hash);

    let line = report_line(&second);
    assert!(line.contains("unchanged=1"), "{line}");
    assert!(line.contains("invalidated=0"), "{line}");
}

#[test]
fn changed_file_invalidates_dependents_without_reparsing_them() {
    let dir = tempfile::tempdir().expect("temp workspace");
    let files = vec![
        ("a.rs".to_string(), "fn a() {}".to_string()),
        ("b.rs".to_string(), source_with_deps("fn b() {}", &["a.rs"])),
        ("d.rs".to_string(), source_with_deps("fn d() {}", &["b.rs"])),
        ("c.rs".to_string(), "fn c() {}".to_string()),
    ];
    reconcile_from_scan(dir.path(), &files).expect("first scan");

    let mut edited = files.clone();
    edited[0].1 = "fn a() { let changed = true; }".to_string();
    let report = reconcile_from_scan(dir.path(), &edited).expect("edited scan");

    assert_eq!(report.changed, vec!["a.rs"]);
    assert_eq!(
        report.parsed,
        vec!["a.rs"],
        "dependents keep their own bytes"
    );
    assert_eq!(report.invalidated, vec!["b.rs", "d.rs"]);

    let line = report_line(&report);
    assert!(line.contains("changed=1"), "{line}");
    assert!(line.contains("invalidated=2"), "{line}");
}

#[test]
fn corrupt_snapshot_refuses_to_rebuild() {
    let dir = tempfile::tempdir().expect("temp workspace");
    let files = vec![("src/a.rs".to_string(), "fn alpha() {}".to_string())];
    reconcile_from_scan(dir.path(), &files).expect("first scan");

    let path = cache_path(dir.path());
    // Structurally valid envelope with a wrong checksum: the failure must be
    // the validation check, not an accidental JSON parse error.
    let corrupt = r#"{"format":1,"index_json":"{\"next_id\":1,\"records\":[]}","checksum":"bad"}"#;
    std::fs::write(&path, corrupt).expect("corrupt the cache");
    let before = std::fs::read_to_string(&path).expect("read corrupt cache");

    let error = reconcile_from_scan(dir.path(), &files).expect_err("a corrupt cache is an error");
    assert!(
        format!("{error:#}").contains("cache checksum mismatch"),
        "{error:#}"
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("cache still readable"),
        before,
        "fail closed: a rejected cache must not be rewritten"
    );
}
