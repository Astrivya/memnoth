//! Wave-6 F83 — codebase digital twin: the bounded missed-event gate.
//!
//! The item's proof gate is "missed-event detection". This module is the
//! I/O-free core of that gate. Change events are only hints; a hash snapshot
//! is the proof. The caller supplies the watcher's observed path hashes and a
//! swept snapshot; this module finds the paths the watcher missed, decides
//! whether the twin may claim `verified`, and downgrades the stamp with the
//! exact affected paths named — never a silent stale answer.
//!
//! The contract enforced here:
//!
//! - a path whose swept hash differs from the observed hash, that appears in
//!   only one side, is a missed event and appears in `missed_paths`;
//! - a truncated sweep or an unproven root match also blocks `verified`;
//! - `offered + skipped == diverged + ...` reconciles as
//!   `offered = skipped + diverged` over the compared paths;
//! - a non-empty missed set can never be rendered as current.
//!
//! [`run`] reads `{"pinned_root": string, "root_match": bool, "observed":
//! {path: hash}, "swept": {path: hash}, "truncated": bool (optional)}` and
//! returns one named receipt, or an error and no receipt on malformed input.
//!
//! Pure over its arguments: no filesystem, watcher, clock, network or hashing.
//! Self-contained (standard library only) so a test can include it by path
//! before any `lib.rs` wiring is applied.

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-twin-reconcile-gate/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// One path hash from a source, sorted by path for deterministic receipts.
fn hash_map(value: Option<&Value>, what: &str) -> Result<Vec<(String, String)>> {
    let fields = match value {
        Some(Value::Obj(fields)) => fields,
        Some(_) => return Err(format!("{what} must be an object of path to hash")),
        None => return Err(format!("missing '{what}' object")),
    };
    let mut rows = Vec::with_capacity(fields.len());
    for (path, hash) in fields {
        if path.trim().is_empty() {
            return Err(format!("{what} contains a blank path"));
        }
        let hash = nonblank_str(Some(hash), &format!("{what}['{path}']"))?;
        rows.push((path.clone(), hash.to_owned()));
    }
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    rows.dedup_by(|left, right| left.0 == right.0);
    Ok(rows)
}

/// Walk two sorted path/hash lists in order. Returns the diverging paths,
/// the count of paths present on both sides with an equal hash, and the count
/// of paths present on both sides (whatever their hashes).
fn compare(observed: &[(String, String)], swept: &[(String, String)]) -> (Vec<String>, u64, u64) {
    let mut missed = Vec::new();
    let (mut equal, mut common) = (0_u64, 0_u64);
    let (mut i, mut j) = (0_usize, 0_usize);
    while i < observed.len() || j < swept.len() {
        match (observed.get(i), swept.get(j)) {
            (Some((a_path, a_hash)), Some((b_path, b_hash))) => match a_path.cmp(b_path) {
                std::cmp::Ordering::Equal => {
                    common += 1;
                    if a_hash == b_hash {
                        equal += 1;
                    } else {
                        missed.push(a_path.clone());
                    }
                    i += 1;
                    j += 1;
                }
                std::cmp::Ordering::Less => {
                    missed.push(a_path.clone());
                    i += 1;
                }
                std::cmp::Ordering::Greater => {
                    missed.push(b_path.clone());
                    j += 1;
                }
            },
            (Some((path, _)), None) => {
                missed.push(path.clone());
                i += 1;
            }
            (None, Some((path, _))) => {
                missed.push(path.clone());
                j += 1;
            }
            (None, None) => break,
        }
    }
    (missed, equal, common)
}

/// Compare observed hints with a swept snapshot and return the stamp receipt.
///
/// Accepted shape: `{"pinned_root": string, "root_match": bool, "observed":
/// {path: hash}, "swept": {path: hash}, "truncated": bool (optional)}`.
///
/// `root_match` is the caller's root-hash comparison result; the module does
/// not compute hashes. `verified` is true only when the root matched, the
/// sweep was not truncated and no path diverged. Otherwise the reason names
/// the first blocking condition in the order root, truncation, missed events.
///
/// # Errors
///
/// Returns an error and emits no receipt when `pinned_root` or `root_match`
/// is missing or malformed, when `observed` or `swept` is not an object, or
/// when a path or hash is blank. Each error names the offending field.
pub fn run(args: &Value) -> Result<Value> {
    let pinned_root = nonblank_str(get(args, "pinned_root"), "pinned_root")?;
    let root_match = match get(args, "root_match") {
        Some(Value::Bool(flag)) => *flag,
        _ => return Err("root_match must be a boolean".to_owned()),
    };
    let truncated = match get(args, "truncated") {
        None => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err("truncated must be a boolean".to_owned()),
    };
    let observed = hash_map(get(args, "observed"), "observed")?;
    let swept = hash_map(get(args, "swept"), "swept")?;

    let (missed, equal, common) = compare(&observed, &swept);
    let offered = (observed.len() + swept.len() - common as usize) as u64;
    let diverged = missed.len() as u64;
    let skipped = equal;
    let reconciled = offered == skipped + diverged;

    let reason = if !root_match {
        "root-unproven"
    } else if truncated {
        "sweep-truncated"
    } else if !missed.is_empty() {
        "watcher-missed-events"
    } else {
        "current"
    };
    let verified = root_match && !truncated && missed.is_empty();

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("empty", b(observed.is_empty() && swept.is_empty())),
        field("pinned_root", s(pinned_root)),
        field("root_match", b(root_match)),
        field("truncated", b(truncated)),
        field("offered", n(offered)),
        field("skipped", n(skipped)),
        field("diverged", n(diverged)),
        field("reconciled", b(reconciled)),
        field("verified", b(verified)),
        field("is_current", b(verified)),
        field("reason", s(reason)),
        field(
            "missed_paths",
            Value::Arr(missed.iter().map(|path| s(path)).collect()),
        ),
    ]))
}

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn n(value: u64) -> Value {
    Value::Num(value)
}

fn b(value: bool) -> Value {
    Value::Bool(value)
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

fn nonblank_str<'a>(value: Option<&'a Value>, what: &str) -> Result<&'a str> {
    match value {
        Some(Value::Str(text)) if !text.trim().is_empty() => Ok(text),
        _ => Err(format!("{what} must be a non-empty string")),
    }
}

/// A small JSON-shaped value so a receipt can be rendered without a JSON
/// crate. Maps to `serde_json::Value` at the crate edge.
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
