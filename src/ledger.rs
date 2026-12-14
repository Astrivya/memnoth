//! Wave-6 F118 — hosted metering credits ledger v2.
//!
//! The balance held by this ledger is a liability: credits granted to a
//! wallet and not yet spent. Two replays and refunds are the operations that
//! can silently break that liability, so both are rules here, not caller
//! promises:
//!
//! * **Replay is inert.** A grant or admitted debit is counted once per
//!   `ref_id`. Re-delivering the same entry — the normal case when a hosted
//!   call is retried — changes nothing, whatever amount the repeat carries.
//!   The first admitted entry for a ref wins.
//! * **A refund voids spend, it does not mint credit.** A `refund` entry
//!   names the debit it voids by sharing that debit's `ref_id`, and may
//!   restore at most the amount of that debit still unvoided. A refund with
//!   no admitted debit behind it, or larger than the spend it names, is an
//!   error naming the ref — it can never create liability from nothing. A
//!   repeated refund of the same ref is inert, like any other replay.
//! * **The balance never goes negative.** Every debit is checked against the
//!   running balance; a debit that would drive it below zero is refused
//!   with an error naming that debit's ref, and [`apply`] returns no balance
//!   at all rather than a negative one.
//!
//! Kinds are `grant` (alias `credit`), `debit` (alias `spend`) and `refund`
//! (alias `void`), matched trimmed and case-insensitively. `micros` is an
//! amount; the kind carries the direction. A signed ledger row spells a
//! debit negative, so a debit or refund amount is read by magnitude —
//! `debit` of `-200` spends exactly what `debit` of `200` spends. A grant
//! must be positive and every amount must be non-zero.
//!
//! The module is deliberately std-only so it can be compiled and tested on
//! its own with `rustc --test`; the crate wires it in with
//! `pub mod ledger;` in `lib.rs`.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

/// Schema tag written into every receipt [`run`] emits.
pub const SCHEMA: &str = "mn-ledger/1";

/// Kind spelling for credit issued to a wallet.
pub const KIND_GRANT: &str = "grant";

/// Kind spelling for an admitted spend.
pub const KIND_DEBIT: &str = "debit";

/// Kind spelling for a voiding of a prior spend.
pub const KIND_REFUND: &str = "refund";

/// One ledger entry.
///
/// `ref_id` is the idempotency key: the same ref delivered twice is one
/// entry. A refund shares the ref of the debit it voids. `micros` is the
/// amount in micros, read by magnitude for `debit`/`refund`; `kind` carries
/// the direction (`grant`, `debit` or `refund`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Idempotency key; a blank ref is refused.
    pub ref_id: String,
    /// Amount in micros. Grants must be positive; all kinds non-zero.
    pub micros: i64,
    /// `grant`, `debit` or `refund` (aliases `credit`, `spend`, `void`).
    pub kind: String,
}

impl Entry {
    /// An entry from its ref, amount and kind.
    pub fn new(ref_id: impl Into<String>, micros: i64, kind: impl Into<String>) -> Self {
        Self {
            ref_id: ref_id.into(),
            micros,
            kind: kind.into(),
        }
    }
}

/// Folded outcome of [`apply`]: the balance plus what the receipt reports.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fold {
    balance: i64,
    /// Unique admitted debit refs, voided ones included.
    debits: usize,
    /// Refs a refund voided, in the order the refunds landed.
    voided_refs: Vec<String>,
    /// Entries ignored as replays of an already-admitted ref.
    replayed: usize,
}

/// Apply `entries` in order and return the resulting balance.
///
/// Debits are summed once per `ref_id` (replay inert), a `refund` voids the
/// named spend up to its unvoided amount, and the balance is checked after
/// every debit: if a debit would drive it negative the whole call is
/// `Err` naming that debit's ref and no balance is returned. Blank refs,
/// unknown kinds, non-positive grants, zero amounts, refunds without a
/// debit to void, refunds exceeding the named spend, and arithmetic
/// overflow are likewise errors naming the entry's ref.
pub fn apply(entries: &[Entry]) -> Result<i64, String> {
    fold(entries).map(|folded| folded.balance)
}

