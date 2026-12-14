//! Wave-6 HA-03 error envelope core for CLI and IPC automation.
//!
//! Clap parse errors are answered inside the argument parser, before the
//! dispatcher can wrap a failure in the versioned envelope the rest of the
//! CLI uses. A script therefore gets prose on stderr and exit code 2, with
//! no machine-readable code it can branch on. This module is the pure core
//! that closes that gap: [`classify_parse_error`] turns parser text into an
//! [`Envelope`], [`envelope`] renders that envelope as a JSON-shaped
//! [`Value`], and [`run`] is the IPC-shaped entry point an automation caller
//! drives.
//!
//! Parse failures are usage failures, so both classes named here — a
//! missing argument and an unknown verb — producibly exit with code 2, the
//! documented usage exit. An unknown verb is named in the message together
//! with a concrete fix, so the envelope is actionable rather than a
//! restatement of the parser's prose.
//!
//! # Standalone
//!
//! This module is std-only so it compiles with a plain `rustc` and its
//! receipt tests run with `rustc --test`. [`Value`] is a small JSON-shaped
//! enum that maps to `serde_json::Value` at the crate edge, and [`Result`]
//! carries this module's own [`Error`]. The crate wires it in with
//! `pub mod error_envelope;` in `src/lib.rs`. It performs no I/O, reads no
//! environment and runs no command: classification and rendering only.

/// Schema tag carried by every value this module emits.
pub const SCHEMA: &str = "mn-error-envelope/1";

/// The usage exit code every parse classification produces.
pub const EXIT_USAGE: i32 = 2;

/// The numeric code a parse classification carries. Usage is the one
/// documented parse-failure class, so the code and the exit code agree.
pub const PARSE_CODE: i64 = 2;

/// One classified failure: the stable numeric `code` a program branches
/// on, the human-readable `message`, and the process `exit_code` the
/// failure should produce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// Stable numeric code for this failure class.
    pub code: i64,
    /// Human-readable message, naming the offending input where known.
    pub message: String,
    /// Process exit code this failure should produce.
    pub exit_code: i32,
}

impl Envelope {
    /// Build an envelope from its three fields.
    pub fn new(code: i64, message: impl Into<String>, exit_code: i32) -> Self {
        Self {
            code,
            message: message.into(),
            exit_code,
        }
    }

    /// Render as the JSON-shaped envelope [`envelope`] builds.
    pub fn to_value(&self) -> Value {
        envelope(self.code, &self.message, self.exit_code)
    }
}

/// Build the error envelope for one failure:
///
/// ```text
/// {"schema": "mn-error-envelope/1", "ok": false,
///  "error": {"code": <code>, "message": "<message>", "exit_code": <exit_code>}}
/// ```
pub fn envelope(code: i64, message: &str, exit_code: i32) -> Value {
    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(false)),
        field(
            "error",
            Value::Obj(vec![
                field("code", n(code)),
                field("message", s(message)),
                field("exit_code", n(i64::from(exit_code))),
            ]),
        ),
    ])
}

/// Classify parser text into an [`Envelope`].
///
/// Two classes are named explicitly, because they are the parse failures an
/// automation caller hits first:
///
/// - a missing argument (`required arguments were not provided`, `a value
///   is required`, or a `missing` argument/value) keeps the parser's own
///   wording as the message; and
/// - an unknown verb (`unrecognized subcommand 'valut'`, and its
///   `unknown command` / `unknown verb` spellings) names the verb in the
///   message and appends a `fix:` telling the caller to list the verbs
///   and re-run with a listed one.
///
/// Both produce exit code 2. Any other non-empty text is still a parse
/// failure, so it is enveloped unchanged at exit code 2 rather than
/// dropped; empty text is enveloped as an empty parse error.
pub fn classify_parse_error(text: &str) -> Envelope {
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();

    if is_unknown_verb(&lower) {
        let verb = extract_unknown_verb(trimmed).unwrap_or_else(|| "unknown".to_owned());
        return Envelope {
            code: PARSE_CODE,
            message: format!(
                "unknown verb '{verb}': fix: run `mn --help` to list verbs, \
                 then re-run with a listed verb"
            ),
            exit_code: EXIT_USAGE,
        };
    }

    if trimmed.is_empty() {
        return Envelope {
            code: PARSE_CODE,
            message: "parse error: empty input".to_owned(),
            exit_code: EXIT_USAGE,
        };
    }

    if is_missing_argument(&lower) {
        return Envelope {
            code: PARSE_CODE,
            message: trimmed.to_owned(),
            exit_code: EXIT_USAGE,
        };
    }

    Envelope {
        code: PARSE_CODE,
        message: trimmed.to_owned(),
        exit_code: EXIT_USAGE,
    }
}

/// Whether parser text reports an unknown verb rather than a bad flag.
fn is_unknown_verb(lower: &str) -> bool {
    [
        "unrecognized subcommand",
        "unknown subcommand",
        "unrecognized command",
        "unknown command",
        "unrecognized verb",
        "unknown verb",
        "invalid subcommand",
    ]
    .iter()
    .any(|trigger| lower.contains(trigger))
}

/// Whether parser text reports a missing argument or value.
fn is_missing_argument(lower: &str) -> bool {
    lower.contains("required arguments were not provided")
        || lower.contains("required argument was not provided")
        || lower.contains("a value is required")
        || lower.contains("value required")
        || (lower.contains("missing")
            && (lower.contains("argument")
                || lower.contains("value")
                || lower.contains("required")))
        || (lower.contains("required") && lower.contains("not provided"))
}

