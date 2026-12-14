//! F52 — memory API pilot verdict: sustained volume over duration.
//!
//! The gate is deliberately narrow: the memory API is live only when at
//! least one harness pilot sustains at least [`MIN_CALLS_PER_WEEK`] calls
//! per week for at least [`MIN_WEEKS`] weeks. Both dimensions must hold
//! for the *same* pilot — a high-volume pilot that ran briefly, and a
//! long-running pilot at low volume, are each near misses, not evidence.
//!
//! [`verdict`] is the pure core over a slice of [`Pilot`]s; [`run`] is
//! the CLI-shaped entry point that reads pilots from a JSON-shaped
//! [`Value`] and returns the same receipt. A kill names its near-miss
//! pilot when one exists, so a killed lane is auditable rather than
//! silent; with no pilots at all the kill is honest and names none.
//!
//! This module runs no model, process, network, clock, or file access.
//! It is std-only and defines its own JSON-shaped [`Value`] and
//! [`Result`] so it can be compiled on its own
//! (`rustc --test tests/memory_api_pilots.rs`) and included by path
//! from the receipt tests without any crate wiring. The crate wires it
//! in with `pub mod memory_api_pilots;` in `src/lib.rs`.

use std::collections::BTreeMap;
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-memory-api-pilots/1";

/// Minimum sustained call volume: calls per week, inclusive.
pub const MIN_CALLS_PER_WEEK: u64 = 10_000;

/// Minimum pilot duration, in weeks, inclusive.
pub const MIN_WEEKS: u64 = 8;

/// Verdict string when at least one pilot qualifies.
pub const LIVE: &str = "Live";

/// Verdict string when no pilot qualifies.
pub const KILL: &str = "Kill";

/// One harness pilot of the memory API: its sustained weekly call
/// volume and how many weeks that volume was sustained for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pilot {
    /// Stable name of the pilot; the name a near miss is recorded under.
    pub id: String,
    /// Sustained calls per week.
    pub calls_per_week: u64,
    /// Weeks the pilot ran at that volume.
    pub weeks: u64,
}

impl Pilot {
    /// A pilot named `id`, at `calls_per_week` calls for `weeks` weeks.
    pub fn new(id: impl Into<String>, calls_per_week: u64, weeks: u64) -> Self {
        Self {
            id: id.into(),
            calls_per_week,
            weeks,
        }
    }

    /// Whether the pilot meets the volume threshold.
    pub fn meets_volume(&self) -> bool {
        self.calls_per_week >= MIN_CALLS_PER_WEEK
    }

    /// Whether the pilot meets the duration threshold.
    pub fn meets_duration(&self) -> bool {
        self.weeks >= MIN_WEEKS
    }

    /// Whether this pilot qualifies on its own: both thresholds, same
    /// pilot. Meeting one dimension never substitutes for the other.
    pub fn qualifies(&self) -> bool {
        self.meets_volume() && self.meets_duration()
    }
}

/// A compact, self-contained JSON-shaped value.
///
/// Objects are `BTreeMap`s, so canonical serialisation is independent
/// of insertion order and the receipt hash is reproducible for the same
/// pilot set. Only unsigned integers are carried: every measured
/// quantity here is a count.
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
pub enum PilotError {
    /// A field was missing, the wrong type, or the wrong shape.
    Invalid(String),
}

impl fmt::Display for PilotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(detail) => write!(f, "invalid memory API pilot input: {detail}"),
        }
    }
}

impl std::error::Error for PilotError {}

/// Result type used by this module, so the public entry reads
/// `run(args: &Value) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, PilotError>;

/// The near miss among non-qualifying pilots: the pilot whose weakest
/// dimension is closest to its threshold, i.e. the largest value of
/// `min(calls_per_week / MIN_CALLS_PER_WEEK, weeks / MIN_WEEKS)`. The
/// earliest pilot wins a tie, so the choice is deterministic.
fn near_miss<'a>(pilots: &'a [Pilot]) -> Option<&'a Pilot> {
    let mut best: Option<&Pilot> = None;
    let mut best_score = f64::NEG_INFINITY;
    for pilot in pilots.iter().filter(|pilot| !pilot.qualifies()) {
        let volume_ratio = pilot.calls_per_week as f64 / MIN_CALLS_PER_WEEK as f64;
        let duration_ratio = pilot.weeks as f64 / MIN_WEEKS as f64;
        let score = volume_ratio.min(duration_ratio);
        if score > best_score {
            best_score = score;
            best = Some(pilot);
        }
    }
    best
}