/// The fold behind [`apply`], keeping the counts a receipt reports.
fn fold(entries: &[Entry]) -> Result<Fold, String> {
    let mut balance: i64 = 0;
    let mut grants: HashSet<String> = HashSet::new();
    let mut debits: HashSet<String> = HashSet::new();
    // Unvoided remainder per admitted debit ref. Voided debits stay in the
    // map at zero so a late replay of the debit stays inert.
    let mut unvoided: BTreeMap<String, i64> = BTreeMap::new();
    let mut refunds: HashSet<String> = HashSet::new();
    let mut voided_refs: Vec<String> = Vec::new();
    let mut replayed: usize = 0;

    for entry in entries {
        let ref_id = entry.ref_id.trim();
        if ref_id.is_empty() {
            return Err("ledger entry with blank ref_id".to_string());
        }
        let kind = entry.kind.trim().to_ascii_lowercase();
        match kind.as_str() {
            "grant" | "credit" => {
                if !grants.insert(ref_id.to_string()) {
                    replayed += 1;
                    continue;
                }
                if entry.micros <= 0 {
                    return Err(format!(
                        "ledger entry {ref_id}: grant micros must be positive, got {}",
                        entry.micros
                    ));
                }
                balance = balance
                    .checked_add(entry.micros)
                    .ok_or_else(|| format!("ledger entry {ref_id}: balance overflow"))?;
            }
            "debit" | "spend" => {
                if !debits.insert(ref_id.to_string()) {
                    replayed += 1;
                    continue;
                }
                let amount = magnitude(entry.micros, ref_id, "debit")?;
                balance = balance
                    .checked_sub(amount)
                    .ok_or_else(|| format!("ledger entry {ref_id}: balance overflow"))?;
                if balance < 0 {
                    return Err(format!(
                        "ledger entry {ref_id}: debit of {amount} would drive balance negative ({balance})"
                    ));
                }
                unvoided.insert(ref_id.to_string(), amount);
            }
            "refund" | "void" => {
                if !refunds.insert(ref_id.to_string()) {
                    replayed += 1;
                    continue;
                }
                let amount = magnitude(entry.micros, ref_id, "refund")?;
                let remaining = unvoided.get_mut(ref_id).ok_or_else(|| {
                    format!("ledger entry {ref_id}: refund without an admitted debit to void")
                })?;
                if amount > *remaining {
                    return Err(format!(
                        "ledger entry {ref_id}: refund of {amount} exceeds unvoided spend of {remaining}"
                    ));
                }
                *remaining -= amount;
                balance = balance
                    .checked_add(amount)
                    .ok_or_else(|| format!("ledger entry {ref_id}: balance overflow"))?;
                voided_refs.push(ref_id.to_string());
            }
            other => {
                return Err(format!("ledger entry {ref_id}: unknown kind '{other}'"));
            }
        }
    }

    Ok(Fold {
        balance,
        debits: unvoided.len(),
        voided_refs,
        replayed,
    })
}

/// Magnitude of a debit/refund amount: signed rows spell the spend negative.
///
/// Zero is refused — an entry that moves nothing is malformed, not inert —
/// and `i64::MIN` has no representable magnitude.
fn magnitude(micros: i64, ref_id: &str, kind: &str) -> Result<i64, String> {
    if micros == 0 {
        return Err(format!(
            "ledger entry {ref_id}: {kind} micros must be non-zero"
        ));
    }
    micros
        .checked_abs()
        .ok_or_else(|| format!("ledger entry {ref_id}: {kind} micros out of range"))
}

/// A small JSON-shaped value so a ledger receipt can be rendered without a
/// dependency on a JSON crate. Maps to `serde_json::Value` at the crate edge:
/// `Num` is signed because a ledger amount, and its balance, can be.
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
    /// The field `key` of an object value, or `None` for any other shape.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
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

/// CLI-shaped entry point: apply the `entries` of a JSON object and return
/// the ledger receipt.
///
/// The input is `{"entries": [{"ref_id": …, "micros": …, "kind": …}]}`; a
/// bare array of entries is also accepted. The receipt states the schema,
/// the resulting `balance` (the outstanding liability, never negative), how
/// many entries were supplied, how many unique debits were admitted, which
/// debit refs refunds voided and how many entries replay changed nothing.
/// Malformed input, and every [`apply`] refusal, is an error naming the
/// offending ref where one exists.
pub fn run(args: &Value) -> Result<Value, String> {
    let entries = parse_entries(args)?;
    let folded = fold(&entries)?;
    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("balance".to_owned(), Value::Num(folded.balance)),
        ("entries".to_owned(), Value::Num(entries.len() as i64)),
        ("debits".to_owned(), Value::Num(folded.debits as i64)),
        (
            "voided_refs".to_owned(),
            Value::Arr(
                folded
                    .voided_refs
                    .into_iter()
                    .map(Value::Str)
                    .collect::<Vec<Value>>(),
            ),
        ),
        ("replayed".to_owned(), Value::Num(folded.replayed as i64)),
    ]))
}

/// Read the entry list from a bare array or an object's `entries` field.
fn parse_entries(args: &Value) -> Result<Vec<Entry>, String> {
    let items = match args {
        Value::Arr(items) => items,
        Value::Obj(_) => match args.get("entries") {
            Some(Value::Arr(items)) => items,
            _ => return Err("ledger run needs an 'entries' array".to_string()),
        },
        _ => return Err("ledger run needs an 'entries' array".to_string()),
    };
    items
        .iter()
        .enumerate()
        .map(|(index, item)| parse_entry(item, index))
        .collect()
}

/// One entry object: `ref_id` and `kind` strings, `micros` a signed integer.
fn parse_entry(item: &Value, index: usize) -> Result<Entry, String> {
    match item {
        Value::Obj(_) => {}
        _ => return Err(format!("entries[{index}] must be an object")),
    }
    let ref_id = string_field(item, "ref_id", index)?;
    let kind = string_field(item, "kind", index)?;
    let micros = match item.get("micros") {
        Some(Value::Num(micros)) => *micros,
        Some(_) => {
            return Err(format!(
                "entries[{index}] '{ref_id}': micros must be an integer"
            ));
        }
        None => return Err(format!("entries[{index}]: missing 'micros'")),
    };
    Ok(Entry {
        ref_id,
        micros,
        kind,
    })
}

/// A required string field of entry `index`.
fn string_field(item: &Value, key: &str, index: usize) -> Result<String, String> {
    match item.get(key) {
        Some(Value::Str(value)) => Ok(value.clone()),
        Some(_) => Err(format!("entries[{index}]: '{key}' must be a string")),
        None => Err(format!("entries[{index}]: missing '{key}'")),
    }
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
