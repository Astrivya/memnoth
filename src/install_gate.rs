//! Wave-6 HA-05 — install-onboarding gate core: unsigned installs are refused.
//!
//! The item bundles several onboarding and installer concerns. This module
//! takes only the one with a crisp gate: an unsigned install is refused. The
//! other concerns stay with the surfaces that own them; nothing here claims
//! to implement them.
//!
//! The check is pure. A caller supplies the artifacts it would install, each
//! with a name and a signing flag, and gets a receipt naming every artifact it
//! would accept. A single unsigned artifact refuses the whole set and names
//! that artifact: an installer must not proceed past an untrusted binary by
//! silently skipping the check. An empty set is reported as an empty receipt
//! rather than as an acceptance with invented counts.

use std::fmt::Write as _;

/// Schema tag written into every receipt [`run`] emits.
pub const SCHEMA: &str = "mn-install-gate/1";

/// One artifact offered for installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    /// Stable name of the artifact, reported in a refusal.
    pub name: String,
    /// Whether the artifact carries a signature the installer can check.
    pub signed: bool,
}

/// Accept a set of artifacts only when every one is signed.
///
/// Returns the accepted names in input order, or the unsigned names in input
/// order. Empty input accepts nothing and reports nothing. The caller owns
/// the actual install; this is only the decision to allow it.
pub fn gate(artifacts: &[Artifact]) -> (Vec<String>, Vec<String>) {
    let mut accepted = Vec::new();
    let mut unsigned = Vec::new();
    for artifact in artifacts {
        if artifact.signed {
            accepted.push(artifact.name.clone());
        } else {
            unsigned.push(artifact.name.clone());
        }
    }
    (accepted, unsigned)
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

/// CLI-shaped entry point: read the `artifacts` array and return the install
/// gate receipt.
///
/// On success the receipt states the schema, the number of supplied artifacts,
/// every accepted name, an empty `refused` list, and a non-empty reason. A
/// single unsigned artifact is an error naming that artifact. An empty array
/// yields an explicit empty receipt.
pub fn run(args: &Value) -> Result<Value, String> {
    let artifacts = artifacts(args)?;
    let (accepted, unsigned) = gate(&artifacts);

    if let Some(name) = unsigned.first() {
        return Err(format!("unsigned install refused for '{name}'"));
    }

    let reason = if artifacts.is_empty() {
        "no artifacts supplied: nothing to install and nothing refused"
    } else {
        "every supplied artifact was signed and accepted"
    };
    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("count".to_owned(), Value::Num(artifacts.len() as i64)),
        (
            "accepted".to_owned(),
            Value::Arr(accepted.into_iter().map(Value::Str).collect()),
        ),
        ("refused".to_owned(), Value::Arr(Vec::new())),
        ("empty".to_owned(), Value::Bool(artifacts.is_empty())),
        ("reason".to_owned(), Value::Str(reason.to_owned())),
    ]))
}

/// Read the required `artifacts` array, naming the field or index on refusal.
fn artifacts(args: &Value) -> Result<Vec<Artifact>, String> {
    let items = args
        .get("artifacts")
        .and_then(Value::as_arr)
        .ok_or_else(|| "missing 'artifacts' array".to_owned())?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("artifacts[{index}] needs a string 'name'"))?;
            let signed = match item.get("signed") {
                Some(Value::Bool(flag)) => *flag,
                _ => return Err(format!("artifacts[{index}] needs a boolean 'signed'")),
            };
            Ok(Artifact {
                name: name.to_owned(),
                signed,
            })
        })
        .collect()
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
