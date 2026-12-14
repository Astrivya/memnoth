//! Wave-6 F68 — Regulatory evidence packs as a bounded, I/O-free core.
//!
//! The proof gate for this item is that an outside reviewer can accept a
//! pack handed over for inspection. This module does exactly the part that
//! can be checked without a reviewer: it builds one manifest that names
//! exactly what was handed over — every item, a total, per-kind counts and an
//! integrity digest — and lets the same manifest be re-checked later.
//!
//! The digest is a domain-separated checksum over a canonical transcript of
//! the manifest. It detects edits made after packing: a changed item, a count
//! that no longer matches the items, or a missing or wrong digest all make
//! `verify` report `false`. It is not a signature and claims nothing about
//! who packed the manifest.
//!
//! An empty pack is stated, not dressed up: `total: 0`, no counts,
//! `empty: true`, a note saying no evidence was supplied, and the digest of
//! the empty manifest. It verifies as an empty pack, never as evidence of
//! anything.
//!
//! # Standalone
//!
//! Std-only so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` is a small JSON-shaped enum that maps to
//! `serde_json::Value` at the crate edge. Caller state is never mutated and
//! no file, clock or network is read; timestamps arrive on the items.

use std::collections::BTreeMap;

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-evidence-pack/1";

/// Digest algorithm tag, stated honestly rather than implied to be a
/// cryptographic signature scheme.
pub const HASH_ALG: &str = "fnv1a-64";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// One item of evidence handed over in a pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    pub id: String,
    pub kind: String,
    pub at_ms: u64,
}

impl Evidence {
    /// Read an item from an object with `id`, `kind` and `at_ms`. A missing or
    /// wrongly typed field, or a blank `id`/`kind`, is an error: an item whose
    /// identity or category is unknown must not enter a pack.
    fn from_value(value: &Value) -> Result<Self> {
        let id = match get(value, "id").and_then(as_str) {
            Some(id) if !id.trim().is_empty() => id.to_owned(),
            _ => return Err("evidence.id must be a non-blank string".to_owned()),
        };
        let kind = match get(value, "kind").and_then(as_str) {
            Some(kind) if !kind.trim().is_empty() => kind.to_owned(),
            _ => return Err("evidence.kind must be a non-blank string".to_owned()),
        };
        let at_ms = match get(value, "at_ms").and_then(as_num) {
            Some(at_ms) => at_ms,
            None => return Err("evidence.at_ms must be an unsigned integer".to_owned()),
        };
        Ok(Self { id, kind, at_ms })
    }

    fn to_value(&self) -> Value {
        Value::Obj(vec![
            field("id", s(&self.id)),
            field("kind", s(&self.kind)),
            field("at_ms", num(self.at_ms)),
        ])
    }
}

/// Length-prefixed field so separator bytes inside a value cannot be
/// mistaken for transcript structure.
fn field_text(value: &str) -> String {
    format!("{}:{value}", value.len())
}

/// Canonical transcript: schema, total, sorted counts, then every item in
/// order. The same items in the same order always give the same digest.
fn transcript(items: &[Evidence], counts: &BTreeMap<String, usize>) -> String {
    let mut text = String::new();
    text.push_str(SCHEMA);
    text.push('\n');
    text.push_str(&format!("total={}\n", items.len()));
    for (kind, count) in counts {
        text.push_str(&format!("kind={}={count}\n", field_text(kind)));
    }
    for item in items {
        text.push_str(&format!(
            "item\t{}\t{}\t{}\n",
            field_text(&item.id),
            field_text(&item.kind),
            item.at_ms
        ));
    }
    text
}

/// Domain-separated FNV-1a checksum of `text`, rendered as hex.
fn digest(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut absorb = |byte: u8| {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    };
    for byte in text.as_bytes() {
        absorb(*byte);
    }
    format!("{hash:016x}")
}

fn counts_by_kind(items: &[Evidence]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for item in items {
        *counts.entry(item.kind.clone()).or_default() += 1;
    }
    counts
}

fn pack_digest(items: &[Evidence], counts: &BTreeMap<String, usize>) -> String {
    digest(&transcript(items, counts))
}

/// Parse evidence rows from an array, naming the offending row in errors.
fn items_from_rows(rows: &[Value]) -> Result<Vec<Evidence>> {
    rows.iter()
        .enumerate()
        .map(|(index, row)| {
            Evidence::from_value(row).map_err(|error| format!("evidence.items[{index}]: {error}"))
        })
        .collect()
}

/// Build the `mn-evidence-pack/1` manifest for `items`.
fn pack(items: &[Evidence]) -> Value {
    let counts = counts_by_kind(items);
    let counts_value: Vec<(String, Value)> = counts
        .iter()
        .map(|(kind, count)| (kind.clone(), num(*count as u64)))
        .collect();
    let note = if items.is_empty() {
        "empty pack: no evidence items were supplied"
    } else {
        "digest is an integrity checksum over the manifest, not a signature"
    };
    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("action", s("pack")),
        field("total", num(items.len() as u64)),
        field("counts_by_kind", Value::Obj(counts_value)),
        field(
            "items",
            Value::Arr(items.iter().map(Evidence::to_value).collect()),
        ),
        field("empty", Value::Bool(items.is_empty())),
        field("hash", s(&pack_digest(items, &counts))),
        field("hash_alg", s(HASH_ALG)),
        field("note", s(note)),
    ])
}

