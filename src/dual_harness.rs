//! Wave-6 MC-07 — dual-harness receipt: both harnesses list the server, and secrets
//! travel as environment references, never as literal values.
//!
//! A dual-harness setup is only portable when the same server entry works from
//! both harnesses. [`verify`] takes one [`Harness`] row per harness — its
//! `kind`, whether it lists the server (`listed`), and the environment entries
//! its server entry carries — and returns a receipt whose `dual_ok` is true
//! only when **both** harnesses are listed **and** no environment value is a
//! literal.
//!
//! # Environment references
//!
//! Every environment value must be a whole-value reference: `{env:VAR}`,
//! `${VAR}` or `$VAR`, where `VAR` is a non-empty environment variable name
//! (a letter or `_`, then letters, digits or `_`). Anything else — a bearer
//! string, a plain value, an empty value, a reference with trailing text — is
//! a literal. Literals are flagged **by key only**: [`verify`] records the key
//! in `literal_keys` and never copies the value into the receipt, so a receipt
//! can be shared without leaking the secret it refused.
//!
//! # Honest failures
//!
//! `dual_ok` is false when there are not exactly two harness rows, when the
//! two rows do not carry distinct non-blank kinds, when either harness is not
//! listed, or when any row carries a literal. `reason` names the first failed
//! condition. Each row in `harnesses` carries its own `kind`, `listed`, `ok`
//! and `literal_keys`, so a failure is attributable to one harness rather than
//! a bare mismatch at the top level.
//!
//! # Pure core
//!
//! No filesystem access, no network and no state. [`run`] accepts the same
//! rows as a [`Value`]: either an object with a `"harnesses"` array or a bare
//! array, where each entry is an object with `kind` and `listed` fields and an
//! optional `env` (an object of key/value pairs, or an array of two-element
//! `[key, value]` pairs), or a three-element array `[kind, listed, env]` in
//! that order. Malformed input to [`run`] is an error, never a partial
//! verdict.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own (`rustc --test tests/dual_harness.rs`); the crate wires it in with
//! `pub mod dual_harness;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag on every receipt this module returns.
pub const SCHEMA: &str = "mn-dual-harness/1";

/// One harness's server entry: its kind, whether it lists the server, and the
/// environment entries that entry carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Harness {
    /// The harness kind, as supplied by the caller. A dual receipt needs two
    /// distinct, non-blank kinds.
    pub kind: String,
    /// Whether this harness lists the server.
    pub listed: bool,
    /// Environment entries `(key, value)` carried by the server entry. Every
    /// value must be an environment reference; see the module docs.
    pub env: Vec<(String, String)>,
}

impl Harness {
    /// A harness row from its parts.
    pub fn new(kind: impl Into<String>, listed: bool, env: Vec<(String, String)>) -> Self {
        Self {
            kind: kind.into(),
            listed,
            env,
        }
    }
}

/// A small JSON-shaped value so a verification receipt can be rendered without
/// a dependency on a JSON crate. Maps to `serde_json::Value` at the crate
/// edge.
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

    /// Look up a field by name on an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The string contents, if this value is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
}

/// The only way [`run`] can fail: its input is not harness-shaped.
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

/// Whether `value` is a whole-value environment reference: `{env:VAR}`,
/// `${VAR}` or `$VAR` with a valid variable name and nothing around it.
fn is_env_ref(value: &str) -> bool {
    let value = value.trim();
    if let Some(inner) = value.strip_prefix("{env:") {
        return inner.strip_suffix('}').is_some_and(valid_var_name);
    }
    if let Some(inner) = value.strip_prefix("${") {
        return inner.strip_suffix('}').is_some_and(valid_var_name);
    }
    match value.strip_prefix('$') {
        Some(name) => valid_var_name(name),
        None => false,
    }
}

/// A valid environment variable name: a letter or `_`, then letters, digits
/// or `_`. Empty is not a name.
fn valid_var_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// The keys in `env` whose value is not an environment reference, in input
/// order. Keys only: a literal value is never returned, recorded or rendered.
fn literal_keys(env: &[(String, String)]) -> Vec<String> {
    env.iter()
        .filter(|(_, value)| !is_env_ref(value))
        .map(|(key, _)| key.clone())
        .collect()
}

