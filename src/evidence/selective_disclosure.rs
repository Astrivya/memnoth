//! Wave-6 F63 selective-disclosure proofs: reveal named claims, commit to the rest.
//!
//! [`present`] takes the full claim set and the names the holder chooses to
//! reveal. A revealed claim appears with its value; every other claim appears
//! only as a SHA-256 commitment to its name and value, so a verifier can check
//! a revealed value against its commitment and check the whole set against a
//! root hash, without learning any hidden value.
//!
//! # What this proves, and what it does not
//!
//! [`verify`] recomputes each revealed claim's hash and the root over every
//! listed hash. A changed revealed value, a swapped hidden hash and a changed
//! root all fail. It cannot confirm a hidden value: by construction it never
//! sees one. A commitment is also not encryption — anyone who can guess a
//! hidden name/value pair can test the guess against the hash. This binds a
//! disclosed claim to the set it was presented from; it does not hide a
//! low-entropy value from a guesser.
//!
//! # Pure core
//!
//! This module reads no files, touches no network and holds no state. Claims
//! and reveal names arrive as values, and the presentation leaves as a
//! `serde_json::Value` the caller may print, store or send.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Schema tag written into every presentation this module emits.
pub const SCHEMA: &str = "mn-selective-disclosure/1";

/// SHA-256 commitment to one claim, hex encoded.
///
/// The schema tag domains the hash to this format, and the separator keeps
/// the name/value boundary unambiguous for ordinary claim strings.
fn claim_hash(name: &str, value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(SCHEMA.as_bytes());
    hasher.update(b"\n");
    hasher.update(name.as_bytes());
    hasher.update(b"\0");
    hasher.update(value.as_bytes());
    hex::encode(hasher.finalize())
}

/// SHA-256 over the `(name, hash)` commitments, sorted by name then hash.
///
/// Sorting makes the root a function of the claim set rather than of the
/// order claims were listed in, so the same claims presented in a different
/// order still verify against the same root.
fn root_hash(commitments: &[(String, String)]) -> String {
    let mut sorted: Vec<(String, String)> = commitments.to_vec();
    sorted.sort();
    let mut hasher = Sha256::new();
    hasher.update(SCHEMA.as_bytes());
    hasher.update(b"\nroot\n");
    for (name, hash) in &sorted {
        hasher.update(name.as_bytes());
        hasher.update(b"=");
        hasher.update(hash.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

/// Present `claims`, revealing only the names listed in `reveal`.
///
/// Claims are listed in the order supplied. A claim whose name appears in
/// `reveal` carries its `value`; every other claim carries only its `hash`
/// commitment and no value field at all, so a hidden value cannot leak
/// through a stray key. Names in `reveal` that match no claim reveal
/// nothing: an unknown name invents no claim. The `root` binds every listed
/// hash, revealed and hidden alike.
pub fn present(claims: &[(String, String)], reveal: &[String]) -> Value {
    let mut listed = Vec::with_capacity(claims.len());
    let mut commitments = Vec::with_capacity(claims.len());
    for (name, value) in claims {
        let hash = claim_hash(name, value);
        commitments.push((name.clone(), hash.clone()));
        if reveal.contains(name) {
            listed.push(json!({
                "name": name,
                "state": "revealed",
                "value": value,
                "hash": hash,
            }));
        } else {
            listed.push(json!({
                "name": name,
                "state": "hidden",
                "hash": hash,
            }));
        }
    }
    json!({
        "schema": SCHEMA,
        "claims": listed,
        "root": root_hash(&commitments),
    })
}

/// Whether `p` is a presentation whose revealed claims match their
/// commitments and whose root matches every listed hash.
///
/// Fail-closed on shape: a wrong schema, a missing or malformed hash, an
/// unknown state, a revealed claim without a value, and a hidden claim
/// carrying a value all answer `false`, as does any root mismatch. A hidden
/// claim whose hash was replaced still fails, because the root no longer
/// matches the listed hashes.
pub fn verify(p: &Value) -> bool {
    let Some(document) = p.as_object() else {
        return false;
    };
    if document.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return false;
    }
    let Some(claims) = document.get("claims").and_then(Value::as_array) else {
        return false;
    };
    let Some(root) = document.get("root").and_then(Value::as_str) else {
        return false;
    };
    if !is_hash(root) {
        return false;
    }
    let mut commitments = Vec::with_capacity(claims.len());
    for claim in claims {
        let Some(entry) = claim.as_object() else {
            return false;
        };
        let Some(name) = entry.get("name").and_then(Value::as_str) else {
            return false;
        };
        let Some(hash) = entry.get("hash").and_then(Value::as_str) else {
            return false;
        };
        if !is_hash(hash) {
            return false;
        }
        match entry.get("state").and_then(Value::as_str) {
            Some("revealed") => {
                let Some(value) = entry.get("value").and_then(Value::as_str) else {
                    return false;
                };
                if claim_hash(name, value) != hash {
                    return false;
                }
            }
            Some("hidden") => {
                if entry.contains_key("value") {
                    return false;
                }
            }
            _ => return false,
        }
        commitments.push((name.to_string(), hash.to_string()));
    }
    root_hash(&commitments) == root
}

/// Whether `text` is a SHA-256 digest in hex: 64 hex characters.
fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.chars().all(|ch| ch.is_ascii_hexdigit())
}
