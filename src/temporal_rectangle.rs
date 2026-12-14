//! P0-17 — bi-temporal rectangle core: valid-time by known-time intervals.
//!
//! A fact held over a span of valid time (when it was true in the world) and
//! recorded over a span of known time (when it was known to the store) is a
//! rectangle: one inclusive interval on each axis. [`contains`] answers
//! whether a `(valid, known)` point lies in a rectangle and [`intersect`]
//! clamps two rectangles to their overlap, returning `None` when they are
//! disjoint on either axis. No rectangle is ever partially applied: a query
//! that overlaps on valid time but not on known time (or the reverse) has no
//! point in common with the stored fact and must not be presented as one.
//!
//! Bounds are inclusive on both ends, so a rectangle with
//! `valid_from == valid_to` and `known_from == known_to` is a single point,
//! and two rectangles that touch at one valid instant intersect at that
//! instant. A rectangle is empty when either axis is inverted
//! (`from > to`); an empty rectangle contains nothing and intersects
//! nothing.
//!
//! Timestamps are caller-supplied `u64` values in whatever unit the caller
//! uses consistently on both axes (for example milliseconds since the Unix
//! epoch); they are only ever compared with each other. The two axes are
//! independent: neither bound is derived from the other.
//!
//! This module is deliberately std-only. It defines its own [`Value`] and
//! [`Result`] so it can be compiled and tested with plain `rustc`, and so
//! adding it to the crate needs no new dependency and no change to the
//! manifest. It owns no storage, clock, or I/O.

use std::collections::BTreeMap;

/// Schema tag carried in every receipt [`run`] emits.
pub const SCHEMA: &str = "mn-temporal-rectangle/1";

/// Result of a [`run`] call; errors are plain messages naming the bad field.
pub type Result<T> = std::result::Result<T, String>;

/// A canonical, self-contained JSON-like value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Obj(BTreeMap<String, Value>),
}

/// One bi-temporal rectangle: an inclusive valid-time interval crossed with
/// an inclusive known-time interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rect {
    /// First valid instant (inclusive): when the fact began to hold.
    pub valid_from: u64,
    /// Last valid instant (inclusive): when the fact stopped holding.
    pub valid_to: u64,
    /// First known instant (inclusive): when the fact became known.
    pub known_from: u64,
    /// Last known instant (inclusive): when the fact ceased to be known.
    pub known_to: u64,
}

impl Rect {
    /// Whether the rectangle is empty: either axis inverted (`from > to`).
    ///
    /// An empty rectangle contains no point and intersects nothing, whatever
    /// the other axis spans.
    pub fn is_empty(&self) -> bool {
        self.valid_from > self.valid_to || self.known_from > self.known_to
    }
}

/// Whether the point `(v, k)` lies in `r`, bounds inclusive on both axes.
///
/// `v` is compared against the valid axis and `k` against the known axis;
/// the axes are never mixed. An empty rectangle contains nothing.
pub fn contains(r: &Rect, v: u64, k: u64) -> bool {
    !r.is_empty() && v >= r.valid_from && v <= r.valid_to && k >= r.known_from && k <= r.known_to
}

/// The overlap of `a` and `b`: each axis clamped to the other's span.
///
/// Returns `None` when the rectangles are disjoint on either axis (valid or
/// known), or when either input is empty. Rectangles that touch at a single
/// instant on both axes intersect at that one-point rectangle.
pub fn intersect(a: &Rect, b: &Rect) -> Option<Rect> {
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let out = Rect {
        valid_from: a.valid_from.max(b.valid_from),
        valid_to: a.valid_to.min(b.valid_to),
        known_from: a.known_from.max(b.known_from),
        known_to: a.known_to.min(b.known_to),
    };
    (!out.is_empty()).then_some(out)
}

/// Read a required `u64` field from an object value.
fn u64_field(fields: &BTreeMap<String, Value>, name: &str) -> Result<u64> {
    match fields.get(name) {
        Some(Value::Num(number)) => Ok(*number),
        _ => Err(format!("missing '{name}' unsigned integer")),
    }
}

