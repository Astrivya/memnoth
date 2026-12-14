//! Offboarding time capsule: seal a departing owner's items, revive by name (F45).
//!
//! When someone leaves, their items are sealed into a capsule that carries
//! counts only in its human-readable text — item contents and ids are never
//! shown there. [`seal`] records the sealing `owner` as the capsule's named
//! reviver and stores the items encoded, not in plaintext, with a checksum.
//! [`revive`] recovers the items only when the supplied `reviver` is exactly
//! that named reviver; anyone else gets a refusal receipt and no items.
//!
//! The encoding is a reversible, reviver-keyed obfuscation for this pure
//! receipt layer, verified by checksum and count on revival. It is not a
//! substitute for encrypted storage at rest. This module has no files, no
//! clock, no network and no model.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-offboarding-capsule/1";

/// FNV-1a 64-bit hash of `bytes`, rendered by callers as 16 hex digits.
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Checksum of a plaintext payload, as 16 lowercase hex digits.
fn checksum(payload: &[u8]) -> String {
    format!("{:016x}", fnv1a64(payload))
}

/// Deterministic byte stream derived from the named reviver, used to encode
/// the payload so the correct reviver name is required to decode it.
fn keystream(reviver: &str, len: usize) -> Vec<u8> {
    let mut state = fnv1a64(format!("{SCHEMA}:{reviver}").as_bytes());
    if state == 0 {
        state = 1;
    }
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let mixed = state.wrapping_mul(0x2545_f491_4f6c_dd1d);
        out.push((mixed >> 56) as u8);
    }
    out
}

/// XOR `payload` with the reviver keystream and render it as lowercase hex.
fn encode_payload(reviver: &str, payload: &[u8]) -> String {
    let keys = keystream(reviver, payload.len());
    let mut hex = String::with_capacity(payload.len() * 2);
    for (byte, key) in payload.iter().zip(keys.iter()) {
        let encoded = byte ^ key;
        hex.push(char::from_digit(u32::from(encoded >> 4), 16).unwrap_or('0'));
        hex.push(char::from_digit(u32::from(encoded & 0x0f), 16).unwrap_or('0'));
    }
    hex
}

/// Inverse of [`encode_payload`]; `None` for odd-length or non-hex input.
fn decode_payload(reviver: &str, hex: &str) -> Option<Vec<u8>> {
    let bytes: Vec<u8> = hex.as_bytes().to_vec();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut payload = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks(2) {
        let hi = char::from(pair[0]).to_digit(16)?;
        let lo = char::from(pair[1]).to_digit(16)?;
        payload.push(((hi << 4) | lo) as u8);
    }
    let keys = keystream(reviver, payload.len());
    for (byte, key) in payload.iter_mut().zip(keys.iter()) {
        *byte ^= key;
    }
    Some(payload)
}

/// The named reviver recorded in a capsule: `reviver`, falling back to `owner`.
fn named_reviver(capsule: &Value) -> &str {
    capsule
        .get("reviver")
        .and_then(Value::as_str)
        .or_else(|| capsule.get("owner").and_then(Value::as_str))
        .unwrap_or("")
}

/// Seal `items` into an offboarding capsule under `owner`.
///
/// The returned receipt carries the item count (and a reconciling `counts`
/// object) plus an encoded payload and checksum. Neither the receipt text nor
/// any other field contains the item strings in plaintext.
pub fn seal(owner: &str, items: &[String]) -> Value {
    let payload = serde_json::to_vec(&json!(items)).unwrap_or_else(|_| b"[]".to_vec());
    let count = items.len();
    json!({
        "schema": SCHEMA,
        "op": "seal",
        "owner": owner,
        "reviver": owner,
        "sealed": true,
        "count": count,
        "counts": { "items": count, "sealed": count },
        "payload_hex": encode_payload(owner, &payload),
        "payload_len": payload.len(),
        "checksum": checksum(&payload),
        "text": format!(
            "sealed offboarding capsule for '{owner}': {count} item(s) sealed for the named reviver '{owner}'; item contents are not shown"
        ),
    })
}

