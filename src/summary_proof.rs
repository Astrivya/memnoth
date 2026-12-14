//! Wave-6 F86 — proof-carrying summaries (bounded, I/O-free core).
//!
//! Contract derived from F86 in `research/roadmap/wave6-build-backlog.md`:
//! summary drill-down runs claim -> span -> ledger, and the proof gate is
//! "tamper/recursive-inheritance tests pass". A leaf claim therefore carries
//! a source span (the F09 spans substrate) and a ledger entry id, and every
//! emitted line carries a `proof` digest binding those parts together.
//!
//! A composite claim is built from child claims. Its proof is *inherited*:
//! it is derived from the proofs of its current children, so editing a
//! descendant after the summary was produced breaks the ancestor too.
//! [`drill`] re-derives the digest of a line and of every descendant before
//! it hands anything back, so a tampered span, ledger id or child proof is
//! detected rather than followed.
//!
//! A leaf with no span or no ledger id is *unbacked*. [`run`] refuses the
//! whole input in that case (a named refusal) rather than emitting a summary
//! that looks proved when part of it is not. An empty claim list is an honest
//! empty receipt: zero lines, zero backed, no error.
//!
//! std-only so it can be compiled and tested on its own with a plain
//! `rustc --test`; the crate wires it in with `pub mod summary_proof;` in
//! `lib.rs`.

use std::fmt::Write as _;

/// Schema tag written into every summary this module emits.
pub const SCHEMA: &str = "mn-summary-proof/1";

/// One claim a proof-carrying summary must be able to prove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    /// A claim backed directly by a source span and a ledger entry.
    Leaf {
        text: String,
        span: String,
        ledger_id: String,
    },
    /// A claim whose backing is inherited from child claims.
    Composite { text: String, children: Vec<Claim> },
}

impl Claim {
    /// Whether this claim (and, for a composite, every descendant) is backed.
    pub fn backed(&self) -> bool {
        match self {
            Claim::Leaf {
                text,
                span,
                ledger_id,
            } => !text.trim().is_empty() && !span.trim().is_empty() && !ledger_id.trim().is_empty(),
            Claim::Composite { text, children } => {
                !text.trim().is_empty()
                    && !children.is_empty()
                    && children.iter().all(Claim::backed)
            }
        }
    }

    /// Read a [`Claim`] from a JSON-shaped value.
    ///
    /// A `children` array makes a composite; otherwise `span` and `ledger_id`
    /// string fields are required. Missing or non-string fields are an error,
    /// never a guess.
    pub fn from_value(value: &Value) -> Result<Self> {
        let text = value
            .get("text")
            .or_else(|| value.get("claim"))
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new("claim.text must be a string"))?
            .to_owned();
        match value.get("children") {
            Some(Value::Arr(items)) => {
                let children = items
                    .iter()
                    .map(Claim::from_value)
                    .collect::<Result<Vec<_>>>()?;
                Ok(Claim::Composite { text, children })
            }
            Some(_) => Err(Error::new("claim.children must be an array")),
            None => {
                let span = value
                    .get("span")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::new("claim.span must be a string"))?
                    .to_owned();
                let ledger_id = value
                    .get("ledger_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::new("claim.ledger_id must be a string"))?
                    .to_owned();
                Ok(Claim::Leaf {
                    text,
                    span,
                    ledger_id,
                })
            }
        }
    }
}

