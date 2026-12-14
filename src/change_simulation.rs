//! Wave-6 F12 — change simulation over declaration snapshots, with witnesses.
//!
//! This is the small, pure core behind "what would this change do": it compares
//! a `before` and an `after` snapshot of declarations and reports the three
//! kinds of change — `added`, `removed` and `changed` — joined by declaration
//! identity, each carrying a witness (the exact text on both sides) so a
//! reader can see *why* the row was classified that way.
//!
//! Identity is the declared name extracted from each string. Line, kind and
//! the rest of the text are attributes, not identity: a signature edit keeps
//! the name, so it is a `changed` row, not a removal plus an addition. A name
//! declared more than once on either side is ambiguous — the strings carry
//! nothing to pair the declarations by — so it is reported in `skipped` with
//! a reason instead of being guessed at. The accounting invariant is
//! `offered + skipped == total`, on every receipt.
//!
//! The receipt is a pure function of the two snapshots: every list is sorted,
//! there is no clock and no I/O, and `content_hash` is the SHA-256 of the
//! canonical JSON with the hash field blanked. Same inputs, same bytes.
//!
//! This module is deliberately std-only. It defines its own [`Value`] and its
//! own SHA-256 so it can be compiled and tested with plain `rustc`, and so
//! adding it to the crate needs no new dependency and no manifest change.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Schema tag carried in every receipt this module emits.
pub const SCHEMA: &str = "mn-change-simulation/1";

/// A canonical, self-contained JSON-like value.
///
/// Objects are `BTreeMap`s, so serialisation is independent of insertion
/// order. That is what makes the canonical bytes — and therefore the content
/// hash — reproducible from any receipt value, not just the one `simulate`
/// happened to build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// JSON null; also the placeholder used while hashing a receipt.
    Null,
    /// Non-negative integer. Counts and hashes never need more.
    Num(u64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, keyed by field name.
    Obj(BTreeMap<String, Value>),
}

impl Value {
    /// Read an object field by name.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.get(key),
            _ => None,
        }
    }

    /// Borrow the string when this value is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow the number when this value is a number.
    pub fn as_num(&self) -> Option<u64> {
        match self {
            Value::Num(number) => Some(*number),
            _ => None,
        }
    }

    /// Borrow the items when this value is an array.
    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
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

