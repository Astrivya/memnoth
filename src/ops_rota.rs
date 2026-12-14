//! Wave-6 F160 — ops rota: incident-response runbooks exercised in game-days.
//!
//! A runbook on a shelf is not a rehearsed runbook. This module measures
//! only what a caller supplies: for each [`Runbook`], when it was last
//! exercised (a game-day, a drill, a real incident replay) and how many
//! steps it carries. It never reads a clock, a file, or a rota service —
//! `now_ms` is supplied by the caller, so a receipt is reproducible.
//!
//! # Readiness rules
//!
//! * `exercised_at_ms == 0` means never exercised: unexercised, and a gap.
//! * Exercised more than [`STALE_AFTER_MS`] ago means stale, and a gap.
//! * Exercised within the window is counted as `exercised`.
//!
//! Counts always reconcile against the denominator: `total` is the number
//! of runbooks supplied, `exercised + stale + unexercised == total`, and
//! `exercised + gaps == total`. An empty rota is honest, not ready:
//! `0/0`, `ready: false`, and a reason naming the absence. Nothing here
//! claims a person was on call, attended a drill, or cleared a postmortem
//! action — it reports exercise recency that the caller recorded.
//!
//! Integration left to the parent task (this file does not edit it):
//! `pub mod ops_rota;` in `src/lib.rs`. The module is dependency-free so it
//! compiles on its own with plain `rustc`.

use std::fmt::Write as _;

/// Stable schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-ops-rota/1";

/// How long after an exercise a runbook still counts as exercised: 90 days.
pub const STALE_AFTER_MS: u64 = 90 * 24 * 60 * 60 * 1000;

/// Gap reason for a runbook exercised longer ago than [`STALE_AFTER_MS`].
pub const REASON_STALE: &str = "stale";

/// Gap reason for a runbook never exercised (`exercised_at_ms == 0`).
pub const REASON_UNEXERCISED: &str = "unexercised";

/// Minimal JSON-shaped value, kept dependency-free so the module compiles
/// on its own with plain `rustc`. Object keys keep their order so a
/// receipt renders identically on every run.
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
    /// Build an object from key/value pairs, preserving their order.
    pub fn obj<K: Into<String>>(pairs: impl IntoIterator<Item = (K, Value)>) -> Self {
        Self::Obj(
            pairs
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
        )
    }

    /// Look up a field by key. Non-objects have no fields.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow the string of a [`Value::Str`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Borrow the number of a [`Value::Num`].
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// Borrow the items of a [`Value::Arr`].
    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Self::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// Render a compact, deterministic JSON string for logs and receipts.
    pub fn to_json(&self) -> String {
        match self {
            Self::Null => "null".to_string(),
            Self::Bool(b) => b.to_string(),
            Self::Num(n) => n.to_string(),
            Self::Str(s) => quote(s),
            Self::Arr(items) => {
                let body: Vec<String> = items.iter().map(Self::to_json).collect();
                format!("[{}]", body.join(","))
            }
            Self::Obj(pairs) => {
                let body: Vec<String> = pairs
                    .iter()
                    .map(|(key, value)| format!("{}:{}", quote(key), value.to_json()))
                    .collect();
                format!("{{{}}}", body.join(","))
            }
        }
    }
}

/// Quote and escape a string for [`Value::to_json`].
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Errors are plain strings: the module has no dependency on any error crate.
pub type Result<T> = std::result::Result<T, String>;

/// One incident-response runbook and its last recorded exercise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runbook {
    pub id: String,
    /// When the runbook was last exercised, in ms since the epoch.
    /// `0` means never exercised — a gap, not a date in 1970.
    pub exercised_at_ms: u64,
    /// Number of steps in the runbook, echoed into the receipt.
    pub steps: usize,
}

impl Runbook {
    /// Age of the last exercise at `now_ms`, or `None` if never exercised.
    /// A future timestamp saturates to `0` rather than going negative.
    pub fn age_ms(&self, now_ms: u64) -> Option<u64> {
        if self.exercised_at_ms == 0 {
            None
        } else {
            Some(now_ms.saturating_sub(self.exercised_at_ms))
        }
    }

    /// `"exercised"`, `"stale"`, or `"unexercised"` at `now_ms`.
    pub fn status(&self, now_ms: u64) -> &'static str {
        match self.age_ms(now_ms) {
            None => "unexercised",
            Some(age) if age > STALE_AFTER_MS => "stale",
            Some(_) => "exercised",
        }
    }

    /// Stable machine-readable reason when this runbook is a gap.
    pub fn gap_reason(&self, now_ms: u64) -> Option<&'static str> {
        match self.status(now_ms) {
            "stale" => Some(REASON_STALE),
            "unexercised" => Some(REASON_UNEXERCISED),
            _ => None,
        }
    }

    /// Whether this runbook counts as exercised at `now_ms`.
    pub fn is_exercised(&self, now_ms: u64) -> bool {
        self.gap_reason(now_ms).is_none()
    }

    /// Serialize this runbook into a receipt row at `now_ms`.
    pub fn to_receipt(&self, now_ms: u64) -> Value {
        Value::obj([
            ("id", Value::Str(self.id.clone())),
            ("exercised_at_ms", Value::Num(self.exercised_at_ms)),
            ("steps", Value::Num(self.steps as u64)),
            ("status", Value::Str(self.status(now_ms).to_string())),
            (
                "age_ms",
                match self.age_ms(now_ms) {
                    Some(age) => Value::Num(age),
                    None => Value::Null,
                },
            ),
            (
                "gap_reason",
                match self.gap_reason(now_ms) {
                    Some(reason) => Value::Str(reason.to_string()),
                    None => Value::Null,
                },
            ),
        ])
    }
}

