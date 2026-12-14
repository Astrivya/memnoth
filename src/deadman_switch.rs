//! Wave-6 F69 — Key inheritance and the dead-man switch as a bounded,
//! I/O-free core.
//!
//! The proof gate for this item is that the timer alone never releases, with
//! replay and expiry behaviour made checkable. This module does exactly that
//! much: a switch names a deadline and the heirs who may claim a key after
//! it, and [`run`] emits an auditable receipt. Release is a conjunction — the
//! deadline must have been reached *and* an heir must have acted, *and* at
//! least one heir must be named. A missed heartbeat, a long trip and a dead
//! machine all look the same to the timer, and none of them hands a key to
//! whoever happens to notice first.
//!
//! A heartbeat is how the owner postpones the moment: each one records
//! liveness and pushes the deadline out by [`HEARTBEAT_EXTEND_MS`]. Replaying
//! the same check gives the same receipt: the module reads no clock and keeps
//! no state between calls.
//!
//! # Standalone
//!
//! Std-only so it compiles with plain `rustc` and its receipt tests run with
//! `rustc --test`. `Value` is a small JSON-shaped enum that maps to
//! `serde_json::Value` at the crate edge. Caller state is never mutated and
//! no file, clock or network is read; `now_ms` arrives on the call.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-deadman-switch/1";

/// How far one heartbeat pushes the deadline out: thirty days, in
/// milliseconds.
pub const HEARTBEAT_EXTEND_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// Release allowed: deadline reached and an heir acted.
pub const REASON_HEIR_AFTER_DEADLINE: &str = "heir_after_deadline";
/// Deadline reached but no heir acted: the timer alone releases nothing.
pub const REASON_TIMER_ALONE_NEVER_RELEASES: &str = "timer_alone_never_releases";
/// Deadline not yet reached.
pub const REASON_DEADLINE_NOT_REACHED: &str = "deadline_not_reached";
/// No heir is named, so nothing can ever be claimed.
pub const REASON_NO_HEIRS: &str = "no_heirs";
/// A heartbeat was recorded and the deadline extended.
pub const REASON_HEARTBEAT_RECORDED: &str = "heartbeat_recorded";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// A dead-man switch over a key: who may claim it, and from when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switch {
    /// Earliest instant, in milliseconds, at which an heir may claim.
    /// Reaching it never releases anything on its own.
    pub deadline_ms: u64,
    /// Identifiers of the heirs entitled to claim after the deadline.
    pub heirs: Vec<String>,
    /// How many heartbeats the owner has recorded.
    pub heartbeats: u64,
}

impl Switch {
    /// Read a switch from a JSON object. `deadline_ms` is required; `heirs`
    /// and `heartbeats` default to empty and zero, but a present field with
    /// the wrong type is an error, not a silent default.
    fn from_value(value: &Value) -> Result<Self> {
        let deadline_ms = get(value, "deadline_ms")
            .and_then(as_num)
            .ok_or_else(|| "switch.deadline_ms must be an unsigned integer".to_owned())?;
        let heirs = match get(value, "heirs") {
            None => Vec::new(),
            Some(Value::Arr(rows)) => rows
                .iter()
                .map(|row| match row {
                    Value::Str(heir) => Ok(heir.clone()),
                    _ => Err("switch.heirs entries must be strings".to_owned()),
                })
                .collect::<Result<Vec<_>>>()?,
            Some(_) => return Err("switch.heirs must be an array".to_owned()),
        };
        let heartbeats = match get(value, "heartbeats") {
            None => 0,
            Some(row) => as_num(row)
                .ok_or_else(|| "switch.heartbeats must be an unsigned integer".to_owned())?,
        };
        Ok(Self {
            deadline_ms,
            heirs,
            heartbeats,
        })
    }
}

/// Whether the key under `s` may be released at `now_ms`.
///
/// All three halves of the rule must hold: the deadline must have been
/// reached, an heir must have acted, and a heir must exist. The timer alone
/// is never enough.
pub fn may_release(s: &Switch, now_ms: u64, released_by_heir: bool) -> bool {
    released_by_heir && now_ms >= s.deadline_ms && !s.heirs.is_empty()
}

/// Record a heartbeat from the owner: count it and extend the deadline.
pub fn heartbeat(s: &mut Switch) {
    s.heartbeats = s.heartbeats.saturating_add(1);
    s.deadline_ms = s.deadline_ms.saturating_add(HEARTBEAT_EXTEND_MS);
}

/// Stable reason code and human reason for a verdict, so a refusal always
/// says which half of the rule failed.
fn verdict(s: &Switch, now_ms: u64, released_by_heir: bool) -> (&'static str, String) {
    if s.heirs.is_empty() {
        (
            REASON_NO_HEIRS,
            "no heir is named; the key cannot be released to anyone".to_owned(),
        )
    } else if may_release(s, now_ms, released_by_heir) {
        (
            REASON_HEIR_AFTER_DEADLINE,
            format!(
                "deadline {} reached at {} and an heir acted; release allowed",
                s.deadline_ms, now_ms
            ),
        )
    } else if now_ms >= s.deadline_ms {
        (
            REASON_TIMER_ALONE_NEVER_RELEASES,
            format!(
                "deadline {} reached at {} but no heir acted; the timer alone never releases",
                s.deadline_ms, now_ms
            ),
        )
    } else {
        (
            REASON_DEADLINE_NOT_REACHED,
            format!(
                "deadline {} not reached at {}; release refused",
                s.deadline_ms, now_ms
            ),
        )
    }
}

