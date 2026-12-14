//! Wave-6 HA-09 — frame scheduling: dirty-only draws with coalesced refresh.
//!
//! A renderer pays only for the regions that changed. [`Scheduler::mark`]
//! records a region as dirty, coalescing repeat marks so one frame draws
//! each region at most once. [`Scheduler::frame`] drains the pending set
//! in first-marked order and clears it, so a second frame with no new
//! marks is empty: a clean screen costs nothing to present.
//!
//! [`run`] wraps one frame in a JSON receipt: the regions drawn, how many
//! raw marks were coalesced away, and whether the frame was empty. An
//! empty frame is reported as empty — never dressed up as work done.
//!
//! # Standalone
//!
//! This module is std-only so it compiles with a plain `rustc` and its
//! receipt tests run with `rustc --test`. `Value` is a small JSON-shaped
//! enum that maps to `serde_json::Value` at the crate edge. The crate
//! wires it in with `pub mod frame_scheduling;` in `src/lib.rs`.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-frame-scheduling/1";

/// Pending dirty regions for one screen, in first-marked order.
///
/// `dirty` holds each region at most once between frames: repeat marks of
/// the same region coalesce into the single pending entry the first mark
/// created.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Scheduler {
    /// Regions marked dirty since the last frame, first-marked first.
    pub dirty: Vec<String>,
}

impl Scheduler {
    /// An empty scheduler: nothing pending, so the first frame draws none.
    pub fn new() -> Self {
        Self::default()
    }

    /// Mark `region` dirty for the next frame.
    ///
    /// A repeat mark of a region already pending is coalesced: the region
    /// keeps its first-marked position and is drawn once. An empty region
    /// name names nothing to draw and is ignored.
    pub fn mark(&mut self, region: &str) {
        if region.is_empty() || self.dirty.iter().any(|pending| pending == region) {
            return;
        }
        self.dirty.push(region.to_owned());
    }

    /// Draw one frame: return the dirty regions once, in first-marked
    /// order, and clear the pending set.
    ///
    /// The drain is total — after a frame the scheduler is clean, so a
    /// second frame with no intervening marks returns an empty vector.
    pub fn frame(&mut self) -> Vec<String> {
        std::mem::take(&mut self.dirty)
    }

    /// Whether nothing is pending for the next frame.
    pub fn is_clean(&self) -> bool {
        self.dirty.is_empty()
    }

    /// Regions still pending, first-marked first, without drawing them.
    pub fn pending(&self) -> &[String] {
        &self.dirty
    }
}

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// String, number and boolean shorthands for receipt construction.
fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn n(value: u64) -> Value {
    Value::Num(value)
}

fn b(value: bool) -> Value {
    Value::Bool(value)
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

/// The marks array of a run call: the `marks` field of an object (with
/// `dirty` and `regions` accepted as aliases), or a bare array of marks.
fn marks_of(args: &Value) -> Result<&[Value], Error> {
    match args {
        Value::Arr(marks) => Ok(marks),
        Value::Obj(_) => match get(args, "marks")
            .or_else(|| get(args, "dirty"))
            .or_else(|| get(args, "regions"))
        {
            Some(Value::Arr(marks)) => Ok(marks),
            Some(_) => Err(Error::new(
                "frame-scheduling.run needs 'marks' to be an array of region names",
            )),
            None => Err(Error::new(
                "frame-scheduling.run needs a 'marks' array of region names",
            )),
        },
        _ => Err(Error::new(
            "frame-scheduling.run needs an object with a 'marks' array",
        )),
    }
}

/// Build the frame receipt for one scheduling call.
///
/// `args` is an object with a `marks` array of region names (a bare array
/// of names is also accepted). Every mark is applied to a fresh
/// [`Scheduler`] in order, duplicates coalescing, then one frame is
/// drawn. A missing field, a non-array `marks`, or a mark that is not a
/// non-empty string is an error — no receipt is emitted, so a bad call
/// cannot read as an empty successful frame. On success the receipt
/// carries the drawn regions, the raw mark count, how many marks were
/// coalesced away, and whether the frame was empty.
pub fn run(args: &Value) -> Result<Value, Error> {
    let marks = marks_of(args)?;
    let mut scheduler = Scheduler::new();
    for mark in marks {
        match mark {
            Value::Str(region) if !region.is_empty() => scheduler.mark(region),
            _ => {
                return Err(Error::new(
                    "frame-scheduling.run marks must be non-empty region name strings",
                ));
            }
        }
    }
    let drawn = scheduler.frame();
    let marked_count = marks.len() as u64;
    let drawn_count = drawn.len() as u64;

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field(
            "drawn",
            Value::Arr(drawn.iter().map(|region| s(region)).collect()),
        ),
        field("drawn_count", n(drawn_count)),
        field("marked_count", n(marked_count)),
        field("coalesced_count", n(marked_count - drawn_count)),
        field("empty", b(drawn.is_empty())),
        field("clean_after", b(scheduler.is_clean())),
        field(
            "effect",
            s("dirty regions drawn once in first-marked order; clean regions not redrawn"),
        ),
    ]))
}

/// One-line human rendering of a receipt, for the text half of an
/// `Outcome`. Every label is read from the receipt itself; nothing is
/// invented here.
pub fn render_receipt(receipt: &Value) -> String {
    let text = |key: &str| match get(receipt, key) {
        Some(Value::Str(value)) => value.as_str(),
        _ => "unknown",
    };
    let count = |key: &str| match get(receipt, key) {
        Some(Value::Num(value)) => *value,
        _ => 0,
    };
    let empty = match get(receipt, "empty") {
        Some(Value::Bool(value)) => value.to_string(),
        _ => "unknown".to_owned(),
    };
    format!(
        "{}: drawn={} marked={} coalesced={} empty={}",
        text("schema"),
        count("drawn_count"),
        count("marked_count"),
        count("coalesced_count"),
        empty
    )
}

/// Error returned on a bad call to [`run`].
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
