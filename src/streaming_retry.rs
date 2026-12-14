//! Wave-6 HA-28 — streaming-resilience retry core (pre-first-delta retry only).
//!
//! A streaming turn can fail in two places with very different retry
//! safety. Before the first delta is emitted, nothing has reached the
//! user, so restarting the stream cannot duplicate anything. After the
//! first delta, a restart would emit a second stream on top of the one
//! already seen. [`decide`] encodes exactly that line: a retry is
//! permitted only for a failure that happened before any delta, and
//! only while the retry budget lasts. An authentication failure is
//! never retried either — repeating the same credentials cannot fix
//! them, so it is surfaced for the caller to re-authenticate explicitly.
//!
//! The post-delta rule is a stop-ship invariant: once a delta has been
//! emitted the original error is surfaced unchanged and no restart is
//! permitted, at any retry count.
//!
//! This module is deliberately std-only so it can be compiled and tested
//! on its own; the crate wires it in with `mod streaming_retry;` in
//! `lib.rs`. It opens no stream and performs no I/O: [`run`] only
//! classifies a reported attempt and returns a receipt.

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-streaming-retry/1";

/// Maximum number of retries permitted for one stream, all of them
/// before the first delta.
pub const MAX_RETRIES: u32 = 3;

/// How one streaming attempt ended, as classified by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    /// The connection could not be established; no delta was emitted.
    ConnectError,
    /// Authentication failed; no delta was emitted.
    AuthError,
    /// The stream failed before its first delta was emitted.
    PreDeltaError,
    /// The stream failed after its first delta was emitted.
    PostDeltaError,
    /// The stream completed.
    Success,
}

impl Attempt {
    /// The canonical wire name of this attempt.
    pub fn name(self) -> &'static str {
        match self {
            Attempt::ConnectError => "connect_error",
            Attempt::AuthError => "auth_error",
            Attempt::PreDeltaError => "pre_delta_error",
            Attempt::PostDeltaError => "post_delta_error",
            Attempt::Success => "success",
        }
    }

    /// The attempt named by a wire string, or `None` for any other name:
    /// an unrecognised outcome is never guessed into a retryable class.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "connect_error" => Some(Attempt::ConnectError),
            "auth_error" => Some(Attempt::AuthError),
            "pre_delta_error" => Some(Attempt::PreDeltaError),
            "post_delta_error" => Some(Attempt::PostDeltaError),
            "success" => Some(Attempt::Success),
            _ => None,
        }
    }

    /// Whether this attempt emitted a first delta. By definition only a
    /// post-delta failure has; every other outcome happened with the
    /// user still seeing nothing.
    pub fn first_delta_emitted(self) -> bool {
        matches!(self, Attempt::PostDeltaError)
    }

    /// The error a caller that supplies none is assumed to be surfacing.
    /// `Success` carries no error.
    fn default_error(self) -> Option<&'static str> {
        match self {
            Attempt::ConnectError => Some("connect error"),
            Attempt::AuthError => Some("authentication error"),
            Attempt::PreDeltaError => Some("error before first delta"),
            Attempt::PostDeltaError => Some("error after first delta"),
            Attempt::Success => None,
        }
    }
}

/// What the caller may do about a reported attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Restart the stream. Only ever returned before the first delta
    /// and only while the retry budget lasts.
    Retry,
    /// Stop and show the caller what happened: the original error for a
    /// failure, the result for a success. A restart is never permitted
    /// on this decision.
    Surface,
}

impl Decision {
    /// The canonical wire name of this decision.
    pub fn name(self) -> &'static str {
        match self {
            Decision::Retry => "retry",
            Decision::Surface => "surface",
        }
    }
}

