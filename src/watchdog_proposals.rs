//! Wave-6 F90 — Proactive agent watchdogs: a proposals feed with a precision
//! bar and a futility suspension suggestion.
//!
//! Signals arrive as observations; decisions arrive as accepted/dismissed
//! judgements about earlier proposals. This module folds one batch of each
//! into an auditable receipt. It is deliberately propose-only: it emits a
//! *suggestion* to suspend when futility is observed, but it never suspends
//! anything itself and it never acts on a proposal. The human-facing owner of
//! the step decides that, outside this module.
//!
//! Two facts from the input drive the receipt:
//!
//! * **Precision.** Accepted / (accepted + dismissed), in integer milli-units,
//!   compared with the caller's `min_precision`. With no decisions, precision
//!   is reported as null rather than assumed to be good.
//! * **Futility.** A trailing run of dismissals reaching `futility_streak`, or
//!   decided precision below the bar once that many decisions exist, suggests
//!   suspension. This is a value in the receipt, not a side effect.
//!
//! Signals below `min_confidence` are not silently dropped: each leaves a named
//! refusal (`confidence_below_floor`) in the receipt. Every input signal
//! therefore leaves exactly one entry, and the counts reconcile.
//!
//! The module is std-only and I/O-free, so it compiles and tests on its own.
//! The crate can wire it in with `pub mod watchdog_proposals;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-watchdog-proposals/1";

/// The only way reporting can fail: the input was not well-formed.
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

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result alias used by this module.
pub type Result<T> = std::result::Result<T, Error>;

/// A small JSON-shaped value so a receipt can be rendered without a JSON
/// crate. Maps to `serde_json::Value` at the crate edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON unsigned integer.
    Num(u64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// Look up a field by key on an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow the string of a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow the items of an array value.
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

/// A signal observation, with confidence in milli-units (0..=1000).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Signal {
    id: String,
    kind: String,
    confidence: u64,
}

/// A judgement about an earlier proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Accepted,
    Dismissed,
}

/// The caller's thresholds. No threshold is baked into this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Policy {
    min_confidence: u64,
    min_precision: u64,
    futility_streak: u64,
}

fn object<'a>(value: &'a Value, what: &str) -> Result<&'a Vec<(String, Value)>> {
    match value {
        Value::Obj(fields) => Ok(fields),
        _ => Err(Error::new(format!("{what} must be an object"))),
    }
}

fn array<'a>(value: &'a Value, what: &str) -> Result<&'a [Value]> {
    value
        .as_arr()
        .ok_or_else(|| Error::new(format!("{what} must be an array")))
}

fn nonzero_string(value: &Value, what: &str) -> Result<String> {
    match value.as_str() {
        Some(text) if !text.is_empty() => Ok(text.to_owned()),
        _ => Err(Error::new(format!("{what} must be a non-empty string"))),
    }
}

fn milli_until(value: &Value, what: &str) -> Result<u64> {
    match value {
        Value::Num(n) if *n <= 1000 => Ok(*n),
        _ => Err(Error::new(format!("{what} must be an integer in 0..=1000"))),
    }
}

fn parse_policy(value: &Value) -> Result<Policy> {
    let fields = object(value, "policy")?;
    let get = |key: &str| {
        fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .ok_or_else(|| Error::new(format!("policy is missing \"{key}\"")))
    };
    Ok(Policy {
        min_confidence: milli_until(get("min_confidence")?, "policy.min_confidence")?,
        min_precision: milli_until(get("min_precision")?, "policy.min_precision")?,
        futility_streak: {
            let streak = milli_until(get("futility_streak")?, "policy.futility_streak")?;
            if streak == 0 {
                return Err(Error::new("policy.futility_streak must be an integer >= 1"));
            }
            streak
        },
    })
}

fn parse_signals(value: &Value) -> Result<Vec<Signal>> {
    let mut signals = Vec::new();
    for (index, item) in array(value, "signals")?.iter().enumerate() {
        let what = format!("signals[{index}]");
        let id = nonzero_string(
            item.get("id")
                .ok_or_else(|| Error::new(format!("{what} is missing \"id\"")))?,
            &format!("{what}.id"),
        )?;
        let kind = nonzero_string(
            item.get("kind")
                .ok_or_else(|| Error::new(format!("{what} is missing \"kind\"")))?,
            &format!("{what}.kind"),
        )?;
        let confidence = milli_until(
            item.get("confidence")
                .ok_or_else(|| Error::new(format!("{what} is missing \"confidence\"")))?,
            &format!("{what}.confidence"),
        )?;
        if signals.iter().any(|seen: &Signal| seen.id == id) {
            return Err(Error::new(format!("duplicate signal id: {id}")));
        }
        signals.push(Signal {
            id,
            kind,
            confidence,
        });
    }
    Ok(signals)
}

fn parse_decisions(value: &Value) -> Result<Vec<Outcome>> {
    let mut outcomes = Vec::new();
    for (index, item) in array(value, "decisions")?.iter().enumerate() {
        let what = format!("decisions[{index}]");
        let id = item
            .get("id")
            .ok_or_else(|| Error::new(format!("{what} is missing \"id\"")))
            .and_then(|v| nonzero_string(v, &format!("{what}.id")))?;
        if id.is_empty() {
            return Err(Error::new(format!("{what}.id must not be empty")));
        }
        let outcome = match item
            .get("outcome")
            .ok_or_else(|| Error::new(format!("{what} is missing \"outcome\"")))?
            .as_str()
        {
            Some("accepted") => Outcome::Accepted,
            Some("dismissed") => Outcome::Dismissed,
            _ => {
                return Err(Error::new(format!(
                    "{what}.outcome must be \"accepted\" or \"dismissed\""
                )));
            }
        };
        outcomes.push(outcome);
    }
    Ok(outcomes)
}

