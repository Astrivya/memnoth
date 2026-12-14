//! Wave-6 MC-01 HTTP fallback typing core.
//!
//! An entry supplied by the caller is typed from its transport and
//! resolved to a scope without any I/O: [`entry`] decides the `type` an
//! entry carries and the scope it resolves in, and refuses anything it
//! cannot type or resolve.
//!
//! Only two transports are accepted:
//!
//! * `stdio` — the entry is typed `stdio`: it is reached by a locally
//!   spawned process speaking over its standard streams.
//! * `http` — the entry is typed `http`: it is reached over HTTP, so an
//!   entry that cannot be spawned locally falls back to its HTTP form
//!   instead of being dropped.
//!
//! Every other transport is refused by name. The refusal names the
//! transport exactly as supplied, so the caller can see which transport
//! was rejected instead of guessing from a generic failure.
//!
//! Scope resolution accepts exactly three scopes — `local`, `project`,
//! and `user`. Any other scope is refused by name, again exactly as
//! supplied, so an entry never silently lands in the wrong scope.
//!
//! `kind` is data only: it is echoed into the receipt verbatim and is
//! never interpreted, split, or executed. Whatever string the caller
//! supplies comes back unchanged.
//!
//! [`entry`] returns the typed entry as a [`Value`] receipt on success
//! and an error naming the refused transport or scope on refusal;
//! [`run`] is the JSON-shaped entry point over the same core and folds
//! a refusal into a receipt whose `reason` names the offender.

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-http-fallback/1";

/// A minimal JSON-shaped value: null, boolean, string, or object.
///
/// Objects keep their field order. This module depends only on the
/// standard library, so the typing core compiles and is tested
/// standalone, before any crate wiring lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    Str(String),
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// Wrap a string.
    pub fn text(value: impl Into<String>) -> Self {
        Value::Str(value.into())
    }

    /// Wrap a boolean.
    pub fn boolean(value: bool) -> Self {
        Value::Bool(value)
    }

    /// Build an object from ordered fields.
    pub fn object(fields: Vec<(String, Value)>) -> Self {
        Value::Obj(fields)
    }

    /// Read a field of an object, or `None` for a non-object or a
    /// field that is not present.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            Value::Null | Value::Bool(_) | Value::Str(_) => None,
        }
    }

    /// The string carried by this value, if it is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            Value::Null | Value::Bool(_) | Value::Obj(_) => None,
        }
    }

    /// The boolean carried by this value, if it is a boolean.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(flag) => Some(*flag),
            Value::Null | Value::Str(_) | Value::Obj(_) => None,
        }
    }

    /// Whether this value is an object.
    pub fn is_object(&self) -> bool {
        matches!(self, Value::Obj(_))
    }
}

/// Receipt for a typed entry: `status` is `accepted`, `type` is the
/// transport's type, and `kind` is echoed verbatim.
fn accepted(kind: &str, transport: &str, ty: &str, scope: &str) -> Value {
    Value::object(vec![
        ("schema".to_string(), Value::text(SCHEMA)),
        ("status".to_string(), Value::text("accepted")),
        ("ok".to_string(), Value::boolean(true)),
        ("accepted".to_string(), Value::boolean(true)),
        ("refused".to_string(), Value::boolean(false)),
        ("kind".to_string(), Value::text(kind)),
        ("transport".to_string(), Value::text(transport)),
        ("type".to_string(), Value::text(ty)),
        ("scope".to_string(), Value::text(scope)),
        (
            "entry".to_string(),
            Value::object(vec![
                ("kind".to_string(), Value::text(kind)),
                ("transport".to_string(), Value::text(transport)),
                ("type".to_string(), Value::text(ty)),
                ("scope".to_string(), Value::text(scope)),
            ]),
        ),
        (
            "reason".to_string(),
            Value::text(format!("accepted {ty} entry '{kind}' in scope '{scope}'")),
        ),
    ])
}

/// Receipt for a refused entry: `status` is `refused` and `reason` is
/// the refusal text, which names the refused transport or scope.
fn refused(kind: &str, transport: &str, scope: &str, reason: String) -> Value {
    Value::object(vec![
        ("schema".to_string(), Value::text(SCHEMA)),
        ("status".to_string(), Value::text("refused")),
        ("ok".to_string(), Value::boolean(false)),
        ("accepted".to_string(), Value::boolean(false)),
        ("refused".to_string(), Value::boolean(true)),
        ("kind".to_string(), Value::text(kind)),
        ("transport".to_string(), Value::text(transport)),
        ("type".to_string(), Value::Null),
        ("scope".to_string(), Value::text(scope)),
        (
            "entry".to_string(),
            Value::object(vec![
                ("kind".to_string(), Value::text(kind)),
                ("transport".to_string(), Value::text(transport)),
                ("type".to_string(), Value::Null),
                ("scope".to_string(), Value::text(scope)),
            ]),
        ),
        ("reason".to_string(), Value::text(reason)),
    ])
}

/// Type one entry and resolve its scope.
///
/// `transport` must be `stdio` or `http`; it decides the `type` the
/// entry carries (`stdio` or `http` respectively). `scope` must be
/// `local`, `project`, or `user`. `kind` is data only and is echoed
/// into the receipt verbatim.
///
/// An unrecognized transport or scope is an error naming it exactly as
/// supplied, so the caller can see which value was refused.
pub fn entry(kind: &str, transport: &str, scope: &str) -> Result<Value, String> {
    let resolved_scope = scope.trim();
    match resolved_scope {
        "local" | "project" | "user" => {}
        _ => {
            return Err(format!(
                "refused scope '{scope}': scope must be 'local', 'project', or 'user'"
            ));
        }
    }
    let transport_name = transport.trim();
    let ty = match transport_name {
        "stdio" => "stdio",
        "http" => "http",
        _ => {
            return Err(format!(
                "refused transport '{transport}': transport must be 'stdio' or 'http'"
            ));
        }
    };
    Ok(accepted(kind, transport_name, ty, resolved_scope))
}

/// CLI-shaped entry point: read `kind`, `transport`, and `scope` from a
/// JSON object and return the [`entry`] receipt for that entry.
///
/// Malformed arguments (a non-object, or a missing or non-string
/// `kind`, `transport`, or `scope`) are errors; a well-formed but
/// refused entry is an `Ok` receipt with `refused: true` whose
/// `reason` names the refused transport or scope.
pub fn run(args: &Value) -> Result<Value, String> {
    if !args.is_object() {
        return Err("http fallback args must be a JSON object".to_string());
    }
    let kind = args
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing 'kind' string".to_string())?;
    let transport = args
        .get("transport")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing 'transport' string".to_string())?;
    let scope = args
        .get("scope")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing 'scope' string".to_string())?;
    match entry(kind, transport, scope) {
        Ok(receipt) => Ok(receipt),
        Err(reason) => Ok(refused(kind, transport, scope, reason)),
    }
}
