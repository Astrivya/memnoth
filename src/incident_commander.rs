//! Wave-6 F36 — autonomous incident commander: the write-approval wall.
//!
//! An incident fleet may investigate and draft without asking, but it may not
//! write. Every write-shaped action exists as a packet bound to the SHA-256 of
//! the exact bytes it would perform; a named human approves that exact hash.
//! [`authorise`] is the whole wall: it admits only when the hash still binds to
//! the write and a human approved it. A changed write (drift) and a missing
//! approval both refuse the same way — a `false`, never an exception.
//!
//! The module is pure and self-contained (only `anyhow` and `serde_json`):
//! no files, no clock, no network, no model, and no other crate module. The
//! digest is computed here so a standalone compile needs no extra crate.
//! [`run`] turns the decision into a receipt that states the two gates
//! separately, so a refused write says *why* instead of reporting a bare "no".
//!
//! Integration left to the parent task (this file does not edit those files):
//!   * `src/lib.rs`: `pub mod incident_commander;`
//!   * dispatch: `incident_commander::run(args)` with `args: &serde_json::Value`.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-incident-commander/1";

/// SHA-256 round constants.
const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// SHA-256 of `bytes`, lowercase hex — the digest a write is bound to.
///
/// Implemented locally so this module compiles on its own with only `anyhow`
/// and `serde_json` in scope. The digest covers the exact bytes supplied: a
/// caller hashes the packet it is about to write, not a trimmed rendering of it.
pub fn bind_hash(bytes: &[u8]) -> String {
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    let mut padded = bytes.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut state = [
        0x6a09e667_u32,
        0xbb67ae85,
        0x3c6ef372,
        0xa54ff53a,
        0x510e527f,
        0x9b05688c,
        0x1f83d9ab,
        0x5be0cd19,
    ];

    for chunk in padded.as_chunks::<64>().0 {
        let mut words = [0_u32; 64];
        for (index, word) in words[..16].iter_mut().enumerate() {
            let offset = index * 4;
            *word = u32::from_be_bytes([
                chunk[offset],
                chunk[offset + 1],
                chunk[offset + 2],
                chunk[offset + 3],
            ]);
        }
        for index in 16..64 {
            let x = words[index - 15];
            let y = words[index - 2];
            let small_0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
            let small_1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
            words[index] = words[index - 16]
                .wrapping_add(small_0)
                .wrapping_add(words[index - 7])
                .wrapping_add(small_1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let big_1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(big_1)
                .wrapping_add(choose)
                .wrapping_add(K[index])
                .wrapping_add(words[index]);
            let big_0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let t2 = big_0.wrapping_add(majority);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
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

    let mut out = String::with_capacity(64);
    for word in state {
        out.push_str(&format!("{word:08x}"));
    }
    out
}

/// Whether `hash` is the digest of the exact `write` bytes.
///
/// The write must be non-blank and the hash non-empty: an empty packet or a
/// missing hash is not a binding, even when an approval flag is set. Surrounding
/// whitespace on a pasted hash is ignored; the write itself is hashed verbatim
/// so editing one byte of the packet breaks the binding.
fn hash_bound(write: &str, hash: &str) -> bool {
    let hash = hash.trim();
    !write.trim().is_empty()
        && !hash.is_empty()
        && hash.eq_ignore_ascii_case(&bind_hash(write.as_bytes()))
}

/// Admit a write only when it is hash-bound *and* a human approved it.
///
/// Either gate alone is a refusal. This is the single decision point for the
/// approval wall, so no caller can treat "the hash matched" as permission to
/// write without a person's approval of that exact packet.
pub fn authorise(write: &str, hash: &str, human_approved: bool) -> bool {
    hash_bound(write, hash) && human_approved
}

/// CLI-shaped entry point: decide on a write and return its receipt.
///
/// Reads `write` (string), `hash` (string) and `human_approved` (boolean).
/// Missing or wrongly typed fields are an error rather than a silent refusal,
/// so a malformed call cannot be mistaken for a checked decision. The receipt
/// echoes both gates and the recomputed digest, and states a reason for every
/// outcome, including the two refusals.
pub fn run(args: &Value) -> Result<Value> {
    let write = args
        .get("write")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'write' string"))?;
    let hash = args
        .get("hash")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'hash' string"))?;
    let human_approved = args
        .get("human_approved")
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow!("missing 'human_approved' boolean"))?;

    let bound = hash_bound(write, hash);
    let admitted = bound && human_approved;
    let reason = if write.trim().is_empty() {
        "an empty write is not a packet and cannot be bound"
    } else if hash.trim().is_empty() {
        "no hash was supplied, so the write is not bound"
    } else if !bound {
        "the hash does not bind to this write (refuse on drift)"
    } else if !human_approved {
        "no named human approved this exact write"
    } else {
        "write is bound to its hash and was approved by a named human"
    };

    Ok(json!({
        "schema": SCHEMA,
        "write": write,
        "hash": hash,
        "digest": bind_hash(write.as_bytes()),
        "hash_bound": bound,
        "human_approved": human_approved,
        "admitted": admitted,
        "reason": reason,
    }))
}