/// The verb an unknown-verb message names: the first quoted token in the
/// parser text (`'valut'` in clap's wording), or the first word after the
/// trigger phrase when the parser did not quote it.
fn extract_unknown_verb(text: &str) -> Option<String> {
    if let Some(verb) = quoted_token(text) {
        return Some(verb);
    }
    let lower = text.to_ascii_lowercase();
    for trigger in [
        "unrecognized subcommand",
        "unknown subcommand",
        "unrecognized command",
        "unknown command",
        "unrecognized verb",
        "unknown verb",
        "invalid subcommand",
    ] {
        if let Some(pos) = lower.find(trigger) {
            let rest = text[pos + trigger.len()..].trim_start();
            let token = rest
                .split_whitespace()
                .next()?
                .trim_matches(|c| matches!(c, '\'' | '"' | '`' | ',' | ':'));
            if !token.is_empty() {
                return Some(token.to_owned());
            }
        }
    }
    None
}

/// The first single-, double- or back-quoted token in `text`.
fn quoted_token(text: &str) -> Option<String> {
    let mut chars = text.char_indices();
    while let Some((start, open)) = chars.next() {
        if !matches!(open, '\'' | '"' | '`') {
            continue;
        }
        let mut end = None;
        for (index, ch) in chars.by_ref() {
            if ch == open {
                end = Some((start + open.len_utf8(), index));
                break;
            }
        }
        let (from, to) = end?;
        let token = text[from..to].trim();
        if !token.is_empty() {
            return Some(token.to_owned());
        }
    }
    None
}

/// IPC-shaped entry point: envelop one failure, or pass one success
/// through without an envelope error.
///
/// Accepted calls:
///
/// - `{"ok": true, "data": ...}` (or `{"status": "success", ...}`) — a
///   success. The receipt echoes `data` (null when absent) with exit code
///   0 and carries no `error` field at all, so a caller can tell success
///   from failure by the shape alone.
/// - `{"text": "<parser text>"}` — also `parse_error` or `message` — a
///   parse failure, classified by [`classify_parse_error`] and enveloped.
/// - `{"error": "<parser text>"}` — the same, under the `error` key.
/// - `{"error": {"code": .., "message": .., "exit_code": ..}}` or the
///   same three fields at the top level — enveloped verbatim, so an
///   already-classified failure keeps the code and exit it arrived with.
///
/// Anything else is an error: a bad call must not read as a success.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err(Error::new("error-envelope.run needs a JSON object"));
    }

    if matches!(get(args, "ok"), Some(Value::Bool(true)))
        || matches!(get(args, "status"), Some(Value::Str(status)) if status == "success" || status == "ok")
    {
        let data = get(args, "data").cloned().unwrap_or(Value::Null);
        return Ok(Value::Obj(vec![
            field("schema", s(SCHEMA)),
            field("ok", b(true)),
            field("exit_code", n(0)),
            field("data", data),
        ]));
    }

    if let Some(error) = get(args, "error") {
        return match error {
            Value::Str(text) => Ok(classify_parse_error(text).to_value()),
            Value::Obj(_) => envelop_fields(error),
            _ => Err(Error::new("`error` must be a string or an object")),
        };
    }

    if get(args, "code").is_some() && get(args, "message").is_some() {
        return envelop_fields(args);
    }

    for key in ["text", "parse_error", "message"] {
        match get(args, key) {
            Some(Value::Str(text)) => return Ok(classify_parse_error(text).to_value()),
            Some(_) => return Err(Error::new(format!("`{key}` must be a string"))),
            None => {}
        }
    }

    Err(Error::new(
        "error-envelope.run needs a 'text' parse-error string, an 'error', or {\"ok\":true}",
    ))
}

/// Envelope a `code`/`message`/`exit_code` object verbatim. `exit_code`
/// defaults to the usage exit (2); a non-integer field is an error.
fn envelop_fields(obj: &Value) -> Result<Value> {
    let code = match get(obj, "code") {
        Some(Value::Int(code)) => *code,
        _ => {
            return Err(Error::new("an enveloped error needs an integer 'code'"));
        }
    };
    let message = match get(obj, "message") {
        Some(Value::Str(message)) => message.clone(),
        _ => {
            return Err(Error::new("an enveloped error needs a string 'message'"));
        }
    };
    let exit_code = match get(obj, "exit_code") {
        None | Some(Value::Null) => EXIT_USAGE,
        Some(Value::Int(exit_code)) => i32::try_from(*exit_code)
            .map_err(|_| Error::new("`exit_code` does not fit in a process exit code"))?,
        Some(_) => {
            return Err(Error::new("`exit_code` must be an integer"));
        }
    };
    Ok(envelope(code, &message, exit_code))
}

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// String, integer and boolean shorthands for receipt construction.
fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn n(value: i64) -> Value {
    Value::Int(value)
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

/// Result of a [`run`] call; the error is this module's [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// A small JSON-shaped value so a receipt can be rendered without a JSON
/// crate. Maps to `serde_json::Value` at the crate edge; numbers are
/// signed because envelope codes and exit codes are signed.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON integer.
    Int(i64),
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
        Value::Int(number) => {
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
