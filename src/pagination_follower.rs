//! Wave-6 MC-30 — a bounded follower for cursor-paginated lists.
//!
//! A remote list is walked one page at a time: each page names the cursor it
//! was fetched with and the cursor for the next page. A hostile or broken
//! peer can answer with a cursor that was already used, a cursor that points
//! back at itself, or a cursor that is not a string at all. Following any of
//! those loops forever. [`follow`] is the shared walk that refuses them by
//! name and stops at caller-supplied budgets instead.
//!
//! # Fail-closed rules
//!
//! Pages are validated before any of their items are collected, in this
//! order: time budget, page budget, cursor validity, repeat cursor. A page
//! refused for its cursor contributes no items. Items are then collected one
//! at a time under the item and byte budgets, so a budget stop always keeps
//! the collected prefix and names the budget that stopped it.
//!
//! The typed [`Page`] can only hold a string cursor, so a cursor that arrived
//! as a non-string is represented by the empty string — and `""` is refused
//! as a non-string cursor, never followed. [`run`] refuses an actual
//! non-string wire cursor with an error before the walk starts.
//!
//! Repeated items are de-duplicated (first occurrence wins) and counted in
//! the receipt; a duplicate does not consume item or byte budget.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own; the crate wires it in with `mod pagination_follower;` in `lib.rs`.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// Schema tag for the receipt this module writes.
pub const SCHEMA: &str = "mn-pagination-follower/1";

/// Default page cap when [`run`] is not given one: finite, never unbounded.
pub const DEFAULT_MAX_PAGES: u64 = 128;
/// Default item cap when [`run`] is not given one.
pub const DEFAULT_MAX_ITEMS: u64 = 10_000;
/// Default byte cap (item bytes) when [`run`] is not given one.
pub const DEFAULT_MAX_BYTES: u64 = 4_194_304;
/// Default wall-clock cap, in milliseconds, when [`run`] is not given one.
pub const DEFAULT_MAX_TIME_MS: u64 = 30_000;

/// One fetched page of a cursor-paginated list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    /// The cursor this page was fetched with; `None` on the first page.
    /// `Some("")` is the sentinel for a non-string wire cursor and is refused.
    pub cursor: Option<String>,
    /// The items on this page, in order.
    pub items: Vec<String>,
    /// The cursor for the next page; `None` on the last page. `Some("")` is
    /// the non-string sentinel and is refused.
    pub next: Option<String>,
}

impl Page {
    /// A page fetched with `cursor`, holding `items`, pointing at `next`.
    pub fn new(cursor: Option<String>, items: Vec<String>, next: Option<String>) -> Self {
        Self {
            cursor,
            items,
            next,
        }
    }
}

/// The budgets that bound one walk. Every cap comes from the caller; there
/// is no unbounded walk. A cap of `0` admits nothing of its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budgets {
    /// Maximum pages walked.
    pub max_pages: u64,
    /// Maximum distinct items collected.
    pub max_items: u64,
    /// Maximum item bytes collected (UTF-8 length of the items kept).
    pub max_bytes: u64,
    /// Maximum wall-clock milliseconds spent walking.
    pub max_time_ms: u64,
}

impl Budgets {
    /// Budgets with every cap set explicitly.
    pub const fn new(max_pages: u64, max_items: u64, max_bytes: u64, max_time_ms: u64) -> Self {
        Self {
            max_pages,
            max_items,
            max_bytes,
            max_time_ms,
        }
    }
}

impl Default for Budgets {
    /// The bounded defaults above; [`run`] uses these for absent caps.
    fn default() -> Self {
        Self::new(
            DEFAULT_MAX_PAGES,
            DEFAULT_MAX_ITEMS,
            DEFAULT_MAX_BYTES,
            DEFAULT_MAX_TIME_MS,
        )
    }
}

/// A small JSON-shaped value so the walk and its receipt need no JSON crate.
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
    /// The field `key` of an object value; `None` for any other shape.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The fields of an object value.
    pub fn as_obj(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Obj(fields) => Some(fields),
            _ => None,
        }
    }

    /// The items of an array value.
    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// The string of a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The number of an unsigned-integer value.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// The boolean of a boolean value.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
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

impl std::ops::Index<&str> for Value {
    type Output = Value;

    /// The field `key` of an object value, or null when it is absent. Lets a
    /// receipt be read as `receipt["reason"]` without unwrapping each field.
    fn index(&self, key: &str) -> &Value {
        static NULL: Value = Value::Null;
        self.get(key).unwrap_or(&NULL)
    }
}

impl PartialEq<str> for Value {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == Some(other)
    }
}

impl PartialEq<&str> for Value {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == Some(*other)
    }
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

