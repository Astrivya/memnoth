//! Wave-6 MC-59 — sync failure-recovery idempotency core.
//!
//! A sync call can fail ambiguously: the request may have been applied
//! before the failure reached the caller, so retrying it blindly can
//! apply the same call twice. [`decide`] is the guard. Its first check
//! is the `call_id`: an id already in `seen` is `AlreadyApplied` and is
//! never executed again, whatever timings the repeat carries.
//!
//! The two timeouts are kept separate because they mean different
//! things. A connect that runs over its limit never established a
//! connection, so nothing was applied and the same call may be retried
//! ([`Decision::RetryConnect`]). An idle stall means a connection was
//! up and then stopped making progress; that ambiguity is surfaced to
//! the caller ([`Decision::SurfaceTimeout`]) instead of being retried
//! automatically, and it is not recorded as applied — recording it
//! would turn every later retry into a false `AlreadyApplied`.
//!
//! Only the execute path records the `call_id`, and it records it
//! before the caller runs the call, so a retry after an ambiguous
//! failure finds the id already seen.
//!
//! This module is deliberately std-only so it can be compiled and
//! tested on its own; the crate wires it in with
//! `pub mod failure_recovery;` in `lib.rs`. It performs no I/O:
//! [`decide`] mutates only the caller's `seen` list, and [`run`] only
//! classifies one wire-shaped attempt and returns a receipt.

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-failure-recovery/1";

/// One sync attempt, as measured by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    /// The idempotency key of the call. A call whose id is already in
    /// the seen list must never execute again.
    pub call_id: String,
    /// Time spent establishing the connection, in milliseconds.
    pub connect_ms: u64,
    /// Time the established connection then sat idle, in milliseconds.
    pub idle_ms: u64,
    /// The largest connect time accepted before the attempt is a
    /// connect timeout. Equal to the limit is not over it.
    pub connect_limit_ms: u64,
    /// The largest idle time accepted before the attempt is an idle
    /// timeout. Equal to the limit is not over it.
    pub idle_limit_ms: u64,
}

impl Attempt {
    /// Whether the connect phase ran over its limit.
    pub fn connect_over_limit(&self) -> bool {
        self.connect_ms > self.connect_limit_ms
    }

    /// Whether the idle phase ran over its limit.
    pub fn idle_over_limit(&self) -> bool {
        self.idle_ms > self.idle_limit_ms
    }
}

/// What the caller may do about one attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// The `call_id` is already seen: the call was applied before, so
    /// it must not execute again.
    AlreadyApplied,
    /// The connect phase ran over its limit before any connection was
    /// established. Nothing was applied; retry the same call.
    RetryConnect,
    /// The idle phase ran over its limit. Surface the timeout to the
    /// caller; do not retry automatically and do not record the call
    /// as applied.
    SurfaceTimeout,
    /// Nothing seen before and both phases within their limits: run
    /// the call. The `call_id` is recorded as seen.
    Execute,
}

impl Decision {
    /// The canonical wire name of this decision.
    pub fn name(self) -> &'static str {
        match self {
            Decision::AlreadyApplied => "AlreadyApplied",
            Decision::RetryConnect => "RetryConnect",
            Decision::SurfaceTimeout => "SurfaceTimeout",
            Decision::Execute => "Execute",
        }
    }

    /// Whether this decision runs the call.
    pub fn executed(self) -> bool {
        matches!(self, Decision::Execute)
    }
}

fn classify(seen: &mut Vec<String>, a: &Attempt) -> Decision {
    if seen.iter().any(|id| id == &a.call_id) {
        return Decision::AlreadyApplied;
    }
    if a.connect_over_limit() {
        return Decision::RetryConnect;
    }
    if a.idle_over_limit() {
        return Decision::SurfaceTimeout;
    }
    seen.push(a.call_id.clone());
    Decision::Execute
}

/// Decide one attempt against the ids already applied.
///
/// A `call_id` already in `seen` yields `AlreadyApplied` and changes
/// nothing — the duplicate is never re-executed and never recorded a
/// second time. Otherwise a connect over its limit yields
/// `RetryConnect` and an idle over its limit yields `SurfaceTimeout`,
/// neither of which records the id. Only an attempt within both
/// limits yields `Execute`, and only then is the `call_id` pushed
/// onto `seen`.
///
/// The verdict is returned as a [`Value::Str`] holding the
/// [`Decision::name`] wire word.
pub fn decide(seen: &mut Vec<String>, a: &Attempt) -> Value {
    Value::Str(classify(seen, a).name().to_string())
}

