//! F51 — outcome-based pricing settlement core: the settlement gate.
//!
//! The gate answers one question: is there evidence that outcomes are being
//! settled voluntarily, at an attribution-dispute rate the caller is willing
//! to tolerate? [`verdict`] is live only when at least one row in the slice
//! is marked `settled` **and** the dispute rate across the whole slice is at
//! or below the caller's bar. Anything else is killed, and every kill carries
//! a named [`KillReason`] so a refused lane is auditable rather than silent.
//! Live and kill are disjoint, and `reason` is non-null exactly when the
//! decision is kill.
//!
//! The dispute rate is integer permille over an explicit denominator: the
//! number of rows submitted. A rate is reported only when that denominator
//! is non-zero; with no rows there is nothing to divide by, so
//! `dispute_rate_permille` is null rather than a flattering zero. Rows are
//! taken as declared — this module counts them, it does not verify that a
//! settlement actually occurred or that a dispute is well founded.
//!
//! This module records no amount and names no price. It is the gate in front
//! of any pricing conversation, not the conversation itself.
//!
//! This module runs no model, process, network, clock, or file access. It
//! is std-only and defines its own JSON-shaped [`Value`] and [`Result`] so
//! it can be compiled on its own (`rustc --test tests/outcome_settlements.rs`)
//! and included by path from the receipt tests without any crate wiring.
//! The crate wires it in with `pub mod outcome_settlements;` in `src/lib.rs`.

use std::collections::BTreeMap;
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-outcome-settlements/1";

/// One declared settlement row: whether it settled, and whether the
/// attribution of its outcome was disputed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settlement {
    /// Caller-supplied row identity, reported verbatim.
    pub id: String,
    /// Whether this row settled voluntarily.
    pub settled: bool,
    /// Whether this row's attribution was disputed by either side.
    pub disputed: bool,
}

/// The two disjoint outcomes of a settlement check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// At least one voluntary settlement occurred and the dispute rate is
    /// at or below the bar; the lane stays open.
    Live,
    /// No voluntary settlement occurred, or the dispute rate is above the
    /// bar; the lane is killed.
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

    /// Whether the lane stays open.
    pub fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }

    /// Whether the lane is killed.
    pub fn is_kill(self) -> bool {
        matches!(self, Self::Kill)
    }

    /// Named reason for a kill, or `None` when the lane is live.
    pub fn reason(self, settled: usize, rate: Option<u64>, bar: u64) -> Option<KillReason> {
        match self {
            Self::Live => None,
            Self::Kill => Some(kill_reason(settled, rate, bar)),
        }
    }
}

/// Why a settlement slice was killed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillReason {
    /// No row was marked settled, so there is no voluntary settlement to
    /// stand on — checked first, ahead of the dispute rate.
    NoVoluntarySettlement,
    /// At least one row settled, but the dispute rate is above the bar.
    DisputeRateAboveBar,
}

impl KillReason {
    /// Stable snake-case name for the reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoVoluntarySettlement => "no_voluntary_settlement",
            Self::DisputeRateAboveBar => "dispute_rate_above_bar",
        }
    }
}

/// The kill cause for a slice that does not pass. The voluntary-settlement
/// check comes first, so a slice with no settled rows names
/// `no_voluntary_settlement` even when its dispute rate is also too high.
fn kill_reason(settled: usize, rate: Option<u64>, bar: u64) -> KillReason {
    if settled == 0 {
        KillReason::NoVoluntarySettlement
    } else if rate.is_some_and(|value| value > bar) {
        KillReason::DisputeRateAboveBar
    } else {
        // Unreachable through `verdict`: a slice with a settled row always
        // has a non-zero denominator, hence a rate; and a rate at or below
        // the bar with a settled row is live, not killed. Named anyway so
        // the fallback never invents a cause.
        KillReason::NoVoluntarySettlement
    }
}

/// A compact, self-contained JSON-shaped value.
///
/// Objects are `BTreeMap`s, so canonical serialisation is independent of
/// insertion order and the receipt hash is reproducible for the same rows.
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

    /// Borrow as a boolean, when that is the variant.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(flag) => Some(*flag),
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

/// Why CLI-shaped arguments could not be read as settlement rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettlementError {
    /// A field was the wrong type or the arguments were not an object.
    Invalid(String),
}

impl fmt::Display for SettlementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(detail) => write!(f, "invalid settlement input: {detail}"),
        }
    }
}

impl std::error::Error for SettlementError {}

/// Result type used by this module, so the public entry reads
/// `run(args: &Value) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, SettlementError>;

