//! Wave-6 HA-55 error-recovery remedy table core.
//!
//! Every failure the product surfaces carries the same three things: what
//! caused it, how to fix it, and the command to run. This module is the pure
//! core that keeps those three things honest:
//!
//! - a [`Remedy`] is one registry row — a stable `code` plus its `cause`,
//!   `fix` and `run`;
//! - [`lookup`] finds a row by exact code and returns `None` for an unknown
//!   code. There is no generic fallback row: a failure whose code is not in
//!   the table is refused by name through [`lookup_required`] and [`run`],
//!   never dressed up with another code's advice; and
//! - [`render`] prints a row as the single line `cause | fix | run`. That
//!   one rendering is the line every surface shows, so the CLI, the TUI and
//!   a JSON receipt cannot disagree about what a failure means.
//!
//! A row with an empty `code`, `cause`, `fix` or `run` is a validation
//! error, as is a table that names the same code twice: the table is a
//! registry, and a registry that cannot be read exactly is not shipped.
//!
//! # Standalone
//!
//! This module is std-only so it compiles with a plain `rustc` and its
//! receipt tests run with `rustc --test`. [`Value`] is a small JSON-shaped
//! enum that maps to `serde_json::Value` at the crate edge, and [`Result`]
//! carries this module's own [`Error`]. The crate wires it in with
//! `pub mod remedy_table;` in `src/lib.rs`. It performs no I/O, reads no
//! environment and runs no command: lookup, validation and rendering only.

/// Schema tag carried by every value this module emits.
pub const SCHEMA: &str = "mn-remedy-table/1";

/// One registry row: the stable error `code` and the three things every
/// failure must show — its `cause`, its `fix`, and the command to `run`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remedy {
    /// Stable error code this row answers, e.g. `MN_VAULT_LOCKED`.
    pub code: String,
    /// What caused the failure.
    pub cause: String,
    /// How to fix it.
    pub fix: String,
    /// The command that applies the fix or proves it worked.
    pub run: String,
}

impl Remedy {
    /// Build a row from its four fields. Validation lives in [`validate`];
    /// building a row never fails, so a bad row can be named in an error.
    pub fn new(
        code: impl Into<String>,
        cause: impl Into<String>,
        fix: impl Into<String>,
        run: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            cause: cause.into(),
            fix: fix.into(),
            run: run.into(),
        }
    }

    /// Render this row as the single line every surface shows.
    pub fn to_line(&self) -> String {
        render(self)
    }
}

/// Find the row for `code` by exact match, cloned out of `table`.
///
/// An unknown code returns `None`. There is deliberately no generic or
/// default row to fall back to: callers that must answer for a code use
/// [`lookup_required`], which refuses an unknown code by name.
pub fn lookup(table: &[Remedy], code: &str) -> Option<Remedy> {
    table.iter().find(|row| row.code == code).cloned()
}

/// Find the row for `code`, refusing an unknown code by name.
///
/// The error names the code the caller asked for — `unknown remedy code
/// '<code>'` — and never substitutes another row. A row that is found but
/// fails [`validate`] is refused the same way, naming its code and field.
pub fn lookup_required(table: &[Remedy], code: &str) -> Result<Remedy> {
    validate_table(table)?;
    match lookup(table, code) {
        Some(row) => {
            validate(&row)?;
            Ok(row)
        }
        None => Err(Error::new(format!(
            "unknown remedy code '{code}': no entry in the remedy table"
        ))),
    }
}

/// Render one row as the single line `cause | fix | run`.
///
/// This is the only rendering: the same line in a terminal, in the TUI and
/// in a JSON receipt. Line breaks inside a field are folded to spaces so
/// the result is always one line.
pub fn render(r: &Remedy) -> String {
    format!(
        "{} | {} | {}",
        single_line(&r.cause),
        single_line(&r.fix),
        single_line(&r.run)
    )
}

/// Fold line breaks in `text` to single spaces, keeping one event per line.
fn single_line(text: &str) -> String {
    text.chars()
        .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
        .collect()
}

/// Validate one row: `code`, `cause`, `fix` and `run` must each be
/// non-empty once trimmed. The error names the row's code (or `remedy
/// entry` when the code itself is the empty field) and the field.
pub fn validate(r: &Remedy) -> Result<()> {
    let label = if r.code.trim().is_empty() {
        "remedy entry".to_owned()
    } else {
        format!("remedy '{}'", r.code)
    };
    for (field, value) in [
        ("code", &r.code),
        ("cause", &r.cause),
        ("fix", &r.fix),
        ("run", &r.run),
    ] {
        if value.trim().is_empty() {
            return Err(Error::new(format!(
                "invalid {label}: '{field}' must not be empty"
            )));
        }
    }
    Ok(())
}

