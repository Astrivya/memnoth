//! Wave-6 HA-07 -- focus contract core: no invisible focus under 88 cols; honest
//! footers as data.
//!
//! Two layout truths, one pure decision module:
//!
//! * **No invisible focus below 88 columns.** The rail is drawn only at
//!   `width >= 88`, so below it a rail pane is not on screen at all.
//!   [`focusable`] is that gate as data: under 88 the caller must not cycle
//!   focus into a pane nobody can see -- invisible focus leaves live keys
//!   owned by a surface that is not drawn. At 88 and above the rail exists
//!   and focus may move into it.
//! * **Footers advertise only keys that work.** A footer entry names a key
//!   and the action it promises (`"esc transcript"`). [`footer`] treats the
//!   entry as a claim: when the label names the key but `works` is false,
//!   the entry is dishonest and is flagged by name (its label), so a receipt
//!   can list exactly which promise the screen is not keeping. An entry
//!   whose label never names the key makes no claim for it and is not
//!   flagged -- absent is not the same as lying.
//!
//! [`run`] folds a width and a footer list into one receipt: `focusable`,
//! `honest`, and `contract_holds` (both). Malformed documents fail closed
//! instead of guessing: a missing width, or a footer entry without a string
//! `key`/`label` or a boolean `works`, is an error, never a default.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own; the crate wires it in with `pub mod focus_contract;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-focus-contract/1";

/// Narrowest width (terminal columns) at which a rail pane can be drawn --
/// and therefore focused -- at all.
pub const MIN_FOCUS_WIDTH: usize = 88;

/// Whether a rail pane may hold focus at `width` columns.
///
/// True exactly when `width >= MIN_FOCUS_WIDTH`: below 88 the rail is not
/// drawn, so focus parked there would be invisible while its keys stayed
/// live. Callers gate every focus move into a rail pane on this predicate
/// (and the drawer on the same number), so the two cannot disagree.
pub fn focusable(width: usize) -> bool {
    width >= MIN_FOCUS_WIDTH
}

/// Whether `label` advertises `key`.
///
/// A footer entry is written `"<key> <action>"` (`"esc transcript"`,
/// `"tab pane"`), so the claim is the label's first whitespace-separated
/// token, compared case-insensitively after trimming. Token equality -- not
/// substring -- keeps `"shift+tab"` from counting as a claim for `"tab"`.
fn claims_key(key: &str, label: &str) -> bool {
    let key = key.trim().to_ascii_lowercase();
    if key.is_empty() {
        return false;
    }
    label
        .split_whitespace()
        .next()
        .is_some_and(|first| first.to_ascii_lowercase() == key)
}

/// One footer entry, judged: does the label's promise hold?
///
/// The entry is dishonest exactly when the label claims `key` and `works`
/// is false. A dishonest entry is flagged by name: `flag` carries the label
/// and `reason` says what was promised and not kept. A working entry, and
/// an entry that never claimed the key, are honest (`honest` true, `flag`
/// null).
pub fn footer(key: &str, label: &str, works: bool) -> Value {
    let claimed = claims_key(key, label);
    let dishonest = claimed && !works;
    let flag = if dishonest {
        Value::Str(label.to_owned())
    } else {
        Value::Null
    };
    let reason = if dishonest {
        Value::Str(format!(
            "footer advertises '{label}' for key '{key}' but the key does not work"
        ))
    } else {
        Value::Null
    };
    Value::Obj(vec![
        ("key".to_owned(), Value::Str(key.to_owned())),
        ("label".to_owned(), Value::Str(label.to_owned())),
        ("works".to_owned(), Value::Bool(works)),
        ("claims_key".to_owned(), Value::Bool(claimed)),
        ("honest".to_owned(), Value::Bool(!dishonest)),
        ("dishonest".to_owned(), Value::Bool(dishonest)),
        ("flag".to_owned(), flag),
        ("reason".to_owned(), reason),
    ])
}

/// Error returned when a [`run`] document cannot be judged safely.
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

/// Judge the layout described by `input` and return its receipt.
///
/// `input` is an object with an unsigned `width` and, optionally, a
/// `footers` array of objects with a string `key`, a string `label` and a
/// boolean `works`. Entries already produced by [`footer`] also work: extra
/// fields are ignored and each entry is re-judged. The receipt carries
/// `width`, `min_focus_width`, `focusable`, `invisible_focus`, the judged
/// `footers`, the dishonest labels under `dishonest_footers` (flagged by
/// name), `honest`, and `contract_holds` -- `focusable && honest`. Absent
/// `footers` means no entries were supplied, not that supplied entries were
/// dropped.
pub fn run(input: &Value) -> Result<Value> {
    let width_raw = input
        .get("width")
        .and_then(Value::as_u64)
        .ok_or_else(|| Error::new("input must carry an unsigned \"width\""))?;
    let width = usize::try_from(width_raw)
        .map_err(|_| Error::new("\"width\" does not fit this platform"))?;

    let mut footers = Vec::new();
    let mut dishonest_footers = Vec::new();
    if let Some(raw) = input.get("footers") {
        let entries = raw
            .as_arr()
            .ok_or_else(|| Error::new("\"footers\" must be an array"))?;
        for entry in entries {
            let key = entry
                .get("key")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::new("footer entry must carry a string \"key\""))?;
            let label = entry
                .get("label")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::new("footer entry must carry a string \"label\""))?;
            let works = entry
                .get("works")
                .and_then(Value::as_bool)
                .ok_or_else(|| Error::new("footer entry must carry a boolean \"works\""))?;
            let judged = footer(key, label, works);
            if judged.get("dishonest") == Some(&Value::Bool(true)) {
                dishonest_footers.push(Value::Str(label.to_owned()));
            }
            footers.push(judged);
        }
    }

    let can_focus = focusable(width);
    let honest = dishonest_footers.is_empty();
    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("width".to_owned(), Value::Num(width as u64)),
        (
            "min_focus_width".to_owned(),
            Value::Num(MIN_FOCUS_WIDTH as u64),
        ),
        ("focusable".to_owned(), Value::Bool(can_focus)),
        ("invisible_focus".to_owned(), Value::Bool(!can_focus)),
        ("footers".to_owned(), Value::Arr(footers)),
        (
            "dishonest_footers".to_owned(),
            Value::Arr(dishonest_footers),
        ),
        ("honest".to_owned(), Value::Bool(honest)),
        (
            "contract_holds".to_owned(),
            Value::Bool(can_focus && honest),
        ),
    ]))
}

/// A small JSON-shaped value so a receipt can be rendered without a dependency
/// on a JSON crate. Maps to `serde_json::Value` at the crate edge.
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

    /// Borrow the boolean of a boolean value.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    /// Borrow the unsigned integer of a number value.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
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
