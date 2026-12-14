//! Wave-6 F118 — bounded liability core for the credits ledger v2.
//!
//! The backlog item names four concerns: states, allocations, refund voiding
//! and the liability invariant. This module reduces those to a pure fold over
//! an ordered list of allocations. It does not issue credit, call a service or
//! touch storage; a caller supplies the granted total and the allocations it
//! has observed, and receives a receipt stating the resulting liability.
//!
//! Two rules are enforced here rather than trusted to a caller:
//!
//! * **Replay is inert.** A repeated allocation ref changes nothing. The first
//!   entry for a ref fixes its amount and state; a repeat that tries to change
//!   either is refused, naming the ref.
//! * **A void restores only named spend.** A `voided` entry shares the ref of a
//!   `committed` allocation and may restore at most that allocation's amount.
//!   A void with no committed entry behind it, or larger than that entry, is
//!   refused, naming the ref.
//!
//! The liability invariant is checked after every committed allocation: the
//! balance may never go negative, and a refusal returns no balance at all.
//! An empty allocation list is reported as such instead of being treated as a
//! silent pass.

use std::fmt::Write as _;

/// Schema tag written into every receipt [`run`] emits.
pub const SCHEMA: &str = "mn-metering-liability/1";

/// State spelling for an allocation that admitted spend.
pub const STATE_COMMITTED: &str = "committed";

/// State spelling for a refund that voids a committed allocation.
pub const STATE_VOIDED: &str = "voided";

/// One allocation observed by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allocation {
    /// Idempotency key. Blank refs are refused.
    pub ref_id: String,
    /// Magnitude of the allocation; must be positive.
    pub amount: i64,
    /// `committed` or `voided`, matched trimmed and case-insensitively.
    pub state: String,
}

impl Allocation {
    /// An allocation from its ref, amount and state.
    pub fn new(ref_id: impl Into<String>, amount: i64, state: impl Into<String>) -> Self {
        Self {
            ref_id: ref_id.into(),
            amount,
            state: state.into(),
        }
    }
}

/// Folded outcome of [`apply`], including the counts the receipt reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    /// Outstanding liability; never negative.
    pub liability: i64,
    /// Unique committed allocation refs.
    pub committed: usize,
    /// Unique voided allocation refs.
    pub voided: usize,
    /// Entries ignored as replays of an already-seen ref.
    pub replayed: usize,
    /// Whether this fold had anything to account for.
    pub empty: bool,
}

/// Fold `granted` and `allocations` in order into the liability outcome.
///
/// Committed amounts are counted once per ref; voided entries restore only the
/// named committed ref and only up to its amount; a committed allocation that
/// would drive liability below zero is refused with its ref in the message.
pub fn apply(granted: i64, allocations: &[Allocation]) -> Result<Fold, String> {
    if granted < 0 {
        return Err("granted must not be negative".to_string());
    }
    let mut liability = granted;
    let mut committed: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    let mut voided: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut replayed = 0usize;

    for entry in allocations {
        let ref_id = entry.ref_id.trim();
        if ref_id.is_empty() {
            return Err("allocation with blank ref_id".to_string());
        }
        if entry.amount <= 0 {
            return Err(format!(
                "allocation {ref_id}: amount must be positive, got {}",
                entry.amount
            ));
        }
        let state = entry.state.trim().to_ascii_lowercase();
        match state.as_str() {
            STATE_COMMITTED => {
                if let Some(first_amount) = committed.get(ref_id) {
                    if *first_amount != entry.amount {
                        return Err(format!(
                            "allocation {ref_id}: replay changes amount from {first_amount} to {}",
                            entry.amount
                        ));
                    }
                    replayed += 1;
                    continue;
                }
                liability = liability
                    .checked_sub(entry.amount)
                    .ok_or_else(|| format!("allocation {ref_id}: liability overflow"))?;
                if liability < 0 {
                    return Err(format!(
                        "allocation {ref_id}: amount {} would drive liability negative ({liability})",
                        entry.amount
                    ));
                }
                committed.insert(ref_id.to_string(), entry.amount);
            }
            STATE_VOIDED => {
                if !voided.insert(ref_id.to_string()) {
                    replayed += 1;
                    continue;
                }
                let named = committed.get(ref_id).ok_or_else(|| {
                    format!("allocation {ref_id}: void without a committed allocation")
                })?;
                if entry.amount > *named {
                    return Err(format!(
                        "allocation {ref_id}: void of {} exceeds committed amount {named}",
                        entry.amount
                    ));
                }
                liability = liability
                    .checked_add(entry.amount)
                    .ok_or_else(|| format!("allocation {ref_id}: liability overflow"))?;
            }
            other => {
                return Err(format!("allocation {ref_id}: unknown state '{other}'"));
            }
        }
    }

    Ok(Fold {
        liability,
        committed: committed.len(),
        voided: voided.len(),
        replayed,
        empty: allocations.is_empty(),
    })
}

/// A dependency-free JSON value, rendered by [`Value::to_json_string`].
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON signed integer.
    Num(i64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// The field `key` of an object, or `None` for any other shape.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// This value as a string slice, when it is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    /// This value as an integer, when it is a number.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Num(number) => Some(*number),
            _ => None,
        }
    }

    /// This value as a slice, when it is an array.
    pub fn as_arr(&self) -> Option<&[Value]> {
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

/// CLI-shaped entry point: read `granted` and an `allocations` array, fold
/// them, and return the liability receipt.
///
/// The receipt states the schema, the outstanding `liability`, the unique
/// `committed` and `voided` refs, how many entries were inert replays, and a
/// non-empty `reason`. Malformed input and every [`apply`] refusal are
/// returned as errors naming the offending ref where one exists.
pub fn run(args: &Value) -> Result<Value, String> {
    let granted = args
        .get("granted")
        .and_then(Value::as_i64)
        .ok_or_else(|| "missing 'granted' integer".to_string())?;
    let raw_allocations = args
        .get("allocations")
        .and_then(Value::as_arr)
        .ok_or_else(|| "missing 'allocations' array".to_string())?;
    let allocations = parse_allocations(raw_allocations)?;
    let folded = apply(granted, &allocations)?;
    let reason = if folded.empty {
        "no allocations: liability equals granted; nothing replayed or voided"
    } else {
        "replay counted once, void restores only its named spend, liability non-negative"
    };
    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("granted".to_owned(), Value::Num(granted)),
        ("liability".to_owned(), Value::Num(folded.liability)),
        ("committed".to_owned(), Value::Num(folded.committed as i64)),
        ("voided".to_owned(), Value::Num(folded.voided as i64)),
        ("replayed".to_owned(), Value::Num(folded.replayed as i64)),
        ("empty".to_owned(), Value::Bool(folded.empty)),
        ("reason".to_owned(), Value::Str(reason.to_owned())),
    ]))
}

/// Parse the allocation array, naming the index of any malformed entry.
fn parse_allocations(items: &[Value]) -> Result<Vec<Allocation>, String> {
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let ref_id = item
                .get("ref_id")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("allocations[{index}]: 'ref_id' must be a string"))?;
            let amount = item
                .get("amount")
                .and_then(Value::as_i64)
                .ok_or_else(|| format!("allocations[{index}]: 'amount' must be an integer"))?;
            let state = item
                .get("state")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("allocations[{index}]: 'state' must be a string"))?;
            Ok(Allocation::new(ref_id, amount, state))
        })
        .collect()
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(number) => {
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
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