/// Judge a slice of declared settlements and return the gate receipt.
///
/// The lane is live only when at least one row is marked `settled` and the
/// dispute rate — disputed rows out of all rows submitted, in permille with
/// integer division — is at or below `dispute_bar_permille`. With no rows
/// the denominator is zero, the rate is reported as null, and the verdict
/// is an honest kill named `no_voluntary_settlement`; an empty slice can
/// never read as a zero-dispute success.
pub fn verdict(ss: &[Settlement], dispute_bar_permille: u64) -> Value {
    let total = ss.len();
    let settled = ss.iter().filter(|row| row.settled).count();
    let disputed = ss.iter().filter(|row| row.disputed).count();
    let rate: Option<u64> = if total == 0 {
        None
    } else {
        // `disputed <= total`, so the permille value lies in `0..=1000`
        // and the cast from the wider intermediate cannot truncate.
        Some((u128::from(disputed as u64) * 1000 / u128::from(total as u64)) as u64)
    };
    let decision = if settled >= 1 && rate.is_some_and(|value| value <= dispute_bar_permille) {
        Decision::Live
    } else {
        Decision::Kill
    };
    let rows: Vec<Value> = ss
        .iter()
        .map(|row| {
            obj(&[
                ("id", Value::Str(row.id.clone())),
                ("settled", Value::Bool(row.settled)),
                ("disputed", Value::Bool(row.disputed)),
            ])
        })
        .collect();
    let mut receipt = obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        (
            "note",
            Value::Str(
                "Settlement gate only; counts declared rows, records no amount.".to_string(),
            ),
        ),
        ("decision", Value::Str(decision.as_str().to_string())),
        ("live", Value::Bool(decision.is_live())),
        ("total", Value::Num(total as u64)),
        ("settled", Value::Num(settled as u64)),
        ("disputed", Value::Num(disputed as u64)),
        ("denominator", Value::Num(total as u64)),
        (
            "dispute_rate_permille",
            rate.map_or(Value::Null, Value::Num),
        ),
        ("dispute_bar_permille", Value::Num(dispute_bar_permille)),
        (
            "reason",
            decision
                .reason(settled, rate, dispute_bar_permille)
                .map_or(Value::Null, |reason| {
                    Value::Str(reason.as_str().to_string())
                }),
        ),
        ("settlements", Value::Arr(rows)),
    ]);
    let digest = receipt_hash(&receipt.to_json());
    if let Value::Obj(map) = &mut receipt {
        map.insert("receipt_hash".to_string(), Value::Str(digest));
    }
    receipt
}

/// CLI-shaped entry point: read `settlements` and `dispute_bar_permille`
/// from an object and return the gate receipt for those rows.
///
/// Absent evidence is absent, not invented: a missing or null `settlements`
/// counts as no rows and a missing or null bar counts as zero, so
/// [`verdict`] kills the lane with the matching named reason instead of
/// admitting it on an assumed threshold. A field of the wrong type is an
/// error naming the field — a string count is never coerced to a number,
/// and a string flag is never coerced to a boolean.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err(SettlementError::Invalid(
            "arguments must be an object with `settlements` and `dispute_bar_permille`".to_string(),
        ));
    }
    let settlements = match args.get("settlements") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Arr(items)) => items.iter().map(parse_row).collect::<Result<Vec<_>>>()?,
        Some(_) => {
            return Err(SettlementError::Invalid(
                "`settlements` must be an array".to_string(),
            ));
        }
    };
    let bar = match args.get("dispute_bar_permille") {
        None | Some(Value::Null) => 0,
        Some(value) => value.as_u64().ok_or_else(|| {
            SettlementError::Invalid(
                "`dispute_bar_permille` must be an unsigned integer".to_string(),
            )
        })?,
    };
    Ok(verdict(&settlements, bar))
}

/// Decode one settlement row. Absent or null fields read as the empty id
/// or a false flag; a field of the wrong type is an error naming it.
fn parse_row(value: &Value) -> Result<Settlement> {
    if !matches!(value, Value::Obj(_)) {
        return Err(SettlementError::Invalid(
            "each settlement row must be an object".to_string(),
        ));
    }
    let id = match value.get("id") {
        None | Some(Value::Null) => String::new(),
        Some(field) => field
            .as_str()
            .ok_or_else(|| {
                SettlementError::Invalid("settlement `id` must be a string".to_string())
            })?
            .to_string(),
    };
    let settled = flag(value, "settled")?;
    let disputed = flag(value, "disputed")?;
    Ok(Settlement {
        id,
        settled,
        disputed,
    })
}

/// Read a boolean flag from a row; absent or null reads as false.
fn flag(row: &Value, key: &str) -> Result<bool> {
    match row.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(field) => field.as_bool().ok_or_else(|| {
            SettlementError::Invalid(format!("settlement `{key}` must be a boolean"))
        }),
    }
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
