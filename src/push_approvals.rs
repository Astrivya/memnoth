//! Wave-6 F127 voice/push approvals: an out-of-band approval is bound to the exact
//! packet it approves, and it expires.
//!
//! A voice or push approval arrives away from the session that produced the
//! packet. The approval therefore names only a hash, never the text: whoever
//! approves has seen a packet, and this module checks that the approval they
//! gave really was for *this* packet. [`decide`] admits a packet only when
//! both of these hold:
//!
//! * `approved_hash` equals the SHA-256 hex digest of `packet.text`, byte for
//!   byte — an approval for a different packet, or for a packet whose text
//!   changed after approval, does not transfer; and
//! * `now_ms < packet.expires_at_ms` — at the expiry instant itself the packet
//!   is already dead, so `now_ms == expires_at_ms` is refused.
//!
//! Anything else is refused with an explicit reason. The hash binding is
//! checked first, so a mismatched approval is reported as a mismatch even when
//! the packet has also expired; a correctly bound but stale approval is
//! reported as expired. Neither refusal is silent, and neither can be turned
//! into an admission by a later clock reading.
//!
//! This module is pure: no files, no network, no device. It holds no state and
//! reads no clock — `now_ms` is supplied by the caller — and its SHA-256 is
//! implemented here against the standard library only, so the binding check
//! needs no dependency. [`run`] is the JSON-shaped entry point a caller wires
//! to a transport.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-push-approval/1";

/// Stable reason code for an admitted packet: hash matched and not expired.
pub const REASON_BOUND_AND_FRESH: &str = "bound_and_fresh";
/// Stable reason code for a refusal: the approved hash is not this packet's hash.
pub const REASON_HASH_MISMATCH: &str = "hash_mismatch";
/// Stable reason code for a refusal: the packet's expiry has been reached.
pub const REASON_EXPIRED: &str = "expired";

/// One approval packet: the exact text that was shown for approval, and the
/// instant after which an approval for it means nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// The packet text, exactly as approved. Hashed byte for byte; any edit,
    /// including whitespace, is a different packet.
    pub text: String,
    /// Deadline in milliseconds since the Unix epoch. An approval is fresh
    /// only while the decision time is strictly before this instant.
    pub expires_at_ms: u64,
}

impl Packet {
    /// Read a [`Packet`] from a JSON object with `text` and `expires_at_ms`
    /// fields. Missing or wrongly typed fields are an error, not a default:
    /// a packet with an unknown deadline must not be treated as fresh.
    pub fn from_value(value: &Value) -> Result<Self> {
        let text = value
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("packet.text must be a string"))?
            .to_string();
        let expires_at_ms = value
            .get("expires_at_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("packet.expires_at_ms must be an unsigned integer"))?;
        Ok(Self {
            text,
            expires_at_ms,
        })
    }

    /// Lowercase hex SHA-256 of this packet's exact text.
    pub fn hash(&self) -> String {
        sha256_hex(self.text.as_bytes())
    }
}

/// Lowercase hex SHA-256 of `bytes` (FIPS 180-4), implemented here so the
/// packet binding needs no hashing dependency.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = sha256(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Decide whether an out-of-band approval admits `packet` at `now_ms`.
///
/// Admission is conjunctive and fail-closed: the trimmed `approved_hash` must
/// equal the SHA-256 of the packet text (hex case is ignored, so a device
/// reporting uppercase hex still names the same digest) *and* `now_ms` must be
/// strictly before `expires_at_ms`. The returned receipt always carries
/// `admitted`, a `status` (`"admitted"` or `"refused"`), a stable
/// `reason_code`, a human `reason`, both hashes, and the two timestamps, so a
/// refusal can be audited without re-deriving anything.
pub fn decide(packet: &Packet, approved_hash: &str, now_ms: u64) -> Value {
    let computed_hash = packet.hash();
    let approved_hash = approved_hash.trim();
    let (admitted, reason_code, reason) = if !computed_hash.eq_ignore_ascii_case(approved_hash) {
        (
            false,
            REASON_HASH_MISMATCH,
            format!(
                "approval hash {approved_hash} does not match packet hash {computed_hash}; \
                 the approval was not given for this packet"
            ),
        )
    } else if now_ms >= packet.expires_at_ms {
        (
            false,
            REASON_EXPIRED,
            format!(
                "packet expired at {} ms; decision time {} ms is not before expiry",
                packet.expires_at_ms, now_ms
            ),
        )
    } else {
        (
            true,
            REASON_BOUND_AND_FRESH,
            format!(
                "approval hash {computed_hash} matches the packet and {} ms is before its \
                 expiry at {} ms",
                now_ms, packet.expires_at_ms
            ),
        )
    };
    let status = if admitted { "admitted" } else { "refused" };
    json!({
        "schema": SCHEMA,
        "admitted": admitted,
        "allowed": admitted,
        "approved": admitted,
        "status": status,
        "decision": status,
        "reason_code": reason_code,
        "reason": reason,
        "packet_hash": computed_hash,
        "computed_hash": computed_hash,
        "approved_hash": approved_hash,
        "expires_at_ms": packet.expires_at_ms,
        "now_ms": now_ms,
    })
}

/// JSON-shaped entry point: read a packet, an approved hash and the decision
/// time from a JSON object, decide, and return the receipt.
///
/// Accepted shape is nested,
/// `{"packet": {"text": "…", "expires_at_ms": 2000}, "approved_hash": "…", "now_ms": 1000}`,
/// or the same fields flat at the top level. The hash may also be supplied as
/// `"hash"`. `approved_hash` and `now_ms` are always required: omitting them
/// is an error, not a reason to assume an approval was given or that the
/// packet is still fresh.
pub fn run(args: &Value) -> Result<Value> {
    let packet_value = args.get("packet").unwrap_or(args);
    let packet = Packet::from_value(packet_value)?;
    let approved_hash = args
        .get("approved_hash")
        .or_else(|| args.get("hash"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'approved_hash' string"))?;
    let now_ms = args
        .get("now_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing 'now_ms' unsigned integer"))?;
    Ok(decide(&packet, approved_hash, now_ms))
}

/// SHA-256 (FIPS 180-4) over `input`, using only the standard library.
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

    let mut padded = input.to_vec();
    let bit_len = (padded.len() as u64).wrapping_mul(8);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut schedule = [0u32; 64];
        for (index, word) in schedule[..16].iter_mut().enumerate() {
            let offset = index * 4;
            *word = u32::from_be_bytes([
                chunk[offset],
                chunk[offset + 1],
                chunk[offset + 2],
                chunk[offset + 3],
            ]);
        }
        for index in 16..64 {
            let x = schedule[index - 15];
            let y = schedule[index - 2];
            let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
            let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
            schedule[index] = schedule[index - 16]
                .wrapping_add(s0)
                .wrapping_add(schedule[index - 7])
                .wrapping_add(s1);
        }

        let (mut a, mut b, mut c, mut d) = (state[0], state[1], state[2], state[3]);
        let (mut e, mut f, mut g, mut h) = (state[4], state[5], state[6], state[7]);
        for index in 0..64 {
            let big_sigma1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(big_sigma1)
                .wrapping_add(choose)
                .wrapping_add(K[index])
                .wrapping_add(schedule[index]);
            let big_sigma0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = big_sigma0.wrapping_add(majority);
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
    for (index, word) in state.iter().enumerate() {
        digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}
