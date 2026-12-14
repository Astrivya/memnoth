//! Wave-6 F59 — education/research licensing: course/lab pilots publish receipts.
//!
//! The licence is not assumed from enrolment or intent. It stays live only
//! on receipt evidence: at least [`MIN_PUBLISHED_PILOTS`] pilots, and every
//! pilot supplied has `published_receipt` set. [`verdict`] is the whole
//! gate over a slice of [`Pilot`]s; [`run`] is the CLI-shaped entry point
//! that reads the same pilots from a JSON-shaped [`Value`].
//!
//! * **The denominator is every pilot supplied.** `published_count` is the
//!   numerator and `total` is the denominator, also carried as
//!   `published_fraction`, so "3 of 4 published" can never be read as
//!   "3 published" with the fourth pilot silently dropped.
//! * **Every pilot must publish.** Three published pilots out of four is a
//!   kill, not a pass: the unpublished pilot is named in
//!   `unpublished_pilots` and in the `gap` text.
//! * **A kill names its gap.** Below the minimum the receipt says how many
//!   publishing pilots are still needed; with an unpublished pilot it names
//!   that pilot. `reason` is non-null exactly when the decision is kill.
//!
//! This module counts declared pilots only; it does not verify a receipt
//! against a course or lab record. It runs no model, process, network,
//! clock, or file access. It is std-only and defines its own JSON-shaped
//! [`Value`] and [`Result`] so it can be compiled on its own
//! (`rustc --test tests/education_licensing.rs`) and included by path from
//! the receipt tests without any crate wiring. The crate wires it in with
//! `pub mod education_licensing;` in `src/lib.rs`.

use std::collections::BTreeMap;
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-education-licensing/1";

/// Minimum number of pilots publishing a receipt for the licence to stay
/// live. Every supplied pilot must also publish; see [`verdict`].
pub const MIN_PUBLISHED_PILOTS: usize = 3;

/// One education/research pilot: a course or lab, and whether it published
/// a receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pilot {
    /// Stable name of the pilot; the name an unpublished pilot is recorded
    /// under.
    pub id: String,
    /// Pilot kind, recorded verbatim (for example `course` or `lab`).
    pub kind: String,
    /// Whether the pilot published a receipt. Only publishing pilots count
    /// toward the minimum, and a live verdict needs every pilot publishing.
    pub published_receipt: bool,
}

impl Pilot {
    /// A pilot named `id`, of `kind`, with its receipt-publication state.
    pub fn new(id: impl Into<String>, kind: impl Into<String>, published_receipt: bool) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
            published_receipt,
        }
    }
}

/// The two disjoint outcomes of a licensing verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// At least [`MIN_PUBLISHED_PILOTS`] pilots published and none is
    /// unpublished; the licence stays live.
    Live,
    /// The published count is below the minimum, or a pilot is unpublished;
    /// the licence is killed with its gap named.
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

    /// Whether the licence stays live.
    pub fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }

    /// Whether the licence is killed.
    pub fn is_kill(self) -> bool {
        matches!(self, Self::Kill)
    }
}

/// Why the education/research licence was killed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillReason {
    /// Fewer than [`MIN_PUBLISHED_PILOTS`] pilots published a receipt.
    InsufficientPublishedPilots,
    /// The minimum published count was met, but a supplied pilot did not
    /// publish a receipt.
    UnpublishedPilots,
}

impl KillReason {
    /// Stable snake-case name for the reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InsufficientPublishedPilots => "insufficient_published_pilots",
            Self::UnpublishedPilots => "unpublished_pilots",
        }
    }
}

/// A compact, self-contained JSON-shaped value.
///
/// Objects are `BTreeMap`s, so canonical serialisation is independent of
/// insertion order and the receipt hash is reproducible for the same pilots.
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

    /// Borrow as a boolean, when that is the variant.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(flag) => Some(*flag),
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

/// Why CLI-shaped arguments could not be read as pilots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LicensingError {
    /// A field was missing, the wrong type, or the wrong shape.
    Invalid(String),
}

impl fmt::Display for LicensingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(detail) => {
                write!(f, "invalid education licensing input: {detail}")
            }
        }
    }
}