/// Verify the dual-harness rows and return the receipt.
///
/// `dual_ok` is true only when there are exactly two rows with distinct
/// non-blank kinds, both rows are listed, and no row carries a literal
/// environment value. Every literal is named by key in that row's
/// `literal_keys` and in the top-level `literal_keys`; literal values never
/// appear in the receipt.
pub fn verify(hs: &[Harness]) -> Value {
    let mut rows: Vec<Value> = Vec::with_capacity(hs.len());
    let mut all_literal_keys: Vec<String> = Vec::new();
    let mut listed_count: u64 = 0;

    for harness in hs {
        if harness.listed {
            listed_count += 1;
        }
        let keys = literal_keys(&harness.env);
        for key in &keys {
            if !all_literal_keys.contains(key) {
                all_literal_keys.push(key.clone());
            }
        }
        let ok = harness.listed && !harness.kind.trim().is_empty() && keys.is_empty();
        rows.push(Value::Obj(vec![
            ("kind".to_owned(), Value::Str(harness.kind.clone())),
            ("listed".to_owned(), Value::Bool(harness.listed)),
            ("ok".to_owned(), Value::Bool(ok)),
            (
                "literal_keys".to_owned(),
                Value::Arr(keys.into_iter().map(Value::Str).collect()),
            ),
        ]));
    }

    let distinct_kinds = distinct_non_blank_kinds(hs);
    let kinds_ok = hs.len() == 2 && distinct_kinds == 2;
    let both_listed = hs.len() == 2 && hs.iter().all(|harness| harness.listed);
    let dual_ok = kinds_ok && both_listed && all_literal_keys.is_empty();

    let reason = if dual_ok {
        "dual_ok"
    } else if hs.len() != 2 {
        "harness_count"
    } else if !kinds_ok {
        "harness_kind"
    } else if !both_listed {
        "not_both_listed"
    } else {
        "literal_env_value"
    };

    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("dual_ok".to_owned(), Value::Bool(dual_ok)),
        ("both_listed".to_owned(), Value::Bool(both_listed)),
        ("harness_count".to_owned(), Value::Num(hs.len() as u64)),
        ("listed_count".to_owned(), Value::Num(listed_count)),
        (
            "literal_keys".to_owned(),
            Value::Arr(
                all_literal_keys
                    .into_iter()
                    .map(Value::Str)
                    .collect::<Vec<Value>>(),
            ),
        ),
        ("reason".to_owned(), Value::Str(reason.to_owned())),
        ("harnesses".to_owned(), Value::Arr(rows)),
    ])
}

/// Distinct non-blank harness kinds, counted without inventing a name for a
/// blank one.
fn distinct_non_blank_kinds(hs: &[Harness]) -> usize {
    let mut kinds: Vec<&str> = Vec::new();
    for harness in hs {
        let kind = harness.kind.trim();
        if !kind.is_empty() && !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    kinds.len()
}

/// Verify the harnesses carried by `input` and return the receipt.
///
/// `input` is either an object with a `"harnesses"` array or a bare array of
/// harness entries. Each entry is an object with a `kind` string field, a
/// `listed` boolean field and an optional `env`, or a three-element array
/// `[kind, listed, env]`. `env` is an object of key/value pairs or an array
/// of `[key, value]` pairs; a missing `env` is an empty one. Anything else is
/// an error naming the offending entry: a malformed harness set gets no
/// verdict at all.
pub fn run(input: &Value) -> Result<Value> {
    let entries = match input {
        Value::Obj(_) => match input.get("harnesses") {
            Some(Value::Arr(entries)) => entries,
            _ => {
                return Err(Error::new(
                    "input object needs a \"harnesses\" array of harness entries",
                ));
            }
        },
        Value::Arr(entries) => entries,
        _ => {
            return Err(Error::new(
                "input must be an object with a \"harnesses\" array or an array of harnesses",
            ));
        }
    };

    let mut harnesses: Vec<Harness> = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        harnesses.push(parse_harness(entry, index)?);
    }
    Ok(verify(&harnesses))
}