fn receipt_fields(
    switch: &Switch,
    now_ms: u64,
    released_by_heir: bool,
    op: &str,
    reason_code: &str,
    reason: String,
    previous_deadline_ms: Option<u64>,
) -> Value {
    let mut fields = vec![
        field("schema", s(SCHEMA)),
        field("op", s(op)),
        field(
            "may_release",
            Value::Bool(may_release(switch, now_ms, released_by_heir)),
        ),
        field("released_by_heir", Value::Bool(released_by_heir)),
        field("now_ms", num(now_ms)),
        field("deadline_ms", num(switch.deadline_ms)),
        field(
            "deadline_reached",
            Value::Bool(now_ms >= switch.deadline_ms),
        ),
        field("heir_count", num(switch.heirs.len() as u64)),
        field(
            "heirs",
            Value::Arr(switch.heirs.iter().map(|heir| s(heir)).collect()),
        ),
        field("heartbeats", num(switch.heartbeats)),
        field("heartbeat_extend_ms", num(HEARTBEAT_EXTEND_MS)),
        field("reason_code", s(reason_code)),
        field("reason", s(&reason)),
    ];
    if let Some(previous) = previous_deadline_ms {
        fields.push(field("previous_deadline_ms", num(previous)));
    }
    Value::Obj(fields)
}

/// Read the switch from a nested `switch` object or from fields flat at the
/// top level.
fn switch_from(args: &Value) -> Result<Switch> {
    Switch::from_value(get(args, "switch").unwrap_or(args))
}

/// Build the `mn-deadman-switch/1` receipt for one call.
///
/// Accepted shapes share a switch (`{"switch": {...}}` or the switch fields
/// flat at the top level):
///
/// * `{"op": "check", "now_ms": ..., "released_by_heir": bool, ...}` — the
///   default op; emits the release receipt. `released_by_heir` defaults to
///   `false`, so an omitted heir action can never release by accident;
/// * `{"op": "heartbeat", ...}` — records one heartbeat, extending the
///   deadline by [`HEARTBEAT_EXTEND_MS`], and emits the updated switch.
///
/// An unknown op or a missing `now_ms` on a check is an error and emits no
/// receipt. An empty heir list is reported honestly as `no_heirs` with
/// `may_release: false`.
pub fn run(args: &Value) -> Result<Value> {
    let op = match get(args, "op") {
        None | Some(Value::Null) => "check".to_owned(),
        Some(Value::Str(op)) => op.clone(),
        Some(_) => return Err("deadman-switch.run 'op' must be a string".to_owned()),
    };
    let mut switch = switch_from(args)?;
    match op.as_str() {
        "check" => {
            let now_ms = get(args, "now_ms")
                .and_then(as_num)
                .ok_or_else(|| "missing 'now_ms' unsigned integer".to_owned())?;
            let released_by_heir = get(args, "released_by_heir")
                .and_then(as_bool)
                .unwrap_or(false);
            let (reason_code, reason) = verdict(&switch, now_ms, released_by_heir);
            Ok(receipt_fields(
                &switch,
                now_ms,
                released_by_heir,
                "check",
                reason_code,
                reason,
                None,
            ))
        }
        "heartbeat" => {
            let before = switch.deadline_ms;
            heartbeat(&mut switch);
            let now_ms = get(args, "now_ms").and_then(as_num).unwrap_or(0);
            let released_by_heir = get(args, "released_by_heir")
                .and_then(as_bool)
                .unwrap_or(false);
            Ok(receipt_fields(
                &switch,
                now_ms,
                released_by_heir,
                "heartbeat",
                REASON_HEARTBEAT_RECORDED,
                format!(
                    "heartbeat {} recorded; deadline extended from {} to {}",
                    switch.heartbeats, before, switch.deadline_ms
                ),
                Some(before),
            ))
        }
        other => Err(format!("unknown deadman-switch op '{other}'")),
    }
}

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// String and unsigned-number shorthands for receipt construction.
fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn num(value: u64) -> Value {
    Value::Num(value)
}

/// Read an object field by name.
fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

fn as_num(value: &Value) -> Option<u64> {
    match value {
        Value::Num(number) => Some(*number),
        _ => None,
    }
}

fn as_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(flag) => Some(*flag),
        _ => None,
    }
}

/// A small JSON-shaped value so a receipt can be rendered without a JSON
/// crate. Maps to `serde_json::Value` at the crate edge.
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
    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(number) => {
            use std::fmt::Write as _;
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
            c if c < '\u{20}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}
