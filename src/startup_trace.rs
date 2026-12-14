//! Wave-6 HA-54 — startup-performance trace core: env-gated trace segments checked
//! against per-segment budgets; an over-budget segment is named.
//!
//! The trace this checks is the env-gated startup trace the binary already
//! emits when `MEMNOTH_STARTUP_TRACE=1` (off by default, milestone names and
//! durations only). A caller measures the span between milestones and hands
//! the result in as [`Segment`]s; this module never reads the clock, the
//! environment or any file itself. [`trace_enabled_from`] is the pure form of
//! that same strict `=1` switch, for callers wiring new trace points.
//!
//! Budgets are fixture-named: the caller supplies `(name, budget_ms)` pairs
//! measured on a named fixture, and this module invents no numbers of its
//! own. A segment is checked against the budget carrying its name. Over
//! budget, the segment is named in `over_budget` (and in `reason`) with its
//! measured and budgeted milliseconds. A segment whose name has no budget is
//! not silently ignored: it is named in `unbudgeted`, and the receipt does
//! not pass — an unbudgeted segment was verified against nothing.
//!
//! With no segments there is no evidence: the receipt says
//! `status: "unverified"`, `verified: false`, `passed: false` — empty
//! evidence is never a pass. Otherwise `total_ms` sums every segment.
//!
//! Pure: the caller supplies segments and budgets. This module is
//! deliberately std-only and defines its own JSON-shaped [`Value`] and
//! [`Result`] so it can be compiled and tested on its own
//! (`rustc --test tests/startup_trace.rs`) and included by path from the
//! receipt tests without any crate wiring.

use std::collections::BTreeMap;
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-startup-trace/1";

/// Environment variable that gates the startup trace (`=1` enables it).
pub const TRACE_ENV: &str = "MEMNOTH_STARTUP_TRACE";

/// The trace switch, as a pure predicate: only the exact value `1` enables
/// it. `true`, `0`, empty and unset all leave the trace off.
pub fn trace_enabled_from(value: Option<&str>) -> bool {
    value == Some("1")
}

/// One measured startup span: a milestone-segment name and its duration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Segment name, matched against the budget of the same name.
    pub name: String,
    /// Measured duration of this segment, in milliseconds.
    pub ms: u64,
}

impl Segment {
    /// A segment measured at `ms` milliseconds.
    pub fn new(name: impl Into<String>, ms: u64) -> Self {
        Self {
            name: name.into(),
            ms,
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

/// Why CLI-shaped arguments could not be read as a trace check.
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

/// The budget named `name`, when the caller supplied one. The first entry
/// with a given name wins, so a doubled name stays a single budget.
fn budget_for<'a>(budgets: &'a [(String, u64)], name: &str) -> Option<&'a (String, u64)> {
    budgets.iter().find(|(budget_name, _)| budget_name == name)
}

/// Check trace `segments` against fixture-named per-segment `budgets` and
/// return the receipt.
///
/// `total_ms` is the sum of every segment (saturating, so a corrupt huge
/// span reports the cap instead of wrapping). Each segment is judged against
/// the budget of its own name: over is named in `over_budget`, no budget at
/// all is named in `unbudgeted`, and either one fails the receipt. `passed`
/// is true exactly when there is at least one segment and every segment is
/// within its named budget. With no segments the receipt is honest
/// emptiness: `verified: false`, `passed: false`, `status: "unverified"`,
/// `total_ms: 0` over a zero denominator.
pub fn check(segments: &[Segment], budgets: &[(String, u64)]) -> Value {
    let denominator = segments.len() as u64;
    let total_ms = segments
        .iter()
        .fold(0u64, |total, segment| total.saturating_add(segment.ms));

    let mut rows: Vec<Value> = Vec::with_capacity(segments.len());
    let mut over_budget: Vec<Value> = Vec::new();
    let mut unbudgeted: Vec<Value> = Vec::new();
    for segment in segments {
        let (budget_ms, status) = match budget_for(budgets, &segment.name) {
            Some((_, budget_ms)) if segment.ms > *budget_ms => {
                over_budget.push(Value::Str(segment.name.clone()));
                (Value::Num(*budget_ms), "over_budget")
            }
            Some((_, budget_ms)) => (Value::Num(*budget_ms), "within"),
            None => {
                unbudgeted.push(Value::Str(segment.name.clone()));
                (Value::Null, "unbudgeted")
            }
        };
        rows.push(obj(&[
            ("name", Value::Str(segment.name.clone())),
            ("ms", Value::Num(segment.ms)),
            ("budget_ms", budget_ms),
            ("status", Value::Str(status.to_string())),
        ]));
    }

    let budget_rows: Vec<Value> = budgets
        .iter()
        .map(|(name, budget_ms)| {
            obj(&[
                ("name", Value::Str(name.clone())),
                ("budget_ms", Value::Num(*budget_ms)),
            ])
        })
        .collect();

    if segments.is_empty() {
        return obj(&[
            ("schema", Value::Str(SCHEMA.to_string())),
            ("total_ms", Value::Num(0)),
            ("segment_count", Value::Num(0)),
            ("denominator", Value::Num(0)),
            ("segments", Value::Arr(rows)),
            ("budgets", Value::Arr(budget_rows)),
            ("over_budget", Value::Arr(over_budget)),
            ("unbudgeted", Value::Arr(unbudgeted)),
            ("passed", Value::Bool(false)),
            ("verified", Value::Bool(false)),
            ("status", Value::Str("unverified".to_string())),
            (
                "reason",
                Value::Str(
                    "no trace segments: unverified; empty evidence never passes \
                     (the trace is env-gated: MEMNOTH_STARTUP_TRACE=1)"
                        .to_string(),
                ),
            ),
        ]);
    }

    let passed = over_budget.is_empty() && unbudgeted.is_empty();
    let over_names: Vec<&str> = over_budget.iter().filter_map(Value::as_str).collect();
    let unbudgeted_names: Vec<&str> = unbudgeted.iter().filter_map(Value::as_str).collect();
    let reason = if passed {
        format!("all {denominator} segment(s) within their named budgets; total {total_ms}ms")
    } else {
        let mut clauses: Vec<String> = Vec::new();
        if !over_names.is_empty() {
            let details: Vec<String> = segments
                .iter()
                .filter(|segment| over_names.contains(&segment.name.as_str()))
                .map(|segment| {
                    let budget_ms = budget_for(budgets, &segment.name)
                        .map(|(_, budget_ms)| *budget_ms)
                        .unwrap_or(0);
                    format!(
                        "{} at {}ms over budget {budget_ms}ms",
                        segment.name, segment.ms
                    )
                })
                .collect();
            clauses.push(format!("over budget: {}", details.join("; ")));
        }
        if !unbudgeted_names.is_empty() {
            clauses.push(format!(
                "unbudgeted (no named budget): {}",
                unbudgeted_names.join(", ")
            ));
        }
        format!(
            "startup trace breach over {denominator} segment(s), total {total_ms}ms: {}",
            clauses.join("; ")
        )
    };

    obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("total_ms", Value::Num(total_ms)),
        ("segment_count", Value::Num(denominator)),
        ("denominator", Value::Num(denominator)),
        ("segments", Value::Arr(rows)),
        ("budgets", Value::Arr(budget_rows)),
        ("over_budget", Value::Arr(over_budget)),
        ("unbudgeted", Value::Arr(unbudgeted)),
        ("passed", Value::Bool(passed)),
        ("verified", Value::Bool(true)),
        (
            "status",
            Value::Str(if passed { "pass" } else { "breach" }.to_string()),
        ),
        ("reason", Value::Str(reason)),
    ])
}

