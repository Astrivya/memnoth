//! Wave-6 F19 — parcel shipping: content-hashed shards with an integrity check.
//!
//! A *parcel* is one sharded unit of a shipped snapshot: the shard it came
//! from, a content hash of its bytes, and an id that binds the two. Shipping a
//! set of shards means handing the receiver both the bytes and a manifest of
//! parcels; the receiver recomputes the hash from the bytes it got and refuses
//! any parcel whose hash does not match.
//!
//! Three honesty rules shape the receipt:
//!
//! * **Every shard is accounted for.** [`build`] emits exactly one parcel per
//!   input path, in input order, so a manifest can never silently drop a shard.
//! * **A hash is of bytes, never of a label.** [`verify`] recomputes the digest
//!   from the content alone; a changed shard name cannot make wrong bytes pass.
//! * **Tampering is stated, not omitted.** A failed check reports `matches:
//!   false` with a reason, so a rejected parcel is visible in the receipt
//!   rather than quietly vanishing.
//!
//! This module is self-contained (only `anyhow` and `serde_json`) so it can be
//! included directly from a test with `#[path]` before it is wired into
//! `lib.rs`.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-parcel-shipping/1";

/// FNV-1a offset basis (64-bit).
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a prime (64-bit).
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// One sharded unit of a shipped snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parcel {
    /// Stable, content-addressed id: `<shard>@<hash>`.
    pub id: String,
    /// The shard (input path) this parcel was built from.
    pub shard: String,
    /// Content hash of the parcel's bytes.
    pub hash: String,
}

impl Parcel {
    /// Read a [`Parcel`] from a JSON object with `id`, `shard` and `hash`
    /// fields. Missing or wrongly typed fields are an error, not a default: a
    /// parcel whose hash is unknown must never be treated as verified.
    pub fn from_value(value: &Value) -> Result<Self> {
        let field = |name: &str| -> Result<String> {
            value
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| anyhow!("parcel.{name} must be a string"))
        };
        Ok(Self {
            id: field("id")?,
            shard: field("shard")?,
            hash: field("hash")?,
        })
    }

    /// Return this parcel as the JSON row used in manifest receipts.
    pub fn to_value(&self) -> Value {
        json!({ "id": self.id, "shard": self.shard, "hash": self.hash })
    }
}

/// Deterministic FNV-1a content hash, rendered as `fnv64:<16 hex digits>`.
///
/// Pure Rust so the module stays self-contained: no hasher crate, no clock, no
/// randomness. The same bytes always produce the same digest on every host.
fn content_hash(content: &str) -> String {
    let mut state = FNV_OFFSET;
    for byte in content.as_bytes() {
        state ^= u64::from(*byte);
        state = state.wrapping_mul(FNV_PRIME);
    }
    format!("fnv64:{state:016x}")
}

/// Content-addressed id: the shard name bound to its content hash.
fn parcel_id(shard: &str, hash: &str) -> String {
    format!("{shard}@{hash}")
}

/// Build one parcel per `(shard, content)` input, in input order.
///
/// The hash is computed from `content` only; the id binds the hash to `shard`
/// so two shards carrying identical bytes remain distinct parcels with the
/// same (correct) content hash.
pub fn build(paths: &[(String, String)]) -> Vec<Parcel> {
    paths
        .iter()
        .map(|(shard, content)| {
            let hash = content_hash(content);
            Parcel {
                id: parcel_id(shard, &hash),
                shard: shard.clone(),
                hash,
            }
        })
        .collect()
}

/// Whether `p` still describes `content` faithfully.
///
/// Recomputes the digest from `content` and checks both the parcel's hash and
/// that its id is still the hash bound to its shard. A tampered hash, a
/// tampered id, or changed bytes all fail; only the original bytes pass.
pub fn verify(p: &Parcel, content: &str) -> bool {
    let expected = content_hash(content);
    p.hash == expected && p.id == parcel_id(&p.shard, &p.hash)
}

/// Parse one `paths` row: either `["shard", "content"]` or
/// `{"shard": "…", "content": "…"}`.
fn parse_path_row(row: &Value) -> Result<(String, String)> {
    if let Some(pair) = row.as_array() {
        if pair.len() != 2 {
            return Err(anyhow!("each paths row must be a [shard, content] pair"));
        }
        let shard = pair[0]
            .as_str()
            .ok_or_else(|| anyhow!("paths row shard must be a string"))?;
        let content = pair[1]
            .as_str()
            .ok_or_else(|| anyhow!("paths row content must be a string"))?;
        return Ok((shard.to_string(), content.to_string()));
    }
    let shard = row
        .get("shard")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("paths row must have a 'shard' string"))?;
    let content = row
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("paths row must have a 'content' string"))?;
    Ok((shard.to_string(), content.to_string()))
}

/// CLI-shaped entry point.
///
/// Two operations, selected by the input object:
///
/// * **Build** (default): `{"paths": [["shard", "content"], …]}` builds the
///   manifest and returns every parcel with its content hash. Rows may also be
///   `{"shard": "…", "content": "…"}` objects.
/// * **Verify**: `{"verify": {"id": "…", "shard": "…", "hash": "…",
///   "content": "…"}}` recomputes the hash and reports whether it matches.
///
/// Malformed input is an error rather than a false/empty receipt: an unknown
/// shard or a missing hash must never be read as a clean bill of health.
pub fn run(args: &Value) -> Result<Value> {
    if let Some(verify_value) = args.get("verify") {
        let parcel = Parcel::from_value(verify_value)?;
        let content = verify_value
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("verify.content must be a string"))?;
        let matches = verify(&parcel, content);
        let reason = if matches {
            "content hash matches the parcel manifest"
        } else {
            "content hash does not match the parcel manifest"
        };
        return Ok(json!({
            "schema": SCHEMA,
            "event": "parcel_verified",
            "shard": parcel.shard,
            "matches": matches,
            "reason": reason,
        }));
    }

    let rows = args
        .get("paths")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'paths' array"))?;
    let mut paths = Vec::with_capacity(rows.len());
    for row in rows {
        paths.push(parse_path_row(row)?);
    }
    let parcels = build(&paths);
    let parcel_count = parcels.len();
    let all_hashed = parcels.iter().all(|p| !p.hash.is_empty());
    let rows: Vec<Value> = parcels.iter().map(Parcel::to_value).collect();
    Ok(json!({
        "schema": SCHEMA,
        "event": "parcels_built",
        "parcel_count": parcel_count,
        "all_hashed": all_hashed,
        "parcels": rows,
    }))
}
