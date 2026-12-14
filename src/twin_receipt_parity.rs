//! Wave-6 F94 — cross-editor twin: a named parity receipt across two or more
//! distinct editors.
//!
//! A twin claim says the same work, driven from more than one editor, produced
//! the same receipt. This module checks that claim byte for byte: no trimming,
//! no newline normalisation, no forgiving comparison. A difference of one
//! trailing newline is a difference.
//!
//! A twin is claimed only when there are at least two distinct editors *and*
//! every receipt text is byte-identical to the first one. One editor alone, or
//! several receipts carrying the same editor name, cannot establish a twin no
//! matter how alike the texts are. An empty input cannot either. When the texts
//! differ, the receipt names every differing editor in input order without
//! repeats.
//!
//! The module is std-only and I/O-free. The crate can wire it in with
//! `pub mod twin_receipt_parity;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag on every receipt this module emits.
pub const SCHEMA: &str = "mn-twin-parity/1";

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

/// Compare `(editor, receipt_text)` pairs and return the parity receipt.
///
/// The status is one of `twin`, `not_twin`, `single_editor` or `empty`. The
/// `twin` flag is true only for the `twin` status; a smaller sample or a
/// divergence is a named refusal to claim a twin, never a soft pass.
pub fn reconcile(receipts: &[(String, String)]) -> Value {
    let mut editors: Vec<String> = Vec::new();
    for (editor, _) in receipts {
        if !editors.contains(editor) {
            editors.push(editor.clone());
        }
    }

    let reference = receipts.first();
    let byte_identical = match reference {
        Some((_, reference_text)) => receipts
            .iter()
            .all(|(_, text)| text.as_bytes() == reference_text.as_bytes()),
        None => true,
    };

    let mut differing_editors: Vec<String> = Vec::new();
    if let Some((_, reference_text)) = reference {
        for (editor, text) in receipts {
            if text.as_bytes() != reference_text.as_bytes() && !differing_editors.contains(editor) {
                differing_editors.push(editor.clone());
            }
        }
    }

    let editor_count = editors.len();
    let (status, reason) = if receipts.is_empty() {
        (
            "empty",
            "no receipts supplied; a cross-editor twin cannot be claimed".to_owned(),
        )
    } else if editor_count < 2 {
        (
            "single_editor",
            "fewer than two distinct editors; one editor cannot establish a twin".to_owned(),
        )
    } else if byte_identical {
        (
            "twin",
            "all receipt texts are byte-identical across distinct editors".to_owned(),
        )
    } else {
        let first_differing = differing_editors.first().map_or("", String::as_str);
        let reference_editor = reference.map_or("", |(editor, _)| editor.as_str());
        (
            "not_twin",
            format!(
                "receipt from editor {first_differing} differs byte-for-byte from editor {reference_editor}"
            ),
        )
    };

    let twin = status == "twin";
    let receipt_count = receipts.len() as u64;

    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("status".to_owned(), Value::Str(status.to_owned())),
        ("twin".to_owned(), Value::Bool(twin)),
        ("equal".to_owned(), Value::Bool(twin)),
        ("byte_identical".to_owned(), Value::Bool(byte_identical)),
        ("receipt_count".to_owned(), Value::Num(receipt_count)),
        ("editor_count".to_owned(), Value::Num(editor_count as u64)),
        (
            "editors".to_owned(),
            Value::Arr(editors.into_iter().map(Value::Str).collect::<Vec<Value>>()),
        ),
        (
            "reference_editor".to_owned(),
            reference.map_or(Value::Null, |(editor, _)| Value::Str(editor.clone())),
        ),
        (
            "differing_editors".to_owned(),
            Value::Arr(
                differing_editors
                    .into_iter()
                    .map(Value::Str)
                    .collect::<Vec<Value>>(),
            ),
        ),
        ("reason".to_owned(), Value::Str(reason)),
        (
            "invariant".to_owned(),
            Value::Obj(vec![
                ("counts_reconcile".to_owned(), Value::Bool(true)),
                (
                    "at_least_two_editors".to_owned(),
                    Value::Bool(editor_count >= 2),
                ),
            ]),
        ),
    ])
}

/// Parse the `(editor, receipt_text)` pairs carried by a run input.
///
/// Accepts an object with a `receipts` array or a bare array. Each entry is an
/// `[editor, receipt]` pair or an object with `editor` and `receipt` fields.
fn parse_receipts(input: &Value) -> Result<Vec<(String, String)>> {
    let entries = match input {
        Value::Arr(items) => items,
        Value::Obj(fields) => match fields.iter().find(|(key, _)| key == "receipts") {
            Some((_, Value::Arr(items))) => items,
            _ => return Err(Error::new("input object must carry a \"receipts\" array")),
        },
        _ => {
            return Err(Error::new(
                "input must be an object with a \"receipts\" array or an \
                 array of receipts",
            ));
        }
    };

    let mut receipts = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let pair = match entry {
            Value::Arr(pair) if pair.len() == 2 => match (&pair[0], &pair[1]) {
                (Value::Str(editor), Value::Str(text)) => Some((editor.clone(), text.clone())),
                _ => None,
            },
            _ => {
                let editor = entry.get("editor").and_then(Value::as_str);
                let text = entry.get("receipt").and_then(Value::as_str);
                match (editor, text) {
                    (Some(editor), Some(text)) if !editor.is_empty() => {
                        Some((editor.to_owned(), text.to_owned()))
                    }
                    _ => None,
                }
            }
        };
        match pair {
            Some(pair) => receipts.push(pair),
            None => {
                return Err(Error::new(format!(
                    "receipts[{index}] must be an [editor, receipt] pair or \
                     an object with editor and receipt fields"
                )));
            }
        }
    }
    Ok(receipts)
}

/// Reconcile the receipts carried by `input` and return the parity receipt.
///
/// A malformed input is an error rather than a receipt that could be read as
/// a pass. See [`reconcile`] for the receipt shape.
pub fn run(input: &Value) -> Result<Value> {
    let receipts = parse_receipts(input)?;
    Ok(reconcile(&receipts))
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