/// One pilot as a receipt row, with each threshold judged separately.
fn pilot_row(pilot: &Pilot) -> Value {
    obj(&[
        ("id", Value::Str(pilot.id.clone())),
        ("calls_per_week", Value::Num(pilot.calls_per_week)),
        ("weeks", Value::Num(pilot.weeks)),
        ("meets_volume", Value::Bool(pilot.meets_volume())),
        ("meets_duration", Value::Bool(pilot.meets_duration())),
        ("qualifying", Value::Bool(pilot.qualifies())),
    ])
}

/// Why a non-qualifying pilot missed, naming the dimension(s) it failed.
fn shortfall(pilot: &Pilot) -> String {
    match (pilot.meets_volume(), pilot.meets_duration()) {
        (true, false) => format!(
            "near-miss pilot '{}' sustains {} calls per week but runs only {} weeks (< {MIN_WEEKS} weeks)",
            pilot.id, pilot.calls_per_week, pilot.weeks
        ),
        (false, true) => format!(
            "near-miss pilot '{}' runs {} weeks but sustains only {} calls per week (< {MIN_CALLS_PER_WEEK} per week)",
            pilot.id, pilot.weeks, pilot.calls_per_week
        ),
        _ => format!(
            "near-miss pilot '{}' sustains {} calls per week for {} weeks, below both thresholds",
            pilot.id, pilot.calls_per_week, pilot.weeks
        ),
    }
}

/// Gate gap for a kill: which threshold the near miss failed, or that
/// there was no pilot to judge at all.
fn gap_for(miss: Option<&Pilot>) -> &'static str {
    match miss {
        None => "no_pilots",
        Some(pilot) if pilot.meets_volume() => "insufficient_duration",
        Some(pilot) if pilot.meets_duration() => "insufficient_volume",
        Some(_) => "insufficient_volume_and_duration",
    }
}

/// Build the verdict receipt for a pilot slice.
///
/// Live only when at least one pilot meets *both* thresholds: at least
/// [`MIN_CALLS_PER_WEEK`] calls per week for at least [`MIN_WEEKS`]
/// weeks, on the same pilot. Otherwise kill: `near_miss_id` and
/// `near_miss` name the closest non-qualifying pilot, or are `null`
/// when there is no pilot at all. `verdict` carries the capitalised
/// outcome (`Live`/`Kill`) and `decision` the same word lowercased.
pub fn verdict(pilots: &[Pilot]) -> Value {
    let qualifying: Vec<&Pilot> = pilots.iter().filter(|pilot| pilot.qualifies()).collect();
    let live = !qualifying.is_empty();
    let miss = if live { None } else { near_miss(pilots) };

    let (word, reason) = if live {
        let first = qualifying[0];
        (
            LIVE,
            format!(
                "qualifying pilot '{}' sustains {} calls per week for {} weeks, meeting both thresholds",
                first.id, first.calls_per_week, first.weeks
            ),
        )
    } else if let Some(pilot) = miss {
        (KILL, shortfall(pilot))
    } else {
        (
            KILL,
            format!(
                "no pilots; at least one pilot sustaining >= {MIN_CALLS_PER_WEEK} calls per week for >= {MIN_WEEKS} weeks is required"
            ),
        )
    };

    let qualifying_ids: Vec<Value> = qualifying
        .iter()
        .map(|pilot| Value::Str(pilot.id.clone()))
        .collect();
    let rows: Vec<Value> = pilots.iter().map(pilot_row).collect();

    let mut receipt = obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("verdict", Value::Str(word.to_string())),
        ("decision", Value::Str(word.to_ascii_lowercase())),
        ("live", Value::Bool(live)),
        ("reason", Value::Str(reason)),
        (
            "gap",
            if live {
                Value::Null
            } else {
                Value::Str(gap_for(miss).to_string())
            },
        ),
        ("min_calls_per_week", Value::Num(MIN_CALLS_PER_WEEK)),
        ("min_weeks", Value::Num(MIN_WEEKS)),
        ("pilots", Value::Num(pilots.len() as u64)),
        ("pilot_count", Value::Num(pilots.len() as u64)),
        ("qualifying_count", Value::Num(qualifying.len() as u64)),
        ("qualifying_pilot_ids", Value::Arr(qualifying_ids)),
        (
            "qualifying_pilot",
            qualifying
                .first()
                .map(|pilot| pilot_row(pilot))
                .unwrap_or(Value::Null),
        ),
        (
            "near_miss_id",
            miss.map(|pilot| Value::Str(pilot.id.clone()))
                .unwrap_or(Value::Null),
        ),
        ("near_miss", miss.map(pilot_row).unwrap_or(Value::Null)),
        ("pilot_detail", Value::Arr(rows)),
    ]);
    let digest = receipt_hash(&receipt.to_json());
    if let Value::Obj(map) = &mut receipt {
        map.insert("receipt_hash".to_string(), Value::Str(digest));
    }
    receipt
}