/// Validate a whole table: every row must pass [`validate`] and no code may
/// appear twice. The error names the offending code.
pub fn validate_table(table: &[Remedy]) -> Result<()> {
    for row in table {
        validate(row)?;
    }
    for (index, row) in table.iter().enumerate() {
        if table[..index].iter().any(|seen| seen.code == row.code) {
            return Err(Error::new(format!(
                "invalid remedy table: duplicate code '{}'",
                row.code
            )));
        }
    }
    Ok(())
}

/// IPC-shaped entry point: resolve one remedy from a caller-supplied table.
///
/// Accepted calls:
///
/// - `{"code": "<code>", "table": [{"code": .., "cause": .., "fix": ..,
///   "run": ..}, ...]}` — the receipt carries `schema`, `ok: true`, the
///   row's four fields and `rendered`, the exact [`render`] line. An
///   unknown `code` is refused by name; a row or table that fails
///   validation is refused naming the code and field.
/// - `{"code": "<code>", "remedy": {"code": .., "cause": .., "fix": ..,
///   "run": ..}}` — the same answer for a single-row table; a `remedy`
///   whose code differs from `code` is refused rather than substituted.
///
/// Anything else is an error: a bad call must not read as a remedy.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err(Error::new("remedy-table.run needs a JSON object"));
    }
    let code = match get(args, "code") {
        Some(Value::Str(code)) if !code.trim().is_empty() => code.clone(),
        Some(Value::Str(_)) => {
            return Err(Error::new("`code` must not be empty"));
        }
        Some(_) => return Err(Error::new("`code` must be a string")),
        None => return Err(Error::new("remedy-table.run needs a 'code' string")),
    };

    let table = if let Some(table) = get(args, "table") {
        parse_table(table)?
    } else if let Some(remedy) = get(args, "remedy") {
        vec![parse_remedy(remedy)?]
    } else {
        return Err(Error::new(
            "remedy-table.run needs a 'table' array or a 'remedy' object",
        ));
    };

    let row = lookup_required(&table, &code)?;
    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(true)),
        field("code", s(&row.code)),
        field("cause", s(&row.cause)),
        field("fix", s(&row.fix)),
        field("run", s(&row.run)),
        field("rendered", s(&render(&row))),
    ]))
}

/// Parse a `"table"` array into rows. A malformed entry is a validation
/// error naming the entry's code where one can be read.
fn parse_table(value: &Value) -> Result<Vec<Remedy>> {
    match value {
        Value::Arr(items) => items.iter().map(parse_remedy).collect(),
        _ => Err(Error::new("`table` must be an array of remedy objects")),
    }
}

/// Parse one remedy object. Every field must be a string; a missing or
/// non-string field is refused naming the row's code and the field.
fn parse_remedy(value: &Value) -> Result<Remedy> {
    if !matches!(value, Value::Obj(_)) {
        return Err(Error::new("a remedy entry must be an object"));
    }
    let code = string_field(value, "code").unwrap_or_default();
    let label = if code.trim().is_empty() {
        "remedy entry".to_owned()
    } else {
        format!("remedy '{code}'")
    };
    let row = Remedy {
        code,
        cause: string_field(value, "cause")
            .ok_or_else(|| Error::new(format!("invalid {label}: 'cause' must be a string")))?,
        fix: string_field(value, "fix")
            .ok_or_else(|| Error::new(format!("invalid {label}: 'fix' must be a string")))?,
        run: string_field(value, "run")
            .ok_or_else(|| Error::new(format!("invalid {label}: 'run' must be a string")))?,
    };
    validate(&row)?;
    Ok(row)
}

/// Read a string field of a remedy object, if it is present and a string.
fn string_field(value: &Value, key: &str) -> Option<String> {
    match get(value, key) {
        Some(Value::Str(text)) => Some(text.clone()),
        _ => None,
    }
}

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// String and boolean shorthands for receipt construction.
fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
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

/// Error returned on a bad call to [`run`], [`lookup_required`] or
/// [`validate`].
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
/// signed because receipt codes are signed.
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
