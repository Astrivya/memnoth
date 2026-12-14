//! Wave-6 F112 OAuth vault: per-grant custody where only a hash is kept.
//!
//! A [`Grant`] names one credential grant by `id` and records only the
//! SHA-256 hex digest of its secret in `secret_hash`, plus how many times
//! the secret has been rotated (`refresh_count`). The secret itself is
//! never stored in the grant, never returned by [`put`], and never
//! appears in a receipt: [`put`] returns the digest it stored, [`rotate`]
//! replaces the digest and bumps the count, and [`disclosed_secrets`]
//! always answers empty, so no secret leaves keyring custody through
//! this module. The digest is computed with the std-only SHA-256 below;
//! this module performs no I/O, so keyring persistence belongs to the
//! caller, which stores grants already reduced to hashes.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-oauth-vault/1";

/// One grant under keyring custody: an id, the hash of its secret, and
/// how many times that secret has been rotated. There is deliberately
/// no field that can hold the secret itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// The grant's identifier, as supplied to [`put`].
    pub id: String,
    /// Lowercase hex SHA-256 of the current secret. The secret is not
    /// recoverable from this value and does not leave custody with it.
    pub secret_hash: String,
    /// Number of rotations applied by [`rotate`]; enrolment via [`put`]
    /// starts at 0.
    pub refresh_count: u64,
}

/// Store `secret` for grant `id` as its SHA-256 hex digest only, and
/// return that digest.
///
/// If a grant with `id` already exists, its digest is replaced and its
/// `refresh_count` is preserved; otherwise a new grant with a count of
/// 0 is appended. The secret is hashed and dropped: it is not stored,
/// returned, or reachable from the grant afterwards.
pub fn put(grants: &mut Vec<Grant>, id: &str, secret: &str) -> String {
    let secret_hash = sha256_hex(secret.as_bytes());
    if let Some(existing) = grants.iter_mut().find(|grant| grant.id == id) {
        existing.secret_hash = secret_hash.clone();
    } else {
        grants.push(Grant {
            id: id.to_string(),
            secret_hash: secret_hash.clone(),
            refresh_count: 0,
        });
    }
    secret_hash
}

/// Rotate a grant onto `new_secret`: replace its stored digest with the
/// SHA-256 of the new secret and bump `refresh_count` by one. The old
/// digest is gone, so the previous secret no longer matches the grant.
pub fn rotate(grant: &mut Grant, new_secret: &str) {
    grant.secret_hash = sha256_hex(new_secret.as_bytes());
    grant.refresh_count = grant.refresh_count.saturating_add(1);
}

/// The secrets that leak out of custody for `grants`: always empty.
///
/// Grants hold digests, not secrets, so there is nothing to disclose.
/// This holds for every input, including an empty vault.
pub fn disclosed_secrets(_grants: &[Grant]) -> Vec<String> {
    Vec::new()
}

