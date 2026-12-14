//! Wave-6 F09 — temporal distillation: a canonical statement for `believed(V, K)`.
//!
//! A distilling vault grows compact, immutable statements of what it believed
//! at two independent instants: `valid_ms`, when the claim held in the world,
//! and `known_ms`, when the vault learned it. The two axes are never collapsed.
//! A statement is a cache over the belief ledger, not a replacement for it:
//! [`distill`] renders one assertion in a canonical form and [`equivalent`]
//! checks, without a model or a clock, whether a raw answer says the same thing.
//!
//! Equivalence is exact on all three fields. The valid instant and the known
//! instant are compared as integers, never rounded or windowed, and the claim
//! is compared after edge whitespace is removed while its interior bytes stay
//! verbatim. An answer that shifts either clock by one millisecond, or edits
//! the claim, is a mismatch — the same discipline a pack verifier needs when
//! it replays a compact form against the raw history it claims to summarise.
//!
//! This module is deliberately std-only. It defines its own [`Value`] and its
//! own JSON reader/writer so it can be compiled and tested with plain `rustc`,
//! and so adding it to the crate needs no new dependency or manifest change.

use std::collections::BTreeMap;
use std::fmt;

/// Declared schema tag carried in every wire receipt. A caller that sends a
/// different schema is refused rather than guessed at.
pub const SCHEMA: &str = "mn-temporal-distill/1";

/// Prefix of the canonical `believed(V,K)` statement.
const PREFIX: &str = "believed(V=";

/// Errors raised by the wire entry point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DistillError {
    /// A required field was absent from the arguments.
    MissingField(&'static str),
    /// A field was present but of the wrong JSON type.
    InvalidType(&'static str),
    /// A caller declared a schema this module does not implement.
    BadSchema(String),
    /// The text handed to [`run_json`] was not a single canonical JSON value.
    InvalidJson(String),
    /// The claim was empty or all whitespace; there is nothing to distill.
    EmptyText,
}

impl fmt::Display for DistillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingField(name) => write!(f, "missing '{name}' field"),
            Self::InvalidType(name) => write!(f, "'{name}' has the wrong type"),
            Self::BadSchema(schema) => write!(f, "unsupported schema: {schema}"),
            Self::InvalidJson(text) => write!(f, "invalid distillation arguments: {text}"),
            Self::EmptyText => write!(f, "claim text must not be empty"),
        }
    }
}

impl std::error::Error for DistillError {}

/// Result alias used by the wire entry point.
pub type Result<T> = std::result::Result<T, DistillError>;

/// One bi-temporal assertion to distill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assert {
    /// When the claim held in the world (valid time), in ms since the epoch.
    pub valid_ms: u64,
    /// When the vault learned the claim (transaction time), in ms since the
    /// epoch. Independent of `valid_ms`: neither side is derived from the other.
    pub known_ms: u64,
    /// The claim itself, carried verbatim apart from edge whitespace.
    pub text: String,
}

impl Assert {
    /// Build an assertion from its three fields.
    pub fn new(valid_ms: u64, known_ms: u64, text: impl Into<String>) -> Self {
        Self {
            valid_ms,
            known_ms,
            text: text.into(),
        }
    }
}

/// The canonical claim: edge whitespace removed, interior bytes verbatim.
fn canonical_text(a: &Assert) -> &str {
    a.text.trim()
}

/// Render an assertion as its canonical statement.
///
/// The form is exactly `believed(V=<valid_ms>,K=<known_ms>) <text>`, with no
/// insignificant whitespace and no padding on the two integers. The same
/// assertion always yields the same bytes, so a statement can be hashed,
/// stored and replayed offline. No clock, vault or network is consulted.
pub fn distill(a: &Assert) -> String {
    format!(
        "{PREFIX}{},K={}) {}",
        a.valid_ms,
        a.known_ms,
        canonical_text(a)
    )
}

/// Split a statement of the form `believed(V=<d>,K=<d>) <text>` into its three
/// fields. Any malformed prefix, clock or missing separator yields `None`; the
/// caller then treats the raw answer as a plain claim.
fn parse_statement(raw: &str) -> Option<(u64, u64, &str)> {
    let rest = raw.strip_prefix(PREFIX)?;
    let comma = rest.find(",K=")?;
    let valid_ms = rest[..comma].parse::<u64>().ok()?;
    let after_k = &rest[comma + 3..];
    let close = after_k.find(") ")?;
    let known_ms = after_k[..close].parse::<u64>().ok()?;
    Some((valid_ms, known_ms, after_k[close + 2..].trim()))
}

