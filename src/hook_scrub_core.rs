//! Wave-6 F114 — Hardened hooks contract (`mn-hook/1`: scrubbed env,
//! timeouts, tree-kill, hash-trust), as a bounded, I/O-free core.
//!
//! The proof gate asks that malicious-hook fixtures be neutralised. This core
//! verifies and receipts a hook request without ever starting a process:
//!
//! * **Scrubbed environment.** Only names on [`ALLOWED_ENV`] pass; a
//!   secret-looking name or any other non-allowlisted name is dropped and
//!   named in `refused_env`, never valued. No environment value is echoed
//!   into the receipt.
//! * **Timeout.** `timeout_ms` must be positive. A zero or negative timeout
//!   is a named refusal, not a receipt that could read as runnable.
//! * **Hash trust.** The digest of `payload` is compared with the caller's
//!   `hash`. A mismatch yields a receipt with `ok` false, so a tampered
//!   payload never reaches the runnable state.
//! * **No execution.** `executed` is always false. `tree_kill` states the
//!   obligation of the eventual runner, which this core does not perform.
//!
//! Std-only, so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` maps to `serde_json::Value` at the crate edge. No
//! file, clock, network or process is touched.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-hook-scrub/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// The only environment names a hook may receive. Runtime identifiers only.
pub const ALLOWED_ENV: &[&str] = &[
    "PATH",
    "PATHEXT",
    "SystemRoot",
    "ComSpec",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "TZ",
    "TERM",
    "TMPDIR",
    "TMP",
    "TEMP",
];

/// Markers that make a variable name secret-looking, whatever the allowlist.
const SECRET_MARKERS: &[&str] = &[
    "SECRET",
    "TOKEN",
    "PASSWORD",
    "PASSWD",
    "PRIVATE",
    "CREDENTIAL",
    "API_KEY",
    "APIKEY",
    "ACCESS_KEY",
    "_KEY",
    "AUTH",
];

/// True when the name carries a secret-looking marker.
fn is_secret_looking(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    SECRET_MARKERS.iter().any(|marker| upper.contains(marker))
}

/// Build the `mn-hook-scrub/1` receipt for one hook request.
///
/// `args` is an object with:
///
/// - `timeout_ms` (optional): a positive timeout. Absent means no hook was
///   declared and produces an honest empty receipt; present but zero is a
///   named refusal;
/// - `env` (optional): an object of name/value pairs. Values are used only to
///   decide presence; they are never copied into the receipt;
/// - `payload` and `hash` (optional): the hook payload and the caller's
///   expected digest. Both are required once a timeout is declared.
///
/// `allowed_env` lists the names that pass, `refused_env` names what was
/// dropped, `digest_matches` records the hash check, and `ok` is true only
/// when a timeout was declared and the digest matched. Nothing is executed.
pub fn run(args: &Value) -> Result<Value> {
    let timeout_ms = match get(args, "timeout_ms") {
        None | Some(Value::Null) => None,
        Some(Value::Num(number)) if *number > 0 => Some(*number),
        Some(Value::Num(_)) => return Err("'timeout_ms' must be positive".to_owned()),
        Some(_) => return Err("'timeout_ms' must be a number".to_owned()),
    };

    let (mut allowed_env, mut refused_env): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    match get(args, "env") {
        None | Some(Value::Null) => {}
        Some(Value::Obj(entries)) => {
            for (name, _) in entries {
                let allowed = ALLOWED_ENV.iter().any(|candidate| *candidate == name);
                if allowed && !is_secret_looking(name) {
                    allowed_env.push(name.clone());
                } else {
                    refused_env.push(name.clone());
                }
            }
        }
        Some(_) => return Err("'env' must be an object".to_owned()),
    }
    allowed_env.sort();
    refused_env.sort();

    let Some(timeout) = timeout_ms else {
        return Ok(empty_receipt(allowed_env, refused_env));
    };

    let payload = match get(args, "payload") {
        Some(Value::Str(text)) => text.clone(),
        Some(_) => return Err("'payload' must be a string once 'timeout_ms' is set".to_owned()),
        None => return Err("'payload' is required once 'timeout_ms' is set".to_owned()),
    };
    let expected = match get(args, "hash") {
        Some(Value::Str(text)) if !text.trim().is_empty() => text.clone(),
        Some(Value::Str(_)) => return Err("'hash' must not be blank".to_owned()),
        Some(_) => return Err("'hash' must be a string once 'timeout_ms' is set".to_owned()),
        None => return Err("'hash' is required once 'timeout_ms' is set".to_owned()),
    };

    let computed = sha256_hex(payload.as_bytes());
    let digest_matches = computed == expected;
    let status = if digest_matches {
        "verified"
    } else {
        "digest_mismatch"
    };

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("timeout_ms", n(timeout)),
        field(
            "allowed_env",
            Value::Arr(allowed_env.iter().map(|name| s(name)).collect()),
        ),
        field(
            "refused_env",
            Value::Arr(refused_env.iter().map(|name| s(name)).collect()),
        ),
        field("digest_matches", b(digest_matches)),
        field("ok", b(digest_matches)),
        field("executed", b(false)),
        field("tree_kill", b(true)),
        field("status", s(status)),
        field(
            "effect",
            s("verified and receipted only; no process was started by this core"),
        ),
    ]))
}

/// The receipt returned when no timeout was declared: nothing to verify.
fn empty_receipt(allowed_env: Vec<String>, refused_env: Vec<String>) -> Value {
    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("timeout_ms", n(0)),
        field(
            "allowed_env",
            Value::Arr(allowed_env.iter().map(|name| s(name)).collect()),
        ),
        field(
            "refused_env",
            Value::Arr(refused_env.iter().map(|name| s(name)).collect()),
        ),
        field("digest_matches", b(false)),
        field("ok", b(false)),
        field("executed", b(false)),
        field("tree_kill", b(true)),
        field("status", s("empty")),
        field(
            "effect",
            s("no hook declared; nothing was verified or executed"),
        ),
    ])
}

/// Lowercase hex SHA-256 of `bytes`, computed with the standard library only.
fn sha256_hex(bytes: &[u8]) -> String {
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

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// String, number and boolean shorthands for receipt construction.
fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn n(value: u64) -> Value {
    Value::Num(value)
}

fn b(value: bool) -> Value {
    Value::Bool(value)
}

/// Read an object field by name.
fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

/// A small JSON-shaped value so a receipt can be rendered without a JSON
/// crate. Maps to `serde_json::Value` at the crate edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON unsigned integer.
    Num(u64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}