/// Build an object from named fields, sorting the keys via `BTreeMap`.
fn obj<const N: usize>(items: [(&str, Value); N]) -> Value {
    Value::Obj(
        items
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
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
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Error returned by the JSON entry point. Kept dependency-free so the module
/// stays standalone; it still implements `std::error::Error` for callers that
/// want to lift it into `anyhow`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

fn err(message: impl Into<String>) -> Error {
    Error(message.into())
}

/// Result alias for this module's fallible entry points.
pub type Result<T> = std::result::Result<T, Error>;

/// Keywords and modifiers that cannot be the declared name.
fn is_modifier(word: &str) -> bool {
    matches!(
        word,
        "pub"
            | "private"
            | "public"
            | "internal"
            | "protected"
            | "export"
            | "default"
            | "async"
            | "await"
            | "unsafe"
            | "const"
            | "static"
            | "extern"
            | "mut"
            | "fn"
            | "def"
            | "func"
            | "function"
            | "class"
            | "struct"
            | "enum"
            | "trait"
            | "interface"
            | "impl"
            | "type"
            | "mod"
            | "module"
            | "namespace"
            | "package"
            | "let"
            | "var"
            | "method"
            | "virtual"
            | "override"
            | "abstract"
            | "final"
            | "sealed"
            | "open"
            | "declare"
            | "readonly"
    )
}

/// The leading identifier of one whitespace-delimited token. A declaration
/// like `fn alpha(i32)` yields the token `alpha(i32)`, whose leading
/// identifier is `alpha`.
fn leading_ident(token: &str) -> &str {
    let end = token
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .unwrap_or(token.len());
    &token[..end]
}

/// The identity a declaration string is matched by across snapshots: its
/// declared name. When no name can be extracted, the whole trimmed string is
/// the identity — an honest fallback, since a change to such a line then
/// surfaces as a removal plus an addition rather than a guessed match.
fn declared_name(text: &str) -> String {
    for token in text.split_whitespace() {
        let ident = leading_ident(token);
        if ident.is_empty() || is_modifier(ident) {
            continue;
        }
        return ident.to_string();
    }
    text.trim().to_string()
}

/// Group declaration strings by identity, preserving the canonical order of
/// each group. Blank lines carry no declaration and are ignored.
fn group(lines: &[String]) -> BTreeMap<String, Vec<&str>> {
    let mut groups: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for line in lines {
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        groups.entry(declared_name(text)).or_default().push(text);
    }
    groups
}

/// One classified change row: the identity, the kind and a witness holding
/// the exact text on both sides (one side is null for an addition or a
/// removal). The text is the evidence the classification rests on.
fn change_row(identity: &str, before: Option<&str>, after: Option<&str>, kind: &str) -> Value {
    let side = |text: Option<&str>| match text {
        Some(text) => Value::Str(text.to_string()),
        None => Value::Null,
    };
    obj([
        ("identity", Value::Str(identity.to_string())),
        ("kind", Value::Str(kind.to_string())),
        (
            "witness",
            obj([
                ("before", side(before)),
                ("after", side(after)),
                ("evidence", Value::Str(kind.to_string())),
            ]),
        ),
    ])
}

/// SHA-256 of the canonical JSON with `content_hash` blanked.
pub fn content_hash(receipt: &Value) -> String {
    let mut blanked = receipt.clone();
    if let Value::Obj(fields) = &mut blanked {
        fields.insert("content_hash".to_string(), Value::Null);
    }
    hex_encode(&sha256(blanked.to_json().as_bytes()))
}

/// Compare two declaration snapshots by identity.
///
/// Pure and infallible: no clocks, no I/O, no iteration-order dependence.
/// The returned receipt carries sorted `added`, `removed`, `changed` and
/// `skipped` lists, the counts with `offered + skipped == total`, and a
/// content hash over everything else.
pub fn simulate(before: &[String], after: &[String]) -> Value {
    let base = group(before);
    let head = group(after);
    let identities: BTreeSet<&String> = base.keys().chain(head.keys()).collect();

    let mut added: Vec<Value> = Vec::new();
    let mut removed: Vec<Value> = Vec::new();
    let mut changed: Vec<Value> = Vec::new();
    let mut unchanged = 0u64;
    let mut skipped: Vec<Value> = Vec::new();

    for identity in &identities {
        let before_rows: &[&str] = base.get(*identity).map_or(&[], Vec::as_slice);
        let after_rows: &[&str] = head.get(*identity).map_or(&[], Vec::as_slice);

        // More than one declaration carries this identity on a side and the
        // strings offer nothing to pair them by. Skipped, not guessed.
        if before_rows.len() > 1 || after_rows.len() > 1 {
            skipped.push(obj([
                ("identity", Value::Str((*identity).clone())),
                ("reason", Value::Str("ambiguous_identity".to_string())),
                ("before_count", Value::Num(before_rows.len() as u64)),
                ("after_count", Value::Num(after_rows.len() as u64)),
            ]));
            continue;
        }

        match (before_rows.first(), after_rows.first()) {
            (None, None) => {}
            (None, Some(after_text)) => {
                added.push(change_row(identity, None, Some(after_text), "added"));
            }
            (Some(before_text), None) => {
                removed.push(change_row(identity, Some(before_text), None, "removed"));
            }
            (Some(before_text), Some(after_text)) => {
                if before_text == after_text {
                    unchanged += 1;
                } else {
                    changed.push(change_row(
                        identity,
                        Some(before_text),
                        Some(after_text),
                        "changed",
                    ));
                }
            }
        }
    }

    let offered = (added.len() + removed.len() + changed.len()) as u64 + unchanged;
    let skipped_count = skipped.len() as u64;
    let counts = obj([
        ("before_lines", Value::Num(before.len() as u64)),
        ("after_lines", Value::Num(after.len() as u64)),
        ("added", Value::Num(added.len() as u64)),
        ("removed", Value::Num(removed.len() as u64)),
        ("changed", Value::Num(changed.len() as u64)),
        ("unchanged", Value::Num(unchanged)),
        ("skipped", Value::Num(skipped_count)),
        ("offered", Value::Num(offered)),
        ("total", Value::Num(offered + skipped_count)),
    ]);

    let mut receipt = obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("added", Value::Arr(added)),
        ("removed", Value::Arr(removed)),
        ("changed", Value::Arr(changed)),
        ("skipped", Value::Arr(skipped)),
        ("counts", counts),
        ("content_hash", Value::Null),
    ]);
    let hash = content_hash(&receipt);
    if let Value::Obj(fields) = &mut receipt {
        fields.insert("content_hash".to_string(), Value::Str(hash));
    }
    receipt
}

