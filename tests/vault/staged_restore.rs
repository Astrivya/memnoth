//! P0-14 — receipt tests for the restore stage + swap core.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified; wiring `pub mod staged_restore;` into `lib.rs` and adopting the
//! core in `vault.rs` are later steps.

#[allow(dead_code)]
#[path = "../../src/session/staged_restore.rs"]
mod staged_restore;

use std::collections::BTreeMap;

use staged_restore::{Value, checksum, restore};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing field {key} in {value:?}"))
}

fn as_str(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("expected string, got {value:?}"))
}

fn as_bool(value: &Value) -> bool {
    value
        .as_bool()
        .unwrap_or_else(|| panic!("expected boolean, got {value:?}"))
}

fn as_num(value: &Value) -> u64 {
    value
        .as_num()
        .unwrap_or_else(|| panic!("expected number, got {value:?}"))
}

#[test]
fn incremental_checksum_matches_whole_slice() {
    // The file-backed path in vault.rs streams bytes through Checksum; it
    // must produce the same FNV-1a-64 as restore's whole-slice checksum.
    let mut hasher = staged_restore::Checksum::new();
    for chunk in [
        b"restored-".as_slice(),
        b"vault-".as_slice(),
        b"bytes".as_slice(),
    ] {
        hasher.update(chunk);
    }
    assert_eq!(hasher.finish(), checksum(b"restored-vault-bytes"));
}

#[test]
fn good_stage_swaps_live_and_leaves_no_stage() {
    let staged = b"restored-vault-bytes";
    let expected = checksum(staged);
    let mut store: BTreeMap<String, Vec<u8>> =
        BTreeMap::from([("vault.db".to_owned(), b"old-live-bytes".to_vec())]);

    let receipt = restore(&mut store, "vault.db", staged, &expected);

    assert_eq!(
        store.get("vault.db").map(Vec::as_slice),
        Some(staged.as_slice()),
        "verified staged bytes replace the live entry"
    );
    assert!(
        !store.contains_key("vault.db.stage"),
        "the stage entry is consumed by the swap"
    );
    assert_eq!(store.len(), 1);
    assert_eq!(as_str(field(&receipt, "schema")), staged_restore::SCHEMA);
    assert_eq!(
        as_str(field(&receipt, "outcome")),
        staged_restore::OUTCOME_RESTORED
    );
    assert_eq!(as_str(field(&receipt, "live")), "vault.db");
    assert_eq!(as_str(field(&receipt, "stage")), "vault.db.stage");
    assert!(as_bool(field(&receipt, "had_live")));
    assert!(as_bool(field(&receipt, "live_present")));
    assert!(as_bool(field(&receipt, "stage_written")));
    assert!(as_bool(field(&receipt, "stage_removed")));
    assert!(as_bool(field(&receipt, "verified")));
    assert!(as_bool(field(&receipt, "swapped")));
    assert_eq!(as_num(field(&receipt, "staged_bytes")), staged.len() as u64);
    assert_eq!(as_str(field(&receipt, "computed_checksum")), expected);
    assert_eq!(as_str(field(&receipt, "expected_checksum")), expected);
    assert!(
        receipt
            .to_json_string()
            .contains("\"outcome\":\"restored\"")
    );
}

#[test]
fn bad_checksum_leaves_live_untouched_and_no_stage_residue() {
    let live_before = b"original-live-bytes-not-to-be-truncated".to_vec();
    let staged = b"tampered-staged-bytes";
    let bogus_expected = checksum(b"some-other-bytes");
    let mut store: BTreeMap<String, Vec<u8>> =
        BTreeMap::from([("vault.db".to_owned(), live_before.clone())]);

    let receipt = restore(&mut store, "vault.db", staged, &bogus_expected);

    assert_eq!(
        store.get("vault.db"),
        Some(&live_before),
        "live bytes are exactly unchanged on a checksum mismatch"
    );
    assert!(
        !store.contains_key("vault.db.stage"),
        "the rejected stage entry leaves no residue"
    );
    assert_eq!(store.len(), 1);
    assert_eq!(
        as_str(field(&receipt, "outcome")),
        staged_restore::OUTCOME_REFUSED_CHECKSUM_MISMATCH
    );
    assert!(as_bool(field(&receipt, "had_live")));
    assert!(as_bool(field(&receipt, "live_present")));
    assert!(as_bool(field(&receipt, "stage_written")));
    assert!(as_bool(field(&receipt, "stage_removed")));
    assert!(!as_bool(field(&receipt, "verified")));
    assert!(!as_bool(field(&receipt, "swapped")));
    assert_eq!(
        as_str(field(&receipt, "computed_checksum")),
        checksum(staged)
    );
    assert_eq!(as_str(field(&receipt, "expected_checksum")), bogus_expected);
}

#[test]
fn missing_live_is_refused_honestly_and_nothing_is_created() {
    let staged = b"restored-vault-bytes";
    let expected = checksum(staged);
    let mut store: BTreeMap<String, Vec<u8>> =
        BTreeMap::from([("other.db".to_owned(), b"unrelated-entry".to_vec())]);

    let receipt = restore(&mut store, "vault.db", staged, &expected);

    assert!(
        !store.contains_key("vault.db"),
        "a missing live entry is not invented by a refused restore"
    );
    assert!(
        !store.contains_key("vault.db.stage"),
        "nothing is staged when there is no live entry to restore over"
    );
    assert_eq!(
        store.get("other.db").map(Vec::as_slice),
        Some(b"unrelated-entry".as_slice()),
        "unrelated entries are untouched"
    );
    assert_eq!(store.len(), 1);
    assert_eq!(
        as_str(field(&receipt, "outcome")),
        staged_restore::OUTCOME_REFUSED_MISSING_LIVE
    );
    assert_eq!(as_str(field(&receipt, "live")), "vault.db");
    assert_eq!(as_str(field(&receipt, "stage")), "vault.db.stage");
    assert!(!as_bool(field(&receipt, "had_live")));
    assert!(!as_bool(field(&receipt, "live_present")));
    assert!(!as_bool(field(&receipt, "stage_written")));
    assert!(as_bool(field(&receipt, "stage_removed")));
    assert!(!as_bool(field(&receipt, "verified")));
    assert!(!as_bool(field(&receipt, "swapped")));
    assert_eq!(
        as_str(field(&receipt, "computed_checksum")),
        checksum(staged)
    );
    assert_eq!(as_str(field(&receipt, "expected_checksum")), expected);
}
