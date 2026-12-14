//! Wave-6 F151 — onboarding as proved state.
//!
//! Onboarding is not finished because a checklist was written down. Each step
//! carries a named proof, and a step counts only when that proof has been
//! *verified*. A proof that is merely written has a name and a row in the
//! receipt, but leaves `verified: false` and keeps the whole flow incomplete.
//!
//! There is no path on which `complete` reports success from written steps
//! alone: the reported flag is the conjunction of every step's `verified`
//! field, and an empty flow has no proofs to verify, so it fails closed too.
//! The receipt carries one row per step — name, proof name, whether the proof
//! was written, and whether it was verified — so a reader can audit the
//! decision instead of trusting the module's memory of it.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own; the crate wires it in with `mod onboarding_proved;` in `lib.rs`.

use std::fmt::Write as _;

/// One onboarding step and the state of its proof.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Stable name of the step; also the base name of its proof.
    pub name: String,
    /// Whether the step's proof was actually verified, not merely written.
    pub verified: bool,
}

impl Step {
    /// A step named `name`, with its proof verified or not yet verified.
    pub fn new(name: impl Into<String>, verified: bool) -> Self {
        Self {
            name: name.into(),
            verified,
        }
    }

    /// Name of the proof this step must carry.
    pub fn proof(&self) -> String {
        proof_name(&self.name)
    }
}

/// The proof name belonging to a step. One name per step: two steps may not
/// share a proof, which [`run`] enforces.
pub fn proof_name(name: &str) -> String {
    format!("{name}:proof")
}

/// Whether a flow is complete: every step carries a verified proof, and the
/// flow has at least one step. Written but unverified proofs do not count.
pub fn is_complete(steps: &[Step]) -> bool {
    !steps.is_empty() && steps.iter().all(|step| step.verified)
}

/// True when a `report` says the flow is complete. Useful at the call site
/// without reaching into the value by hand.
pub fn report_complete(report: &Value) -> bool {
    match report {
        Value::Obj(fields) => fields
            .iter()
            .find(|(key, _)| key == "complete")
            .is_some_and(|(_, value)| matches!(value, Value::Bool(true))),
        _ => false,
    }
}

/// Build the receipt for `steps`.
///
/// Each row records a written proof for the step (`written: true` — the proof
/// exists by virtue of the step existing) and the independent `verified` flag.
/// Only `verified` feeds `complete`; writing a proof never advances it.
pub fn complete(steps: &[Step]) -> Value {
    let rows = steps
        .iter()
        .map(|step| {
            Value::Obj(vec![
                ("name".to_owned(), Value::Str(step.name.clone())),
                ("proof".to_owned(), Value::Str(step.proof())),
                ("written".to_owned(), Value::Bool(true)),
                ("verified".to_owned(), Value::Bool(step.verified)),
            ])
        })
        .collect();

    let verified_count = steps.iter().filter(|step| step.verified).count();

    Value::Obj(vec![
        (
            "schema".to_owned(),
            Value::Str("mn-onboarding-proved/1".to_owned()),
        ),
        ("complete".to_owned(), Value::Bool(is_complete(steps))),
        (
            "verified_count".to_owned(),
            Value::Num(verified_count as u64),
        ),
        ("steps".to_owned(), Value::Arr(rows)),
    ])
}

/// Input to [`run`]: the onboarding steps to report, in display order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    /// One row per onboarding step.
    pub steps: Vec<Step>,
}

/// Error returned when a step cannot be given its own proof name.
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

/// Report the state of a flow.
///
/// An empty step name has no proof to name, and a repeated step name would
/// give two steps the same proof, so both are refused. An unverified step is
/// *not* an error: it produces a receipt with `complete: false` that says
/// exactly which proof is still unproved.
pub fn run(args: &Args) -> Result<Value> {
    let mut names: Vec<&str> = Vec::with_capacity(args.steps.len());
    for step in &args.steps {
        if step.name.trim().is_empty() {
            return Err(Error::new(
                "onboarding step has an empty name; its proof cannot be named",
            ));
        }
        if names.contains(&step.name.as_str()) {
            return Err(Error::new(format!(
                "duplicate onboarding step '{}'; its proof would not be named per step",
                step.name
            )));
        }
        names.push(&step.name);
    }

    Ok(complete(&args.steps))
}

/// A small JSON-shaped value so an onboarding receipt can be rendered without
/// a dependency on a JSON crate. Maps to `serde_json::Value` at the crate edge.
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
