//! Wave-6 F161 — release verification and rollback reachability as a kernel.
//!
//! This is a bounded, I/O-free decision core for the release gate. It is
//! handed the artifact attestations and the version history; it reads no
//! release host, key store, signing tool, or clock. An artifact is `verified`
//! only when its signature attestation is valid **and** its digest matches.
//! Anything else is refused by name, so an unsigned or mismatched artifact
//! can never be claimed as verified (fail-closed).
//!
//! A rollback target is `reachable` only when it names a version actually
//! present in the supplied history; an absent target is refused rather than
//! assumed. The digest here is an opaque string supplied by the caller — this
//! core does not recompute or cryptographically validate it, and says so.

use std::fmt::Write as _;

/// Schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-release-signature/1";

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

/// A small JSON-shaped value so a receipt can be rendered without a crate.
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

    /// Borrow the items of an array value.
    pub fn as_arr(&self) -> Option<&[Value]> {
        if let Value::Arr(items) = self {
            Some(items)
        } else {
            None
        }
    }

    /// Render this value as compact, canonical JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn strings(value: &Value, what: &str) -> Result<Vec<String>> {
    let items = value
        .as_arr()
        .ok_or_else(|| Error::new(format!("{what} must be an array of strings")))?;
    let mut result = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let text = item
            .as_str()
            .ok_or_else(|| Error::new(format!("{what}[{index}] must be a string")))?;
        result.push(text.to_owned());
    }
    Ok(result)
}

/// Decide which artifacts are verified and whether a rollback target exists.
///
/// Each artifact contributes one decision. A missing signature attestation or
/// a digest mismatch is a named refusal; no artifact is verified on a partial
/// attestation. `previous_versions` is the only source of rollback reachability.
pub fn run(input: &Value) -> Result<Value> {
    let artifacts = input
        .get("artifacts")
        .and_then(Value::as_arr)
        .ok_or_else(|| Error::new("input must carry an \"artifacts\" array"))?;

    let mut verified: Vec<Value> = Vec::new();
    let mut refused: Vec<Value> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (index, item) in artifacts.iter().enumerate() {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                Error::new(format!(
                    "artifacts[{index}] must carry a non-empty \"name\""
                ))
            })?;
        if seen.iter().any(|n| n == name) {
            return Err(Error::new(format!("duplicate artifact name: {name}")));
        }
        seen.push(name.to_owned());

        let signature_valid = matches!(item.get("signature_valid"), Some(Value::Bool(true)));
        let digest_matches = matches!(item.get("digest_matches"), Some(Value::Bool(true)));
        let digest = item.get("digest").and_then(Value::as_str).unwrap_or("");

        if signature_valid && digest_matches && !digest.is_empty() {
            verified.push(Value::Obj(vec![
                ("name".to_owned(), Value::Str(name.to_owned())),
                ("digest".to_owned(), Value::Str(digest.to_owned())),
            ]));
        } else {
            let reason = if !signature_valid {
                "unsigned"
            } else if !digest_matches {
                "digest_mismatch"
            } else {
                "missing_digest"
            };
            refused.push(Value::Obj(vec![
                ("name".to_owned(), Value::Str(name.to_owned())),
                ("reason".to_owned(), Value::Str(reason.to_owned())),
            ]));
        }
    }

    let previous = match input.get("previous_versions") {
        Some(value) => strings(value, "previous_versions")?,
        None => Vec::new(),
    };
    let rollback_to = input
        .get("rollback_to")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let (rollback_verdict, rollback_reason) = if rollback_to.is_empty() {
        ("none", "no rollback target supplied")
    } else if previous.iter().any(|v| v == &rollback_to) {
        ("reachable", "target present in previous versions")
    } else {
        ("refused", "rollback_target_unavailable")
    };

    let total = artifacts.len() as u64;
    let verified_count = verified.len() as u64;
    let refused_count = refused.len() as u64;
    let status = if artifacts.is_empty() && rollback_to.is_empty() {
        "empty"
    } else {
        "checked"
    };
    let fail_closed = verified.iter().all(|v| {
        // Every verified row was built only from a valid signature and a
        // matching, non-empty digest; refuse anything else by construction.
        v.get("digest")
            .and_then(Value::as_str)
            .map(|d| !d.is_empty())
            .unwrap_or(false)
    });

    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("status".to_owned(), Value::Str(status.to_owned())),
        ("verified".to_owned(), Value::Arr(verified)),
        ("refused".to_owned(), Value::Arr(refused)),
        (
            "rollback".to_owned(),
            Value::Obj(vec![
                ("target".to_owned(), Value::Str(rollback_to)),
                (
                    "verdict".to_owned(),
                    Value::Str(rollback_verdict.to_owned()),
                ),
                ("reason".to_owned(), Value::Str(rollback_reason.to_owned())),
            ]),
        ),
        (
            "counts".to_owned(),
            Value::Obj(vec![
                ("total".to_owned(), Value::Num(total)),
                ("verified".to_owned(), Value::Num(verified_count)),
                ("refused".to_owned(), Value::Num(refused_count)),
            ]),
        ),
        (
            "invariant".to_owned(),
            Value::Obj(vec![
                (
                    "counts_reconcile".to_owned(),
                    Value::Bool(verified_count + refused_count == total),
                ),
                ("fail_closed".to_owned(), Value::Bool(fail_closed)),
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
