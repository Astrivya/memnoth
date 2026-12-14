//! Wave-6 HA-56 — PTY budget-token core: typed stable waits under one cumulative
//! budget, or a named timeout.
//!
//! A wait is typed, never an any-needle-once poll: each [`Wait`] names one
//! needle and how long after its wait started that needle appeared
//! (`appeared_after_ms`). [`await_stable`] consumes those waits in order
//! against a single cumulative budget token — `budget_ms` for the whole
//! sequence, not a fresh allowance per needle — so the worst case is
//! bounded by the token no matter how many waits a test declares.
//!
//! The receipt passes only when every needle appeared within that
//! cumulative budget: the cumulative elapsed time (the sum of the
//! `appeared_after_ms` values, accumulated in order) is at most
//! `budget_ms`. When the cumulative total first exceeds the budget, the
//! receipt is a `timeout` naming the needle that crossed it, its index,
//! and the elapsed time against the budget — never a bare failure.
//!
//! Silence is not evidence. With no waits at all there is nothing that
//! appeared, so the receipt is `status: "unverified"`, `verified: false`,
//! `passed: false`: an empty wait list never passes. An empty needle is
//! likewise unverified, because an empty string would be trivially
//! "present" on any screen, including a blank one.
//!
//! Pure: no files, no clock, no process. The caller (a PTY harness) supplies
//! the observed waits. This module is deliberately std-only and defines its
//! own JSON-shaped [`Value`] and [`Result`] so it can be compiled and tested
//! on its own (`rustc --test tests/pty_budget.rs`) and included by path
//! from the receipt tests without any crate wiring.

use std::collections::BTreeMap;
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-pty-budget/1";

/// One typed stable wait: `needle` appeared `appeared_after_ms` after this
/// wait started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wait {
    /// The text this wait required on screen.
    pub needle: String,
    /// Milliseconds from this wait's start until `needle` appeared.
    pub appeared_after_ms: u64,
}

