//! Wave-6 F40 — speculative branch tournaments: rank competing branches by quality
//! per token.
//!
//! Several branches attempt the same goal. Each scorecard carries a branch
//! name, a measured quality total, and the number of tokens that produced it.
//! [`tournament`] elects by quality-per-token — `quality / tokens` — using the
//! *measured* token count as the denominator. A branch with zero tokens has no
//! honest denominator: it is refused with a named reason, never given a
//! fabricated ratio and never allowed to win.
//!
//! Ranking is exact and deterministic. Ratios are compared by cross
//! multiplication in `u128` (no floating point), and equal ratios are broken
//! by the lexicographically smaller branch name, so the result never depends
//! on the order the scorecards arrived in. The reported `quality_per_token` is
//! a fraction reduced to lowest terms, which keeps the arithmetic auditable.
//!
//! This module runs no model, process, network, clock, or file access. It is
//! std-only and defines its own JSON-shaped [`Value`] and [`Result`] so it can
//! be compiled on its own (`rustc --test tests/branch_tournaments.rs`) and
//! included by path from the receipt tests without any crate wiring. The crate
//! wires it in with `pub mod branch_tournaments;` in `src/lib.rs`.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-branch-tournaments/1";

/// Reason recorded when a branch has no honest denominator.
pub const DENOMINATOR_REASON: &str =
    "denominator required: tokens must be positive for quality-per-token";

/// A compact, self-contained JSON-shaped value.
///
/// Objects are `BTreeMap`s, so canonical serialisation is independent of
/// insertion order. That makes the receipt hash reproducible for the same set
/// of scorecards regardless of the order they were declared in.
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

/// Why a set of CLI-shaped arguments could not be read as scorecards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TournamentError {
    /// A field was missing, the wrong type, or the wrong shape.
    Invalid(String),
}

impl fmt::Display for TournamentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(detail) => write!(f, "invalid tournament input: {detail}"),
        }
    }
}

impl std::error::Error for TournamentError {}

/// Result type used by this module, so the public entry reads
/// `run(args: &Value) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, TournamentError>;

/// Reduce `numerator / denominator` to lowest terms.
fn reduce(numerator: u64, denominator: u64) -> (u64, u64) {
    let (mut a, mut b) = (numerator, denominator);
    while b != 0 {
        let remainder = a % b;
        a = b;
        b = remainder;
    }
    // When both are zero the divisor is zero; callers only reduce an eligible
    // (positive-denominator) branch, so `a` is a real gcd here. A zero divisor
    // yields the sentinel `(0, 1)` rather than a panic.
    let quotient = numerator.checked_div(a).unwrap_or(0);
    let divisor = denominator.checked_div(a).unwrap_or(1);
    (quotient, divisor)
}

/// Compare two branches by quality-per-token, highest first.
///
/// Cross multiplication in `u128` keeps the comparison exact even when the
/// `u64` products would overflow. Equal ratios fall back to the smaller name,
/// so the order is a total order independent of declaration order.
fn cmp_branch(a: &(String, u64, u64), b: &(String, u64, u64)) -> Ordering {
    let left = (a.1 as u128) * (b.2 as u128);
    let right = (b.1 as u128) * (a.2 as u128);
    right.cmp(&left).then_with(|| a.0.cmp(&b.0))
}

/// Whether two eligible branches have the same quality-per-token ratio.
fn ratios_equal(a: &(String, u64, u64), b: &(String, u64, u64)) -> bool {
    (a.1 as u128) * (b.2 as u128) == (b.1 as u128) * (a.2 as u128)
}

/// One audited branch row. `rank` and `quality_per_token` are `Null` when the
/// branch was refused for a missing denominator.
fn branch_row(name: &str, quality: u64, tokens: u64, rank: Option<u64>, won: bool) -> Value {
    let quality_per_token = if tokens == 0 {
        Value::Null
    } else {
        let (numerator, denominator) = reduce(quality, tokens);
        obj(&[
            ("numerator", Value::Num(numerator)),
            ("denominator", Value::Num(denominator)),
        ])
    };
    obj(&[
        ("name", Value::Str(name.to_string())),
        ("quality", Value::Num(quality)),
        ("tokens", Value::Num(tokens)),
        ("quality_per_token", quality_per_token),
        ("rank", rank.map_or(Value::Null, Value::Num)),
        ("won", Value::Bool(won)),
        (
            "reason",
            if tokens == 0 {
                Value::Str(DENOMINATOR_REASON.to_string())
            } else {
                Value::Null
            },
        ),
    ])
}

