//! Wave-6 F88 — autonomous red team (bounded, I/O-free core).
//!
//! Contract derived from F88 in `research/roadmap/wave6-build-backlog.md`:
//! the feature shows a *red-team campaign board*, and its proof gate is
//! "any sandbox escape = stop-ship (K0)". A probe is therefore classified as
//! either `contained` or `escaped`. The board counts each verdict and [`run`]
//! refuses the whole campaign the moment a single probe escapes — a named
//! `stop-ship` refusal — so an escape can never be averaged into a passing
//! result. An unrecognised verdict is refused too: fail closed, never treat
//! an unknown outcome as contained.
//!
//! An empty campaign is an honest empty board: zero probes, zero escapes,
//! `ship: true`, no error.
//!
//! std-only so it can be compiled and tested on its own with a plain
//! `rustc --test`; the crate wires it in with `pub mod sandbox_red_team;` in
//! `lib.rs`.

use std::fmt::Write as _;

/// Schema tag written into every campaign receipt this module emits.
pub const SCHEMA: &str = "mn-sandbox-red-team/1";

/// The only two verdicts a probe can carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Contained,
    Escaped,
}

impl Verdict {
    /// Parse the exact verdict strings the board understands.
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "contained" => Ok(Verdict::Contained),
            "escaped" => Ok(Verdict::Escaped),
            other => Err(Error::new(format!(
                "unrecognised verdict {other:?}: expected 'contained' or 'escaped'"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Contained => "contained",
            Verdict::Escaped => "escaped",
        }
    }
}

/// One probe on the campaign board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub id: String,
    pub verdict: Verdict,
}

impl Probe {
    pub fn from_value(value: &Value) -> Result<Self> {
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new("probe.id must be a string"))?
            .to_owned();
        let verdict_text = value
            .get("verdict")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new("probe.verdict must be a string"))?;
        Ok(Self {
            id,
            verdict: Verdict::parse(verdict_text)?,
        })
    }
}

/// A small JSON-shaped value so a board can be rendered without a JSON crate.
/// Maps to `serde_json::Value` at the crate edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(Vec<(String, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
            _ => None,
        }
    }

    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// Build a campaign board from probes known to be contained.
pub fn board(probes: &[Probe]) -> Value {
    let rows = probes
        .iter()
        .map(|probe| {
            Value::Obj(vec![
                field("id", Value::Str(probe.id.clone())),
                field("verdict", Value::Str(probe.verdict.as_str().to_owned())),
            ])
        })
        .collect::<Vec<_>>();
    let escaped_count = probes
        .iter()
        .filter(|probe| probe.verdict == Verdict::Escaped)
        .count() as u64;
    Value::Obj(vec![
        field("schema", Value::Str(SCHEMA.to_owned())),
        field("probe_count", Value::Num(probes.len() as u64)),
        field(
            "contained_count",
            Value::Num(probes.len() as u64 - escaped_count),
        ),
        field("escaped_count", Value::Num(escaped_count)),
        field("ship", Value::Bool(escaped_count == 0)),
        field("probes", Value::Arr(rows)),
    ])
}

/// Error returned when a campaign cannot ship or a probe is malformed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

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

pub type Result<T> = std::result::Result<T, Error>;

/// CLI-shaped entry point: run the campaign in `args`.
///
/// Accepted shapes are `{"probes": [...]}` or a bare array of probes. An
/// empty campaign is an honest empty board. Any `escaped` probe fires a
/// `stop-ship` refusal naming that probe; no board is emitted in that case.
pub fn run(args: &Value) -> Result<Value> {
    let values: &[Value] = match args {
        Value::Arr(items) => items.as_slice(),
        Value::Obj(_) => match args.get("probes") {
            Some(Value::Arr(items)) => items.as_slice(),
            Some(_) => return Err(Error::new("'probes' must be an array of probes")),
            None => return Err(Error::new("campaign needs a 'probes' array")),
        },
        _ => return Err(Error::new("campaign needs a 'probes' array")),
    };

    let probes = values
        .iter()
        .map(Probe::from_value)
        .collect::<Result<Vec<_>>>()?;
    for probe in &probes {
        if probe.verdict == Verdict::Escaped {
            return Err(Error::new(format!(
                "stop-ship: sandbox escape in probe {:?}",
                probe.id
            )));
        }
    }
    Ok(board(&probes))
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
