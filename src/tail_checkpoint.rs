//! Wave-6 HA-40 — signed tail checkpoint for a live audit trail, verified offline.
//!
//! An audit trail that stays open while it is written needs a way for a
//! reader with no live service to check that the tail they are holding is
//! the tail that was sealed. This module is that check, and only that
//! check: it seals a list of events into a small checkpoint and verifies a
//! presented list against a checkpoint. It performs no I/O, reads no
//! clock, and keeps no state between calls.
//!
//! Two values are sealed:
//!
//! * **`head_hash`** — a SHA-256 chain over the events in order. Each step
//!   hashes the previous head, the event's position, a length prefix, and
//!   the event bytes, so the order of events is part of the digest.
//! * **`sig`** — a keyed digest, built HMAC-style from the same SHA-256,
//!   over the domain separator, the event count, and the head bytes.
//!
//! Verification recomputes **both** values from the presented events and
//! compares them to the checkpoint. That recomputation is what makes the
//! three attacks below fail:
//!
//! * **Truncation** — presenting fewer events than the count sealed in the
//!   checkpoint fails the count check before any hash is compared, and
//!   would fail the head comparison as well.
//! * **Fork** — presenting the same events reordered fails the head
//!   comparison, because position is bound into every chain step.
//! * **Reseal** — the head is unkeyed, so anyone can recompute it for a
//!   truncated or forked list; the signature is not. A checkpoint resealed
//!   under a guessed secret carries a correct head and a wrong signature,
//!   and verification under the real secret refuses it.
//!
//! The checkpoint contains no secret and no event text: only the count,
//! the head, and the signature. A failure is a `false` from [`verify`], or
//! an `ok: false` receipt from [`run`], never an exception a caller might
//! mistake for success.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Schema tag written into every checkpoint and receipt this module emits.
pub const SCHEMA: &str = "mn-tail-checkpoint/1";

/// Domain separator bound into the genesis head and the signed bytes, so a
/// digest produced for another purpose never verifies here.
const DOMAIN: &[u8] = b"mn-tail-checkpoint/1\0";

/// HMAC block size in bytes (SHA-256).
const BLOCK: usize = 64;

/// Chain `events` in order into a head digest.
///
/// The chain starts at the SHA-256 of the domain separator and a genesis
/// marker, so even the empty list has a definite head. Each step hashes
/// the previous head, the zero-based position, and a length-prefixed
/// event, which binds both content and order.
fn head_hash(events: &[String]) -> [u8; 32] {
    let mut frame = Vec::with_capacity(DOMAIN.len() + 8);
    frame.extend_from_slice(DOMAIN);
    frame.extend_from_slice(b"genesis");
    let mut head = sha256(&frame);
    for (index, event) in events.iter().enumerate() {
        let mut frame = Vec::with_capacity(32 + 8 + 8 + event.len());
        frame.extend_from_slice(&head);
        frame.extend_from_slice(&(index as u64).to_be_bytes());
        frame.extend_from_slice(&(event.len() as u64).to_be_bytes());
        frame.extend_from_slice(event.as_bytes());
        head = sha256(&frame);
    }
    head
}

/// The keyed digest over a checkpoint's count and head.
///
/// The message is the domain separator, the event count, and the raw head
/// bytes; the key is `secret`. Changing the count or any chained event
/// changes the head and therefore the signature.
fn sig_for(secret: &str, count: u64, head: &[u8; 32]) -> [u8; 32] {
    let mut message = Vec::with_capacity(DOMAIN.len() + 8 + 32);
    message.extend_from_slice(DOMAIN);
    message.extend_from_slice(&count.to_be_bytes());
    message.extend_from_slice(head);
    hmac_sha256(secret.as_bytes(), &message)
}

/// Seal `events` under `secret` into a tail checkpoint.
///
/// Returns a JSON object with `schema`, `event_count`, `head_hash`, and
/// `sig`. The events themselves and the secret are not in the value: a
/// checkpoint can be handed to a verifier who holds only the secret.
pub fn checkpoint(events: &[String], secret: &str) -> Value {
    let head = head_hash(events);
    let sig = sig_for(secret, events.len() as u64, &head);
    json!({
        "schema": SCHEMA,
        "event_count": events.len(),
        "head_hash": hex_of(&head),
        "sig": hex_of(&sig),
    })
}

/// Check `events` against checkpoint `cp` under `secret`.
///
/// Recomputes the head chain and the keyed digest from the presented
/// events and compares both to the checkpoint, in constant time. A
/// truncated list fails on the count, a reordered list fails on the head,
/// and a list resealed under a different secret fails on the signature.
/// Any malformed checkpoint field is a `false`, not an error.
pub fn verify(events: &[String], cp: &Value, secret: &str) -> bool {
    if cp.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return false;
    }
    let Some(count) = cp.get("event_count").and_then(Value::as_u64) else {
        return false;
    };
    if count != events.len() as u64 {
        return false;
    }
    let Some(presented_head) = cp
        .get("head_hash")
        .and_then(Value::as_str)
        .and_then(hex_decode)
    else {
        return false;
    };
    let Some(presented_sig) = cp
        .get("sig")
        .or_else(|| cp.get("mac"))
        .or_else(|| cp.get("digest"))
        .and_then(Value::as_str)
        .and_then(hex_decode)
    else {
        return false;
    };

    let expected_head = head_hash(events);
    if !constant_time_eq(&presented_head, &expected_head) {
        return false;
    }
    let expected_sig = sig_for(secret, count, &expected_head);
    constant_time_eq(&presented_sig, &expected_sig)
}

