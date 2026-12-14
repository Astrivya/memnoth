//! Wave-6 F16 — semantic diff as an offline, recomputable receipt kernel.
//!
//! This is a bounded, I/O-free model of the structural-diff decision: it is
//! handed two graph snapshots as JSON and never reads a repository, a database,
//! or the network. It exists so a third party can recompute the same receipt
//! offline from the same two snapshots and get byte-identical output.
//!
//! Identity is `path + container + name`. A declaration that repeats an
//! identity on one side is ambiguous at this tier and is skipped with a named
//! reason, so `added + removed + changed + skipped == total` holds by
//! construction. No behaviour claim is made: a `changed` row means the stored
//! declaration shape differs, nothing more.
//!
//! The fingerprint is a deterministic 64-bit FNV-1a over the canonical JSON
//! with the fingerprint field blanked. It is a recomputation check, not a
//! cryptographic signature; its limit is stated here rather than implied.

use std::fmt::Write as _;

/// Schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-semantic-diff/1";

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

/// One declaration in a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Symbol {
    identity: String,
    shape: String,
}

/// A parsed snapshot side.
struct Snapshot {
    symbols: Vec<Symbol>,
    precision: String,
}

fn parse_snapshot(value: &Value, what: &str) -> Result<Snapshot> {
    let raw = value
        .get("symbols")
        .and_then(Value::as_arr)
        .ok_or_else(|| Error::new(format!("{what} must carry a \"symbols\" array")))?;
    let mut symbols = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        let label = format!("{what}.symbols[{index}]");
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new(format!("{label} must carry a non-empty \"name\"")))?;
        let path = item
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new(format!("{label} must carry a non-empty \"path\"")))?;
        if name.is_empty() || path.is_empty() {
            return Err(Error::new(format!(
                "{label} name and path must be non-empty"
            )));
        }
        let container = item.get("container").and_then(Value::as_str).unwrap_or("");
        let kind = item.get("kind").and_then(Value::as_str).unwrap_or("");
        let exported = matches!(item.get("exported"), Some(Value::Bool(true)));
        let line = match item.get("line") {
            Some(Value::Num(n)) => *n,
            _ => 0,
        };
        let end_line = match item.get("end_line") {
            Some(Value::Num(n)) => *n,
            _ => 0,
        };
        let identity = if container.is_empty() {
            format!("{path}::{name}")
        } else {
            format!("{path}::{container}::{name}")
        };
        let shape = format!("{kind}|{exported}|{line}|{end_line}");
        symbols.push(Symbol { identity, shape });
    }
    let precision = value
        .get("precision")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_owned();
    Ok(Snapshot { symbols, precision })
}

