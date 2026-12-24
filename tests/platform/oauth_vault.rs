//! F112 receipts: `put` stores a hash only, `rotate` replaces the hash
//! and bumps the count, and disclosure is always empty.
//!
//! The module is included by path so this suite compiles and runs before
//! the library wiring lands. Every test reads the receipt returned by
//! `run`, because the receipt is the contract a caller actually sees.

#[path = "../../src/platform/oauth_vault.rs"]
mod oauth_vault;

use oauth_vault::{Grant, SCHEMA, disclosed_secrets, put, rotate, run, sha256_hex};
use serde_json::json;

const SECRET: &str = "s3cr3t-F112-PROBE-8c1d-do-not-store";
const SECRET_SHA256: &str = "2f668d27b3b3cf34ddf2442c99352c9939d1d7efd37ba705e2c147dd2cb9be1a";
const ROTATED: &str = "rotated-F112-PROBE-51ab-do-not-store";
const ROTATED_SHA256: &str = "3f768afa0b0c286d04744127dd5e2dc46735587ebebc7d7effc2cab3fc92dd02";
const ROTATED_AGAIN: &str = "rotated-again-F112-PROBE-77cd-do-not-store";
const ROTATED_AGAIN_SHA256: &str =
    "46307425fbab0d2ef430cf93e0fa48c1e12e3114145c336b8ae872f040c74182";
const SECOND_SECRET: &str = "disclose-F112-PROBE-9f27-do-not-store";
const SECOND_SECRET_SHA256: &str =
    "ac07ee13bbd7d0ceca669921a9be3554d31fba010596306f542a6f70f2a72b83";

/// `put` stores only the SHA-256 of the secret: the digest is returned
/// and recorded, the secret itself is absent from the grant, its
/// `Debug` rendering, and every receipt.
#[test]
fn put_stores_hash_only_receipt() {
    // The hand-rolled digest is pinned to known vectors, including a
    // 56-byte input whose padding spills into a second block.
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );

    let mut grants: Vec<Grant> = Vec::new();
    let stored = put(&mut grants, "deploy-grant", SECRET);

    assert_eq!(stored, SECRET_SHA256);
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].id, "deploy-grant");
    assert_eq!(grants[0].secret_hash, SECRET_SHA256);
    assert_eq!(grants[0].refresh_count, 0);
    assert_eq!(grants[0].secret_hash.len(), 64);
    assert!(
        grants[0]
            .secret_hash
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "the stored value is lowercase hex, not the secret"
    );
    assert!(
        !format!("{:?}", grants).contains(SECRET),
        "the secret must not appear in the grants' Debug rendering"
    );
    assert!(
        !format!("{:?}", grants[0]).contains(SECRET),
        "the secret must not appear in the grant's Debug rendering"
    );

    let receipt = run(&json!({
        "action": "put",
        "id": "deploy-grant",
        "secret": SECRET,
    }))
    .expect("a put must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("put"));
    assert_eq!(receipt["id"], json!("deploy-grant"));
    assert_eq!(receipt["secret_hash"], json!(SECRET_SHA256));
    assert_eq!(receipt["refresh_count"], json!(0));
    assert_eq!(receipt["grants"][0]["secret_hash"], json!(SECRET_SHA256));
    assert_eq!(receipt["disclosed_secrets"], json!([]));
    assert_eq!(receipt["secrets_disclosed"], json!(false));
    assert_eq!(receipt["plaintext_secrets_stored"], json!(0));
    assert!(
        !receipt.to_string().contains(SECRET),
        "the secret must never appear in a put receipt"
    );
    assert!(
        !stored.contains(SECRET),
        "put returns the digest, never the secret"
    );
}