/// Decide whether attempt may be retried after `retries_used` retries
/// have already been spent on this stream.
///
/// `Retry` is returned only for [`Attempt::ConnectError`] and
/// [`Attempt::PreDeltaError`] while `retries_used < MAX_RETRIES`.
/// [`Attempt::AuthError`] and [`Attempt::PostDeltaError`] are always
/// `Surface`, at every retry count, as is every attempt once the cap
/// is reached. `Success` is always `Surface`.
pub fn decide(attempt: &Attempt, retries_used: u32) -> Decision {
    match attempt {
        Attempt::ConnectError | Attempt::PreDeltaError if retries_used < MAX_RETRIES => {
            Decision::Retry
        }
        _ => Decision::Surface,
    }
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

/// Read the attempt to classify. Absent or wrongly typed is an error,
/// never a default: guessing the class of a failure could guess it
/// into the retryable set.
fn parse_attempt(input: &Value) -> Result<Attempt> {
    match input.get("attempt") {
        Some(Value::Str(name)) => Attempt::from_name(name)
            .ok_or_else(|| Error::new(format!("unknown `attempt` '{name}'"))),
        Some(_) => Err(Error::new("`attempt` must be a string")),
        None => Err(Error::new("`attempt` is required")),
    }
}

/// Read `retries_used`; absent or null means no retry has been spent.
fn parse_retries_used(input: &Value) -> Result<u32> {
    match input.get("retries_used") {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Num(n)) => {
            u32::try_from(*n).map_err(|_| Error::new("`retries_used` does not fit in a u32"))
        }
        Some(_) => Err(Error::new("`retries_used` must be an unsigned integer")),
    }
}

/// Read the optional caller-supplied error. A present non-string value
/// is an error rather than being silently replaced.
fn parse_error(input: &Value, attempt: Attempt) -> Result<Value> {
    match input.get("error") {
        Some(Value::Str(error)) if attempt != Attempt::Success => Ok(Value::Str(error.clone())),
        Some(Value::Str(_)) => Err(Error::new("a `success` attempt carries no `error`")),
        Some(_) => Err(Error::new("`error` must be a string")),
        None => Ok(attempt
            .default_error()
            .map_or(Value::Null, |error| Value::Str(error.to_owned()))),
    }
}

/// CLI-shaped entry point: classify one reported attempt and return a
/// receipt carrying the [`decide`] verdict.
///
/// Accepted fields are `attempt` (one of the [`Attempt::name`] wire
/// names, required), `retries_used` (absent meaning `0`), and `error`
/// (an optional string; a failure without one takes its canonical
/// default). Wrongly typed fields are an error.
///
/// The receipt always carries `schema`, `attempt`, `decision`
/// (`retry` or `surface`), `retryable`, `retries_used`, `max_retries`,
/// `retries_remaining`, `first_delta_emitted`, and `error` (the
/// original error verbatim, or null for a success). It also carries
/// `duplicate_stream: false`: this core opens no stream, so no outcome
/// of it — and in particular no post-delta outcome — can start a second
/// one. A `retry` decision instructs the caller to restart a stream
/// that has not emitted anything yet.
pub fn run(input: &Value) -> Result<Value> {
    if !matches!(input, Value::Obj(_)) {
        return Err(Error::new("a streaming-retry call needs a JSON object"));
    }
    let attempt = parse_attempt(input)?;
    let retries_used = parse_retries_used(input)?;
    let error = parse_error(input, attempt)?;
    let decision = decide(&attempt, retries_used);
    let retryable = decision == Decision::Retry;

    Ok(Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("attempt", Value::Str(attempt.name().to_string())),
        ("decision", Value::Str(decision.name().to_string())),
        ("retryable", Value::Bool(retryable)),
        ("retries_used", Value::Num(u64::from(retries_used))),
        ("max_retries", Value::Num(u64::from(MAX_RETRIES))),
        (
            "retries_remaining",
            Value::Num(u64::from(MAX_RETRIES.saturating_sub(retries_used))),
        ),
        (
            "first_delta_emitted",
            Value::Bool(attempt.first_delta_emitted()),
        ),
        ("error", error),
        ("duplicate_stream", Value::Bool(false)),
    ]))
}
