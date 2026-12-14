//! Wave-6 MC-12 — Origin validation core for local transport (rebinding refused).
//!
//! A browser page on an attacker-controlled origin can point its DNS name at
//! `127.0.0.1` and reach a loopback HTTP server (DNS rebinding). The browser
//! cannot forge the `Origin` request header, so a server that only answers
//! requests whose `Origin` is exactly on its allowlist stops that page.
//!
//! The rule, stated once:
//!
//! * **Missing is refused.** No `Origin`, an empty one, or whitespace only is
//!   `missing_origin`. This gate is fail-closed for browser-reachable HTTP
//!   transport, where a conforming browser always sends `Origin`.
//! * **Exact is allowed.** The (outer-whitespace-trimmed) origin must equal
//!   one entry of `allowed` byte for byte — no suffix, subdomain, wildcard,
//!   trailing-slash or port-stripping tolerance. `http://127.0.0.1:8788`
//!   does not match `http://127.0.0.1`, and neither matches
//!   `http://127.0.0.1.evil.example`.
//! * **Everything else is refused by name.** A foreign origin — including
//!   the opaque serialized origin `"null"` — is `cross_origin`, and the
//!   refusal names the origin verbatim so a log line shows what was turned
//!   away.
//!
//! This complements, and does not replace, the `Host` validation on the
//! serving paths: `Origin` proves which browser origin sent the request,
//! `Host` proves which name it was addressed to.
//!
//! The module is dependency-free (std only) so it compiles and can be
//! exercised on its own with plain `rustc`.

/// Receipt schema tag emitted on every value this module returns.
pub const SCHEMA: &str = "mn-origin/1";

/// The default exact loopback origins when a caller passes no list.
/// Portless on purpose: an origin on a non-default port carries that port
/// (`http://127.0.0.1:8788`), so a server on such a port passes its own list
/// naming the port, and only that port.
pub const DEFAULT_ALLOWED_ORIGINS: &[&str] =
    &["http://127.0.0.1", "http://localhost", "http://[::1]"];

/// Minimal JSON-shaped value, kept dependency-free so the module compiles on
/// its own with plain `rustc`. Object keys keep declaration order so a
/// receipt renders identically on every run.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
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

/// Refuse (as `Err`, with the named reason) any request whose `Origin` is
/// missing or is not exactly one entry of `allowed`.
///
/// `origin` is the raw `Origin` header value, if one arrived. Outer
/// whitespace is trimmed (a header parser's optional whitespace, never part
/// of an origin); nothing else is normalised — scheme, host, port and any
/// trailing slash must match an `allowed` entry byte for byte. The opaque
/// origin `"null"` is always refused as `cross_origin`, even if a caller
/// lists it, because it names no origin at all.
pub fn check_origin(origin: Option<&str>, allowed: &[&str]) -> Result<()> {
    let origin = match origin {
        Some(value) if !value.trim().is_empty() => value.trim(),
        _ => {
            return Err("missing_origin: Origin header is missing; refusing request".to_string());
        }
    };
    if origin != "null" && allowed.iter().any(|entry| *entry == origin) {
        return Ok(());
    }
    Err(format!(
        "cross_origin: origin {origin:?} is not an allowed origin; refusing request"
    ))
}

/// CLI-shaped entry point: judge one origin from a JSON object and return a
/// receipt (`mn-origin/1`).
///
/// Accepted fields: `origin` (string, or null/missing for a request that
/// carried no `Origin` header) and `allowed` (array of strings, optional —
/// missing or null means [`DEFAULT_ALLOWED_ORIGINS`]). A refused origin is
/// still an `Ok` receipt with `ok: false` and the refusal in `reason`;
/// missing or wrongly typed fields other than a null/absent `origin` are
/// errors, not defaults, because an allowlist that cannot be read must not
/// silently fall back to a broader one.
pub fn run(args: &Value) -> Result<Value> {
    let origin = match args.get("origin") {
        None | Some(Value::Null) => None,
        Some(Value::Str(s)) => Some(s.as_str()),
        Some(_) => {
            return Err("origin_validation.run: 'origin' must be a string or null".to_string());
        }
    };

    let allowed: Vec<String> = match args.get("allowed") {
        None | Some(Value::Null) => DEFAULT_ALLOWED_ORIGINS
            .iter()
            .map(|entry| (*entry).to_string())
            .collect(),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let entry = item.as_str().ok_or_else(|| {
                    format!("origin_validation.run: allowed[{index}] must be a string")
                })?;
                out.push(entry.to_string());
            }
            out
        }
        Some(_) => return Err("origin_validation.run: 'allowed' must be an array".to_string()),
    };
    let allowed_refs: Vec<&str> = allowed.iter().map(String::as_str).collect();

    let (ok, reason) = match check_origin(origin, &allowed_refs) {
        Ok(()) => (true, "allowed".to_string()),
        Err(reason) => (false, reason),
    };
    let shown_origin = match origin.map(str::trim) {
        Some(value) if !value.is_empty() => Value::Str(value.to_string()),
        _ => Value::Null,
    };

    Ok(Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("ok", Value::Bool(ok)),
        ("origin", shown_origin),
        ("reason", Value::Str(reason)),
        (
            "allowed",
            Value::Arr(allowed.into_iter().map(Value::Str).collect::<Vec<Value>>()),
        ),
    ]))
}