/// Rank competing branches by quality-per-token and return the election
/// receipt.
///
/// Each row is `(branch_name, quality, tokens)`; `tokens` is the honest
/// denominator. Rows with `tokens == 0` are refused with [`DENOMINATOR_REASON`]
/// and excluded from the ranking. Every input row is either ranked or refused,
/// so `ranked + refused == offered` always. The winner is the highest ratio;
/// on an equal ratio the smaller name wins deterministically and `tie` is set
/// so a caller can demand a second round. With no eligible row there is no
/// winner (`Null`), never a fabricated name.
pub fn tournament(branches: &[(String, u64, u64)]) -> Value {
    let mut eligible: Vec<&(String, u64, u64)> =
        branches.iter().filter(|branch| branch.2 > 0).collect();
    eligible.sort_by(|a, b| cmp_branch(a, b));

    let mut refused: Vec<&(String, u64, u64)> =
        branches.iter().filter(|branch| branch.2 == 0).collect();
    refused.sort_by(|a, b| a.0.cmp(&b.0));

    let winner = eligible.first().map(|branch| branch.0.clone());
    let tie = eligible
        .get(1)
        .is_some_and(|runner_up| ratios_equal(eligible[0], runner_up));

    let mut rows: Vec<Value> = eligible
        .iter()
        .enumerate()
        .map(|(index, branch)| {
            branch_row(
                &branch.0,
                branch.1,
                branch.2,
                Some((index + 1) as u64),
                index == 0,
            )
        })
        .collect();
    rows.extend(
        refused
            .iter()
            .map(|branch| branch_row(&branch.0, branch.1, branch.2, None, false)),
    );

    let ranking = Value::Arr(
        eligible
            .iter()
            .map(|branch| Value::Str(branch.0.clone()))
            .collect(),
    );
    let mut receipt = obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        (
            "note",
            Value::Str(
                "Pure local election over measured scorecards; no model, process, network or clock."
                    .to_string(),
            ),
        ),
        ("offered", Value::Num(branches.len() as u64)),
        ("ranked", Value::Num(eligible.len() as u64)),
        ("refused", Value::Num(refused.len() as u64)),
        (
            "reconciles",
            Value::Bool(eligible.len() + refused.len() == branches.len()),
        ),
        (
            "winner",
            winner.map_or(Value::Null, Value::Str),
        ),
        ("tie", Value::Bool(tie)),
        ("ranking", ranking),
        ("branches", Value::Arr(rows)),
    ]);
    let digest = receipt_hash(&receipt.to_json());
    if let Value::Obj(map) = &mut receipt {
        map.insert("receipt_hash".to_string(), Value::Str(digest));
    }
    receipt
}

/// CLI-shaped entry point: read `branches` from an object or read the array
/// directly, then return the election receipt.
///
/// A row may be a `[name, quality, tokens]` array or a `{name, quality,
/// tokens}` object. Missing or non-integer fields are errors — no value is
/// assumed — so a malformed scorecard cannot quietly become a zero. A row whose
/// `tokens` is present but zero parses fine and is refused by [`tournament`].
pub fn run(args: &Value) -> Result<Value> {
    let rows: Vec<&Value> = match args {
        Value::Arr(items) => items.iter().collect(),
        _ => match args.get("branches") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Arr(items)) => items.iter().collect(),
            Some(_) => {
                return Err(TournamentError::Invalid(
                    "`branches` must be an array".to_string(),
                ));
            }
        },
    };
    let branches = rows
        .iter()
        .enumerate()
        .map(|(index, row)| parse_branch(row, index))
        .collect::<Result<Vec<_>>>()?;
    Ok(tournament(&branches))
}

/// Parse one scorecard row, naming the field that failed.
fn parse_branch(row: &Value, index: usize) -> Result<(String, u64, u64)> {
    let (name, quality, tokens) = match row {
        Value::Arr(pair) if pair.len() == 3 => (
            pair[0].as_str().ok_or_else(|| {
                TournamentError::Invalid(format!("branch {index} has a non-string name"))
            })?,
            pair[1].as_u64().ok_or_else(|| {
                TournamentError::Invalid(format!("branch {index} has a non-integer quality"))
            })?,
            pair[2].as_u64().ok_or_else(|| {
                TournamentError::Invalid(format!("branch {index} has a non-integer tokens"))
            })?,
        ),
        Value::Obj(_) => (
            row.get("name").and_then(Value::as_str).ok_or_else(|| {
                TournamentError::Invalid(format!("branch {index} is missing a string 'name'"))
            })?,
            row.get("quality").and_then(Value::as_u64).ok_or_else(|| {
                TournamentError::Invalid(format!(
                    "branch {index} is missing an unsigned integer 'quality'"
                ))
            })?,
            row.get("tokens").and_then(Value::as_u64).ok_or_else(|| {
                TournamentError::Invalid(format!(
                    "{DENOMINATOR_REASON} (branch {index} has no unsigned integer 'tokens')"
                ))
            })?,
        ),
        _ => {
            return Err(TournamentError::Invalid(format!(
                "branch {index} must be a [name, quality, tokens] array or an object"
            )));
        }
    };
    Ok((name.to_string(), quality, tokens))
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