impl std::error::Error for LicensingError {}

/// Result type used by this module, so the public entry reads
/// `run(args: &Value) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, LicensingError>;

/// The kill cause for a pilot set that does not pass, or `None` when live.
///
/// The published count is checked first, so a set that is both short of the
/// minimum and carrying an unpublished pilot names
/// `insufficient_published_pilots`; the unpublished pilot is still named in
/// `unpublished_pilots` and in the gap text.
fn kill_reason(published_count: usize, unpublished_count: usize) -> Option<KillReason> {
    if published_count < MIN_PUBLISHED_PILOTS {
        Some(KillReason::InsufficientPublishedPilots)
    } else if unpublished_count > 0 {
        Some(KillReason::UnpublishedPilots)
    } else {
        None
    }
}

/// Human-readable gap for a killed licence, or `None` when live. Names the
/// missing publishing pilots, and any unpublished pilot by id.
fn gap_text(published_count: usize, unpublished_ids: &[String]) -> Option<String> {
    match kill_reason(published_count, unpublished_ids.len()) {
        None => None,
        Some(KillReason::InsufficientPublishedPilots) => {
            let mut gap = format!(
                "insufficient published pilots: {published_count}/{MIN_PUBLISHED_PILOTS} \
                 published, needs {} more publishing pilot(s)",
                MIN_PUBLISHED_PILOTS - published_count
            );
            if !unpublished_ids.is_empty() {
                gap.push_str(&format!(
                    "; unpublished pilot(s): {}",
                    unpublished_ids.join(", ")
                ));
            }
            Some(gap)
        }
        Some(KillReason::UnpublishedPilots) => Some(format!(
            "unpublished pilot(s) not publishing a receipt: {}",
            unpublished_ids.join(", ")
        )),
    }
}

/// Judge education/research licensing from the declared pilots.
///
/// Live only when at least [`MIN_PUBLISHED_PILOTS`] pilots publish a receipt
/// **and** every supplied pilot publishes one. The denominator is every
/// pilot supplied: `published_fraction` carries
/// `published_count`/`total`, and each unpublished pilot's `id` is named in
/// `unpublished_pilots` (input order). Any other set is killed with its gap
/// named in `gap` and its reason code in `reason`/`reason_code`.
pub fn verdict(pilots: &[Pilot]) -> Value {
    let published_count = pilots
        .iter()
        .filter(|pilot| pilot.published_receipt)
        .count();
    let unpublished_ids: Vec<String> = pilots
        .iter()
        .filter(|pilot| !pilot.published_receipt)
        .map(|pilot| pilot.id.clone())
        .collect();
    let reason = kill_reason(published_count, unpublished_ids.len());
    let decision = if reason.is_none() {
        Decision::Live
    } else {
        Decision::Kill
    };
    let gap = gap_text(published_count, &unpublished_ids);

    let rows: Vec<Value> = pilots
        .iter()
        .map(|pilot| {
            obj(&[
                ("id", Value::Str(pilot.id.clone())),
                ("kind", Value::Str(pilot.kind.clone())),
                ("published_receipt", Value::Bool(pilot.published_receipt)),
                ("counted", Value::Bool(pilot.published_receipt)),
            ])
        })
        .collect();

    let reason_value = reason.map_or(Value::Null, |cause| Value::Str(cause.as_str().to_string()));
    let mut receipt = obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        (
            "note",
            Value::Str(
                "Verdict counts declared pilots only; every supplied pilot must \
                 publish a receipt."
                    .to_string(),
            ),
        ),
        ("decision", Value::Str(decision.as_str().to_string())),
        ("verdict", Value::Str(decision.as_str().to_string())),
        ("live", Value::Bool(decision.is_live())),
        ("threshold", Value::Num(MIN_PUBLISHED_PILOTS as u64)),
        ("total", Value::Num(pilots.len() as u64)),
        ("denominator", Value::Num(pilots.len() as u64)),
        ("published_count", Value::Num(published_count as u64)),
        ("numerator", Value::Num(published_count as u64)),
        (
            "published_fraction",
            obj(&[
                ("numerator", Value::Num(published_count as u64)),
                ("denominator", Value::Num(pilots.len() as u64)),
            ]),
        ),
        (
            "unpublished_count",
            Value::Num(unpublished_ids.len() as u64),
        ),
        (
            "unpublished_pilots",
            Value::Arr(
                unpublished_ids
                    .iter()
                    .cloned()
                    .map(Value::Str)
                    .collect::<Vec<Value>>(),
            ),
        ),
        ("reason", reason_value.clone()),
        ("reason_code", reason_value),
        ("gap", gap.map_or(Value::Null, Value::Str)),
        (
            "reconciles",
            Value::Bool(published_count + unpublished_ids.len() == pilots.len()),
        ),
        ("pilots", Value::Arr(rows)),
    ]);
    let digest = receipt_hash(&receipt.to_json());
    if let Value::Obj(map) = &mut receipt {
        map.insert("receipt_hash".to_string(), Value::Str(digest));
    }
    receipt
}