/// Verify a receipt: its stored content hash must match a recomputation over
/// its own content, and its counts must reconcile (`offered` is the sum of
/// the four classified buckets, `total` is `offered + skipped`).
pub fn verify(receipt: &Value) -> bool {
    let Some(stored) = receipt.get("content_hash").and_then(Value::as_str) else {
        return false;
    };
    if stored != content_hash(receipt) {
        return false;
    }
    let Some(Value::Obj(counts)) = receipt.get("counts") else {
        return false;
    };
    let num = |key: &str| counts.get(key).and_then(Value::as_num);
    let (Some(added), Some(removed), Some(changed), Some(unchanged)) = (
        num("added"),
        num("removed"),
        num("changed"),
        num("unchanged"),
    ) else {
        return false;
    };
    let (Some(skipped), Some(offered), Some(total)) =
        (num("skipped"), num("offered"), num("total"))
    else {
        return false;
    };
    added + removed + changed + unchanged == offered && offered + skipped == total
}

/// Read an array of strings from an object field. Wrong types are errors,
/// never silent empties: a malformed snapshot must not look like an empty one.
fn string_list(args: &Value, key: &str) -> Result<Vec<String>> {
    let items = args
        .get(key)
        .and_then(Value::as_arr)
        .ok_or_else(|| err(format!("missing '{key}' array")))?;
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| err(format!("'{key}' must contain only strings")))
        })
        .collect()
}

/// JSON entry point: read `before` and `after` string arrays and return their
/// simulation receipt. Wraps the pure [`simulate`] core, so the tool surface
/// and the library cannot disagree.
pub fn run(args: &Value) -> Result<Value> {
    let before = string_list(args, "before")?;
    let after = string_list(args, "after")?;
    Ok(simulate(&before, &after))
}

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

/// SHA-256 (FIPS 180-4), implemented here so the module needs no dependency.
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

    let mut padded = input.to_vec();
    let bit_len = (padded.len() as u64).wrapping_mul(8);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut schedule = [0u32; 64];
        for (index, word) in schedule[..16].iter_mut().enumerate() {
            let offset = index * 4;
            *word = u32::from_be_bytes([
                chunk[offset],
                chunk[offset + 1],
                chunk[offset + 2],
                chunk[offset + 3],
            ]);
        }
        for index in 16..64 {
            let x = schedule[index - 15];
            let y = schedule[index - 2];
            let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
            let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
            schedule[index] = schedule[index - 16]
                .wrapping_add(s0)
                .wrapping_add(schedule[index - 7])
                .wrapping_add(s1);
        }

        let (mut a, mut b, mut c, mut d) = (state[0], state[1], state[2], state[3]);
        let (mut e, mut f, mut g, mut h) = (state[4], state[5], state[6], state[7]);
        for index in 0..64 {
            let big_sigma1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(big_sigma1)
                .wrapping_add(choose)
                .wrapping_add(K[index])
                .wrapping_add(schedule[index]);
            let big_sigma0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = big_sigma0.wrapping_add(majority);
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
    for (index, word) in state.iter().enumerate() {
        digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}
