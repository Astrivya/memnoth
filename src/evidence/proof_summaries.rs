//! Wave-6 F86 — proof-carrying summaries.
//!
//! A summary line is only useful if a reader can follow it back to the
//! evidence it came from. Every line this module emits therefore carries a
//! drill-down chain — claim → span → ledger entry — and a `proof` digest
//! binding all three parts together. [`drill`] re-derives that digest before
//! it hands anything back, so a span or ledger id edited after the summary
//! was produced does not drill anywhere: it is detected, not followed.
//!
//! A claim with no span or no ledger id is *unbacked*. [`summarise`] still
//! reports it, flagged `backed: false`, so no input is silently dropped;
//! [`run`] refuses such input outright instead of emitting a summary that
//! looks proved when part of it is not.
//!
//! std-only so it can be compiled and tested on its own; the crate wires it
//! in with `pub mod proof_summaries;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag written into every summary this module emits.
pub const SCHEMA: &str = "mn-proof-summaries/1";

/// One claim a summary line must be able to prove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    /// The claim itself, carried verbatim onto its summary line.
    pub text: String,
    /// Where the claim came from: a source span such as `src/lib.rs:42-58`.
    /// Empty or whitespace-only means the claim is unbacked.
    pub span: String,
    /// The ledger entry recording the claim. Empty or whitespace-only means
    /// the claim is unbacked.
    pub ledger_id: String,
}

impl Claim {
    /// Whether this claim carries both a span and a ledger id.
    pub fn backed(&self) -> bool {
        !self.text.trim().is_empty()
            && !self.span.trim().is_empty()
            && !self.ledger_id.trim().is_empty()
    }

    /// Read a [`Claim`] from a JSON object with `text` (or `claim`), `span`
    /// and `ledger_id` string fields. All three are required; a missing or
    /// non-string field is an error rather than a guess.
    pub fn from_value(value: &Value) -> Result<Self> {
        let text = value
            .get("text")
            .or_else(|| value.get("claim"))
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new("claim.text must be a string"))?;
        let span = value
            .get("span")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new("claim.span must be a string"))?;
        let ledger_id = value
            .get("ledger_id")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new("claim.ledger_id must be a string"))?;
        Ok(Self {
            text: text.to_owned(),
            span: span.to_owned(),
            ledger_id: ledger_id.to_owned(),
        })
    }
}

