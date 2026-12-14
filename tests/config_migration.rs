//! MC-57 receipt tests: an upgrade preserves the user's untouched
//! edits, a named edit overrides only the key it names, and the
//! snapshot list retains the prior version (and the snapshots before
//! it) instead of keeping a single overwritten backup.
//!
//! The module is included by path so these tests grade the same pure
//! core the CLI will dispatch to once `src/config_migration.rs` is
//! declared in `lib.rs`. No I/O, no network — only intents, edits and
//! the migration receipts they produce. Every test reads the receipt,
//! because the receipt is the contract a caller sees.

#[path = "../src/config_migration.rs"]
mod config_migration;

use std::collections::BTreeMap;

use config_migration::{Intent, SCHEMA, migrate, run};
use serde_json::json;

fn saved_intent(version: u64, entries: &[(&str, &str)]) -> Intent {
    Intent::new(
        version,
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect::<BTreeMap<_, _>>(),
    )
}

/// An upgrade to a new version carries the user's saved values over
/// verbatim: keys the transaction does not name keep the value the
/// user set, and the receipt names every one of them as preserved.
#[test]
fn upgrade_preserves_untouched_user_edits() {
    let old = saved_intent(
        1,
        &[
            ("editor", "user-editor"),
            ("retries", "7"),
            ("theme", "user-theme"),
        ],
    );

    let receipt = migrate(&old, 2, &[]);

    assert_eq!(receipt["kind"], "config_migration");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["status"], "upgraded");
    assert_eq!(receipt["old_version"], 1);
    assert_eq!(receipt["new_version"], 2);
    assert_eq!(receipt["intent"]["version"], 2);
    assert_eq!(
        receipt["intent"]["entries"],
        json!({
            "editor": "user-editor",
            "retries": "7",
            "theme": "user-theme",
        })
    );
    assert_eq!(receipt["entries"], receipt["intent"]["entries"]);
    assert_eq!(
        receipt["preserved_keys"],
        json!(["editor", "retries", "theme"])
    );
    assert_eq!(receipt["preserved_count"], 3);
    assert_eq!(receipt["overridden_keys"], json!([]));
    assert_eq!(receipt["added_keys"], json!([]));
    assert_eq!(receipt["edit_keys"], json!([]));

    // The same preservation holds through the JSON entry point, with
    // the target version defaulting to the next one.
    let via_run = run(&json!({
        "old": {
            "version": 1,
            "entries": { "editor": "user-editor", "theme": "user-theme" },
        },
    }))
    .expect("a bare old intent must migrate");
    assert_eq!(via_run["status"], "upgraded");
    assert_eq!(via_run["new_version"], 2);
    assert_eq!(
        via_run["intent"]["entries"],
        json!({
            "editor": "user-editor",
            "theme": "user-theme",
        })
    );
    assert_eq!(via_run["preserved_keys"], json!(["editor", "theme"]));
}

/// An edit in the transaction overrides exactly the key it names —
/// and no other. A key the old intent did not have is added, also by
/// name, and the receipt separates overridden from added keys.
#[test]
fn explicit_edit_overrides_named_key_only() {
    let old = saved_intent(
        1,
        &[
            ("editor", "user-editor"),
            ("retries", "7"),
            ("theme", "user-theme"),
        ],
    );
    let edits = vec![
        ("editor".to_string(), "override-editor".to_string()),
        ("pager".to_string(), "user-pager".to_string()),
    ];

    let receipt = migrate(&old, 2, &edits);

    assert_eq!(receipt["intent"]["version"], 2);
    assert_eq!(
        receipt["intent"]["entries"],
        json!({
            "editor": "override-editor",
            "pager": "user-pager",
            "retries": "7",
            "theme": "user-theme",
        })
    );
    assert_eq!(receipt["overridden_keys"], json!(["editor"]));
    assert_eq!(receipt["added_keys"], json!(["pager"]));
    assert_eq!(receipt["edit_keys"], json!(["editor", "pager"]));
    // Untouched keys keep the user's values and are named preserved.
    assert_eq!(receipt["preserved_keys"], json!(["retries", "theme"]));
    assert_eq!(receipt["intent"]["entries"]["theme"], "user-theme");
    assert_eq!(receipt["intent"]["entries"]["retries"], "7");

    let via_run = run(&json!({
        "old": {
            "version": 1,
            "entries": { "editor": "user-editor", "theme": "user-theme" },
        },
        "new_version": 2,
        "edits": { "theme": "override-theme" },
    }))
    .expect("a named object edit must apply");
    assert_eq!(
        via_run["intent"]["entries"],
        json!({
            "editor": "user-editor",
            "theme": "override-theme",
        })
    );
    assert_eq!(via_run["overridden_keys"], json!(["theme"]));
    assert_eq!(via_run["preserved_keys"], json!(["editor"]));
}

/// Every transaction appends a snapshot of the intent it replaces,
/// and snapshots from earlier transactions are retained ahead of it:
/// the list accumulates per transaction rather than one backup being
/// overwritten by the next.
#[test]
fn snapshot_list_retains_prior_version() {
    let old = saved_intent(2, &[("editor", "user-editor"), ("theme", "user-theme")]);

    let receipt = migrate(&old, 3, &[]);
    assert_eq!(
        receipt["snapshots"],
        json!([{
            "version": 2,
            "entries": { "editor": "user-editor", "theme": "user-theme" },
        }])
    );
    assert_eq!(receipt["snapshot_versions"], json!([2]));
    assert_eq!(receipt["snapshot_count"], 1);

    let via_run = run(&json!({
        "old": {
            "version": 2,
            "entries": { "editor": "user-editor", "theme": "user-theme" },
        },
        "new_version": 3,
        "prior_snapshots": [
            { "version": 1, "entries": { "editor": "first-editor" } },
        ],
    }))
    .expect("retained snapshots must carry through the migration");

    assert_eq!(via_run["intent"]["version"], 3);
    // The earlier snapshot is retained first, the prior version (2)
    // is appended after it — nothing was overwritten.
    assert_eq!(
        via_run["snapshots"],
        json!([
            { "version": 1, "entries": { "editor": "first-editor" } },
            {
                "version": 2,
                "entries": { "editor": "user-editor", "theme": "user-theme" },
            },
        ])
    );
    assert_eq!(via_run["snapshot_versions"], json!([1, 2]));
    assert_eq!(via_run["snapshot_count"], 2);
    assert_eq!(via_run["snapshots"][1]["version"], 2);
}
