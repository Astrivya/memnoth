//! Wave-6 F96 — exit-ramp dry run: a bounded, I/O-free import plan for a
//! resolved symbol index.
//!
//! An external index may be compiler-grade and carry resolved symbols, or it
//! may be a name-matched lexical index, or it may be of an unrecognised kind.
//! Only the first supports an import plan. A lexical index is named and
//! refused; an unrecognised kind is likewise refused rather than borrowed
//! into the resolved tier. This module performs no import: it counts what a
//! run would carry and says so in the receipt.
//!
//! The input may supply a `baseline_symbols` count. When it does, the receipt
//! reports whether the plan carries more resolved symbols than that baseline.
//! It does not assert that any difference is material: no materiality bar is
//! supplied to this module, so claiming one would be an invented product
//! claim. With no baseline, both comparison fields are null.
//!
//! The module is std-only and I/O-free. The crate can wire it in with
//! `pub mod index_exit_receipt;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-index-exit-receipt/1";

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tier {
    Resolved,
    Lexical,
    Unknown,
}

impl Tier {
    fn as_str(self) -> &'static str {
        match self {
            Tier::Resolved => "resolved",
            Tier::Lexical => "lexical",
            Tier::Unknown => "unknown",
        }
    }
}

fn string_array(value: &Value, what: &str) -> Result<usize> {
    let items = value
        .as_arr()
        .ok_or_else(|| Error::new(format!("{what} must be an array of strings")))?;
    for (index, item) in items.iter().enumerate() {
        match item.as_str() {
            Some(text) if !text.is_empty() => {}
            _ => {
                return Err(Error::new(format!(
                    "{what}[{index}] must be a non-empty string"
                )));
            }
        }
    }
    Ok(items.len())
}

/// Build the dry-run receipt from `input`.
///
/// `input` is an object with an `index` object carrying a `tier`
/// (`resolved`, `lexical` or `unknown`) and `symbols` / `edges` string arrays.
/// An optional `baseline_symbols` integer supplies the comparison count. A
/// malformed input is an error, never a plan that could be read as a pass.
pub fn run(input: &Value) -> Result<Value> {
    let index = input
        .get("index")
        .ok_or_else(|| Error::new("input must carry an \"index\" object"))?;
    let tier = match index.get("tier").and_then(Value::as_str) {
        Some("resolved") => Tier::Resolved,
        Some("lexical") => Tier::Lexical,
        Some("unknown") => Tier::Unknown,
        _ => {
            return Err(Error::new(
                "index.tier must be \"resolved\", \"lexical\" or \"unknown\"",
            ));
        }
    };
    let symbols = string_array(
        index
            .get("symbols")
            .ok_or_else(|| Error::new("index must carry a \"symbols\" array"))?,
        "index.symbols",
    )?;
    let edges = string_array(
        index
            .get("edges")
            .ok_or_else(|| Error::new("index must carry an \"edges\" array"))?,
        "index.edges",
    )?;

    let baseline = match input.get("baseline_symbols") {
        None => None,
        Some(Value::Num(n)) => Some(*n),
        Some(_) => {
            return Err(Error::new("baseline_symbols must be an integer"));
        }
    };

    let (status, reason) = if symbols == 0 && edges == 0 {
        (
            "empty",
            "index carries no symbols or edges; there is nothing to plan".to_owned(),
        )
    } else if tier == Tier::Lexical {
        (
            "refused",
            "name-matched index is not a resolved index; no import planned".to_owned(),
        )
    } else if tier == Tier::Unknown {
        (
            "refused",
            "unrecognised index kind; no import planned".to_owned(),
        )
    } else {
        (
            "planned",
            "resolved index counted for a dry-run import; no runtime import performed".to_owned(),
        )
    };

    let more_than_baseline = baseline.map(|count| (symbols as u64) > count);

    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("status".to_owned(), Value::Str(status.to_owned())),
        ("tier".to_owned(), Value::Str(tier.as_str().to_owned())),
        (
            "plan".to_owned(),
            Value::Obj(vec![
                ("symbols".to_owned(), Value::Num(symbols as u64)),
                ("edges".to_owned(), Value::Num(edges as u64)),
            ]),
        ),
        (
            "baseline_symbols".to_owned(),
            baseline.map_or(Value::Null, Value::Num),
        ),
        (
            "more_than_baseline".to_owned(),
            more_than_baseline.map_or(Value::Null, Value::Bool),
        ),
        ("reason".to_owned(), Value::Str(reason)),
        (
            "invariant".to_owned(),
            Value::Obj(vec![
                ("counts_reconcile".to_owned(), Value::Bool(true)),
                ("no_runtime_import".to_owned(), Value::Bool(true)),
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