/// A small JSON-shaped value so a summary can be rendered without a JSON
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
    /// Read an object field by name, if this value is an object holding it.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow the string of a [`Value::Str`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Read the boolean of a [`Value::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Read the number of a [`Value::Num`].
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// Borrow the items of a [`Value::Arr`].
    pub fn as_array(&self) -> Option<&[Value]> {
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

fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

/// FNV-1a digest binding one claim to its span and ledger entry.
///
/// The separators keep field boundaries unambiguous, so moving text between
/// fields changes the digest just as editing a field does.
fn proof_digest(claim: &str, span: &str, ledger_id: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in [claim.as_bytes(), span.as_bytes(), ledger_id.as_bytes()] {
        for &byte in part {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The rendered drill-down chain for one line: claim → span → ledger entry.
fn render_line(claim: &Claim) -> String {
    format!("{} -> {} -> {}", claim.text, claim.span, claim.ledger_id)
}

/// Summarise `claims`, one proof-carrying line per claim, in input order.
///
/// Every line carries `claim`, `span` and `ledger_id`, the rendered chain
/// under `line`, a `proof` digest over all three, and a `backed` flag that
/// is true only when the claim text, span and ledger id are all non-empty.
/// Nothing is dropped: an unbacked claim still gets a line, flagged false.
pub fn summarise(claims: &[Claim]) -> Value {
    let mut lines = Vec::with_capacity(claims.len());
    let mut rendered = Vec::with_capacity(claims.len());
    let mut backed_count = 0u64;

    for (index, claim) in claims.iter().enumerate() {
        let backed = claim.backed();
        if backed {
            backed_count += 1;
        }
        let line = render_line(claim);
        rendered.push(line.clone());
        lines.push(Value::Obj(vec![
            field("index", Value::Num(index as u64)),
            field("claim", Value::Str(claim.text.clone())),
            field("span", Value::Str(claim.span.clone())),
            field("ledger_id", Value::Str(claim.ledger_id.clone())),
            field("line", Value::Str(line)),
            field(
                "proof",
                Value::Str(proof_digest(&claim.text, &claim.span, &claim.ledger_id)),
            ),
            field("backed", Value::Bool(backed)),
        ]));
    }

    Value::Obj(vec![
        field("schema", Value::Str(SCHEMA.to_owned())),
        field("claim_count", Value::Num(claims.len() as u64)),
        field("backed_count", Value::Num(backed_count)),
        field(
            "unbacked_count",
            Value::Num(claims.len() as u64 - backed_count),
        ),
        field("summary", Value::Str(rendered.join("\n"))),
        field("lines", Value::Arr(lines)),
    ])
}

/// Drill one summary line back to its span and ledger entry.
///
/// Returns `Some("{claim} -> {span} -> {ledger_id}")` only when a line for
/// `claim` exists, is backed, and its stored `proof` still matches the
/// digest recomputed from its current claim, span and ledger id. A tampered
/// span or ledger id, an unbacked line, or an unknown claim returns `None`.
pub fn drill(s: &Value, claim: &str) -> Option<String> {
    let lines = s.get("lines")?.as_array()?;
    for line in lines {
        let Some(text) = line.get("claim").and_then(Value::as_str) else {
            continue;
        };
        if text != claim {
            continue;
        }
        let span = line.get("span").and_then(Value::as_str)?;
        let ledger_id = line.get("ledger_id").and_then(Value::as_str)?;
        let proof = line.get("proof").and_then(Value::as_str)?;
        if text.trim().is_empty() || span.trim().is_empty() || ledger_id.trim().is_empty() {
            return None;
        }
        if line.get("backed").and_then(Value::as_bool) == Some(false) {
            return None;
        }
        if proof_digest(text, span, ledger_id) != proof {
            return None;
        }
        return Some(format!("{text} -> {span} -> {ledger_id}"));
    }
    None
}

/// Error returned when a summary cannot be produced safely.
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

/// CLI-shaped entry point: summarise the claims in `args`.
///
/// Accepted shapes are `{"claims": [{"text": ..., "span": ...,
/// "ledger_id": ...}]}` or a bare array of claim objects. At least one
/// claim is required, every claim must be complete, and any unbacked claim
/// (empty text, span or ledger id) refuses the whole run rather than
/// producing a partly-proved summary.
pub fn run(args: &Value) -> Result<Value> {
    let values: &[Value] = match args {
        Value::Arr(items) => items.as_slice(),
        Value::Obj(_) => match args.get("claims") {
            Some(Value::Arr(items)) => items.as_slice(),
            Some(_) => return Err(Error::new("'claims' must be an array of claims")),
            None => {
                return Err(Error::new(
                    "proof summary needs a 'claims' array of {text, span, ledger_id}",
                ));
            }
        },
        _ => {
            return Err(Error::new(
                "proof summary needs a 'claims' array of {text, span, ledger_id}",
            ));
        }
    };
    if values.is_empty() {
        return Err(Error::new("at least one backed claim is required"));
    }

    let claims = values
        .iter()
        .map(Claim::from_value)
        .collect::<Result<Vec<_>>>()?;
    for claim in &claims {
        if claim.text.trim().is_empty() {
            return Err(Error::new("unbacked claim refused: empty claim text"));
        }
        if claim.span.trim().is_empty() {
            return Err(Error::new(format!(
                "unbacked claim refused: {:?} has no span",
                claim.text
            )));
        }
        if claim.ledger_id.trim().is_empty() {
            return Err(Error::new(format!(
                "unbacked claim refused: {:?} has no ledger_id",
                claim.text
            )));
        }
    }
    Ok(summarise(&claims))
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
