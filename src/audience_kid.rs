//! Wave-6 MC-28 — audience + `kid` admission core (fail-closed).
//!
//! A token is admitted only when all three independent checks hold:
//!
//! * **Audience, exact.** `aud` must equal the expected canonical audience
//!   byte for byte — no trimming, case folding, trailing-slash or suffix
//!   tolerance. Otherwise the refusal is `wrong_audience`.
//! * **Key, known.** `kid` must name a key in the caller's known set, byte
//!   for byte. Otherwise the refusal is `unknown_kid`. An empty `kid` is
//!   never known, even if an empty string sits in the set.
//! * **Not revoked.** The token's sequence must not appear in the revoked
//!   set. Otherwise the refusal is `revoked` — even when the audience is
//!   right and the `kid` is known, so swapping in a known `kid` cannot
//!   launder a revoked token back into admission.
//!
//! Empty audience values fail closed too: an empty expected audience or an
//! empty token `aud` is `wrong_audience`, never a match. Every check is
//! conjunctive, so no single passing field can carry a failing one.
//!
//! The module is std-only — it defines its own [`Value`] and [`Result`] —
//! so it compiles and tests with plain `rustc`, with no manifest change.

/// Receipt schema tag emitted on every value this module returns.
pub const SCHEMA: &str = "mn-audience-kid/1";

/// Minimal JSON-shaped value, kept dependency-free so the module compiles
/// on its own with plain `rustc`. Object keys keep declaration order so a
/// receipt renders identically on every run.
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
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

    /// Borrow the boolean of a [`Value::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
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

    /// Borrow the items of a [`Value::Arr`].
    #[allow(dead_code)]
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

/// One token presented for admission: its audience, its key id, and the
/// sequence checked against the caller's revoked set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// The audience the token was issued for, compared byte for byte.
    pub aud: String,
    /// The key id naming the signing key, which must be a known key.
    pub kid: String,
    /// The token's sequence number, refused when present in `revoked_seqs`.
    pub revoked_seq: u64,
}

/// The named refusal for one token, or `None` when it is admitted.
///
/// Checks run in audience, key, revocation order, but admission is
/// conjunctive: the first failing name is returned and a token with any
/// failure is refused regardless of which checks it passed.
fn refusal_reason(
    t: &Token,
    expected_aud: &str,
    known_kids: &[String],
    revoked_seqs: &[u64],
) -> Option<&'static str> {
    if expected_aud.is_empty() || t.aud.is_empty() || t.aud != expected_aud {
        return Some("wrong_audience");
    }
    if t.kid.is_empty() || !known_kids.iter().any(|kid| kid == &t.kid) {
        return Some("unknown_kid");
    }
    if revoked_seqs.contains(&t.revoked_seq) {
        return Some("revoked");
    }
    None
}

/// Judge one token and return its admission receipt (`mn-audience-kid/1`).
///
/// Admitted only when `aud` matches `expected_aud` exactly, `kid` is in
/// `known_kids`, and `revoked_seq` is not in `revoked_seqs`. Each failure
/// is named distinctly in `reason`: `wrong_audience`, `unknown_kid`, or
/// `revoked`; success is `admitted`.
pub fn admit(t: &Token, expected_aud: &str, known_kids: &[String], revoked_seqs: &[u64]) -> Value {
    let reason = refusal_reason(t, expected_aud, known_kids, revoked_seqs).unwrap_or("admitted");
    let admitted = reason == "admitted";
    Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("ok", Value::Bool(admitted)),
        ("admitted", Value::Bool(admitted)),
        (
            "outcome",
            Value::Str(if admitted { "admitted" } else { "refused" }.to_string()),
        ),
        ("reason", Value::Str(reason.to_string())),
        ("aud", Value::Str(t.aud.clone())),
        ("expected_aud", Value::Str(expected_aud.to_string())),
        ("kid", Value::Str(t.kid.clone())),
        ("revoked_seq", Value::Num(t.revoked_seq)),
    ])
}

/// CLI-shaped entry point: judge one token from a JSON object and return
/// its receipt.
///
/// Fields: `token` (an object with `aud`, `kid` and `revoked_seq` — or
/// those three fields flat on the argument object; `seq` is accepted in
/// place of `revoked_seq`), `expected_aud` (string), `known_kids` (array
/// of strings, absent or null means empty, so every `kid` is unknown) and
/// `revoked_seqs` (array of numbers, absent or null means empty). A
/// refused token is still an `Ok` receipt with `admitted: false`;
/// missing or wrongly typed fields other than the two optional sets are
/// errors, never admissions.
pub fn run(args: &Value) -> Result<Value> {
    let source = match args.get("token") {
        Some(token @ Value::Obj(_)) => token,
        Some(_) => return Err("audience_kid.run: 'token' must be an object".to_string()),
        None => args,
    };
    let aud = required_string(source, "aud")?;
    let kid = required_string(source, "kid")?;
    let revoked_seq = match source.get("revoked_seq").or_else(|| source.get("seq")) {
        Some(value) => value.as_u64().ok_or_else(|| {
            "audience_kid.run: 'revoked_seq' must be a non-negative integer".to_string()
        })?,
        None => {
            return Err("audience_kid.run: 'revoked_seq' is required".to_string());
        }
    };
    let expected_aud = required_string(args, "expected_aud")?;
    let known_kids = string_set(args, "known_kids")?;
    let revoked_seqs = seq_set(args, "revoked_seqs")?;
    let token = Token {
        aud,
        kid,
        revoked_seq,
    };
    Ok(admit(&token, &expected_aud, &known_kids, &revoked_seqs))
}

/// A required string field of `object`. Errors name the field only.
fn required_string(object: &Value, key: &str) -> Result<String> {
    match object.get(key) {
        Some(Value::Str(text)) => Ok(text.clone()),
        Some(_) => Err(format!("audience_kid.run: '{key}' must be a string")),
        None => Err(format!("audience_kid.run: '{key}' is required")),
    }
}

/// An optional array-of-strings field; absent or null means empty.
fn string_set(args: &Value, key: &str) -> Result<Vec<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let text = item
                    .as_str()
                    .ok_or_else(|| format!("audience_kid.run: {key}[{index}] must be a string"))?;
                out.push(text.to_string());
            }
            Ok(out)
        }
        Some(_) => Err(format!(
            "audience_kid.run: '{key}' must be an array of strings"
        )),
    }
}

/// An optional array-of-numbers field; absent or null means empty.
fn seq_set(args: &Value, key: &str) -> Result<Vec<u64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let seq = item.as_u64().ok_or_else(|| {
                    format!("audience_kid.run: {key}[{index}] must be a non-negative integer")
                })?;
                out.push(seq);
            }
            Ok(out)
        }
        Some(_) => Err(format!(
            "audience_kid.run: '{key}' must be an array of numbers"
        )),
    }
}
