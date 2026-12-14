//! Wave-6 HA-18 steering interrupts: a steer raised while work is running is
//! applied at the next tool boundary, never by discarding the running
//! work now.
//!
//! Two things can arrive while the agent is busy, and neither may
//! interrupt the tool that is currently running:
//!
//! - a **steer** (a correction or an addition from the person) is queued
//!   in [`Queue::pending`] and handed over oldest-first when the next
//!   tool boundary is reached;
//! - a **mode change** is staged in [`Queue::staged`] and applied only
//!   at that same boundary, so the running turn keeps the mode it
//!   started with.
//!
//! [`Queue::enqueue_steer`] always queues: it never pops, clears or
//! otherwise touches the work in flight. [`Queue::at_boundary`] is the
//! only place a steer is delivered or a staged mode takes effect.
//! [`run`] turns one such exchange into a JSON receipt stating what was
//! delivered, what is still pending or staged, and which mode is in
//! effect — it discards nothing.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Schema tag for the receipt this module writes.
pub const SCHEMA: &str = "mn-steering/1";

/// Steer and mode requests raised while a turn is running.
///
/// `pending` holds steer messages oldest-first (index 0 is delivered
/// next). `staged` holds mode names raised while busy, oldest-first;
/// the last one staged is the one in effect after the next boundary.
/// `current_mode` is the mode the running work is actually under: it
/// changes only at a boundary, never when a mode is staged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Queue {
    /// Steer messages awaiting the next tool boundary, oldest first.
    pub pending: Vec<String>,
    /// Mode names staged while busy, oldest first. Not yet applied.
    pub staged: Vec<String>,
    /// The mode in effect for the running work. `None` until a mode is
    /// applied at a boundary (or set by the caller before a turn).
    pub current_mode: Option<String>,
}

impl Queue {
    /// An empty queue: nothing pending, nothing staged, no mode applied.
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue a steer raised while work is running.
    ///
    /// Always queues (a blank message queues nothing): the running work
    /// is never discarded, popped or reordered to make room, and the
    /// steer is not delivered here — delivery happens only at a tool
    /// boundary, via [`Queue::at_boundary`].
    pub fn enqueue_steer(&mut self, msg: &str) {
        let msg = msg.trim();
        if msg.is_empty() {
            return;
        }
        self.pending.push(msg.to_string());
    }

    /// Stage a mode requested while work is running.
    ///
    /// Staging is not applying: [`Queue::current_mode`] keeps naming the
    /// mode the running turn started under until the next boundary. A
    /// blank mode stages nothing. If several modes are staged before
    /// one boundary, they apply in order and the last one wins.
    pub fn stage_mode(&mut self, mode: &str) {
        let mode = mode.trim();
        if mode.is_empty() {
            return;
        }
        self.staged.push(mode.to_string());
    }

    /// The mode currently in effect, if any has been applied.
    pub fn applied_mode(&self) -> Option<&str> {
        self.current_mode.as_deref()
    }

    /// Reach a tool boundary: apply any staged mode, then deliver the
    /// oldest queued steer, if there is one.
    ///
    /// This is the only point at which a steer leaves the queue or a
    /// staged mode takes effect. A boundary with staged modes but no
    /// pending steer still applies the mode and returns `None`; a
    /// boundary with neither changes nothing.
    pub fn at_boundary(&mut self) -> Option<String> {
        if !self.staged.is_empty() {
            self.current_mode = self.staged.last().cloned();
            self.staged.clear();
        }
        if self.pending.is_empty() {
            None
        } else {
            Some(self.pending.remove(0))
        }
    }
}

/// What one steering exchange asks for, as a JSON object:
///
/// - `current_mode`: the mode in effect when the exchange starts.
///   Absent, null or blank means no mode is in effect yet.
/// - `pending`: array of steer messages raised while busy, in the
///   order they arrived. Absent or null means no steers.
/// - `staged`: array of mode names raised while busy, in the order
///   they were staged. Absent or null means no mode change.
/// - `boundary`: whether a tool boundary is reached in this exchange
///   (default false). Without one, every steer stays pending and every
///   staged mode stays staged.
///
/// The receipt reports the steer delivered at the boundary (the oldest
/// pending one), what remains pending and staged afterwards, and the
/// mode in effect after the exchange. `discarded` is always false: a
/// steer is never dropped to make room, and running work is never
/// thrown away mid-tool.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("a steering call needs a JSON object");
    }

    let boundary = match input.get("boundary") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => bail!("`boundary` must be a boolean"),
    };

    let mut queue = Queue {
        current_mode: optional_str(input, "current_mode")?
            .map(str::trim)
            .filter(|mode| !mode.is_empty())
            .map(str::to_string),
        ..Queue::default()
    };
    for msg in string_array(input, "pending")? {
        queue.enqueue_steer(&msg);
    }
    for mode in string_array(input, "staged")? {
        queue.stage_mode(&mode);
    }

    let delivered = if boundary { queue.at_boundary() } else { None };

    Ok(json!({
        "schema": SCHEMA,
        "boundary": boundary,
        "delivered": delivered,
        "pending_count": queue.pending.len(),
        "pending": queue.pending,
        "staged_count": queue.staged.len(),
        "staged": queue.staged,
        "current_mode": queue.current_mode,
        "applied_mode": queue.current_mode,
        "discarded": false,
        "reason": "a steer raised while busy is queued and delivered oldest-first \
                   at the next tool boundary; a mode raised while busy is staged \
                   and applied only at that boundary; nothing running is discarded",
    }))
}

/// An optional string field; null and absent both mean "not supplied".
fn optional_str<'a>(obj: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => bail!("`{key}` must be a string"),
    }
}

/// A string-array field; null and absent both mean "not supplied", and
/// a non-string entry fails the call rather than being coerced.
fn string_array(input: &Value, key: &str) -> Result<Vec<String>> {
    match input.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(entries)) => entries
            .iter()
            .map(|entry| match entry {
                Value::String(value) => Ok(value.clone()),
                _ => bail!("`{key}` entries must be strings"),
            })
            .collect(),
        Some(_) => bail!("`{key}` must be an array"),
    }
}
