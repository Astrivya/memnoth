//! Wave-6 F114 — hardened hooks contract (`mn-hook/1`).
//!
//! A hook is trusted only when every part of this contract holds:
//!
//! * **Scrubbed environment.** Only names on [`ALLOWED_ENV`] may pass. A
//!   secret-looking name (see [`is_secret_looking`]) is refused *by name* —
//!   the receipt names the variable, never its value — and any other
//!   non-allowlisted name is refused too. Default-deny: an extension of the
//!   allowlist is a deliberate, visible change to this file.
//! * **Timeout.** `timeout_ms` must be positive. A zero timeout is a hook
//!   that can never legitimately finish, so it is refused rather than
//!   silently meaning "run forever".
//! * **Hash trust.** The payload's SHA-256 digest (implemented below, std
//!   only) must equal `payload_hash`. A tampered payload is refused, with
//!   both digests recorded.
//! * **Tree-kill, no execution here.** This module verifies and receipts; it
//!   never starts a process (`executed` is always `false`). A runner that
//!   acts on an `ok` receipt must enforce `timeout_ms` and kill the whole
//!   process tree on timeout (`tree_kill: true` states that obligation).
//!
//! Malicious-hook fixtures are neutralised by construction: values are
//! never echoed into a receipt, secret-looking names are refused by name,
//! and a payload whose digest differs never reaches `ok: true`.
//!
//! The module is dependency-free (std only) so it compiles and can be
//! exercised on its own with plain `rustc`.

/// Receipt schema tag emitted on every value this module returns.
pub const SCHEMA: &str = "mn-hook/1";

/// The only environment names a hook may receive. Minimal runtime variables
/// only — deliberately no `HOME` and nothing credential-adjacent.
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

/// Substrings (matched against the upper-cased name) that mark a variable
/// as secret-looking, whatever the allowlist says.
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

/// Minimal JSON-shaped value, kept dependency-free so the module compiles on
/// its own with plain `rustc`. Object keys keep declaration order so a
/// receipt renders identically on every run.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// Build an object from key/value pairs, preserving their order.
    pub fn obj<K: Into<String>>(pairs: impl IntoIterator<Item = (K, Value)>) -> Self {
        Self::Obj(
            pairs
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
        )
    }

    /// Look up a field by key. Non-objects have no fields.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow the string of a [`Value::Str`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Borrow the number of a [`Value::Num`].
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// Borrow the boolean of a [`Value::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Borrow the items of a [`Value::Arr`].
    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Self::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// Render a compact, deterministic JSON string for logs and receipts.
    pub fn to_json(&self) -> String {
        match self {
            Self::Null => "null".to_string(),
            Self::Bool(b) => b.to_string(),
            Self::Num(n) => n.to_string(),
            Self::Str(s) => quote(s),
            Self::Arr(items) => {
                let body: Vec<String> = items.iter().map(Self::to_json).collect();
                format!("[{}]", body.join(","))
            }
            Self::Obj(pairs) => {
                let body: Vec<String> = pairs
                    .iter()
                    .map(|(key, value)| format!("{}:{}", quote(key), value.to_json()))
                    .collect();
                format!("{{{}}}", body.join(","))
            }
        }
    }
}

/// Quote and escape a string for [`Value::to_json`].
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Errors are plain strings: the module has no dependency on any error crate.
pub type Result<T> = std::result::Result<T, String>;

/// One hook to be verified against a payload.
///
/// `env` entries are `NAME` or `NAME=value`; only the name is ever
/// inspected or recorded. `payload_hash` is the expected lowercase hex
/// SHA-256 digest of the payload (see [`payload_digest`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookSpec {
    pub name: String,
    pub env: Vec<String>,
    pub timeout_ms: u64,
    pub payload_hash: String,
}

impl HookSpec {
    pub fn new(
        name: impl Into<String>,
        env: Vec<String>,
        timeout_ms: u64,
        payload_hash: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            env,
            timeout_ms,
            payload_hash: payload_hash.into(),
        }
    }
}

/// Whether an (already upper-cased) variable name looks like a secret.
fn is_secret_looking(upper_name: &str) -> bool {
    SECRET_MARKERS.iter().any(|m| upper_name.contains(m))
}

/// Whether `name` is a syntactically valid environment variable name.
fn is_valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The SHA-256 digest of `payload`, as lowercase hex. This is the digest a
/// caller records in [`HookSpec::payload_hash`].
pub fn payload_digest(payload: &str) -> String {
    sha256_hex(payload.as_bytes())
}

/// Record one refused env name: in `refused_env` by name (never by value)
/// and in `violations` with the refusal kind.
fn refuse(kind: &str, name: &str, violations: &mut Vec<Value>, refused_env: &mut Vec<Value>) {
    refused_env.push(Value::Str(name.to_string()));
    violations.push(Value::obj([
        ("kind", Value::Str(kind.to_string())),
        ("name", Value::Str(name.to_string())),
    ]));
}