/// A small JSON-shaped value so the receipt needs no JSON crate.
/// Maps to `serde_json::Value` at the crate edge.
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
    /// Build an object from key/value pairs, preserving their order.
    pub fn obj<K: Into<String>>(pairs: impl IntoIterator<Item = (K, Value)>) -> Self {
        Self::Obj(
            pairs
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
        )
    }

    /// The field `key` of an object value; `None` for any other shape.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The string of a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The number of an unsigned-integer value.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// The boolean of a boolean value.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The items of an array value.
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

impl std::ops::Index<&str> for Value {
    type Output = Value;

    /// The field `key` of an object value, or null when it is absent. Lets a
    /// receipt be read as `receipt["decision"]` without unwrapping each field.
    fn index(&self, key: &str) -> &Value {
        static NULL: Value = Value::Null;
        self.get(key).unwrap_or(&NULL)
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
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Error returned when a [`run`] input cannot be read safely.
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

/// Read a required string field. Absent or wrongly typed is an error,
/// never a default.
fn required_str(input: &Value, field: &str) -> Result<String> {
    match input.get(field) {
        Some(Value::Str(value)) => Ok(value.clone()),
        Some(_) => Err(Error::new(format!("`{field}` must be a string"))),
        None => Err(Error::new(format!("`{field}` is required"))),
    }
}

/// Read a required unsigned-integer field.
fn required_u64(input: &Value, field: &str) -> Result<u64> {
    match input.get(field) {
        Some(Value::Num(value)) => Ok(*value),
        Some(_) => Err(Error::new(format!("`{field}` must be an unsigned integer"))),
        None => Err(Error::new(format!("`{field}` is required"))),
    }
}

/// Read the ids already applied; absent or null means nothing has
/// been applied yet. Any other shape is an error.
fn parse_seen(input: &Value) -> Result<Vec<String>> {
    match input.get("seen") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => {
            let mut seen = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Str(id) => seen.push(id.clone()),
                    _ => return Err(Error::new("`seen` must be an array of strings")),
                }
            }
            Ok(seen)
        }
        Some(_) => Err(Error::new("`seen` must be an array of strings")),
    }
}

/// Read the attempt to classify.
fn parse_attempt(input: &Value) -> Result<Attempt> {
    Ok(Attempt {
        call_id: required_str(input, "call_id")?,
        connect_ms: required_u64(input, "connect_ms")?,
        idle_ms: required_u64(input, "idle_ms")?,
        connect_limit_ms: required_u64(input, "connect_limit_ms")?,
        idle_limit_ms: required_u64(input, "idle_limit_ms")?,
    })
}

/// CLI-shaped entry point: classify one wire-shaped attempt and return
/// a receipt carrying the [`decide`] verdict.
///
/// Accepted fields are `call_id` (string, required), `connect_ms`,
/// `idle_ms`, `connect_limit_ms` and `idle_limit_ms` (unsigned
/// integers, required), and `seen` (array of strings, absent meaning
/// nothing applied yet). Wrongly typed fields are an error.
///
/// The receipt always carries `schema`, `call_id`, `decision` (one of
/// the [`Decision::name`] wire words), `executed`, `duplicate`,
/// `retry_connect`, `surface_timeout`, `recorded` (true only when
/// this decision appended the `call_id` to the seen list, i.e. only
/// on `Execute`), the four timing fields, `connect_over_limit`,
/// `idle_over_limit`, and `seen` — the seen list after the decision,
/// so a receipt proves whether the id was recorded.
pub fn run(input: &Value) -> Result<Value> {
    if !matches!(input, Value::Obj(_)) {
        return Err(Error::new("a failure-recovery call needs a JSON object"));
    }
    let attempt = parse_attempt(input)?;
    let mut seen = parse_seen(input)?;
    let decision = classify(&mut seen, &attempt);
    let executed = decision.executed();

    Ok(Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("call_id", Value::Str(attempt.call_id.clone())),
        ("decision", Value::Str(decision.name().to_string())),
        ("executed", Value::Bool(executed)),
        (
            "duplicate",
            Value::Bool(decision == Decision::AlreadyApplied),
        ),
        (
            "retry_connect",
            Value::Bool(decision == Decision::RetryConnect),
        ),
        (
            "surface_timeout",
            Value::Bool(decision == Decision::SurfaceTimeout),
        ),
        ("recorded", Value::Bool(executed)),
        ("connect_ms", Value::Num(attempt.connect_ms)),
        ("idle_ms", Value::Num(attempt.idle_ms)),
        ("connect_limit_ms", Value::Num(attempt.connect_limit_ms)),
        ("idle_limit_ms", Value::Num(attempt.idle_limit_ms)),
        (
            "connect_over_limit",
            Value::Bool(attempt.connect_over_limit()),
        ),
        ("idle_over_limit", Value::Bool(attempt.idle_over_limit())),
        (
            "seen",
            Value::Arr(seen.into_iter().map(Value::Str).collect()),
        ),
    ]))
}