/// `rotate` replaces the stored digest with the new secret's hash and
/// bumps `refresh_count`, through the direct API and through `run`
/// receipts fed from one answer into the next.
#[test]
fn rotate_replaces_hash_and_bumps_count_receipt() {
    let mut grants: Vec<Grant> = Vec::new();
    let original = put(&mut grants, "deploy-grant", SECRET);
    assert_eq!(original, SECRET_SHA256);

    rotate(&mut grants[0], ROTATED);
    assert_eq!(grants[0].secret_hash, ROTATED_SHA256);
    assert_ne!(grants[0].secret_hash, SECRET_SHA256);
    assert_eq!(grants[0].refresh_count, 1);
    let rendered = format!("{:?}", grants);
    assert!(
        !rendered.contains(SECRET),
        "the old secret is gone: {rendered}"
    );
    assert!(
        !rendered.contains(ROTATED),
        "the new secret is hashed, not stored: {rendered}"
    );

    let first = run(&json!({
        "action": "rotate",
        "id": "deploy-grant",
        "new_secret": ROTATED,
        "grants": [{
            "id": "deploy-grant",
            "secret_hash": SECRET_SHA256,
            "refresh_count": 0,
        }],
    }))
    .expect("a rotate must produce a receipt");
    assert_eq!(first["action"], json!("rotate"));
    assert_eq!(first["secret_hash"], json!(ROTATED_SHA256));
    assert_eq!(first["refresh_count"], json!(1));
    assert_eq!(first["grants"][0]["secret_hash"], json!(ROTATED_SHA256));
    assert_eq!(first["grants"][0]["refresh_count"], json!(1));
    assert!(!first.to_string().contains(SECRET));
    assert!(!first.to_string().contains(ROTATED));

    // The grants on the receipt are the vault for the next rotation:
    // rotating again replaces the hash a second time and counts to 2.
    let second = run(&json!({
        "action": "rotate",
        "id": "deploy-grant",
        "new_secret": ROTATED_AGAIN,
        "grants": first["grants"],
    }))
    .expect("a second rotate must produce a receipt");
    assert_eq!(second["secret_hash"], json!(ROTATED_AGAIN_SHA256));
    assert_eq!(second["refresh_count"], json!(2));
    assert_eq!(
        second["grants"][0]["secret_hash"],
        json!(ROTATED_AGAIN_SHA256)
    );
    assert_eq!(second["grants"][0]["refresh_count"], json!(2));
    assert!(!second.to_string().contains(ROTATED));
    assert!(!second.to_string().contains(ROTATED_AGAIN));
    assert_eq!(second["disclosed_secrets"], json!([]));

    // A direct second rotation on the same grant agrees with the receipt.
    rotate(&mut grants[0], ROTATED_AGAIN);
    assert_eq!(grants[0].secret_hash, ROTATED_AGAIN_SHA256);
    assert_eq!(grants[0].refresh_count, 2);
}

/// Disclosure is always empty: no grant's secret is reported, for a
/// populated vault, an empty one, or a `run` receipt carrying a stray
/// secret field in its input.
#[test]
fn disclosure_always_empty_receipt() {
    let mut grants: Vec<Grant> = Vec::new();
    put(&mut grants, "deploy-grant", SECRET);
    put(&mut grants, "backup-grant", SECOND_SECRET);
    rotate(&mut grants[0], ROTATED);
    assert_eq!(grants[1].secret_hash, SECOND_SECRET_SHA256);

    assert_eq!(disclosed_secrets(&grants), Vec::<String>::new());
    assert!(
        disclosed_secrets(&grants).is_empty(),
        "hashes are held, secrets are not: nothing can be disclosed"
    );
    assert!(disclosed_secrets(&[]).is_empty());

    let vault = json!([
        {"id": "deploy-grant", "secret_hash": ROTATED_SHA256, "refresh_count": 1},
        {"id": "backup-grant", "secret_hash": SECOND_SECRET_SHA256, "refresh_count": 0},
    ]);
    for action in ["disclose", "check"] {
        let receipt = run(&json!({
            "action": action,
            "grants": vault,
            "secret": SECRET,
            "raw": SECOND_SECRET,
        }))
        .expect("a disclosure check must produce a receipt");
        assert_eq!(receipt["action"], json!(action));
        assert_eq!(receipt["grant_count"], json!(2));
        assert_eq!(receipt["disclosed_secrets"], json!([]));
        assert_eq!(receipt["disclosure_count"], json!(0));
        assert_eq!(receipt["secrets_disclosed"], json!(false));
        assert_eq!(receipt["secret_values_reported"], json!(false));
        let rendered = receipt.to_string();
        for secret in [SECRET, ROTATED, SECOND_SECRET] {
            assert!(
                !rendered.contains(secret),
                "no secret may appear in a {action} receipt"
            );
        }
    }

    let debug = format!("{:?}", grants);
    for secret in [SECRET, ROTATED, SECOND_SECRET] {
        assert!(
            !debug.contains(secret),
            "no secret may appear in a grant's Debug rendering"
        );
    }
}