/// Walk `pages` in fetch order under `budget` and return the receipt.
///
/// The receipt always carries the items collected before the stop, however
/// the walk ended:
///
/// - `schema`, `complete`, `reason`, `items`, `item_count`, `pages_walked`,
///   `bytes`, `duplicates_skipped`, `repeat_cursor` (string or null),
///   `invalid_cursor_field` (string or null), `stopped_at_page` (number or
///   null), and the `budgets` that applied.
/// - `reason` is one of `complete`, `page-budget`, `item-budget`,
///   `byte-budget`, `time-budget`, `repeat-cursor`, `non-string-cursor`.
/// - `pages_walked` counts pages collected in full; a page stopped part-way
///   through its items is not counted.
/// - A repeated request cursor, a repeated `next` cursor, and a page whose
///   `next` equals its own cursor are all `repeat-cursor`, with the offending
///   cursor named in `repeat_cursor`. The refused page contributes no items.
pub fn follow(pages: &[Page], budget: Budgets) -> Value {
    let started = Instant::now();
    let time_cap = Duration::from_millis(budget.max_time_ms);

    let mut items: Vec<String> = Vec::new();
    let mut seen_items: HashSet<String> = HashSet::new();
    let mut seen_cursors: HashSet<String> = HashSet::new();
    let mut seen_next: HashSet<String> = HashSet::new();
    let mut bytes: u64 = 0;
    let mut duplicates_skipped: u64 = 0;
    let mut pages_walked: u64 = 0;

    let mut reason: &str = "complete";
    let mut repeat_cursor: Option<String> = None;
    let mut invalid_cursor_field: Option<&str> = None;
    let mut stopped_at_page: Option<u64> = None;

    'walk: for (index, page) in pages.iter().enumerate() {
        let index = index as u64;

        if started.elapsed() > time_cap {
            reason = "time-budget";
            stopped_at_page = Some(index);
            break;
        }
        if pages_walked >= budget.max_pages {
            reason = "page-budget";
            stopped_at_page = Some(index);
            break;
        }
        if page.cursor.as_deref() == Some("") {
            reason = "non-string-cursor";
            invalid_cursor_field = Some("cursor");
            stopped_at_page = Some(index);
            break;
        }
        if page.next.as_deref() == Some("") {
            reason = "non-string-cursor";
            invalid_cursor_field = Some("next");
            stopped_at_page = Some(index);
            break;
        }

        let repeated = page
            .cursor
            .as_ref()
            .filter(|cursor| seen_cursors.contains(*cursor))
            .or_else(|| page.next.as_ref().filter(|next| seen_next.contains(*next)))
            .or_else(|| match (&page.cursor, &page.next) {
                (Some(cursor), Some(next)) if cursor == next => Some(next),
                _ => None,
            });
        if let Some(cursor) = repeated {
            reason = "repeat-cursor";
            repeat_cursor = Some(cursor.clone());
            stopped_at_page = Some(index);
            break;
        }

        for item in &page.items {
            if seen_items.contains(item) {
                duplicates_skipped += 1;
                continue;
            }
            if items.len() as u64 >= budget.max_items {
                reason = "item-budget";
                stopped_at_page = Some(index);
                break 'walk;
            }
            let len = item.len() as u64;
            match bytes.checked_add(len) {
                Some(total) if total <= budget.max_bytes => bytes = total,
                _ => {
                    reason = "byte-budget";
                    stopped_at_page = Some(index);
                    break 'walk;
                }
            }
            seen_items.insert(item.clone());
            items.push(item.clone());
        }

        if let Some(cursor) = &page.cursor {
            seen_cursors.insert(cursor.clone());
        }
        if let Some(next) = &page.next {
            seen_next.insert(next.clone());
        }
        pages_walked += 1;
    }

    let complete = reason == "complete";
    let item_count = items.len() as u64;
    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("complete".to_owned(), Value::Bool(complete)),
        ("reason".to_owned(), Value::Str(reason.to_owned())),
        (
            "items".to_owned(),
            Value::Arr(items.into_iter().map(Value::Str).collect::<Vec<Value>>()),
        ),
        ("item_count".to_owned(), Value::Num(item_count)),
        ("pages_walked".to_owned(), Value::Num(pages_walked)),
        ("bytes".to_owned(), Value::Num(bytes)),
        (
            "duplicates_skipped".to_owned(),
            Value::Num(duplicates_skipped),
        ),
        (
            "repeat_cursor".to_owned(),
            repeat_cursor.map_or(Value::Null, Value::Str),
        ),
        (
            "invalid_cursor_field".to_owned(),
            invalid_cursor_field.map_or_else(|| Value::Null, |field| Value::Str(field.to_owned())),
        ),
        (
            "stopped_at_page".to_owned(),
            stopped_at_page.map_or(Value::Null, Value::Num),
        ),
        (
            "budgets".to_owned(),
            Value::Obj(vec![
                ("max_pages".to_owned(), Value::Num(budget.max_pages)),
                ("max_items".to_owned(), Value::Num(budget.max_items)),
                ("max_bytes".to_owned(), Value::Num(budget.max_bytes)),
                ("max_time_ms".to_owned(), Value::Num(budget.max_time_ms)),
            ]),
        ),
    ])
}

