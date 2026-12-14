//! Wave-6 F117 — sync v2 decision kernel as a bounded, I/O-free replay.
//!
//! This is a model of the *decision* half of sync v2, not the transport: it
//! reads no filesystem, network, key store, or database. A caller supplies a
//! start state (head pointer, quota remaining, open reservations) and an
//! ordered event list; the kernel replays reservations, commits with
//! quota-in-transaction, head-pointer advances, orphan repair, and purge.
//!
//! Every event leaves exactly one decision — applied or refused by name — so
//! `applied + refused == total` holds. A refusal is atomic: a stale head or an
//! insufficient quota leaves both the head pointer and the quota untouched.
//! This is the seam a concurrent-writer and repair fixture can drive offline;
//! it does not claim that a real upload or a real transaction has occurred.

use std::fmt::Write as _;

/// Schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-sync-v2/1";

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

/// A small JSON-shaped value so a receipt can be rendered without a crate.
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
    /// Look up a field by key on an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        if let Value::Obj(fields) = self {
            fields.iter().find(|(name, _)| name == key).map(|(_, v)| v)
        } else {
            None
        }
    }

    /// Borrow the string of a string value.
    pub fn as_str(&self) -> Option<&str> {
        if let Value::Str(text) = self {
            Some(text)
        } else {
            None
        }
    }

    /// Borrow the items of an array value.
    pub fn as_arr(&self) -> Option<&[Value]> {
        if let Value::Arr(items) = self {
            Some(items)
        } else {
            None
        }
    }

    /// Render this value as compact, canonical JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

#[derive(Debug, Clone)]
struct Reservation {
    device: String,
    revision: u64,
    open: bool,
}

#[derive(Debug, Clone)]
struct State {
    head: u64,
    quota_remaining: u64,
    reservations: Vec<Reservation>,
}

fn num(value: &Value, key: &str) -> u64 {
    match value.get(key) {
        Some(Value::Num(n)) => *n,
        _ => 0,
    }
}

fn parse_state(value: &Value) -> Result<State> {
    let reservations = match value.get("reservations") {
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(Reservation {
                    device: item
                        .get("device")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    revision: num(item, "revision"),
                    open: matches!(item.get("open"), Some(Value::Bool(true))),
                });
            }
            out
        }
        Some(_) => return Err(Error::new("state.reservations must be an array")),
        None => Vec::new(),
    };
    Ok(State {
        head: num(value, "head"),
        quota_remaining: num(value, "quota_remaining"),
        reservations,
    })
}

fn decision(index: usize, op: &str, outcome: &str, detail: &str) -> Value {
    Value::Obj(vec![
        ("index".to_owned(), Value::Num(index as u64)),
        ("op".to_owned(), Value::Str(op.to_owned())),
        ("outcome".to_owned(), Value::Str(outcome.to_owned())),
        ("detail".to_owned(), Value::Str(detail.to_owned())),
    ])
}

/// Replay an ordered sync-v2 event list over a supplied start state.
///
/// Each event yields one named decision. Refusals are atomic and never move
/// the head pointer or the quota. The receipt reconciles every event.
pub fn run(input: &Value) -> Result<Value> {
    let events = input
        .get("events")
        .and_then(Value::as_arr)
        .ok_or_else(|| Error::new("input must carry an \"events\" array"))?;
    let state_value = input
        .get("state")
        .ok_or_else(|| Error::new("input must carry a \"state\" object"))?;
    let mut state = parse_state(state_value)?;
    let start_head = state.head;

    let mut applied: Vec<Value> = Vec::new();
    let mut refused: Vec<Value> = Vec::new();

    for (index, event) in events.iter().enumerate() {
        let op = event.get("op").and_then(Value::as_str).unwrap_or("");
        let device = event.get("device").and_then(Value::as_str).unwrap_or("");
        let revision = num(event, "revision");

        match op {
            "reserve" => {
                if device.is_empty() || revision == 0 {
                    refused.push(decision(index, op, "refused", "malformed_reservation"));
                } else if state
                    .reservations
                    .iter()
                    .any(|r| r.open && r.revision == revision && r.device != device)
                {
                    refused.push(decision(index, op, "refused", "concurrent_reservation"));
                } else if state
                    .reservations
                    .iter()
                    .any(|r| r.open && r.revision == revision && r.device == device)
                {
                    refused.push(decision(index, op, "refused", "duplicate_reservation"));
                } else {
                    state.reservations.push(Reservation {
                        device: device.to_owned(),
                        revision,
                        open: true,
                    });
                    applied.push(decision(index, op, "applied", "reserved"));
                }
            }
            "commit" => {
                let held = state
                    .reservations
                    .iter()
                    .position(|r| r.open && r.device == device && r.revision == revision);
                match held {
                    None => refused.push(decision(index, op, "refused", "no_reservation")),
                    Some(position) => {
                        if let Some(Value::Num(base)) = event.get("base_head") {
                            if *base != state.head {
                                refused.push(decision(index, op, "refused", "stale_head"));
                                continue;
                            }
                        }
                        let cost = num(event, "quota_cost");
                        if cost > state.quota_remaining {
                            refused.push(decision(index, op, "refused", "quota_exceeded"));
                            continue;
                        }
                        state.reservations[position].open = false;
                        state.head = revision;
                        state.quota_remaining -= cost;
                        applied.push(decision(index, op, "applied", "committed"));
                    }
                }
            }
            "repair" => {
                let mut repaired = 0u64;
                for reservation in state.reservations.iter_mut() {
                    if reservation.open && reservation.revision <= state.head {
                        reservation.open = false;
                        repaired += 1;
                    }
                }
                applied.push(decision(
                    index,
                    op,
                    "applied",
                    if repaired == 0 {
                        "no_orphans"
                    } else {
                        "orphans_closed"
                    },
                ));
            }
            "purge" => {
                let before = num(event, "before_revision");
                let prior = state.reservations.len();
                state.reservations.retain(|r| r.revision >= before);
                applied.push(decision(
                    index,
                    op,
                    "applied",
                    if prior == state.reservations.len() {
                        "nothing_to_purge"
                    } else {
                        "stale_reservations_purged"
                    },
                ));
            }
            other => refused.push(decision(index, other, "refused", "unknown_op")),
        }
    }

    let total = events.len() as u64;
    let applied_count = applied.len() as u64;
    let refused_count = refused.len() as u64;
    let status = if events.is_empty() {
        "empty"
    } else {
        "replayed"
    };

    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("status".to_owned(), Value::Str(status.to_owned())),
        ("head".to_owned(), Value::Num(state.head)),
        (
            "quota_remaining".to_owned(),
            Value::Num(state.quota_remaining),
        ),
        ("applied".to_owned(), Value::Arr(applied)),
        ("refused".to_owned(), Value::Arr(refused)),
        (
            "counts".to_owned(),
            Value::Obj(vec![
                ("total".to_owned(), Value::Num(total)),
                ("applied".to_owned(), Value::Num(applied_count)),
                ("refused".to_owned(), Value::Num(refused_count)),
            ]),
        ),
        (
            "invariant".to_owned(),
            Value::Obj(vec![
                (
                    "counts_reconcile".to_owned(),
                    Value::Bool(applied_count + refused_count == total),
                ),
                (
                    "head_monotonic".to_owned(),
                    Value::Bool(state.head >= start_head),
                ),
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
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
