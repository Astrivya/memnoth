//! Wave-6 F153 — team-graph-sync round-trip proof core.
//!
//! One bounded slice of the platform-correctness item: prove that a supplied
//! set of graph-sync operations survives a canonical encode/decode round trip
//! without loss or reordering. Operations are encoded into a deterministic,
//! length-prefixed string ordered by `(kind, id)`; that string is decoded back
//! into operations and compared with the sorted input. The receipt is the
//! proof — a stable round trip, or a named refusal when the operations cannot
//! be addressed unambiguously.
//!
//! A sync delta needs stable operation identities to round-trip. An empty id,
//! an empty kind, or a repeated `(kind, id)` pair is refused by name rather
//! than silently encoded, because such a delta has no addressable identity.
//! With no operations there is no round trip to prove, so the receipt is
//! honest unverifiability, never a pass.
//!
//! Pure: no files, no network, no clock, no process. The caller supplies the
//! operations as [`Value`] and gets a receipt from [`run`]. The module is
//! std-only and defines its own JSON-shaped [`Value`] and [`Result`] so it can
//! be compiled and tested on its own with `rustc --test`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-graph-sync-roundtrip/1";

/// One addressable graph-sync operation: a stable id and a stable kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    /// Stable identity of the thing the operation touches.
    pub id: String,
    /// Stable kind label of the operation.
    pub kind: String,
}

impl Operation {
    /// An operation addressing `id` with the given `kind`.
    pub fn new(id: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
        }
    }
}

/// A compact, self-contained JSON-shaped value.
///
/// Objects are `BTreeMap`s, so canonical serialisation is independent of
/// insertion order and a receipt renders identically however it was built.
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
    /// Read a field from an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(map) => map.get(key),
            _ => None,
        }
    }

    /// Borrow as a string, when that is the variant.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow as an array, when that is the variant.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Arr(items) => Some(items),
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

/// Why CLI-shaped arguments could not be read as a round-trip proof.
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

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result type used by this module, so the public entry reads
/// `run(args: &Value) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, Error>;

/// Build an object value from key/value pairs.
fn obj(entries: &[(&str, Value)]) -> Value {
    Value::Obj(
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect(),
    )
}

/// Encode operations as a deterministic length-prefixed string.
fn encode(operations: &[Operation]) -> String {
    let mut out = String::new();
    for operation in operations {
        out.push_str(&operation.id.len().to_string());
        out.push(':');
        out.push_str(&operation.id);
        out.push_str(&operation.kind.len().to_string());
        out.push(':');
        out.push_str(&operation.kind);
    }
    out
}

/// Read one length-prefixed field from `input`, advancing `pos`.
fn read_field(input: &str, pos: &mut usize) -> Result<String> {
    let rest = &input[*pos..];
    let colon = rest
        .find(':')
        .ok_or_else(|| Error::new("truncated length prefix in canonical form"))?;
    let digits = &rest[..colon];
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Error::new("malformed length prefix in canonical form"));
    }
    let len: usize = digits
        .parse()
        .map_err(|_| Error::new("length prefix out of range"))?;
    let start = *pos + colon + 1;
    let end = start
        .checked_add(len)
        .ok_or_else(|| Error::new("length prefix overflow"))?;
    if end > input.len() {
        return Err(Error::new("truncated field in canonical form"));
    }
    *pos = end;
    Ok(input[start..end].to_string())
}

/// Decode a canonical string back into operations.
fn decode(input: &str) -> Result<Vec<Operation>> {
    let mut operations = Vec::new();
    let mut pos = 0;
    while pos < input.len() {
        let id = read_field(input, &mut pos)?;
        let kind = read_field(input, &mut pos)?;
        operations.push(Operation { id, kind });
    }
    Ok(operations)
}

/// Refuse a delta that has no addressable identity, naming the offending op.
fn refused(operation: &Operation, cause: &str) -> Value {
    obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("operation_count", Value::Num(0)),
        ("canonical_bytes", Value::Null),
        ("round_trip_stable", Value::Bool(false)),
        (
            "refused",
            obj(&[
                ("id", Value::Str(operation.id.clone())),
                ("kind", Value::Str(operation.kind.clone())),
                ("cause", Value::Str(cause.to_string())),
            ]),
        ),
        ("operations", Value::Arr(Vec::new())),
        ("passed", Value::Bool(false)),
        ("verified", Value::Bool(false)),
        ("status", Value::Str("refused".to_string())),
        ("reason", Value::Str(cause.to_string())),
    ])
}