/// Refusal receipt: no items are recovered.
fn refused(reviver: &str, named: &str, sealed_count: u64, reason: String) -> Value {
    json!({
        "schema": SCHEMA,
        "op": "revive",
        "reviver": reviver,
        "named_reviver": named,
        "revived": false,
        "count": sealed_count,
        "recovered_count": 0,
        "counts": { "sealed": sealed_count, "recovered": 0 },
        "items": [],
        "reason": reason,
        "text": format!(
            "revival refused for '{reviver}': {sealed_count} item(s) remain sealed; no item contents are shown"
        ),
    })
}

/// Revive a sealed capsule, recovering its items only for the named reviver.
///
/// A `reviver` other than the capsule's named reviver is refused with an
/// auditable receipt and an empty item list. For the named reviver the payload
/// is decoded and its checksum and count are verified before anything is
/// returned, so a tampered or malformed capsule revives nothing.
pub fn revive(c: &Value, reviver: &str) -> Value {
    let named = named_reviver(c).to_string();
    let sealed_count = c.get("count").and_then(Value::as_u64).unwrap_or(0);
    if reviver != named {
        return refused(
            reviver,
            &named,
            sealed_count,
            format!(
                "only the named reviver '{named}' may revive this capsule; '{reviver}' is refused"
            ),
        );
    }
    let Some(hex) = c.get("payload_hex").and_then(Value::as_str) else {
        return refused(
            reviver,
            &named,
            sealed_count,
            "capsule payload is missing".to_string(),
        );
    };
    let Some(payload) = decode_payload(reviver, hex) else {
        return refused(
            reviver,
            &named,
            sealed_count,
            "capsule payload is malformed".to_string(),
        );
    };
    let expected = c.get("checksum").and_then(Value::as_str).unwrap_or("");
    if checksum(&payload) != expected {
        return refused(
            reviver,
            &named,
            sealed_count,
            "capsule checksum mismatch; nothing was recovered".to_string(),
        );
    }
    let items: Vec<Value> = match serde_json::from_slice::<Value>(&payload) {
        Ok(Value::Array(values)) if values.iter().all(Value::is_string) => values,
        _ => {
            return refused(
                reviver,
                &named,
                sealed_count,
                "capsule payload does not hold an item list".to_string(),
            );
        }
    };
    if items.len() as u64 != sealed_count {
        return refused(
            reviver,
            &named,
            sealed_count,
            format!(
                "sealed count {sealed_count} does not reconcile with {} recovered item(s)",
                items.len()
            ),
        );
    }
    let recovered = items.len();
    json!({
        "schema": SCHEMA,
        "op": "revive",
        "reviver": reviver,
        "named_reviver": named,
        "revived": true,
        "count": sealed_count,
        "recovered_count": recovered,
        "counts": { "sealed": sealed_count, "recovered": recovered },
        "items": items,
        "reason": format!("named reviver '{reviver}' revived the capsule; {recovered} item(s) recovered"),
        "text": format!(
            "revived offboarding capsule for '{reviver}': {recovered} item(s) recovered; item contents are not shown in text"
        ),
    })
}

/// Read a required array-of-strings field from an arguments object.
fn as_strings(args: &Value, key: &str) -> Result<Vec<String>> {
    let array = args
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing '{key}' string array"))?;
    array
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| anyhow!("'{key}' must contain only strings"))
        })
        .collect()
}

/// CLI-shaped entry point: turn a `seal` or `revive` request into a receipt.
///
/// `seal` takes `owner` and an `items` string array. `revive` takes a nested
/// `capsule` object and the requesting `reviver` (flat capsule fields at the
/// top level are also accepted). A missing, ill-typed or unknown field is an
/// error rather than a silent default, so malformed input can never be
/// mistaken for a successful seal or revival. A wrong-reviver revival is not
/// an error: it is a refusal receipt with no items.
pub fn run(args: &Value) -> Result<Value> {
    let op = args
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'op' string"))?;
    match op {
        "seal" => {
            let owner = args
                .get("owner")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("missing 'owner' string"))?;
            Ok(seal(owner, &as_strings(args, "items")?))
        }
        "revive" => {
            let reviver = args
                .get("reviver")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("missing 'reviver' string"))?;
            let capsule = args.get("capsule").unwrap_or(args);
            Ok(revive(capsule, reviver))
        }
        other => Err(anyhow!("unknown op '{other}'")),
    }
}