/// Whether a raw answer is equivalent to the distillation of `a`.
///
/// An answer is accepted in two shapes: the bare claim text, or a full
/// `believed(V,K)` statement. In the statement shape all three fields are
/// compared exactly — a shifted valid instant, a shifted known instant or a
/// different claim is a mismatch. The bare-text check runs first so a claim
/// that literally begins with `believed(V=` is still judged as its own text.
pub fn equivalent(a: &Assert, raw: &str) -> bool {
    let raw = raw.trim();
    if raw.is_empty() {
        return false;
    }
    if raw == canonical_text(a) {
        return true;
    }
    match parse_statement(raw) {
        Some((valid_ms, known_ms, text)) => {
            valid_ms == a.valid_ms && known_ms == a.known_ms && text == canonical_text(a)
        }
        None => false,
    }
}

/// A canonical, self-contained JSON value.
///
/// Objects are `BTreeMap`s, so serialisation is independent of insertion
/// order. That makes a receipt reproducible after a text round trip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(BTreeMap<String, Value>),
}

impl Value {
    /// Look up a field on an object. Any other shape has no fields.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(fields) => fields.get(key),
            _ => None,
        }
    }

    /// Borrow a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text.as_str()),
            _ => None,
        }
    }

    /// Borrow an unsigned integer value.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(number) => Some(*number),
            _ => None,
        }
    }

    /// Compact canonical JSON: object keys sorted, no insignificant whitespace.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_canonical(self, &mut out);
        out
    }
}

/// Parse JSON text into a [`Value`].
///
/// Returns `None` on any malformed input: trailing bytes, bad escapes,
/// negative or fractional numbers, leading zeros and truncated structures are
/// all refused rather than silently repaired.
pub fn from_json(text: &str) -> Option<Value> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        pos: 0,
    };
    let value = parser.value()?;
    parser.skip_ws();
    (parser.pos == parser.bytes.len()).then_some(value)
}

/// CLI/MCP-shaped entry point: read one assertion from a JSON object, distill
/// it and return the receipt. The assertion may be flat at the top level or
/// nested under `assert`. When `raw` is supplied the receipt also carries the
/// equivalence verdict; without it no verdict is claimed.
pub fn run(args: &Value) -> Result<Value> {
    if let Some(schema) = args.get("schema") {
        match schema.as_str() {
            Some(text) if text == SCHEMA => {}
            Some(text) => return Err(DistillError::BadSchema(text.to_string())),
            None => return Err(DistillError::InvalidType("schema")),
        }
    }
    let body = args.get("assert").unwrap_or(args);
    let assertion = Assert {
        valid_ms: field_u64(body, "valid_ms")?,
        known_ms: field_u64(body, "known_ms")?,
        text: field_str(body, "text")?,
    };
    if canonical_text(&assertion).is_empty() {
        return Err(DistillError::EmptyText);
    }

    let mut fields = BTreeMap::new();
    fields.insert("schema".to_string(), Value::Str(SCHEMA.to_string()));
    fields.insert("valid_ms".to_string(), Value::Num(assertion.valid_ms));
    fields.insert("known_ms".to_string(), Value::Num(assertion.known_ms));
    fields.insert("statement".to_string(), Value::Str(distill(&assertion)));
    if let Some(raw) = args.get("raw").or_else(|| body.get("raw")) {
        let raw = raw.as_str().ok_or(DistillError::InvalidType("raw"))?;
        fields.insert(
            "equivalent".to_string(),
            Value::Bool(equivalent(&assertion, raw)),
        );
    }
    Ok(Value::Obj(fields))
}

/// Convenience wrapper for callers holding JSON text instead of a [`Value`].
pub fn run_json(text: &str) -> Result<Value> {
    let args = from_json(text).ok_or_else(|| DistillError::InvalidJson(text.to_string()))?;
    run(&args)
}

fn field_u64(value: &Value, key: &'static str) -> Result<u64> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or(DistillError::MissingField(key))
}

fn field_str(value: &Value, key: &'static str) -> Result<String> {
    let text = value.get(key).and_then(Value::as_str).ok_or_else(|| {
        if value.get(key).is_some() {
            DistillError::InvalidType(key)
        } else {
            DistillError::MissingField(key)
        }
    })?;
    Ok(text.to_string())
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(number) => out.push_str(&number.to_string()),
        Value::Str(text) => write_json_string(text, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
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
                write_canonical(val, out);
            }
            out.push('}');
        }
    }
}