fn ids(books: &[&Runbook]) -> Value {
    Value::Arr(
        books
            .iter()
            .map(|book| Value::Str(book.id.clone()))
            .collect(),
    )
}

/// Report rota readiness over the supplied runbooks at `now_ms`.
///
/// Exercises within [`STALE_AFTER_MS`] count as `exercised`; older ones are
/// `stale` and never-exercised ones are `unexercised`, and both are gaps.
/// The receipt always carries the denominator (`total`, the number of
/// runbooks supplied) beside every numerator, so `exercised_of_total` can
/// be read as `exercised/total` without guessing the base. `ready` is true
/// only when at least one runbook was supplied and none is a gap — an
/// empty rota reports `0/0` and is never ready.
pub fn readiness(books: &[Runbook], now_ms: u64) -> Value {
    let total = books.len();
    let exercised: Vec<&Runbook> = books
        .iter()
        .filter(|book| book.status(now_ms) == "exercised")
        .collect();
    let stale: Vec<&Runbook> = books
        .iter()
        .filter(|book| book.status(now_ms) == "stale")
        .collect();
    let unexercised: Vec<&Runbook> = books
        .iter()
        .filter(|book| book.status(now_ms) == "unexercised")
        .collect();
    let gaps: Vec<&Runbook> = books
        .iter()
        .filter(|book| !book.is_exercised(now_ms))
        .collect();

    let exercised_count = exercised.len();
    let gap_count = gaps.len();
    let ready = total > 0 && gap_count == 0;
    let (claim, reason) = if total == 0 {
        (
            "no_runbooks",
            Value::Str("no runbooks supplied: an empty rota proves nothing".to_string()),
        )
    } else if ready {
        ("ready", Value::Null)
    } else {
        (
            "not_ready_gaps_remain",
            Value::Str(format!(
                "{gap_count} of {total} runbooks are stale or unexercised"
            )),
        )
    };

    Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("now_ms", Value::Num(now_ms)),
        ("stale_after_ms", Value::Num(STALE_AFTER_MS)),
        ("ready", Value::Bool(ready)),
        ("claim", Value::Str(claim.to_string())),
        ("reason", reason),
        ("total", Value::Num(total as u64)),
        ("denominator", Value::Num(total as u64)),
        ("exercised", Value::Num(exercised_count as u64)),
        (
            "exercised_of_total",
            Value::Str(format!("{exercised_count}/{total}")),
        ),
        ("stale", Value::Num(stale.len() as u64)),
        ("unexercised", Value::Num(unexercised.len() as u64)),
        ("gaps", Value::Num(gap_count as u64)),
        ("gap_count", Value::Num(gap_count as u64)),
        (
            "total_steps",
            Value::Num(books.iter().map(|book| book.steps as u64).sum::<u64>()),
        ),
        ("exercised_ids", ids(&exercised)),
        ("stale_ids", ids(&stale)),
        ("unexercised_ids", ids(&unexercised)),
        ("gap_ids", ids(&gaps)),
        (
            "runbooks",
            Value::Arr(books.iter().map(|book| book.to_receipt(now_ms)).collect()),
        ),
    ])
}

/// Read one runbook from a `{id, exercised_at_ms, steps}` object.
///
/// Missing `exercised_at_ms` parses to `0` (never exercised: a gap in the
/// receipt, not a parse error) and missing `steps` to `0`. A present but
/// wrongly typed field is an error, because guessing at it would invent
/// an exercise nobody recorded.
fn parse_runbook(entry: &Value) -> Result<Runbook> {
    let id = entry
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "id must be a string".to_string())?
        .to_string();
    let exercised_at_ms = match entry.get("exercised_at_ms") {
        None | Some(Value::Null) => 0,
        Some(other) => other
            .as_u64()
            .ok_or_else(|| "exercised_at_ms must be an unsigned integer".to_string())?,
    };
    let steps = match entry.get("steps") {
        None | Some(Value::Null) => 0,
        Some(other) => {
            let raw = other
                .as_u64()
                .ok_or_else(|| "steps must be an unsigned integer".to_string())?;
            usize::try_from(raw).map_err(|_| "steps is too large".to_string())?
        }
    };
    Ok(Runbook {
        id,
        exercised_at_ms,
        steps,
    })
}

/// CLI-shaped entry point: read runbooks and `now_ms`, return the receipt.
///
/// Accepted shape: `{"runbooks": [{...}, ...], "now_ms": N}` (`"books"` is
/// accepted as an alias for `"runbooks"`). `now_ms` is required: without a
/// caller-supplied time, freshness would be invented. A runbook without
/// `exercised_at_ms` is unexercised — a gap in the receipt, not an error.
pub fn run(args: &Value) -> Result<Value> {
    let now_ms = args
        .get("now_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| "ops_rota.run: 'now_ms' must be an unsigned integer".to_string())?;
    let raw = args
        .get("runbooks")
        .or_else(|| args.get("books"))
        .and_then(Value::as_arr)
        .ok_or_else(|| "ops_rota.run: 'runbooks' must be an array".to_string())?;
    let mut books = Vec::with_capacity(raw.len());
    for (index, entry) in raw.iter().enumerate() {
        let book = parse_runbook(entry)
            .map_err(|error| format!("ops_rota.run: runbooks[{index}]: {error}"))?;
        books.push(book);
    }
    Ok(readiness(&books, now_ms))
}