/// Lowercase hex SHA-256 of `bytes`, computed with the standard library
/// only (no digest crate), so custody does not depend on one.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = sha256(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// SHA-256 (FIPS 180-4) over `input`, implemented directly.
fn sha256(input: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(input.len() + 72);
    padded.extend_from_slice(input);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            *word = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) = (
            state[0], state[1], state[2], state[3], state[4], state[5], state[6], state[7],
        );
        for i in 0..64 {
            let sum1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(sum1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let sum0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = sum0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut digest = [0u8; 32];
    for (i, word) in state.iter().enumerate() {
        digest[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

/// One grant as receipt JSON: id and digest only, never a secret.
fn grant_json(grant: &Grant) -> Value {
    json!({
        "id": grant.id,
        "secret_hash": grant.secret_hash,
        "refresh_count": grant.refresh_count,
    })
}

/// The receipt shared by every action, built from grants already
/// reduced to digests. `disclosed_secrets` is whatever
/// [`disclosed_secrets`] answers for them, which is always empty.
fn receipt(action: &str, grants: &[Grant]) -> Value {
    let disclosed = disclosed_secrets(grants);
    json!({
        "schema": SCHEMA,
        "action": action,
        "grants": grants.iter().map(grant_json).collect::<Vec<_>>(),
        "grant_count": grants.len(),
        "disclosed_secrets": disclosed,
        "disclosure_count": 0,
        "secrets_disclosed": false,
        "secret_values_reported": false,
        "plaintext_secrets_stored": 0,
    })
}

/// A required string field. Errors name the field only, never a value.
fn required_string(input: &Value, key: &str) -> Result<String> {
    match input.get(key) {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => bail!("`{key}` must be a string"),
        None => bail!("`{key}` is required for this action"),
    }
}

/// The vault carried in an input: absent means empty, a wrong shape is
/// an error. Entries are grants whose `secret_hash` is a digest as
/// [`put`] stored it; `refresh_count` defaults to 0 when absent.
fn parse_grants(input: &Value) -> Result<Vec<Grant>> {
    match input.get("grants") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(entries)) => {
            let mut grants = Vec::with_capacity(entries.len());
            for entry in entries {
                if !entry.is_object() {
                    bail!("`grants` entries must be objects");
                }
                let id = match entry.get("id") {
                    Some(Value::String(text)) => text.clone(),
                    Some(_) => bail!("grant `id` must be a string"),
                    None => bail!("grant `id` is required"),
                };
                let secret_hash = match entry.get("secret_hash") {
                    None | Some(Value::Null) => String::new(),
                    Some(Value::String(text)) => text.clone(),
                    Some(_) => bail!("grant `secret_hash` must be a string"),
                };
                let refresh_count = match entry.get("refresh_count") {
                    None | Some(Value::Null) => 0,
                    Some(value) => match value.as_u64() {
                        Some(count) => count,
                        None => bail!("grant `refresh_count` must be a non-negative integer"),
                    },
                };
                grants.push(Grant {
                    id,
                    secret_hash,
                    refresh_count,
                });
            }
            Ok(grants)
        }
        Some(_) => bail!("`grants` must be an array"),
    }
}

/// CLI-shaped entry point: an OAuth-vault receipt from JSON.
///
/// Accepted actions, over the grants carried in `grants` (objects with
/// `id`, `secret_hash` and optional `refresh_count`; absent means an
/// empty vault):
///
/// - `{"action": "put", "id": ..., "secret": ...}` — enrol or replace
///   one grant via [`put`]; the receipt carries its digest and count.
/// - `{"action": "rotate", "id": ..., "new_secret": ...}` — rotate one
///   existing grant via [`rotate`]; `secret` is accepted in place of
///   `new_secret`. An unknown `id` is an error.
/// - `{"action": "disclose", ...}` — the same receipt, answering what
///   would be disclosed: always nothing.
/// - `{"action": "check", ...}` — the default when `action` is absent;
///   reports the vault as carried, disclosing nothing.
///
/// Only `action`, `grants`, `id`, `secret` and `new_secret` are read;
/// any other field is ignored, so a stray secret dropped into the
/// input cannot reach the receipt. Every receipt carries `schema`,
/// `action`, `grants` (digests and counts only), `grant_count`,
/// `disclosed_secrets` (always `[]`), `disclosure_count` (always 0),
/// `secrets_disclosed` (always false), `secret_values_reported`
/// (always false) and `plaintext_secrets_stored` (always 0); `put`
/// and `rotate` receipts also carry the affected `id`, `secret_hash`
/// and `refresh_count`.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("an oauth-vault call needs a JSON object");
    }
    let action = match input.get("action") {
        None | Some(Value::Null) => "check",
        Some(Value::String(label)) => match label.as_str() {
            "put" | "store" | "enroll" => "put",
            "rotate" | "refresh" => "rotate",
            "disclose" | "disclosed" | "disclosed_secrets" => "disclose",
            "check" | "status" | "list" => "check",
            _ => bail!("`action` must be `put`, `rotate`, `disclose`, or `check`"),
        },
        Some(_) => bail!("`action` must be a string"),
    };

    let mut grants = parse_grants(input)?;
    match action {
        "put" => {
            let id = required_string(input, "id")?;
            let secret = required_string(input, "secret")?;
            let secret_hash = put(&mut grants, &id, &secret);
            let refresh_count = grants
                .iter()
                .find(|grant| grant.id == id)
                .map(|grant| grant.refresh_count)
                .unwrap_or(0);
            let mut report = receipt(action, &grants);
            if let Some(object) = report.as_object_mut() {
                let id_value = json!(id);
                let hash_value = json!(secret_hash);
                object.insert("id".to_string(), id_value);
                object.insert("secret_hash".to_string(), hash_value);
                object.insert("refresh_count".to_string(), json!(refresh_count));
            }
            Ok(report)
        }
        "rotate" => {
            let id = required_string(input, "id")?;
            let new_secret = match input.get("new_secret").or_else(|| input.get("secret")) {
                Some(Value::String(text)) => text.clone(),
                Some(_) => bail!("`new_secret` must be a string"),
                None => bail!("`new_secret` is required for this action"),
            };
            let grant = match grants.iter_mut().find(|grant| grant.id == id) {
                Some(grant) => grant,
                None => bail!("`id` does not name a known grant"),
            };
            rotate(grant, &new_secret);
            let secret_hash = grant.secret_hash.clone();
            let refresh_count = grant.refresh_count;
            let mut report = receipt(action, &grants);
            if let Some(object) = report.as_object_mut() {
                let id_value = json!(id);
                let hash_value = json!(secret_hash);
                object.insert("id".to_string(), id_value);
                object.insert("secret_hash".to_string(), hash_value);
                object.insert("refresh_count".to_string(), json!(refresh_count));
            }
            Ok(report)
        }
        _ => Ok(receipt(action, &grants)),
    }
}