/// Run one walk from a JSON-shaped input:
///
/// - `pages`: array of `{cursor, items, next}`. `cursor` and `next` are
///   strings or null (absent means null); `items` is an array of strings.
/// - `budgets`: `{max_pages, max_items, max_bytes, max_time_ms}`, every cap
///   an input value. Short aliases `pages`, `items`, `bytes`, `time_ms` are
///   accepted, as are the same keys at the top level. An absent or null cap
///   takes its bounded default.
///
/// A non-string `cursor` or `next` on the wire is refused with an error
/// naming the page and field; it never reaches the walk.
pub fn run(input: &Value) -> Result<Value> {
    if input.as_obj().is_none() {
        return Err(Error::new("a pagination-follower call needs a JSON object"));
    }
    let pages = parse_pages(input)?;
    let budget = parse_budgets(input)?;
    Ok(follow(&pages, budget))
}

/// Read the pages to walk. A malformed page fails the call by name.
fn parse_pages(input: &Value) -> Result<Vec<Page>> {
    let entries = match input.get("pages") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Arr(entries)) => entries,
        Some(_) => return Err(Error::new("`pages` must be an array")),
    };
    let mut pages = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        if entry.as_obj().is_none() {
            return Err(Error::new(format!("`pages[{index}]` must be an object")));
        }
        pages.push(Page {
            cursor: parse_cursor(entry, "cursor", index)?,
            items: parse_items(entry, index)?,
            next: parse_cursor(entry, "next", index)?,
        });
    }
    Ok(pages)
}

/// One cursor field: absent or null is `None`, a string is `Some`, anything
/// else is refused by name.
fn parse_cursor(entry: &Value, field: &str, index: usize) -> Result<Option<String>> {
    match entry.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Str(s)) => Ok(Some(s.clone())),
        Some(_) => Err(Error::new(format!(
            "`{field}` on page {index} must be a string"
        ))),
    }
}

/// The items of one page; every item must be a string.
fn parse_items(entry: &Value, index: usize) -> Result<Vec<String>> {
    match entry.get("items") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Str(s) => out.push(s.clone()),
                    _ => {
                        return Err(Error::new(format!(
                            "`items` on page {index} must be an array of strings"
                        )));
                    }
                }
            }
            Ok(out)
        }
        Some(_) => Err(Error::new(format!(
            "`items` on page {index} must be an array of strings"
        ))),
    }
}

/// Read the budgets. The `budgets` object wins over top-level keys; an
/// absent or null cap takes its bounded default.
fn parse_budgets(input: &Value) -> Result<Budgets> {
    let budgets = match input.get("budgets") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_obj()
                .ok_or_else(|| Error::new("`budgets` must be an object"))?,
        ),
    };
    Ok(Budgets {
        max_pages: cap(input, budgets, "max_pages", "pages", DEFAULT_MAX_PAGES)?,
        max_items: cap(input, budgets, "max_items", "items", DEFAULT_MAX_ITEMS)?,
        max_bytes: cap(input, budgets, "max_bytes", "bytes", DEFAULT_MAX_BYTES)?,
        max_time_ms: cap(
            input,
            budgets,
            "max_time_ms",
            "time_ms",
            DEFAULT_MAX_TIME_MS,
        )?,
    })
}

/// One cap value: canonical name, then alias, then the default. A present
/// non-null value that is not an unsigned integer fails by name.
fn cap(
    input: &Value,
    budgets: Option<&[(String, Value)]>,
    canonical: &str,
    alias: &str,
    default: u64,
) -> Result<u64> {
    let from_budgets = budgets.and_then(|fields| {
        fields
            .iter()
            .find(|(name, _)| name == canonical || name == alias)
            .map(|(_, v)| v)
    });
    for value in [
        from_budgets,
        input.get(canonical).or_else(|| input.get(alias)),
    ] {
        match value {
            None | Some(Value::Null) => continue,
            Some(Value::Num(n)) => return Ok(*n),
            Some(_) => {
                return Err(Error::new(format!(
                    "`{canonical}` must be an unsigned integer"
                )));
            }
        }
    }
    Ok(default)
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
