//! F68: a regulatory evidence pack names what was handed over and can be
//! re-checked. The module is included by path so this suite runs before
//! the library wiring lands; every assertion reads the manifest receipt.

#[path = "../../src/features/regulatory_packs.rs"]
mod regulatory_packs;

use regulatory_packs::{Evidence, SCHEMA, pack, run, verify};
use serde_json::{Value, json};

fn evidence() -> Vec<Evidence> {
    vec![
        Evidence::new("ev-1", "audit-log", 1_700_000_000_000),
        Evidence::new("ev-2", "consent", 1_700_000_001_000),
        Evidence::new("ev-3", "audit-log", 1_700_000_002_000),
    ]
}

fn rows_json() -> Value {
    json!([
        {"id": "ev-1", "kind": "audit-log", "at_ms": 1_700_000_000_000_u64},
        {"id": "ev-2", "kind": "consent", "at_ms": 1_700_000_001_000_u64},
        {"id": "ev-3", "kind": "audit-log", "at_ms": 1_700_000_002_000_u64},
    ])
}

/// A pack builds with per-kind counts, the rows in input order, and a
/// deterministic hash: packing the same rows again gives the same manifest.
#[test]
fn pack_builds_with_counts() {
    let manifest = pack(&evidence());

    assert_eq!(manifest["schema"], json!(SCHEMA));
    assert_eq!(manifest["total"], json!(3));
    assert_eq!(
        manifest["counts_by_kind"],
        json!({"audit-log": 2, "consent": 1})
    );
    assert_eq!(manifest["empty"], json!(false));
    let items = manifest["items"]
        .as_array()
        .expect("pack carries its items");
    assert_eq!(items.len(), 3);
    assert_eq!(items[0]["id"], json!("ev-1"));
    assert_eq!(items[1]["kind"], json!("consent"));
    assert_eq!(items[2]["at_ms"], json!(1_700_000_002_000_u64));

    let hash = manifest["hash"].as_str().expect("pack carries a hash");
    assert_eq!(hash.len(), 64, "hash is a SHA-256 hex digest: {hash}");
    assert!(hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(manifest["hash_alg"], json!("sha256"));
    assert_eq!(pack(&evidence()), manifest, "packing is deterministic");
    assert!(verify(&manifest));

    // The Value entry points build the identical manifest from the same rows.
    assert_eq!(
        run(&json!({"items": rows_json()})).expect("pack receipt"),
        manifest
    );
    assert_eq!(run(&rows_json()).expect("bare array receipt"), manifest);
}

/// A tampered item is detected: changing a row after packing breaks the
/// recomputed hash (and counts), on the direct path and through `run`.
#[test]
fn verify_detects_tampered_item() {
    let manifest = pack(&evidence());
    assert!(verify(&manifest));

    let mut tampered = manifest.clone();
    tampered["items"][0]["id"] = json!("ev-other");
    assert!(!verify(&tampered), "a changed id must fail verification");

    let mut retimed = manifest.clone();
    retimed["items"][2]["at_ms"] = json!(1_700_000_999_000_u64);
    assert!(
        !verify(&retimed),
        "a changed timestamp must fail verification"
    );

    let receipt =
        run(&json!({"action": "verify", "pack": tampered})).expect("verification receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("verify"));
    assert_eq!(receipt["verified"], json!(false));

    let clean = run(&json!({"action": "verify", "pack": manifest}))
        .expect("verification receipt for the intact pack");
    assert_eq!(clean["verified"], json!(true));
    assert_eq!(clean["total"], json!(3));
}

/// An empty pack is honest: it says it is empty, carries no counts and
/// no items, still hashes the empty manifest, and never verifies as a
/// non-empty pack once a row is slipped into it.
#[test]
fn empty_pack_is_honest() {
    let manifest = pack(&[]);

    assert_eq!(manifest["schema"], json!(SCHEMA));
    assert_eq!(manifest["total"], json!(0));
    assert_eq!(manifest["counts_by_kind"], json!({}));
    assert_eq!(manifest["items"], json!([]));
    assert_eq!(manifest["empty"], json!(true));
    let note = manifest["note"].as_str().expect("empty pack states why");
    assert!(
        note.contains("no evidence"),
        "note must be explicit: {note}"
    );
    let hash = manifest["hash"].as_str().expect("empty pack still hashes");
    assert_eq!(hash.len(), 64);
    assert!(verify(&manifest), "an honest empty pack verifies as empty");

    assert_eq!(
        run(&json!({"items": []})).expect("empty pack receipt"),
        manifest
    );
    assert!(
        run(&json!({})).is_err(),
        "missing items is not an empty pack"
    );

    let mut slipped = manifest.clone();
    slipped["items"] = json!([{"id": "ev-1", "kind": "audit-log", "at_ms": 1}]);
    assert!(
        !verify(&slipped),
        "an item slipped into an empty pack must fail verification"
    );
}
