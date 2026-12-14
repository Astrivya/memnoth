//! Wave-6 F67 — Local-first audit export: a signed-shaped envelope over audit events.
//!
//! This is a distinct surface from `audit_cmd`, which copies the engine's
//! hash-chained JSONL unchanged. Here an in-memory slice of events is wrapped
//! in an envelope that anchors a chain hash over those events and an honest
//! event count inside a `signature`-shaped digest, so a verifier can detect an
//! edit to an event, to the count, or to the anchor itself.
//!
//! The `signature` field is deliberately an *unkeyed* content anchor — a
//! `sha256:` digest over the canonical body — not a secret-key signature. It
//! answers "did this envelope change", never "who signed it". Chain hashes use
//! the same `sha256:<hex>` shape as the call-receipt surface.

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

/// Schema marker for this export surface.
pub const EXPORT_SCHEMA: &str = "mn-audit-export/1";

/// Recursively sort object keys so JSON key order never changes a digest.
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut sorted = Map::new();
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                sorted.insert(key.clone(), canonical(&map[key]));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        other => other.clone(),
    }
}

/// Canonical, deterministic JSON text for hashing.
fn canonical_text(value: &Value) -> String {
    serde_json::to_string(&canonical(value)).unwrap_or_default()
}

/// Wrap a digest in the repository's `sha256:<hex>` shape.
fn prefixed(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(7 + bytes.len() * 2);
    out.push_str("sha256:");
    out.push_str(&hex::encode(bytes));
    out
}

/// Fold the events in order into one chain hash: every step hashes the
/// previous digest together with the canonical JSON of the next event. The
/// seed is a hash of the schema, so an empty export is deterministic and a
/// chain from this surface cannot collide with another protocol's chain.
pub fn chain_hash(events: &[Value]) -> String {
    let mut prev: Vec<u8> = Sha256::digest(EXPORT_SCHEMA.as_bytes()).to_vec();
    for event in events {
        let mut hasher = Sha256::new();
        hasher.update(&prev);
        hasher.update(canonical_text(event).as_bytes());
        prev = hasher.finalize().to_vec();
    }
    prefixed(&prev)
}

/// Build a signed-shaped export over `events`.
///
/// The body carries the schema, the honest count (`events.len()`), the chain
/// hash over the events, and the events themselves. The `signature` is then a
/// digest of the canonical body with that field absent, anchoring all four.
pub fn build(events: &[Value]) -> Value {
    let mut body = json!({
        "schema": EXPORT_SCHEMA,
        "event_count": events.len(),
        "chain_hash": chain_hash(events),
        "events": events,
    });
    let signature = prefixed(&Sha256::digest(canonical_text(&body).as_bytes()));
    body.as_object_mut()
        .expect("the export body is an object")
        .insert("signature".to_string(), Value::String(signature));
    body
}

/// Verify an export against its own anchor.
///
/// Returns true only when the schema is known, the declared count equals the
/// number of events actually present, the stored chain hash equals a fresh
/// fold over those events, and the signature matches the canonical body with
/// the signature removed. Any edit to an event, the count, or an anchor fails.
pub fn verify(export: &Value) -> bool {
    let Some(object) = export.as_object() else {
        return false;
    };
    if object.get("schema").and_then(Value::as_str) != Some(EXPORT_SCHEMA) {
        return false;
    }
    let Some(signature) = object.get("signature").and_then(Value::as_str) else {
        return false;
    };
    let Some(events) = object.get("events").and_then(Value::as_array) else {
        return false;
    };
    let Some(count) = object.get("event_count").and_then(Value::as_u64) else {
        return false;
    };
    if count != events.len() as u64 {
        return false;
    }
    let expected_chain = chain_hash(events);
    if object.get("chain_hash").and_then(Value::as_str) != Some(expected_chain.as_str()) {
        return false;
    }
    let mut body = object.clone();
    body.remove("signature");
    let expected_signature = prefixed(&Sha256::digest(
        canonical_text(&Value::Object(body)).as_bytes(),
    ));
    signature == expected_signature
}