/// Parse one harness entry, either the object form or the tuple array form.
fn parse_harness(entry: &Value, index: usize) -> Result<Harness> {
    match entry {
        Value::Obj(_) => {
            let kind = string_field(entry, &["kind"], index)?;
            let listed = bool_field(entry, &["listed"], index)?;
            let env = match entry.get("env") {
                Some(value) => parse_env(value, index)?,
                None => Vec::new(),
            };
            Ok(Harness { kind, listed, env })
        }
        Value::Arr(parts) if parts.len() == 3 => {
            let kind = parts[0]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| Error::new(format!("harness {index}: kind must be a string")))?;
            let listed = match parts[1] {
                Value::Bool(listed) => listed,
                _ => {
                    return Err(Error::new(format!(
                        "harness {index}: listed must be a boolean"
                    )));
                }
            };
            let env = parse_env(&parts[2], index)?;
            Ok(Harness { kind, listed, env })
        }
        _ => Err(Error::new(format!(
            "harness {index}: expected an object with kind and listed fields, \
             or a three-element array of kind, listed and env"
        ))),
    }
}

/// Parse an `env` value: an object of key/value pairs, an array of
/// `[key, value]` pairs, or an array of `{key, value}` objects.
fn parse_env(value: &Value, index: usize) -> Result<Vec<(String, String)>> {
    match value {
        Value::Obj(fields) => {
            let mut env = Vec::with_capacity(fields.len());
            for (key, entry_value) in fields {
                let entry_value = entry_value.as_str().ok_or_else(|| {
                    Error::new(format!("harness {index}: env {key} must be a string"))
                })?;
                env.push((key.clone(), entry_value.to_owned()));
            }
            Ok(env)
        }
        Value::Arr(entries) => {
            let mut env = Vec::with_capacity(entries.len());
            for (pair_index, pair) in entries.iter().enumerate() {
                let entry = match pair {
                    Value::Arr(parts) if parts.len() == 2 => match (&parts[0], &parts[1]) {
                        (Value::Str(key), Value::Str(entry_value)) => {
                            Some((key.clone(), entry_value.clone()))
                        }
                        _ => None,
                    },
                    Value::Obj(_) => {
                        let key = string_field(pair, &["key", "name"], pair_index).ok();
                        let entry_value = string_field(pair, &["value"], pair_index).ok();
                        match (key, entry_value) {
                            (Some(key), Some(entry_value)) => Some((key, entry_value)),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                match entry {
                    Some(entry) => env.push(entry),
                    None => {
                        return Err(Error::new(format!(
                            "harness {index}: env {pair_index} must be a [key, value] pair \
                             or an object with key and value fields"
                        )));
                    }
                }
            }
            Ok(env)
        }
        _ => Err(Error::new(format!(
            "harness {index}: env must be an object of key/value pairs or an array of pairs"
        ))),
    }
}

/// The first present string field among `names`, or an error for this entry.
fn string_field(entry: &Value, names: &[&str], index: usize) -> Result<String> {
    for name in names {
        match entry.get(name) {
            Some(value) => {
                return value.as_str().map(str::to_owned).ok_or_else(|| {
                    Error::new(format!("harness {index}: {name} must be a string"))
                });
            }
            None => continue,
        }
    }
    Err(Error::new(format!(
        "harness {index}: missing {} field",
        names.join(" or ")
    )))
}

/// The first present boolean field among `names`, or an error for this entry.
fn bool_field(entry: &Value, names: &[&str], index: usize) -> Result<bool> {
    for name in names {
        match entry.get(name) {
            Some(Value::Bool(value)) => return Ok(*value),
            Some(_) => {
                return Err(Error::new(format!(
                    "harness {index}: {name} must be a boolean"
                )));
            }
            None => continue,
        }
    }
    Err(Error::new(format!(
        "harness {index}: missing {} field",
        names.join(" or ")
    )))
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