/// The object value carrying a rectangle's four bounds.
fn rect_value(r: &Rect) -> Value {
    let mut fields = BTreeMap::new();
    fields.insert("valid_from".to_string(), Value::Num(r.valid_from));
    fields.insert("valid_to".to_string(), Value::Num(r.valid_to));
    fields.insert("known_from".to_string(), Value::Num(r.known_from));
    fields.insert("known_to".to_string(), Value::Num(r.known_to));
    Value::Obj(fields)
}

/// Parse a rectangle from an object with `valid_from`, `valid_to`,
/// `known_from` and `known_to` unsigned-integer fields.
fn rect_from_value(value: &Value) -> Result<Rect> {
    let Value::Obj(fields) = value else {
        return Err("rectangle must be an object".to_string());
    };
    Ok(Rect {
        valid_from: u64_field(fields, "valid_from")?,
        valid_to: u64_field(fields, "valid_to")?,
        known_from: u64_field(fields, "known_from")?,
        known_to: u64_field(fields, "known_to")?,
    })
}

/// Object entry point: dispatch one rectangle operation and return a receipt.
///
/// `input` is an object with an `op` field:
///
/// * `"contains"` with `rect` (a rectangle object), `valid` and `known`
///   unsigned integers — the receipt carries `contains` for that point.
/// * `"intersect"` with `a` and `b` rectangle objects — the receipt carries
///   `intersect` (a rectangle object, or `null` when disjoint) and
///   `disjoint`.
///
/// When `op` is absent the operation is inferred: `a`/`b` means intersect,
/// `rect` means contains. Missing or mistyped fields are errors, so a
/// malformed request can never produce a verdict.
pub fn run(input: &Value) -> Result<Value> {
    let Value::Obj(fields) = input else {
        return Err("input must be an object".to_string());
    };
    let op = match fields.get("op") {
        Some(Value::Str(op)) => op.as_str(),
        Some(_) => return Err("'op' must be a string".to_string()),
        None if fields.contains_key("a") || fields.contains_key("b") => "intersect",
        None if fields.contains_key("rect") => "contains",
        None => return Err("missing 'op'".to_string()),
    };
    match op {
        "contains" => {
            let rect = fields
                .get("rect")
                .ok_or_else(|| "missing 'rect'".to_string())?;
            let rect = rect_from_value(rect)?;
            let valid = u64_field(fields, "valid")?;
            let known = u64_field(fields, "known")?;
            let mut receipt = BTreeMap::new();
            receipt.insert("schema".to_string(), Value::Str(SCHEMA.to_string()));
            receipt.insert("op".to_string(), Value::Str("contains".to_string()));
            receipt.insert("rect".to_string(), rect_value(&rect));
            receipt.insert("valid".to_string(), Value::Num(valid));
            receipt.insert("known".to_string(), Value::Num(known));
            receipt.insert(
                "contains".to_string(),
                Value::Bool(contains(&rect, valid, known)),
            );
            Ok(Value::Obj(receipt))
        }
        "intersect" => {
            let first = fields.get("a").ok_or_else(|| "missing 'a'".to_string())?;
            let second = fields.get("b").ok_or_else(|| "missing 'b'".to_string())?;
            let a = rect_from_value(first)?;
            let b = rect_from_value(second)?;
            let overlap = intersect(&a, &b);
            let mut receipt = BTreeMap::new();
            receipt.insert("schema".to_string(), Value::Str(SCHEMA.to_string()));
            receipt.insert("op".to_string(), Value::Str("intersect".to_string()));
            receipt.insert("a".to_string(), rect_value(&a));
            receipt.insert("b".to_string(), rect_value(&b));
            receipt.insert(
                "intersect".to_string(),
                overlap.map_or(Value::Null, |r| rect_value(&r)),
            );
            receipt.insert("disjoint".to_string(), Value::Bool(overlap.is_none()));
            Ok(Value::Obj(receipt))
        }
        other => Err(format!("unknown op: {other}")),
    }
}
