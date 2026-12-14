//! Wave-6 F94 — cross-editor twin: receipts equal across two or more editors.
//!
//! The same work can be driven from more than one editor. A *twin* claim says
//! every editor produced the same receipt. That claim is only honest when it
//! is checked byte for byte: [`reconcile`] compares receipt texts as bytes,
//! with no trimming, no newline normalisation and no other forgiving step, so
//! a trailing-newline difference is a difference.
//!
//! # When a twin may be claimed
//!
//! `equal` and `twin` are true only when there are at least two distinct
//! editors **and** every receipt text is byte-identical to the first. One
//! editor on its own — or several receipts carrying the same editor name —
//! can never establish a cross-editor twin, however identical the texts are.
//! An empty input can never establish one either.
//!
//! # Naming the difference
//!
//! When receipts differ, the receipt names them: `differing_editor` carries
//! the first editor whose text differs from the reference (the first
//! receipt's text) and `differing_editors` carries every such editor, in
//! input order without repeats. `status` is one of `equal`, `differing`,
//! `single_editor` or `empty`, and `reason` states the outcome in words.
//!
//! # Receipts
//!
//! [`run`] takes a [`Value`] holding the receipts — an object with a
//! `receipts` array, or the array itself — where each entry is either an
//! `[editor, receipt]` pair or an object with `editor` and `receipt` (or
//! `receipt_text` / `text`) fields. It returns the same receipt
//! [`reconcile`] returns for the parsed pairs. A malformed entry is an error,
//! never a receipt that could be read as a pass.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own (`rustc --test tests/cross_editor_twin.rs`); the crate wires it in
//! with `pub mod cross_editor_twin;` in `lib.rs`.

/// Schema tag on every receipt this module returns.
pub const SCHEMA: &str = "mn-cross-editor-twin/1";

/// The only way reporting can fail: the [`run`] input was not well-formed.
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

/// A small JSON-shaped value so a reconciliation receipt can be rendered
/// without a dependency on a JSON crate. Maps to `serde_json::Value` at the
/// crate edge.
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

/// Reconcile `(editor, receipt_text)` pairs into a twin receipt.
///
/// Texts are compared as bytes against the first receipt's text. The receipt
/// reports `equal` / `twin` true only when at least two distinct editors are
/// present and every text is byte-identical; otherwise it names each editor
/// whose text differs (`differing_editor`, `differing_editors`) and says why
/// no twin can be claimed (`single_editor` or `empty`).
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

    let distinct_editors = editors.len();
    let (status, reason) = if receipts.is_empty() {
        (
            "empty",
            "no receipts supplied; a cross-editor twin cannot be claimed".to_owned(),
        )
    } else if distinct_editors < 2 {
        (
            "single_editor",
            "fewer than two distinct editors; a single editor cannot \
             establish a cross-editor twin"
                .to_owned(),
        )
    } else if byte_identical {
        (
            "equal",
            "all receipt texts are byte-identical across distinct editors".to_owned(),
        )
    } else {
        let first_differing = differing_editors.first().map_or("", String::as_str);
        let reference_editor = reference.map_or("", |(editor, _)| editor.as_str());
        (
            "differing",
            format!(
                "receipt from editor {first_differing} differs byte-for-byte \
                 from the receipt from editor {reference_editor}"
            ),
        )
    };

    let equal = status == "equal";
    let differing_editor = match differing_editors.first() {
        Some(editor) => Value::Str(editor.clone()),
        None => Value::Null,
    };
    let reference_editor = match reference {
        Some((editor, _)) => Value::Str(editor.clone()),
        None => Value::Null,
    };

    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("status".to_owned(), Value::Str(status.to_owned())),
        ("equal".to_owned(), Value::Bool(equal)),
        ("twin".to_owned(), Value::Bool(equal)),
        ("byte_identical".to_owned(), Value::Bool(byte_identical)),
        (
            "receipt_count".to_owned(),
            Value::Num(receipts.len() as u64),
        ),
        (
            "editor_count".to_owned(),
            Value::Num(distinct_editors as u64),
        ),
        (
            "editors".to_owned(),
            Value::Arr(editors.into_iter().map(Value::Str).collect::<Vec<Value>>()),
        ),
        ("reference_editor".to_owned(), reference_editor),
        ("differing_editor".to_owned(), differing_editor),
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
    ])
}

/// Parse the receipts out of a [`run`] input value.
///
/// Accepts an object with a `receipts` array or a bare array. Each entry is
/// an `[editor, receipt]` pair or an object with `editor` and one of
/// `receipt`, `receipt_text` or `text`.
fn parse_receipts(input: &Value) -> Result<Vec<(String, String)>> {
    let entries = match input {
        Value::Arr(items) => items,
        Value::Obj(fields) => match fields.iter().find(|(key, _)| key == "receipts") {
            Some((_, Value::Arr(items))) => items,
            _ => {
                return Err(Error::new("input object must carry a \"receipts\" array"));
            }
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
            Value::Obj(fields) => {
                let editor = fields.iter().find(|(key, _)| key == "editor").and_then(
                    |(_, value)| match value {
                        Value::Str(editor) => Some(editor.clone()),
                        _ => None,
                    },
                );
                let text = ["receipt", "receipt_text", "text"]
                    .iter()
                    .filter_map(|key| {
                        fields
                            .iter()
                            .find(|(name, _)| name == key)
                            .and_then(|(_, value)| match value {
                                Value::Str(text) => Some(text.clone()),
                                _ => None,
                            })
                    })
                    .next();
                match (editor, text) {
                    (Some(editor), Some(text)) => Some((editor, text)),
                    _ => None,
                }
            }
            _ => None,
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

/// Reconcile the receipts carried by `input` and return the twin receipt.
///
/// See [`reconcile`] for the receipt shape and [`parse_receipts`] for the
/// accepted input shapes. A malformed input is an error rather than a
/// receipt that could be read as a pass.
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
            let _ = std::fmt::Write::write_fmt(out, format_args!("{n}"));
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
                let _ = std::fmt::Write::write_fmt(out, format_args!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