impl Wait {
    /// A wait for `needle`, observed to appear after `appeared_after_ms`.
    pub fn new(needle: impl Into<String>, appeared_after_ms: u64) -> Self {
        Self {
            needle: needle.into(),
            appeared_after_ms,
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

/// Why CLI-shaped arguments could not be read as a stable-wait check.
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

/// Await every typed wait against the one cumulative `budget_ms` token and
/// return the receipt.
///
/// Waits are consumed in order and their `appeared_after_ms` values are
/// summed (saturating at `u64::MAX`) into a cumulative elapsed time. The
/// receipt passes (`status: "pass"`, `passed: true`, `verified: true`)
/// exactly when the list is non-empty and that cumulative elapsed time is
/// at most `budget_ms`.
///
/// On timeout (`status: "timeout"`, `passed: false`, `timeout: true`,
/// `verified: true`) the receipt names the first needle whose cumulative
/// arrival crossed the budget: `timeout_needle`/`timeout_index`, the
/// cumulative `elapsed_ms` up to and including that needle, the `total_ms`
/// over all waits, and both numbers against `budget_ms` in `reason`.
/// `found` then lists only the needles that appeared within budget.
///
/// With no waits the receipt is `status: "unverified"`, `verified: false`,
/// `passed: false` — silence is never a pass. An empty needle is likewise
/// unverified and is named by index in `reason`.
pub fn await_stable(waits: &[Wait], budget_ms: u64) -> Value {
    let wait_count = waits.len() as u64;
    let needles: Vec<Value> = waits
        .iter()
        .map(|wait| Value::Str(wait.needle.clone()))
        .collect();
    let waits_json: Vec<Value> = waits
        .iter()
        .map(|wait| {
            obj(&[
                ("needle", Value::Str(wait.needle.clone())),
                ("appeared_after_ms", Value::Num(wait.appeared_after_ms)),
            ])
        })
        .collect();
    let total_ms = waits
        .iter()
        .fold(0u64, |acc, wait| acc.saturating_add(wait.appeared_after_ms));
    let max_ms = waits.iter().map(|wait| wait.appeared_after_ms).max();

    if waits.is_empty() {
        return receipt(Receipt {
            budget_ms,
            wait_count,
            waits: waits_json,
            needles,
            found: Vec::new(),
            elapsed_ms: 0,
            total_ms: 0,
            max_ms: Value::Null,
            timeout: Value::Null,
            timeout_index: Value::Null,
            passed: false,
            verified: false,
            status: "unverified",
            reason: format!(
                "no waits: unverified; silent evidence never passes \
                 (elapsed 0ms, budget {budget_ms}ms)"
            ),
        });
    }

    if let Some(index) = waits.iter().position(|wait| wait.needle.is_empty()) {
        return receipt(Receipt {
            budget_ms,
            wait_count,
            waits: waits_json,
            needles,
            found: Vec::new(),
            elapsed_ms: 0,
            total_ms,
            max_ms: max_value(max_ms),
            timeout: Value::Null,
            timeout_index: Value::Null,
            passed: false,
            verified: false,
            status: "unverified",
            reason: format!(
                "wait {index} has an empty needle: unverified; an empty \
                 needle is trivially present and never passes \
                 (budget {budget_ms}ms)"
            ),
        });
    }

    // First wait at which the cumulative elapsed time crosses the budget:
    // that needle is the named timeout, and every needle before it was
    // found within budget.
    let mut cumulative = 0u64;
    let mut crossing: Option<(usize, u64)> = None;
    for (index, wait) in waits.iter().enumerate() {
        cumulative = cumulative.saturating_add(wait.appeared_after_ms);
        if cumulative > budget_ms {
            crossing = Some((index, cumulative));
            break;
        }
    }

    if let Some((index, elapsed_ms)) = crossing {
        let needle = waits[index].needle.clone();
        let found: Vec<Value> = waits[..index]
            .iter()
            .map(|wait| Value::Str(wait.needle.clone()))
            .collect();
        return receipt(Receipt {
            budget_ms,
            wait_count,
            waits: waits_json,
            needles,
            found,
            elapsed_ms,
            total_ms,
            max_ms: max_value(max_ms),
            timeout: Value::Str(needle.clone()),
            timeout_index: Value::Num(index as u64),
            passed: false,
            verified: true,
            status: "timeout",
            reason: format!(
                "timeout: needle '{needle}' at index {index} appeared at \
                 cumulative elapsed {elapsed_ms}ms exceeding budget \
                 {budget_ms}ms (total {total_ms}ms over {wait_count} \
                 wait(s))"
            ),
        });
    }

    receipt(Receipt {
        budget_ms,
        wait_count,
        waits: waits_json,
        needles: needles.clone(),
        found: needles,
        elapsed_ms: total_ms,
        total_ms,
        max_ms: max_value(max_ms),
        timeout: Value::Null,
        timeout_index: Value::Null,
        passed: true,
        verified: true,
        status: "pass",
        reason: format!(
            "all {wait_count} needle(s) appeared within cumulative budget: \
             elapsed {total_ms}ms <= budget {budget_ms}ms"
        ),
    })
}

/// Fields of one receipt, assembled by [`receipt`] so every exit path
/// spells the same schema.
struct Receipt {
    budget_ms: u64,
    wait_count: u64,
    waits: Vec<Value>,
    needles: Vec<Value>,
    found: Vec<Value>,
    elapsed_ms: u64,
    total_ms: u64,
    max_ms: Value,
    timeout: Value,
    timeout_index: Value,
    passed: bool,
    verified: bool,
    status: &'static str,
    reason: String,
}

fn receipt(receipt: Receipt) -> Value {
    let remaining_ms = receipt.budget_ms.saturating_sub(receipt.elapsed_ms);
    let timed_out = receipt.status == "timeout";
    obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("budget_ms", Value::Num(receipt.budget_ms)),
        ("wait_count", Value::Num(receipt.wait_count)),
        ("denominator", Value::Num(receipt.wait_count)),
        ("waits", Value::Arr(receipt.waits)),
        ("needles", Value::Arr(receipt.needles)),
        ("found", Value::Arr(receipt.found)),
        ("elapsed_ms", Value::Num(receipt.elapsed_ms)),
        ("cumulative_ms", Value::Num(receipt.elapsed_ms)),
        ("total_ms", Value::Num(receipt.total_ms)),
        ("max_ms", receipt.max_ms),
        ("remaining_ms", Value::Num(remaining_ms)),
        ("timeout", receipt.timeout.clone()),
        ("timeout_needle", receipt.timeout),
        ("timeout_index", receipt.timeout_index),
        ("timed_out", Value::Bool(timed_out)),
        ("passed", Value::Bool(receipt.passed)),
        ("verified", Value::Bool(receipt.verified)),
        ("status", Value::Str(receipt.status.to_string())),
        ("reason", Value::Str(receipt.reason)),
    ])
}

fn max_value(max_ms: Option<u64>) -> Value {
    match max_ms {
        Some(value) => Value::Num(value),
        None => Value::Null,
    }
}

/// CLI-shaped entry point: read `budget_ms` and `waits` from an object and
/// return the [`await_stable`] receipt.
///
/// `budget_ms` is required — a budget token is never invented, so a missing
/// or non-integer budget is an error naming the field. `waits` is an array
/// of `{"needle": "...", "appeared_after_ms": n}` objects; a missing or
/// `null` `waits` reads as no evidence and yields the honest unverified
/// receipt from [`await_stable`], never a pass. A malformed wait is an
/// error naming its index.
pub fn run(args: &Value) -> Result<Value> {
    let budget_ms = args
        .get("budget_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            Error::new("missing 'budget_ms' unsigned integer: a budget token is never invented")
        })?;
    let waits = parse_waits(args)?;
    Ok(await_stable(&waits, budget_ms))
}

fn parse_waits(args: &Value) -> Result<Vec<Wait>> {
    match args.get("waits") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_wait(item, index))
            .collect(),
        Some(_) => Err(Error::new("`waits` must be an array")),
    }
}

fn parse_wait(value: &Value, index: usize) -> Result<Wait> {
    let needle = value
        .get("needle")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new(format!("wait {index} is missing a string 'needle'")))?;
    let appeared_after_ms = value
        .get("appeared_after_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            Error::new(format!(
                "wait {index} is missing an unsigned integer 'appeared_after_ms'"
            ))
        })?;
    Ok(Wait::new(needle.to_string(), appeared_after_ms))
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
