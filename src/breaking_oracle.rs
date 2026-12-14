//! Wave-6 F15 — breaking-change oracle.
//!
//! Compare two declarations of a public surface and say whether the change is
//! breaking: a *capability* (a named line) that disappears, or a declared
//! *shape* (`name:kind`) that changes, breaks consumers. A pure addition does
//! not. There is no third "maybe safe" bucket: when the evidence cannot be
//! trusted, the verdict is [`Verdict::Unknown`] and automation gets exit 5 so
//! it can tell an unverdictable change from a known break (exit 2) or a pass
//! (exit 0) without parsing the receipt.
//!
//! # Declaration format
//!
//! Each side is text with one capability per line, optionally followed by a
//! `:kind` token that declares its shape. Blank lines and `#` comments are
//! ignored. Names are trimmed, so `vault search` and ` vault search ` are the
//! same capability. When `before` leaves a shape undeclared (`name`), no shape
//! claim is being made and the oracle compares names only; when `before`
//! declares a shape, changing or dropping it is a break.
//!
//! # Fails closed
//!
//! A malformed declaration (empty name, a second `:`, or a duplicate name) is
//! unknown evidence, not a guess. Comparing two empty surfaces is also
//! unknown: there is no evidence that anything was checked. No path reports a
//! pass from evidence it could not read.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own (`rustc --test tests/breaking_oracle.rs`); the crate wires it in with
//! `pub mod breaking_oracle;` in `lib.rs`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Schema tag on every receipt this module returns.
pub const SCHEMA: &str = "mn-breaking-oracle/1";

/// What the oracle concluded about a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// A capability was removed or its declared shape changed.
    Breaking,
    /// The change is additions only, or there is no change at all.
    NonBreaking,
    /// The evidence was missing or unreadable; no verdict can be trusted.
    Unknown,
}

impl Verdict {
    /// Stable lowercase label used in the receipt.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Breaking => "breaking",
            Self::NonBreaking => "non-breaking",
            Self::Unknown => "unknown",
        }
    }
}

/// The process exit code for a verdict: pass 0, break 2, unknown 5.
///
/// Exit 5 is reserved for "could not verdict" so automation can tell a known
/// break from missing or malformed evidence without parsing the report, and so
/// an unverdictable change is never confused with a pass.
pub fn exit_code(verdict: &Verdict) -> i32 {
    match verdict {
        Verdict::NonBreaking => 0,
        Verdict::Breaking => 2,
        Verdict::Unknown => 5,
    }
}

/// The full, auditable result of one comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// The verdict a caller should gate on.
    pub verdict: Verdict,
    /// Stable code for why that verdict was reached.
    pub reason: &'static str,
    /// Names present before but absent after.
    pub removed: Vec<String>,
    /// Names present after but absent before.
    pub added: Vec<String>,
    /// Names kept but with a changed declared shape.
    pub changed: Vec<String>,
}

/// Parse a declaration into a name → shape map, or `None` on bad evidence.
fn parse_surface(text: &str) -> Option<BTreeMap<String, String>> {
    let mut items = BTreeMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, kind) = match line.split_once(':') {
            Some((name, kind)) => (name.trim(), kind.trim()),
            None => (line, ""),
        };
        if name.is_empty() || kind.contains(':') {
            return None;
        }
        if items.insert(name.to_owned(), kind.to_owned()).is_some() {
            return None;
        }
    }
    Some(items)
}

/// Compare `before` with `after`, reporting the verdict and the evidence rows.
///
/// The verdict has one source: [`classify`] reads `Comparison::verdict` and
/// [`run`] renders the same `Comparison`, so the receipt and the gate cannot
/// disagree.
pub fn compare(before: &str, after: &str) -> Comparison {
    let (before_items, after_items) = match (parse_surface(before), parse_surface(after)) {
        (Some(before), Some(after)) => (before, after),
        _ => {
            return Comparison {
                verdict: Verdict::Unknown,
                reason: "malformed_evidence",
                removed: Vec::new(),
                added: Vec::new(),
                changed: Vec::new(),
            };
        }
    };
    if before_items.is_empty() && after_items.is_empty() {
        return Comparison {
            verdict: Verdict::Unknown,
            reason: "no_evidence",
            removed: Vec::new(),
            added: Vec::new(),
            changed: Vec::new(),
        };
    }

    let mut removed = Vec::new();
    let mut added = Vec::new();
    let mut changed = Vec::new();
    for (name, kind) in &before_items {
        match after_items.get(name) {
            None => removed.push(name.clone()),
            Some(next) if !kind.is_empty() && next != kind => changed.push(name.clone()),
            Some(_) => {}
        }
    }
    for name in after_items.keys() {
        if !before_items.contains_key(name) {
            added.push(name.clone());
        }
    }

    let (verdict, reason) = if !removed.is_empty() {
        (Verdict::Breaking, "removed_capability")
    } else if !changed.is_empty() {
        (Verdict::Breaking, "shape_changed")
    } else if added.is_empty() {
        (Verdict::NonBreaking, "unchanged")
    } else {
        (Verdict::NonBreaking, "additions_only")
    };

    Comparison {
        verdict,
        reason,
        removed,
        added,
        changed,
    }
}

/// Classify the change from `before` to `after` as one [`Verdict`].
pub fn classify(before: &str, after: &str) -> Verdict {
    compare(before, after).verdict
}

/// An argument or rendering error from this module.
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

/// A small JSON-shaped value so a verdict receipt can be rendered without a
/// dependency on a JSON crate. Maps to `serde_json::Value` at the crate edge.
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

impl Value {
    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

/// Look up a named field in an object value.
pub fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

fn named_strings(names: &[String]) -> Value {
    Value::Arr(names.iter().map(|name| Value::Str(name.clone())).collect())
}

/// Build a verdict receipt from JSON args.
///
/// Args must be an object with `before` and `after` strings. Malformed
/// *arguments* are an error; malformed *declarations* are an honest unknown
/// receipt, never an error that could be mistaken for a transport failure.
pub fn run(args: &Value) -> Result<Value> {
    let before = field(args, "before")
        .and_then(Value::as_str_ref)
        .ok_or_else(|| Error::new("args.before must be a string"))?;
    let after = field(args, "after")
        .and_then(Value::as_str_ref)
        .ok_or_else(|| Error::new("args.after must be a string"))?;

    let comparison = compare(before, after);
    let before_count = parse_surface(before).map_or(0, |items| items.len()) as u64;
    let after_count = parse_surface(after).map_or(0, |items| items.len()) as u64;
    let verdict = comparison.verdict;

    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        (
            "verdict".to_owned(),
            Value::Str(verdict.as_str().to_owned()),
        ),
        (
            "exit_code".to_owned(),
            Value::Num(exit_code(&verdict) as u64),
        ),
        (
            "reason".to_owned(),
            Value::Str(comparison.reason.to_owned()),
        ),
        ("removed".to_owned(), named_strings(&comparison.removed)),
        ("added".to_owned(), named_strings(&comparison.added)),
        ("changed".to_owned(), named_strings(&comparison.changed)),
        ("before_count".to_owned(), Value::Num(before_count)),
        ("after_count".to_owned(), Value::Num(after_count)),
    ]))
}

impl Value {
    fn as_str_ref(&self) -> Option<&str> {
        match self {
            Value::Str(value) => Some(value),
            _ => None,
        }
    }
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
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
