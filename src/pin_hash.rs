//! Wave-6 MC-53 — Sync-schema pin hash core.
//!
//! A pin is the SHA-256 of one canonical, length-framed encoding of a
//! definition's `name`, its `schema`, and its boolean `annotations`.
//! Annotation keys are sorted before encoding, so the order a caller lists
//! them in never churns a pin, while any flipped value does. Length framing
//! (an 8-byte big-endian length before every field) means bytes cannot be
//! moved across a field boundary without changing the hash: `("ab", "c")`
//! and `("a", "bc")` are different definitions and pin differently.
//!
//! [`check`] is the publish gate in its smallest form: equal pins are `Ok`,
//! anything else is `Drift` naming both hashes, so a caller blocks at
//! publish on drift instead of serving a definition nobody approved.
//! [`run`] is the JSON-shaped receipt over the same core.

use anyhow::{Result, anyhow};
use serde_json::{Map, Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-pin-hash/1";

/// Domain separator framed ahead of every pinned field.
const DOMAIN: &[u8] = b"mn-pin-hash/v1";

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Lowercase hex SHA-256 of `data`, implemented with `std` only.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut message = Vec::with_capacity(data.len() + 72);
    message.extend_from_slice(data);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in message.as_chunks::<64>().0 {
        let mut words = [0u32; 64];
        for (index, word) in chunk.as_chunks::<4>().0.iter().enumerate().take(16) {
            words[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for index in 16..64 {
            let s0 = words[index - 15].rotate_right(7)
                ^ words[index - 15].rotate_right(18)
                ^ (words[index - 15] >> 3);
            let s1 = words[index - 2].rotate_right(17)
                ^ words[index - 2].rotate_right(19)
                ^ (words[index - 2] >> 10);
            words[index] = words[index - 16]
                .wrapping_add(s0)
                .wrapping_add(words[index - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) = (
            state[0], state[1], state[2], state[3], state[4], state[5], state[6], state[7],
        );
        for index in 0..64 {
            let sum1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ (!e & g);
            let temp1 = h
                .wrapping_add(sum1)
                .wrapping_add(choose)
                .wrapping_add(SHA256_K[index])
                .wrapping_add(words[index]);
            let sum0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = sum0.wrapping_add(majority);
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

    let mut hex = String::with_capacity(64);
    for word in state {
        hex.push_str(&format!("{word:08x}"));
    }
    hex
}

/// Append one length-framed field: 8-byte big-endian length, then the bytes.
fn frame(buffer: &mut Vec<u8>, field: &[u8]) {
    buffer.extend_from_slice(&(field.len() as u64).to_be_bytes());
    buffer.extend_from_slice(field);
}

/// Canonical pin hash for one definition.
///
/// The encoding is the domain separator, the name, the schema, the
/// annotation count, and then each annotation as a framed key and framed
/// boolean, with annotations sorted by key (then value). Sorting makes the
/// pin stable under annotation reorder; framing makes every boundary
/// explicit; including the annotations means a flipped hint drifts exactly
/// like a changed schema does.
pub fn pin_hash(name: &str, schema: &str, annotations: &[(String, bool)]) -> String {
    let mut sorted: Vec<&(String, bool)> = annotations.iter().collect();
    sorted.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));

    let mut canonical = Vec::new();
    frame(&mut canonical, DOMAIN);
    frame(&mut canonical, name.as_bytes());
    frame(&mut canonical, schema.as_bytes());
    frame(&mut canonical, sorted.len().to_string().as_bytes());
    for (key, value) in sorted {
        frame(&mut canonical, key.as_bytes());
        frame(&mut canonical, if *value { b"true" } else { b"false" });
    }
    sha256_hex(&canonical)
}

/// Publish gate over two pins: `Ok` only when they are equal.
///
/// Any difference is `Drift` naming both hashes, so the receipt itself is
/// the evidence a publisher blocks on: which pin was approved and which pin
/// the current definition produced.
pub fn check(pinned: &str, current: &str) -> Value {
    if pinned == current {
        json!({
            "schema": SCHEMA,
            "status": "Ok",
            "ok": true,
            "drift": false,
            "blocked": false,
            "pinned": pinned,
            "current": current,
            "pinned_hash": pinned,
            "current_hash": current,
        })
    } else {
        json!({
            "schema": SCHEMA,
            "status": "Drift",
            "ok": false,
            "drift": true,
            "blocked": true,
            "pinned": pinned,
            "current": current,
            "pinned_hash": pinned,
            "current_hash": current,
            "reason": format!("drift: pinned {pinned} != current {current}"),
        })
    }
}

/// Read the annotations argument in any of its accepted shapes.
///
/// An object maps keys to booleans; an array holds `[key, value]` pairs or
/// `{"key": ..., "value": ...}` objects. Absent means no annotations.
fn annotations_field(args: &Value) -> Result<Vec<(String, bool)>> {
    let Some(raw) = args.get("annotations") else {
        return Ok(Vec::new());
    };
    match raw {
        Value::Object(map) => {
            let mut annotations = Vec::with_capacity(map.len());
            for (key, value) in map {
                let flag = value
                    .as_bool()
                    .ok_or_else(|| anyhow!("annotation '{key}' must be a boolean"))?;
                annotations.push((key.clone(), flag));
            }
            Ok(annotations)
        }
        Value::Array(items) => {
            let mut annotations = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Array(pair) if pair.len() == 2 => {
                        let key = pair[0]
                            .as_str()
                            .ok_or_else(|| anyhow!("annotation key must be a string"))?;
                        let flag = pair[1]
                            .as_bool()
                            .ok_or_else(|| anyhow!("annotation value must be a boolean"))?;
                        annotations.push((key.to_string(), flag));
                    }
                    Value::Object(entry) => {
                        let key = entry
                            .get("key")
                            .and_then(Value::as_str)
                            .ok_or_else(|| anyhow!("annotation object needs a 'key' string"))?;
                        let flag = entry
                            .get("value")
                            .and_then(Value::as_bool)
                            .ok_or_else(|| anyhow!("annotation object needs a 'value' boolean"))?;
                        annotations.push((key.to_string(), flag));
                    }
                    _ => {
                        return Err(anyhow!(
                            "each annotation must be a [key, value] pair or a key/value object"
                        ));
                    }
                }
            }
            Ok(annotations)
        }
        _ => Err(anyhow!("'annotations' must be an object or an array")),
    }
}

/// CLI-shaped entry point: pin the definition in `args` and, when a pinned
/// hash is supplied (`pinned`, `pinned_hash`, or `pin_hash`), gate it.
///
/// With a pinned hash the receipt carries the [`check`] verdict: `Ok` only
/// on equality, `Drift` with `blocked: true` naming both hashes otherwise,
/// which is the block-at-publish signal. Without one it reports the freshly
/// computed pin under status `Pinned`.
pub fn run(args: &Value) -> Result<Value> {
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'name' string"))?;
    let schema = match args.get("schema") {
        Some(Value::String(text)) => text.clone(),
        Some(other) => serde_json::to_string(other)
            .map_err(|error| anyhow!("'schema' cannot be encoded: {error}"))?,
        None => return Err(anyhow!("missing 'schema'")),
    };
    let annotations = annotations_field(args)?;
    let current = pin_hash(name, &schema, &annotations);

    let pinned = ["pinned", "pinned_hash", "pin_hash"]
        .iter()
        .find_map(|field| args.get(*field));
    let mut receipt = match pinned {
        Some(Value::String(pinned)) => check(pinned, &current),
        Some(_) => return Err(anyhow!("pinned hash must be a string")),
        None => json!({
            "schema": SCHEMA,
            "status": "Pinned",
            "ok": true,
            "drift": false,
            "blocked": false,
            "pinned": null,
            "pinned_hash": null,
            "current": current,
            "current_hash": current,
        }),
    };
    receipt["name"] = json!(name);
    receipt["pin_hash"] = json!(current);
    let mut sorted_annotations: Vec<&(String, bool)> = annotations.iter().collect();
    sorted_annotations
        .sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    let mut annotation_map = Map::new();
    for (key, value) in sorted_annotations {
        annotation_map.insert(key.clone(), json!(value));
    }
    receipt["annotations"] = Value::Object(annotation_map);
    Ok(receipt)
}