/// CLI-shaped entry point: read `pilots` from an object (or the array
/// directly) and return the [`verdict`] receipt.
///
/// Each pilot is an object `{id, kind, published_receipt}` or a
/// `[id, kind, published_receipt]` array. A missing or null `pilots` field
/// is an empty pilot set — killed as insufficient, never live. A blank or
/// repeated `id`, a blank `kind`, or a missing or wrongly typed field is an
/// error naming the pilot; publication is never assumed.
pub fn run(args: &Value) -> Result<Value> {
    let rows: Vec<&Value> = match args {
        Value::Arr(items) => items.iter().collect(),
        _ => match args.get("pilots") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Arr(items)) => items.iter().collect(),
            Some(_) => {
                return Err(LicensingError::Invalid(
                    "`pilots` must be an array".to_string(),
                ));
            }
        },
    };
    let mut pilots: Vec<Pilot> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let pilot = parse_pilot(row, index)?;
        if pilot.id.trim().is_empty() {
            return Err(LicensingError::Invalid(format!(
                "pilot {index} has an empty id; an unpublished pilot could not be named"
            )));
        }
        if pilot.kind.trim().is_empty() {
            return Err(LicensingError::Invalid(format!(
                "pilot '{}' has an empty kind",
                pilot.id
            )));
        }
        if pilots.iter().any(|seen| seen.id == pilot.id) {
            return Err(LicensingError::Invalid(format!(
                "duplicate pilot id '{}'; an unpublished pilot could not be named per pilot",
                pilot.id
            )));
        }
        pilots.push(pilot);
    }
    Ok(verdict(&pilots))
}

/// Parse one pilot row, naming the field that failed.
fn parse_pilot(row: &Value, index: usize) -> Result<Pilot> {
    let (id, kind, published_receipt) = match row {
        Value::Arr(triple) if triple.len() == 3 => (
            triple[0].as_str().ok_or_else(|| {
                LicensingError::Invalid(format!("pilot {index} has a non-string id"))
            })?,
            triple[1].as_str().ok_or_else(|| {
                LicensingError::Invalid(format!("pilot {index} has a non-string kind"))
            })?,
            triple[2].as_bool().ok_or_else(|| {
                LicensingError::Invalid(format!(
                    "pilot {index} has a non-boolean published_receipt"
                ))
            })?,
        ),
        Value::Obj(_) => (
            row.get("id").and_then(Value::as_str).ok_or_else(|| {
                LicensingError::Invalid(format!("pilot {index} is missing a string 'id'"))
            })?,
            row.get("kind").and_then(Value::as_str).ok_or_else(|| {
                LicensingError::Invalid(format!("pilot {index} is missing a string 'kind'"))
            })?,
            row.get("published_receipt")
                .and_then(Value::as_bool)
                .ok_or_else(|| {
                    LicensingError::Invalid(format!(
                        "pilot {index} is missing a boolean 'published_receipt'; \
                         publication is never assumed"
                    ))
                })?,
        ),
        _ => {
            return Err(LicensingError::Invalid(format!(
                "pilot {index} must be an [id, kind, published_receipt] array or an object"
            )));
        }
    };
    Ok(Pilot {
        id: id.to_string(),
        kind: kind.to_string(),
        published_receipt,
    })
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