fn write_json_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        while matches!(self.bytes.get(self.pos), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.pos += 1;
        }
    }

    fn literal(&mut self, word: &[u8]) -> bool {
        match self.bytes.get(self.pos..self.pos + word.len()) {
            Some(slice) if slice == word => {
                self.pos += word.len();
                true
            }
            _ => false,
        }
    }

    fn value(&mut self) -> Option<Value> {
        self.skip_ws();
        match self.bytes.get(self.pos).copied()? {
            b'n' if self.literal(b"null") => Some(Value::Null),
            b't' if self.literal(b"true") => Some(Value::Bool(true)),
            b'f' if self.literal(b"false") => Some(Value::Bool(false)),
            b'"' => self.string().map(Value::Str),
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                self.skip_ws();
                if self.bytes.get(self.pos) == Some(&b']') {
                    self.pos += 1;
                    return Some(Value::Arr(items));
                }
                loop {
                    items.push(self.value()?);
                    self.skip_ws();
                    match self.bytes.get(self.pos) {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Some(Value::Arr(items));
                        }
                        _ => return None,
                    }
                }
            }
            b'{' => {
                self.pos += 1;
                let mut fields = BTreeMap::new();
                self.skip_ws();
                if self.bytes.get(self.pos) == Some(&b'}') {
                    self.pos += 1;
                    return Some(Value::Obj(fields));
                }
                loop {
                    self.skip_ws();
                    if self.bytes.get(self.pos) != Some(&b'"') {
                        return None;
                    }
                    let key = self.string()?;
                    self.skip_ws();
                    if self.bytes.get(self.pos) != Some(&b':') {
                        return None;
                    }
                    self.pos += 1;
                    let val = self.value()?;
                    fields.insert(key, val);
                    self.skip_ws();
                    match self.bytes.get(self.pos) {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Some(Value::Obj(fields));
                        }
                        _ => return None,
                    }
                }
            }
            b'0'..=b'9' => self.number(),
            _ => None,
        }
    }

    fn string(&mut self) -> Option<String> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return None;
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            let byte = *self.bytes.get(self.pos)?;
            self.pos += 1;
            match byte {
                b'"' => return Some(out),
                b'\\' => {
                    let escape = *self.bytes.get(self.pos)?;
                    self.pos += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{08}'),
                        b'f' => out.push('\u{0c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let high = self.hex4()?;
                            let code = if (0xd800..=0xdbff).contains(&high) {
                                if self.bytes.get(self.pos) != Some(&b'\\')
                                    || self.bytes.get(self.pos + 1) != Some(&b'u')
                                {
                                    return None;
                                }
                                self.pos += 2;
                                let low = self.hex4()?;
                                if !(0xdc00..=0xdfff).contains(&low) {
                                    return None;
                                }
                                0x1_0000 + ((high - 0xd800) << 10) + (low - 0xdc00)
                            } else if (0xdc00..=0xdfff).contains(&high) {
                                return None;
                            } else {
                                high
                            };
                            out.push(char::from_u32(code)?);
                        }
                        _ => return None,
                    }
                }
                b if b < 0x20 => return None,
                b if b < 0x80 => out.push(b as char),
                b => {
                    let width = match b {
                        0xc0..=0xdf => 2,
                        0xe0..=0xef => 3,
                        0xf0..=0xf7 => 4,
                        _ => return None,
                    };
                    let start = self.pos - 1;
                    let end = start + width;
                    let piece = std::str::from_utf8(self.bytes.get(start..end)?).ok()?;
                    out.push_str(piece);
                    self.pos = end;
                }
            }
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..4 {
            let byte = *self.bytes.get(self.pos)?;
            self.pos += 1;
            let digit = match byte {
                b'0'..=b'9' => (byte - b'0') as u32,
                b'a'..=b'f' => (byte - b'a' + 10) as u32,
                b'A'..=b'F' => (byte - b'A' + 10) as u32,
                _ => return None,
            };
            value = (value << 4) | digit;
        }
        Some(value)
    }

    fn number(&mut self) -> Option<Value> {
        let start = self.pos;
        let mut number = 0u64;
        while let Some(byte @ b'0'..=b'9') = self.bytes.get(self.pos).copied() {
            number = number.checked_mul(10)?.checked_add((byte - b'0') as u64)?;
            self.pos += 1;
        }
        if self.pos == start || (self.bytes[start] == b'0' && self.pos - start > 1) {
            return None;
        }
        if matches!(
            self.bytes.get(self.pos),
            Some(b'.' | b'e' | b'E' | b'+' | b'-')
        ) {
            return None;
        }
        Some(Value::Num(number))
    }
}