/// Verify `h` against `payload` and return the `mn-hook/1` receipt.
///
/// The receipt always renders, whatever failed: `ok` is `true` only when the
/// name is non-empty, the timeout is positive, every env entry is
/// allowlisted and not secret-looking, and the payload digest matches.
/// `violations` names each failure (env problems by variable name, never by
/// value); `scrubbed_env` lists the names that passed, in input order;
/// `executed` is `false` — verifying a hook never runs it.
pub fn verify(h: &HookSpec, payload: &str) -> Value {
    let mut violations: Vec<Value> = Vec::new();
    let mut scrubbed_env: Vec<Value> = Vec::new();
    let mut refused_env: Vec<Value> = Vec::new();

    if h.name.is_empty() {
        violations.push(Value::obj([
            ("kind", Value::Str("empty_name".to_string())),
            ("name", Value::Str(String::new())),
        ]));
    }

    if h.timeout_ms == 0 {
        violations.push(Value::obj([
            ("kind", Value::Str("timeout".to_string())),
            ("reason", Value::Str("timeout_ms must be > 0".to_string())),
        ]));
    }

    let mut seen: Vec<String> = Vec::new();
    for entry in &h.env {
        let name = entry.split('=').next().unwrap_or_default();
        if !is_valid_env_name(name) {
            refuse("invalid_env_name", name, &mut violations, &mut refused_env);
        } else if is_secret_looking(&name.to_ascii_uppercase()) {
            refuse("secret_env", name, &mut violations, &mut refused_env);
        } else if !ALLOWED_ENV.contains(&name) {
            refuse(
                "env_not_allowlisted",
                name,
                &mut violations,
                &mut refused_env,
            );
        } else if seen.iter().any(|s| s == name) {
            refuse("duplicate_env", name, &mut violations, &mut refused_env);
        } else {
            seen.push(name.to_string());
            scrubbed_env.push(Value::Str(name.to_string()));
        }
    }

    let actual = payload_digest(payload);
    let expected = h.payload_hash.trim().to_ascii_lowercase();
    if actual != expected {
        violations.push(Value::obj([
            ("kind", Value::Str("payload_hash".to_string())),
            ("expected", Value::Str(expected.clone())),
            ("actual", Value::Str(actual.clone())),
        ]));
    }

    let ok = violations.is_empty();
    Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("name", Value::Str(h.name.clone())),
        ("ok", Value::Bool(ok)),
        ("executed", Value::Bool(false)),
        ("tree_kill", Value::Bool(true)),
        ("timeout_ms", Value::Num(h.timeout_ms)),
        ("scrubbed_env", Value::Arr(scrubbed_env)),
        ("refused_env", Value::Arr(refused_env)),
        ("violations", Value::Arr(violations)),
        ("payload_hash", Value::Str(expected)),
        ("actual_hash", Value::Str(actual)),
        ("payload_len", Value::Num(payload.len() as u64)),
    ])
}

/// CLI-shaped entry point: verify one hook from a JSON object and return the
/// same receipt as [`verify`].
///
/// Accepted fields: `name` (string, required), `env` (array of strings,
/// optional — missing or null means none), `timeout_ms` (unsigned integer,
/// required), `payload_hash` (string, required) and `payload` (string,
/// required). Missing or wrongly typed fields are errors, not defaults: a
/// hook that cannot be read must not render as a clean verification. A
/// refused hook is still an `Ok` receipt with `ok: false`.
pub fn run(args: &Value) -> Result<Value> {
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| "hook_contract.run: 'name' must be a string".to_string())?
        .to_string();
    let timeout_ms = args
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| "hook_contract.run: 'timeout_ms' must be an unsigned integer".to_string())?;
    let payload_hash = args
        .get("payload_hash")
        .and_then(Value::as_str)
        .ok_or_else(|| "hook_contract.run: 'payload_hash' must be a string".to_string())?
        .to_string();
    let payload = args
        .get("payload")
        .and_then(Value::as_str)
        .ok_or_else(|| "hook_contract.run: 'payload' must be a string".to_string())?;

    let env = match args.get("env") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let entry = item
                    .as_str()
                    .ok_or_else(|| format!("hook_contract.run: env[{index}] must be a string"))?;
                out.push(entry.to_string());
            }
            out
        }
        Some(_) => return Err("hook_contract.run: 'env' must be an array".to_string()),
    };

    let spec = HookSpec {
        name,
        env,
        timeout_ms,
        payload_hash,
    };
    Ok(verify(&spec, payload))
}

/// SHA-256 (FIPS 180-4) over `data`, rendered as lowercase hex. Std only:
/// the constants and padding are spelled out so no crate is needed.
fn sha256_hex(data: &[u8]) -> String {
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

    // Padding: 0x80, zeros to 56 mod 64, then the bit length as u64 BE.
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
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
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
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