/// CLI-shaped entry point: read `segments` and `budgets` from an object and
/// return the [`check`] receipt.
///
/// `segments` is an array of `{"name": ..., "ms": n}` objects. `budgets` is
/// an array of `{"name": ..., "budget_ms": n}` objects (or a name-to-ms
/// object); a missing or `null` field reads as none supplied — no segments
/// yields the honest unverified receipt, and no budgets leaves every segment
/// named unbudgeted. A budget is never invented. A malformed entry is an
/// error naming its index and field.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err(Error::new(
            "expected an object with 'segments' and 'budgets'",
        ));
    }
    let segments = parse_segments(args)?;
    let budgets = parse_budgets(args)?;
    Ok(check(&segments, &budgets))
}

fn parse_segments(args: &Value) -> Result<Vec<Segment>> {
    match args.get("segments") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_segment(item, index))
            .collect(),
        Some(_) => Err(Error::new("`segments` must be an array")),
    }
}

fn parse_segment(value: &Value, index: usize) -> Result<Segment> {
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            Error::new(format!(
                "segment {index} is missing a non-empty string 'name'"
            ))
        })?;
    let ms = value.get("ms").and_then(Value::as_u64).ok_or_else(|| {
        Error::new(format!(
            "segment {index} ({name}) is missing an unsigned integer 'ms'"
        ))
    })?;
    Ok(Segment::new(name, ms))
}

fn parse_budgets(args: &Value) -> Result<Vec<(String, u64)>> {
    match args.get("budgets") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_budget(item, index))
            .collect(),
        Some(Value::Obj(map)) => {
            // BTreeMap order: a name-to-ms object reads back sorted by name,
            // which is the canonical order the receipt echoes either way.
            let mut budgets: Vec<(String, u64)> = Vec::with_capacity(map.len());
            for (name, value) in map {
                let budget_ms = value.as_u64().ok_or_else(|| {
                    Error::new(format!(
                        "budget for '{name}' must be an unsigned integer 'budget_ms'"
                    ))
                })?;
                budgets.push((name.clone(), budget_ms));
            }
            Ok(budgets)
        }
        Some(_) => Err(Error::new(
            "`budgets` must be an array of named budgets or a name-to-ms object",
        )),
    }
}

fn parse_budget(value: &Value, index: usize) -> Result<(String, u64)> {
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            Error::new(format!(
                "budget {index} is missing a non-empty string 'name'"
            ))
        })?;
    // `budget_ms` is the spelled-out field; `ms` is accepted as its alias.
    let budget_ms = value
        .get("budget_ms")
        .or_else(|| value.get("ms"))
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            Error::new(format!(
                "budget {index} ({name}) is missing an unsigned integer 'budget_ms'"
            ))
        })?;
    Ok((name.to_string(), budget_ms))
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
