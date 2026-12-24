//! Wave-6 F91 — forget verification with no missed surface.
//!
//! After a subject is forgotten, a claim that it is gone is only as good as the
//! surfaces the claim checked. This module probes a caller-supplied list of
//! *named surfaces* and emits a receipt that names every one of them, whether
//! clean or still retaining the forgotten subject.
//!
//! # No silent omission
//!
//! The receipt carries exactly one row per input surface, in input order, with
//! that row's index and name. A surface that retains the forgotten subject is
//! named in `retained_in` as well as flagged on its own row; a clean surface is
//! still reported with an explicit `retains: false`. An omission is therefore
//! visible as a short `surfaces` array or a gap in the row indices, never hidden
//! inside a "verified" verdict.
//!
//! # Surface encoding
//!
//! Each surface string is `name:content`, split on its first `:`. The part
//! before the colon is the surface's stable name; the part after it is the text
//! that surface would still serve. A string with no colon is a named, empty
//! surface: it is reported as clean rather than dropped. Retention is a
//! case-sensitive substring match of the forgotten subject in that content; an
//! empty subject cannot be retained and matches nothing.
//!
//! std-only so it can be compiled and tested on its own; the crate wires it in
//! with `pub mod forget_proof;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-forget-verification/1";

/// A small JSON-shaped value so a receipt can be rendered without a JSON crate.
/// Maps to `serde_json::Value` at the crate edge.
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
    /// Read an object field by name, if this value is an object holding it.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow the string of a [`Value::Str`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Read the boolean of a [`Value::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Read the number of a [`Value::Num`].
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// Borrow the items of a [`Value::Arr`].
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// Probe every named surface for the forgotten subject.
///
/// Returns a receipt that reports all `surfaces`, in order, with one row each.
/// A surface whose content still contains `forgotten` is flagged `retains:
/// true` and its name is added to `retained_in`; the verdict is `residue_found`
/// in that case and `verified` only when no surface retains. `surfaces_probed`
/// and `surfaces_reported` are both the input length, and `omitted` is always
/// empty, so a missing surface cannot pass as a clean one.
pub fn probe(surfaces: &[String], forgotten: &str) -> Value {
    let mut rows = Vec::with_capacity(surfaces.len());
    let mut retained_in = Vec::new();

    for (index, surface) in surfaces.iter().enumerate() {
        let (name, content) = match surface.split_once(':') {
            Some((name, content)) => (name, content),
            None => (surface.as_str(), ""),
        };
        let matches = if forgotten.is_empty() {
            0
        } else {
            content.match_indices(forgotten).count()
        };
        let retains = matches > 0;
        if retains {
            retained_in.push(name.to_owned());
        }
        rows.push(Value::Obj(vec![
            field("index", Value::Num(index as u64)),
            field("name", Value::Str(name.to_owned())),
            field("retains", Value::Bool(retains)),
            field("matches", Value::Num(matches as u64)),
        ]));
    }

    let verified = retained_in.is_empty();
    let verdict = if verified {
        "verified"
    } else {
        "residue_found"
    };
    Value::Obj(vec![
        field("schema", Value::Str(SCHEMA.to_owned())),
        field("forgotten", Value::Str(forgotten.to_owned())),
        field("verdict", Value::Str(verdict.to_owned())),
        field("verified", Value::Bool(verified)),
        field("surfaces_probed", Value::Num(surfaces.len() as u64)),
        field("surfaces_reported", Value::Num(rows.len() as u64)),
        field("surfaces", Value::Arr(rows)),
        field(
            "retained_in",
            Value::Arr(retained_in.into_iter().map(Value::Str).collect()),
        ),
        field("omitted", Value::Arr(Vec::new())),
    ])
}

/// Input to [`run`]: the surfaces to probe and the forgotten subject.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    /// Named surfaces to probe, in receipt order. An empty list is a valid
    /// input and produces a receipt with zero rows.
    pub surfaces: Vec<String>,
    /// Subject the forget was about. Must be non-empty for a CLI report.
    pub forgotten: String,
}

/// Error returned when a report cannot be produced safely.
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

/// Build the forget-verification receipt for `args`.
///
/// Fails closed on an empty subject: a verification with nothing to look for
/// is an error, not a plausible "verified" report. Every other input is
/// reported by [`probe`] with all of its surfaces named.
pub fn run(args: &Args) -> Result<Value> {
    if args.forgotten.trim().is_empty() {
        return Err(Error::new(
            "forget verification needs a non-empty forgotten subject",
        ));
    }
    Ok(probe(&args.surfaces, &args.forgotten))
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