/// A small JSON-shaped value so a summary can be rendered without a JSON
/// crate. Maps to `serde_json::Value` at the crate edge.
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

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        match self {
            Value::Obj(fields) => fields
                .iter_mut()
                .find(|(name, _)| name == key)
                .map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_array_mut(&mut self) -> Option<&mut [Value]> {
        match self {
            Value::Arr(items) => Some(items.as_mut_slice()),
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

/// FNV-1a digest over several parts with unambiguous boundaries.
fn digest(parts: &[&str]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for &byte in part.as_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The proof of a claim: a leaf binds its own three parts; a composite
/// inherits the proofs of its current children.
fn claim_proof(claim: &Claim) -> String {
    match claim {
        Claim::Leaf {
            text,
            span,
            ledger_id,
        } => digest(&[text, span, ledger_id]),
        Claim::Composite { text, children } => {
            let child_proofs = children.iter().map(claim_proof).collect::<Vec<_>>();
            digest(&[text, &child_proofs.join(",")])
        }
    }
}

/// Render the drill-down chain for a claim.
fn render_chain(claim: &Claim) -> String {
    match claim {
        Claim::Leaf {
            text,
            span,
            ledger_id,
        } => format!("{text} -> {span} -> {ledger_id}"),
        Claim::Composite { text, children } => {
            format!("{text} -> composite({} children)", children.len())
        }
    }
}

/// Build the line tree for one claim. Each line stores the fields needed to
/// re-derive its proof, plus nested child lines for a composite.
fn render_claim(claim: &Claim, index: usize) -> Value {
    let children = match claim {
        Claim::Composite { children, .. } => children
            .iter()
            .enumerate()
            .map(|(i, child)| render_claim(child, i))
            .collect(),
        Claim::Leaf { .. } => Vec::new(),
    };
    let (text, span, ledger_id, kind) = match claim {
        Claim::Leaf {
            text,
            span,
            ledger_id,
        } => (text.clone(), span.clone(), ledger_id.clone(), "leaf"),
        Claim::Composite { text, .. } => (text.clone(), String::new(), String::new(), "composite"),
    };
    Value::Obj(vec![
        field("index", Value::Num(index as u64)),
        field("text", Value::Str(text)),
        field("kind", Value::Str(kind.to_owned())),
        field("span", Value::Str(span)),
        field("ledger_id", Value::Str(ledger_id)),
        field("proof", Value::Str(claim_proof(claim))),
        field("backed", Value::Bool(claim.backed())),
        field("line", Value::Str(render_chain(claim))),
        field("children", Value::Arr(children)),
    ])
}

/// Re-derive a stored line's proof from its own fields and its current
/// children. Returns `None` if any required field is missing or malformed.
fn recompute_proof(line: &Value) -> Option<String> {
    let text = line.get("text").and_then(Value::as_str)?;
    let kind = line.get("kind").and_then(Value::as_str)?;
    match kind {
        "leaf" => {
            let span = line.get("span").and_then(Value::as_str)?;
            let ledger_id = line.get("ledger_id").and_then(Value::as_str)?;
            if text.trim().is_empty() || span.trim().is_empty() || ledger_id.trim().is_empty() {
                return None;
            }
            Some(digest(&[text, span, ledger_id]))
        }
        "composite" => {
            let children = line.get("children").and_then(Value::as_array)?;
            let proofs = children
                .iter()
                .map(recompute_proof)
                .collect::<Option<Vec<_>>>()?;
            if text.trim().is_empty() || proofs.is_empty() {
                return None;
            }
            Some(digest(&[text, &proofs.join(",")]))
        }
        _ => None,
    }
}

/// Summarise `claims`, one proof-carrying line per claim, in input order.
/// Nothing is dropped: an unbacked claim still gets a flagged line.
pub fn summarise(claims: &[Claim]) -> Value {
    let lines = claims
        .iter()
        .enumerate()
        .map(|(i, claim)| render_claim(claim, i))
        .collect::<Vec<_>>();
    let backed_count = claims.iter().filter(|c| c.backed()).count() as u64;
    Value::Obj(vec![
        field("schema", Value::Str(SCHEMA.to_owned())),
        field("claim_count", Value::Num(claims.len() as u64)),
        field("backed_count", Value::Num(backed_count)),
        field(
            "unbacked_count",
            Value::Num(claims.len() as u64 - backed_count),
        ),
        field("lines", Value::Arr(lines)),
    ])
}

/// Drill a summary line back to its chain.
///
/// Returns `Some("{chain}")` only when a line for `text` exists, is backed,
/// and its stored `proof` still matches the digest re-derived from its
/// current fields and descendants. A tampered span, ledger id or child proof
/// makes this return `None` — detected, not followed.
pub fn drill(summary: &Value, text: &str) -> Option<String> {
    let lines = summary.get("lines")?.as_array()?;
    for line in lines {
        if let Some(found) = drill_line(line, text) {
            return Some(found);
        }
    }
    None
}

fn drill_line(line: &Value, text: &str) -> Option<String> {
    if line.get("text").and_then(Value::as_str) == Some(text) {
        if line.get("backed").and_then(Value::as_bool) != Some(true) {
            return None;
        }
        let stored = line.get("proof").and_then(Value::as_str)?;
        if recompute_proof(line)?.as_str() != stored {
            return None;
        }
        return line.get("line").and_then(Value::as_str).map(str::to_owned);
    }
    let children = line.get("children").and_then(Value::as_array)?;
    for child in children {
        if let Some(found) = drill_line(child, text) {
            return Some(found);
        }
    }
    None
}

/// Error returned when a summary cannot be produced safely.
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

/// CLI-shaped entry point: summarise the claims in `args`.
///
/// Accepted shapes are `{"claims": [...]}` or a bare array of claims. An
/// empty claim list is an honest empty receipt. Any unbacked leaf (empty
/// text, span or ledger id) refuses the whole run rather than producing a
/// partly-proved summary.
pub fn run(args: &Value) -> Result<Value> {
    let values: &[Value] = match args {
        Value::Arr(items) => items.as_slice(),
        Value::Obj(_) => match args.get("claims") {
            Some(Value::Arr(items)) => items.as_slice(),
            Some(_) => return Err(Error::new("'claims' must be an array of claims")),
            None => return Err(Error::new("proof summary needs a 'claims' array")),
        },
        _ => return Err(Error::new("proof summary needs a 'claims' array")),
    };

    let claims = values
        .iter()
        .map(Claim::from_value)
        .collect::<Result<Vec<_>>>()?;
    fn refuse_unbacked(claim: &Claim) -> Result<()> {
        match claim {
            Claim::Leaf {
                text,
                span,
                ledger_id,
            } => {
                if text.trim().is_empty() {
                    return Err(Error::new("unbacked claim refused: empty claim text"));
                }
                if span.trim().is_empty() {
                    return Err(Error::new(format!(
                        "unbacked claim refused: {:?} has no span",
                        text
                    )));
                }
                if ledger_id.trim().is_empty() {
                    return Err(Error::new(format!(
                        "unbacked claim refused: {:?} has no ledger_id",
                        text
                    )));
                }
            }
            Claim::Composite { children, .. } => {
                for child in children {
                    refuse_unbacked(child)?;
                }
            }
        }
        Ok(())
    }
    for claim in &claims {
        refuse_unbacked(claim)?;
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