/// A required string field. Errors name the field only, never a value.
fn required_string(input: &Value, key: &str) -> Result<String> {
    match input.get(key) {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => bail!("`{key}` must be a string"),
        None => bail!("`{key}` is required for this call"),
    }
}

/// The event list carried in an input: required, an array, strings only.
fn events_from(input: &Value) -> Result<Vec<String>> {
    match input.get("events") {
        Some(Value::Array(rows)) => {
            let mut events = Vec::with_capacity(rows.len());
            for row in rows {
                match row.as_str() {
                    Some(text) => events.push(text.to_string()),
                    None => bail!("`events` entries must be strings"),
                }
            }
            Ok(events)
        }
        Some(_) => bail!("`events` must be an array of strings"),
        None => bail!("`events` is required for this call"),
    }
}

/// Reject a checkpoint whose sealed fields cannot be read at all.
///
/// A well-formed checkpoint that merely does not match the presented
/// events is not an error here: [`verify`] answers `false` for it and
/// [`run`] reports `ok: false`. Only a checkpoint missing the fields the
/// comparison needs is a caller error.
fn validate_checkpoint_shape(cp: &Value) -> Result<()> {
    if !cp.is_object() {
        bail!("`checkpoint` must be an object");
    }
    if cp.get("event_count").and_then(Value::as_u64).is_none() {
        bail!("`checkpoint.event_count` must be a non-negative integer");
    }
    if cp.get("head_hash").and_then(Value::as_str).is_none() {
        bail!("`checkpoint.head_hash` must be a string");
    }
    let has_sig = ["sig", "mac", "digest"]
        .iter()
        .any(|key| cp.get(key).and_then(Value::as_str).is_some());
    if !has_sig {
        bail!("`checkpoint.sig` must be a string");
    }
    Ok(())
}

/// CLI-shaped entry point: seal or verify a tail checkpoint from JSON.
///
/// Accepted shapes:
///
/// * `{"op": "checkpoint", "events": [...], "secret": "..."}` — returns
///   the sealed checkpoint in `checkpoint`, with `ok: true`.
/// * `{"op": "verify", "events": [...], "checkpoint": {...},
///   "secret": "..."}` — returns `ok` recording whether the events match
///   the checkpoint under the secret, plus the sealed and presented
///   counts. A mismatch is `ok: false`, not an error.
///
/// `op` defaults to `"verify"` when a `checkpoint` field is present and to
/// `"checkpoint"` otherwise. `secret` and `events` are required in both
/// paths; a verifier with no secret cannot honestly claim a seal holds.
/// The secret is never echoed into a receipt.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("a tail-checkpoint call needs a JSON object");
    }
    let secret = required_string(args, "secret")?;
    let events = events_from(args)?;
    let op = match args.get("op") {
        Some(Value::String(text)) => text.clone(),
        Some(_) => bail!("`op` must be a string"),
        None if args.get("checkpoint").is_some() => "verify".to_string(),
        None => "checkpoint".to_string(),
    };

    match op.as_str() {
        "checkpoint" => {
            let cp = checkpoint(&events, &secret);
            Ok(json!({
                "schema": SCHEMA,
                "op": "checkpoint",
                "ok": true,
                "checkpoint": cp,
            }))
        }
        "verify" => {
            let cp = match args.get("checkpoint") {
                Some(cp) => cp,
                None => bail!("`checkpoint` is required to verify"),
            };
            validate_checkpoint_shape(cp)?;
            let sealed_count = cp
                .get("event_count")
                .and_then(Value::as_u64)
                .unwrap_or_default();
            let ok = verify(&events, cp, &secret);
            Ok(json!({
                "schema": SCHEMA,
                "op": "verify",
                "ok": ok,
                "event_count": events.len(),
                "checkpoint_event_count": sealed_count,
            }))
        }
        other => bail!("`op` must be `checkpoint` or `verify` (got '{other}')"),
    }
}

/// Lowercase hex encoding of `bytes`.
fn hex_of(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Decode lowercase or uppercase hex; odd length or a non-hex digit is
/// `None`, which callers treat as a failed verification.
fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let high = hex_nibble(pair[0])?;
        let low = hex_nibble(pair[1])?;
        out.push((high << 4) | low);
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Equal-length comparison that does not short-circuit on a mismatch.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Keyed digest of `message` under `secret`, built HMAC-style from the
/// SHA-256 below: the key is run through the inner and outer pads, and a
/// secret longer than one block is first hashed, as RFC 2104 requires.
fn hmac_sha256(secret: &[u8], message: &[u8]) -> [u8; 32] {
    let mut key = [0u8; BLOCK];
    if secret.len() > BLOCK {
        let hashed = sha256(secret);
        key[..32].copy_from_slice(&hashed);
    } else {
        key[..secret.len()].copy_from_slice(secret);
    }

    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for (index, (inner, outer)) in ipad.iter_mut().zip(opad.iter_mut()).enumerate() {
        *inner ^= key[index];
        *outer ^= key[index];
    }

    let mut inner_input = Vec::with_capacity(BLOCK + message.len());
    inner_input.extend_from_slice(&ipad);
    inner_input.extend_from_slice(message);
    let inner = sha256(&inner_input);

    let mut outer_input = Vec::with_capacity(BLOCK + 32);
    outer_input.extend_from_slice(&opad);
    outer_input.extend_from_slice(&inner);
    sha256(&outer_input)
}

/// SHA-256 (FIPS 180-4) over `input`, implemented directly on the standard
/// library so the seal depends on no digest crate.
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