/// CLI-shaped entry point: read pilots from an object (or the array
/// directly) and return the [`verdict`] receipt.
///
/// Each pilot is an object `{id, calls_per_week, weeks}` or an
/// `[id, calls_per_week, weeks]` array. A missing or null `pilots`
/// field is zero pilots — an honest kill, never an assumed live. A
/// blank or repeated `id` is an error naming the pilot, because a
/// near miss recorded under an empty or shared name cannot be
/// audited. Missing or wrongly typed fields are errors; no volume
/// or duration is defaulted.
pub fn run(args: &Value) -> Result<Value> {
    let rows: Vec<&Value> = match args {
        Value::Arr(items) => items.iter().collect(),
        _ => match args.get("pilots") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Arr(items)) => items.iter().collect(),
            Some(_) => {
                return Err(PilotError::Invalid("`pilots` must be an array".to_string()));
            }
        },
    };
    let mut pilots: Vec<Pilot> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let pilot = parse_pilot(row, index)?;
        if pilot.id.trim().is_empty() {
            return Err(PilotError::Invalid(format!(
                "pilot {index} has an empty id; its near miss could not be named"
            )));
        }
        if pilots.iter().any(|seen| seen.id == pilot.id) {
            return Err(PilotError::Invalid(format!(
                "duplicate pilot id '{}'; its near miss could not be named per pilot",
                pilot.id
            )));
        }
        pilots.push(pilot);
    }
    Ok(verdict(&pilots))
}

/// Parse one pilot row, naming the field that failed.
fn parse_pilot(row: &Value, index: usize) -> Result<Pilot> {
    let (id, calls_per_week, weeks) = match row {
        Value::Arr(triple) if triple.len() == 3 => (
            triple[0].as_str().ok_or_else(|| {
                PilotError::Invalid(format!("pilot {index} has a non-string id"))
            })?,
            triple[1].as_u64().ok_or_else(|| {
                PilotError::Invalid(format!(
                    "pilot {index} has a non-integer calls_per_week"
                ))
            })?,
            triple[2].as_u64().ok_or_else(|| {
                PilotError::Invalid(format!("pilot {index} has a non-integer weeks"))
            })?,
        ),
        Value::Obj(_) => (
            row.get("id").and_then(Value::as_str).ok_or_else(|| {
                PilotError::Invalid(format!("pilot {index} is missing a string 'id'"))
            })?,
            row.get("calls_per_week").and_then(Value::as_u64).ok_or_else(|| {
                PilotError::Invalid(format!(
                    "pilot {index} is missing an integer 'calls_per_week'; volume is never assumed"
                ))
            })?,
            row.get("weeks").and_then(Value::as_u64).ok_or_else(|| {
                PilotError::Invalid(format!(
                    "pilot {index} is missing an integer 'weeks'; duration is never assumed"
                ))
            })?,
        ),
        _ => {
            return Err(PilotError::Invalid(format!(
                "pilot {index} must be an [id, calls_per_week, weeks] array or an object"
            )));
        }
    };
    Ok(Pilot {
        id: id.to_string(),
        calls_per_week,
        weeks,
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
            c => out.push(c),
        }
    }
    out.push('"');
}