/// Fold one batch of signals and decisions into the proposals-feed receipt.
///
/// `input` must be an object with `signals` and `decisions` arrays and a
/// `policy` object carrying `min_confidence`, `min_precision` and
/// `futility_streak`. All thresholds are supplied by the caller; precision
/// and confidence are integer milli-units. A malformed input is an error,
/// never a receipt that reads as a pass.
pub fn run(input: &Value) -> Result<Value> {
    object(input, "input")?;
    let signals = parse_signals(
        input
            .get("signals")
            .ok_or_else(|| Error::new("input is missing \"signals\""))?,
    )?;
    let decisions = parse_decisions(
        input
            .get("decisions")
            .ok_or_else(|| Error::new("input is missing \"decisions\""))?,
    )?;
    let policy = parse_policy(
        input
            .get("policy")
            .ok_or_else(|| Error::new("input is missing \"policy\""))?,
    )?;

    let mut proposals: Vec<Value> = Vec::new();
    let mut refusals: Vec<Value> = Vec::new();
    for signal in &signals {
        if signal.confidence >= policy.min_confidence {
            proposals.push(Value::Obj(vec![
                ("id".to_owned(), Value::Str(signal.id.clone())),
                ("kind".to_owned(), Value::Str(signal.kind.clone())),
                ("confidence".to_owned(), Value::Num(signal.confidence)),
                ("state".to_owned(), Value::Str("proposed".to_owned())),
            ]));
        } else {
            refusals.push(Value::Obj(vec![
                ("id".to_owned(), Value::Str(signal.id.clone())),
                ("kind".to_owned(), Value::Str(signal.kind.clone())),
                ("confidence".to_owned(), Value::Num(signal.confidence)),
                (
                    "reason".to_owned(),
                    Value::Str("confidence_below_floor".to_owned()),
                ),
            ]));
        }
    }

    let accepted = decisions
        .iter()
        .filter(|outcome| **outcome == Outcome::Accepted)
        .count() as u64;
    let dismissed = decisions.len() as u64 - accepted;
    let total_decisions = decisions.len() as u64;

    let precision = if total_decisions == 0 {
        None
    } else {
        Some(accepted * 1000 / total_decisions)
    };
    let precision_met = precision.map(|value| value >= policy.min_precision);

    let mut trailing_dismissals = 0u64;
    for outcome in decisions.iter().rev() {
        if *outcome == Outcome::Dismissed {
            trailing_dismissals += 1;
        } else {
            break;
        }
    }
    let streak_reached = trailing_dismissals >= policy.futility_streak;
    let enough_decisions = total_decisions >= policy.futility_streak;
    let below_bar = precision_met == Some(false);
    let suspend_suggested = streak_reached || (enough_decisions && below_bar);

    let (status, reason) = if signals.is_empty() && decisions.is_empty() {
        (
            "empty",
            "no signals or decisions supplied; no watchdog state can be claimed".to_owned(),
        )
    } else if streak_reached {
        (
            "suspend_suggested",
            "dismissal streak reached the caller's futility threshold".to_owned(),
        )
    } else if enough_decisions && below_bar {
        (
            "suspend_suggested",
            "decided precision is below the caller's bar".to_owned(),
        )
    } else {
        (
            "active",
            "signals fed and no futility condition observed".to_owned(),
        )
    };

    let proposed_count = proposals.len() as u64;
    let refused_count = refusals.len() as u64;
    let counts_reconcile = proposed_count + refused_count == signals.len() as u64
        && accepted + dismissed == total_decisions;

    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("status".to_owned(), Value::Str(status.to_owned())),
        (
            "suspend_suggested".to_owned(),
            Value::Bool(suspend_suggested),
        ),
        (
            "precision".to_owned(),
            precision.map_or(Value::Null, Value::Num),
        ),
        (
            "precision_met".to_owned(),
            precision_met.map_or(Value::Null, Value::Bool),
        ),
        ("proposals".to_owned(), Value::Arr(proposals)),
        ("refusals".to_owned(), Value::Arr(refusals)),
        (
            "counts".to_owned(),
            Value::Obj(vec![
                ("signals".to_owned(), Value::Num(signals.len() as u64)),
                ("proposed".to_owned(), Value::Num(proposed_count)),
                ("refused".to_owned(), Value::Num(refused_count)),
                ("decisions".to_owned(), Value::Num(total_decisions)),
                ("accepted".to_owned(), Value::Num(accepted)),
                ("dismissed".to_owned(), Value::Num(dismissed)),
            ]),
        ),
        ("reason".to_owned(), Value::Str(reason)),
        (
            "invariant".to_owned(),
            Value::Obj(vec![
                ("counts_reconcile".to_owned(), Value::Bool(counts_reconcile)),
                ("propose_only".to_owned(), Value::Bool(true)),
            ]),
        ),
    ]))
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
