//! Wave-6 F34 — agent performance leagues: a bundle schema and admission gate.
//!
//! A league is worth running only when enough external entrants have
//! submitted and a report hash binds the bundle to the report it describes.
//! [`admit`] is the whole gate: a [`Bundle`] with at least
//! [`MIN_ENTRANTS`] entrants and a present report hash is `live`; anything
//! else is killed, and every kill carries a named [`KillReason`] so a
//! refused league is auditable rather than silent. Live and kill are
//! disjoint, and `reason` is non-null exactly when the decision is kill.
//!
//! The entrant count is taken as declared — this module counts bundles, it
//! does not verify the entrants or the digest behind the hash. Checking a
//! hash against report bytes is the arena's job; here a blank hash simply
//! means no report is bound to the bundle.
//!
//! This module runs no model, process, network, clock, or file access. It
//! is std-only and defines its own JSON-shaped [`Value`] and [`Result`] so
//! it can be compiled on its own (`rustc --test tests/performance_leagues.rs`)
//! and included by path from the receipt tests without any crate wiring.
//! The crate wires it in with `pub mod performance_leagues;` in `src/lib.rs`.

use std::collections::BTreeMap;
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-performance-leagues/1";

/// Minimum number of external entrants for a league to stay live.
pub const MIN_ENTRANTS: usize = 3;

/// One league submission bundle: how many external entrants submitted, and
/// the hash of the report describing them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    /// Number of external entrants in the league.
    pub entrants: usize,
    /// Hash of the league report; blank means no report is bound.
    pub report_hash: String,
}

/// The two disjoint outcomes of an admission check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Entrant count and hash both pass; the league may run.
    Live,
    /// Entrant count or hash failed; the league is killed.
    Kill,
}

impl Decision {
    /// Stable snake-case name for the decision.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Kill => "kill",
        }
    }

    /// Whether the league may run.
    pub fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }

    /// Whether the league is killed.
    pub fn is_kill(self) -> bool {
        matches!(self, Self::Kill)
    }

    /// Named reason for a kill, or `None` when the league is live.
    pub fn reason(self, b: &Bundle) -> Option<KillReason> {
        match self {
            Self::Live => None,
            Self::Kill => Some(kill_reason(b)),
        }
    }
}

/// Why a league bundle was killed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillReason {
    /// Fewer than [`MIN_ENTRANTS`] external entrants were declared.
    InsufficientEntrants,
    /// No report hash was declared.
    MissingReportHash,
}

impl KillReason {
    /// Stable snake-case name for the reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InsufficientEntrants => "insufficient_entrants",
            Self::MissingReportHash => "missing_report_hash",
        }
    }
}

/// The kill cause for a bundle that does not pass. Entrant count is checked
/// first, so a bundle failing both gates names `insufficient_entrants`.
fn kill_reason(b: &Bundle) -> KillReason {
    if b.entrants < MIN_ENTRANTS {
        KillReason::InsufficientEntrants
    } else {
        KillReason::MissingReportHash
    }
}

/// A compact, self-contained JSON-shaped value.
///
/// Objects are `BTreeMap`s, so canonical serialisation is independent of
/// insertion order and the receipt hash is reproducible for the same bundle.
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

    /// Borrow as an unsigned integer, when that is the variant.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(number) => Some(*number),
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

/// Why CLI-shaped arguments could not be read as a bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeagueError {
    /// A field was the wrong type or the arguments were not an object.
    Invalid(String),
}

impl fmt::Display for LeagueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(detail) => write!(f, "invalid league input: {detail}"),
        }
    }
}

impl std::error::Error for LeagueError {}

/// Result type used by this module, so the public entry reads
/// `run(args: &Value) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, LeagueError>;

/// Admit a league bundle and return the admission receipt.
///
/// A bundle is live only when it declares at least [`MIN_ENTRANTS`]
/// external entrants and a non-blank `report_hash`. Any other bundle is
/// killed with its reason named in the receipt: `insufficient_entrants`
/// when the count is below the minimum (checked first), otherwise
/// `missing_report_hash`. The declared count and hash are reported
/// verbatim (the hash trimmed of surrounding whitespace); nothing is
/// inferred or filled in.
pub fn admit(b: &Bundle) -> Value {
    let report_hash = b.report_hash.trim().to_string();
    let decision = if b.entrants >= MIN_ENTRANTS && !report_hash.is_empty() {
        Decision::Live
    } else {
        Decision::Kill
    };
    let mut receipt = obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        (
            "note",
            Value::Str(
                "Admission gate only; counts the declared bundle, runs no league.".to_string(),
            ),
        ),
        ("decision", Value::Str(decision.as_str().to_string())),
        ("admitted", Value::Bool(decision.is_live())),
        ("entrants", Value::Num(b.entrants as u64)),
        ("threshold", Value::Num(MIN_ENTRANTS as u64)),
        ("report_hash", Value::Str(report_hash)),
        (
            "reason",
            decision.reason(b).map_or(Value::Null, |reason| {
                Value::Str(reason.as_str().to_string())
            }),
        ),
    ]);
    let digest = receipt_hash(&receipt.to_json());
    if let Value::Obj(map) = &mut receipt {
        map.insert("receipt_hash".to_string(), Value::Str(digest));
    }
    receipt
}

/// CLI-shaped entry point: read `entrants` and `report_hash` from an object
/// and return the admission receipt for that bundle.
///
/// Absent fields are absent evidence, not errors: a missing `entrants`
/// counts as zero and a missing `report_hash` counts as blank, so [`admit`]
/// kills the bundle with the matching named reason. A field of the wrong
/// type is an error naming the field — a string count is never coerced to
/// a number.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err(LeagueError::Invalid(
            "arguments must be an object with `entrants` and `report_hash`".to_string(),
        ));
    }
    let entrants = match args.get("entrants") {
        None | Some(Value::Null) => 0,
        Some(value) => value.as_u64().ok_or_else(|| {
            LeagueError::Invalid("`entrants` must be an unsigned integer".to_string())
        })? as usize,
    };
    let report_hash = match args.get("report_hash") {
        None | Some(Value::Null) => String::new(),
        Some(value) => value
            .as_str()
            .ok_or_else(|| LeagueError::Invalid("`report_hash` must be a string".to_string()))?
            .to_string(),
    };
    Ok(admit(&Bundle {
        entrants,
        report_hash,
    }))
}

/// Build an object value from key/value pairs.
fn obj(entries: &[(&str, Value)]) -> Value {
    Value::Obj(
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect(),
    )
}

/// Deterministic 64-bit FNV-1a receipt hash, lowercase hex.
fn receipt_hash(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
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
