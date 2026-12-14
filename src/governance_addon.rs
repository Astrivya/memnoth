//! Wave-6 F60 — Governance add-on pack.
//!
//! The pack's attach rate is measured in our own Team pilots and never
//! borrowed from elsewhere: [`attach_rate`] divides only the pilot teams
//! it is given, so no external figure can leak into the receipt. The
//! denominator is always reported alongside the rate, and when there are
//! no pilot teams the denominator is zero and the rate is `null` — an
//! honest absence of measurement rather than an assumed number.
//!
//! [`run`] is the CLI-shaped entry point: it reads pilot teams from a
//! JSON-shaped [`Value`] and returns the same receipt. This module runs
//! no model, process, network, clock, or file access. It is std-only
//! and defines its own JSON-shaped [`Value`] and [`Result`] so it can
//! be compiled on its own (`rustc --test tests/governance_addon.rs`)
//! and included by path from the receipt tests without crate wiring.
//! The crate wires it in with `pub mod governance_addon;` in
//! `src/lib.rs`.

use std::collections::BTreeMap;
use std::fmt;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-governance-addon/1";

/// One pilot team: whether the governance add-on is attached to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PilotTeam {
    /// Stable identifier of the pilot team.
    pub id: String,
    /// Whether the governance add-on is attached to this team.
    pub attached: bool,
}

impl PilotTeam {
    /// A pilot team named `id`, with its attachment state.
    pub fn new(id: impl Into<String>, attached: bool) -> Self {
        Self {
            id: id.into(),
            attached,
        }
    }
}

/// A compact, self-contained JSON-shaped value.
///
/// Objects are `BTreeMap`s, so serialisation is independent of
/// insertion order. `Float` carries an attach rate; it is never
/// produced for a zero denominator, where the rate is [`Value::Null`].
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Float(f64),
    Str(String),
    Arr(Vec<Value>),
    Obj(BTreeMap<String, Value>),
}

impl Value {
    /// Read a field from an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(map) => map.get(key),
            _ => None,
        }
    }

    /// Borrow as a boolean, when that is the variant.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    /// Borrow as an unsigned integer, when that is the variant.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(number) => Some(*number),
            _ => None,
        }
    }

    /// Borrow as a float; an unsigned integer widens to one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(rate) => Some(*rate),
            Self::Num(number) => Some(*number as f64),
            _ => None,
        }
    }

    /// Borrow as a string, when that is the variant.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow as an array, when that is the variant.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// Compact canonical JSON: object keys sorted, no insignificant whitespace.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_canonical(self, &mut out);
        out
    }
}

/// Why CLI-shaped arguments could not be read as pilot teams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GovernanceAddonError {
    /// A field was missing, the wrong type, or the wrong shape.
    Invalid(String),
}

impl fmt::Display for GovernanceAddonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(detail) => write!(f, "invalid governance add-on input: {detail}"),
        }
    }
}

impl std::error::Error for GovernanceAddonError {}

/// Result type used by this module, so the public entry reads
/// `run(args: &Value) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, GovernanceAddonError>;

/// Measure the governance add-on attach rate over exactly `teams`.
///
/// `denominator` is the number of pilot teams given, `attached` how
/// many of them have the add-on, and `rate` is `attached / denominator`
/// as a float — or `null` when the denominator is zero, because no
/// pilot team means nothing was measured and a rate must never be
/// borrowed or assumed. The basis is recorded on the receipt as
/// `own-pilot-teams` so a reader can see whose pilots were counted.
pub fn attach_rate(teams: &[PilotTeam]) -> Value {
    let denominator = teams.len() as u64;
    let attached = teams.iter().filter(|team| team.attached).count() as u64;
    let rate = if denominator == 0 {
        Value::Null
    } else {
        Value::Float(attached as f64 / denominator as f64)
    };

    let rows: Vec<Value> = teams
        .iter()
        .map(|team| {
            obj(&[
                ("id", Value::Str(team.id.clone())),
                ("attached", Value::Bool(team.attached)),
            ])
        })
        .collect();

    obj(&[
        ("schema", Value::Str(SCHEMA.to_string())),
        ("basis", Value::Str("own-pilot-teams".to_string())),
        (
            "note",
            Value::Str(
                "Attach rate is measured in own Team pilots only, never borrowed; \
                 rate is null when denominator is zero."
                    .to_string(),
            ),
        ),
        ("attached", Value::Num(attached)),
        ("attached_count", Value::Num(attached)),
        ("denominator", Value::Num(denominator)),
        ("total", Value::Num(denominator)),
        ("rate", rate.clone()),
        ("attach_rate", rate),
        ("teams", Value::Arr(rows)),
    ])
}

/// CLI-shaped entry point: read pilot teams from an object (or the
/// array directly) and return the [`attach_rate`] receipt.
///
/// Teams are read from a `teams` array of `{id, attached}` objects
/// (or `[id, attached]` arrays). A missing or null `teams` field is
/// an empty pilot set — denominator zero, rate null — never an
/// assumed rate borrowed from elsewhere. Missing or wrongly typed
/// fields are errors; attachment is never defaulted.
pub fn run(args: &Value) -> Result<Value> {
    let rows: Vec<&Value> = match args {
        Value::Arr(items) => items.iter().collect(),
        _ => match args.get("teams") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Arr(items)) => items.iter().collect(),
            Some(_) => {
                return Err(GovernanceAddonError::Invalid(
                    "`teams` must be an array".to_string(),
                ));
            }
        },
    };
    let mut teams: Vec<PilotTeam> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        teams.push(parse_team(row, index)?);
    }
    Ok(attach_rate(&teams))
}

/// Parse one pilot team row, naming the field that failed.
fn parse_team(row: &Value, index: usize) -> Result<PilotTeam> {
    let (id, attached) = match row {
        Value::Arr(pair) if pair.len() == 2 => (
            pair[0].as_str().ok_or_else(|| {
                GovernanceAddonError::Invalid(format!("team {index} has a non-string id"))
            })?,
            pair[1].as_bool().ok_or_else(|| {
                GovernanceAddonError::Invalid(format!("team {index} has a non-boolean attached"))
            })?,
        ),
        Value::Obj(_) => (
            row.get("id").and_then(Value::as_str).ok_or_else(|| {
                GovernanceAddonError::Invalid(format!("team {index} is missing a string 'id'"))
            })?,
            row.get("attached")
                .and_then(Value::as_bool)
                .ok_or_else(|| {
                    GovernanceAddonError::Invalid(format!(
                        "team {index} is missing a boolean 'attached'; attachment is never assumed"
                    ))
                })?,
        ),
        _ => {
            return Err(GovernanceAddonError::Invalid(format!(
                "team {index} must be an [id, attached] array or an object"
            )));
        }
    };
    Ok(PilotTeam {
        id: id.to_string(),
        attached,
    })
}

/// Build an object value from key/value pairs.
fn obj(entries: &[(&str, Value)]) -> Value {
    Value::Obj(
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect(),
    )
}

/// Write one value as compact canonical JSON.
fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Num(number) => out.push_str(&number.to_string()),
        Value::Float(rate) => {
            if rate.is_finite() {
                out.push_str(&rate.to_string());
            } else {
                out.push_str("null");
            }
        }
        Value::Str(text) => write_quoted(text, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Obj(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_quoted(key, out);
                out.push(':');
                write_canonical(item, out);
            }
            out.push('}');
        }
    }
}

/// Write a quoted JSON string, escaping the characters that must not
/// appear literally.
fn write_quoted(text: &str, out: &mut String) {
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
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}
