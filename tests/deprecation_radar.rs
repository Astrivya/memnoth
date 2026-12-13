//! Receipt tests for F27 deprecation radar.
//!
//! Three receipts: a near-deprecation finding, a correct dry-run diff, and the
//! guarantee that neither entry point writes anything to disk.

use memnoth::deprecation_radar::{NEAR_WINDOW_DAYS, Value, dry_run_migrate, run, scan};
use std::fs;
use std::path::PathBuf;

fn inventory() -> Vec<(String, u64)> {
    vec![
        ("stable-tool".to_string(), 365),
        ("sunset-in-90d".to_string(), 90),
        ("sunset-in-30d".to_string(), 30),
        ("far-tool".to_string(), 120),
        ("sunset-today".to_string(), 0),
    ]
}

#[test]
fn near_deprecation_is_found() {
    assert_eq!(NEAR_WINDOW_DAYS, 90);
    let found = scan(&inventory());

    // The window is inclusive at its edge, a tool at its sunset still counts,
    // and inventory order is preserved. Tools beyond the window are absent.
    assert_eq!(
        found,
        vec!["sunset-in-90d", "sunset-in-30d", "sunset-today"]
    );
    assert!(!found.iter().any(|name| name == "stable-tool"));
    assert!(!found.iter().any(|name| name == "far-tool"));

    // An empty inventory is a clean scan, not a fabricated finding.
    assert!(scan(&[]).is_empty());
}

#[test]
fn dry_run_diff_is_correct() {
    let receipt = dry_run_migrate("legacy-tool");

    assert_eq!(
        receipt.get("schema").and_then(Value::as_str),
        Some("mn-deprecation-radar/1")
    );
    assert_eq!(
        receipt.get("tool").and_then(Value::as_str),
        Some("legacy-tool")
    );
    assert_eq!(receipt.get("dry_run").and_then(Value::as_bool), Some(true));
    assert_eq!(receipt.get("wrote").and_then(Value::as_bool), Some(false));
    assert_eq!(receipt.get("replacement"), Some(&Value::Null));

    let diff = receipt
        .get("diff")
        .and_then(Value::as_arr)
        .expect("diff array");
    assert_eq!(diff.len(), 2);

    // First edit removes the sunset tool reference.
    assert_eq!(diff[0].get("op").and_then(Value::as_str), Some("remove"));
    assert_eq!(diff[0].get("field").and_then(Value::as_str), Some("tool"));
    assert_eq!(
        diff[0].get("from").and_then(Value::as_str),
        Some("legacy-tool")
    );
    assert_eq!(diff[0].get("to"), Some(&Value::Null));

    // Second edit records it as blocked; no replacement is invented.
    assert_eq!(diff[1].get("op").and_then(Value::as_str), Some("add"));
    assert_eq!(
        diff[1].get("field").and_then(Value::as_str),
        Some("blocked_tool")
    );
    assert_eq!(diff[1].get("from"), Some(&Value::Null));
    assert_eq!(
        diff[1].get("to").and_then(Value::as_str),
        Some("legacy-tool")
    );

    assert!(receipt.to_json().contains("\"wrote\":false"));
}

#[test]
fn dry_run_never_writes() {
    let path: PathBuf =
        std::env::temp_dir().join(format!("mn-radar-no-write-{}.txt", std::process::id()));
    let original = b"unchanged inventory bytes";
    fs::write(&path, original).expect("fixture written by the test, not by the radar");
    let backup = path.with_extension("txt.bak");
    let _ = fs::remove_file(&backup);

    let target = path.to_string_lossy().into_owned();
    let args = Value::obj([
        (
            "tools",
            Value::Arr(vec![
                Value::obj([
                    ("name", Value::Str("stable-tool".to_string())),
                    ("days", Value::Num(365)),
                ]),
                Value::Arr(vec![
                    Value::Str("sunset-in-30d".to_string()),
                    Value::Num(30),
                ]),
            ]),
        ),
        ("migrate", Value::Str("sunset-in-30d".to_string())),
        ("target", Value::Str(target.clone())),
    ]);

    let first = run(&args).expect("run succeeds");
    assert_eq!(first.get("wrote").and_then(Value::as_bool), Some(false));
    assert_eq!(first.get("dry_run").and_then(Value::as_bool), Some(true));
    assert_eq!(first.get("scanned").and_then(Value::as_u64), Some(2));
    assert_eq!(
        first.get("target").and_then(Value::as_str),
        Some(target.as_str())
    );

    let findings = first
        .get("findings")
        .and_then(Value::as_arr)
        .expect("findings array");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0], Value::Str("sunset-in-30d".to_string()));

    let migration = first.get("migration").expect("attached migration receipt");
    assert_eq!(migration.get("wrote").and_then(Value::as_bool), Some(false));

    // A dry run is deterministic and side-effect free: a second run renders the
    // same bytes and leaves the named target and its backup path untouched.
    let second = run(&args).expect("second run succeeds");
    assert_eq!(first.to_json(), second.to_json());
    assert_eq!(fs::read(&path).expect("fixture still readable"), original);
    assert!(!backup.exists(), "dry run must not create a backup");

    fs::remove_file(&path).expect("test cleanup");
}