/// Build a `verify` receipt for `manifest`, reporting a tampered manifest as
/// `verified: false` rather than throwing.
fn verify_receipt(manifest: &Value) -> Value {
    let rows = match get(manifest, "items").and_then(as_arr) {
        Some(rows) => rows,
        None => {
            return Value::Obj(vec![
                field("schema", s(SCHEMA)),
                field("action", s("verify")),
                field("verified", Value::Bool(false)),
                field("reason", s("manifest has no 'items' array")),
            ]);
        }
    };

    let items = match items_from_rows(rows) {
        Ok(items) => items,
        Err(error) => {
            return Value::Obj(vec![
                field("schema", s(SCHEMA)),
                field("action", s("verify")),
                field("verified", Value::Bool(false)),
                field("reason", s(&error)),
            ]);
        }
    };

    let counts = counts_by_kind(&items);
    let mut verified = true;
    let mut reason = "ok";

    if get(manifest, "total").and_then(as_num) != Some(items.len() as u64) {
        verified = false;
        reason = "recorded total does not match the items";
    }
    if get(manifest, "empty").and_then(as_bool) != Some(items.is_empty()) {
        verified = false;
        reason = "recorded empty flag does not match the items";
    }
    if get(manifest, "hash_alg").and_then(as_str) != Some(HASH_ALG) {
        verified = false;
        reason = "unrecognised hash algorithm";
    }
    if let Some(recorded) = get(manifest, "counts_by_kind").and_then(as_obj) {
        if recorded.len() != counts.len()
            || counts.iter().any(|(kind, count)| {
                recorded
                    .iter()
                    .find(|(name, _)| name == kind)
                    .and_then(|(_, value)| as_num(value))
                    != Some(*count as u64)
            })
        {
            verified = false;
            reason = "recorded counts do not match the items";
        }
    }
    if verified {
        match get(manifest, "hash").and_then(as_str) {
            Some(recorded) if recorded.eq_ignore_ascii_case(&pack_digest(&items, &counts)) => {}
            _ => {
                verified = false;
                reason = "digest does not match the manifest contents";
            }
        }
    }

    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("action", s("verify")),
        field("verified", Value::Bool(verified)),
        field("total", num(items.len() as u64)),
        field("reason", s(reason)),
    ])
}

/// Build the `mn-evidence-pack/1` receipt for one call.
///
/// Accepted shapes:
///
/// * a bare array of evidence rows, or `{"items": [...]}` /
///   `{"evidence": [...]}` — build a pack;
/// * `{"action": "pack", "items": [...]}` — build a pack explicitly;
/// * `{"action": "verify", "pack": {...}}` — re-check a manifest; a tampered
///   manifest is reported as `verified: false`, not thrown.
///
/// A missing `items` array or a malformed row is an error, never an invented
/// empty pack.
pub fn run(args: &Value) -> Result<Value> {
    if get(args, "action").and_then(as_str) == Some("verify") {
        let manifest = get(args, "pack").unwrap_or(args);
        return Ok(verify_receipt(manifest));
    }
    if let Some(action) = get(args, "action").and_then(as_str)
        && action != "pack"
    {
        return Err(format!("unknown evidence-pack action '{action}'"));
    }

    let rows = match args {
        Value::Arr(rows) => rows.as_slice(),
        Value::Obj(_) => {
            let source = get(args, "items")
                .or_else(|| get(args, "evidence"))
                .ok_or_else(|| {
                    "expected an evidence array or an object with an 'items' array".to_owned()
                })?;
            as_arr(source)
                .ok_or_else(|| "'items' must be an array of evidence objects".to_owned())?
        }
        _ => {
            return Err("expected an evidence array or an object with an 'items' array".to_owned());
        }
    };
    Ok(pack(&items_from_rows(rows)?))
}

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// String and unsigned-number shorthands for receipt construction.
fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn num(value: u64) -> Value {
    Value::Num(value)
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

fn as_str(value: &Value) -> Option<&str> {
    match value {
        Value::Str(text) => Some(text),
        _ => None,
    }
}

fn as_num(value: &Value) -> Option<u64> {
    match value {
        Value::Num(number) => Some(*number),
        _ => None,
    }
}

fn as_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(flag) => Some(*flag),
        _ => None,
    }
}

fn as_arr(value: &Value) -> Option<&[Value]> {
    match value {
        Value::Arr(items) => Some(items),
        _ => None,
    }
}

fn as_obj(value: &Value) -> Option<&[(String, Value)]> {
    match value {
        Value::Obj(fields) => Some(fields),
        _ => None,
    }
}

/// A small JSON-shaped value so a receipt can be rendered without a JSON
/// crate. Maps to `serde_json::Value` at the crate edge.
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
    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(number) => {
            use std::fmt::Write as _;
            let _ = write!(out, "{number}");
        }
        Value::Str(text) => write_json_string(text, out),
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
            c if c < '\u{20}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}