/// The weaker of two precision labels, ordered exact > lexical > unknown.
fn weaker(a: &str, b: &str) -> &'static str {
    let rank = |s: &str| match s {
        "exact" => 2,
        "lexical" => 1,
        _ => 0,
    };
    if rank(a) <= rank(b) {
        match rank(a) {
            2 => "exact",
            1 => "lexical",
            _ => "unknown",
        }
    } else {
        match rank(b) {
            2 => "exact",
            1 => "lexical",
            _ => "unknown",
        }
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

/// Recompute a structural-diff receipt from two snapshots.
///
/// Same inputs, in any field order, produce the same receipt bytes. An
/// identity repeated on a side is skipped by name rather than guessed.
pub fn run(input: &Value) -> Result<Value> {
    let base = input
        .get("base")
        .ok_or_else(|| Error::new("input must carry a \"base\" snapshot"))?;
    let head = input
        .get("head")
        .ok_or_else(|| Error::new("input must carry a \"head\" snapshot"))?;
    let base = parse_snapshot(base, "base")?;
    let head = parse_snapshot(head, "head")?;

    use std::collections::BTreeMap;

    fn index(snapshot: &Snapshot) -> (BTreeMap<String, String>, Vec<String>) {
        let mut map: BTreeMap<String, String> = BTreeMap::new();
        let mut ambiguous = Vec::new();
        for symbol in &snapshot.symbols {
            if map.contains_key(&symbol.identity) && !ambiguous.contains(&symbol.identity) {
                ambiguous.push(symbol.identity.clone());
            }
            map.insert(symbol.identity.clone(), symbol.shape.clone());
        }
        (map, ambiguous)
    }

    let (mut base_map, base_ambiguous) = index(&base);
    let (mut head_map, head_ambiguous) = index(&head);

    // An identity repeated on either side is ambiguous at this tier on both
    // sides. Drop it from both maps so it is never reported as a made-up
    // add/remove/change; it is skipped once, by name.
    let mut ambiguous: Vec<String> = Vec::new();
    for identity in base_ambiguous.iter().chain(head_ambiguous.iter()) {
        if !ambiguous.contains(identity) {
            ambiguous.push(identity.clone());
        }
    }
    for identity in &ambiguous {
        base_map.remove(identity);
        head_map.remove(identity);
    }

    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut changed = Vec::new();
    let mut unchanged = 0u64;
    for (identity, shape) in &head_map {
        match base_map.get(identity) {
            None => added.push(Value::Str(identity.clone())),
            Some(old) if old != shape => changed.push(Value::Obj(vec![(
                "identity".to_owned(),
                Value::Str(identity.clone()),
            )])),
            Some(_) => unchanged += 1,
        }
    }
    for identity in base_map.keys() {
        if !head_map.contains_key(identity) {
            removed.push(Value::Str(identity.clone()));
        }
    }

    let mut skipped = Vec::new();
    for identity in &ambiguous {
        skipped.push(Value::Obj(vec![
            ("identity".to_owned(), Value::Str(identity.clone())),
            (
                "reason".to_owned(),
                Value::Str("ambiguous_identity".to_owned()),
            ),
        ]));
    }

    use std::collections::BTreeSet;
    let union: BTreeSet<String> = base_map.keys().chain(head_map.keys()).cloned().collect();
    let total = union.len() + skipped.len();
    let counts = Value::Obj(vec![
        ("total".to_owned(), Value::Num(total as u64)),
        ("added".to_owned(), Value::Num(added.len() as u64)),
        ("removed".to_owned(), Value::Num(removed.len() as u64)),
        ("changed".to_owned(), Value::Num(changed.len() as u64)),
        ("unchanged".to_owned(), Value::Num(unchanged)),
        ("skipped".to_owned(), Value::Num(skipped.len() as u64)),
    ]);
    let counted = added.len() + removed.len() + changed.len() + unchanged as usize + skipped.len();
    let status = if base_map.is_empty() && head_map.is_empty() && skipped.is_empty() {
        "empty"
    } else {
        "diff"
    };

    let mut body = Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("status".to_owned(), Value::Str(status.to_owned())),
        (
            "precision".to_owned(),
            Value::Str(weaker(&base.precision, &head.precision).to_owned()),
        ),
        ("added".to_owned(), Value::Arr(added)),
        ("removed".to_owned(), Value::Arr(removed)),
        ("changed".to_owned(), Value::Arr(changed)),
        ("skipped".to_owned(), Value::Arr(skipped)),
        ("counts".to_owned(), counts),
        (
            "invariant".to_owned(),
            Value::Obj(vec![(
                "counts_reconcile".to_owned(),
                Value::Bool(counted == total),
            )]),
        ),
        ("fingerprint".to_owned(), Value::Str(String::new())),
    ]);
    let digest = fingerprint(&body.to_json_string());
    if let Value::Obj(ref mut fields) = body {
        if let Some((_, Value::Str(ref mut slot))) =
            fields.iter_mut().find(|(k, _)| k == "fingerprint")
        {
            *slot = digest;
        }
    }
    Ok(body)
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
