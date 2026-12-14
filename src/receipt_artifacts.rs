//! Wave-6 F71 — shareable receipt artefacts as a minimal mint/verify kernel.
//!
//! This is a bounded, I/O-free model of the shareable-receipt seam: it never
//! reads a file, a socket, or a clock. A caller hands it a receipt body, it
//! mints a labelled packet with a deterministic digest, and a later caller
//! hands the same body plus that digest back to `verify`. The verdict is
//! `reproduce` only when the body re-derives the exact digest; a changed body
//! is refused by name and never claims reproduction.
//!
//! The digest is a deterministic 64-bit FNV-1a over the canonical JSON body.
//! It is a recomputation check, not a signature: no key, no product name, and
//! no claim of tamper-resistance is implied. Its limit is stated here.

use std::fmt::Write as _;

/// Schema tag on every packet this module emits.
pub const SCHEMA: &str = "mn-receipt-artifact/1";

/// The only way reporting can fail: the input was not well-formed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    /// An error with a human-readable cause.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The cause.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result alias used by this module.
pub type Result<T> = std::result::Result<T, Error>;

/// A small JSON-shaped value so a packet can be rendered without a crate.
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
    /// Look up a field by key on an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        if let Value::Obj(fields) = self {
            fields.iter().find(|(name, _)| name == key).map(|(_, v)| v)
        } else {
            None
        }
    }

    /// Borrow the string of a string value.
    pub fn as_str(&self) -> Option<&str> {
        if let Value::Str(text) = self {
            Some(text)
        } else {
            None
        }
    }

    /// Whether this value is an empty object or array.
    pub fn is_empty_collection(&self) -> bool {
        match self {
            Value::Obj(fields) => fields.is_empty(),
            Value::Arr(items) => items.is_empty(),
            _ => false,
        }
    }

    /// Render this value as compact, canonical JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn fingerprint(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// Mint or verify a shareable packet.
///
/// `action` is `mint` or `verify`. Both return the same named schema. Under
/// `verify`, `packet_digest` must equal the digest re-derived from `body`;
/// otherwise the verdict is a named refusal with `reproduced` false.
pub fn run(input: &Value) -> Result<Value> {
    let action = input
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new("input must carry an \"action\" string"))?;
    let body = input
        .get("body")
        .ok_or_else(|| Error::new("input must carry a \"body\" value"))?;
    let label = input
        .get("label")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("unlabelled");

    let digest = fingerprint(&body.to_json_string());
    let status = if body.is_empty_collection() {
        "empty"
    } else {
        "packet"
    };

    let (verdict, reproduced, reason) = match action {
        "mint" => (
            if status == "empty" { "empty" } else { "minted" },
            false,
            if status == "empty" {
                "empty body minted no shareable claim"
            } else {
                "packet sealed; re-derive the digest to verify"
            },
        ),
        "verify" => {
            let supplied = input
                .get("packet_digest")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::new("verify requires a \"packet_digest\" string"))?;
            if status == "empty" {
                ("empty", false, "empty body cannot be reproduced")
            } else if supplied == digest {
                ("reproduce", true, "body re-derived the supplied digest")
            } else {
                ("refused", false, "digest_mismatch")
            }
        }
        other => {
            return Err(Error::new(format!(
                "unknown action {other:?}: expected \"mint\" or \"verify\""
            )));
        }
    };

    let verified = if reproduced { 1 } else { 0 };
    let refused = if verdict == "refused" { 1 } else { 0 };
    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("action".to_owned(), Value::Str(action.to_owned())),
        ("status".to_owned(), Value::Str(status.to_owned())),
        ("verdict".to_owned(), Value::Str(verdict.to_owned())),
        ("label".to_owned(), Value::Str(label.to_owned())),
        ("digest".to_owned(), Value::Str(digest)),
        ("reproduced".to_owned(), Value::Bool(reproduced)),
        ("reason".to_owned(), Value::Str(reason.to_owned())),
        (
            "counts".to_owned(),
            Value::Obj(vec![
                ("total".to_owned(), Value::Num(1)),
                ("verified".to_owned(), Value::Num(verified)),
                ("refused".to_owned(), Value::Num(refused)),
            ]),
        ),
        (
            "invariant".to_owned(),
            Value::Obj(vec![
                (
                    "reproduced_matches_verdict".to_owned(),
                    Value::Bool(reproduced == (verdict == "reproduce")),
                ),
                (
                    "refused_never_reproduces".to_owned(),
                    Value::Bool(refused == 0 || !reproduced),
                ),
            ]),
        ),
    ]))
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Str(s) => write_json_string(s, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Obj(fields) => {
            out.push('{');
            for (index, (key, val)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json_string(key, out);
                out.push(':');
                write_json(val, out);
            }
            out.push('}');
        }
    }
}

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