/// Prove that the supplied operations survive a canonical round trip.
///
/// Sorting by `(kind, id)` then encoding and decoding must reproduce the
/// sorted input exactly; `round_trip_stable` is true only when it does.
/// Duplicate or empty identities are named refusals. No operations produce an
/// honest unverified receipt with null statistics, never a pass.
pub fn check(operations: &[Operation]) -> Value {
    let count = operations.len() as u64;
    if operations.is_empty() {
        return obj(&[
            ("schema", Value::Str(SCHEMA.to_string())),
            ("operation_count", Value::Num(0)),
            ("canonical_bytes", Value::Null),
            ("round_trip_stable", Value::Bool(false)),
            ("refused", Value::Null),
            ("operations", Value::Arr(Vec::new())),
            ("passed", Value::Bool(false)),
            ("verified", Value::Bool(false)),
            ("status", Value::Str("unverified".to_string())),
            (
                "reason",
                Value::Str("no operations: unverified; empty evidence never passes".to_string()),
            ),
        ]);
    }

    let mut seen = BTreeSet::new();
    for operation in operations {
        if operation.id.trim().is_empty() {
            let cause = format!("operation kind '{}' has an empty id", operation.kind);
            return refused(operation, &cause);
        }
        if operation.kind.trim().is_empty() {
            let cause = format!("operation id '{}' has an empty kind", operation.id);
            return refused(operation, &cause);
        }
        if !seen.insert((operation.kind.clone(), operation.id.clone())) {
            let cause = format!(
                "duplicate operation identity (kind '{}', id '{}')",
                operation.kind, operation.id
            );
            return refused(operation, &cause);
        }
    }

    let mut sorted = operations.to_vec();
    sorted.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then_with(|| left.id.cmp(&right.id))
    });
    let canonical = encode(&sorted);
    let stable = decode(&canonical)
        .map(|decoded| decoded == sorted)
        .unwrap_or(false);
    let bytes = canonical.len() as u64;
    let rendered: Vec<Value> = sorted
        .iter()
        .map(|operation| {
            obj(&[
                ("id", Value::Str(operation.id.clone())),
                ("kind", Value::Str(operation.kind.clone())),
            ])
        })
        .collect();

    obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("operation_count", Value::Num(count)),
        ("canonical_bytes", Value::Num(bytes)),
        ("round_trip_stable", Value::Bool(stable)),
        ("refused", Value::Null),
        ("operations", Value::Arr(rendered)),
        ("passed", Value::Bool(stable)),
        ("verified", Value::Bool(true)),
        (
            "status",
            Value::Str(if stable { "pass" } else { "refused" }.to_string()),
        ),
        (
            "reason",
            Value::Str(if stable {
                format!("canonical encode/decode reproduced {count} operation(s) exactly")
            } else {
                "canonical encode/decode did not reproduce the operations".to_string()
            }),
        ),
    ])
}

/// CLI-shaped entry point: read `operations` from an object and return the
/// round-trip receipt.
///
/// `operations` is an array of objects carrying an `id` and a `kind` string.
/// A missing or null array reads as no evidence and yields the honest
/// unverified receipt from [`check`]. A malformed entry is an error naming its
/// index, never a partial proof.
pub fn run(args: &Value) -> Result<Value> {
    let operations = match args.get("operations") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Arr(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_operation(item, index))
            .collect::<Result<Vec<Operation>>>()?,
        Some(_) => return Err(Error::new("`operations` must be an array")),
    };
    Ok(check(&operations))
}

/// Read one operation object, refusing malformed entries by index.
fn parse_operation(value: &Value, index: usize) -> Result<Operation> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new(format!("operation {index} is missing an 'id' string")))?;
    let kind = value
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new(format!("operation {index} is missing a 'kind' string")))?;
    Ok(Operation::new(id, kind))
}

/// Write one value as compact canonical JSON.
fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Num(number) => out.push_str(&number.to_string()),
        Value::Str(text) => write_quoted(text, out),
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
        Value::Obj(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_quoted(key, out);
                out.push(':');
                write_canonical(item, out);
            }
            out.push('}');
        }
    }
}

/// Write a quoted JSON string, escaping the characters that must not appear
/// literally.
fn write_quoted(text: &str, out: &mut String) {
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
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}
