//! Wave-6 F132 — bounded evidence-change expiry core.
//!
//! The item states one rule: a fact expires when its evidence changes. This
//! module applies that rule to a recorded evidence hash and an ordered list of
//! evidence hashes observed afterwards. It is pure: no vault, no clock, no
//! network. The caller supplies both hashes and reads the receipt.
//!
//! Honesty rules shape the receipt:
//!
//! * The first differing observation expires the fact and is reported with
//!   its index and both hashes, so the change is auditable.
//! * A run of matching observations keeps the fact with an explicit reason;
//!   "kept" never relies on an absent expiry field.
//! * No observations at all is reported as undecided, not as kept. With
//!   nothing observed there is no evidence on which to base expiry.

use std::fmt::Write as _;

/// Schema tag written into every receipt [`run`] emits.
pub const SCHEMA: &str = "mn-evidence-change-expiry/1";

/// Status for a fact expired by a changed observation.
pub const STATUS_EXPIRED: &str = "expired";

/// Status for a fact whose observations all matched.
pub const STATUS_KEPT: &str = "kept";

/// Status for a fact with no observations to decide from.
pub const STATUS_UNDECIDED: &str = "no_observations";

/// Outcome of scanning observations against a recorded evidence hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expiry {
    /// One of `expired`, `kept` or `no_observations`.
    pub status: &'static str,
    /// Index of the first differing observation, when one exists.
    pub changed_at: Option<usize>,
    /// The hash the fact was recorded against.
    pub recorded_hash: String,
    /// The first differing hash, when one exists.
    pub first_changed_hash: Option<String>,
    /// Number of observations scanned.
    pub observations: usize,
    /// Non-empty explanation of the status.
    pub reason: String,
}

impl Expiry {
    /// True only when a differing observation expired the fact.
    pub fn is_expired(&self) -> bool {
        self.status == STATUS_EXPIRED
    }
}

/// Scan `observed` in order against `recorded_hash`.
///
/// The first hash that differs wins; later observations cannot undo it. An
/// empty list is undecided, and a fully matching list is kept with a reason.
pub fn check(recorded_hash: &str, observed: &[&str]) -> Expiry {
    let observations = observed.len();
    for (index, hash) in observed.iter().enumerate() {
        if *hash != recorded_hash {
            return Expiry {
                status: STATUS_EXPIRED,
                changed_at: Some(index),
                recorded_hash: recorded_hash.to_owned(),
                first_changed_hash: Some((*hash).to_owned()),
                observations,
                reason: format!(
                    "evidence changed at observation {index} from {recorded_hash} to {hash}; fact expired"
                ),
            };
        }
    }
    let (status, reason) = if observations == 0 {
        (
            STATUS_UNDECIDED,
            "no evidence observed; expiry cannot be decided".to_owned(),
        )
    } else {
        (
            STATUS_KEPT,
            format!("all {observations} observations matched {recorded_hash}; fact kept"),
        )
    };
    Expiry {
        status,
        changed_at: None,
        recorded_hash: recorded_hash.to_owned(),
        first_changed_hash: None,
        observations,
        reason,
    }
}

/// A dependency-free JSON value, rendered by [`Value::to_json_string`].
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON signed integer.
    Num(i64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// The field `key` of an object, or `None` for any other shape.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// This value as a string slice, when it is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    /// This value as an array slice, when it is an array.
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

/// CLI-shaped entry point: read `evidence_hash` and an `observed` array and
/// return the expiry receipt.
///
/// The receipt states the schema, the `status`, whether the fact `expired`,
/// the index and hashes of the first change when there is one, the observation
/// count and a non-empty `reason`. Missing or wrongly typed inputs are errors
/// naming the field, so a missing hash can never be read as "unchanged".
pub fn run(args: &Value) -> Result<Value, String> {
    let recorded = args
        .get("evidence_hash")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing 'evidence_hash' string".to_string())?;
    let raw_observed = args
        .get("observed")
        .and_then(Value::as_arr)
        .ok_or_else(|| "missing 'observed' array".to_string())?;
    let mut observed = Vec::with_capacity(raw_observed.len());
    for (index, item) in raw_observed.iter().enumerate() {
        observed.push(
            item.as_str()
                .ok_or_else(|| format!("observed[{index}] must be a string"))?,
        );
    }
    let outcome = check(recorded, &observed);
    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("status".to_owned(), Value::Str(outcome.status.to_owned())),
        ("expired".to_owned(), Value::Bool(outcome.is_expired())),
        (
            "changed_at".to_owned(),
            outcome
                .changed_at
                .map(|index| Value::Num(index as i64))
                .unwrap_or(Value::Null),
        ),
        (
            "recorded_hash".to_owned(),
            Value::Str(outcome.recorded_hash),
        ),
        (
            "first_changed_hash".to_owned(),
            outcome
                .first_changed_hash
                .map(Value::Str)
                .unwrap_or(Value::Null),
        ),
        (
            "observations".to_owned(),
            Value::Num(outcome.observations as i64),
        ),
        ("reason".to_owned(), Value::Str(outcome.reason)),
    ]))
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(number) => {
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
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
